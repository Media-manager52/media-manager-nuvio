//! WWE, AEW, UFC and boxing: the menus and what to search for.
//!
//! TMDB and IMDb know only some of these events, so the lists come from
//! Wikipedia and TheSportsDB, and each event has its own id: `ufc:2026-11-21`,
//! `boxing:3002`, `wwe:2026-01-24`, `nxt:…` or `aew:…`.
//!
//! The menus are for adults. The caller keeps them away from children.
/// A pattern compiled once. Above the modules, so they can use it.
macro_rules! re {
    ($pattern:expr) => {
        std::sync::LazyLock::new(|| regex::Regex::new($pattern).expect("pattern"))
    };
}

pub mod boxing;
mod sportsdb;
pub mod ufc;
pub mod wrestling;

#[cfg(test)]
mod tests;

use std::{collections::HashSet, future::Future, path::Path, sync::Mutex, time::Duration};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    app::App,
    catalog::data::Item,
    db,
    model::{Target, Title},
};

/// The menu rows in the order of today's manifest: shelf (Nuvio's "Type"),
/// row id and name. The titles inside keep their own type, movie or series.
/// Each row is one page.
pub const ROWS: [(&str, &str, &str); 7] = [
    ("WWE", "wrestling-wwe-events", "Store shows"),
    ("WWE", "wrestling-wwe-weekly", "Ugentlige shows"),
    ("AEW", "wrestling-aew-events", "Store shows"),
    ("AEW", "wrestling-aew-weekly", "Ugentlige shows"),
    ("UFC", "ufc-events", "Store events"),
    ("UFC", "ufc-fight-nights", "Fight Nights"),
    ("Boksning", "boxing-fights", "Seneste kampe"),
];

const HOUR: i64 = 3600;
/// How long the very first request may wait, when nothing is saved yet.
const FIRST_WAIT: Duration = Duration::from_secs(8);

#[derive(Default)]
pub struct State {
    /// What is being fetched right now, so it is fetched once.
    busy: Mutex<HashSet<&'static str>>,
    pace: Mutex<sportsdb::Pace>,
    /// Held while a saved map is read, changed and written back.
    saving: Mutex<()>,
}

/// None when `row` is not a sports row.
pub async fn row(app: &App, row: &str) -> Option<Vec<Item>> {
    row_at(app, row, Utc::now()).await
}

async fn row_at(app: &App, row: &str, now: DateTime<Utc>) -> Option<Vec<Item>> {
    Some(match row {
        "ufc-events" => ufc::row(app, false, now).await,
        "ufc-fight-nights" => ufc::row(app, true, now).await,
        "boxing-fights" => boxing::row(app, now),
        "wrestling-wwe-events" => wrestling::events_row(app, &wrestling::WWE).await,
        "wrestling-wwe-weekly" => wrestling::weekly_row(app, &wrestling::WWE).await,
        "wrestling-aew-events" => wrestling::events_row(app, &wrestling::AEW).await,
        "wrestling-aew-weekly" => wrestling::weekly_row(app, &wrestling::AEW).await,
        _ => return None,
    })
}

/// Is this the id of a sports event? The weekly shows have ordinary IMDb ids.
pub fn owns(id: &str) -> bool {
    matches!(id.split_once(':'), Some(("ufc" | "boxing" | "wwe" | "nxt" | "aew", _)))
}

/// One event, however it was found.
pub struct Event {
    item: Item,
    /// `YYYY-MM-DD`, the local date of the event.
    date: String,
    /// The name uploads are found by.
    search_name: String,
}

async fn event(app: &App, id: &str) -> Option<Event> {
    match id.split_once(':')?.0 {
        "ufc" => ufc::event(app, id).await,
        "boxing" => boxing::event(app, id),
        "wwe" | "nxt" | "aew" => wrestling::event(app, id).await,
        _ => None,
    }
}

/// What to search for: the event's name with the promotion, fighters or card
/// number, its year, and its day. None for another title or an unknown event.
pub async fn title(app: &App, target: &Target) -> Option<Title> {
    Some(event(app, &target.id).await?.title())
}

/// The whole answer of `/meta/movie/{id}`: `{"meta": …}`.
pub async fn page(app: &App, id: &str) -> Option<Value> {
    let Event { item, date, .. } = event(app, id).await?;
    let mut meta = json!({
        "id": item.id, "type": item.r#type, "name": item.name, "poster": item.poster,
        "releaseInfo": item.release_info, "released": format!("{date}T00:00:00.000Z"),
        "genres": item.genres, "behaviorHints": { "defaultVideoId": item.id },
    });
    for (key, value) in [("background", item.background), ("description", item.description)] {
        if !value.is_empty() {
            meta[key] = value.into();
        }
    }
    Some(json!({ "meta": meta }))
}

impl Event {
    fn title(self) -> Title {
        Title {
            year: year(&self.date),
            // Noon, so the day is the same in Denmark and in America.
            aired_at: Some(format!("{}T12:00:00Z", self.date)),
            name: self.search_name,
            poster: Some(self.item.poster),
            ..Default::default()
        }
    }
}

/// For the nightly job: renews the lists and asks the indexers which boxing
/// fights anybody uploaded. Gives the number of fights that were asked about.
pub async fn nightly(app: &App) -> Result<u32> {
    for (_, id, _) in ROWS {
        row(app, id).await;
    }
    // The newest boxing days; a first fill takes longer and is used tomorrow.
    finished(app, sportsdb::WORK, Duration::from_secs(120)).await;
    boxing::check_uploads(app).await
}

/// Takes over `ufc-artwork.json` and `boxing-days.json` from the old
/// program's state folder, so neither TheSportsDB nor the indexers are asked
/// for everything again. A file that is missing or broken is left out.
pub fn import(app: &App, folder: &Path) -> Result<()> {
    let read = |name: &str| std::fs::read(folder.join(name)).ok();
    if let Some(art) = read("ufc-artwork.json").and_then(|b| serde_json::from_slice(&b).ok()) {
        ufc::import(app, art)?;
    }
    if let Some(days) = read("boxing-days.json").and_then(|b| serde_json::from_slice(&b).ok()) {
        boxing::import(app, days)?;
    }
    Ok(())
}

// ---- saved lists -----------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct Saved<T> {
    list: Vec<T>,
    /// Unix seconds: ask again after this.
    until: i64,
    /// When the list last was fetched and good.
    good: i64,
}

fn saved<T: DeserializeOwned>(app: &App, key: &str) -> Saved<T> {
    app.db.setting(key).ok().flatten().unwrap_or(Saved { list: Vec::new(), until: 0, good: 0 })
}

/// The saved list, at once. When it is old, it is renewed in the background,
/// and an answer that fails or looks broken leaves it as it was. Only the very
/// first request waits, and only a few seconds. `fetch` gets the old list.
async fn kept<T, F>(app: &App, key: &'static str, fetch: impl FnOnce(App, Vec<T>) -> F) -> Vec<T>
where
    T: Clone + Serialize + DeserializeOwned + Send + 'static,
    F: Future<Output = Result<Vec<T>>> + Send + 'static,
{
    let old: Saved<T> = saved(app, key);
    if old.until > db::now() {
        return old.list;
    }
    if let Some(busy) = Busy::begin(app, key) {
        let work = fetch(app.clone(), old.list.clone());
        let last = old.list.clone();
        tokio::spawn(async move {
            let fresh = match tokio::time::timeout(Duration::from_secs(120), work).await {
                Ok(fresh) => fresh.and_then(|list| sound(list, last.len(), db::now() - old.good)),
                Err(_) => Err(anyhow::anyhow!("took too long")),
            };
            let now = db::now();
            let next = match fresh {
                Ok(list) => Saved { list, until: now + 6 * HOUR, good: now },
                Err(error) => {
                    tracing::warn!(list = key, "keeping the last list: {error:#}");
                    Saved { list: last, until: now + HOUR / 4, good: old.good }
                }
            };
            if let Err(error) = busy.app.db.set_setting(key, &next) {
                tracing::warn!(list = key, "not saved: {error:#}");
            }
        });
    }
    if !old.list.is_empty() {
        return old.list;
    }
    finished(app, key, FIRST_WAIT).await;
    saved(app, key).list
}

/// A page somebody has just emptied or broken still reads as a short list.
/// After three days a short list is the new truth.
fn sound<T>(list: Vec<T>, before: usize, age: i64) -> Result<Vec<T>> {
    if list.is_empty() {
        bail!("the page had no events");
    }
    if list.len() * 2 < before && age < 72 * HOUR {
        bail!("the page had only {} events, before {before}", list.len());
    }
    Ok(list)
}

/// Marks `key` as being fetched until it is dropped, also after a panic.
struct Busy {
    app: App,
    key: &'static str,
}

impl Busy {
    fn begin(app: &App, key: &'static str) -> Option<Busy> {
        let new = app.sports.busy.lock().unwrap_or_else(|e| e.into_inner()).insert(key);
        new.then(|| Busy { app: app.clone(), key })
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.app.sports.busy.lock().unwrap_or_else(|e| e.into_inner()).remove(self.key);
    }
}

async fn finished(app: &App, key: &str, longest: Duration) {
    let end = tokio::time::Instant::now() + longest;
    while app.sports.busy.lock().unwrap_or_else(|e| e.into_inner()).contains(key) && tokio::time::Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Reads a saved map, changes it and writes it back, one at a time.
fn change<T: Default + Serialize + DeserializeOwned>(app: &App, key: &str, change: impl FnOnce(&mut T)) -> Result<()> {
    let _one = app.sports.saving.lock().unwrap_or_else(|e| e.into_inner());
    let mut value: T = app.db.setting(key).ok().flatten().unwrap_or_default();
    change(&mut value);
    app.db.set_setting(key, &value)
}

// ---- outside ---------------------------------------------------------------

/// The answer, or the status when it is not a success.
async fn get_json(app: &App, address: &str, query: &[(&str, &str)]) -> Result<std::result::Result<Value, StatusCode>> {
    let request = app.http.get(address).query(query).timeout(Duration::from_secs(20));
    // Wikipedia asks programs to say what they are.
    let request = request.header(reqwest::header::USER_AGENT, "MediaManager/1 (self-hosted TV catalog)");
    let mut answer = request.send().await.map_err(|e| e.without_url())?;
    if !answer.status().is_success() {
        return Ok(Err(answer.status()));
    }
    let mut body = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(|e| e.without_url())? {
        if body.len() + part.len() > 8 << 20 {
            bail!("the answer is too large");
        }
        body.extend_from_slice(&part);
    }
    Ok(Ok(serde_json::from_slice(&body)?))
}

/// The source text of one page on the English Wikipedia.
async fn wikitext(app: &App, page: &str) -> Result<String> {
    let query = [("action", "parse"), ("page", page), ("prop", "wikitext"), ("format", "json"), ("formatversion", "2"), ("redirects", "1")];
    let body = match get_json(app, &format!("{}/w/api.php", app.hosts.wikipedia), &query).await.context("Wikipedia")? {
        Ok(body) => body,
        Err(status) => bail!("Wikipedia answered {}", status.as_u16()),
    };
    Ok(body["parse"]["wikitext"].as_str().context("Wikipedia sent no page")?.into())
}

/// The first link's text in a piece of wikitext.
fn wiki_link(text: &str) -> Option<&str> {
    static LINK: std::sync::LazyLock<regex::Regex> = re!(r"\[\[([^\]|]+)(?:\|([^\]]+))?\]\]");
    let link = LINK.captures(text)?;
    link.get(2).or(link.get(1)).map(|m| m.as_str())
}

// ---- small things ----------------------------------------------------------

/// The date in America, where the events are held in the evening.
fn american_date(now: DateTime<Utc>) -> String {
    now.with_timezone(&chrono_tz::America::New_York).format("%Y-%m-%d").to_string()
}

fn year(date: &str) -> u16 {
    date.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn first<'a>(texts: &[&'a str]) -> &'a str {
    texts.iter().map(|t| t.trim()).find(|t| !t.is_empty()).unwrap_or("")
}

/// The place, an empty line and the text, when both are known.
fn describe(venue: &str, text: &str) -> String {
    format!("{venue}\n\n{text}").trim().to_string()
}
