//! One title as TMDB and MDBList describe it, and the age it is shown from.
use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde_json::Value;

use super::{
    available::Home,
    filter::{country_key, norm},
};
use crate::{catalog::data::Item, catalog::settings::Settings, model::Kind};

const IMAGE: &str = "https://image.tmdb.org/t/p";
/// These titles are shown under their own name: Badehotellet, not "Seaside Hotel".
const NORDIC: [&str; 5] = ["da", "sv", "no", "nb", "nn"];

#[derive(Clone, Debug, Default)]
pub struct Title {
    pub tmdb_id: u32,
    pub imdb: String,
    pub series: bool,
    /// What the profile shows; `dress` chooses it.
    pub name: String,
    pub poster: String,
    pub english_name: String,
    /// The original name of a Nordic title.
    pub nordic_name: String,
    pub danish_name: String,
    pub any_poster: String,
    pub danish_poster: String,
    /// TMDB says so; MDBList may later name another language.
    pub danish: bool,
    pub background: String,
    pub logo: String,
    pub wide: String,
    pub year: i32,
    pub released: String,
    pub genres: Vec<String>,
    pub countries: Vec<String>,
    pub language: String,
    pub companies: Vec<String>,
    pub networks: Vec<String>,
    pub collection: u32,
    pub keywords: Vec<String>,
    pub status: String,
    pub runtime: u32,
    /// Series only: the usual or latest episode's minutes, for the card.
    pub episode_runtime: u32,
    pub rating: f64,
    pub votes: u32,
    pub popularity: f64,
    pub imdb_rating: f64,
    pub imdb_votes: u32,
    pub overview: String,
    /// The age the filters use; None: no rating anywhere.
    pub age: Option<u8>,
    pub tmdb_age: Option<u8>,
    pub danish_age: Option<u8>,
    /// Common Sense Media has reviewed it.
    pub commonsense: bool,
    pub commonsense_age: Option<u8>,
    pub certification: String,
    /// Picked by hand in the library being built.
    pub curated: bool,
    /// Films only.
    pub home: Option<Home>,
    /// MDBList has answered for this title.
    pub enriched: bool,
}

pub fn text(value: &Value) -> String {
    // Without the invisible characters a TV may draw as boxes.
    value.as_str().unwrap_or_default().replace(['\u{200b}', '\u{2060}', '\u{feff}'], "").trim().to_string()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn names(value: &Value) -> Vec<String> {
    list(value).iter().map(|v| text(&v["name"])).filter(|n| !n.is_empty()).collect()
}

fn whole(value: &Value) -> u32 {
    value.as_f64().unwrap_or(0.0) as u32
}

impl Title {
    /// None when it has no name. Without an IMDb id it goes by TMDB's.
    pub fn read(kind: Kind, tmdb_id: u32, d: &Value) -> Option<Title> {
        let imdb = [&d["imdb_id"], &d["external_ids"]["imdb_id"]]
            .into_iter()
            .map(text)
            .find(|id| id.starts_with("tt"))
            .unwrap_or_else(|| format!("tmdb:{tmdb_id}"));
        let either = |a: &str, b: &str| Some(text(&d[a])).filter(|v| !v.is_empty()).unwrap_or_else(|| text(&d[b]));
        let language = text(&d["original_language"]).to_lowercase();
        let original = either("original_title", "original_name");
        let danish = list(&d["translations"]["translations"])
            .iter()
            .find(|t| t["iso_639_1"] == "da" && t["iso_3166_1"] == "DK")
            .map_or(&Value::Null, |t| &t["data"]);
        let danish_name = [&danish["title"], &danish["name"]].into_iter().map(text).find(|n| !n.is_empty());
        let released = either("release_date", "first_air_date");
        let keywords = names(&d["keywords"]["keywords"]);
        let ages = ages_by_country(kind, d);
        let danish_age = ages.get("DK").copied();
        let tmdb_age = danish_age.or_else(|| ages.values().max().copied());
        let title = Title {
            tmdb_id,
            series: kind == Kind::Series,
            english_name: either("title", "name"),
            nordic_name: if NORDIC.contains(&language.as_str()) { original } else { String::new() },
            danish_name: danish_name.unwrap_or_default(),
            any_poster: text(&d["poster_path"]),
            danish_poster: danish_poster(d),
            danish: language == "da",
            background: text(&d["backdrop_path"]),
            wide: with_words(&d["images"]["backdrops"]),
            logo: crate::meta::page::danish::logo(&d["images"]["logos"]),
            year: released.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0),
            released,
            genres: names(&d["genres"]),
            countries: list(&d["origin_country"]).iter().map(|c| country_key(&text(c))).collect(),
            language,
            companies: names(&d["production_companies"]),
            networks: names(&d["networks"]),
            collection: whole(&d["belongs_to_collection"]["id"]),
            keywords: if keywords.is_empty() { names(&d["keywords"]["results"]) } else { keywords },
            status: text(&d["status"]),
            runtime: whole(&d["runtime"]),
            episode_runtime: [&d["episode_run_time"][0], &d["last_episode_to_air"]["runtime"]]
                .into_iter()
                .map(whole)
                .find(|m| *m > 0)
                .unwrap_or(0),
            rating: d["vote_average"].as_f64().unwrap_or(0.0),
            votes: whole(&d["vote_count"]),
            popularity: d["popularity"].as_f64().unwrap_or(0.0),
            overview: Some(text(&danish["overview"])).filter(|o| !o.is_empty()).unwrap_or_else(|| text(&d["overview"])),
            age: tmdb_age,
            tmdb_age,
            danish_age,
            home: (kind == Kind::Movie).then(|| Home::read(d)),
            imdb,
            ..Default::default()
        };
        (!title.english_name.is_empty() || !title.nordic_name.is_empty()).then_some(title)
    }

    /// Adds what MDBList knows.
    pub fn enrich(&mut self, row: &Value) {
        self.enriched = true;
        if let Some(imdb) = list(&row["ratings"]).iter().find(|r| r["source"] == "imdb")
            && let Some(value) = imdb["value"].as_f64().filter(|v| *v > 0.0)
        {
            self.imdb_rating = value;
            self.imdb_votes = whole(&imdb["votes"]);
        }
        let (country, language) = (text(&row["country"]), text(&row["language"]));
        if !country.is_empty() {
            self.countries = vec![country_key(&country)];
        }
        if !language.is_empty() {
            self.language = language;
        }
        self.commonsense = row["commonsense"] == true;
        self.commonsense_age = row["age_rating"].as_f64().map(|a| a.clamp(0.0, 99.0) as u8);
        self.certification = text(&row["certification"]);
        self.age = self.strictest_age();
    }

    /// A Common Sense age is a review for that exact age, so other countries'
    /// ratings do not count beside it. The Danish rating and MDBList's
    /// certification still do: they catch bad data, such as an adult series
    /// with a Common Sense age of 2 but a TV-MA certification.
    fn strictest_age(&self) -> Option<u8> {
        let certified = certification_age(&self.certification);
        match self.commonsense_age.filter(|_| self.commonsense) {
            Some(age) => [Some(age), self.danish_age, certified].into_iter().flatten().max(),
            None => [self.tmdb_age, certified].into_iter().flatten().max(),
        }
    }

    /// Chooses the name and poster for one profile.
    pub fn dress(&mut self, settings: &Settings) {
        self.name = if !self.nordic_name.is_empty() {
            self.nordic_name.clone()
        } else if settings.danish_titles && !self.danish_name.is_empty() {
            self.danish_name.clone()
        } else {
            self.english_name.clone()
        };
        let danish = !self.danish_poster.is_empty() && (settings.danish_posters == "all" || self.danish);
        let path = if danish { &self.danish_poster } else { &self.any_poster };
        self.poster = if path.is_empty() && self.imdb.starts_with("tmdb:") {
            String::new()
        } else if path.is_empty() {
            format!("https://images.metahub.space/poster/medium/{}/img", self.imdb)
        } else {
            format!("{IMAGE}/w500{path}")
        };
    }

    pub fn best_rating(&self) -> f64 {
        if self.imdb_rating > 0.0 { self.imdb_rating } else { self.rating }
    }

    pub fn best_votes(&self) -> u32 {
        if self.imdb_votes > 0 { self.imdb_votes } else { self.votes }
    }

    pub fn item(&self) -> Item {
        Item {
            tmdb_id: self.tmdb_id,
            id: self.imdb.clone(),
            r#type: if self.series { "series" } else { "movie" }.into(),
            name: self.name.clone(),
            poster: self.poster.clone(),
            background: if self.background.is_empty() { String::new() } else { format!("{IMAGE}/w1280{}", self.background) },
            logo: self.logo.clone(),
            wide: if self.wide.is_empty() { String::new() } else { format!("{IMAGE}/w780{}", self.wide) },
            runtime: Some(if self.series { self.episode_runtime } else { self.runtime }).filter(|minutes| *minutes > 0),
            cinema: false,
            release_info: self.year.to_string(),
            imdb_rating: Some((self.best_rating() * 10.0).round() / 10.0).filter(|r| *r > 0.0),
            genres: self.genres.iter().take(4).cloned().collect(),
            description: self.overview.chars().take(500).collect(),
            language: self.language.clone(),
            age: self.age,
        }
    }
}

fn danish_poster(d: &Value) -> String {
    best_picture(&d["images"]["posters"], "da")
}

/// A picture with a language has the title in it.
fn with_words(backdrops: &Value) -> String {
    let danish = best_picture(backdrops, "da");
    if danish.is_empty() { best_picture(backdrops, "en") } else { danish }
}

fn best_picture(pictures: &Value, language: &str) -> String {
    let score = |p: &Value| p["vote_average"].as_f64().unwrap_or(0.0) * 10.0 + p["vote_count"].as_f64().unwrap_or(0.0);
    let mut best: Option<&Value> = None;
    for picture in list(pictures).iter().filter(|p| p["iso_639_1"] == language && !text(&p["file_path"]).is_empty()) {
        if best.is_none_or(|b| score(picture) > score(b)) {
            best = Some(picture);
        }
    }
    best.map(|p| text(&p["file_path"])).unwrap_or_default()
}

/// A Danish rating decides alone; without one the strictest of the others
/// does, so one lenient country cannot let a title through.
const AGE_COUNTRIES: [&str; 6] = ["DK", "SE", "NO", "DE", "GB", "US"];

fn ages_by_country(kind: Kind, d: &Value) -> BTreeMap<String, u8> {
    let mut ages = BTreeMap::new();
    let mut add = |country: &str, rating: &str| {
        if let Some(age) = AGE_COUNTRIES.contains(&country).then(|| rating_age(country, rating)).flatten() {
            // Rated more than once (cinema, home release): the strictest counts.
            let known = ages.entry(country.to_string()).or_insert(age);
            *known = age.max(*known);
        }
    };
    if kind == Kind::Series {
        for entry in list(&d["content_ratings"]["results"]) {
            add(&text(&entry["iso_3166_1"]), &text(&entry["rating"]));
        }
    } else {
        for entry in list(&d["release_dates"]["results"]) {
            for release in list(&entry["release_dates"]) {
                add(&text(&entry["iso_3166_1"]), &text(&release["certification"]));
            }
        }
    }
    ages
}

/// The age to show on a title's page: the Danish rating, else the one of the
/// country most like Denmark.
pub fn age_rating(kind: Kind, d: &Value) -> Option<u8> {
    let ages = ages_by_country(kind, d);
    AGE_COUNTRIES.iter().find_map(|country| ages.get(*country).copied())
}

fn british(value: &str) -> Option<u8> {
    Some(match value {
        "U" | "UC" => 0,
        "PG" => 7,
        "12" | "12A" => 12,
        "15" => 15,
        "18" | "R18" => 18,
        _ => return None,
    })
}

fn american(value: &str) -> Option<u8> {
    Some(match value {
        "G" | "TV-Y" | "TV-G" => 0,
        "PG" | "TV-Y7" | "TV-Y7-FV" | "TV-PG" => 7,
        "PG-13" => 13,
        "TV-14" => 14,
        "R" | "TV-MA" => 17,
        "NC-17" => 18,
        _ => return None,
    })
}

/// Nordic and German ratings: "7", "Från 15 år", "ab 12", "A", "Btl".
fn age_in_words(value: &str) -> Option<u8> {
    if ["A", "BTL", "BARNTILLÅTEN", "ALLE"].contains(&value) {
        return Some(0);
    }
    let digits: String = value.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

pub fn rating_age(country: &str, value: &str) -> Option<u8> {
    let value = value.trim().to_uppercase();
    match (country, value.as_str()) {
        (_, "" | "NR") => None,
        ("GB", v) => british(v),
        ("US", v) => american(v),
        // "Forbudt for børn", the old Danish adult rating.
        ("DK", "F") => Some(18),
        (_, v) => age_in_words(v),
    }
}

/// MDBList does not say which country its certification is from.
pub fn certification_age(value: &str) -> Option<u8> {
    let value = value.trim().to_uppercase();
    american(&value).or_else(|| british(&value)).or_else(|| age_in_words(&value))
}

/// A real calendar day; TMDB also has "2020" and the odd impossible date.
pub fn day(value: &Value) -> Option<NaiveDate> {
    value.as_str()?.get(..10)?.parse().ok()
}

pub fn sort_name(title: &Title) -> String {
    norm(&title.name)
}
