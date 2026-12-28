//! What a title page shows besides the text: faces, age rating, trailers,
//! season posters, country and running time, all from TMDB's one answer.
use serde_json::{Map, Value, json};

use super::{list, number, picture, put, text, word};
use crate::{
    catalog::{build::age_rating, data::Item},
    model::Kind,
};

/// What `add` reads, for `append_to_response`.
pub fn parts(kind: Kind) -> &'static str {
    match kind {
        Kind::Movie => "images,external_ids,videos,credits,release_dates",
        Kind::Series => "images,external_ids,videos,aggregate_credits,content_ratings",
    }
}

/// Trailers in a language TMDB is not asked for are left out of its answer.
pub const TRAILER_LANGUAGES: &str = "da,en,sv,no,nb,fi,is,de,fr,es,it,ja,ko";

const FACES: usize = 20;
const TRAILERS: usize = 6;

pub fn add(meta: &mut Map<String, Value>, kind: Kind, detail: &Value) {
    let mut extras = Map::new();
    let mut set = |key: &str, people: &[Value]| {
        if !people.is_empty() {
            extras.insert(key.into(), people.into());
        }
    };
    set("cast", &cast(kind, detail));
    set("directors", &crew(detail, &["Director"]));
    // The people behind a series stand where a film's writers do.
    set(
        "writers",
        &match kind {
            Kind::Movie => crew(detail, &["Screenplay", "Writer"]),
            Kind::Series => list(&detail["created_by"]).iter().filter_map(|p| person(p, "")).take(3).collect(),
        },
    );
    put(&mut extras, "certificationLocal", &age_rating(kind, detail).map(age_text).unwrap_or_default());
    let posters: Map<String, Value> = list(&detail["seasons"])
        .iter()
        .filter_map(|s| Some((number(&s["season_number"])?.to_string(), picture("w500", &s["poster_path"]))))
        .filter(|(_, poster)| !poster.is_empty())
        .map(|(season, poster)| (season, poster.into()))
        .collect();
    if !posters.is_empty() {
        extras.insert("seasonPosterByNumber".into(), posters.into());
    }
    if !extras.is_empty() {
        meta.insert("app_extras".into(), extras.into());
    }
    trailers(meta, detail);

    // Two letters: the app writes the country in the TV's own language.
    let made_in = |key: &str, code: &str| list(&detail[key]).iter().map(|c| word(if code.is_empty() { c } else { &c[code] })).collect();
    let mut countries: Vec<&str> = made_in("origin_country", "");
    if countries.is_empty() {
        countries = made_in("production_countries", "iso_3166_1");
    }
    countries.truncate(3);
    put(meta, "country", &countries.join(", "));
    if text(meta, "language").is_empty() {
        put(meta, "language", word(&detail["original_language"]));
    }
    if kind == Kind::Series && text(meta, "status").is_empty() {
        put(meta, "status", word(&detail["status"]));
    }
    if text(meta, "runtime").is_empty()
        && let Some(minutes) = minutes(detail)
    {
        put(meta, "runtime", &format!("{minutes} min"));
    }
}

/// A film's running time, or that of a series' usual or latest episode.
pub fn minutes(detail: &Value) -> Option<i64> {
    [&detail["runtime"], &detail["episode_run_time"][0], &detail["last_episode_to_air"]["runtime"]]
        .into_iter()
        .filter_map(number)
        .find(|m| *m > 0)
}

fn age_text(age: u8) -> String {
    if age == 0 { "Alle".into() } else { format!("{age}+") }
}

fn person(raw: &Value, part: &str) -> Option<Value> {
    let mut person = Map::new();
    put(&mut person, "name", word(&raw["name"]));
    if person.is_empty() {
        return None;
    }
    put(&mut person, "character", part);
    put(&mut person, "photo", &picture("w500", &raw["profile_path"]));
    if let Some(id) = number(&raw["id"]) {
        person.insert("tmdbId".into(), json!(id));
    }
    Some(person.into())
}

fn cast(kind: Kind, detail: &Value) -> Vec<Value> {
    let people = match kind {
        Kind::Movie => &detail["credits"]["cast"],
        Kind::Series => &detail["aggregate_credits"]["cast"],
    };
    let part = |p: &Value| match kind {
        Kind::Movie => danish_part(word(&p["character"])),
        Kind::Series => danish_part(word(&p["roles"][0]["character"])),
    };
    list(people).iter().filter_map(|p| person(p, &part(p))).take(FACES).collect()
}

fn danish_part(part: &str) -> String {
    match part {
        "Self" | "Himself" | "Herself" | "Themselves" => "Sig selv".into(),
        "Host" | "Self - Host" | "Presenter" | "Self - Presenter" => "Vært".into(),
        "Narrator" | "Self - Narrator" => "Fortæller".into(),
        _ => part.replace("(voice)", "(stemme)").replace("(uncredited)", ""),
    }
}

fn crew(detail: &Value, jobs: &[&str]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for raw in list(&detail["credits"]["crew"]).iter().filter(|p| jobs.contains(&word(&p["job"]))) {
        if let Some(person) = person(raw, "").filter(|p| !out.contains(p)) {
            out.push(person);
        }
    }
    out.truncate(3);
    out
}

/// TMDB's trailers have names and languages, Cinemeta's only an address, so
/// TMDB's are used when it has one. A teaser counts when there is nothing else.
fn trailers(meta: &mut Map<String, Value>, detail: &Value) {
    let of = |kind: &str| -> Vec<&Value> {
        list(&detail["videos"]["results"])
            .iter()
            .filter(|v| word(&v["site"]) == "YouTube" && word(&v["type"]) == kind && !word(&v["key"]).is_empty())
            .collect()
    };
    let mut found = of("Trailer");
    let has = |key: &str| meta.get(key).is_some_and(|v| !list(v).is_empty());
    if found.is_empty() && !has("trailers") && !has("trailerStreams") {
        found = of("Teaser");
    }
    if found.is_empty() {
        return;
    }
    found.sort_by_key(|v| {
        let language = ["da", "en"].iter().position(|l| *l == word(&v["iso_639_1"])).unwrap_or(2);
        (language, v["official"] != true)
    });
    found.truncate(TRAILERS);
    let list = found.iter().map(|v| {
        let key = word(&v["key"]);
        json!({"source": key, "ytId": key, "type": word(&v["type"]), "name": word(&v["name"]), "lang": word(&v["iso_639_1"])})
    });
    meta.insert("trailers".into(), list.collect());
    let streams = found.iter().map(|v| json!({"ytId": word(&v["key"]), "title": word(&v["name"])}));
    meta.insert("trailerStreams".into(), streams.collect());
}

/// The page says the same as the card the person pressed.
pub fn like_the_card(meta: &mut Map<String, Value>, item: &Item) {
    put(meta, "name", &item.name);
    if text(meta, "imdbRating").is_empty()
        && let Some(rating) = item.imdb_rating
    {
        put(meta, "imdbRating", &format!("{rating:.1}"));
    }
    for (key, value) in [("logo", &item.logo), ("description", &item.description)] {
        if text(meta, key).is_empty() {
            put(meta, key, value);
        }
    }
}

/// Children get no trailers.
pub fn without_trailers(page: &mut Value) {
    if let Some(meta) = page["meta"].as_object_mut() {
        meta.remove("trailers");
        meta.remove("trailerStreams");
    }
}
