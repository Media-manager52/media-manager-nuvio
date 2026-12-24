//! One careful way to ask TMDB, TVDB and Cinemeta: from the cache when it is
//! fresh, once for everybody who asks at the same time, and with the old
//! answer when the service is slow or down.
use std::{
    collections::HashMap,
    fmt,
    sync::{
        LazyLock, Mutex, MutexGuard,
        atomic::{AtomicI64, Ordering},
    },
    time::{Duration, Instant},
};

use futures::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use reqwest::{RequestBuilder, StatusCode, header::RETRY_AFTER};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use crate::{app::App, db::now};

/// One lookup may take this long, also after the person stopped waiting: the
/// answer is then in the cache for the next one.
const LONGEST: Duration = Duration::from_secs(10);
/// With an old answer at hand nobody waits longer than this for a new one.
const WAIT_WITH_OLD: Duration = Duration::from_millis(1500);
const MOST_BYTES: usize = 16 << 20;
/// "Not found" is asked again soon: editors add new titles within hours.
const KEEP_NOT_FOUND: i64 = 3600;
/// How long an old answer is good for after a failure.
const KEEP_OLD: i64 = 600;
const DELETE_AFTER: i64 = 90 * 86400;
const FIRST_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 1000 });
const LONGEST_PAUSE: Duration = Duration::from_secs(300);

/// Never holds an address with a key.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// The service answered and does not know the title.
    NotFound,
    /// HTTP 401; the name of the service.
    Refused(String),
    Other(String),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Failure::NotFound => f.write_str("the title is not known there"),
            Failure::Refused(name) => write!(f, "{name} refused the key"),
            Failure::Other(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for Failure {}

pub type Answer = Result<Value, Failure>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

type Job = (tokio::task::AbortHandle, Shared<BoxFuture<'static, Answer>>);
static RUNNING: LazyLock<Mutex<HashMap<String, Job>>> = LazyLock::new(Default::default);

/// Runs `work` once for everybody who asks for `key` meanwhile. It goes on
/// when the caller gives up.
pub async fn once(key: String, work: impl Future<Output = Answer> + Send + 'static) -> Answer {
    let job = {
        let mut running = lock(&RUNNING);
        running.retain(|_, (task, _)| !task.is_finished());
        match running.get(&key) {
            Some((_, job)) => job.clone(),
            None => {
                let task = tokio::spawn(work);
                let handle = task.abort_handle();
                let job = async move { task.await.unwrap_or_else(|_| Err(Failure::Other("the lookup stopped unexpectedly".into()))) }
                    .boxed()
                    .shared();
                running.insert(key, (handle, job.clone()));
                job
            }
        }
    };
    job.await
}

/// The answer for `key`, and else what `work` gives with the seconds to keep it.
/// `place` is the service's base address.
pub async fn cached(
    app: &App,
    place: &str,
    key: String,
    work: impl Future<Output = Result<(Value, i64), Failure>> + Send + 'static,
) -> anyhow::Result<Value> {
    let known = stored(app, &key);
    if let Some((value, true)) = known {
        return usable(value);
    }
    let old = known.map(|(value, _)| value).filter(|value| !value.is_null());
    let job = once(format!("{place} {key}"), {
        let app = app.clone();
        async move {
            // Somebody else may have finished between our look and our turn.
            if let Some((value, true)) = stored(&app, &key) {
                return if value.is_null() { Err(Failure::NotFound) } else { Ok(value) };
            }
            let answer = tokio::time::timeout(LONGEST, work).await.unwrap_or_else(|_| Err(Failure::Other("no answer in time".into())));
            let saved = match &answer {
                Ok((value, seconds)) => serde_json::to_vec(value).map_err(Into::into).and_then(|text| app.db.cache(&key, &text, *seconds)),
                Err(Failure::NotFound) => app.db.cache(&key, b"null", KEEP_NOT_FOUND),
                Err(_) => app.db.with(|c| {
                    c.execute("UPDATE cache SET expires_at=?2 WHERE key=?1 AND value<>x'6e756c6c'", params![key, now() + KEEP_OLD])?;
                    Ok(())
                }),
            };
            if let Err(error) = saved.and_then(|()| tidy(&app)) {
                tracing::warn!(%error, "the metadata cache could not be written");
            }
            answer.map(|(value, _)| value)
        }
    });
    match old {
        None => Ok(job.await?),
        Some(old) => match tokio::time::timeout(WAIT_WITH_OLD, job).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(Failure::NotFound)) => Err(Failure::NotFound.into()),
            Ok(Err(_)) | Err(_) => Ok(old),
        },
    }
}

/// The saved answer, however old, without asking anybody.
pub fn known(app: &App, key: &str) -> Option<Value> {
    stored(app, key).map(|(value, _)| value).filter(|value| !value.is_null())
}

fn usable(value: Value) -> anyhow::Result<Value> {
    if value.is_null() { Err(Failure::NotFound.into()) } else { Ok(value) }
}

/// The saved answer and whether it is fresh.
fn stored(app: &App, key: &str) -> Option<(Value, bool)> {
    let row: Option<(Vec<u8>, i64)> = app
        .db
        .with(|c| c.query_row("SELECT value, expires_at FROM cache WHERE key=?1", [key], |r| Ok((r.get(0)?, r.get(1)?))).optional())
        .ok()
        .flatten();
    row.and_then(|(text, until)| Some((serde_json::from_slice(&text).ok()?, until > now())))
}

/// Expired rows stay as the answer for a day the service is down, not for ever.
fn tidy(app: &App) -> anyhow::Result<()> {
    static LAST: AtomicI64 = AtomicI64::new(0);
    if now() - LAST.load(Ordering::Relaxed) < 86400 {
        return Ok(());
    }
    LAST.store(now(), Ordering::Relaxed);
    delete_old(app)
}

pub(super) fn delete_old(app: &App) -> anyhow::Result<()> {
    app.db.with(|c| c.execute("DELETE FROM cache WHERE expires_at<?1", [now() - DELETE_AFTER]))?;
    Ok(())
}

/// Per host: no request before this moment, and the last pause.
static PAUSES: LazyLock<Mutex<HashMap<String, (Instant, Duration)>>> = LazyLock::new(Default::default);

fn pause_left(host: &str) -> Duration {
    lock(&PAUSES).get(host).map_or(Duration::ZERO, |(until, _)| until.saturating_duration_since(Instant::now()))
}

/// Doubles the pause for each new round of "too many requests", and never
/// waits shorter than the service asked for.
fn pause(host: &str, asked: Duration) {
    let mut pauses = lock(&PAUSES);
    let (until, last) = pauses.get(host).copied().unwrap_or((Instant::now(), Duration::ZERO));
    // Requests already on their way get the same answer; that is one round.
    let next = if until > Instant::now() { last } else { last * 2 };
    let next = next.max(FIRST_PAUSE).max(asked).min(LONGEST_PAUSE);
    pauses.insert(host.into(), (until.max(Instant::now() + next), next));
}

/// Sends a GET (or a sign-in) and reads the JSON answer. `name` is for errors.
pub async fn json(name: &str, request: RequestBuilder) -> Answer {
    let other = |text: String| Failure::Other(format!("{name} {text}"));
    let (client, request) = request.header("Accept", "application/json").build_split();
    let request = request.map_err(|e| other(format!("request is not valid: {}", e.without_url())))?;
    let host = request.url().origin().ascii_serialization();
    let mut last_try = false;
    loop {
        let wait = pause_left(&host);
        if wait > LONGEST / 2 {
            return Err(other("asked for a pause (HTTP 429)".into()));
        }
        tokio::time::sleep(wait).await;
        let again = request.try_clone().ok_or_else(|| other("request cannot be sent".into()))?;
        let mut response = client.execute(again).await.map_err(|e| other(format!("is unreachable: {}", e.without_url())))?;
        match response.status() {
            StatusCode::TOO_MANY_REQUESTS => {
                let asked = response.headers().get(RETRY_AFTER).and_then(|v| v.to_str().ok()?.trim().parse().ok()).unwrap_or(0);
                pause(&host, Duration::from_secs(asked));
                if last_try {
                    return Err(other("answered HTTP 429".into()));
                }
                last_try = true;
                continue;
            }
            StatusCode::NOT_FOUND => return Err(Failure::NotFound),
            StatusCode::UNAUTHORIZED => return Err(Failure::Refused(name.into())),
            status if !status.is_success() => return Err(other(format!("answered HTTP {}", status.as_u16()))),
            _ => {}
        }
        if let Some((_, last)) = lock(&PAUSES).get_mut(&host) {
            *last = Duration::ZERO;
        }
        let mut body = Vec::new();
        while let Some(part) = response.chunk().await.map_err(|e| other(format!("stopped in the middle: {}", e.without_url())))? {
            if body.len() + part.len() > MOST_BYTES {
                return Err(other("sent too much".into()));
            }
            body.extend_from_slice(&part);
        }
        // serde's error text can quote the answer; that is of no use here.
        return serde_json::from_slice(&body).map_err(|_| other("did not send valid JSON".into()));
    }
}
