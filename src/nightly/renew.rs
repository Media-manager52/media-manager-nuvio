//! Searches ahead, day and night, for the titles in the catalogs, so their
//! lists open at once.
use std::{
    collections::{HashMap, HashSet},
    sync::atomic::Ordering::Relaxed,
    time::Duration,
};

use chrono::{Datelike, Utc};
use chrono_tz::Europe::Copenhagen;
use tokio::{
    task::JoinSet,
    time::{sleep, timeout},
};

use super::plan;
use crate::{
    app::App,
    catalog::{data, personal},
    db::now,
    indexers::budget,
    meta,
    model::Target,
    search,
};

/// Titles at a time. Each indexer still gets one request at a time with its
/// own pause, and people always go first.
const TOGETHER: usize = 8;
/// While the night's work needs the same queues.
const TOGETHER_AT_NIGHT: usize = 2;
/// Then the order is made again: people have watched something meanwhile.
const ROUND: usize = 60;
const LONGEST: Duration = Duration::from_secs(300);
/// Nothing to do, or an indexer that is pausing or has done enough today.
const PAUSE: Duration = Duration::from_secs(2 * 60);
/// A title that gave no good answer is left alone this long.
const TRY_AGAIN: i64 = 20 * 3600;

/// Somebody who looks at the rows soon opens a list, and then no indexer may be
/// busy with this: a list without its answer misses uploads.
const SOMEBODY_HERE: i64 = 90;

pub fn somebody_browses(app: &App) {
    app.nightly.browsed_at.store(now(), Relaxed);
}

async fn until_nobody_browses(app: &App) {
    loop {
        let left = app.nightly.browsed_at.load(Relaxed) + SOMEBODY_HERE - now();
        if left <= 0 {
            return;
        }
        sleep(Duration::from_secs(left.min(SOMEBODY_HERE) as u64)).await;
    }
}

/// Start it once with `tokio::spawn`.
pub async fn searches_forever(newest: App) {
    let mut tried: HashMap<Target, i64> = HashMap::new();
    loop {
        let app = newest.current();
        tried.retain(|_, at| *at > now() - TRY_AGAIN);
        let titles = if may_search(&app) { titles(&app, &tried).await } else { Vec::new() };
        // On its own task: a crash must not end the loop.
        let asked = tokio::spawn(round(app.clone(), titles)).await.unwrap_or_default();
        let nothing_new = asked.is_empty();
        // Also one with an answer that did not become fresh, as when an indexer
        // was away: else it is asked for again at once, for ever.
        let fresh = fresh(&app).await;
        let stale: Vec<Target> = asked.into_iter().filter(|target| !fresh.contains(&key(target))).collect();
        tried.extend(stale.into_iter().map(|target| (target, now())));
        if nothing_new {
            sleep(PAUSE).await;
        }
    }
}

fn may_search(app: &App) -> bool {
    plan::may_search_ahead(&app.config.indexers, &budget::usage(app), now())
}

async fn fresh(app: &App) -> HashSet<(String, String)> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || search::fresh_answers(&app)).await.unwrap_or_default()
}

fn key(target: &Target) -> (String, String) {
    (target.kind.as_str().into(), target.stremio_id())
}

/// The titles that were asked for.
async fn round(app: App, titles: Vec<Target>) -> Vec<Target> {
    let (mut running, mut answers) = (JoinSet::new(), Vec::new());
    for target in titles {
        let night = app.nightly.running.try_lock().is_err();
        while running.len() >= if night { TOGETHER_AT_NIGHT } else { TOGETHER } {
            answers.extend(running.join_next().await.and_then(Result::ok));
        }
        until_nobody_browses(&app).await;
        if !may_search(&app) {
            break;
        }
        let app = app.clone();
        running.spawn(async move {
            let found = timeout(LONGEST, search_for(&app, &target)).await.unwrap_or(false);
            (target, found)
        });
    }
    while let Some(answer) = running.join_next().await {
        answers.extend(answer.ok());
    }
    if !answers.is_empty() {
        tracing::info!(titles = answers.len(), found = answers.iter().filter(|(_, found)| *found).count(), "searched ahead");
    }
    answers.into_iter().map(|(target, _)| target).collect()
}

/// The next titles without a fresh answer, the likeliest first.
async fn titles(app: &App, tried: &HashMap<Target, i64>) -> Vec<Target> {
    let month = Utc::now().with_timezone(&Copenhagen).month();
    let mut parts = vec![personal::likely_tonight(app).await];
    let worker = app.clone();
    let rows = tokio::task::spawn_blocking(move || {
        let catalogs = super::catalogs(&worker).0;
        catalogs.iter().map(|(p, rows)| plan::to_search(rows, &data::current(&worker, *p), month).into_iter()).collect::<Vec<_>>()
    });
    let mut rows = rows.await.unwrap_or_default();
    for _ in 0..plan::SEARCH_PARTS {
        parts.extend(rows.iter_mut().filter_map(Iterator::next));
    }
    let (fresh, mut seen) = (fresh(app).await, HashSet::new());
    let wanted = |target: &Target| !tried.contains_key(target) && !fresh.contains(&key(target)) && seen.insert(target.clone());
    parts.into_iter().flatten().filter(wanted).take(ROUND).collect()
}

async fn search_for(app: &App, target: &Target) -> bool {
    let Ok(title) = meta::title(app, target).await else { return false };
    // `find` saves the answer. It waits for every indexer, so no list has to.
    search::find(app, target, &title, true).await.is_ok_and(|found| !found.candidates.is_empty() && !found.loading)
}
