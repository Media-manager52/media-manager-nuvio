//! One search per title at a time, shared by everybody who opens it and kept
//! for a short while. It goes on when the person who started it leaves.
use std::{
    collections::HashMap,
    future::Future,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use anyhow::Result;
use tokio::{sync::watch, task::JoinHandle, time::Instant};
use uuid::Uuid;

use crate::{
    model::{Candidate, Profile, Target, Title, Viewer},
    search::Found,
};

const LIMIT: Duration = Duration::from_secs(45);
const KEEP: Duration = Duration::from_secs(5 * 60);
/// An indexer that failed is left alone for about this long anyway.
const KEEP_INCOMPLETE: Duration = Duration::from_secs(90);
/// The slow indexer has most often answered at the next look, and what the
/// others said is kept by `search`: looking again costs no request.
const KEEP_LOADING: Duration = Duration::from_secs(3);
const KEEP_EMPTY: Duration = Duration::from_secs(30);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The ids of one list, so an upload keeps its address while the list is kept.
pub struct Ids {
    pub list: String,
    uploads: HashMap<String, String>,
}

impl Default for Ids {
    fn default() -> Self {
        Ids { list: Uuid::new_v4().to_string(), uploads: HashMap::new() }
    }
}

impl Ids {
    pub fn assign(&mut self, candidates: &mut [Candidate]) {
        for c in candidates {
            let upload = if c.library || c.release.guid.is_empty() {
                format!("file\0{}\0{}", c.ready.as_deref().unwrap_or_default(), c.release.name)
            } else {
                c.release.upload_key()
            };
            c.id = self.uploads.entry(upload).or_insert_with(|| Uuid::new_v4().to_string()).clone();
        }
    }
}

/// Each person has their own addresses: what plays instead of a dead upload
/// must not change under another person. Other settings give another order.
type View = (String, Profile, Option<bool>, String, String);

#[derive(Default)]
struct Progress {
    title: Option<Arc<Title>>,
    end: Option<End>,
}

struct End {
    /// None: the search failed.
    found: Option<Arc<Found>>,
    until: Instant,
}

pub struct Search {
    progress: watch::Receiver<Progress>,
    worker: JoinHandle<()>,
    lists: Mutex<HashMap<View, Ids>>,
}

impl Search {
    /// None when nobody knows the title.
    pub async fn title(&self) -> Option<Arc<Title>> {
        let mut progress = self.progress.clone();
        progress.wait_for(|p| p.title.is_some() || p.end.is_some()).await.ok()?.title.clone()
    }

    /// None when the search failed.
    pub async fn found(&self) -> Option<Arc<Found>> {
        let mut progress = self.progress.clone();
        progress.wait_for(|p| p.end.is_some()).await.ok()?.end.as_ref()?.found.clone()
    }

    /// Its answer is there now, and is not empty only because an indexer failed.
    pub fn succeeded(&self) -> bool {
        let good = |found: &Arc<Found>| found.complete || !found.candidates.is_empty();
        self.progress.borrow().end.as_ref().is_some_and(|end| end.found.as_ref().is_some_and(good))
    }

    /// It ended while an indexer was still answering.
    pub fn cut_short(&self) -> bool {
        self.progress.borrow().end.as_ref().is_some_and(|end| end.found.as_ref().is_some_and(|found| found.loading))
    }

    pub fn with_ids<T>(&self, viewer: &Viewer, use_ids: impl FnOnce(&mut Ids) -> T) -> T {
        let p = &viewer.person;
        let view = (p.id.clone(), p.profile, p.dolby_vision, p.device.clone(), p.language.clone());
        use_ids(lock(&self.lists).entry(view).or_default())
    }

    fn usable(&self) -> bool {
        match &self.progress.borrow().end {
            Some(end) => end.found.is_some() && end.until > Instant::now(),
            None => !self.worker.is_finished(),
        }
    }
}

#[derive(Default)]
pub struct Searches(Mutex<HashMap<Target, Arc<Search>>>);

impl Searches {
    /// A running or recent search, without starting one.
    pub fn open(&self, target: &Target) -> Option<Arc<Search>> {
        lock(&self.0).get(target).filter(|s| s.usable()).cloned()
    }

    pub fn start<W>(
        &self,
        target: &Target,
        title: impl Future<Output = Result<Title>> + Send + 'static,
        find: impl FnOnce(Title) -> W + Send + 'static,
    ) -> Arc<Search>
    where
        W: Future<Output = Result<Found>> + Send,
    {
        let mut searches = lock(&self.0);
        if let Some(search) = searches.get(target).filter(|s| s.usable()) {
            return search.clone();
        }
        searches.retain(|_, s| s.usable());
        let (tell, progress) = watch::channel(Progress::default());
        let id = target.stremio_id();
        let worker = tokio::spawn(async move {
            let work = async {
                let title = title.await?;
                tell.send_modify(|p| p.title = Some(Arc::new(title.clone())));
                find(title).await
            };
            let outcome = tokio::time::timeout(LIMIT, work).await.unwrap_or_else(|_| Err(anyhow::anyhow!("took too long")));
            let end = match outcome {
                Ok(found) => {
                    let keep = match () {
                        _ if found.loading => KEEP_LOADING,
                        _ if found.candidates.is_empty() => KEEP_EMPTY,
                        _ if !found.complete => KEEP_INCOMPLETE,
                        _ => KEEP,
                    };
                    End { found: Some(Arc::new(found)), until: Instant::now() + keep }
                }
                Err(error) => {
                    tracing::warn!(title = %id, "search failed: {error:#}");
                    End { found: None, until: Instant::now() }
                }
            };
            tell.send_modify(|p| p.end = Some(end));
        });
        let search = Arc::new(Search { progress, worker, lists: Mutex::default() });
        searches.insert(target.clone(), search.clone());
        search
    }
}

#[cfg(test)]
impl Search {
    pub fn kept_for(&self) -> Option<Duration> {
        self.progress.borrow().end.as_ref().map(|e| e.until.saturating_duration_since(Instant::now()))
    }
}
