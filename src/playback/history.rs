//! What was watched: one row per watching, written while it plays.
use anyhow::Result;
use rusqlite::{OptionalExtension, params};

use crate::{
    app::App,
    model::{Kind, Target, Viewer},
    streams::Choice,
};

/// Coming back to the same title within this continues the same row.
const CONTINUES: i64 = 3 * 3600;
/// A series not opened for this long is no longer being watched.
const IN_PROGRESS: i64 = 14 * 24 * 3600;

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Watched {
    pub id: String,
    pub person_id: String,
    pub person: String,
    /// The Stremio id: `tt1` for a film, `tt1:2:3` for an episode.
    pub target: String,
    pub title_id: String,
    pub title: String,
    pub year: u16,
    pub poster: Option<String>,
    pub quality: String,
    pub release_name: String,
    pub indexer: String,
    pub device: String,
    pub address: String,
    /// Empty, or why it ended: `terminated_by_admin`.
    pub failure: String,
    pub first_byte_ms: Option<u64>,
    /// 0 when unknown.
    pub duration_seconds: f64,
    pub started_at: i64,
    pub last_at: i64,
    pub percent: u8,
}

impl Watched {
    pub fn finished(&self) -> bool {
        self.percent >= 90
    }
}

/// One row as the live view writes it.
#[derive(Clone)]
pub(super) struct Row {
    pub id: String,
    pub person_id: String,
    pub person: String,
    pub target: Target,
    pub title: String,
    pub year: u16,
    pub poster: Option<String>,
    pub release_name: String,
    pub indexer: String,
    pub quality: String,
    pub size: u64,
    pub position: u64,
    pub sent: u64,
    pub duration_seconds: f64,
    pub first_byte_ms: Option<u64>,
    pub address: String,
    pub device: String,
    pub failure: String,
    pub started_at: i64,
    pub last_at: i64,
}

impl Row {
    pub fn new(viewer: &Viewer, choice: &Choice, quality: String, size: u64) -> Row {
        let (title, candidate) = (&choice.title, &choice.candidate);
        let given = |text: &Option<String>| text.clone().filter(|t| !t.is_empty());
        let name = given(&title.danish_name).unwrap_or_else(|| title.name.clone());
        let id = &choice.target.id;
        let poster = || id.starts_with("tt").then(|| format!("https://images.metahub.space/poster/medium/{id}/img"));
        let measured = candidate.measured.as_ref().map(|m| m.duration_seconds).filter(|s| *s > 0.0);
        Row {
            id: uuid::Uuid::now_v7().to_string(),
            person_id: viewer.person.id.clone(),
            person: viewer.person.name.clone(),
            target: choice.target.clone(),
            title: if name.is_empty() { candidate.release.name.clone() } else { name },
            year: title.year,
            poster: given(&title.poster).or_else(poster),
            release_name: candidate.release.name.clone(),
            indexer: if candidate.library { "Bibliotek".into() } else { candidate.release.indexer.clone() },
            quality,
            size,
            position: 0,
            sent: 0,
            duration_seconds: measured.unwrap_or(title.runtime_minutes.unwrap_or(0) as f64 * 60.0),
            first_byte_ms: None,
            address: viewer.address.clone(),
            device: viewer.person.device.clone(),
            failure: String::new(),
            started_at: 0,
            last_at: 0,
        }
    }
}

pub(super) fn percent(position: u64, size: u64) -> u8 {
    if size == 0 { 0 } else { (position as u128 * 100 / size as u128).min(100) as u8 }
}

pub(super) struct Earlier {
    pub id: String,
    pub started_at: i64,
    pub sent: u64,
    pub position: u64,
    pub same_file: bool,
}

/// The row this watching continues.
pub(super) fn continued(app: &App, row: &Row, now: i64) -> Result<Option<Earlier>> {
    app.db.with(|c| {
        c.prepare_cached(
            "SELECT id, started_at, sent, position, release_name=?4 AND size=?5 FROM history
             WHERE person_id=?1 AND last_at>?6 AND title_id=?2 AND target=?3 AND address=?7 ORDER BY last_at DESC LIMIT 1",
        )?
        .query_row(
            params![row.person_id, row.target.id, row.target.stremio_id(), row.release_name, row.size, now - CONTINUES, row.address],
            |r| Ok(Earlier { id: r.get(0)?, started_at: r.get(1)?, sent: r.get(2)?, position: r.get(3)?, same_file: r.get(4)? }),
        )
        .optional()
    })
}

/// `sent` only grows, so a write that comes late cannot undo a newer one.
pub(super) fn save(app: &App, row: &Row) -> Result<()> {
    app.db.with(|c| {
        c.prepare_cached(
            "INSERT INTO history (id, person_id, person, target, title_id, title, year, poster, release_name, indexer, quality, size,
               position, sent, duration_seconds, first_byte_ms, address, device, failure, started_at, last_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)
             ON CONFLICT(id) DO UPDATE SET title=excluded.title, year=excluded.year, poster=excluded.poster,
               release_name=excluded.release_name, indexer=excluded.indexer, quality=excluded.quality, size=excluded.size,
               position=excluded.position, sent=excluded.sent, duration_seconds=excluded.duration_seconds,
               first_byte_ms=excluded.first_byte_ms, device=excluded.device, failure=excluded.failure, last_at=excluded.last_at
             WHERE excluded.sent>=history.sent",
        )?
        .execute(params![
            row.id,
            row.person_id,
            row.person,
            row.target.stremio_id(),
            row.target.id,
            row.title,
            row.year,
            row.poster,
            row.release_name,
            row.indexer,
            row.quality,
            row.size,
            row.position,
            row.sent,
            row.duration_seconds,
            row.first_byte_ms,
            row.address,
            row.device,
            row.failure,
            row.started_at,
            row.last_at,
        ])
    })?;
    Ok(())
}

/// Newest first, with what plays now; `person_id` empty for everybody.
pub fn recent(app: &App, person_id: &str, limit: u32) -> Vec<Watched> {
    since(app, person_id, 0, limit)
}

fn since(app: &App, person_id: &str, at: i64, limit: u32) -> Vec<Watched> {
    let rows = app.db.with(|c| {
        // A renamed person keeps one history.
        c.prepare_cached(
            "SELECT id, person_id, COALESCE((SELECT name FROM people WHERE people.id=person_id), person), target, title_id, title, year,
               poster, quality, release_name, indexer, device, address, failure, first_byte_ms, duration_seconds, started_at, last_at,
               position, size
             FROM history WHERE (?1='' OR person_id=?1) AND last_at>=?2 ORDER BY last_at DESC, started_at DESC, id DESC LIMIT ?3",
        )?
        .query_map(params![person_id, at, limit], |r| {
            Ok(Watched {
                id: r.get(0)?,
                person_id: r.get(1)?,
                person: r.get(2)?,
                target: r.get(3)?,
                title_id: r.get(4)?,
                title: r.get(5)?,
                year: r.get(6)?,
                poster: r.get(7)?,
                quality: r.get(8)?,
                release_name: r.get(9)?,
                indexer: r.get(10)?,
                device: r.get(11)?,
                address: r.get(12)?,
                failure: r.get(13)?,
                first_byte_ms: r.get(14)?,
                duration_seconds: r.get(15)?,
                started_at: r.get(16)?,
                last_at: r.get(17)?,
                percent: percent(r.get(18)?, r.get(19)?),
            })
        })?
        .collect()
    });
    rows.unwrap_or_else(|error| {
        tracing::warn!(%error, "could not read the history");
        Vec::new()
    })
}

/// Series this person is in the middle of, with the last episode seen, the
/// latest first. The furthest episode of the last two weeks counts, so seeing
/// an old one again does not move a series back. Whether a next episode exists
/// is for the caller, who knows the series.
pub fn series_in_progress(app: &App, person_id: &str) -> Vec<Target> {
    let now = app.playback.live.now() / 1000;
    let mut reached: Vec<(i64, Target)> = Vec::new();
    for row in since(app, person_id, now - IN_PROGRESS, 2000) {
        let Some(target) = Target::parse(Kind::Series.as_str(), &row.target).filter(|t| t.season > 0) else { continue };
        if !row.failure.is_empty() {
            continue;
        }
        match reached.iter_mut().find(|(_, t)| t.id == target.id) {
            None => reached.push((row.last_at, target)),
            Some(known) if (target.season, target.episode) > (known.1.season, known.1.episode) => *known = (row.last_at, target),
            Some(_) => {}
        }
    }
    reached.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    reached.into_iter().map(|(_, target)| target).collect()
}

#[cfg(test)]
mod tests;
