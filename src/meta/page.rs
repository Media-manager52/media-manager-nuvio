//! The title page and the search row for Stremio and Nuvio, in Danish.
//!
//! A title with an IMDb id is Cinemeta's page (its episode numbers are the
//! ones the apps know) with Danish text and sharper pictures from TMDB, and
//! the newest episodes from TVDB. Everything else is built from TMDB alone.
pub mod danish;
mod episodes;
mod extras;
mod find;
mod tmdb_only;

use std::{future::Future, time::Duration};

use anyhow::{Result, anyhow, bail};
use serde_json::{Map, Value, json};
use tokio::time::{Instant, timeout};

use super::{cinemeta, not_found, tmdb, tvdb};
use crate::{
    app::App,
    catalog::{
        self,
        data::{Item, genres},
    },
    model::{Kind, Profile, Target, Viewer},
    people, sports,
};

const HOUR: i64 = 3600;
/// How long a person waits for one service before the page does without it.
const PATIENCE: Duration = Duration::from_secs(10);

/// `/meta/{kind}/{id}` for Stremio and Nuvio, in Danish. None: there is no such
/// title for this person. An error: a service is down, so nobody knows.
pub async fn page(app: &App, viewer: &Viewer, kind: &str, id: &str) -> Result<Option<Value>> {
    let profile = viewer.person.profile;
    if let Some(event) = Target::parse(kind, id).filter(|t| !t.id.starts_with("tt") && !t.id.starts_with("tmdb:")) {
        if !people::may_open(app, profile, &event) {
            return Ok(None);
        }
        let page = sports::page(app, &event.id).await;
        return Ok(page.map(|page| if page["meta"].is_object() { page } else { json!({ "meta": page }) }));
    }
    let kind = match kind {
        "movie" => Kind::Movie,
        "series" => Kind::Series,
        _ => return Ok(None),
    };
    if !(is_imdb(id) || tmdb_number(id).is_some()) || !may_open(app, profile, kind, id).await? {
        return Ok(None);
    }
    let item = catalog::data::lookup(app, profile, kind, id)
        .or_else(|| catalog::services::current(app).lookup(kind, id).filter(|_| !profile.children()).cloned());
    let mut page = title_page(app, kind, id, item.as_ref()).await?;
    if let Some(page) = page.as_mut().filter(|_| profile.children()) {
        extras::without_trailers(page);
    }
    Ok(page)
}

/// The search row: `kind` and what the person typed. An error: a service is down.
pub async fn search(app: &App, viewer: &Viewer, kind: &str, text: &str) -> Result<Vec<Value>> {
    find::search(app, viewer, kind, text).await
}

/// `item` is what the catalog knows about the title.
async fn title_page(app: &App, kind: Kind, id: &str, item: Option<&Item>) -> Result<Option<Value>> {
    let mut cinemeta_down = None;
    let mut meta = None;
    if is_imdb(id) {
        match cinemeta_page(app, kind, id, item).await {
            Ok(found) => meta = Some(found),
            Err(error) if not_found(&error) => {}
            Err(error) => {
                tracing::info!("title page {id}: Cinemeta: {error:#}");
                cinemeta_down = Some(error);
            }
        }
    }
    if meta.is_none() {
        let found = within(Duration::from_secs(25), tmdb_only::page(app, kind, id)).await;
        // A series without its episodes cannot be played, a film can.
        let from_catalog = || item.filter(|_| kind == Kind::Movie).map(catalog_page);
        meta = match found {
            Ok(Some(found)) => Some(found),
            Ok(None) => match (from_catalog(), cinemeta_down) {
                // Only TMDB answered: Cinemeta may well know the title.
                (None, Some(error)) => return Err(error.context("Cinemeta")),
                (page, _) => page,
            },
            Err(error) => Some(from_catalog().ok_or_else(|| error.context("TMDB"))?),
        };
    }
    let Some(mut meta) = meta else { return Ok(None) };
    if let Some(item) = item {
        extras::like_the_card(&mut meta, item);
    }
    meta.insert("id".into(), id.into());
    meta.insert("type".into(), kind.as_str().into());
    Ok(Some(json!({ "meta": meta })))
}

/// Children: what their catalog holds. A row can list a title by its IMDb id
/// alone, so TMDB is asked which one a `tmdb:` id is.
async fn may_open(app: &App, profile: Profile, kind: Kind, id: &str) -> Result<bool> {
    let allowed = |id: &str| people::may_open(app, profile, &Target { kind, id: id.into(), season: 0, episode: 0 });
    if allowed(id) {
        return Ok(true);
    }
    let Some(number) = tmdb_number(id) else { return Ok(false) };
    let path = format!("/{}/{number}", section(kind));
    match tmdb::get(app, &path, &[("append_to_response", "external_ids")], 24 * HOUR).await {
        Ok(detail) => Ok(imdb_of(&detail).is_some_and(allowed)),
        Err(error) if not_found(&error) => Ok(false),
        Err(error) => Err(error.context("TMDB")),
    }
}

async fn cinemeta_page(app: &App, kind: Kind, imdb: &str, item: Option<&Item>) -> Result<Map<String, Value>> {
    let known = item.map(|i| i.tmdb_id).filter(|n| *n > 0);
    // Both run while Cinemeta answers.
    let (app2, imdb2) = (app.clone(), imdb.to_string());
    let danish = tokio::spawn(async move { within(PATIENCE, danish::detail(&app2, kind, &imdb2, known)).await });
    let (app2, imdb2) = (app.clone(), imdb.to_string());
    let newest = (kind == Kind::Series && !app.config.keys.tvdb.is_empty()).then(|| {
        tokio::spawn(async move {
            let both = async { Ok(tokio::join!(tvdb::episodes(&app2, &imdb2), tvdb::danish_overview(&app2, &imdb2))) };
            within(PATIENCE, both).await
        })
    });

    let Value::Object(mut meta) = cinemeta::meta(app, kind, imdb).await? else { bail!("the answer is not a title") };
    let danish = danish.await?.unwrap_or_else(|error| {
        tracing::warn!("title page {imdb}: no Danish text: {error:#}");
        None
    });
    if let Some(detail) = &danish {
        danish::apply(&mut meta, kind, detail);
        extras::add(&mut meta, kind, detail);
    }
    if kind != Kind::Series {
        return Ok(meta);
    }
    let danish_text = danish.as_ref().is_some_and(|d| !word(&d["overview"]).is_empty());
    let show = danish.and_then(|d| d["id"].as_u64());
    let mut left = Duration::from_secs(4);
    let seasons = episodes::seasons(&meta);
    let mut texts = Default::default();
    if let Some(show) = show {
        let start = Instant::now();
        texts = danish::episodes(app, show, &seasons, start + left).await;
        left = left.saturating_sub(start.elapsed());
    }
    let mut tvdb_list = Vec::new();
    if let Some(newest) = newest {
        let (list, overview) = newest.await?.unwrap_or_else(|error| (Err(error), Ok(String::new())));
        if !danish_text {
            put(&mut meta, "description", &overview.unwrap_or_default());
        }
        match list {
            Ok(list) => {
                episodes::add_missing(&mut meta, imdb, &list, chrono::Utc::now().date_naive());
                tvdb_list = list;
            }
            // Cinemeta's list is still a complete answer.
            Err(error) => tracing::info!("title page {imdb}: TVDB: {error:#}"),
        }
    }
    if let Some(show) = show {
        let all = episodes::seasons(&meta);
        if all.len() <= danish::MOST_SEASONS {
            let new: Vec<i64> = all.into_iter().filter(|n| !seasons.contains(n)).collect();
            texts.extend(danish::episodes(app, show, &new, Instant::now() + left).await);
        }
        episodes::prefer_danish_names(&mut texts, &tvdb_list);
        danish::apply_episodes(&mut meta, &texts);
    }
    Ok(meta)
}

/// What the catalog itself knows about a film when nobody else answers.
fn catalog_page(item: &Item) -> Map<String, Value> {
    let mut meta = Map::new();
    for (key, value) in
        [("name", &item.name), ("poster", &item.poster), ("description", &item.description), ("releaseInfo", &item.release_info)]
    {
        put(&mut meta, key, value);
    }
    if !item.genres.is_empty() {
        meta.insert("genres".into(), json!(genres::danish(&item.genres)));
    }
    meta
}

async fn within<T>(wait: Duration, job: impl Future<Output = Result<T>>) -> Result<T> {
    timeout(wait, job).await.unwrap_or_else(|_| Err(anyhow!("no answer in time")))
}

fn is_imdb(id: &str) -> bool {
    id.strip_prefix("tt").is_some_and(|n| (5..=10).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

fn tmdb_number(id: &str) -> Option<u32> {
    let number = id.strip_prefix("tmdb:")?;
    if number.starts_with(['0', '+']) { None } else { number.parse().ok() }
}

/// TMDB's word for the kind in its addresses.
fn section(kind: Kind) -> &'static str {
    match kind {
        Kind::Movie => "movie",
        Kind::Series => "tv",
    }
}

fn imdb_of(detail: &Value) -> Option<&str> {
    [&detail["external_ids"]["imdb_id"], &detail["imdb_id"]].into_iter().filter_map(Value::as_str).find(|id| is_imdb(id))
}

/// The trimmed text of a field, empty when it is missing or something else.
fn text<'a>(from: &'a Map<String, Value>, key: &str) -> &'a str {
    from.get(key).map(word).unwrap_or_default()
}

fn word(value: &Value) -> &str {
    value.as_str().unwrap_or_default().trim()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// Whole numbers only; some services send them as `1.0`.
fn number(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 1e9).map(|f| f as i64))
}

/// Some texts hold invisible characters that a TV may draw as boxes.
fn put(meta: &mut Map<String, Value>, key: &str, value: &str) {
    let value = value.replace(['\u{200b}', '\u{2060}', '\u{feff}'], "");
    if !value.trim().is_empty() {
        meta.insert(key.into(), value.trim().into());
    }
}

/// A TMDB picture in one of its widths (`w780`), or empty.
fn picture(width: &str, path: &Value) -> String {
    let path = word(path);
    if path.starts_with('/') { format!("https://image.tmdb.org/t/p/{width}{path}") } else { String::new() }
}

fn year(date: &str) -> Option<&str> {
    date.get(..4).filter(|y| y.bytes().all(|b| b.is_ascii_digit()))
}

/// The form both apps read a date in; empty unless `day` is `2026-11-25`.
fn released(day: &str) -> String {
    match chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d") {
        Ok(day) => day.format("%Y-%m-%dT00:00:00.000Z").to_string(),
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests;
