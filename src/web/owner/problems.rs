//! What people reported on Min side, and undoing what a report hid.
use anyhow::{Context, Result, ensure};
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
    if !p.hidden {
        return None;
    }
    let target = Target::parse("series", &p.target).or_else(|| Target::parse("movie", &p.target))?;
    (!p.indexer.is_empty() && !p.release_name.is_empty()).then_some((&p.release_name, target.id, &p.indexer))
}

/// Asked of `avoid` itself: a hidden upload comes back by itself after a while.
fn hidden_until(app: &App, p: &Problem, now: i64) -> Result<Option<i64>> {
    let Some((name, title, indexer)) = key(p) else { return Ok(None) };
    let sql = format!("SELECT max(until) FROM avoid WHERE {ROW} AND until>?4 AND (?5 IS NULL OR upload=?5)");
    Ok(app.db.with(|c| c.query_row(&sql, params![name, title, indexer, now, p.hidden_upload], |r| r.get(0)).optional())?.flatten())
}

pub fn unread(app: &App) -> Result<usize> {
    let seen: i64 = app.db.setting(SEEN)?.unwrap_or(0);
    Ok(min_side::problems(app)?.iter().filter(|p| p.at > seen).count())
}

/// A filtered list must not mark unseen reports outside the filter as read.
pub fn section(app: &App, query: &Form, now: i64) -> Result<String> {
    let all = min_side::problems(app)?;
    if all.is_empty() {
        return Ok(String::new());
    }
    let state = query.get("sager").map_or("", String::as_str);
    let search: String = query.get("find").map_or("", String::as_str).trim().chars().take(100).collect();
    let lower = search.to_lowercase();
    let filtered = !search.is_empty() || !state.is_empty();
    let mut shown = Vec::new();
    for p in all.iter().rev() {
        if matches!((state, p.resolved), ("aabne", true) | ("loeste", false)) {
            continue;
        }
        if ![&p.person, &p.title, &p.category, &p.message, &p.reply].iter().any(|text| text.to_lowercase().contains(&lower)) {
            continue;
        }
        shown.push((p, hidden_until(app, p, now)?));
    }
    let new = unread(app)? > 0;
    if new && !filtered {
        app.db.set_setting(SEEN, &all.iter().map(|p| p.at).max())?;
    }
    let choices = pages::select("Fejlmeldinger", "sager", &[("", "Alle"), ("aabne", "Åbne"), ("loeste", "Løste")], state);
    let list = if shown.is_empty() {
        "<p>Ingen matchende sager.</p>".into()
    } else {
        pages::problems(&shown, filtered || query.contains_key("ok") || new, now)
    };
    Ok(format!(
        r#"<form method="get" action="/admin/historik">{choices}<label>Find sag<input name="find" maxlength="100" value="{}"></label><button class="btn quiet">Vis sager</button></form>{list}"#,
        pages::esc(&search)
    ))
}

pub fn reply_form(p: &Problem, which: &str) -> String {
    let (state, action, button) = if p.resolved { ("Løst", "reopen", "Genåbn sag") } else { ("Åben", "resolve", "Markér løst") };
    format!(
        r#"<details><summary>{state} · Svar på Min side</summary>
        <form method="post" action="/admin/problem/svar">{which}
        <input type="hidden" name="at" value="{}"><input type="hidden" name="revision" value="{}">
        <label>Svar til personen<textarea name="reply" rows="3" maxlength="500">{}</textarea></label>
        <p>Svaret vises på personens Min side. Sagens status ændrer ikke, om udgaven er skjult.</p>
        <button class="btn quiet" name="action" value="save">Gem svar</button>
        <button class="btn" name="action" value="{action}">{button}</button></form></details>"#,
        p.at,
        p.revision,
        pages::esc(&p.reply)
    )
}

/// The report the button belongs to: one evening can hold reports of several uploads.
fn is_it(p: &Problem, form: &Form) -> bool {
    form.get("id") == Some(&p.id) && form.get("release") == Some(&p.release_name)
}

pub fn show_again(app: &App, form: &Form) -> Result<()> {
    let all = min_side::problems(app)?;
    let problem = all.iter().find(|p| is_it(p, form)).context("Meldingen findes ikke længere.")?;
    let (name, title, indexer) = key(problem).context("Udgaven er ikke skjult.")?;
    let removed = app.db.with(|c| {
        let tx = c.transaction()?;
        // Never undo several distinct uploads on behalf of an old report.
        let count = tx.execute(
            &format!("DELETE FROM avoid WHERE {ROW} AND (?4 IS NULL OR upload=?4) AND until>?5"),
            params![name, title, indexer, problem.hidden_upload, crate::db::now()],
        )?;
        if count == 1 {
            tx.commit()?;
        }
        Ok(count)
    })?;
    ensure!(removed == 1, "Spærringen er udløbet eller matcher flere udgaver.");
    Ok(())
}

pub fn answer(app: &App, form: &Form) -> Result<()> {
    let get = |key: &str| form.get(key).map(|s| s.trim()).context("Der mangler et felt.");
    let reply = get("reply")?;
    ensure!(reply.chars().count() <= 500, "Svaret må højst fylde 500 tegn.");
    let revision = get("revision")?.parse::<u64>().context("Ugyldig version.")?;
    let at = get("at")?.parse::<i64>().context("Ugyldig dato.")?;
    edit(app, |all| {
        let report = all
            .iter_mut()
            .find(|p| is_it(p, form) && p.at == at && p.revision == revision)
            .context("Sagen er ændret eller fjernet. Åbn listen igen.")?;
        report.resolved = match get("action")? {
            "save" => report.resolved,
            "resolve" if !report.resolved => true,
            "reopen" if report.resolved => false,
            _ => anyhow::bail!("Ugyldig handling."),
        };
        report.reply = reply.into();
        report.revision = revision.checked_add(1).context("Ugyldig version.")?;
        Ok(())
    })
}

pub fn remove(app: &App, form: &Form) -> Result<()> {
    edit(app, |all| {
        all.retain(|p| !is_it(p, form));
        Ok(())
    })
}

fn edit(app: &App, change: impl FnOnce(&mut Vec<Problem>) -> Result<()>) -> Result<()> {
    // One lock across read and write, shared with incoming reports.
    app.db.with(|c| {
        let saved: Option<String> = c.query_row("SELECT value FROM settings WHERE key=?1", [PROBLEMS], |r| r.get(0)).optional()?;
        let mut all: Vec<Problem> = match saved.map(|s| serde_json::from_str(&s)).transpose() {
            Ok(list) => list.unwrap_or_default(),
            Err(_) => return Ok(Err(anyhow::anyhow!("Meldingerne kunne ikke læses."))),
        };
        if let Err(e) = change(&mut all) {
            return Ok(Err(e));
        }
        let value = serde_json::to_string(&all).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        c.execute("UPDATE settings SET value=?2 WHERE key=?1", [PROBLEMS, &value])?;
        Ok(Ok(()))
    })?
}
