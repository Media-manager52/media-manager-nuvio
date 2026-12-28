//! Asks every indexer at once and gives the uploads that really are the title.
//!
//! Each indexer's answer is its own task that nobody can cancel. Everybody who
//! asks for the same target watches the same tasks, and an answer that came too
//! late for one list is simply there for the next. (A season's answer is kept for
//! its other episodes by `indexers`.)
mod merge;
mod saved;
#[cfg(test)]
pub mod tests;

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
    model::{Candidate, Release, Target, Title},
    names,
};

/// Uploads kept from one indexer, and choices in one answer.
const MOST: usize = 300;
const MOST_QUERIES: usize = 512;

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
}

impl Limits {
    /// Nobody waits for a background search, and it stands behind people in
    /// each indexer's queue.
    fn longest(&self, background: bool) -> Duration {
        self.indexer * if background { 4 } else { 1 }
    }
}

const LIMITS: Limits = Limits {
    enough: Duration::from_millis(2500),
    no_danish: Duration::from_millis(4500),
    oldboys: Duration::from_secs(3),
    indexer: Duration::from_secs(35),
    keep: Duration::from_secs(5 * 60),
    keep_failure: Duration::from_secs(90),
};

/// For an indexer that has more pages coming.
const LATER: Duration = Duration::from_secs(8);
const LATER_LOOKS: usize = 3;

#[derive(Default)]
pub struct State(Arc<Mutex<Memory>>);

#[derive(Default)]
struct Memory {
    queries: HashMap<(String, Target), Query>,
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
        while self.queries.len() >= MOST_QUERIES {
            let Some(oldest) = self.queries.iter().min_by_key(|(_, q)| q.started).map(|(key, _)| key.clone()) else { break };
            self.queries.remove(&oldest);
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Found {
    /// Matched, with name facts, same upload merged; not ranked. The ids are
    /// new in every answer, also when the uploads were already known.
    pub candidates: Vec<Candidate>,
    /// An indexer is still answering: the next `find` has more.
    pub loading: bool,
    /// All that is missing is older uploads of an episode, from indexers that
    /// did answer: good enough to prepare the best one from.
    pub settled: bool,
    /// Every indexer that can be asked these minutes has answered in full.
    pub complete: bool,
}

/// What an indexer's answer goes through before it is shown: nothing that is
/// known not to work, and no indexer that has no download left.
struct Shown {
    avoid: merge::Avoid,
    used_up: HashSet<String>,
    resting: HashSet<String>,
}

impl Shown {
    fn load(app: &App, target: &Target, title: &Title) -> Result<Shown> {
        let avoid = merge::Avoid::load(app, target, title)?;
        let usage = indexers::budget::usage(app);
        let now = crate::db::now();
        let resting = |u: &&indexers::budget::Usage| u.cooling_down_until.is_some_and(|until| until > now);
        Ok(Shown {
            avoid,
            // Without a download left, an upload cannot be fetched: another
            // indexer's copy must be chosen. (Prepared files do not come from here.)
            used_up: usage.iter().filter(|u| u.no_grabs).map(|u| u.indexer.clone()).collect(),
            resting: usage.iter().filter(resting).map(|u| u.indexer.clone()).collect(),
        })
    }

    fn usable(&self, upload: &Upload) -> bool {
        !self.used_up.contains(&upload.release.indexer) && !self.avoid.covers(upload)
    }

    fn merge(&self, mut uploads: Vec<Upload>) -> Vec<Candidate> {
        uploads.retain(|u| self.usable(u));
        merge::merge(uploads, |indexer| self.resting.contains(indexer))
    }
}

/// The last answer for a title, without what cannot be fetched now.
pub struct Saved {
    pub title: Title,
    pub candidates: Vec<Candidate>,
    /// Every indexer answered then.
    pub whole: bool,
}

/// Asks nobody. None when there is no answer good enough to show.
pub fn saved(app: &App, target: &Target) -> Option<Saved> {
    let saved::Answer { title, mut uploads, whole } = saved::read(app, target)?;
    // The owner may have removed or stopped an indexer since.
    uploads.retain(|u| app.config.indexers.iter().any(|i| i.name == u.release.indexer && !i.disabled));
    let candidates = Shown::load(app, target, &title).ok()?.merge(uploads);
    (!candidates.is_empty()).then_some(Saved { title, candidates, whole })
}

/// Waits for the indexers that were too slow for a list, so that the whole
/// answer is saved. As background work: what must be asked for again stands
/// behind people.
pub async fn finish(app: &App, target: &Target, title: &Title) {
    for _ in 0..LATER_LOOKS {
        if !matches!(look(app, target, title, true, true).await, Ok(Found { loading: true, .. })) {
            return;
        }
        tokio::time::sleep(LATER).await;
    }
}

pub async fn find(app: &App, target: &Target, title: &Title, background: bool) -> Result<Found> {
    look(app, target, title, background, !background).await
}

/// `everyone`: also the indexers that are too small for background work. What
/// they told a person must be in the answer that is saved.
async fn look(app: &App, target: &Target, title: &Title, background: bool, everyone: bool) -> Result<Found> {
    let sport = merge::is_sport(target, title);
    let asked = |i: &&Indexer| !i.disabled && !(sport && (i.no_sport || i.kind == "oldboys"));
    let mut indexers: Vec<Indexer> = app.config.indexers.iter().filter(asked).cloned().collect();
    if !everyone {
        let small: HashSet<String> = indexers::budget::usage(app).into_iter().filter(|u| u.people_only).map(|u| u.indexer).collect();
        if indexers.iter().any(|i| !small.contains(&i.name)) {
            indexers.retain(|i| !small.contains(&i.name));
        }
    }
    if indexers.is_empty() {
        bail!("no indexer is set up for this title");
    }
    let shown = Shown::load(app, target, title)?;
    let oldboys: Vec<Indexer> = indexers.iter().filter(|i| i.kind == "oldboys").cloned().collect();
    let ask = {
        let (app, target, title) = (app.clone(), target.clone(), title.clone());
        move |indexer: Indexer| {
            let (app, target, title) = (app.clone(), target.clone(), title.clone());
            async move {
                let (releases, more) = indexers::search(&app, &indexer, &target, &title, background).await?;
                Ok((releases, !more))
            }
        }
    };
    let read = {
        let (target, title) = (target.clone(), title.clone());
        let oldboys: HashSet<String> = oldboys.iter().map(|i| i.name.clone()).collect();
        move |release: &Release| {
            let facts = names::parse(&release.name);
            let matches = if oldboys.contains(&release.indexer) { matching::matches_oldboys } else { matching::matches };
            matches(&target, &title, release, &facts).then(|| Upload {
                key: names::same_upload_key(&release.name),
                release: release.clone(),
                facts,
            })
        }
    };
    let search = Search { target: target.clone(), background, ask, read };
    let (uploads, gaps) = gather(&app.search, &indexers, search, &LIMITS, |u| shown.usable(u)).await?;
    // One that has used its day adds nothing by being asked again soon.
    let soon = crate::db::now() + LIMITS.keep.as_secs() as i64;
    let away: HashSet<String> = indexers::budget::usage(app)
        .into_iter()
        .filter(|u| {
            let most = indexers.iter().find(|i| i.name == u.indexer).map_or(0, |i| i.searches_per_day);
            u.cooling_down_until.is_some_and(|until| until > soon) || most > 0 && u.searches_today >= most
        })
        .map(|u| u.indexer)
        .collect();
    let complete = !gaps.loading && gaps.failed.iter().all(|name| away.contains(name));
    if !gaps.loading {
        let (app, target, title, uploads, whole) = (app.clone(), target.clone(), title.clone(), uploads.clone(), gaps.failed.is_empty());
        let save = move || saved::write(&app, &target, &title, &uploads, whole);
        if let Ok(Err(error)) = tokio::task::spawn_blocking(save).await {
            tracing::warn!("a search answer could not be saved: {error:#}");
        }
    }
    let settled = !gaps.running && !oldboys.iter().any(|i| indexers::oldboys::unfinished(app, i, target, title));
    Ok(Found { candidates: shown.merge(uploads), loading: gaps.loading, settled, complete })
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

/// What a list lacks.
#[derive(Debug, Default, PartialEq)]
struct Gaps {
    /// An indexer is still answering or has more pages coming.
    loading: bool,
    /// An indexer has not answered at all yet.
    running: bool,
    /// Indexers that gave no answer.
    failed: Vec<String>,
}

/// The uploads of every indexer that answered in time, in the order of
/// `indexers`, and what is missing. Only `usable` ones end the wait.
async fn gather<A, F, R>(
    state: &State,
    indexers: &[Indexer],
    search: Search<A, R>,
    limits: &'static Limits,
    usable: impl Fn(&Upload) -> bool,
) -> Result<(Vec<Upload>, Gaps)>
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
            _ if search.background => limits.longest(true),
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
    let gaps = Gaps {
        loading: statuses.iter().any(|s| matches!(s, Status::Running | Status::Found { whole: false, .. })),
        running: statuses.iter().any(|s| matches!(s, Status::Running)),
        failed: indexers.iter().zip(&statuses).filter(|(_, s)| matches!(s, Status::Failed)).map(|(i, _)| i.name.clone()).collect(),
    };
    let mut all = Vec::new();
    for status in &statuses {
        if let Status::Found { uploads, .. } = status {
            all.extend(uploads.iter().cloned());
        }
    }
    Ok((all, gaps))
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
        let (indexer, search) = (indexer.clone(), search.clone());
        let longest = limits.longest(search.background);
        tokio::spawn(async move {
            let name = indexer.name.clone();
            let started = Instant::now();
            // A crash counts as a failure, so the indexer gets the same pause.
            let asking = AssertUnwindSafe(async move {
                let (releases, whole) = (search.ask)(indexer).await?;
                anyhow::Ok((read_all(&releases, &search.read), whole))
            })
            .catch_unwind();
            let answer = match tokio::time::timeout(longest, asking).await {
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

fn read_all(releases: &[Release], read: &impl Fn(&Release) -> Option<Upload>) -> Vec<Upload> {
    let mut seen = HashSet::new();
    releases.iter().filter(|r| !r.password && !merge::full_disc(r) && seen.insert(r.guid.as_str())).filter_map(read).take(MOST).collect()
}
