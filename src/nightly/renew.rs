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
const TOGETHER: usize = 4;
/// Then the order is made again: people have watched something meanwhile.
const ROUND: usize = 60;
const LONGEST: Duration = Duration::from_secs(300);
const PAUSE: Duration = Duration::from_secs(10 * 60);
/// A title that gave no answer is left alone this long.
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
    let mut tried = HashMap::new();
    loop {
        let app = newest.current();
        tried.retain(|_, at| *at > now() - TRY_AGAIN);
        // On its own task: a crash must not end the loop.
        let titles: Vec<Target> =
            titles(&app).await.into_iter().filter(|t| !tried.contains_key(t) && search::worth_renewing(&app, t)).take(ROUND).collect();
        tried.extend(titles.iter().map(|t| (t.clone(), now())));
        if titles.is_empty() || !matches!(tokio::spawn(round(app, titles)).await, Ok(true)) {
            sleep(PAUSE).await;
        }
    }
}

/// False when an indexer only has the searches left that are for people.
async fn round(app: App, titles: Vec<Target>) -> bool {
    let may_go_on = |app: &App| !app.config.indexers.is_empty() && plan::searches_used(&app.config.indexers, &budget::usage(app)).is_none();
    let (mut running, mut found) = (JoinSet::new(), 0);
    let mut count = |answer: Option<Result<Result<bool, _>, _>>| found += u32::from(matches!(answer, Some(Ok(Ok(true)))));
    for target in titles {
        until_nobody_browses(&app).await;
        if !may_go_on(&app) {
            break;
        }
        if running.len() >= TOGETHER {
            count(running.join_next().await);
        }
        let app = app.clone();
        running.spawn(async move { timeout(LONGEST, search_for(&app, target)).await });
    }
    while !running.is_empty() {
        count(running.join_next().await);
    }
    tracing::info!(found, "titles searched for ahead");
    may_go_on(&app)
}

/// Each title once, the likeliest first.
async fn titles(app: &App) -> Vec<Target> {
    let month = Utc::now().with_timezone(&Copenhagen).month();
    let mut parts = vec![personal::likely_tonight(app).await];
    let catalogs = super::catalogs(app).0;
    let mut rows: Vec<_> = catalogs.iter().map(|(p, rows)| plan::to_search(rows, &data::current(app, *p), month).into_iter()).collect();
    for _ in 0..plan::SEARCH_PARTS {
        parts.extend(rows.iter_mut().filter_map(Iterator::next));
    }
    let mut seen = HashSet::new();
    parts.into_iter().flatten().filter(|target| seen.insert(target.clone())).collect()
}

async fn search_for(app: &App, target: Target) -> bool {
    let Ok(title) = meta::title(app, &target).await else { return false };
    // `find` saves the answer. It waits for every indexer, so no list has to.
    search::find(app, &target, &title, true).await.is_ok_and(|found| !found.candidates.is_empty())
}
