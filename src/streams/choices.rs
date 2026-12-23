//! The choices people were shown, saved so an address plays after a restart.
use anyhow::Result;
use rusqlite::{OptionalExtension, Row, params};

use super::{Choice, rules};
use crate::{
    app::App,
    db::now,
    model::{Candidate, Target},
};

const KEEP_SECONDS: i64 = 24 * 60 * 60;
const COLUMNS: &str = "target, title, candidate, list_id, rank";

/// False when the choices could not be saved; then their addresses do not play.
pub fn save(app: &App, choices: &[Choice], replace: bool) -> bool {
    if choices.is_empty() {
        return true;
    }
    let result = write(app, choices, if replace { "REPLACE" } else { "IGNORE" });
    if let Err(error) = &result {
        tracing::error!("choices could not be saved: {error:#}");
    }
    result.is_ok()
}

fn write(app: &App, choices: &[Choice], conflict: &str) -> Result<()> {
    let mut rows = Vec::with_capacity(choices.len());
    for c in choices {
        let json = (serde_json::to_string(&c.target)?, serde_json::to_string(&c.title)?, serde_json::to_string(&c.candidate)?);
        rows.push((c, json));
    }
    app.db.with(|db| {
        let change = db.transaction()?;
        change.execute("DELETE FROM choices WHERE created_at<?1", [now() - KEEP_SECONDS])?;
        {
            let mut insert = change.prepare(&format!("INSERT OR {conflict} INTO choices(id, {COLUMNS}, created_at) VALUES(?1,?2,?3,?4,?5,?6,?7)"))?;
            for (c, (target, title, candidate)) in &rows {
                insert.execute(params![c.candidate.id, target, title, candidate, c.list_id, c.rank, now()])?;
            }
        }
        change.commit()
    })
}

fn read(row: &Row) -> rusqlite::Result<Option<Choice>> {
    let text = |at| row.get::<_, String>(at);
    let (target, title, candidate) = (text(0)?, text(1)?, text(2)?);
    let (list_id, rank) = (text(3)?, row.get(4)?);
    Ok((|| {
        Some(Choice {
            target: serde_json::from_str(&target).ok()?,
            title: serde_json::from_str(&title).ok()?,
            candidate: serde_json::from_str(&candidate).ok()?,
            list_id,
            rank,
        })
    })())
}

/// The choice behind a play address. The caller must still ask
/// `people::may_open` for the person who plays it.
pub fn choice(app: &App, id: &str) -> Option<Choice> {
    let found = app.db.with(|db| db.query_row(&format!("SELECT {COLUMNS} FROM choices WHERE id=?1"), [id], read).optional());
    found.inspect_err(|e| tracing::error!("a choice could not be read: {e:#}")).ok()??
}

/// The next choices of the same list, for when this one cannot play. Never a
/// card above the chosen one: it may have been skipped on purpose.
pub fn alternatives(app: &App, choice: &Choice) -> Vec<Choice> {
    if choice.list_id.is_empty() {
        return Vec::new();
    }
    let later = app.db.with(|db| {
        let mut query = db.prepare(&format!("SELECT {COLUMNS} FROM choices WHERE list_id=?1 AND rank>?2 ORDER BY rank, id"))?;
        query.query_map(params![choice.list_id, choice.rank], read)?.collect::<rusqlite::Result<Vec<_>>>()
    });
    let later = later.inspect_err(|e| tracing::error!("choices could not be read: {e:#}")).unwrap_or_default();
    let avoid = avoided(app, &choice.target);
    later.into_iter().flatten().filter(|c| rules::may_replace(choice, c) && !avoid.holds(&c.candidate)).collect()
}

/// Uploads that are dead, failing or banned right now.
pub struct Avoided(Vec<(String, String)>);

impl Avoided {
    /// Another indexer's upload of the same name is another upload.
    pub fn holds(&self, c: &Candidate) -> bool {
        self.0.iter().any(|(upload, name)| *name == c.release.name && upload.contains(&c.release.guid))
    }
}

pub fn avoided(app: &App, target: &Target) -> Avoided {
    let rows = app.db.with(|db| {
        let mut query = db.prepare("SELECT upload, name FROM avoid WHERE until>?1 AND title_id IN ('', ?2, ?3)")?;
        query.query_map(params![now(), target.id, target.stremio_id()], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    });
    Avoided(rows.inspect_err(|e| tracing::error!("avoided uploads could not be read: {e:#}")).unwrap_or_default())
}
