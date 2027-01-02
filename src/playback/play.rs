//! `/usenet/{id}`: finds a file that plays and sends the asked part of it.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    body::Body,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use rusqlite::params;

use self::send::{Part, ReadError, Reads, Video, refusal};
use super::{live, message};
use crate::{
    altmount::{self, Failure},
    app::App,
    config::Mode,
    db::now,
    measure,
    model::Viewer,
    nightly, people,
    streams::{self, Choice},
    usenet::native,
};

pub(super) mod send;

/// Allow one full cold start (AltMount alone can take 100s), shared across all attempts.
const PLAY_LIMIT: Duration = Duration::from_secs(130);
/// Uploads fetched for one press on a card and in all, as players ask again by
/// themselves.
const MOST_FETCHED: usize = 5;
const MOST_TRIED: usize = 10;
const MOST_ROUNDS: usize = 12;
/// A replacement stays with its card for as long as the card can play.
const KEEP_REPLACEMENT: i64 = 24 * 60 * 60;
/// The first seconds of a film should not share the line with ffprobe.
const MEASURE_AFTER: Duration = Duration::from_secs(5);
const UNREADABLE: i64 = 2 * 60 * 60;
const UNPLAYABLE: i64 = 7 * 24 * 60 * 60;

#[derive(Default)]
pub struct State {
    pub(super) reads: Reads,
    providers: native::Providers,
    measured: Mutex<HashMap<String, Instant>>,
}

/// Why a choice did not play, and what to do about it.
#[derive(Clone)]
struct Trouble {
    status: StatusCode,
    text: &'static str,
    /// Something is wrong with this very upload or its indexer, so another is
    /// worth a grab. A slow or silent AltMount says nothing about it.
    upload: bool,
    /// Nothing can be fetched from the same indexer now.
    indexer: bool,
    /// The mount does not answer: no other file will either.
    hangs: bool,
}

impl From<Failure> for Trouble {
    fn from(failure: Failure) -> Self {
        let (text, upload) = match &failure {
            Failure::Unsupported => ("Formatet understøttes ikke. Vælg en anden kilde.", true),
            Failure::Dead => ("Udgivelsen kan ikke afspilles: dele af filen mangler på Usenet. Vælg en anden kilde.", true),
            Failure::Failed => ("Udgivelsen kunne ikke hentes eller åbnes. Vælg en anden kilde.", true),
            Failure::EpisodeMissing => ("Udgivelsen indeholder ikke afsnittet. Vælg en anden kilde.", true),
            Failure::NotDelivered => ("Indexeren kan ikke levere udgivelsen lige nu. Vælg en anden kilde.", true),
            Failure::Unavailable => ("Media Manager kan ikke klargøre lige nu. Prøv igen om lidt.", false),
        };
        Trouble { status: StatusCode::SERVICE_UNAVAILABLE, text, upload, indexer: failure == Failure::NotDelivered, hangs: false }
    }
}

impl From<ReadError> for Trouble {
    fn from(error: ReadError) -> Self {
        let (status, text) = error.answer();
        Trouble { status, text, upload: error == ReadError::Broken, indexer: false, hangs: error == ReadError::Hangs }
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
        return tokio::time::timeout(PLAY_LIMIT, about(&app, &choice, &headers)).await.unwrap_or_else(|_| timed_out());
    }
    let only_prepare = headers.get("x-mm-prepare").is_some_and(|v| v == "1");
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).unwrap_or_default().trim();
    let beginning = only_prepare || range.is_empty() || range.starts_with("bytes=0-");
    let asked = Instant::now();
    if beginning {
        nightly::play_pressed(&app, &choice.target);
    }
    // Over the limit or stopped by the owner: say so now, not after two minutes
    // and a wasted grab.
    if !only_prepare && let Some(text) = live::refusal(&app, &viewer, &choice.target) {
        return message::answer(&app, &text, &headers).await;
    }
    let mut pending = None;
    let search = find(&app, &viewer, &choice, beginning, &headers, &mut pending);
    let result = tokio::time::timeout(PLAY_LIMIT, search).await;
    let (playing, video) = match result {
        Ok(Ok(found)) => found,
        Ok(Err(trouble)) => return refusal(trouble.status, trouble.text),
        Err(_) => {
            if let Some(key) = pending {
                altmount::cancel_unused(&app, &key);
            }
            return timed_out();
        }
    };
    if only_prepare {
        let mut answer = refusal(StatusCode::NO_CONTENT, "");
        answer.headers_mut().remove(header::CONTENT_TYPE);
        return answer;
    }
    let source = video.source.clone();
    if headers.get("x-mm-resume").is_some_and(|expected| expected != source) {
        return refusal(StatusCode::PRECONDITION_FAILED, "Filen er ændret.");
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
    let (counter, reads) = (transfer.clone(), app.playback.play.reads.clone());
    let sent = move |bytes, last| {
        if last {
            counter.complete();
        }
        if counter.sent(bytes) {
            nightly::next_episode(&app, &viewer, &playing);
        }
    };
    let mut response = video.send(&reads, part, sent, async move { transfer.stopped().await }).await;
    if headers.contains_key("x-mm-relay") && response.status().is_success() {
        response.headers_mut().insert("x-mm-source", source);
    }
    response
}

fn timed_out() -> Response {
    refusal(StatusCode::GATEWAY_TIMEOUT, "Tidsgrænsen for klargøring er nået. Prøv igen eller vælg en anden kilde.")
}

/// HEAD: everything about a file that is there, else only that it can be
/// asked for. Only native mode can prepare a cold mapping here.
async fn about(app: &App, choice: &Choice, headers: &HeaderMap) -> Response {
    let other = replacement(app, choice);
    let choice = other.as_ref().map_or(choice, |r| &r.choice);
    match try_native(app, choice, headers, true).await {
        Ok(Some(video)) => return video.asked(headers).map_or_else(|answer| answer, |part| video.head(part)),
        Err(error) => return refusal(error.status, error.text),
        Ok(None) => {}
    }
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

/// The same for a file that is to be played. AltMount can have found holes in
/// it since it was prepared; asked only at the beginning of a playback.
async fn open_sound(app: &App, choice: &Choice, path: &str, beginning: bool) -> Result<Video, ReadError> {
    let bad = async { beginning && altmount::turned_bad(app, &choice.candidate, path).await };
    match tokio::join!(open_path(app, path, beginning), bad) {
        (Ok(_), true) => Err(ReadError::Broken),
        (video, _) => video,
    }
}

// Library cards only have a mount path.
async fn try_native(app: &App, choice: &Choice, headers: &HeaderMap, head: bool) -> Result<Option<Video>, Trouble> {
    let config = &app.config.usenet;
    if config.mode == Mode::Altmount || choice.candidate.library {
        return Ok(None);
    }
    let work = async {
        if app.config.usenet_providers_path().is_none() {
            return Err(Failure::Unavailable);
        }
        let stream = native::Stream::open(app, &app.playback.play.providers, &choice.target, &choice.candidate).await?;
        Video::native(&app.playback.play.reads, stream, headers, head).await
    };
    match work.await {
        Ok(video) => Ok(Some(video)),
        Err(failure) => {
            tracing::warn!(?failure,mode=?config.mode,card=%choice.candidate.id,"native Usenet playback failed");
            if config.mode == Mode::Auto {
                return Ok(None);
            }
            let mut trouble = Trouble::from(failure.clone());
            if failure == Failure::Unavailable {
                trouble.text = "Native Usenet er utilgængelig. Kontrollér providers_file og forbindelsen til Usenet.";
            } else if failure == Failure::Unsupported {
                trouble.text = "Formatet understøttes ikke af Native Usenet. Vælg en anden kilde.";
            } else if failure == Failure::Failed {
                trouble.text = "Native Usenet kunne ikke læse udgivelsen. Vælg en anden kilde.";
            }
            Err(trouble)
        }
    }
}

/// Opens the file of one choice, prepared first when it is not there.
async fn open(app: &App, choice: &Choice, beginning: bool, headers: &HeaderMap, pending: &mut Option<String>) -> Result<Video, Trouble> {
    if beginning && unplayable(app, choice) {
        return Err(Failure::Failed.into());
    }
    if let Some(video) = try_native(app, choice, headers, false).await? {
        if beginning
            && reserve_measurement(app, choice, format!("native:{}:{}", upload(choice), measure::part(&choice.target)))
            && let Some(stream) = video.probe_stream()
        {
            let (app, choice) = (app.clone(), choice.clone());
            tokio::spawn(async move {
                tokio::time::sleep(MEASURE_AFTER).await;
                let source = probe_native(stream);
                measure_native(&app, &choice, source).await;
            });
        }
        return Ok(video);
    }
    if let Some(path) = &choice.candidate.ready {
        match open_sound(app, choice, path, beginning).await {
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
    // AltMount already spawns a shared task. Keep its key only while waiting.
    *pending = Some(altmount::job_key(&choice.target, &choice.candidate));
    let prepared = altmount::prepare(app, &choice.target, &choice.candidate, false).await;
    *pending = None;
    let prepared = prepared?;
    match open_sound(app, choice, &prepared.path, beginning).await {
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
        avoid(app, choice, "unreadable", &choice.target.id, UNREADABLE);
    }
    error.into()
}

fn avoid(app: &App, choice: &Choice, reason: &str, title_id: &str, seconds: i64) {
    if !choice.candidate.library {
        altmount::avoid(app, &choice.candidate.release, title_id, reason, seconds);
    }
}

/// A measurement found no video in it: hides the upload, and its card gives way
/// to the next one.
pub(crate) fn note_unplayable(app: &App, choice: &Choice) {
    // Other episodes of a pack may be fine.
    let facts = &choice.candidate.facts;
    let several = facts.season_pack || facts.complete_series || facts.episodes.len() > 1 || facts.seasons.len() > 1;
    avoid(app, choice, "unplayable", &choice.target.id, if several { UNREADABLE } else { UNPLAYABLE });
}

/// Did a measurement find no video in it? A player that tries again gets the
/// next choice. Not asked during a film: the file must not change then.
pub(crate) fn unplayable(app: &App, choice: &Choice) -> bool {
    let sql = "SELECT EXISTS(SELECT 1 FROM avoid WHERE upload=?1 AND title_id IN ('',?2) AND reason='unplayable' AND until>?3)";
    let row = params![choice.candidate.release.upload_key(), choice.target.id, now()];
    !choice.candidate.library && app.db.with(|db| db.query_row(sql, row, |r| r.get(0))).unwrap_or(false)
}

/// The chosen file, or another upload when it cannot play. Old uploads are often
/// dead, so at the beginning a few are tried, each once: a player that asks
/// again goes on where this came to. Never in the middle of a film: the bytes
/// of another file are no use there.
async fn find(
    app: &App,
    viewer: &Viewer,
    choice: &Choice,
    beginning: bool,
    headers: &HeaderMap,
    pending: &mut Option<String>,
) -> Result<(Choice, Video), Trouble> {
    let mut fetched = 1;
    let (mut first, mut broken) = (None, Vec::new());
    // Every round has one more upload behind it; the limit is for the unforeseen.
    for _ in 0..MOST_ROUNDS {
        let before = replacement(app, choice);
        let playing = before.as_ref().map_or(choice, |r| &r.choice).clone();
        let trouble = match open(app, &playing, beginning, headers, pending).await {
            Ok(video) => return Ok((playing, video)),
            // Stopped by the owner meanwhile: then no other upload either.
            Err(trouble) if !beginning || trouble.hangs || live::refusal(app, viewer, &choice.target).is_some() => return Err(trouble),
            Err(trouble) => trouble,
        };
        let mut tried = before.as_ref().map(|r| r.tried.clone()).unwrap_or_default();
        tried.extend([upload(choice), upload(&playing)]);
        let may_fetch = trouble.upload && fetched < MOST_FETCHED && tried.len() < MOST_TRIED;
        let possible = |other: &Choice| {
            !trouble.indexer || other.candidate.ready.is_some() || other.candidate.release.indexer != playing.candidate.release.indexer
        };
        let mut others = others(app, viewer, choice, &tried, may_fetch, possible).await;
        others.retain(|other| !broken.contains(&upload(other)));
        // Mount-ready uploads still cost a grab in native mode. Route them
        // through the normal bounded fetch loop instead of bypassing native.
        if app.config.usenet.mode == Mode::Native {
            others.retain(|other| !other.candidate.library);
            for other in &mut others {
                other.candidate.ready = None;
            }
        }
        let (ready, _) = in_order(&playing, others.clone());
        let mut found = None;
        for other in ready {
            let path = other.candidate.ready.as_deref().unwrap_or_default();
            match open_sound(app, &other, path, beginning).await {
                Ok(video) => {
                    found = Some((other, video));
                    break;
                }
                Err(ReadError::Hangs) => return Err(ReadError::Hangs.into()),
                Err(ReadError::Broken) => {
                    broken.push(upload(&other));
                    unreadable(app, &other, ReadError::Broken);
                }
                Err(ReadError::Missing) => {}
            }
        }
        // What the person is told is about the card they chose.
        let trouble = first.get_or_insert(trouble).clone();
        let now_playing = before.map(|r| r.choice.candidate.id);
        if let Some((other, video)) = found {
            // Another request chose first: the next round opens that one.
            if !replace(app, choice, now_playing.as_deref(), &other, tried) {
                continue;
            }
            tracing::info!(upload = %choice.candidate.release.name, instead = %other.candidate.release.name, "playing a ready upload instead");
            measure_later(app, &other, other.candidate.ready.as_deref().unwrap_or_default());
            return Ok((other, video));
        }
        others.retain(|other| !broken.contains(&upload(other)));
        let Some(next) = in_order(&playing, others).1.filter(|_| may_fetch) else { return Err(trouble) };
        if replace(app, choice, now_playing.as_deref(), &next, tried) {
            fetched += 1;
            tracing::info!(upload = %choice.candidate.release.name, instead = %next.candidate.release.name, "trying another upload instead");
        }
    }
    Err(first.unwrap_or_else(|| Failure::Unavailable.into()))
}

/// The same for one upload in every list.
fn upload(choice: &Choice) -> String {
    let c = &choice.candidate;
    if c.release.guid.is_empty() { format!("file {}", c.ready.as_deref().unwrap_or(&c.id)) } else { c.release.upload_key() }
}

/// What may play instead of `choice` and was not tried, from its list, and else
/// from a new look at the search.
async fn others(
    app: &App,
    viewer: &Viewer,
    choice: &Choice,
    tried: &[String],
    look_again: bool,
    possible: impl Fn(&Choice) -> bool,
) -> Vec<Choice> {
    let mut others = streams::alternatives(app, choice);
    let (worker, target) = (app.clone(), choice.target.clone());
    let ready = if app.config.usenet.mode == Mode::Native {
        Vec::new()
    } else {
        app.playback.play.reads.run(move || Ok(altmount::ready_for(&worker, &target))).await.unwrap_or_default()
    };
    for other in others.iter_mut().filter(|other| other.candidate.ready.is_none()) {
        let same =
            |c: &&crate::model::Candidate| !c.release.guid.is_empty() && c.release.upload_key() == other.candidate.release.upload_key();
        other.candidate.ready = ready.iter().find(same).and_then(|c| c.ready.clone());
    }
    let wanted = |other: &Choice| other.target == choice.target && !tried.contains(&upload(other)) && possible(other);
    others.retain(wanted);
    if others.is_empty() && look_again {
        others = streams::look_again(app, viewer, choice).await;
        others.retain(wanted);
    }
    others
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

/// What plays instead of a card, and the uploads that could not.
#[derive(Debug)]
struct Replacement {
    choice: Choice,
    tried: Vec<String>,
}

fn replacement(app: &App, choice: &Choice) -> Option<Replacement> {
    let saved = app.db.cached(&format!("play:{}", choice.candidate.id)).ok()??;
    let (id, tried): (String, Vec<String>) = serde_json::from_slice(&saved).ok()?;
    streams::choice(app, &id).filter(|other| other.target == choice.target).map(|choice| Replacement { choice, tried })
}

/// Saved before the work starts, so seeks, retries and a restart in the middle
/// of the film use the same file. False when another request has changed it
/// since `before` played; then that one counts, unless it cannot be read or is
/// no longer known.
fn replace(app: &App, choice: &Choice, before: Option<&str>, other: &Choice, mut tried: Vec<String>) -> bool {
    tried.sort();
    tried.dedup();
    let value = serde_json::json!((&other.candidate.id, tried)).to_string().into_bytes();
    let row = params![format!("play:{}", choice.candidate.id), value, now() + KEEP_REPLACEMENT, now(), before];
    let saved = app.db.with(|db| {
        let sql = "INSERT INTO cache VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value, \
                   expires_at=excluded.expires_at WHERE expires_at<=?4 \
                   OR CASE WHEN json_valid(CAST(value AS TEXT)) THEN CAST(value AS TEXT)->>0=?5 \
                   OR NOT EXISTS(SELECT 1 FROM choices WHERE id=CAST(value AS TEXT)->>0) ELSE 1 END";
        db.execute(sql, row)
    });
    saved.inspect_err(|error| tracing::warn!("a replacement could not be saved: {error:#}")).is_ok_and(|changed| changed == 1)
}

fn probe_route(stream: native::Stream, stop: tokio_util::sync::CancellationToken) -> axum::routing::MethodRouter {
    let stream = Arc::new(stream);
    let reads = Reads::default();
    axum::routing::get(move |method: axum::http::Method, headers: HeaderMap| {
        let (stream, reads, stop) = (stream.clone(), reads.clone(), stop.clone());
        async move {
            if stop.is_cancelled() {
                return StatusCode::GONE.into_response();
            }
            // Defer reading until send(), so HEAD and invalid ranges cost no articles.
            let video = Video::from_native(stream.fresh());
            let part = match video.asked(&headers) {
                Ok(part) => part,
                Err(response) => return response,
            };
            if method == axum::http::Method::HEAD {
                return video.head(part);
            }
            tokio::select! {
                response = video.send(&reads, part, |_, _| {}, stop.clone().cancelled_owned()) => response,
                _ = stop.cancelled() => StatusCode::GONE.into_response(),
            }
        }
    })
}

async fn probe_native(stream: native::Stream) -> anyhow::Result<crate::model::Measured> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let path = format!("/{}", uuid::Uuid::new_v4());
    let url = format!("http://{}{path}", listener.local_addr()?);
    let stop = tokio_util::sync::CancellationToken::new();
    let _guard = stop.clone().drop_guard();
    let router = axum::Router::new().route(&path, probe_route(stream, stop.clone()));
    let server = axum::serve(listener, router).with_graceful_shutdown(stop.cancelled_owned());
    tokio::select! {
        result = measure::read_http(&url) => result,
        result = server => { result?; anyhow::bail!("probe server stopped") }
    }
}

async fn measure_native(app: &App, choice: &Choice, source: impl Future<Output = anyhow::Result<crate::model::Measured>>) {
    // Even an invalid-data verdict may be a transient article read failure.
    if let Err(error) = measure::measure_with(app, &choice.target, &choice.candidate, source).await {
        tracing::info!(upload = %choice.candidate.release.name, "native upload not measured: {error:#}");
    }
}

fn reserve_measurement(app: &App, choice: &Choice, key: String) -> bool {
    if choice.candidate.library || choice.candidate.measured.is_some() {
        return false;
    }
    let mut asked = app.playback.play.measured.lock().unwrap_or_else(|e| e.into_inner());
    asked.retain(|_, at| at.elapsed() < Duration::from_secs(6 * 60 * 60));
    asked.insert(key, Instant::now()).is_none()
}

/// Reads the real languages for next time; never delays the film. A verdict
/// that the file has no video at all hides the upload.
fn measure_later(app: &App, choice: &Choice, path: &str) {
    if !reserve_measurement(app, choice, path.to_string()) {
        return;
    }
    let (app, choice, path) = (app.clone(), choice.clone(), path.to_string());
    tokio::spawn(async move {
        tokio::time::sleep(MEASURE_AFTER).await;
        if let Err(error) = measure::measure(&app, &choice.target, &choice.candidate, &path).await {
            tracing::info!(upload = %choice.candidate.release.name, "not measured: {error:#}");
            if error.downcast_ref::<measure::Unplayable>().is_some() {
                note_unplayable(&app, &choice);
            }
        }
    });
}

#[cfg(test)]
mod tests;
