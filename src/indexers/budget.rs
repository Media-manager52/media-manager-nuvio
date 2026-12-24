//! Pauses, daily limits and cool-downs per indexer. They survive a restart.
//!
//! The server has one address the indexers know, so asking too often gets
//! every person in the house banned: when in doubt, wait.
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use anyhow::Result;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use tokio::{sync::OwnedMutexGuard, time::Instant};

use crate::{app::App, config::Indexer, db::now};

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// Long enough for one slow search and its pause, so a download does not fail
/// because of it. A list answers on time without the indexer; its answer is
/// then there for the next look.
const PERSON_WAIT: Duration = Duration::from_secs(25);
const BACKGROUND_WAIT: Duration = Duration::from_secs(300);
const LONGEST_BACK_OFF: i64 = 1800;
/// Kept free of a day's searches. A household needs no more than this, however
/// much the indexer allows.
const SEARCHES_FOR_PEOPLE: u64 = 1000;
/// Kept free by searching ahead, on top of that.
const SEARCHES_FOR_THE_NIGHT: u32 = 500;
/// An indexer that allows fewer searches a day is asked for people only, when
/// there are larger ones: else a free account ends the night's work for all.
const SMALL: u32 = 500;

#[derive(Default)]
pub struct State {
    lanes: Mutex<HashMap<String, Arc<Lane>>>,
    /// Held while a saved state is read, changed and written.
    saving: Mutex<()>,
}

#[derive(Default)]
struct Lane {
    /// Locked while a request runs. Holds when the next one may start.
    next: Arc<tokio::sync::Mutex<Option<Instant>>>,
    /// People waiting for a turn; background work steps aside for them.
    people: AtomicUsize,
    /// Only one background request at a time queues for the lane.
    background: tokio::sync::Mutex<()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    Search,
    Grab,
}

impl Use {
    fn as_str(self) -> &'static str {
        match self {
            Use::Search => "search",
            Use::Grab => "grab",
        }
    }
}

/// Who a request is for, and so how much of the day it may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum For {
    People,
    Night,
    /// Searching ahead, which leaves something to the night's work.
    Ahead,
}

/// The indexer cannot be asked now or does not answer. Nothing is known to be
/// wrong with the upload: `error.is::<Unavailable>()` tells the two apart.
#[derive(Debug)]
pub struct Unavailable(String);

impl Unavailable {
    pub fn new(indexer: &Indexer, reason: impl std::fmt::Display) -> Unavailable {
        Unavailable(format!("{} {reason}", indexer.name))
    }
}

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unavailable {}

/// How much of the day's allowance the indexer itself says is used.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stated {
    pub at: i64,
    pub used: Option<u32>,
    pub max: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// Nothing is sent before these times.
    until: i64,
    searches_until: i64,
    grabs_until: i64,
    /// Failures in a row.
    failures: u32,
    searches: Option<Stated>,
    grabs: Option<Stated>,
}

/// Held while one request runs; the next request to the indexer waits for it.
/// The pause starts when it is dropped.
pub struct Permit {
    next: OwnedMutexGuard<Option<Instant>>,
    pause: Duration,
}

impl Drop for Permit {
    fn drop(&mut self) {
        *self.next = Some(Instant::now() + self.pause);
    }
}

/// OldBoys states 30 requests a minute. No indexer is asked more often than
/// this, whatever the settings say.
fn pause(kind: &str, pause_ms: u64) -> Duration {
    let least = if kind == "oldboys" { 2000 } else { 3000 };
    Duration::from_millis(pause_ms.max(least))
}

/// Waits for the indexer's pause and counts the request, or fails when the
/// indexer is cooling down or its daily limit is used. Background requests
/// keep a reserve free for people.
pub async fn permit(app: &App, indexer: &Indexer, use_: Use, background: bool) -> Result<Permit> {
    check(app, indexer, use_)?;
    // Tests talk to a local server and must not sleep.
    let pause = if cfg!(test) { Duration::from_millis(indexer.pause_ms) } else { pause(&indexer.kind, indexer.pause_ms) };
    let lane = app.indexers.budget.lanes.lock().unwrap_or_else(|e| e.into_inner()).entry(indexer.name.clone()).or_default().clone();
    let first = after_restart(app, indexer, pause)?;
    let patience = if background { BACKGROUND_WAIT } else { PERSON_WAIT };
    let turn = tokio::time::timeout(patience, lane.turn(first, background)).await;
    let next = turn.map_err(|_| Unavailable::new(indexer, "is busy with other requests"))?;
    // The request before this one may have been told to stop.
    check(app, indexer, use_)?;
    count(app, indexer, use_, background)?;
    Ok(Permit { next, pause })
}

impl Lane {
    async fn turn(&self, first: Instant, background: bool) -> OwnedMutexGuard<Option<Instant>> {
        if background {
            let _one = self.background.lock().await;
            loop {
                let next = self.next.clone().lock_owned().await;
                let wait = next.unwrap_or(first).saturating_duration_since(Instant::now());
                if wait.is_zero() && self.people.load(Ordering::SeqCst) == 0 {
                    return next;
                }
                // Let go while waiting, so a person takes the next turn.
                drop(next);
                tokio::time::sleep(wait.max(Duration::from_millis(50))).await;
            }
        }
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        self.people.fetch_add(1, Ordering::SeqCst);
        let _waiting = Waiting(&self.people);
        let next = self.next.clone().lock_owned().await;
        tokio::time::sleep_until(next.unwrap_or(first)).await;
        next
    }
}

/// When the first request after a start may go: the last one before the
/// restart also counts for the pause.
fn after_restart(app: &App, indexer: &Indexer, pause: Duration) -> Result<Instant> {
    let last: Option<i64> =
        app.db.with(|c| c.query_row("SELECT max(at) FROM indexer_requests WHERE indexer=?1", [&indexer.name], |r| r.get(0)))?;
    let ago = Duration::from_secs(last.map_or(DAY, |at| now() - at - 1).max(0) as u64);
    Ok(Instant::now() + pause.saturating_sub(ago))
}

fn saved(app: &App, indexer: &Indexer) -> Saved {
    // Unreadable means an older format: begin again.
    app.db.setting(&format!("indexer:{}", indexer.name)).ok().flatten().unwrap_or_default()
}

fn change(app: &App, indexer: &Indexer, change: impl FnOnce(&mut Saved)) {
    let _saving = app.indexers.budget.saving.lock().unwrap_or_else(|e| e.into_inner());
    let before = saved(app, indexer);
    let mut after = before.clone();
    change(&mut after);
    if after != before
        && let Err(error) = app.db.set_setting(&format!("indexer:{}", indexer.name), &after)
    {
        tracing::error!(indexer = indexer.name, %error, "could not save the indexer's limits");
    }
}

fn check(app: &App, indexer: &Indexer, use_: Use) -> Result<()> {
    let saved = saved(app, indexer);
    let until = saved.until.max(if use_ == Use::Search { saved.searches_until } else { saved.grabs_until });
    let left = until - now();
    if left > 0 {
        return Err(Unavailable::new(indexer, format!("must not be asked for another {left} seconds")).into());
    }
    Ok(())
}

/// Is the day's allowance used? `used` is our own count, `since` the part of it
/// sent after the indexer stated its numbers. Those can only make us more
/// careful, never less.
fn used_up(use_: Use, own_limit: u32, used: u32, since: u32, stated: Option<Stated>, for_: For, now: i64) -> bool {
    let (mut limit, mut used) = (own_limit, used);
    if let Some(stated) = stated.filter(|s| now - s.at < DAY) {
        limit = if limit == 0 { stated.max } else { limit.min(stated.max) };
        // Used up: no answer can bring new numbers, so ask again after an hour.
        let fresh = stated.used.filter(|n| *n < stated.max || now - stated.at < HOUR);
        used = used.max(fresh.map_or(0, |n| n.saturating_add(since)));
    }
    if for_ != For::People {
        // The rest is for people. No limit known: a careful guess.
        limit = match (use_, limit) {
            (Use::Search, 0) => 600,
            (Use::Grab, 0) => 75,
            (Use::Search, n) => n - (u64::from(n) * 2 / 5).min(SEARCHES_FOR_PEOPLE) as u32,
            (Use::Grab, n) => (u64::from(n) * 3 / 4).max(1) as u32,
        };
        if for_ == For::Ahead {
            limit = (limit - (limit / 3).min(SEARCHES_FOR_THE_NIGHT)).max(1);
        }
    }
    limit > 0 && used >= limit
}

/// What was sent the last day, and the part of it after the indexer stated its
/// numbers.
fn sent(c: &rusqlite::Connection, indexer: &Indexer, use_: Use, stated: Option<Stated>, now: i64) -> rusqlite::Result<(u32, u32)> {
    // A request sent just before the indexer counted may not be in its number.
    let since = stated.map_or(now, |s| s.at - 60);
    c.query_row(
        "SELECT count(*), coalesce(sum(at>?3),0) FROM indexer_requests WHERE indexer=?1 AND kind=?2 AND at>?4",
        params![indexer.name, use_.as_str(), since, now - DAY],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
}

fn count(app: &App, indexer: &Indexer, use_: Use, background: bool) -> Result<()> {
    let saved = saved(app, indexer);
    let (own_limit, stated) = match use_ {
        Use::Search => (indexer.searches_per_day, saved.searches),
        Use::Grab => (indexer.grabs_per_day, saved.grabs),
    };
    let now = now();
    let full = app.db.with(|c| {
        let tx = c.transaction()?;
        tx.execute("DELETE FROM indexer_requests WHERE at<=?1", [now - DAY])?;
        let (used, since) = sent(&tx, indexer, use_, stated, now)?;
        let for_ = if background { For::Night } else { For::People };
        let full = used_up(use_, own_limit, used, since, stated, for_, now);
        if !full {
            tx.execute("INSERT INTO indexer_requests VALUES(?1,?2,?3)", params![indexer.name, use_.as_str(), now])?;
        }
        tx.commit()?;
        Ok(full)
    })?;
    if full {
        let what = if use_ == Use::Search { "searches" } else { "downloads" };
        let whom = if background { " that background work may use" } else { "" };
        return Err(Unavailable::new(indexer, format!("has no {what} left today{whom}")).into());
    }
    Ok(())
}

/// The indexer said stop (429, 503, limit reached): nothing is sent before then.
pub fn cool_down(app: &App, indexer: &Indexer, seconds: u64) {
    // A wrong number must not turn an indexer off for a year.
    let seconds = seconds.min(DAY as u64) as i64;
    tracing::warn!(indexer = indexer.name, seconds, "the indexer is left alone for a while");
    change(app, indexer, |s| {
        s.failures = s.failures.saturating_add(1);
        s.until = s.until.max(now() + seconds);
    });
}

/// Like `cool_down`, for only searches or only downloads.
pub fn stop(app: &App, indexer: &Indexer, use_: Use, seconds: u64) {
    let until = now() + seconds.min(DAY as u64) as i64;
    tracing::warn!(indexer = indexer.name, r#use = use_.as_str(), seconds, "the indexer's limit is reached");
    change(app, indexer, |s| {
        let which = if use_ == Use::Search { &mut s.searches_until } else { &mut s.grabs_until };
        *which = until.max(*which);
    });
}

/// The indexer failed without saying for how long: 10 seconds, then twice as
/// long for each failure in a row.
pub fn back_off(app: &App, indexer: &Indexer) {
    change(app, indexer, |s| {
        s.failures = s.failures.saturating_add(1);
        s.until = s.until.max(now() + (10 << (s.failures - 1).min(20)).min(LONGEST_BACK_OFF));
    });
}

/// The indexer works: forget earlier failures.
pub fn answered(app: &App, indexer: &Indexer) {
    change(app, indexer, |s| s.failures = 0);
}

/// A test went well: what the indexer said during it now counts for the real name.
pub fn passed(app: &App, trial: &Indexer, indexer: &Indexer) {
    let learned = saved(app, trial);
    change(app, indexer, |s| *s = learned);
    forget(app, trial);
}

pub fn forget(app: &App, indexer: &Indexer) {
    change(app, indexer, |s| *s = Saved::default());
}

/// Keeps the numbers the indexer stated in an answer.
pub fn stated(app: &App, indexer: &Indexer, searches: Option<Stated>, grabs: Option<Stated>) {
    fn newer(old: &mut Option<Stated>, new: Option<Stated>) {
        match (old.as_mut(), new) {
            (_, None) => {}
            // Only the limit was stated: the last count is still the best known.
            (Some(old), Some(Stated { used: None, max, .. })) if old.used.is_some() && now() - old.at < DAY => old.max = max,
            (_, new) => *old = new,
        }
    }
    change(app, indexer, |s| {
        newer(&mut s.searches, searches);
        newer(&mut s.grabs, grabs);
    });
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Usage {
    pub indexer: String,
    pub searches_today: u32,
    pub grabs_today: u32,
    pub cooling_down_until: Option<i64>,
    /// The same for searches alone.
    pub no_searches_until: Option<i64>,
    /// Too small for work in the background.
    pub people_only: bool,
    /// Nothing can be fetched from it now, also for a person.
    pub no_grabs: bool,
    /// What is left today is for people, not for the night's work.
    pub searches_kept: bool,
    pub searches_ahead_kept: bool,
    /// It has refused or failed several times in a row.
    pub failing: bool,
    pub grabs_kept: bool,
}

pub fn usage(app: &App) -> Vec<Usage> {
    let now = now();
    let count = |indexer: &Indexer, use_: Use, stated| {
        app.db.with(|c| sent(c, indexer, use_, stated, now)).unwrap_or_else(|error| {
            tracing::error!(%error, "could not count the indexer's requests");
            (0, 0)
        })
    };
    let active = app.config.indexers.iter().filter(|i| !i.disabled);
    let mut all: Vec<Usage> = active
        .map(|indexer| {
            let saved = saved(app, indexer);
            let searches_until = saved.until.max(saved.searches_until);
            let until = searches_until.max(saved.grabs_until);
            let stated = saved.searches.filter(|s| now - s.at < DAY).map(|s| s.max);
            let allowed = [indexer.searches_per_day, stated.unwrap_or(0)].into_iter().filter(|n| *n > 0).min();
            let (grabs, since) = count(indexer, Use::Grab, saved.grabs);
            let (searches, searches_since) = count(indexer, Use::Search, saved.searches);
            let no_searches = |for_| used_up(Use::Search, indexer.searches_per_day, searches, searches_since, saved.searches, for_, now);
            let no_grabs = |for_| used_up(Use::Grab, indexer.grabs_per_day, grabs, since, saved.grabs, for_, now);
            Usage {
                indexer: indexer.name.clone(),
                searches_today: searches,
                grabs_today: grabs,
                cooling_down_until: (until > now).then_some(until),
                no_searches_until: (searches_until > now).then_some(searches_until),
                people_only: allowed.is_some_and(|n| n < SMALL),
                // A short pause is over before anybody has chosen.
                no_grabs: saved.grabs_until > now || saved.until > now + 60 || no_grabs(For::People),
                searches_kept: saved.searches_until > now || no_searches(For::Night),
                failing: saved.failures >= 3,
                searches_ahead_kept: no_searches(For::Ahead),
                grabs_kept: saved.grabs_until > now || no_grabs(For::Night),
            }
        })
        .collect();
    if all.iter().all(|u| u.people_only) {
        all.iter_mut().for_each(|u| u.people_only = false);
    }
    all
}

#[cfg(test)]
#[path = "budget_tests.rs"]
mod tests;
