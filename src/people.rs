//! The people who watch, their addresses and what children may see.
mod children;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError, RwLock},
};

use anyhow::{Context, Result, bail};
use rusqlite::{Row, params};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use unicode_normalization::UnicodeNormalization;

pub use children::may_open;

use crate::{
    app::App,
    db::now,
    model::{Person, Profile},
};

const MOST_STREAMS: u32 = 5;

#[derive(Default)]
pub struct State {
    /// Everybody, so a range request does not ask the database. None: read it.
    copy: RwLock<Option<Arc<Everybody>>>,
    /// Held while the table changes or the copy is read again, so an older
    /// copy never replaces a newer one.
    changing: Mutex<()>,
    settings: children::SettingsFile,
}

struct Everybody {
    /// Sorted by name.
    list: Vec<Person>,
    by_hash: HashMap<[u8; 32], usize>,
}

impl Everybody {
    fn read(app: &App) -> Result<Everybody> {
        let mut list = app.db.with(|c| {
            c.prepare(
                "SELECT id,name,profile,token,dolby_vision,device,language,max_streams,expires_at,created_at FROM people ORDER BY created_at",
            )?
            .query_map([], person)?
            .collect::<rusqlite::Result<Vec<_>>>()
        })?;
        list.sort_by_cached_key(|p| same_name(&p.name));
        let by_hash = list.iter().enumerate().filter(|(_, p)| !p.token.is_empty()).map(|(i, p)| (hash(&p.token), i)).collect();
        Ok(Everybody { list, by_hash })
    }

    fn by_id(&self, id: &str) -> Result<&Person> {
        self.list.iter().find(|p| p.id == id).context("Personen findes ikke.")
    }

    fn free_name(&self, name: &str, id: &str) -> Result<()> {
        // The database compares only A-Z without case; Åse and åse are also one name.
        if self.list.iter().any(|p| p.id != id && same_name(&p.name) == same_name(name)) {
            bail!("Der er allerede en person med det navn.");
        }
        Ok(())
    }
}

fn person(row: &Row) -> rusqlite::Result<Person> {
    Ok(Person {
        id: row.get(0)?,
        name: row.get(1)?,
        profile: match row.get::<_, String>(2)?.as_str() {
            "main" => Profile::Main,
            "teen" => Profile::Teen,
            // Also anything unknown: the strictest profile, never the most open.
            _ => Profile::Kids,
        },
        token: row.get(3)?,
        dolby_vision: row.get(4)?,
        device: row.get(5)?,
        language: row.get(6)?,
        max_streams: row.get(7)?,
        expires_at: row.get(8)?,
        created_at: row.get(9)?,
    })
}

fn profile_text(profile: Profile) -> &'static str {
    match profile {
        Profile::Main => "main",
        Profile::Teen => "teen",
        Profile::Kids => "kids",
    }
}

fn hash(token: &str) -> [u8; 32] {
    Sha256::digest(token).into()
}

/// 192 random bits as 48 characters.
fn random_token() -> String {
    hex::encode(rand::random::<[u8; 24]>())
}

fn same_name(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

fn valid_name(name: &str) -> Result<String> {
    let name: String = name.trim().nfc().collect();
    if name.is_empty() || name.chars().count() > 40 {
        bail!("Navnet skal være på 1-40 tegn.");
    }
    if name == "." || name == ".." || name.contains(|c: char| c.is_control() || matches!(c, '/' | '\\')) {
        bail!("Navnet må ikke indeholde skråstreger eller linjeskift.");
    }
    Ok(name)
}

fn everybody(app: &App) -> Result<Arc<Everybody>> {
    let kept = || app.people.copy.read().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(copy) = kept() {
        return Ok(copy);
    }
    let _changing = app.people.changing.lock().unwrap_or_else(PoisonError::into_inner);
    match kept() {
        Some(copy) => Ok(copy),
        None => read_again(app),
    }
}

/// Call with `changing` held. A failed read leaves no copy, so an address that
/// was just removed cannot live on in it.
fn read_again(app: &App) -> Result<Arc<Everybody>> {
    let fresh = Everybody::read(app).map(Arc::new);
    *app.people.copy.write().unwrap_or_else(PoisonError::into_inner) = fresh.as_ref().ok().cloned();
    fresh
}

/// Runs one change against what the table holds now.
fn change<T>(app: &App, f: impl FnOnce(&Everybody) -> Result<T>) -> Result<T> {
    let _changing = app.people.changing.lock().unwrap_or_else(PoisonError::into_inner);
    let done = f(&*read_again(app)?);
    if let Err(error) = read_again(app) {
        tracing::warn!("people could not be read again after a change: {error:#}");
    }
    done
}

/// Needed only after other code wrote to the `people` table itself.
pub fn reload(app: &App) -> Result<()> {
    change(app, |_| Ok(()))
}

/// Constant-time lookup; expired guests are unknown.
pub fn by_token(app: &App, token: &str) -> Option<Person> {
    let everybody = everybody(app).inspect_err(|e| tracing::error!("people could not be read: {e:#}")).ok()?;
    let person = &everybody.list[*everybody.by_hash.get(&hash(token))?];
    let same: bool = person.token.as_bytes().ct_eq(token.as_bytes()).into();
    let ended = person.expires_at.is_some_and(|end| now() >= end);
    (same && !ended).then(|| person.clone())
}

/// By name. Guests whose time is over are here too, so they can be renewed.
pub fn all(app: &App) -> Result<Vec<Person>> {
    Ok(everybody(app)?.list.clone())
}

/// A person with an end is a guest and gets one stream at a time.
pub fn add(app: &App, name: &str, profile: Profile, expires_at: Option<i64>) -> Result<Person> {
    let person = Person {
        id: uuid::Uuid::now_v7().to_string(),
        name: valid_name(name)?,
        profile,
        token: random_token(),
        max_streams: expires_at.is_some().into(),
        expires_at,
        created_at: now(),
        ..Default::default()
    };
    change(app, |all| {
        all.free_name(&person.name, "")?;
        app.db.with(|c| {
            c.execute(
                "INSERT INTO people(id,name,profile,token,max_streams,expires_at,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![person.id, person.name, profile_text(profile), person.token, person.max_streams, expires_at, person.created_at],
            )
        })
    })?;
    Ok(person)
}

/// Saves the name, the profile, the choices and the end. The token and the
/// creation time are never changed here: a page that was open while the
/// person got a new address must not bring the old one back.
///
/// Give it a person from `all`. The one in a `Viewer` may say Kids only because
/// of an `uden-unge` address, and saving that would take Unge away for good.
pub fn save(app: &App, person: &Person) -> Result<()> {
    let name = valid_name(&person.name)?;
    if !matches!(person.device.as_str(), "" | "4k" | "hd" | "mobile")
        || !matches!(person.language.as_str(), "" | "danish_audio" | "danish_subtitles")
        || person.max_streams > MOST_STREAMS
    {
        bail!("Et af valgene findes ikke.");
    }
    change(app, |all| {
        let before = all.by_id(&person.id)?;
        // The address belongs to one addon with its own catalog and history.
        if before.profile.children() != person.profile.children() {
            bail!("En voksen kan ikke skifte til Børn eller Unge, og omvendt. Opret en ny person i stedet.");
        }
        all.free_name(&name, &person.id)?;
        app.db.with(|c| {
            let c = c.transaction()?;
            c.execute(
                "UPDATE people SET name=?2, profile=?3, dolby_vision=?4, device=?5, language=?6, max_streams=?7, expires_at=?8 WHERE id=?1",
                params![
                    person.id,
                    name,
                    profile_text(person.profile),
                    person.dolby_vision,
                    person.device,
                    person.language,
                    person.max_streams,
                    person.expires_at
                ],
            )?;
            // What they watched earlier follows to the new name.
            c.execute("UPDATE history SET person=?2 WHERE person_id=?1 AND person<>?2", [&person.id, &name])?;
            c.commit()
        })
    })
}

/// The address stops working at once. What the person watched stays in the history.
pub fn remove(app: &App, id: &str) -> Result<()> {
    change(app, |all| {
        all.by_id(id)?;
        app.db.with(|c| {
            let c = c.transaction()?;
            c.execute("DELETE FROM watchlist WHERE person_id=?1", [id])?;
            c.execute("DELETE FROM settings WHERE key=?1", [format!("sharing:{id}")])?;
            c.execute("DELETE FROM people WHERE id=?1", [id])?;
            c.commit()
        })
    })
}

/// The old address stops working at once; everything else stays.
pub fn new_token(app: &App, id: &str) -> Result<Person> {
    change(app, |all| {
        let person = Person { token: random_token(), ..all.by_id(id)?.clone() };
        app.db.with(|c| {
            let tx = c.transaction()?;
            tx.execute("UPDATE people SET token=?2 WHERE id=?1", [id, &person.token])?;
            tx.execute("DELETE FROM settings WHERE key=?1", [format!("sharing:{id}")])?;
            tx.commit()
        })?;
        Ok(person)
    })
}

#[cfg(test)]
mod tests;
