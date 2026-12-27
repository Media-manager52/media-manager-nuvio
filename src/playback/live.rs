//! Who is watching right now, and the limit per person.
//!
//! A player opens many short range requests for one film. Together they are one
//! watching: one person, one title (or episode), one client address. Another
//! upload of the same title from the same address continues it.
use std::{
    collections::HashMap,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

mod sharing;
use self::speed::Speed;
use super::history::{self, Row};
use crate::{
    app::App,
    cards,
    model::{Kind, Person, Target, Viewer},
    nightly,
    streams::Choice,
};

/// Players fetch a big piece, close the connection and play from their buffer.
/// This long after the last byte somebody is still watching.
const GRACE: i64 = 50_000;
/// The same when the end credits have been fetched.
const GRACE_AT_END: i64 = 20_000;
/// A player that hung up in the middle is hidden after this; a seek is quicker.
const HANG_UP: i64 = 3_000;
const FORGET: i64 = 4 * 60_000;
const FORGET_AT_END: i64 = 90_000;
/// A stopped playback may not start again for this long.
const STOPPED: i64 = 2 * 60_000;
const SAVE_EVERY: i64 = 15_000;
/// Players read a little to look at a file before they play it.
const SHORT_LOOK: u64 = 1 << 20;

const STOPPED_TEXT: &str = "Afspilningen blev afsluttet af administratoren.";

#[derive(Default)]
pub struct State {
    inner: Mutex<Inner>,
    /// Milliseconds; 0 is the real clock.
    #[cfg(test)]
    pub clock: std::sync::atomic::AtomicI64,
}

#[derive(Default)]
struct Inner {
    sessions: HashMap<String, Session>,
    /// Key to (until, person id).
    stopped: HashMap<String, (i64, String)>,
    last_serial: u64,
}

impl State {
    pub(super) fn now(&self) -> i64 {
        #[cfg(test)]
        if let at @ 1.. = self.clock.load(Ordering::Relaxed) {
            return at;
        }
        chrono::Utc::now().timestamp_millis()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct Session {
    /// Tells this session from a later one with the same key.
    serial: u64,
    row: Row,
    /// How far an earlier part of this watching came in the same file.
    earlier_position: u64,
    /// Grows when the person changes to another upload.
    file: u32,
    started: i64,
    active: i64,
    open: u32,
    bytes: u64,
    position: u64,
    tail: (u64, u64),
    hung_up: Option<i64>,
    speed: Speed,
    saved: Option<i64>,
    unsaved: bool,
    stop: CancellationToken,
}

impl Session {
    fn near_end(&self, percent: u64) -> bool {
        self.row.size >= 16 << 20 && self.position >= self.row.size / 100 * percent
    }

    /// Does this playback take one of the person's screens?
    fn holds_screen(&self, now: i64) -> bool {
        let idle = now - self.active;
        self.open > 0 || self.bytes >= SHORT_LOOK && idle < GRACE && !(self.near_end(96) && idle >= GRACE_AT_END)
    }

    /// None: not shown. Otherwise whether it is paused.
    fn paused(&self, now: i64) -> Option<bool> {
        if self.bytes == 0 || self.open == 0 && self.bytes < SHORT_LOOK {
            return None;
        }
        if let Some(at) = self.hung_up {
            return (now - at < HANG_UP).then_some(true);
        }
        let idle = now - self.active;
        Some(idle >= GRACE || self.open == 0 && self.near_end(96) && idle >= GRACE_AT_END)
    }

    fn over(&self, now: i64) -> bool {
        self.open == 0 && now - self.active >= if self.near_end(94) { FORGET_AT_END } else { FORGET }
    }

    /// The next episode ends the previous one at once. Another title may be
    /// playing on a second screen in the same home, so it gets the grace.
    fn replaces(&self, other: &Session) -> bool {
        let (new, old) = (&self.row, &other.row);
        self.bytes >= SHORT_LOOK
            && other.open == 0
            && new.person_id == old.person_id
            && new.address == old.address
            && new.target != old.target
            && other.active < self.active
            && (same_show(&new.target, &old.target) || self.active - other.active >= GRACE)
    }

    /// A player can fetch the index at the end of the file while it plays the
    /// beginning. Only a longer read there moves the position across the gap;
    /// adjacent short ranges count together. `sent` is the whole request.
    fn note_position(&mut self, start: u64, sent: u64) {
        let size = self.row.size;
        let mut end = start.saturating_add(sent);
        if size > 0 {
            if start >= size {
                return;
            }
            end = end.min(size);
        }
        if end <= self.position {
            return;
        }
        if size > 0 && start >= size - size / 10 && start > self.position && self.position < size - size / 5 {
            if start < self.tail.0 || start > self.tail.1 {
                self.tail = (start, end);
            }
            self.tail.1 = self.tail.1.max(end);
            if self.tail.1 - self.tail.0 <= (size / 20).clamp(512 << 10, 8 << 20) {
                return;
            }
            end = self.tail.1;
            self.tail = (0, 0);
        }
        self.position = end;
    }

    /// The row to write when it is `every` ms since the last one.
    fn row_after(&mut self, now: i64, every: i64) -> Option<Row> {
        let due = self.unsaved && self.bytes >= SHORT_LOOK && self.saved.is_none_or(|at| now - at >= every);
        due.then(|| {
            (self.saved, self.unsaved) = (Some(now), false);
            self.row.position = self.position.max(self.earlier_position);
            self.row.last_at = self.active / 1000;
            self.row.clone()
        })
    }
}

/// Films never match: TMDB counts films and series separately.
fn same_show(a: &Target, b: &Target) -> bool {
    a.kind == Kind::Series && b.kind == Kind::Series && a.id == b.id
}

fn key(person: &str, target: &Target, address: &str) -> String {
    let text = format!("{person}\n{}\n{}\n{address}", target.kind.as_str(), target.stremio_id());
    hex::encode(&Sha256::digest(text)[..12])
}

impl Inner {
    fn refusal(&self, now: i64, person: &Person, address: &str, target: &Target) -> Option<String> {
        let key = key(&person.id, target, address);
        if self.stopped.get(&key).is_some_and(|(until, _)| now < *until) {
            return Some(STOPPED_TEXT.into());
        }
        if person.max_streams == 0 {
            return None;
        }
        let mut screens = 0;
        for (other, session) in &self.sessions {
            let next_episode = session.open == 0 && session.row.address == address && same_show(&session.row.target, target);
            if session.row.person_id != person.id || !session.holds_screen(now) || next_episode && *other != key {
                continue;
            }
            if *other == key {
                return None;
            }
            screens += 1;
        }
        match screens {
            n if n < person.max_streams => None,
            1 => Some("Der ses allerede på 1 skærm".into()),
            n => Some(format!("Der ses allerede på {n} skærme")),
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Playing {
    pub key: String,
    pub person_id: String,
    pub person: String,
    /// The Stremio id, e.g. `tt1:2:3`.
    pub target: String,
    pub title: String,
    pub quality: String,
    pub release_name: String,
    pub indexer: String,
    pub address: String,
    pub device: String,
    pub started_at: i64,
    pub last_at: i64,
    pub position_percent: u8,
    pub bits_per_second: u64,
    pub paused: bool,
}

/// One video answer. Dropping it ends the transfer.
pub struct Transfer {
    app: App,
    key: String,
    serial: u64,
    file: u32,
    start: u64,
    size: u64,
    begun: i64,
    waited: AtomicU64,
    total: AtomicU64,
    complete: AtomicBool,
    stop: CancellationToken,
}

impl Transfer {
    /// `bytes` more were handed to the player. True, about once a second, when
    /// the person is so far into it that the next episode should be made ready.
    pub fn sent(&self, bytes: u64) -> bool {
        if bytes == 0 {
            return false;
        }
        let total = self.total.fetch_add(bytes, Ordering::Relaxed) + bytes;
        let now = self.app.playback.live.now();
        let (row, second, well_into) = {
            let mut inner = self.app.playback.live.lock();
            let Some(session) = inner.sessions.get_mut(&self.key).filter(|s| s.serial == self.serial) else { return false };
            session.bytes += bytes;
            session.row.sent += bytes;
            session.active = now;
            session.hung_up = None;
            session.unsaved = true;
            session.row.first_byte_ms.get_or_insert((now - self.begun).max(1) as u64 + self.waited.load(Ordering::Relaxed));
            // An old upload still being sent says nothing about the new one.
            if session.file == self.file {
                session.note_position(self.start, total);
            }
            let second = session.speed.add(now, session.bytes);
            let watched = now / 1000 - session.row.started_at;
            let well_into = second && nightly::well_into(session.row.size, session.position, session.row.sent, watched);
            (session.row_after(now, SAVE_EVERY), second, well_into)
        };
        if let Some(record) = &row {
            sharing::observe(&self.app, record, now);
        }
        save(&self.app, row);
        if second {
            tidy(&self.app, now);
        }
        well_into
    }

    /// The whole asked range was sent. Without this, a transfer that ends
    /// before the end of the file means that the player hung up.
    pub fn complete(&self) {
        self.complete.store(true, Ordering::Relaxed);
    }

    /// The time the person already waited before `begin`, for the history.
    pub fn waited(&self, ms: u64) {
        self.waited.store(ms, Ordering::Relaxed);
    }

    /// Resolves when the owner stopped this playback.
    pub async fn stopped(&self) {
        self.stop.cancelled().await;
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        let now = self.app.playback.live.now();
        let total = *self.total.get_mut();
        let row = {
            let mut inner = self.app.playback.live.lock();
            let Some(session) = inner.sessions.get_mut(&self.key).filter(|s| s.serial == self.serial) else { return };
            session.open -= 1;
            if session.open > 0 {
                return;
            }
            // A failed try without bytes changes nothing.
            if total > 0 {
                let complete = *self.complete.get_mut() || self.size > 0 && self.start.saturating_add(total) >= self.size;
                session.hung_up = (!complete).then_some(now);
            }
            // Probably the end. A player of many short ranges comes here often.
            session.row_after(now, 2000)
        };
        save(&self.app, row);
    }
}

fn save(app: &App, rows: impl IntoIterator<Item = Row>) {
    for row in rows {
        if let Err(error) = history::save(app, &row) {
            tracing::warn!(%error, "could not save the history");
        }
    }
}

/// Forgets what nobody watches any more.
fn tidy(app: &App, now: i64) {
    let rows: Vec<Row> = {
        let mut inner = app.playback.live.lock();
        inner.stopped.retain(|_, (until, _)| now < *until);
        let sessions = &inner.sessions;
        let ended = |s: &Session| s.over(now) || sessions.values().any(|new| new.replaces(s));
        let keys: Vec<String> = sessions.iter().filter(|(_, s)| ended(s)).map(|(key, _)| key.clone()).collect();
        keys.iter().filter_map(|key| inner.sessions.remove(key)?.row_after(now, 0)).collect()
    };
    save(app, rows);
}

/// The Danish text when this person may not start `target` now. For the stream
/// list, and before an upload is prepared for nothing.
pub fn refusal(app: &App, viewer: &Viewer, target: &Target) -> Option<String> {
    let state = &app.playback.live;
    state.lock().refusal(state.now(), &viewer.person, &viewer.address, target)
}

/// The text for the address `besked`, which does not say what was refused.
pub fn message(app: &App, viewer: &Viewer) -> String {
    let nothing = Target { kind: Kind::Movie, id: String::new(), season: 0, episode: 0 };
    if let Some(text) = refusal(app, viewer, &nothing) {
        return text;
    }
    let state = &app.playback.live;
    let now = state.now();
    let stopped = state.lock().stopped.values().any(|(until, person)| now < *until && *person == viewer.person.id);
    if stopped { STOPPED_TEXT.into() } else { "Der er plads igen. Åbn titlen en gang til.".into() }
}

/// `Err` holds the Danish text to show instead of the video. `size` is the
/// size of the file, not of a whole season pack.
pub fn begin(app: &App, viewer: &Viewer, choice: &Choice, size: u64, start: u64) -> Result<Transfer, String> {
    admit(app, Row::new(viewer, choice, cards::quality(&choice.candidate), size), &viewer.person, start)
}

fn admit(app: &App, mut row: Row, person: &Person, start: u64) -> Result<Transfer, String> {
    let now = app.playback.live.now();
    tidy(app, now);
    let key = key(&person.id, &row.target, &row.address);
    let size = row.size;
    let mut inner = app.playback.live.lock();
    if let Some(text) = inner.refusal(now, person, &row.address, &row.target) {
        return Err(text);
    }
    if !inner.sessions.contains_key(&key) {
        row.started_at = now / 1000;
        // Rare and indexed, so it may run under the lock.
        let earlier = history::continued(app, &row, now / 1000).unwrap_or_else(|error| {
            tracing::warn!(%error, "could not read the history");
            None
        });
        let mut earlier_position = 0;
        if let Some(earlier) = earlier {
            earlier_position = if earlier.same_file { earlier.position } else { 0 };
            (row.id, row.started_at, row.sent) = (earlier.id, earlier.started_at, earlier.sent);
        }
        inner.last_serial += 1;
        let session = Session {
            serial: inner.last_serial,
            row: row.clone(),
            earlier_position,
            file: 0,
            started: now,
            active: now,
            open: 0,
            bytes: 0,
            position: 0,
            tail: (0, 0),
            hung_up: None,
            speed: Speed::default(),
            saved: None,
            unsaved: false,
            stop: CancellationToken::new(),
        };
        inner.sessions.insert(key.clone(), session);
    }
    let session = inner.sessions.get_mut(&key).expect("just inserted");
    if (&session.row.release_name, session.row.size) != (&row.release_name, size) {
        let old = &session.row;
        row = Row { id: old.id.clone(), started_at: old.started_at, sent: old.sent, first_byte_ms: old.first_byte_ms, ..row };
        session.row = row;
        session.file += 1;
        (session.position, session.earlier_position, session.tail) = (0, 0, (0, 0));
    }
    session.open += 1;
    session.active = now;
    session.speed.request(now, session.bytes);
    let (serial, file, stop) = (session.serial, session.file, session.stop.clone());
    drop(inner);
    Ok(Transfer {
        app: app.clone(),
        key,
        serial,
        file,
        start,
        size,
        begun: now,
        waited: AtomicU64::new(0),
        total: AtomicU64::new(0),
        complete: AtomicBool::new(false),
        stop,
    })
}

/// For work that must not disturb a film. A player that hung up with a full
/// buffer is still showing it, so everything not forgotten yet counts.
pub fn anybody_watching(app: &App) -> bool {
    tidy(app, app.playback.live.now());
    app.playback.live.lock().sessions.values().any(|s| s.open > 0 || s.bytes >= SHORT_LOOK)
}

/// Newest first.
pub fn now_playing(app: &App) -> Vec<Playing> {
    let now = app.playback.live.now();
    tidy(app, now);
    let inner = app.playback.live.lock();
    let mut playing: Vec<Playing> = inner
        .sessions
        .iter()
        .filter_map(|(key, session)| {
            let paused = session.paused(now)?;
            let row = session.row.clone();
            Some(Playing {
                key: key.clone(),
                person_id: row.person_id,
                person: row.person,
                target: row.target.stremio_id(),
                title: row.title,
                quality: row.quality,
                release_name: row.release_name,
                indexer: row.indexer,
                address: row.address,
                device: row.device,
                started_at: session.started / 1000,
                last_at: session.active / 1000,
                position_percent: history::percent(session.position, row.size),
                bits_per_second: if paused { 0 } else { session.speed.bits_per_second(session.open > 0, now) },
                paused,
            })
        })
        .collect();
    playing.sort_by(|a, b| b.started_at.cmp(&a.started_at).then_with(|| a.key.cmp(&b.key)));
    playing
}

/// The owner stops somebody. False when nothing with that key plays.
pub fn stop(app: &App, key: &str) -> bool {
    end(app, key, None)
}

/// A person stops one of their own from Min side. Stopping twice is fine.
pub fn stop_own(app: &App, person_id: &str, key: &str) -> bool {
    end(app, key, Some(person_id))
}

/// Ends everything a person plays, because their address was closed. Nothing
/// is refused afterwards: with a new address they may go on at once.
pub fn close(app: &App, person_id: &str) {
    let now = app.playback.live.now();
    let ended: Vec<Session> = {
        let mut inner = app.playback.live.lock();
        inner.sessions.extract_if(|_, session| session.row.person_id == person_id).map(|(_, session)| session).collect()
    };
    for mut session in ended {
        session.stop.cancel();
        save(app, session.row_after(now, 0));
    }
}

fn end(app: &App, key: &str, owner: Option<&str>) -> bool {
    let now = app.playback.live.now();
    let mut session = {
        let mut inner = app.playback.live.lock();
        let Some(session) = inner.sessions.get(key) else {
            return owner.is_some_and(|id| inner.stopped.get(key).is_some_and(|(until, person)| now < *until && person == id));
        };
        if owner.is_some_and(|id| id != session.row.person_id) {
            return false;
        }
        let person = session.row.person_id.clone();
        inner.stopped.insert(key.into(), (now + STOPPED, person));
        let Some(session) = inner.sessions.remove(key) else { return false };
        session
    };
    session.stop.cancel();
    if owner.is_none() {
        session.row.failure = "terminated_by_admin".into();
        session.unsaved = true;
    }
    save(app, session.row_after(now, 0));
    true
}

mod speed;
#[cfg(test)]
mod tests;
