//! `/stream`: puts library, prepared files and search together into cards.
mod choices;
mod rules;
mod searches;
#[cfg(test)]
mod tests;

use std::{future::Future, sync::Arc, time::Duration};

use anyhow::Result;
use tokio::{
    task::JoinHandle,
    time::{Instant, timeout, timeout_at},
};

use searches::{Ids, Search, Searches};

use crate::{
    altmount,
    app::App,
    cards::{self, Ranking},
    library, measure, meta,
    model::{Candidate, Card, Target, Title, Viewer},
    names, nightly, people,
    playback::live,
    search,
};

/// AltMount's folder is a network mount: a hanging one must not hold the TV.
const LOCAL_LIMIT: Duration = if cfg!(test) { Duration::from_secs(1) } else { Duration::from_secs(2) };
/// A ready file waits this long for its proper title; usually it is saved.
const TITLE_LIMIT: Duration = Duration::from_secs(2);
/// Long enough for a search that asks nobody.
const IN_MEMORY: Duration = Duration::from_millis(60);
const BACKGROUND_LIMIT: Duration = Duration::from_secs(180);
/// Shown cards plus the ones kept only for when those cannot play.
const KEPT: usize = 20;

#[derive(Default)]
pub struct State {
    searches: Searches,
}

#[derive(Clone, Debug)]
pub struct Choice {
    pub target: Target,
    pub title: Title,
    pub candidate: Candidate,
    pub list_id: String,
    pub rank: u32,
}

/// One person's view of a title: the cards first, then the spare choices.
#[derive(Default)]
struct List {
    choices: Vec<Choice>,
    shown: usize,
}

/// The choice behind a play address. The caller must still ask
/// `people::may_open` for the person who plays it.
pub fn choice(app: &App, id: &str) -> Option<Choice> {
    choices::by_id(app, id)
}

/// The next choices of the same list, for when this one cannot play. Never a
/// card above the chosen one: it may have been skipped on purpose.
pub fn alternatives(app: &App, choice: &Choice) -> Vec<Choice> {
    let mut later = choices::after(app, choice);
    // One may have been measured since the list was shown.
    let mut candidates: Vec<Candidate> = later.iter().map(|c| c.candidate.clone()).collect();
    measure::apply(app, &choice.target, &mut candidates);
    for (other, candidate) in later.iter_mut().zip(candidates) {
        other.candidate = candidate;
    }
    later.retain(|c| rules::may_replace(choice, c));
    if !later.is_empty() {
        let avoid = choices::avoided(app, &choice.target);
        later.retain(|c| !avoid.holds(&c.candidate, names::same_upload_key));
    }
    later
}

/// Other uploads than the list held, for when nothing in it can stand in: the
/// list may have missed a slow indexer. By now that one has answered.
pub async fn look_again(app: &App, viewer: &Viewer, choice: &Choice) -> Vec<Choice> {
    let mut found = ranked(app, viewer, &choice.target, false).await.unwrap_or_default();
    found.retain(|c| c.candidate.release.upload_key() != choice.candidate.release.upload_key() && rules::may_replace(choice, c));
    // Their addresses are used by whoever goes on watching.
    if choices::save(app, &found, false) { found } else { Vec::new() }
}

/// Fast when something is ready; never waits longer than the TV allows.
pub async fn list(app: &App, viewer: &Viewer, target: &Target) -> Vec<Card> {
    if !people::may_open(app, viewer.person.profile, target) {
        return Vec::new();
    }
    if let Some(text) = live::refusal(app, viewer, target) {
        return vec![message_card(viewer, text)];
    }
    let started = Instant::now();
    let search = start(app, target);
    let local = local_files(app, target).await;
    let early = if search.succeeded() { None } else { early(app, viewer, target, &local, started).await };
    // On its own task: it saves the whole list even when the person got the
    // early one or closed the page.
    let full = tokio::spawn(full_list(app.clone(), viewer.clone(), target.clone(), search.clone(), local));
    let list = match early {
        None => any(full).await,
        Some(early) => full_or_early(full, early.at, early_list(app, viewer, target, &search, early)).await,
    };
    render(viewer, target, &list.unwrap_or_default())
}

fn render(viewer: &Viewer, target: &Target, list: &List) -> Vec<Card> {
    let Some(first) = list.choices.first() else { return Vec::new() };
    let shown: Vec<Candidate> = list.choices[..list.shown].iter().map(|c| c.candidate.clone()).collect();
    cards::cards(viewer, target, &first.title, &shown)
}

/// Players show no errors, so the reason is a card that plays a short video.
pub fn message_card(viewer: &Viewer, text: String) -> Card {
    Card {
        name: "Media Manager".into(),
        title: text,
        url: format!("{}/besked", viewer.base_url),
        hints: serde_json::json!({ "notWebReady": false }),
    }
}

/// The full list when it is there in time, else what can start now. `Err`: the
/// list was made without the search, which failed.
async fn full_or_early<T>(mut full: JoinHandle<Result<T, T>>, until: Instant, early: impl Future<Output = Option<T>>) -> Option<T> {
    match timeout_at(until, &mut full).await {
        Ok(Ok(Ok(done))) => Some(done),
        Ok(Ok(Err(poor))) => early.await.or(Some(poor)),
        Ok(Err(_)) => early.await,
        Err(_) => match early.await {
            Some(list) => Some(list),
            None => any(full).await,
        },
    }
}

async fn any<T>(full: JoinHandle<Result<T, T>>) -> Option<T> {
    full.await.ok().map(|list| list.unwrap_or_else(|poor| poor))
}

/// What can be shown before the search is done.
struct Early {
    /// Of the last search, when its answer is in here.
    title: Option<Title>,
    candidates: Vec<Candidate>,
    /// Can the upload to prepare be chosen from this?
    whole: bool,
    /// The search may be first until then.
    at: Instant,
}

/// The last search's answer with what is ready now, else the ready files alone.
async fn early(app: &App, viewer: &Viewer, target: &Target, local: &[Candidate], started: Instant) -> Option<Early> {
    let children = viewer.person.profile.children();
    let (worker, wanted, files) = (app.clone(), target.clone(), local.to_vec());
    let saved = tokio::task::spawn_blocking(move || {
        let search::Saved { title, candidates, whole } = search::saved(&worker, &wanted)?;
        Some((title, combine(&worker, &wanted, files, candidates), whole))
    });
    if let Ok(Some((title, candidates, whole))) = saved.await
        && (!needs_danish(viewer, whole) || rules::good_for_children(&candidates))
    {
        // A search whose answers are all in memory is there in a moment.
        return Some(Early { title: Some(title), candidates, whole, at: Instant::now() + IN_MEMORY });
    }
    let (candidates, delay) = rules::early_answer(children, local)?;
    Some(Early { title: None, candidates, whole: false, at: started + delay })
}

/// Must an early list have Danish speech in it? For a child always. For an adult
/// who asked for it, an answer from every indexer is good enough without.
fn needs_danish(viewer: &Viewer, whole: bool) -> bool {
    viewer.person.profile.children() || !whole && viewer.person.language == "danish_audio"
}

async fn early_list(app: &App, viewer: &Viewer, target: &Target, search: &Search, early: Early) -> Option<List> {
    let rank = |title: &Title, candidates| cards::rank_all(viewer, target, title, candidates);
    let known = early.title.is_some();
    let list = match early.title {
        // Its own addresses: the full list puts the same uploads in another
        // order, and what plays instead of a card follows the order shown.
        Some(title) => arrange(target, &title, &mut Ids::default(), early.candidates, |c| rank(&title, c)),
        None => {
            let title = timeout(TITLE_LIMIT, search.title()).await.ok().flatten();
            let title = title.map_or_else(|| named_after(&early.candidates), |t| (*t).clone());
            search.with_ids(viewer, |ids| arrange(target, &title, ids, early.candidates, |c| rank(&title, c)))
        }
    };
    // The upload with Danish speech can be one this TV does not show.
    let shown: Vec<Candidate> = list.choices[..list.shown].iter().map(|c| c.candidate.clone()).collect();
    if known && needs_danish(viewer, early.whole) && !rules::good_for_children(&shown) {
        return None;
    }
    // The full list may have been saved this moment; it knows the order better.
    if list.shown == 0 || !choices::save(app, &list.choices, false) {
        return None;
    }
    if early.whole {
        nightly::list_opened(app, viewer, &list.choices);
    }
    Some(list)
}

async fn full_list(app: App, viewer: Viewer, target: Target, search: Arc<Search>, local: Vec<Candidate>) -> Result<List, List> {
    let found = search.found().await;
    let title = search.title().await.map_or_else(|| named_after(&local), |t| (*t).clone());
    let all = combine(&app, &target, local, found.as_ref().map(|f| f.candidates.clone()).unwrap_or_default());
    let list = search.with_ids(&viewer, |ids| arrange(&target, &title, ids, all, |c| cards::rank_all(&viewer, &target, &title, c)));
    if !choices::save(&app, &list.choices, true) {
        // Its addresses would not play.
        return Err(List::default());
    }
    // A list that misses a slow indexer can miss the Danish upload: preparing
    // from it could be the wrong file.
    let Some(found) = found else { return Err(list) };
    // Nothing, and an indexer did not answer: that is no answer either.
    if list.choices.is_empty() && !found.complete {
        return Err(list);
    }
    if found.settled {
        nightly::list_opened(&app, &viewer, &list.choices);
    } else if let Some(best) = list.choices.first() {
        let best = names::same_upload_key(&best.candidate.release.name);
        tokio::spawn(prepare_when_whole(app, viewer, target, title, best));
    }
    Ok(list)
}

/// A slow indexer has answered: prepare from the whole list, but only when the
/// first card the person saw is still the best one. Another is not on their TV.
async fn prepare_when_whole(app: App, viewer: Viewer, target: Target, title: Title, best: String) {
    search::finish(&app, &target, &title).await;
    let Ok(choices) = ranked(&app, &viewer, &target, true).await else { return };
    if choices.first().is_some_and(|c| !best.is_empty() && names::same_upload_key(&c.candidate.release.name) == best) {
        nightly::list_opened(&app, &viewer, &choices);
    }
}

/// Ranked choices without cards, for the preparations: `ready` and `measured`
/// are filled in and avoided uploads left out. They are not saved. In the
/// background the last whole search answer will do: a person sees the same one.
/// An error means the search failed and nothing is ready either.
pub async fn ranked(app: &App, viewer: &Viewer, target: &Target, background: bool) -> Result<Vec<Choice>> {
    if !people::may_open(app, viewer.person.profile, target) {
        return Ok(Vec::new());
    }
    // A background search is slow on purpose, so a person must never wait for
    // it: it uses a shared search but does not start one. One that ended before
    // every indexer had answered says less than what is known by now.
    let shared = if background { app.streams.searches.open(target).filter(|s| !s.cut_short()) } else { Some(start(app, target)) };
    let local = local_files(app, target).await;
    let answer = match &shared {
        Some(search) => match (search.title().await, search.found().await) {
            (Some(title), Some(found)) => Ok(((*title).clone(), found)),
            _ => Err(anyhow::anyhow!("the search failed")),
        },
        None => timeout(BACKGROUND_LIMIT, async {
            let (worker, wanted) = (app.clone(), target.clone());
            let saved = tokio::task::spawn_blocking(move || search::saved(&worker, &wanted)).await?;
            if let Some(search::Saved { title, candidates, .. }) = saved.filter(|s| s.whole) {
                return Ok((title, Arc::new(search::Found { candidates, loading: false, settled: true, complete: true })));
            }
            let title = meta::title(app, target).await?;
            let found = search::find(app, target, &title, true).await?;
            Ok((title, Arc::new(found)))
        })
        .await
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the search took too long"))),
    };
    let (title, found) = match answer {
        Ok((title, found)) => (title, Some(found)),
        Err(error) if local.is_empty() => return Err(error),
        Err(_) => (named_after(&local), None),
    };
    let all = combine(app, target, local, found.map(|f| f.candidates.clone()).unwrap_or_default());
    let rank = |c| cards::rank_all(viewer, target, &title, c);
    let list = match &shared {
        Some(search) => search.with_ids(viewer, |ids| arrange(target, &title, ids, all, rank)),
        None => arrange(target, &title, &mut Ids::default(), all, rank),
    };
    Ok(list.choices)
}

fn start(app: &App, target: &Target) -> Arc<Search> {
    let (a, t) = (app.clone(), target.clone());
    let (b, u) = (app.clone(), target.clone());
    app.streams.searches.start(target, async move { meta::title(&a, &t).await }, move |title| async move {
        let found = search::find(&b, &u, &title, false).await?;
        if found.loading {
            tokio::spawn(async move { search::finish(&b, &u, &title).await });
        }
        Ok(found)
    })
}

/// A ready file is shown even when nobody could say what the title is called.
fn named_after(files: &[Candidate]) -> Title {
    let Some(file) = files.first() else { return Title::default() };
    let name = if file.facts.title.is_empty() { &file.release.name } else { &file.facts.title };
    Title { name: name.clone(), year: file.facts.year.unwrap_or(0), ..Default::default() }
}

/// What can start at once, with its measurements.
async fn local_files(app: &App, target: &Target) -> Vec<Candidate> {
    let target = target.clone();
    let work = altmount::aside(app, move |app| {
        let mut files = altmount::ready_for(app, &target);
        files.extend(library::find(app, &target));
        let avoid = choices::avoided(app, &target);
        files.retain(|c| !avoid.holds(c, names::same_upload_key));
        measure::apply(app, &target, &mut files);
        files
    });
    match timeout(LOCAL_LIMIT, work).await {
        Ok(Some(files)) => files,
        _ => {
            tracing::warn!("prepared files could not be read in time");
            Vec::new()
        }
    }
}

fn combine(app: &App, target: &Target, local: Vec<Candidate>, mut found: Vec<Candidate>) -> Vec<Candidate> {
    // Uploads can have died since the search, which is kept for minutes.
    let avoid = choices::avoided(app, target);
    found.retain(|c| !avoid.holds(c, names::same_upload_key));
    measure::apply(app, target, &mut found);
    merge(local, found, names::same_upload_key)
}

/// A ready file stands for the same upload in the search.
fn merge(mut local: Vec<Candidate>, found: Vec<Candidate>, key: impl Fn(&str) -> String) -> Vec<Candidate> {
    if found.is_empty() {
        return local;
    }
    let keys: Vec<String> = local.iter().map(|c| key(&c.release.name)).collect();
    for candidate in found {
        let name = key(&candidate.release.name);
        match keys.iter().position(|k| !k.is_empty() && *k == name) {
            Some(at) => local[at].sources = local[at].sources.max(candidate.sources),
            None => local.push(candidate),
        }
    }
    local
}

/// What the TV shows, and behind it what can still play when none of that can.
fn arrange(
    target: &Target,
    title: &Title,
    ids: &mut Ids,
    mut candidates: Vec<Candidate>,
    rank: impl FnOnce(Vec<Candidate>) -> Ranking,
) -> List {
    ids.assign(&mut candidates);
    let Ranking { shown, rest } = rank(candidates);
    let count = shown.len();
    let choices = shown.into_iter().chain(rest).take(KEPT.max(count)).zip(1..);
    let choice = |(candidate, rank)| Choice { target: target.clone(), title: title.clone(), candidate, list_id: ids.list.clone(), rank };
    List { choices: choices.map(choice).collect(), shown: count }
}
