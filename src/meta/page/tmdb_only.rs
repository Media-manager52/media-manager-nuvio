//! A page from TMDB alone: titles without an IMDb id, and every title when
//! Cinemeta does not answer. Episode ids keep the id that was asked for.
use anyhow::{Context, Result, bail};
use futures::{StreamExt, TryStreamExt, stream};
use serde_json::{Map, Value, json};

use super::{
    HOUR,
    danish::{self, logo},
    extras, genres, list, not_found, number, picture, put, released, section, tmdb, tmdb_number, word, year,
};
use crate::{app::App, model::Kind};

/// None when TMDB answered that it does not know the title.
pub async fn page(app: &App, kind: Kind, id: &str) -> Result<Option<Map<String, Value>>> {
    match load(app, kind, id).await {
        Err(error) if not_found(&error) => Ok(None),
        answer => answer,
    }
}

async fn load(app: &App, kind: Kind, id: &str) -> Result<Option<Map<String, Value>>> {
    let show = match tmdb_number(id) {
        Some(number) => number.into(),
        None => {
            let found = tmdb::get(app, &format!("/find/{id}"), &[("external_source", "imdb_id")], 24 * HOUR).await?;
            // Two titles behind one id: a wrong page is worse than none.
            match list(&found[format!("{}_results", section(kind))]) {
                [one] => one["id"].as_u64().context("TMDB's match has no id")?,
                _ => return Ok(None),
            }
        }
    };
    let path = format!("/{}/{show}", section(kind));
    let query = [
        ("language", "da-DK"),
        ("append_to_response", extras::parts(kind)),
        ("include_image_language", "da,null,en"),
        ("include_video_language", extras::TRAILER_LANGUAGES),
    ];
    let detail = tmdb::get(app, &path, &query, HOUR).await?;
    let mut english = Value::Null;
    if word(&detail["overview"]).is_empty() {
        english = tmdb::get(app, &path, &[], HOUR).await.unwrap_or_default();
    }
    let mut date = title_date(kind, &detail);
    if date.is_empty() {
        date = date_in_search(app, kind, show, word(&detail[if kind == Kind::Movie { "title" } else { "name" }])).await;
    }
    let mut seasons = Vec::new();
    if kind == Kind::Series {
        let numbers: Vec<i64> =
            list(&detail["seasons"]).iter().filter_map(|s| number(&s["season_number"])).filter(|n| (0..=999).contains(n)).collect();
        if numbers.len() > 200 {
            bail!("TMDB lists too many seasons");
        }
        // A list with a season missing would look complete, so one failure fails all.
        seasons = stream::iter(numbers)
            .map(|n| {
                let path = format!("{path}/season/{n}");
                async move {
                    match tmdb::get(app, &path, &[("language", "da-DK")], HOUR).await {
                        // Listed, but without a page of its own: no episodes yet.
                        Err(error) if not_found(&error) => Ok((n, Value::Null)),
                        answer => answer.map(|answer| (n, answer)),
                    }
                }
            })
            .buffered(4)
            .try_collect()
            .await?;
    }
    let mut meta = build(kind, id, show, &detail, &english, &date, &seasons).context("TMDB has no name for the title")?;
    extras::add(&mut meta, kind, &detail);
    Ok(Some(meta))
}

/// The search list can know a date the title itself lacks.
async fn date_in_search(app: &App, kind: Kind, id: u64, name: &str) -> String {
    let query = [("query", name), ("language", "da-DK")];
    let found = tmdb::get(app, &format!("/search/{}", section(kind)), &query, HOUR).await.unwrap_or_default();
    let hit = list(&found["results"]).iter().find(|r| r["id"].as_u64() == Some(id));
    hit.map(|r| word(&r[date_field(kind)]).to_string()).unwrap_or_default()
}

pub fn date_field(kind: Kind) -> &'static str {
    match kind {
        Kind::Movie => "release_date",
        Kind::Series => "first_air_date",
    }
}

/// The title's date, else the earliest other date TMDB has. On its first day
/// a Danish title often has only the Danish or the season's date.
pub fn title_date(kind: Kind, detail: &Value) -> String {
    let own = word(&detail[date_field(kind)]);
    if year(own).is_some() {
        return own.to_string();
    }
    let day = |v: &Value| word(v).get(..10).filter(|d| year(d).is_some()).map(str::to_string);
    let other = match kind {
        Kind::Series => list(&detail["seasons"])
            .iter()
            .filter(|s| number(&s["season_number"]).is_some_and(|n| n > 0))
            .filter_map(|s| day(&s["air_date"]))
            .min()
            .or_else(|| day(&detail["last_air_date"])),
        Kind::Movie => list(&detail["release_dates"]["results"])
            .iter()
            .flat_map(|country| list(&country["release_dates"]))
            .filter_map(|r| day(&r["release_date"]))
            .min(),
    };
    other.unwrap_or_default()
}

pub fn build(
    kind: Kind,
    id: &str,
    show: u64,
    detail: &Value,
    english: &Value,
    date: &str,
    seasons: &[(i64, Value)],
) -> Option<Map<String, Value>> {
    let name = word(&detail[if kind == Kind::Movie { "title" } else { "name" }]);
    if name.is_empty() {
        return None;
    }
    let mut meta = Map::new();
    put(&mut meta, "name", name);
    meta.insert("moviedb_id".into(), json!(show));
    // `put` leaves a value alone when the new one is empty: Danish wins.
    put(&mut meta, "description", word(&english["overview"]));
    put(&mut meta, "description", word(&detail["overview"]));
    put(&mut meta, "releaseInfo", year(date).unwrap_or_default());
    put(&mut meta, "released", &released(date));
    // A new title can have pictures before TMDB has chosen one of them.
    let images = &detail["images"];
    put(&mut meta, "poster", &picture("w780", &images["posters"][0]["file_path"]));
    put(&mut meta, "poster", &picture("w780", &detail["poster_path"]));
    put(&mut meta, "background", &picture("w1280", &images["backdrops"][0]["file_path"]));
    put(&mut meta, "background", &picture("w1280", &detail["backdrop_path"]));
    put(&mut meta, "logo", &logo(&images["logos"]));
    if let Some(minutes) = number(&detail["runtime"]).filter(|m| *m > 0) {
        put(&mut meta, "runtime", &format!("{minutes} min"));
    }
    let genres = genres::danish(&list(&detail["genres"]).iter().map(|g| word(&g["name"]).to_string()).collect::<Vec<_>>());
    if !genres.is_empty() {
        meta.insert("genres".into(), json!(genres));
    }
    if kind == Kind::Series {
        let mut videos: Vec<(i64, i64, Value)> = Vec::new();
        for (season, answer) in seasons {
            for episode in list(&answer["episodes"]) {
                if let Some(n) = number(&episode["episode_number"]).filter(|n| (1..=9999).contains(n)) {
                    videos.push((*season, n, video(id, *season, n, episode)));
                }
            }
        }
        videos.sort_by_key(|v| (v.0, v.1));
        meta.insert("videos".into(), videos.into_iter().map(|v| v.2).collect());
    }
    Some(meta)
}

fn video(id: &str, season: i64, number: i64, episode: &Value) -> Value {
    let mut video = Map::new();
    put(&mut video, "id", &format!("{id}:{season}:{number}"));
    video.insert("season".into(), json!(season));
    video.insert("episode".into(), json!(number));
    put(&mut video, "name", &format!("Afsnit {number}"));
    put(&mut video, "name", word(&episode["name"]));
    put(&mut video, "overview", word(&episode["overview"]));
    put(&mut video, "released", &released(word(&episode["air_date"])));
    put(&mut video, "thumbnail", &picture("w780", &episode["still_path"]));
    danish::numbers(&mut video, episode);
    Value::Object(video)
}
