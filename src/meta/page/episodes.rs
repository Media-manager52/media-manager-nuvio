//! The newest episodes from TVDB. IMDb, and so Cinemeta, gets small Danish
//! shows late or never, and the apps can only open episodes the page lists.
use std::collections::{HashMap, HashSet};

use chrono::{Months, NaiveDate};
use serde_json::{Map, Value, json};

use super::{danish::only_a_number, list, number, put, released, text, word};
use crate::meta::tvdb::Episode;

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

/// "TBA" is TVDB's word for not written yet.
fn known(text: &str) -> &str {
    if text.eq_ignore_ascii_case("TBA") { "" } else { text }
}

/// A name somebody wrote.
fn real(name: &str) -> bool {
    !known(name).is_empty() && !only_a_number(name)
}

/// TMDB gives the English name when it has no Danish one. Without a Danish
/// text beside it, TVDB's Danish name is the better one.
pub fn prefer_danish_names(tmdb: &mut HashMap<(i64, i64), Value>, tvdb: &[Episode]) {
    for theirs in tvdb.iter().filter(|e| real(&e.danish_name)) {
        if let Some(ours) = tmdb.get_mut(&(theirs.season.into(), theirs.number.into()))
            && word(&ours["overview"]).is_empty()
        {
            ours["name"] = Value::Null;
        }
    }
}

/// Danish text from TVDB, and what Cinemeta lacks, for the seasons both
/// number alike.
fn fill(meta: &mut Map<String, Value>, tvdb: &[Episode], seasons: &HashSet<i64>) {
    let theirs: HashMap<_, _> = tvdb.iter().map(|e| ((i64::from(e.season), i64::from(e.number)), e)).collect();
    let Some(Value::Array(videos)) = meta.get_mut("videos") else { return };
    for video in videos.iter_mut().filter_map(Value::as_object_mut) {
        let at = |key: &str| video.get(key).and_then(number);
        let (Some(season), Some(episode)) = (at("season"), at("episode")) else { continue };
        let Some(theirs) = theirs.get(&(season, episode)).filter(|_| seasons.contains(&season)) else { continue };
        let name = if real(&theirs.danish_name) {
            &theirs.danish_name
        } else if real(&theirs.name) && !real(text(video, "name")) && !real(text(video, "title")) {
            &theirs.name
        } else {
            ""
        };
        let both = |video: &mut Map<String, Value>, first: &str, second: &str, value: &str| {
            put(video, first, value);
            if video.contains_key(second) {
                put(video, second, value);
            }
        };
        both(video, "name", "title", name);
        let mut overview = known(&theirs.danish_overview);
        if overview.is_empty() && text(video, "overview").is_empty() && text(video, "description").is_empty() {
            overview = known(&theirs.overview);
        }
        both(video, "overview", "description", overview);
        if text(video, "thumbnail").is_empty() {
            put(video, "thumbnail", &theirs.image);
        }
        if theirs.runtime > 0 && text(video, "runtime").is_empty() {
            put(video, "runtime", &format!("{} min", theirs.runtime));
        }
    }
}

/// Adds the TVDB episodes that come after the end of Cinemeta's list and
/// returns how many. IMDb and TVDB can number a show differently (seasons by
/// year, cartoon segments counted as episodes), and a wrong guess shows an
/// episode twice or one that does not exist. So most of the shared episodes
/// must have the same number and day at both, holes stay holes, and specials,
/// undated episodes and those over a year away are left out.
pub fn add_missing(meta: &mut Map<String, Value>, imdb: &str, tvdb: &[Episode], today: NaiveDate) -> usize {
    let videos = list(meta.get("videos").unwrap_or(&Value::Null));
    let at = |v: &Value| Some((number(&v["season"])?, number(&v["episode"])?)).filter(|k| k.0 > 0);
    let key = |e: &Episode| (i64::from(e.season), i64::from(e.number));
    let mut have: HashSet<(i64, i64)> = videos.iter().filter_map(at).collect();
    let ours: HashMap<_, _> = videos.iter().filter_map(|v| Some((at(v)?, day(word(&v["released"]))?))).collect();
    let theirs: HashMap<_, _> = tvdb.iter().filter_map(|e| Some((key(e), day(&e.aired)?))).collect();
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
    let agreeing: HashSet<i64> = ends.iter().filter(|(_, end)| end.2).map(|(season, _)| *season).collect();
    fill(meta, tvdb, &agreeing);
    let horizon = today + Months::new(12);
    let mut added = Vec::new();
    for episode in tvdb {
        let key @ (season, number) = key(episode);
        if season == 0 || number == 0 {
            continue;
        }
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

fn video(imdb: &str, season: i64, number: i64, aired: NaiveDate, tvdb: &Episode) -> Value {
    let mut video = Map::new();
    let first = |danish: &str, own: &str| known(if known(danish).is_empty() { own } else { danish }).to_string();
    let name = [&tvdb.danish_name, &tvdb.name].into_iter().find(|n| real(n)).cloned().unwrap_or_else(|| format!("Afsnit {number}"));
    let overview = first(&tvdb.danish_overview, &tvdb.overview);
    put(&mut video, "id", &format!("{imdb}:{season}:{number}"));
    for (key, value) in [("season", season), ("episode", number), ("number", number)] {
        video.insert(key.into(), json!(value));
    }
    put(&mut video, "released", &released(&aired.to_string()));
    for (key, value) in [("name", &name), ("title", &name), ("overview", &overview), ("description", &overview), ("thumbnail", &tvdb.image)]
    {
        put(&mut video, key, value);
    }
    if tvdb.runtime > 0 {
        put(&mut video, "runtime", &format!("{} min", tvdb.runtime));
    }
    Value::Object(video)
}
