//! TheSportsDB: pictures for UFC cards and the boxing fights, a day at a time.
//!
//! The free key was refused at one request every 2.1 seconds, and trying again
//! soon made it worse. So one worker asks for everything, at least 6 seconds
//! apart, and waits longer after each refusal, up to an hour.
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde_json::Value;

use super::{Busy, boxing, get_json, ufc};
use crate::app::App;

pub const WORK: &str = "sportsdb";

const INTERVAL: Duration = Duration::from_secs(6);
const MINUTE: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct Pace {
    next: Option<Instant>,
    backoff: Duration,
}

impl Pace {
    /// How long to wait before the request that is about to be sent.
    fn reserve(&mut self, now: Instant) -> Duration {
        let start = self.next.map_or(now, |next| next.max(now));
        self.next = Some(start + INTERVAL);
        start - now
    }

    fn answered(&mut self, refused: bool, now: Instant) {
        self.backoff = if refused { (self.backoff * 2).clamp(MINUTE, 60 * MINUTE) } else { Duration::ZERO };
        if refused {
            self.next = Some(now + self.backoff);
        }
    }
}

/// Tests run ten thousand times faster.
async fn pause(time: Duration) {
    tokio::time::sleep(if cfg!(test) { time / 10_000 } else { time }).await;
}

/// A league's events on a UTC date. None: refused, ask again later.
pub async fn day(app: &App, league: &str, date: &str) -> Result<Option<Vec<Value>>> {
    let pace = || app.sports.pace.lock().unwrap_or_else(|e| e.into_inner());
    let wait = pace().reserve(Instant::now());
    pause(wait).await;
    let answer = get_json(app, &format!("{}/eventsday.php", app.hosts.sportsdb), &[("d", date), ("l", league)]).await;
    let refused = matches!(&answer, Ok(Err(status)) if status.as_u16() == 429);
    pace().answered(refused, Instant::now());
    let body = match answer.context("TheSportsDB")? {
        Ok(body) => body,
        Err(_) if refused => return Ok(None),
        Err(status) => bail!("TheSportsDB answered {}", status.as_u16()),
    };
    // A day without events is `{"events": null}`.
    let events = body.get("events").context("TheSportsDB sent no list")?;
    let mut events = events.as_array().cloned().unwrap_or_default();
    events.retain(|e| matches!(text(e, "idLeague"), "" | "null") || text(e, "idLeague") == league);
    Ok(Some(events))
}

pub fn text<'a>(event: &'a Value, key: &str) -> &'a str {
    event[key].as_str().unwrap_or("").trim()
}

pub fn place(event: &Value) -> String {
    let parts = ["strVenue", "strCity", "strCountry"].map(|key| text(event, key));
    parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ")
}

/// Starts the worker unless it runs already or nothing is missing.
pub fn wake(app: &App) {
    let now = Utc::now();
    if ufc::missing(app, now).is_none() && boxing::missing(app, now).is_none() {
        return;
    }
    if let Some(busy) = Busy::begin(app, WORK) {
        tokio::spawn(async move { work(&busy.app).await });
    }
}

/// One UFC card, one boxing day, one card … until both are complete.
async fn work(app: &App) {
    let mut failures = 0;
    loop {
        let now = Utc::now();
        let mut more = false;
        for outcome in [ufc::fill_one(app, now).await, boxing::fill_one(app, now).await] {
            match outcome {
                Ok(true) => (more, failures) = (true, 0),
                Ok(false) => {}
                Err(error) => {
                    failures += 1;
                    more = true;
                    tracing::warn!("sports pictures and fights: {error:#}");
                    pause(MINUTE).await;
                }
            }
        }
        // The next look at a menu starts it again.
        if !more || failures >= 5 {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pace() {
        let (mut pace, now) = (Pace::default(), Instant::now());
        let seconds = |d: Duration| d.as_secs();
        assert_eq!([0, 6, 12], [(); 3].map(|_| seconds(pace.reserve(now))));
        // Each refusal doubles the wait, up to an hour.
        for want in [60, 120, 240, 480, 960, 1920, 3600, 3600] {
            pace.answered(true, now);
            assert_eq!(seconds(pace.reserve(now)), want);
        }
        pace.answered(false, now);
        pace.answered(true, now);
        assert_eq!(seconds(pace.reserve(now)), 60);
    }
}
