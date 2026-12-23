//! `/stream`: puts library, prepared files and search together into cards.
mod ahead;
mod choices;
mod rules;
mod searches;
#[cfg(test)]
mod tests;

use std::{future::Future, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use tokio::{
    task::JoinHandle,
    time::{Instant, timeout, timeout_at},
};

use searches::{Ids, Search, Searches};

use crate::{
    altmount,
    app::App,
    cards, library, measure, meta,
    model::{Candidate, Card, Target, Title, Viewer},
    names, people,
    playback::live,
    search, sports,
};

/// AltMount's folder is a network mount: a hanging one must not hold the TV.
const LOCAL_LIMIT: Duration = Duration::from_secs(2);
/// A ready file waits this long for its proper title; usually it is saved.
const TITLE_LIMIT: Duration = Duration::from_secs(2);
const BACKGROUND_LIMIT: Duration = Duration::from_secs(180);
/// Shown cards plus the ones kept only for when those cannot play.
const KEPT: usize = 20;

#[derive(Default)]
pub struct State {
    searches: Searches,
    ahead: ahead::State,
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
    later.retain(|c| rules::may_replace(choice, c));
    if !later.is_empty() {
        let avoid = choices::avoided(app, &choice.target);
        later.retain(|c| !avoid.holds(&c.candidate, names::same_upload_key));
    }
    later
}

/// Fast when something is ready; never waits longer than the TV allows.
pub async fn list(app: &App, viewer: &Viewer, target: &Target) -> Vec<Card> {
    if !people::may_open(app, viewer.person.profile, target) {
        return Vec::new();
    }
    if let Some(text) = live::refusal(app, viewer, target) {
        return vec![refusal_card(viewer, text)];
    }
    let started = Instant::now();
    let search = start(app, target);
    let local = local_files(app, target).await;
    let early = if search.finished() { None } else { rules::early_answer(viewer.person.profile.children(), &local) };
    // On its own task: it saves the whole list even when the person got the
    // ready files first or closed the page.
    let full = tokio::spawn(full_list(app.clone(), viewer.clone(), target.clone(), search.clone(), local));
    let list = match early {
        None => full.await.ok(),
        Some((ready, delay)) => full_or_early(full, started + delay, early_list(app, viewer, target, &search, ready)).await,
    };
    let list = list.unwrap_or_default();
    let mut cards: Vec<Card> = list.choices[..list.shown].iter().map(|c| cards::card(viewer, target, &c.title, &c.candidate)).collect();
    mark_first(&mut cards);
    cards
}

/// Players show no errors, so the reason is a card that plays a short video.
fn refusal_card(viewer: &Viewer, text: String) -> Card {
    Card {
        name: "Media Manager".into(),
        title: text,
        url: format!("{}/besked", viewer.base_url),
        hints: serde_json::json!({ "notWebReady": false }),
    }
}

/// Only the place in the finished list decides which card is the first choice.
fn mark_first(cards: &mut [Card]) {
    const FIRST: &str = "▶ Førstevalg";
    if let Some(card) = cards.first_mut().filter(|c| !c.name.contains(FIRST)) {
        card.name = if card.name.is_empty() { FIRST.into() } else { format!("{FIRST} · {}", card.name) };
    }
}

/// The full list when it is there in time, else what can start now.
async fn full_or_early<T>(mut full: JoinHandle<T>, until: Instant, early: impl Future<Output = Option<T>>) -> Option<T> {
    if let Ok(done) = timeout_at(until, &mut full).await {
        return done.ok();
    }
    match early.await {
        Some(list) => Some(list),
        None => full.await.ok(),
    }
}

async fn early_list(app: &App, viewer: &Viewer, target: &Target, search: &Search, ready: Vec<Candidate>) -> Option<List> {
    let title = timeout(TITLE_LIMIT, search.title()).await.ok().flatten();
    let title = title.map_or_else(|| named_after(&ready), |t| (*t).clone());
    let list = search.with_ids(viewer, |ids| arrange(target, &title, ids, ready, |c| cards::rank(viewer, target, &title, c)));
    // The full list may have been saved this moment; it knows the order better.
    (list.shown > 0 && choices::save(app, &list.choices, false)).then_some(list)
}

async fn full_list(app: App, viewer: Viewer, target: Target, search: Arc<Search>, local: Vec<Candidate>) -> List {
    let found = search.found().await;
    let title = search.title().await.map_or_else(|| named_after(&local), |t| (*t).clone());
    let all = combine(&app, &target, local, found.as_deref());
    let list = search.with_ids(&viewer, |ids| arrange(&target, &title, ids, all, |c| cards::rank(&viewer, &target, &title, c)));
    if !choices::save(&app, &list.choices, true) {
        // Its addresses would not play.
        return List::default();
    }
    // A list that misses a slow indexer can miss the Danish upload: preparing
    // its first card could be the wrong file.
    if found.is_some_and(|f| f.complete) {
        ahead::prepare(&app, &viewer, &target, &list.choices);
    }
    list
}

/// Ranked choices without cards, for the nightly preparation. They are not
/// saved. An error means the search failed and nothing is ready either.
pub async fn ranked(app: &App, viewer: &Viewer, target: &Target, background: bool) -> Result<Vec<Choice>> {
    if !people::may_open(app, viewer.person.profile, target) {
        return Ok(Vec::new());
    }
    // A background search is slow on purpose, so a person must never wait for
    // it: it uses a shared search but does not start one.
    let shared = if background { app.streams.searches.open(target) } else { Some(start(app, target)) };
    let local = local_files(app, target).await;
    let answer = match &shared {
        Some(search) => match (search.title().await, search.found().await) {
            (Some(title), Some(found)) => Ok(((*title).clone(), found)),
            _ => Err(anyhow::anyhow!("the search failed")),
        },
        None => timeout(BACKGROUND_LIMIT, async {
            let title = title(app, target).await?;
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
    let all = combine(app, target, local, found.as_deref());
    let rank = |c| cards::rank(viewer, target, &title, c);
    let list = match &shared {
        Some(search) => search.with_ids(viewer, |ids| arrange(target, &title, ids, all, rank)),
        None => arrange(target, &title, &mut Ids::default(), all, rank),
    };
    Ok(list.choices)
}

fn start(app: &App, target: &Target) -> Arc<Search> {
    let (a, t) = (app.clone(), target.clone());
    let (b, u) = (app.clone(), target.clone());
    app.streams.searches.start(
        target,
        async move { title(&a, &t).await },
        move |title| async move { search::find(&b, &u, &title, false).await },
    )
}

async fn title(app: &App, target: &Target) -> Result<Title> {
    if target.id.starts_with("ufc:") || target.id.starts_with("boxing:") || target.id.starts_with("wrestling:") {
        return sports::title(app, target).await.context("unknown event");
    }
    meta::title(app, target).await
}

/// A ready file is shown even when nobody could say what the title is called.
fn named_after(files: &[Candidate]) -> Title {
    let Some(file) = files.first() else { return Title::default() };
    let name = if file.facts.title.is_empty() { &file.release.name } else { &file.facts.title };
    Title { name: name.clone(), year: file.facts.year.unwrap_or(0), ..Default::default() }
}

/// What can start at once, with its measurements.
async fn local_files(app: &App, target: &Target) -> Vec<Candidate> {
    let (app, target) = (app.clone(), target.clone());
    let work = tokio::task::spawn_blocking(move || {
        let mut files = altmount::ready_for(&app, &target);
        files.extend(library::find(&app, &target));
        let avoid = choices::avoided(&app, &target);
        files.retain(|c| !avoid.holds(c, names::same_upload_key));
        measure::apply(&app, &target, &mut files);
        files
    });
    match timeout(LOCAL_LIMIT, work).await {
        Ok(Ok(files)) => files,
        _ => {
            tracing::warn!("prepared files could not be read in time");
            Vec::new()
        }
    }
}

fn combine(app: &App, target: &Target, local: Vec<Candidate>, found: Option<&search::Found>) -> Vec<Candidate> {
    let mut found = found.map(|f| f.candidates.clone()).unwrap_or_default();
    // Uploads can have died since the search, which is kept for minutes.
    let avoid = choices::avoided(app, target);
    found.retain(|c| !avoid.holds(c, names::same_upload_key));
    measure::apply(app, target, &mut found);
    merge(local, found, names::same_upload_key)
}

/// A ready file stands for the same upload in the search.
fn merge(mut local: Vec<Candidate>, found: Vec<Candidate>, key: impl Fn(&str) -> String) -> Vec<Candidate> {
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

/// Ranks for the TV, then ranks what was left out as the last ways to play.
fn arrange(
    target: &Target,
    title: &Title,
    ids: &mut Ids,
    mut rest: Vec<Candidate>,
    rank: impl Fn(Vec<Candidate>) -> Vec<Candidate>,
) -> List {
    ids.assign(&mut rest);
    let mut list = List::default();
    while !rest.is_empty() && list.choices.len() < KEPT {
        let next = rank(rest.clone());
        if next.is_empty() {
            break;
        }
        rest.retain(|c| next.iter().all(|n| n.id != c.id));
        for candidate in next {
            let rank = list.choices.len() as u32 + 1;
            list.choices.push(Choice { target: target.clone(), title: title.clone(), candidate, list_id: ids.list.clone(), rank });
        }
        if list.shown == 0 {
            list.shown = list.choices.len();
        }
    }
    list
}
