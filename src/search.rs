//! Asks every indexer at once and gives the uploads that really are the title.
//!
//! Each indexer's answer is its own task that nobody can cancel. Everybody who
//! asks for the same target watches the same tasks, and an answer that came too
//! late for one list is simply there for the next.
mod merge;
#[cfg(test)]
mod tests;

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use anyhow::{Result, bail};
use futures::FutureExt;
use tokio::{sync::watch, time::Instant};

use merge::Upload;

use crate::{
    app::App,
    config::Indexer,
    indexers, matching,
    model::{Candidate, Kind, Release, Target, Title},
    names,
};

/// Uploads kept from one indexer, and choices in one answer.
const MOST: usize = 300;
const MOST_QUERIES: usize = 512;
const MOST_SEASONS: usize = 200;

struct Limits {
    /// How long a list waits for an indexer once something Danish is found …
    enough: Duration,
    /// … and while nothing Danish is found.
    no_danish: Duration,
    /// OldBoys is slow but the source of Danish speech: always this long.
    oldboys: Duration,
    /// An indexer's whole time, also after the list was answered without it.
    indexer: Duration,
    keep: Duration,
    keep_failure: Duration,
    keep_season: Duration,
}

const LIMITS: Limits = Limits {
    enough: Duration::from_millis(2500),
    no_danish: Duration::from_millis(4500),
    oldboys: Duration::from_secs(3),
    indexer: Duration::from_secs(35),
    keep: Duration::from_secs(5 * 60),
    keep_failure: Duration::from_secs(90),
    keep_season: Duration::from_secs(2 * 60 * 60),
};

#[derive(Default)]
pub struct State(Arc<Mutex<Memory>>);

#[derive(Default)]
struct Memory {
    queries: HashMap<(String, Target), Query>,
    /// Raw answers by indexer, title and season, for the next episodes.
    seasons: HashMap<(String, String, u16), Season>,
}

struct Season {
    releases: Arc<Vec<Release>>,
    since: Instant,
}

/// One indexer asked for one target, running or answered.
#[derive(Clone)]
struct Query {
    started: Instant,
    background: bool,
    answer: watch::Receiver<Option<Answer>>,
}

#[derive(Clone)]
struct Answer {
    at: Instant,
    /// None: the indexer failed or used all its time.
    uploads: Option<Arc<Vec<Upload>>>,
    /// False: more pages are on their way, so the next list asks again. That
    /// costs no request for the pages already here.
    whole: bool,
}

enum Status {
    Running,
    Failed,
    Found { uploads: Arc<Vec<Upload>>, whole: bool },
}

impl Query {
    fn status(&self) -> Status {
        // Asked before reading the answer: a task that ended without one failed.
        let ended = self.answer.has_changed().is_err();
        match &*self.answer.borrow() {
            Some(Answer { uploads: Some(uploads), whole, .. }) => Status::Found { uploads: uploads.clone(), whole: *whole },
            None if !ended => Status::Running,
            _ => Status::Failed,
        }
    }

    fn fresh(&self, limits: &Limits) -> bool {
        let answered = self.answer.borrow().as_ref().map(|a| (a.at, a.uploads.is_some(), a.whole));
        match answered {
            Some((at, true, whole)) => whole && at.elapsed() < limits.keep,
            Some((at, false, _)) => at.elapsed() < limits.keep_failure,
            None => matches!(self.status(), Status::Running),
        }
    }

    /// A background query waits behind people and gives up early, so a person
    /// uses only what it found.
    fn serves(&self, background: bool) -> bool {
        background || !self.background || matches!(self.status(), Status::Found { .. })
    }
}

fn lock(memory: &Mutex<Memory>) -> MutexGuard<'_, Memory> {
    memory.lock().unwrap_or_else(|e| e.into_inner())
}

impl Memory {
    fn make_room(&mut self, limits: &Limits) {
        self.queries.retain(|_, q| q.fresh(limits));
        self.seasons.retain(|_, s| s.since.elapsed() < limits.keep_season);
        while self.queries.len() >= MOST_QUERIES {
            let Some(oldest) = self.queries.iter().min_by_key(|(_, q)| q.started).map(|(key, _)| key.clone()) else { break };
            self.queries.remove(&oldest);
        }
        while self.seasons.len() >= MOST_SEASONS {
            let Some(oldest) = self.seasons.iter().min_by_key(|(_, s)| s.since).map(|(key, _)| key.clone()) else { break };
            self.seasons.remove(&oldest);
        }
    }

    fn add_to_season(&mut self, key: (String, String, u16), found: &[Release]) {
        let season = self.seasons.entry(key).or_insert_with(|| Season { releases: Default::default(), since: Instant::now() });
        let known: HashSet<&str> = season.releases.iter().map(|r| r.guid.as_str()).collect();
        let new: Vec<Release> = found.iter().filter(|r| !known.contains(r.guid.as_str())).cloned().collect();
        Arc::make_mut(&mut season.releases).extend(new);
    }
}

#[derive(Clone, Debug, Default)]
pub struct Found {
    /// Matched, with name facts, same upload merged; not ranked. The ids are
    /// new in every answer, also when the uploads were already known.
    pub candidates: Vec<Candidate>,
    /// False when an indexer was slow, failed or has more pages coming; such a list is kept briefly.
    pub complete: bool,
}

pub async fn find(app: &App, target: &Target, title: &Title, background: bool) -> Result<Found> {
    let sport = merge::is_sport(target, title);
    let asked = |i: &&Indexer| !i.disabled && !(sport && (i.no_sport || i.kind == "oldboys"));
    let indexers: Vec<Indexer> = app.config.indexers.iter().filter(asked).cloned().collect();
    if indexers.is_empty() {
        bail!("no indexer is set up for this title");
    }
    let avoid = merge::Avoid::load(app, target, title)?;
    let usage = indexers::budget::usage(app);
    // Without a download left, an upload cannot be fetched: another indexer's
    // copy must be chosen. (Prepared files do not come from here.)
    let used_up: HashSet<&str> = indexers
        .iter()
        .filter(|i| i.grabs_per_day > 0 && usage.iter().any(|u| u.indexer == i.name && u.grabs_today >= i.grabs_per_day))
        .map(|i| i.name.as_str())
        .collect();
    let now = crate::db::now();
    let resting: HashSet<&str> =
        usage.iter().filter(|u| u.cooling_down_until.is_some_and(|until| until > now)).map(|u| u.indexer.as_str()).collect();

    let ask = {
        let (app, target, title) = (app.clone(), target.clone(), title.clone());
        move |indexer: Indexer| {
            let (app, target, title) = (app.clone(), target.clone(), title.clone());
            async move {
                let releases = indexers::search(&app, &indexer, &target, &title, background).await?;
                let more = indexer.kind == "oldboys" && indexers::oldboys::unfinished(&app, &indexer, &target, &title);
                Ok((releases, !more))
            }
        }
    };
    let read = {
        let (target, title) = (target.clone(), title.clone());
        move |release: &Release| {
            let facts = names::parse(&release.name);
            matching::matches(&target, &title, release, &facts).then(|| Upload {
                key: names::same_upload_key(&release.name),
                release: release.clone(),
                facts,
            })
        }
    };
    let usable = |u: &Upload| !used_up.contains(u.release.indexer.as_str()) && !avoid.covers(u);
    let search = Search { target: target.clone(), background, ask, read };
    let (uploads, complete) = gather(&app.search, &indexers, search, &LIMITS, usable).await?;
    Ok(Found { candidates: merge::merge(uploads, |indexer| resting.contains(indexer)), complete: complete && used_up.is_empty() })
}

/// What to ask for, how to ask one indexer (its uploads, and whether that is
/// all of them), and how to tell the title's uploads.
#[derive(Clone)]
struct Search<A, R> {
    target: Target,
    background: bool,
    ask: A,
    read: R,
}

/// The usable uploads of every indexer that answered in time, in the order of
/// `indexers`, and whether all of them did.
async fn gather<A, F, R>(
    state: &State,
    indexers: &[Indexer],
    search: Search<A, R>,
    limits: &'static Limits,
    usable: impl Fn(&Upload) -> bool,
) -> Result<(Vec<Upload>, bool)>
where
    A: Fn(Indexer) -> F + Clone + Send + 'static,
    F: Future<Output = Result<(Vec<Release>, bool)>> + Send + 'static,
    R: Fn(&Release) -> Option<Upload> + Clone + Send + 'static,
{
    let queries = start(state, indexers, &search, limits);
    loop {
        let mut danish = false;
        let mut running = Vec::new();
        for (indexer, query) in indexers.iter().zip(&queries) {
            match query.status() {
                Status::Running => running.push((indexer, query)),
                Status::Found { uploads, .. } => danish = danish || uploads.iter().any(|u| usable(u) && u.danish()),
                Status::Failed => {}
            }
        }
        let wait = |indexer: &Indexer| match () {
            _ if indexer.kind == "oldboys" => limits.oldboys,
            _ if !danish => limits.no_danish,
            _ => limits.enough,
        };
        // Counted from each query's own start: nobody waits again for an
        // indexer that already kept an earlier list waiting.
        let Some(until) = running.iter().map(|(indexer, query)| query.started + wait(indexer)).max() else { break };
        let next = futures::future::select_all(running.iter().map(|(_, query)| {
            let mut answer = query.answer.clone();
            Box::pin(async move {
                let _ = answer.wait_for(Option::is_some).await;
            })
        }));
        if tokio::time::timeout_at(until, next).await.is_err() {
            break;
        }
    }
    let statuses: Vec<Status> = queries.iter().map(Query::status).collect();
    if statuses.iter().all(|s| matches!(s, Status::Failed)) {
        bail!("no indexer could answer");
    }
    let complete = statuses.iter().all(|s| matches!(s, Status::Found { whole: true, .. }));
    let mut all = Vec::new();
    for status in &statuses {
        if let Status::Found { uploads, .. } = status {
            all.extend(uploads.iter().filter(|u| usable(u)).cloned());
        }
    }
    Ok((all, complete))
}

/// The query of each indexer: the known or running one, else a new one.
fn start<A, F, R>(state: &State, indexers: &[Indexer], search: &Search<A, R>, limits: &'static Limits) -> Vec<Query>
where
    A: Fn(Indexer) -> F + Clone + Send + 'static,
    F: Future<Output = Result<(Vec<Release>, bool)>> + Send + 'static,
    R: Fn(&Release) -> Option<Upload> + Clone + Send + 'static,
{
    let mut memory = lock(&state.0);
    memory.make_room(limits);
    let known: Vec<Option<Query>> = indexers
        .iter()
        .map(|i| memory.queries.get(&(i.name.clone(), search.target.clone())).filter(|q| q.serves(search.background)).cloned())
        .collect();
    // With nothing but failures to show, trying again really tries again.
    let hopeless = known.iter().flatten().all(|q| matches!(q.status(), Status::Failed));
    let mut queries = Vec::new();
    for (indexer, known) in indexers.iter().zip(known) {
        if let Some(query) = known.filter(|_| !hopeless) {
            queries.push(query);
            continue;
        }
        let (send, answer) = watch::channel(None);
        let query = Query { started: Instant::now(), background: search.background, answer };
        memory.queries.insert((indexer.name.clone(), search.target.clone()), query.clone());
        queries.push(query);
        let (memory, indexer, search) = (state.0.clone(), indexer.clone(), search.clone());
        tokio::spawn(async move {
            let name = indexer.name.clone();
            let started = Instant::now();
            // A crash counts as a failure, so the indexer gets the same pause.
            let asking = AssertUnwindSafe(ask_one(&memory, indexer, search)).catch_unwind();
            let answer = match tokio::time::timeout(limits.indexer, asking).await {
                Ok(Ok(Ok((uploads, whole)))) => {
                    tracing::debug!(indexer = name, uploads = uploads.len(), ms = started.elapsed().as_millis() as u64, "indexer answered");
                    Some((Arc::new(uploads), whole))
                }
                Ok(Ok(Err(error))) => {
                    tracing::warn!(indexer = name, %error, "indexer search failed");
                    None
                }
                Ok(Err(_)) => {
                    tracing::error!(indexer = name, "indexer search crashed");
                    None
                }
                Err(_) => {
                    tracing::warn!(indexer = name, "indexer search took too long");
                    None
                }
            };
            let (uploads, whole) = answer.unzip();
            let _ = send.send(Some(Answer { at: Instant::now(), uploads, whole: whole.unwrap_or(false) }));
        });
    }
    queries
}

async fn ask_one<A, F, R>(memory: &Mutex<Memory>, indexer: Indexer, search: Search<A, R>) -> Result<(Vec<Upload>, bool)>
where
    A: Fn(Indexer) -> F,
    F: Future<Output = Result<(Vec<Release>, bool)>>,
    R: Fn(&Release) -> Option<Upload>,
{
    let target = &search.target;
    // OldBoys is asked by name and keeps those pages itself.
    let season =
        (target.kind == Kind::Series && indexer.kind != "oldboys").then(|| (indexer.name.clone(), target.id.clone(), target.season));
    if let Some(key) = &season {
        let known = lock(memory).seasons.get(key).map(|s| s.releases.clone());
        let uploads = read_all(&known.unwrap_or_default(), &search.read);
        if !uploads.is_empty() {
            return Ok((uploads, true));
        }
    }
    let (found, whole) = (search.ask)(indexer).await?;
    if let Some(key) = season {
        lock(memory).add_to_season(key, &found);
    }
    Ok((read_all(&found, &search.read), whole))
}

fn read_all(releases: &[Release], read: &impl Fn(&Release) -> Option<Upload>) -> Vec<Upload> {
    let mut seen = HashSet::new();
    releases
        .iter()
        .filter(|r| !r.password && !merge::full_disc(&r.name) && seen.insert(r.guid.as_str()))
        .filter_map(read)
        .take(MOST)
        .collect()
}
