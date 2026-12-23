//! The newest episodes from TVDB. IMDb, and so Cinemeta, gets small Danish
//! shows late or never, and the apps can only open episodes the page lists.
use std::collections::{HashMap, HashSet};

use anyhow::Result;
use chrono::{Months, NaiveDate};
use serde_json::{Map, Value, json};

use super::{HOUR, list, number, put, released, word};
use crate::{app::App, meta::tvdb};

/// TVDB's episodes in broadcast order; empty when TVDB lacks the show.
pub async fn tvdb_episodes(app: &App, imdb: &str) -> Result<Vec<Value>> {
    let found = tvdb::get(app, &format!("/search/remoteid/{imdb}"), 6 * HOUR).await?;
    let Some(show) = list(&found["data"]).iter().find_map(|hit| hit["series"]["id"].as_u64()) else { return Ok(Vec::new()) };
    let mut all = Vec::new();
    for page in 0..10 {
        let mut answer = tvdb::get(app, &format!("/series/{show}/episodes/official?page={page}"), 6 * HOUR).await?;
        if let Value::Array(episodes) = answer["data"]["episodes"].take() {
            all.extend(episodes);
        }
        if word(&answer["links"]["next"]).is_empty() {
            break;
        }
    }
    Ok(all)
}

/// The numbered seasons of a page, without specials.
pub fn seasons(meta: &Map<String, Value>) -> Vec<i64> {
    let mut seasons = Vec::new();
    for season in list(meta.get("videos").unwrap_or(&Value::Null)).iter().filter_map(|v| number(&v["season"])) {
        if season > 0 && !seasons.contains(&season) {
            seasons.push(season);
        }
    }
    seasons
}

fn day(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text.get(..10)?, "%Y-%m-%d").ok()
}

/// Eight of ten.
fn most(part: usize, whole: usize) -> bool {
    whole > 0 && part * 10 >= whole * 8
}

/// Adds the TVDB episodes that come after the end of Cinemeta's list and
/// returns how many. IMDb and TVDB can number a show differently (seasons by
/// year, cartoon segments counted as episodes), and a wrong guess shows an
/// episode twice or one that does not exist. So most of the shared episodes
/// must have the same number and day at both, holes stay holes, and specials,
/// undated episodes and those over a year away are left out.
pub fn add_missing(meta: &mut Map<String, Value>, imdb: &str, tvdb: &[Value], today: NaiveDate) -> usize {
    let videos = list(meta.get("videos").unwrap_or(&Value::Null));
    let at = |v: &Value, season: &str, episode: &str| Some((number(&v[season])?, number(&v[episode])?)).filter(|k| k.0 > 0);
    let mut have: HashSet<(i64, i64)> = videos.iter().filter_map(|v| at(v, "season", "episode")).collect();
    let ours: HashMap<_, _> = videos.iter().filter_map(|v| Some((at(v, "season", "episode")?, day(word(&v["released"]))?))).collect();
    let theirs: HashMap<_, _> = tvdb.iter().filter_map(|e| Some((at(e, "seasonNumber", "number")?, day(word(&e["aired"]))?))).collect();
    let Some(last_day) = ours.values().max().copied() else { return 0 };
    let last_season = have.iter().map(|k| k.0).max().unwrap_or(0);
    let last_episode = |season: i64| have.iter().filter(|k| k.0 == season).map(|k| k.1).max();

    let agrees = |season: Option<i64>| {
        let both: Vec<bool> = ours
            .iter()
            .filter(|(k, _)| season.is_none_or(|s| s == k.0))
            .filter_map(|(k, day)| Some((*theirs.get(k)? - *day).num_days().abs() <= 3))
            .collect();
        most(both.iter().filter(|same| **same).count(), both.len())
    };
    if !most(have.iter().filter(|k| theirs.contains_key(k)).count(), have.len()) || !agrees(None) {
        return 0;
    }
    // Where each season ends before anything is added.
    let ends: HashMap<i64, (i64, Option<NaiveDate>, bool)> = have
        .iter()
        .map(|k| k.0)
        .collect::<HashSet<_>>()
        .into_iter()
        .map(|s| (s, (last_episode(s).unwrap_or(0), ours.iter().filter(|(k, _)| k.0 == s).map(|(_, d)| *d).max(), agrees(Some(s)))))
        .collect();
    let horizon = today + Months::new(12);
    let mut added = Vec::new();
    for episode in tvdb {
        let Some(key @ (season, number)) = at(episode, "seasonNumber", "number").filter(|k| k.1 > 0) else { continue };
        let Some(aired) = theirs.get(&key).copied().filter(|d| *d <= horizon) else { continue };
        let continues = match ends.get(&season) {
            Some((end, end_day, agrees)) => number > *end && *agrees && end_day.is_none_or(|d| aired >= d),
            None => season > last_season && aired >= last_day,
        };
        if continues && have.insert(key) {
            added.push(video(imdb, season, number, aired, episode));
        }
    }
    let count = added.len();
    if count > 0
        && let Some(Value::Array(videos)) = meta.get_mut("videos")
    {
        videos.extend(added);
        videos.sort_by_key(|v| (super::number(&v["season"]).unwrap_or(0), super::number(&v["episode"]).unwrap_or(0)));
    }
    count
}

fn video(imdb: &str, season: i64, number: i64, aired: NaiveDate, tvdb: &Value) -> Value {
    let mut video = Map::new();
    let known = |key: &str| Some(word(&tvdb[key])).filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("TBA"));
    let name = known("name").map_or_else(|| format!("Afsnit {number}"), str::to_string);
    put(&mut video, "id", &format!("{imdb}:{season}:{number}"));
    for (key, value) in [("season", season), ("episode", number), ("number", number)] {
        video.insert(key.into(), json!(value));
    }
    put(&mut video, "released", &released(&aired.to_string()));
    put(&mut video, "name", &name);
    put(&mut video, "title", &name);
    put(&mut video, "overview", known("overview").unwrap_or_default());
    put(&mut video, "description", known("overview").unwrap_or_default());
    put(&mut video, "thumbnail", word(&tvdb["image"]));
    if let Some(minutes) = super::number(&tvdb["runtime"]).filter(|m| *m > 0) {
        put(&mut video, "runtime", &format!("{minutes} min"));
    }
    Value::Object(video)
}
