//! Hands an NZB to AltMount and waits until the video can be read.
mod client;
pub mod files;
mod flights;
pub(crate) mod nzbs;
pub mod providers;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use regex::Regex;
use rusqlite::params;
use sha2::{Digest, Sha256};

use crate::{
    app::App,
    db::now,
    indexers::{self, budget::Unavailable},
    model::{Candidate, Kind, Release, Target},
    names,
};
use client::Trouble;
use flights::Flights;

const DEAD_FOR: i64 = 7 * 24 * 3600;
const FAILED_FOR: i64 = 2 * 3600;
/// This many failures in a day hide an upload for the title for a week.
const TOO_OFTEN: usize = 3;
/// The whole job: the NZB, AltMount's work and a margin.
const LONGEST: Duration = Duration::from_secs(client::PATIENCE + 15);
/// How long the mount may take to show a file AltMount says is ready.
const VISIBLE_WAIT: Duration = if cfg!(test) { Duration::from_millis(300) } else { Duration::from_secs(5) };

#[cfg(test)]
type MockRequest = tokio::sync::oneshot::Sender<&'static str>;

pub struct State {
    #[cfg(test)]
    pub(crate) mock_requests: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<MockRequest>>,
    file_slots: Arc<tokio::sync::Semaphore>,
    jobs: Flights<Result<Prepared, Failure>>,
    nzbs: Flights<Result<Arc<Vec<u8>>, Trouble>>,
    /// When each upload (with title) failed without a clear reason.
    failures: Mutex<HashMap<(String, String), Vec<i64>>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            file_slots: Arc::new(tokio::sync::Semaphore::new(16)),
            #[cfg(test)]
            mock_requests: Default::default(),
            jobs: Flights::default(),
            nzbs: Flights::default(),
            failures: Mutex::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// The articles are gone; this upload can never play.
    Dead,
    /// This engine cannot play the format.
    Unsupported,
    /// AltMount or the indexer could not open this upload.
    Failed,
    /// The upload plays but does not hold the asked episode.
    EpisodeMissing,
    /// The indexer cannot send NZBs now, so an upload from another one may work.
    NotDelivered,
    /// AltMount is not answering; nothing is wrong with the upload.
    Unavailable,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prepared {
    /// Path below the mount, starting with `/`.
    pub path: String,
    pub size: u64,
}

fn category(app: &App) -> &str {
    Some(app.config.altmount.category.as_str()).filter(|name| !name.is_empty()).unwrap_or("nuvio")
}

/// Runs file work aside: a mount that hangs must not stop the program.
pub(crate) async fn aside<T: Send + 'static>(app: &App, work: impl FnOnce(&App) -> T + Send + 'static) -> Option<T> {
    let job = async {
        let slot = app.altmount.file_slots.clone().acquire_owned().await.ok()?;
        let app = app.clone();
        tokio::task::spawn_blocking(move || {
            // A timed-out mount call keeps its slot until the OS returns.
            let _slot = slot;
            work(&app)
        })
        .await
        .ok()
    };
    tokio::time::timeout(Duration::from_secs(5), job).await.ok()?
}

pub(crate) fn job_key(target: &Target, candidate: &Candidate) -> String {
    format!("{}|{}", candidate.release.upload_key(), target.stremio_id())
}

pub(crate) fn cancel_unused(app: &App, key: &str) {
    app.altmount.jobs.cancel_unused(key);
}

/// Reuses a prepared file when it is still there; else downloads the NZB and
/// prepares it. Two calls for one upload share the work, and the work goes on
/// when the person leaves.
pub async fn prepare(app: &App, target: &Target, candidate: &Candidate, background: bool) -> Result<Prepared, Failure> {
    let key = job_key(target, candidate);
    let mut first = true;
    loop {
        let work = {
            let (app, target, candidate) = (app.clone(), target.clone(), candidate.clone());
            async move { run(&app, &target, &candidate, background).await }
        };
        let (result, was_background) = app.altmount.jobs.share(&key, background, work).await;
        let result = result.unwrap_or(Err(Failure::Unavailable));
        // The night job stops earlier than a person may: ask again as a person.
        if first && was_background && !background && matches!(result, Err(Failure::Unavailable | Failure::NotDelivered)) {
            first = false;
            continue;
        }
        return result;
    }
}

async fn run(app: &App, target: &Target, candidate: &Candidate, background: bool) -> Result<Prepared, Failure> {
    let upload = candidate.release.upload_key();
    if !candidate.library && is_dead(app, &upload) {
        return Err(Failure::Dead);
    }
    #[cfg(test)]
    if let Some(requests) = app.altmount.mock_requests.get() {
        let (reply, answer) = tokio::sync::oneshot::channel();
        requests.send(reply).unwrap();
        let trouble = client::failure(reqwest::StatusCode::INTERNAL_SERVER_ERROR, answer.await.unwrap());
        return Err(note_failure(app, target, &candidate.release, trouble));
    }
    if let Some(found) = reuse(app, target, candidate).await? {
        return Ok(found);
    }
    if candidate.library {
        let works = aside(app, |app| files::mount_works(&app.config.altmount.mount)).await;
        return Err(if works == Some(true) { Failure::Failed } else { Failure::Unavailable });
    }
    let path = match tokio::time::timeout(LONGEST, make(app, target, candidate, background)).await {
        Ok(Ok(path)) => path,
        Ok(Err(trouble)) => return Err(note_failure(app, target, &candidate.release, trouble)),
        Err(_) => return Err(Failure::Unavailable),
    };
    let Some(found) = wait_for(app, path).await else {
        tracing::warn!(upload = candidate.release.name, "prepared, but the mount does not show the file");
        return Err(Failure::Unavailable);
    };
    forget_failures(app, target, &upload);
    let mut rows = BTreeMap::from([((target.season, target.episode), found.clone())]);
    if target.kind == Kind::Series {
        for (episode, file) in episodes_beside(app, &found.path, &candidate.release.name).await.unwrap_or_default() {
            rows.entry(episode).or_insert(Prepared { path: file.path, size: file.size });
        }
        // AltMount gives a file without a number only when it is alone, so it
        // is every episode the upload's name states.
        let facts = &candidate.facts;
        if files::episodes_in(files::stem(&found.path)).is_empty()
            && facts.seasons == [target.season]
            && facts.episodes.contains(&target.episode)
        {
            for episode in &facts.episodes {
                rows.entry((target.season, *episode)).or_insert_with(|| found.clone());
            }
        }
    }
    save(app, target, candidate, &rows);
    Ok(found)
}

/// A file prepared earlier, also as another episode of the same pack.
async fn reuse(app: &App, target: &Target, candidate: &Candidate) -> Result<Option<Prepared>, Failure> {
    let size_of = |path: String| aside(app, move |app| files::size(&app.config.altmount.mount, &path).map(|size| Prepared { path, size }));
    let (upload, wanted) = (candidate.release.upload_key(), (target.season, target.episode));
    let rows = app.db.with(|c| {
        c.prepare_cached("SELECT season, episode, path FROM prepared WHERE upload=?1 AND title_id IN ('',?2) ORDER BY prepared_at DESC")?
            .query_map([&upload, &target.id], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<((u16, u16), String)>>>()
    });
    let rows = rows.map_err(|_| Failure::Unavailable)?;
    if !candidate.library {
        if let Some((_, path)) = rows.iter().find(|(episode, _)| *episode == wanted)
            && let Some(found) = size_of(path.clone()).await.ok_or(Failure::Unavailable)?
        {
            return Ok(Some(found));
        }
        if target.kind == Kind::Series
            && let Some((_, path)) = rows.iter().find(|(episode, _)| *episode != wanted)
            && let Some(file) = episodes_beside(app, path, &candidate.release.name).await?.remove(&wanted)
        {
            let found = Prepared { path: file.path, size: file.size };
            save(app, target, candidate, &BTreeMap::from([(wanted, found.clone())]));
            return Ok(Some(found));
        }
    }
    match candidate.ready.clone() {
        Some(path) => size_of(path).await.ok_or(Failure::Unavailable),
        None => Ok(None),
    }
}

async fn episodes_beside(app: &App, path: &str, release: &str) -> Result<BTreeMap<(u16, u16), files::File>, Failure> {
    let Some(folder) = files::import_folder(path, category(app)) else { return Ok(BTreeMap::new()) };
    let release = release.to_string();
    let found = aside(app, move |app| {
        let seen = files::list(&app.config.altmount.mount, &folder)?;
        Some(files::episodes(&folder, &seen.videos, &release))
    });
    Ok(found.await.ok_or(Failure::Unavailable)?.unwrap_or_default())
}

/// Downloads the NZB and lets AltMount open it.
async fn make(app: &App, target: &Target, candidate: &Candidate, background: bool) -> Result<String, Trouble> {
    let release = &candidate.release;
    let nzb = nzb(app, release, background).await?;
    let name = import_name(&release.name, &nzb);
    match client::send(app, target, format!("{name}.nzb"), nzb.to_vec()).await {
        // Without a season number AltMount does not look for the episode.
        Err(trouble @ (Trouble::Unclear | Trouble::Strange)) if target.kind == Kind::Series && target.season == 0 => {
            look(app, target, &name, &release.name, trouble).await
        }
        Err(Trouble::NoVideo) => look(app, target, &name, &release.name, Trouble::Unclear).await,
        Ok(path) if target.season == 0 && target.kind == Kind::Series && is_other_episode(target, &path) => Err(Trouble::NoVideo),
        answer => answer,
    }
}

/// The same for the same NZB, so AltMount knows it again; different for two
/// uploads with one name.
fn import_name(release: &str, nzb: &[u8]) -> String {
    static ODD: LazyLock<Regex> = LazyLock::new(|| Regex::new("[^a-zA-Z0-9._ -]+").expect("fixed pattern"));
    let name = ODD.replace_all(release, "_");
    format!("{}.mm-{}", &name[..name.len().min(140)], hex::encode(&Sha256::digest(nzb)[..12]))
}

fn is_other_episode(target: &Target, path: &str) -> bool {
    let stated = files::episodes_in(files::stem(path));
    !stated.is_empty() && !stated.iter().any(|(season, episode, _)| (*season, *episode) == (target.season, target.episode))
}

/// AltMount calls an import finished when only its .nfo could be fetched, and
/// answers the same when a pack lacks the episode: the first upload is dead,
/// the second is fine for its other episodes. Its files tell which.
async fn look(app: &App, target: &Target, import: &str, release: &str, otherwise: Trouble) -> Result<String, Trouble> {
    let folder = format!("/{}/{import}", category(app));
    let place = folder.clone();
    let seen = aside(app, move |app| files::list(&app.config.altmount.mount, &place)).await.flatten();
    let Some(seen) = seen.filter(|seen| seen.files > 0) else { return Err(otherwise) };
    if seen.videos.is_empty() {
        return Err(Trouble::Dead);
    }
    if target.kind == Kind::Movie {
        return Err(otherwise);
    }
    let mut episodes = files::episodes(&folder, &seen.videos, release);
    episodes.remove(&(target.season, target.episode)).map(|file| file.path).ok_or(Trouble::NoVideo)
}

pub(crate) async fn native_nzb(app: &App, release: &Release) -> Result<Arc<Vec<u8>>, Failure> {
    if is_dead(app, &release.upload_key()) {
        return Err(Failure::Dead);
    }
    nzb(app, release, false).await.map_err(|error| match error {
        Trouble::Outage => Failure::Unavailable,
        Trouble::NoNzb => Failure::NotDelivered,
        _ => Failure::Failed,
    })
}

async fn nzb(app: &App, release: &Release, background: bool) -> Result<Arc<Vec<u8>>, Trouble> {
    let upload = release.upload_key();
    let mut first = true;
    loop {
        let (app_, release) = (app.clone(), release.clone());
        let work = async move { fetch_nzb(&app_, &release, background).await };
        let (body, was_background) = app.altmount.nzbs.share(&upload, background, work).await;
        let body = body.unwrap_or(Err(Trouble::Outage));
        if first && was_background && !background && matches!(body, Err(Trouble::Outage | Trouble::NoNzb)) {
            first = false;
            continue;
        }
        return body;
    }
}

async fn fetch_nzb(app: &App, release: &Release, background: bool) -> Result<Arc<Vec<u8>>, Trouble> {
    let (folder, upload) = (app.config.data_dir.join("nzb"), release.upload_key());
    let (place, key) = (folder.clone(), upload.clone());
    // A removed indexer's cached NZB is not used either.
    let indexer = app.config.indexers.iter().find(|i| i.name == release.indexer && !i.disabled).ok_or(Trouble::NoNzb)?;
    if let Some(body) = aside(app, move |_| nzbs::load(&place, &key)).await.ok_or(Trouble::Outage)? {
        return Ok(Arc::new(body));
    }
    let download = tokio::time::timeout(Duration::from_secs(60), indexers::download(app, indexer, release, background));
    let body = download.await.unwrap_or_else(|_| Err(Unavailable::new(indexer, "is too slow").into())).map_err(|error| {
        tracing::warn!(upload = release.name, %error, "no NZB");
        // Limits and outages say nothing about the upload.
        if error.is::<Unavailable>() { Trouble::NoNzb } else { Trouble::Unclear }
    })?;
    let body = Arc::new(body);
    let copy = body.clone();
    if let Some(Err(error)) = aside(app, move |_| nzbs::store(&folder, &upload, &copy)).await {
        tracing::warn!(%error, "the NZB could not be kept");
    }
    Ok(body)
}

async fn wait_for(app: &App, path: String) -> Option<Prepared> {
    let until = tokio::time::Instant::now() + VISIBLE_WAIT;
    loop {
        let wanted = path.clone();
        if let Some(size) = aside(app, move |app| files::size(&app.config.altmount.mount, &wanted)).await? {
            return Some(Prepared { path, size });
        }
        if tokio::time::Instant::now() >= until {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(if cfg!(test) { 20 } else { 250 })).await;
    }
}

fn save(app: &App, target: &Target, candidate: &Candidate, rows: &BTreeMap<(u16, u16), Prepared>) {
    let upload = candidate.release.upload_key();
    let saved = serde_json::to_string(candidate).map_err(anyhow::Error::from).and_then(|text| {
        app.db.with(|c| {
            let change = c.transaction()?;
            for ((season, episode), file) in rows {
                change.execute(
                    "INSERT OR REPLACE INTO prepared(upload,season,episode,title_id,name,candidate,path,size,prepared_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                    params![upload, season, episode, target.id, candidate.release.name, text, file.path, file.size as i64, now()],
                )?;
            }
            change.commit()
        })
    });
    if let Err(error) = saved {
        tracing::warn!(%error, "the prepared file could not be saved");
    }
}

pub(crate) fn avoid(app: &App, release: &Release, title_id: &str, reason: &str, seconds: i64) {
    // Never shortens a ban the owner made.
    let sql = "INSERT INTO avoid(upload,title_id,name,reason,until) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(upload,title_id)
        DO UPDATE SET name=excluded.name, reason=excluded.reason, until=excluded.until WHERE excluded.until > avoid.until";
    let saved = app.db.with(|c| {
        c.execute("DELETE FROM avoid WHERE until<=?1", [now()])?;
        c.execute(sql, params![release.upload_key(), title_id, release.name, reason, now() + seconds])
    });
    if let Err(error) = saved {
        tracing::warn!(%error, "a failed upload could not be saved");
    }
    // A report failure must never roll back or shorten a ban.
    if matches!(reason, "dead" | "failed") && !release.indexer.is_empty() && !release.guid.is_empty() {
        let at = now();
        let digest = Sha256::digest(release.guid.as_bytes());
        if let Err(error) = app.db.with(|c| {
            c.execute("DELETE FROM indexer_failures WHERE last_at < ?1", [(at / 86400 - 29) * 86400])?;
            c.execute(
                "INSERT INTO indexer_failures VALUES(?1,?2,?3,?4)
                 ON CONFLICT(indexer,digest,reason) DO UPDATE SET last_at=max(last_at,excluded.last_at)",
                params![release.indexer, &digest[..], reason, at],
            )
        }) {
            tracing::warn!(%error, "indexer failure count unavailable");
        }
    }
}

fn is_dead(app: &App, upload: &str) -> bool {
    let sql = "SELECT EXISTS(SELECT 1 FROM avoid WHERE upload=?1 AND title_id='' AND reason='dead' AND until>?2)";
    app.db.with(|c| c.query_row(sql, params![upload, now()], |r| r.get(0))).unwrap_or(false)
}

/// Remembers what the failure says about the upload.
fn note_failure(app: &App, target: &Target, release: &Release, trouble: Trouble) -> Failure {
    match trouble {
        Trouble::Outage => return Failure::Unavailable,
        Trouble::NoNzb => return Failure::NotDelivered,
        Trouble::NoVideo => return Failure::EpisodeMissing,
        // Never hide a format mismatch globally or count it towards repeated
        // failures. Another engine may be able to open the very same upload.
        Trouble::Unsupported => return Failure::Unsupported,
        Trouble::Dead => {
            avoid(app, release, "", "dead", DEAD_FOR);
            return Failure::Dead;
        }
        Trouble::Broken | Trouble::Unclear => avoid(app, release, "", "failed", FAILED_FOR),
        Trouble::Strange => {}
    }
    if trouble != Trouble::Unclear {
        let mut all = app.altmount.failures.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|_, times| times.last().is_some_and(|at| *at > now() - 24 * 3600));
        let key = (release.upload_key(), target.id.clone());
        let times = all.entry(key.clone()).or_default();
        times.retain(|at| *at > now() - 24 * 3600);
        times.push(now());
        if times.len() >= TOO_OFTEN {
            all.remove(&key);
            drop(all);
            avoid(app, release, &target.id, "failed", DEAD_FOR);
        }
    }
    Failure::Failed
}

fn forget_failures(app: &App, target: &Target, upload: &str) {
    app.altmount.failures.lock().unwrap_or_else(|e| e.into_inner()).remove(&(upload.to_string(), target.id.clone()));
    let sql = "DELETE FROM avoid WHERE upload=?1 AND title_id IN ('',?2) AND reason IN ('dead','failed')";
    if let Err(error) = app.db.with(|c| c.execute(sql, [upload, &target.id])) {
        tracing::warn!(%error, "an old failure could not be removed");
    }
}

/// The full path of a prepared file, refused when it leaves the mount.
pub fn on_mount(app: &App, path: &str) -> Option<PathBuf> {
    files::contained(&app.config.altmount.mount, path).filter(|full| full.is_file())
}

/// Prepared files for a target, also from season packs, that are still there.
/// Newest first, without uploads to avoid. Each gets a new id.
pub fn ready_for(app: &App, target: &Target) -> Vec<Candidate> {
    let found = app.db.with(|c| {
        let rows = c
            .prepare_cached(
                "SELECT upload, name, candidate, path FROM prepared WHERE title_id=?1 AND season=?2 AND episode=?3 ORDER BY prepared_at DESC, upload",
            )?
            .query_map(params![target.id, target.season, target.episode], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<Vec<(String, String, String, String)>>>()?;
        let avoided = c
            .prepare_cached("SELECT upload, name FROM avoid WHERE title_id IN ('',?1,?3) AND until>?2")?
            .query_map(params![target.id, now(), target.stremio_id()], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
        Ok((rows, avoided))
    });
    let (rows, avoided) = found.unwrap_or_default();
    let is_avoided = |upload: &str, name: &str| {
        avoided.iter().any(|(bad, bad_name)| {
            bad == upload
                || !bad.contains('|')
                    && (bad_name.eq_ignore_ascii_case(name) || names::same_upload_key(bad_name) == names::same_upload_key(name))
        })
    };
    let mut ready = Vec::new();
    for (upload, name, text, path) in rows {
        let Ok(mut candidate) = serde_json::from_str::<Candidate>(&text) else { continue };
        if is_avoided(&upload, &name) || on_mount(app, &path).is_none() {
            continue;
        }
        // One pack is saved for many episodes; a shared id would play the wrong one.
        candidate.id = uuid::Uuid::new_v4().to_string();
        candidate.ready = Some(path);
        ready.push(candidate);
    }
    ready
}

/// For the start of a playback of a reused file: true when AltMount has since
/// found holes in it. The file is then no longer offered. Never in the middle
/// of a film: another file there breaks the player.
pub async fn turned_bad(app: &App, candidate: &Candidate, path: &str) -> bool {
    let reason = match client::health(app, path).await.as_deref() {
        // A pack's other episodes can be whole.
        Some("corrupted") if !candidate.facts.season_pack => ("dead", DEAD_FOR),
        Some("corrupted" | "degraded") => ("failed", FAILED_FOR),
        _ => return false,
    };
    if !candidate.library {
        avoid(app, &candidate.release, "", reason.0, reason.1);
    }
    if let Err(error) = app.db.with(|c| c.execute("DELETE FROM prepared WHERE path=?1", [path])) {
        tracing::warn!(%error, "a bad file could not be forgotten");
    }
    true
}

/// `Ok` with AltMount's version when it answers and accepts the key.
pub async fn status(app: &App) -> anyhow::Result<String> {
    client::status(app).await
}
