//! What people reported on Min side, and undoing what a report hid.
use anyhow::{Context, Result};
use rusqlite::{OptionalExtension, params};

use super::{Form, pages};
use crate::{
    app::App,
    model::Target,
    web::min_side::{self, Problem},
};

/// Shared with `min_side`, which adds to the list.
const PROBLEMS: &str = "problems";
/// The time of the newest report the owner has been shown.
const SEEN: &str = "owner:problems_seen";
/// The rows for this upload and this title. A row for every title (an unplayable
/// file) is not the report's and stays.
const ROW: &str = "name=?1 AND title_id=?2 AND substr(upload, 1, length(?3) + 1) = ?3 || '|'";

fn key(p: &Problem) -> Option<(&str, String, &str)> {
    let target = Target::parse("series", &p.target).or_else(|| Target::parse("movie", &p.target))?;
    (!p.indexer.is_empty() && !p.release_name.is_empty()).then_some((&p.release_name, target.id, &p.indexer))
}

/// Asked of `avoid` itself: a hidden upload comes back by itself after a while.
fn hidden_until(app: &App, p: &Problem, now: i64) -> Result<Option<i64>> {
    let Some((name, title, indexer)) = key(p) else { return Ok(None) };
    let sql = format!("SELECT max(until) FROM avoid WHERE {ROW} AND until>?4");
    Ok(app.db.with(|c| c.query_row(&sql, params![name, title, indexer, now], |r| r.get(0)).optional())?.flatten())
}

pub fn unread(app: &App) -> Result<usize> {
    let seen: i64 = app.db.setting(SEEN)?.unwrap_or(0);
    Ok(min_side::problems(app)?.iter().filter(|p| p.at > seen).count())
}

/// Every report, newest first; folded unless one is new or `open`. Showing them makes them read.
pub fn section(app: &App, open: bool, now: i64) -> Result<String> {
    let all = min_side::problems(app)?;
    let mut shown = Vec::new();
    for p in all.iter().rev() {
        shown.push((p, hidden_until(app, p, now)?));
    }
    let new = unread(app)? > 0;
    if new {
        app.db.set_setting(SEEN, &all.iter().map(|p| p.at).max())?;
    }
    Ok(pages::problems(&shown, open || new, now))
}

/// The report the button belongs to: one evening can hold reports of several uploads.
fn is_it(p: &Problem, form: &Form) -> bool {
    form.get("id") == Some(&p.id) && form.get("release") == Some(&p.release_name)
}

pub fn show_again(app: &App, form: &Form) -> Result<()> {
    let all = min_side::problems(app)?;
    let problem = all.iter().find(|p| is_it(p, form)).context("Meldingen findes ikke længere.")?;
    let (name, title, indexer) = key(problem).context("Udgaven er ikke skjult.")?;
    app.db.with(|c| c.execute(&format!("DELETE FROM avoid WHERE {ROW}"), params![name, title, indexer]))?;
    Ok(())
}

pub fn remove(app: &App, form: &Form) -> Result<()> {
    let json = |e: serde_json::Error| rusqlite::Error::ToSqlConversionFailure(Box::new(e));
    // Read and written under one lock, so a report that comes in now is kept.
    app.db.with(|c| {
        let saved: Option<String> = c.query_row("SELECT value FROM settings WHERE key=?1", [PROBLEMS], |r| r.get(0)).optional()?;
        let mut all: Vec<Problem> = saved.map(|text| serde_json::from_str(&text).map_err(json)).transpose()?.unwrap_or_default();
        all.retain(|p| !is_it(p, form));
        c.execute("UPDATE settings SET value=?2 WHERE key=?1", [PROBLEMS, &serde_json::to_string(&all).map_err(json)?])
    })?;
    Ok(())
}
