//! `/usenet/{id}`: finds a file that plays and sends the asked part of it.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use rusqlite::params;

use self::send::{Part, ReadError, Reads, Video, refusal};
use super::{live, message};
use crate::{
    altmount::{self, Failure},
    app::App,
    db::now,
    measure,
    model::{Kind, Viewer},
    nightly, people,
    streams::{self, Choice},
};

pub(super) mod send;

/// AltMount gets this long; the work goes on when the person gives up first.
const PREPARE_LIMIT: Duration = Duration::from_secs(130);
/// A replacement stays with its card for as long as the card can play.
const KEEP_REPLACEMENT: i64 = 24 * 60 * 60;
/// The first seconds of a film should not share the line with ffprobe.
const MEASURE_AFTER: Duration = Duration::from_secs(5);
const UNREADABLE: i64 = 2 * 60 * 60;
const UNPLAYABLE: i64 = 7 * 24 * 60 * 60;

#[derive(Default)]
pub struct State {
    pub(super) reads: Reads,
    /// By person and choice.
    progress: Mutex<HashMap<(String, String), Progress>>,
    measured: Mutex<HashMap<String, Instant>>,
}

struct Progress {
    since: Instant,
    sent: u64,
    asked: bool,
}

/// Why a choice did not play, and what to do about it.
struct Trouble {
    status: StatusCode,
    text: &'static str,
    /// Something is wrong with this very upload, so another is worth a grab.
    /// A slow or silent AltMount says nothing about it.
    upload: bool,
    /// The mount does not answer: no other file will either.
    hangs: bool,
}

impl From<Failure> for Trouble {
    fn from(failure: Failure) -> Self {
        let (text, upload) = match failure {
            Failure::Dead => ("Udgivelsen kan ikke afspilles: dele af filen mangler på Usenet. Vælg en anden kilde.", true),
            Failure::Failed => ("Udgivelsen kunne ikke hentes eller åbnes. Vælg en anden kilde.", true),
            Failure::EpisodeMissing => ("Udgivelsen indeholder ikke afsnittet. Vælg en anden kilde.", true),
            Failure::Unavailable => ("Media Manager kan ikke klargøre lige nu. Prøv igen om lidt.", false),
        };
        Trouble { status: StatusCode::SERVICE_UNAVAILABLE, text, upload, hangs: false }
    }
}

impl From<ReadError> for Trouble {
    fn from(error: ReadError) -> Self {
        let (status, text) = error.answer();
        Trouble { status, text, upload: error == ReadError::Broken, hangs: error == ReadError::Hangs }
    }
}

/// `GET|HEAD /usenet/{id}`: prepares when needed, then sends the asked range.
/// `X-MM-Prepare: 1` only prepares and answers 204.
pub async fn play(app: App, viewer: Viewer, id: String, headers: HeaderMap, head: bool) -> Response {
    let Some(choice) = streams::choice(&app, &id) else {
        return refusal(StatusCode::GONE, "Valget er udløbet. Åbn listen med kilder igen.");
    };
    // On every request: the catalog can change in the middle of a film.
    if !people::may_open(&app, viewer.person.profile, &choice.target) {
        return refusal(StatusCode::NOT_FOUND, "");
    }
    if head {
        return about(&app, &choice, &headers).await;
    }
    let only_prepare = headers.get("x-mm-prepare").is_some_and(|v| v == "1");
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).unwrap_or_default().trim();
    let beginning = only_prepare || range.is_empty() || range.starts_with("bytes=0-");
    let asked = Instant::now();
    // Over the limit or stopped by the owner: say so now, not after two minutes
    // and a wasted grab.
    if !only_prepare && let Some(text) = live::refusal(&app, &viewer, &choice.target) {
        return message::answer(&app, &text, &headers).await;
    }
    let (playing, video) = match find(&app, &viewer, &choice, beginning).await {
        Ok(found) => found,
        Err(trouble) => return refusal(trouble.status, trouble.text),
    };
    if only_prepare {
        let mut answer = refusal(StatusCode::NO_CONTENT, "");
        answer.headers_mut().remove(header::CONTENT_TYPE);
        return answer;
    }
    let part = match video.asked(&headers) {
        Ok(part) => part,
        Err(answer) => return answer,
    };
    let start = if let Part::Range { start, .. } = part { start } else { 0 };
    let transfer = match live::begin(&app, &viewer, &playing, video.size, start) {
        Ok(transfer) => Arc::new(transfer),
        Err(text) => return message::answer(&app, &text, &headers).await,
    };
    transfer.waited(asked.elapsed().as_millis() as u64);
    let size = video.size;
    let (counter, reads) = (transfer.clone(), app.playback.play.reads.clone());
    let mut position = start;
    let sent = move |bytes, last| {
        counter.sent(bytes);
        if last {
            counter.complete();
        }
        position += bytes;
        if app.playback.play.nearly_done(&viewer, &playing, bytes, position, size) {
            nightly::next_episode(&app, &viewer, &playing);
        }
    };
    video.send(&reads, part, sent, async move { transfer.stopped().await }).await
}

/// HEAD: everything about a file that is there, else only that it can be
/// asked for. Never prepares anything.
async fn about(app: &App, choice: &Choice, headers: &HeaderMap) -> Response {
    if let Some(path) = &choice.candidate.ready
        && let Ok(video) = open_path(app, path, false).await
    {
        return video.asked(headers).map_or_else(|answer| answer, |part| video.head(part));
    }
    let mut answer = refusal(StatusCode::OK, "");
    // A body of unknown length: `Content-Length: 0` would say the film is empty.
    *answer.body_mut() = Body::from_stream(futures::stream::empty::<Result<Vec<u8>, std::io::Error>>());
    answer.headers_mut().remove(header::CONTENT_TYPE);
    answer.headers_mut().insert(header::ACCEPT_RANGES, header::HeaderValue::from_static("bytes"));
    answer
}

async fn open_path(app: &App, path: &str, beginning: bool) -> Result<Video, ReadError> {
    let (worker, path) = (app.clone(), path.to_string());
    send::open(&app.playback.play.reads, beginning, move || altmount::on_mount(&worker, &path)).await
}

/// Opens the file of one choice, prepared first when it is not there.
async fn open(app: &App, choice: &Choice, beginning: bool) -> Result<Video, Trouble> {
    if beginning && unplayable(app, choice) {
        return Err(Failure::Failed.into());
    }
    if let Some(path) = &choice.candidate.ready {
        match open_path(app, path, beginning).await {
            Ok(video) => {
                measure_later(app, choice, path);
                return Ok(video);
            }
            // AltMount cleaned up: prepare it again. For a library file that is
            // gone, this tells whether the file or the whole mount is missing.
            Err(ReadError::Missing) => {}
            Err(error) => return Err(unreadable(app, choice, error)),
        }
    }
    let (worker, wanted) = (app.clone(), choice.clone());
    // On its own task: a player that gives up and comes back finds it further along.
    let work = tokio::spawn(async move { altmount::prepare(&worker, &wanted.target, &wanted.candidate, false).await });
    let prepared = match tokio::time::timeout(PREPARE_LIMIT, work).await {
        Ok(Ok(prepared)) => prepared?,
        _ => return Err(Failure::Unavailable.into()),
    };
    match open_path(app, &prepared.path, beginning).await {
        Ok(video) => {
            measure_later(app, choice, &prepared.path);
            Ok(video)
        }
        Err(error) => Err(unreadable(app, choice, error)),
    }
}

/// A file that opens but whose bytes cannot be read is not offered for a while.
fn unreadable(app: &App, choice: &Choice, error: ReadError) -> Trouble {
    tracing::warn!(upload = %choice.candidate.release.name, ?error, "a prepared file could not be read");
    if error == ReadError::Broken {
        avoid(app, choice, "unreadable", &choice.target.stremio_id(), UNREADABLE);
    }
    error.into()
}

fn avoid(app: &App, choice: &Choice, reason: &str, title_id: &str, seconds: i64) {
    let release = &choice.candidate.release;
    if choice.candidate.library {
        return;
    }
    let row = params![release.upload_key(), title_id, release.name, reason, now() + seconds];
    let sql = "INSERT INTO avoid VALUES(?1,?2,?3,?4,?5) ON CONFLICT(upload, title_id) \
               DO UPDATE SET reason=excluded.reason, until=excluded.until WHERE excluded.until>until";
    if let Err(error) = app.db.with(|db| db.execute(sql, row)) {
        tracing::warn!("a bad upload could not be noted: {error:#}");
    }
}

/// Did a measurement find no video in it? A player that tries again gets the
/// next choice. Not asked during a film: the file must not change then.
fn unplayable(app: &App, choice: &Choice) -> bool {
    let sql = "SELECT EXISTS(SELECT 1 FROM avoid WHERE upload=?1 AND title_id IN ('',?2) AND reason='unplayable' AND until>?3)";
    let row = params![choice.candidate.release.upload_key(), choice.target.stremio_id(), now()];
    !choice.candidate.library && app.db.with(|db| db.query_row(sql, row, |r| r.get(0))).unwrap_or(false)
}

/// The chosen file, or another upload when this one cannot play. At most one
/// other upload is ever fetched for a card, however often the player tries.
async fn find(app: &App, viewer: &Viewer, choice: &Choice, beginning: bool) -> Result<(Choice, Video), Trouble> {
    let id = &choice.candidate.id;
    if let Some(other) = replacement(app, choice) {
        return open(app, &other, beginning).await.map(|video| (other, video));
    }
    let trouble = match open(app, choice, beginning).await {
        Ok(video) => return Ok((choice.clone(), video)),
        Err(trouble) if trouble.hangs => return Err(trouble),
        // Stopped by the owner meanwhile: then no other upload either.
        Err(trouble) if live::refusal(app, viewer, &choice.target).is_some() => return Err(trouble),
        Err(trouble) => trouble,
    };
    let mut others = streams::alternatives(app, choice);
    others.retain(|other| other.target == choice.target && other.candidate.id != *id);
    let (worker, target) = (app.clone(), choice.target.clone());
    let ready = app.playback.play.reads.run(move || Ok(altmount::ready_for(&worker, &target))).await.unwrap_or_default();
    for other in others.iter_mut().filter(|other| other.candidate.ready.is_none()) {
        let same =
            |c: &&crate::model::Candidate| !c.release.guid.is_empty() && c.release.upload_key() == other.candidate.release.upload_key();
        other.candidate.ready = ready.iter().find(same).and_then(|c| c.ready.clone());
    }
    let (ready, next) = in_order(choice, others);
    for other in ready {
        let path = other.candidate.ready.as_deref().unwrap_or_default();
        match open_path(app, path, beginning).await {
            Ok(video) => {
                if let Some(first) = keep_replacement(app, choice, &other) {
                    return open(app, &first, beginning).await.map(|video| (first, video));
                }
                tracing::info!(upload = %choice.candidate.release.name, instead = %other.candidate.release.name, "playing a ready upload instead");
                measure_later(app, &other, path);
                return Ok((other, video));
            }
            Err(ReadError::Hangs) => return Err(ReadError::Hangs.into()),
            Err(ReadError::Broken) => _ = unreadable(app, &other, ReadError::Broken),
            Err(ReadError::Missing) => {}
        }
    }
    let Some(next) = next.filter(|_| trouble.upload) else { return Err(trouble) };
    let next = keep_replacement(app, choice, &next).unwrap_or(next);
    tracing::info!(upload = %choice.candidate.release.name, instead = %next.candidate.release.name, "trying another upload instead");
    match open(app, &next, beginning).await {
        Ok(video) => Ok((next, video)),
        Err(_) => Err(trouble),
    }
}

/// What to try, from `streams::alternatives`, which has already left out
/// everything that must not replace the choice: the ready ones, which cost
/// nothing, smallest first; and one to fetch, the same upload from another
/// indexer or else the next card.
fn in_order(choice: &Choice, mut others: Vec<Choice>) -> (Vec<Choice>, Option<Choice>) {
    let plain = |choice: &Choice| {
        choice.candidate.release.name.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect::<String>()
    };
    let name = plain(choice);
    others.sort_by_key(|other| other.rank);
    let another_indexer = |other: &&Choice| other.candidate.release.indexer != choice.candidate.release.indexer;
    let same = others.iter().filter(another_indexer).find(|other| plain(other) == name);
    // The same name at the same indexer is most likely the same dead files.
    let next = same.or_else(|| others.iter().find(|other| plain(other) != name && !other.candidate.library)).cloned();
    others.retain(|other| other.candidate.ready.is_some());
    others.sort_by_key(|other| match other.candidate.release.size {
        0 => u64::MAX,
        size => size,
    });
    others.truncate(8);
    (others, next)
}

fn replacement(app: &App, choice: &Choice) -> Option<Choice> {
    let saved = app.db.cached(&format!("play:{}", choice.candidate.id)).ok()??;
    streams::choice(app, std::str::from_utf8(&saved).ok()?).filter(|other| other.target == choice.target)
}

/// Saved before the work starts, so seeks, retries and a restart in the middle
/// of the film use the same file and never fetch a third one. Returns the
/// replacement another request chose first.
fn keep_replacement(app: &App, choice: &Choice, other: &Choice) -> Option<Choice> {
    let row = params![format!("play:{}", choice.candidate.id), other.candidate.id.as_bytes(), now() + KEEP_REPLACEMENT, now()];
    let saved = app.db.with(|db| {
        let sql = "INSERT INTO cache VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value, \
                   expires_at=excluded.expires_at WHERE expires_at<=?4";
        db.execute(sql, row)
    });
    match saved {
        Ok(0) => replacement(app, choice).filter(|first| first.candidate.id != other.candidate.id),
        Ok(_) => None,
        Err(error) => {
            tracing::warn!("a replacement could not be saved: {error:#}");
            None
        }
    }
}

/// Reads the real languages for next time; never delays the film. A verdict
/// that the file has no video at all hides the upload.
fn measure_later(app: &App, choice: &Choice, path: &str) {
    if choice.candidate.library || choice.candidate.measured.is_some() {
        return;
    }
    {
        let mut asked = app.playback.play.measured.lock().unwrap_or_else(|e| e.into_inner());
        asked.retain(|_, at| at.elapsed() < Duration::from_secs(6 * 60 * 60));
        if asked.insert(path.to_string(), Instant::now()).is_some() {
            return;
        }
    }
    let (app, choice, path) = (app.clone(), choice.clone(), path.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(MEASURE_AFTER).await;
        if let Err(error) = measure::measure(&app, &choice.target, &choice.candidate, &path).await {
            tracing::info!(upload = %choice.candidate.release.name, "not measured: {error:#}");
            if error.downcast_ref::<measure::Unplayable>().is_some() {
                // Other episodes of a pack may be fine.
                let episode = if choice.candidate.facts.season_pack { choice.target.stremio_id() } else { String::new() };
                avoid(&app, &choice, "unplayable", &episode, UNPLAYABLE);
            }
        }
    });
}

impl State {
    /// True once per person and choice: 60 % into an episode that is really
    /// being watched, not only looked at.
    fn nearly_done(&self, viewer: &Viewer, playing: &Choice, bytes: u64, position: u64, size: u64) -> bool {
        if playing.target.kind != Kind::Series {
            return false;
        }
        let mut progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        if progress.len() >= 1000 {
            progress.retain(|_, p| p.since.elapsed() < Duration::from_secs(6 * 60 * 60));
        }
        let key = (viewer.person.id.clone(), playing.candidate.id.clone());
        let p = progress.entry(key).or_insert_with(|| Progress { since: Instant::now(), sent: 0, asked: false });
        p.sent += bytes;
        let watching = p.since.elapsed() >= Duration::from_secs(5 * 60) && p.sent >= size / 4 && position >= size / 5 * 3;
        watching && !std::mem::replace(&mut p.asked, true)
    }
}

#[cfg(test)]
mod tests;
