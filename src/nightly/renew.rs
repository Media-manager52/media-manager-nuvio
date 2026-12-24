//! Searches ahead for the titles in the catalogs, so their lists open at once.
use std::{collections::HashSet, time::Duration};

use chrono::{Datelike, Utc};
use chrono_tz::Europe::Copenhagen;
use futures::{StreamExt, stream};
use tokio::time::timeout;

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
const LONGEST: Duration = Duration::from_secs(300);

/// How many titles got a new answer. Stops at `end`, and when a quarter of an
/// indexer's searches for the day is left: those are for people.
pub async fn searches(app: &App, end: i64) -> u32 {
    let may_go_on = || now() < end && plan::searches_used(&app.config.indexers, &budget::usage(app)).is_none();
    let answers = stream::iter(titles(app).await)
        .take_while(|_| std::future::ready(may_go_on()))
        .map(|target| async move { timeout(LONGEST, search_for(app, &target)).await.unwrap_or(false) })
        .buffer_unordered(TOGETHER);
    let searched = answers.filter(|found| std::future::ready(*found)).count().await as u32;
    tracing::info!(searched, "titles searched for ahead");
    searched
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

async fn search_for(app: &App, target: &Target) -> bool {
    if !search::worth_renewing(app, target) {
        return false;
    }
    let Ok(title) = meta::title(app, target).await else { return false };
    // `find` saves the answer. It waits for every indexer, so no list has to.
    search::find(app, target, &title, true).await.is_ok_and(|found| !found.candidates.is_empty())
}
