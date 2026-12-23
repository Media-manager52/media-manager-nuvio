//! Danish text and sharper pictures from TMDB on top of Cinemeta's page.
//! Ids, episode numbers, dates, ratings, cast and links stay as they are.
use std::collections::HashMap;

use anyhow::Result;
use futures::{StreamExt, stream};
use serde_json::{Map, Value, json};
use tokio::time::{Instant, timeout_at};

use super::{HOUR, imdb_of, list, number, picture, put, section, text, tmdb, word};
use crate::{app::App, model::Kind};

/// A show with more seasons keeps its English episodes: fetching them all
/// would take too long.
pub const MOST_SEASONS: usize = 25;

/// TMDB's Danish answer about an IMDb title, or None when TMDB lacks it.
/// `known` is the catalog's TMDB id, which saves a request when it is right.
pub async fn detail(app: &App, kind: Kind, imdb: &str, known: Option<u32>) -> Result<Option<Value>> {
    let ask = async |id: u64| {
        let query = [("language", "da-DK"), ("append_to_response", "images,external_ids"), ("include_image_language", "da,en,null")];
        tmdb::get(app, &format!("/{}/{id}", section(kind)), &query, 24 * HOUR).await
    };
    if let Some(id) = known
        && let Ok(detail) = ask(id.into()).await
        && imdb_of(&detail) == Some(imdb)
    {
        return Ok(Some(detail));
    }
    let found = tmdb::get(app, &format!("/find/{imdb}"), &[("external_source", "imdb_id")], 6 * HOUR).await?;
    match found[format!("{}_results", section(kind))][0]["id"].as_u64() {
        Some(id) => ask(id).await.map(Some),
        None => Ok(None),
    }
}

/// The name Danish and Nordic people know the title by: Badehotellet, not
/// Seaside Hotel, even when TMDB has no Danish name.
pub fn name(kind: Kind, detail: &Value) -> &str {
    let (local, original) = match kind {
        Kind::Movie => ("title", "original_title"),
        Kind::Series => ("name", "original_name"),
    };
    let nordic = ["da", "sv", "no", "nb", "nn"].contains(&word(&detail["original_language"]).to_ascii_lowercase().as_str());
    let original = word(&detail[original]);
    if nordic && !original.is_empty() { original } else { word(&detail[local]) }
}

pub fn apply(meta: &mut Map<String, Value>, kind: Kind, detail: &Value) {
    put(meta, "name", name(kind, detail));
    put(meta, "description", word(&detail["overview"]));
    let mut genres: Vec<String> = list(&detail["genres"]).iter().map(|g| word(&g["name"]).to_string()).collect();
    if genres.is_empty() {
        genres = list(meta.get("genres").unwrap_or(&Value::Null)).iter().map(|g| genre(word(g))).collect();
    }
    genres.retain(|g| !g.is_empty());
    if !genres.is_empty() {
        meta.insert("genres".into(), json!(genres));
    }
    for (key, better) in [
        ("poster", picture("w780", &detail["poster_path"])),
        ("background", picture("w1280", &detail["backdrop_path"])),
        ("logo", logo(&detail["images"]["logos"])),
    ] {
        if poor_picture(text(meta, key)) {
            put(meta, key, &better);
        }
    }
}

/// Missing, or one of Cinemeta's own small Metahub pictures.
fn poor_picture(address: &str) -> bool {
    address.is_empty() || address.to_ascii_lowercase().contains("metahub.space/")
}

/// The best liked logo: Danish, else English, else without words. Not all
/// TVs can show SVG.
pub fn logo(logos: &Value) -> String {
    let score = |l: &Value| l["vote_average"].as_f64().unwrap_or(0.0) * 10.0 + l["vote_count"].as_f64().unwrap_or(0.0);
    for language in ["da", "en", ""] {
        let mut best: Option<&Value> = None;
        for logo in list(logos) {
            let path = word(&logo["file_path"]);
            let usable = path.starts_with('/') && !path.to_ascii_lowercase().ends_with(".svg") && word(&logo["iso_639_1"]) == language;
            if usable && best.is_none_or(|b| score(logo) > score(b)) {
                best = Some(logo);
            }
        }
        if let Some(best) = best {
            return picture("w500", &best["file_path"]);
        }
    }
    String::new()
}

/// TMDB's Danish episodes by season and number. A season that does not answer
/// before `until` keeps its English text.
pub async fn episodes(app: &App, show: u64, seasons: &[i64], until: Instant) -> HashMap<(i64, i64), Value> {
    let wanted: Vec<i64> = seasons.iter().copied().filter(|s| (1..=100).contains(s)).collect();
    if wanted.len() > MOST_SEASONS {
        return HashMap::new();
    }
    let answers = stream::iter(wanted).map(|season| async move {
        let path = format!("/tv/{show}/season/{season}");
        (season, timeout_at(until, tmdb::get(app, &path, &[("language", "da-DK")], 24 * HOUR)).await)
    });
    let mut out = HashMap::new();
    for (season, answer) in answers.buffer_unordered(4).collect::<Vec<_>>().await {
        match answer {
            Ok(Ok(answer)) => {
                out.extend(list(&answer["episodes"]).iter().filter_map(|e| Some(((season, number(&e["episode_number"])?), e.clone()))));
            }
            Ok(Err(error)) => tracing::info!("TMDB show {show} season {season}: {error:#}"),
            Err(_) => tracing::info!("TMDB show {show} season {season}: no answer in time"),
        }
    }
    out
}

pub fn apply_episodes(meta: &mut Map<String, Value>, danish: &HashMap<(i64, i64), Value>) {
    let Some(videos) = meta.get_mut("videos").and_then(Value::as_array_mut) else { return };
    for video in videos.iter_mut().filter_map(Value::as_object_mut) {
        let at = |key: &str| video.get(key).and_then(number);
        let (Some(season), Some(episode)) = (at("season"), at("episode")) else { continue };
        let Some(ours) = danish.get(&(season, episode)) else { continue };
        let name = word(&ours["name"]);
        if !only_a_number(name) {
            put(video, "name", name);
            if video.contains_key("title") {
                put(video, "title", name);
            }
        } else if text(video, "name").is_empty() {
            put(video, "name", name);
        }
        let overview = word(&ours["overview"]);
        put(video, "overview", overview);
        if video.contains_key("description") {
            put(video, "description", overview);
        }
        if poor_picture(text(video, "thumbnail")) {
            put(video, "thumbnail", &picture("w780", &ours["still_path"]));
        }
    }
}

/// `Afsnit 2` is TMDB's stand-in for a name nobody has written.
fn only_a_number(name: &str) -> bool {
    let name = name.to_lowercase();
    ["episode", "afsnit", "ep.", "ep"]
        .iter()
        .any(|word| name.strip_prefix(word).is_some_and(|rest| !rest.trim().is_empty() && rest.trim().bytes().all(|b| b.is_ascii_digit())))
}

/// Cinemeta's English genre in Danish; an unknown one stays as it is.
pub fn genre(english: &str) -> String {
    let danish = match english.trim().to_lowercase().as_str() {
        "action & adventure" => "Action og eventyr",
        "adventure" => "Eventyr",
        "biography" => "Biografi",
        "comedy" => "Komedie",
        "crime" => "Krimi",
        "documentary" => "Dokumentar",
        "family" => "Familie",
        "film-noir" => "Film noir",
        "game-show" => "Quizshow",
        "history" => "Historie",
        "horror" => "Gyser",
        "kids" => "Børn",
        "music" => "Musik",
        "mystery" => "Mysterium",
        "news" => "Nyheder",
        "reality-tv" => "Reality",
        "romance" => "Romantik",
        "sci-fi" | "science fiction" => "Science Fiction",
        "sci-fi & fantasy" => "Sci-Fi og fantasy",
        "short" => "Kortfilm",
        "soap" => "Sæbeopera",
        "talk" | "talk-show" => "Talkshow",
        "tv movie" => "TV-Film",
        "war" => "Krig",
        "war & politics" => "Krig og politik",
        _ => english.trim(),
    };
    danish.to_string()
}
