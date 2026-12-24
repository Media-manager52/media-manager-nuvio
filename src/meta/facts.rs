//! Reads what the search needs out of the answers. No waiting here.
use std::sync::LazyLock;

use chrono::{DateTime, NaiveDate};
use regex::Regex;
use serde_json::Value;

use super::tmdb::search_name;
use crate::{
    catalog::data::Item,
    model::{Kind, Title},
};

/// Shows and events that are uploaded by date and not by episode number.
static SPORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(WWE|AEW|NXT|TNA|ROH|NJPW|UFC|Bellator|PFL)\b").unwrap());
/// What TMDB calls WWE's shows; only IMDb's name says WWE.
static MAYBE_SPORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^\s*(Monday Night Raw|Raw|Friday Night SmackDown|SmackDown)\W*$").unwrap());
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:(?:episode|afsnit|ep\.?)\s*\d+|TBA)$").unwrap());

pub fn sport(name: &str) -> bool {
    SPORT.is_match(name)
}

pub fn maybe_sport(name: &str) -> bool {
    sport(name) || MAYBE_SPORT.is_match(name)
}

/// A long list is mostly the same few names in other alphabets.
const MOST_NAMES: usize = 100;

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default().trim()
}

fn some(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

pub fn number(value: &Value) -> Option<u32> {
    value.as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0)
}

/// The year `1999`, `2003–2020` or `2026-11-25` starts with; 0 when it does not.
pub fn year(text: &str) -> u16 {
    text.trim().get(..4).and_then(|y| y.parse().ok()).filter(|y| (1880..=2200).contains(y)).unwrap_or(0)
}

/// A name worth asking for besides the ones already there.
fn another(name: &str, taken: &[&str]) -> Option<String> {
    let same = |other: &&str| other.to_lowercase() == name.to_lowercase();
    if name.len() > 250 || taken.iter().any(same) { None } else { some(name) }
}

/// Reads a result of `/find` as well as a whole TMDB page.
pub fn from_tmdb(kind: Kind, entry: &Value) -> Title {
    let (field, original) = match kind {
        Kind::Movie => ("title", "original_title"),
        Kind::Series => ("name", "original_name"),
    };
    let (english, original) = (text(&entry[field]), text(&entry[original]));
    let language = match text(&entry["original_language"]).to_ascii_lowercase().as_str() {
        "" | "xx" => None,
        // TMDB's own code for Cantonese.
        "cn" => Some("zh".to_string()),
        code => Some(code.to_string()),
    };
    let name = search_name(english, original, language.as_deref().unwrap_or_default());
    let translations = entry["translations"]["translations"].as_array().map(Vec::as_slice).unwrap_or_default();
    let danish = translations.iter().find(|t| t["iso_639_1"] == "da").map_or("", |t| text(&t["data"][field]));
    let english_name = another(english, &[name]);
    let danish_name = another(danish, &[name, english]);
    let original_name = another(original, &[name, english, danish]);
    // Alternative titles first: they are what the title is known by, while a
    // translation can be one person's guess.
    let alternative = [&entry["alternative_titles"]["titles"], &entry["alternative_titles"]["results"]];
    let alternative = alternative.into_iter().filter_map(Value::as_array).flatten().map(|t| text(&t["title"]));
    let mut other_names: Vec<String> = Vec::new();
    for other in alternative.chain(translations.iter().map(|t| text(&t["data"][field]))) {
        let taken: Vec<&str> = [name, english, danish, original].into_iter().chain(other_names.iter().map(String::as_str)).collect();
        if let Some(other) = another(other, &taken).filter(|_| other_names.len() < MOST_NAMES) {
            other_names.push(other);
        }
    }
    let imdb = [&entry["external_ids"]["imdb_id"], &entry["imdb_id"]].into_iter().map(text).find(|id| id.starts_with("tt"));
    Title {
        imdb: imdb.map(Into::into),
        tmdb: number(&entry["id"]),
        tvdb: number(&entry["external_ids"]["tvdb_id"]),
        original_name,
        english_name,
        danish_name,
        other_names,
        name: name.into(),
        year: year(&first_date(kind, entry)),
        original_language: language,
        runtime_minutes: number(&entry["runtime"]).or_else(|| number(&entry["episode_run_time"][0])),
        poster: some(text(&entry["poster_path"])).filter(|p| p.starts_with('/')).map(|p| format!("https://image.tmdb.org/t/p/w780{p}")),
        ..Default::default()
    }
}

/// Brand-new Danish TV often has no main date on its premiere day, while the
/// Danish release or the first season already has one.
pub fn first_date(kind: Kind, entry: &Value) -> String {
    let date = |value: &Value| text(value).get(..10).filter(|d| year(d) > 0).map(str::to_string);
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    match kind {
        Kind::Movie => date(&entry["release_date"]).or_else(|| {
            let countries = list(&entry["release_dates"]["results"]);
            countries.iter().flat_map(|c| list(&c["release_dates"])).filter_map(|r| date(&r["release_date"])).min()
        }),
        Kind::Series => date(&entry["first_air_date"])
            .or_else(|| {
                let seasons = list(&entry["seasons"]);
                seasons.iter().filter(|s| number(&s["season_number"]).is_some()).filter_map(|s| date(&s["air_date"])).min()
            })
            .or_else(|| date(&entry["last_air_date"])),
    }
    .unwrap_or_default()
}

pub fn from_item(item: &Item) -> Title {
    Title {
        name: item.name.trim().into(),
        year: year(&item.release_info),
        tmdb: (item.tmdb_id > 0).then_some(item.tmdb_id),
        original_language: some(item.language.trim()),
        poster: some(item.poster.trim()),
        ..Default::default()
    }
}

pub fn from_cinemeta(meta: &Value) -> Title {
    let digits = |s: &str| s.trim().split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
    // `136 min` or `2h 16min`.
    let runtime = text(&meta["runtime"]);
    let runtime = runtime.split_once('h').map_or_else(|| digits(runtime), |(h, m)| digits(h) * 60 + digits(m));
    Title {
        name: text(&meta["name"]).into(),
        // New titles have only the second one.
        year: [&meta["year"], &meta["releaseInfo"]].into_iter().map(|y| year(text(y))).find(|y| *y > 0).unwrap_or(0),
        runtime_minutes: (1..1440).contains(&runtime).then_some(runtime),
        poster: some(text(&meta["poster"])),
        ..Default::default()
    }
}

/// Takes from `more` what `title` does not know yet.
pub fn fill(title: &mut Title, more: Title) {
    if title.name.is_empty() {
        title.name = more.name;
    }
    if title.year == 0 {
        title.year = more.year;
    }
    let name = title.name.clone();
    let fits = |other: Option<String>| other.filter(|o| o.to_lowercase() != name.to_lowercase());
    title.original_name = title.original_name.take().or(fits(more.original_name));
    title.english_name = title.english_name.take().or(fits(more.english_name));
    title.danish_name = title.danish_name.take().or(fits(more.danish_name));
    if title.other_names.is_empty() {
        title.other_names = more.other_names;
    }
    title.imdb = title.imdb.take().or(more.imdb);
    title.tmdb = title.tmdb.or(more.tmdb);
    title.tvdb = title.tvdb.or(more.tvdb);
    title.original_language = title.original_language.take().or(more.original_language);
    title.runtime_minutes = title.runtime_minutes.or(more.runtime_minutes);
    title.poster = title.poster.take().or(more.poster);
}

/// One episode as a source tells it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Episode {
    pub name: Option<String>,
    pub aired_at: Option<String>,
    pub runtime: Option<u32>,
}

/// `Afsnit 3` is a placeholder and not a name.
pub fn episode_name(name: &str) -> Option<String> {
    some(name.trim()).filter(|n| !PLACEHOLDER.is_match(n))
}

/// A date without a time: midnight UTC, the way Cinemeta writes it too.
pub fn midnight(date: &str) -> Option<String> {
    NaiveDate::parse_from_str(date, "%Y-%m-%d").ok().map(|day| format!("{}T00:00:00Z", day.format("%Y-%m-%d")))
}

/// From a TMDB season.
pub fn tmdb_episode(season: &Value, number_wanted: u16) -> Option<Episode> {
    let episode = season["episodes"].as_array()?.iter().find(|e| e["episode_number"] == number_wanted)?;
    Some(Episode {
        name: episode_name(text(&episode["name"])),
        aired_at: midnight(text(&episode["air_date"])),
        runtime: number(&episode["runtime"]),
    })
}

/// From Cinemeta's list, which has the time of day.
pub fn cinemeta_episode(meta: &Value, season: u16, number_wanted: u16) -> Option<Episode> {
    let wanted = |v: &&Value| v["season"] == season && (v["episode"] == number_wanted || v["number"] == number_wanted);
    let video = meta["videos"].as_array()?.iter().find(wanted)?;
    let name = [&video["name"], &video["title"]].into_iter().map(text).find(|n| !n.is_empty()).unwrap_or_default();
    let aired_at = some(text(&video["released"])).filter(|at| DateTime::parse_from_rfc3339(at).is_ok());
    Some(Episode { name: episode_name(name), aired_at, runtime: None })
}
