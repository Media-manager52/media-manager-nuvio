//! The search row. TMDB knows Danish, English and original names, and new
//! Danish television that IMDb does not have yet.
use std::{collections::HashSet, sync::LazyLock};

use anyhow::Result;
use futures::future::join_all;
use regex::Regex;
use serde_json::{Map, Value, json};

use super::{PATIENCE, is_imdb, list, not_found, picture, put, section, text, tmdb, tmdb_only::date_field, within, word, year};
use crate::{
    app::App,
    catalog::data::{self, Snapshot},
    meta::cinemeta,
    model::{Kind, Profile, Target, Viewer},
    people,
};

const QUARTER: i64 = 15 * 60;
/// A page mixes films, series and people, so one page can hold few films.
const PAGES: u64 = 3;

/// The search row: `kind` and what the person typed, best match first. An
/// error when a service is down, so nobody knows whether the title exists.
pub async fn search(app: &App, viewer: &Viewer, kind: &str, typed: &str) -> Result<Vec<Value>> {
    let kind = match kind {
        "movie" => Kind::Movie,
        "series" => Kind::Series,
        _ => return Ok(Vec::new()),
    };
    let typed = typed.trim();
    if typed.is_empty() || typed.len() > 120 {
        return Ok(Vec::new());
    }
    let found = within(PATIENCE, ask(app, kind, typed)).await;
    let hits = match imdb_in(typed).filter(|_| !found.as_ref().is_ok_and(|hits| !hits.is_empty())) {
        // A new IMDb title that TMDB has not linked yet, or TMDB is down.
        Some(imdb) => match cinemeta::meta(app, kind, &imdb).await {
            Ok(meta) => from_cinemeta(kind, &imdb, &meta).into_iter().collect(),
            Err(error) if not_found(&error) => found?,
            Err(error) => return Err(error),
        },
        None => found?,
    };
    let profile = viewer.person.profile;
    if profile == Profile::Main {
        return Ok(hits);
    }
    let may_open = |id: &str| people::may_open(app, profile, &Target { kind, id: id.into(), season: 0, episode: 0 });
    Ok(for_children(hits, kind, &data::current(app, profile), may_open))
}

async fn ask(app: &App, kind: Kind, typed: &str) -> Result<Vec<Value>> {
    if let Some(imdb) = imdb_in(typed) {
        let found = tmdb::get(app, &format!("/find/{imdb}"), &[("external_source", "imdb_id"), ("language", "da-DK")], QUARTER).await;
        let found = match found {
            Err(error) if not_found(&error) => return Ok(Vec::new()),
            found => found?,
        };
        return Ok(hits(kind, &found[format!("{}_results", section(kind))], Some(&imdb)));
    }
    if let Some((title, year)) = split_year(typed) {
        let year_field = if kind == Kind::Movie { "year" } else { "first_air_date_year" };
        let found = pages(app, &format!("/search/{}", section(kind)), &[("query", title), (year_field, year)]).await?;
        let hits = hits(kind, &found, None);
        if !hits.is_empty() {
            return Ok(hits);
        }
        // Blade Runner 2049: the number belonged to the name.
    }
    Ok(hits(kind, &pages(app, "/search/multi", &[("query", typed)]).await?, None))
}

/// The results of the first pages in TMDB's order. Only the first page must answer.
async fn pages(app: &App, path: &str, query: &[(&str, &str)]) -> Result<Value> {
    let page = async |number: u64| {
        let number = number.to_string();
        let query = [query, &[("language", "da-DK"), ("include_adult", "false"), ("page", &number)]].concat();
        tmdb::get(app, path, &query, QUARTER).await
    };
    let first = page(1).await?;
    let last = first["total_pages"].as_u64().unwrap_or(1).min(PAGES);
    let more = join_all((2..=last).map(page)).await;
    let all = std::iter::once(&first).chain(more.iter().flatten());
    Ok(all.flat_map(|answer| list(&answer["results"])).cloned().collect())
}

/// TMDB's results of one kind as cards, each title once.
pub fn hits(kind: Kind, results: &Value, imdb: Option<&str>) -> Vec<Value> {
    let mut seen = HashSet::new();
    let of_kind = |r: &&Value| r["media_type"].as_str().is_none_or(|t| t == section(kind));
    list(results).iter().filter(of_kind).filter_map(|r| card(kind, r, imdb).filter(|_| seen.insert(r["id"].as_u64()))).collect()
}

fn card(kind: Kind, result: &Value, imdb: Option<&str>) -> Option<Value> {
    let number = result["id"].as_u64().filter(|n| *n > 0)?;
    let name = word(&result[if kind == Kind::Movie { "title" } else { "name" }]);
    if name.is_empty() {
        return None;
    }
    let mut card = Map::new();
    put(&mut card, "id", &imdb.map_or_else(|| format!("tmdb:{number}"), str::to_string));
    put(&mut card, "type", kind.as_str());
    put(&mut card, "name", name);
    card.insert("moviedb_id".into(), json!(number));
    put(&mut card, "description", word(&result["overview"]));
    put(&mut card, "releaseInfo", year(word(&result[date_field(kind)])).unwrap_or_default());
    put(&mut card, "poster", &picture("w500", &result["poster_path"]));
    put(&mut card, "background", &picture("w1280", &result["backdrop_path"]));
    Some(Value::Object(card))
}

pub fn from_cinemeta(kind: Kind, imdb: &str, meta: &Value) -> Option<Value> {
    let meta = meta.as_object().filter(|m| !text(m, "name").is_empty())?;
    let mut card = Map::new();
    put(&mut card, "id", imdb);
    put(&mut card, "type", kind.as_str());
    put(&mut card, "poster", &format!("https://images.metahub.space/poster/medium/{imdb}/img"));
    for key in ["name", "poster", "description", "background", "imdbRating"] {
        put(&mut card, key, text(meta, key));
    }
    put(&mut card, "releaseInfo", [text(meta, "releaseInfo"), text(meta, "year")].into_iter().find_map(year).unwrap_or_default());
    Some(Value::Object(card))
}

/// Only what the children's catalog holds, under the id it has there, so the
/// title gets the same page and streams as from its row.
pub fn for_children(hits: Vec<Value>, kind: Kind, catalog: &Snapshot, may_open: impl Fn(&str) -> bool) -> Vec<Value> {
    let known = |number: u64| {
        let mut items = catalog.catalogs.values().flatten();
        items.find(|i| u64::from(i.tmdb_id) == number && i.r#type == kind.as_str() && may_open(&i.id)).map(|i| i.id.clone())
    };
    hits.into_iter()
        .filter_map(|mut hit| {
            let own = || hit["id"].as_str().filter(|id| may_open(id)).map(str::to_string);
            hit["id"] = hit["moviedb_id"].as_u64().and_then(known).or_else(own)?.into();
            Some(hit)
        })
        .collect()
}

/// The id when a person typed or pasted `tt0133093` or an imdb.com address.
/// The router has made `//` in the address one slash.
pub fn imdb_in(typed: &str) -> Option<String> {
    static ADDRESS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:https?:/{1,2})?(?:(?:www|m)\.)?imdb\.com/title/(tt[0-9]+)(?:[/?#].*)?$").unwrap());
    let typed = typed.trim().to_lowercase();
    let id = ADDRESS.captures(&typed).map_or(typed.as_str(), |c| c.get(1).unwrap().as_str());
    is_imdb(id).then(|| id.to_string())
}

/// `Chat 2026` and `Chat (2026)`; `2001` alone is a name.
pub fn split_year(typed: &str) -> Option<(&str, &str)> {
    static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(.+?)\s+\(?(18[89][0-9]|19[0-9]{2}|20[0-9]{2})\)?\s*$").unwrap());
    let found = YEAR.captures(typed)?;
    Some((found.get(1)?.as_str(), found.get(2)?.as_str()))
}
