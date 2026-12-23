//! The question to TMDB for one row: `/discover` with the row's own filters,
//! so most of what comes back also passes them.
use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde_json::Value;

use super::filter::norm;
use crate::{
    catalog::settings::{Filter, Library, Row},
    model::Kind,
};

const GENRES: &[(&str, u32)] = &[
    ("action", 28),
    ("adventure", 12),
    ("eventyr", 12),
    ("animation", 16),
    ("comedy", 35),
    ("komedie", 35),
    ("crime", 80),
    ("kriminalitet", 80),
    ("documentary", 99),
    ("dokumentar", 99),
    ("drama", 18),
    ("family", 10751),
    ("familie", 10751),
    ("fantasy", 14),
    ("history", 36),
    ("horror", 27),
    ("gyser", 27),
    ("music", 10402),
    ("mystery", 9648),
    ("mysterium", 9648),
    ("romance", 10749),
    ("romantik", 10749),
    ("science fiction", 878),
    ("sci-fi", 878),
    ("sci fi", 878),
    ("tv movie", 10770),
    ("thriller", 53),
    ("war", 10752),
    ("krig", 10752),
    ("western", 37),
    ("action & adventure", 10759),
    ("kids", 10762),
    ("børn", 10762),
    ("born", 10762),
    ("news", 10763),
    ("reality", 10764),
    ("sci-fi & fantasy", 10765),
    ("soap", 10766),
    ("talk", 10767),
    ("war & politics", 10768),
];
const COMPANIES: &[(&str, u32)] = &[
    ("marvel studios", 420),
    ("pixar", 3),
    ("walt disney pictures", 2),
    ("walt disney animation studios", 6125),
    ("walt disney productions", 3166),
    ("dreamworks pictures", 27),
    ("dreamworks animation", 521),
    ("a24", 41077),
    ("lucasfilm", 1),
    ("apple studios", 194232),
    ("apple original films", 194232),
    ("amazon mgm studios", 210099),
    ("amazon studios", 208227),
    ("illumination", 6704),
    ("studio ghibli", 10342),
    ("sony pictures animation", 2251),
    ("aardman", 297),
    ("blue sky studios", 9383),
    ("laika", 11537),
    ("warner bros. pictures", 174),
    ("neon", 90733),
    ("searchlight pictures", 127929),
    ("fox searchlight pictures", 43),
    ("blumhouse productions", 3172),
    ("netflix", 178464),
    ("nordisk film", 235),
    ("zentropa entertainments", 76),
];
const NETWORKS: &[(&str, u32)] = &[
    ("netflix", 213),
    ("hbo", 49),
    ("hbo max", 3186),
    ("max", 3186),
    ("disney+", 2739),
    ("apple tv", 2552),
    ("apple tv+", 2552),
    ("prime video", 1024),
    ("amazon", 1024),
    ("hulu", 453),
    ("paramount+", 4330),
    ("showtime", 67),
    ("fx", 88),
    ("fxx", 88),
    ("amc", 174),
    ("amc+", 174),
    ("bbc one", 4),
    ("bbc two", 332),
    ("bbc three", 3),
    ("abc", 2),
    ("nbc", 6),
    ("cbs", 16),
    ("fox", 19),
    ("dr", 391),
    ("danmarks radio (dr)", 391),
    ("dr1", 391),
    ("drtv", 6880),
    ("dr ultra", 2151),
    ("dr ramasjang", 3279),
    ("disney channel", 54),
    ("disney xd", 44),
    ("disney junior", 281),
    ("playhouse disney", 2991),
    ("nickelodeon", 13),
    ("cartoon network", 56),
    ("abc kids", 2854),
    ("tv 2", 125),
    ("tv2", 125),
    ("viaplay", 2869),
];
const KEYWORDS: &[(&str, u32)] = &[
    ("christmas", 207317),
    ("holiday", 207317),
    ("xmas", 207317),
    ("james bond", 306278),
    ("horror", 315058),
    ("superhero", 9715),
    ("princess", 7376),
    ("dinosaur", 12616),
    ("musical", 4344),
    ("dog", 15162),
    ("cat", 977),
    ("talking animal", 267848),
    ("dragon", 12554),
    ("pirate", 12988),
    ("magic", 2343),
    ("fairy tale", 3205),
    ("robot", 14544),
    ("space", 9882),
];
const STATUS: &[(&str, u32)] =
    &[("returning series", 0), ("planned", 1), ("in production", 2), ("ended", 3), ("canceled", 4), ("cancelled", 4), ("pilot", 5)];

/// Film series that a row names in `title_contains_any`.
const FILM_SERIES: &[(&str, u32)] = &[
    ("star wars", 10),
    ("james bond", 645),
    ("harry potter", 1241),
    ("mission: impossible", 87359),
    ("mission impossible", 87359),
    ("jurassic park", 328),
    ("fast & furious", 9485),
    ("fast and the furious", 9485),
];

pub type Query = BTreeMap<String, String>;

fn ids<'a>(table: &'a [(&str, u32)], names: &'a [String]) -> impl Iterator<Item = String> + 'a {
    names.iter().filter_map(|name| table.iter().find(|(known, _)| *known == norm(name)).map(|(_, id)| id.to_string()))
}

fn add(query: &mut Query, key: &str, ids: impl Iterator<Item = String>) {
    let mut all: Vec<String> = query.get(key).into_iter().flat_map(|v| v.split('|')).filter(|v| !v.is_empty()).map(Into::into).collect();
    let before = all.len();
    for id in ids {
        if !all.contains(&id) {
            all.push(id);
        }
    }
    if all.len() > before {
        query.insert(key.into(), all.join("|"));
    }
}

fn as_text(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), Into::into)
}

/// The first language every title of the library must have.
fn language(f: &Filter) -> Option<&str> {
    f.original_language_any.first().map(String::as_str).or_else(|| f.all.iter().find_map(language))
}

fn narrow(query: &mut Query, f: &Filter, kind: Kind) {
    let film = kind == Kind::Movie;
    let date = if film { "primary_release_date" } else { "first_air_date" };
    for child in f.all.iter().chain(&f.any) {
        narrow(query, child, kind);
    }
    add(query, "with_genres", ids(GENRES, &f.genres_any));
    add(query, "without_genres", ids(GENRES, &f.genres_none));
    add(query, "with_companies", ids(COMPANIES, &f.companies_any));
    add(query, "with_networks", ids(NETWORKS, &f.networks_any));
    add(query, "with_keywords", ids(KEYWORDS, &f.keywords_any));
    let mut set = |key: String, value: Option<String>| {
        if let Some(value) = value {
            query.insert(key, value);
        }
    };
    set(format!("{date}.gte"), f.year_min.map(|y| format!("{y}-01-01")));
    set(format!("{date}.lte"), f.year_max.map(|y| format!("{y}-12-31")));
    set(if film { "primary_release_year" } else { "first_air_date_year" }.into(), f.year.map(|y| y.to_string()));
    set("vote_average.gte".into(), f.rating_min.map(|r| r.to_string()));
    // The limit is in IMDb votes; TMDB has about a tenth of them.
    set("vote_count.gte".into(), f.votes_min.map(|v| (v / 10).max(30).to_string()));
    set("with_runtime.gte".into(), f.runtime_min.map(|r| r.to_string()));
    set("with_runtime.lte".into(), f.runtime_max.map(|r| r.to_string()));
    let status = ids(STATUS, &f.status_any).collect::<Vec<_>>().join("|");
    set("with_status".into(), Some(status).filter(|s| !film && !s.is_empty()));
}

fn order(sort: &str, kind: Kind) -> &'static str {
    let film = kind == Kind::Movie;
    match sort {
        "rating_desc" => "vote_average.desc",
        "most_voted" => "vote_count.desc",
        "year_desc" | "available_desc" if film => "primary_release_date.desc",
        "year_desc" | "available_desc" => "first_air_date.desc",
        "year_asc" if film => "primary_release_date.asc",
        "year_asc" => "first_air_date.asc",
        "title" if film => "original_title.asc",
        "title" => "name.asc",
        _ => "popularity.desc",
    }
}

/// `every` is the rule for the whole catalog.
pub fn query(every: &Filter, library: &Library, row: &Row, kind: Kind, today: NaiveDate) -> Query {
    let mut q = Query::new();
    let mut set = |key: &str, value: &str| q.insert(key.into(), value.into());
    set("include_adult", "false");
    set("language", "en-US");
    set(if kind == Kind::Movie { "primary_release_date.lte" } else { "first_air_date.lte" }, &today.to_string());
    set("vote_count.gte", "10");
    // These libraries ask for their subject, which their filter cannot say.
    let own_language = match library.id.as_str() {
        id if id.contains("danish") => Some("da"),
        id if id.contains("english") => Some("en"),
        "christmas-calendars" => Some("da"),
        _ => None,
    };
    if let Some(language) = language(&library.filter).or(own_language) {
        set("with_original_language", language);
    }
    match library.id.as_str() {
        "christmas-movies" => _ = set("with_keywords", "207317"),
        "kids-movies" => _ = set("with_genres", "10751|16"),
        _ => {}
    }
    q.extend(library.tmdb.iter().chain(&row.tmdb).map(|(key, value)| (key.clone(), as_text(value))));
    narrow(&mut q, every, kind);
    narrow(&mut q, &row.filter, kind);
    // What a row asks TMDB for itself wins over what its filters say.
    q.extend(row.tmdb.iter().map(|(key, value)| (key.clone(), as_text(value))));
    if row.tmdb.get("sort_by").map(as_text).is_none_or(|s| s.is_empty()) {
        q.insert("sort_by".into(), order(&row.sort, kind).into());
    }
    // An empty value clears a library parameter for one row.
    q.retain(|_, value| !value.is_empty());
    q
}

/// How many titles to look at to fill the row.
pub fn wanted(library: &Library, row: &Row) -> usize {
    let ask = [row.candidates, library.candidates].into_iter().find(|n| *n > 0);
    ask.unwrap_or_else(|| (row.limit * 3).clamp(60, 100)) as usize
}

/// Words and film series `/discover` cannot ask for.
pub fn searches(filters: [&Filter; 3]) -> (Vec<String>, Vec<u32>) {
    fn walk(f: &Filter, words: &mut Vec<String>, series: &mut Vec<u32>) {
        words.extend(f.title_contains_any.iter().map(|w| norm(w)));
        series.extend(f.collections_any.iter().filter_map(super::filter::number));
        for child in f.all.iter().chain(&f.any) {
            walk(child, words, series);
        }
    }
    let (mut words, mut series) = (Vec::new(), Vec::new());
    for filter in filters {
        walk(filter, &mut words, &mut series);
    }
    let mut seen = std::collections::HashSet::new();
    words.retain(|w| seen.insert(w.clone()));
    series.extend(ids(FILM_SERIES, &words).filter_map(|id| id.parse::<u32>().ok()));
    (words, series)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::catalog::settings::Settings;

    fn today() -> NaiveDate {
        "2026-12-09".parse().unwrap()
    }

    fn settings(file: &str) -> Settings {
        crate::catalog::settings::load(&std::path::Path::new("assets").join(file)).unwrap()
    }

    fn library(value: Value) -> Library {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_row_asks_for_its_filters() {
        let library = library(json!({"id": "x", "type": "movie", "tmdb": {"with_genres": "10751|16"}, "rows": [
            {"match": {"genres_any": ["Action", "Family"], "genres_none": ["Horror"], "year_min": 1990, "year_max": 1999,
                       "votes_min": 5000, "runtime_min": 60}, "sort": "rating_desc"},
            {"match": {"votes_min": 5000}, "tmdb": {"vote_count.gte": "2", "with_genres": "", "sort_by": "vote_count.desc"}, "sort": "title"},
            {"match": {"any": [{"companies_any": ["Pixar"]}, {"companies_any": ["Illumination"]}]}, "sort": "available_desc"},
        ]}));
        let ask = |row: usize| query(&Filter::default(), &library, &library.rows[row], Kind::Movie, today());
        let first = ask(0);
        for (key, value) in [
            ("with_genres", "10751|16|28"),
            ("without_genres", "27"),
            ("primary_release_date.gte", "1990-01-01"),
            ("primary_release_date.lte", "1999-12-31"),
            ("vote_count.gte", "500"),
            ("with_runtime.gte", "60"),
            ("sort_by", "vote_average.desc"),
            ("include_adult", "false"),
        ] {
            assert_eq!(first[key], value, "{key}");
        }
        let second = ask(1);
        assert_eq!((second["vote_count.gte"].as_str(), second["sort_by"].as_str()), ("2", "vote_count.desc"));
        assert!(!second.contains_key("with_genres"));
        let third = ask(2);
        assert_eq!(third["with_companies"], "3|6704");
        assert_eq!((third["sort_by"].as_str(), third["primary_release_date.lte"].as_str()), ("primary_release_date.desc", "2026-12-09"));
    }

    #[test]
    fn todays_libraries_ask_for_their_language_and_leave_talk_shows_out() {
        let main = settings("catalogs.json");
        let find = |id: &str| main.libraries.iter().find(|l| l.id == id).unwrap();
        for (id, language) in [("danish-movies", "da"), ("english-movies", "en"), ("christmas-calendars", "da")] {
            let library = find(id);
            let kind = if library.r#type == "series" { Kind::Series } else { Kind::Movie };
            assert_eq!(query(&Filter::default(), library, &library.rows[0], kind, today())["with_original_language"], language, "{id}");
        }
        let kids = settings("catalogs-kids.json");
        let library = kids.libraries.iter().find(|l| l.id == "kids-film").unwrap();
        assert_eq!(query(&kids.filter, library, &Row::default(), Kind::Movie, today())["without_genres"], "27");
        assert_eq!(order("most_voted", Kind::Movie), "vote_count.desc");
        assert_eq!(order("most_voted", Kind::Series), "vote_count.desc");
        assert_eq!(order("created_desc", Kind::Series), "popularity.desc");
    }

    #[test]
    fn how_many_and_what_to_search_for() {
        let library = library(json!({"id": "x", "candidates": 300, "match": {"any": [{"title_contains_any": ["Jul", "nisse"]}]}, "rows": [
            {"candidates": 660}, {}, {"match": {"title_contains_any": ["jul"], "collections_any": [10, "645"]}}
        ]}));
        assert_eq!([0, 1].map(|n| wanted(&library, &library.rows[n])), [660, 300]);
        let none = Library { candidates: 0, ..library.clone() };
        assert_eq!([5, 25, 600].map(|limit| wanted(&none, &Row { limit, ..Default::default() })), [60, 75, 100]);
        let found = searches([&Filter::default(), &library.filter, &library.rows[2].filter]);
        assert_eq!(found, (vec!["jul".to_string(), "nisse".into()], vec![10, 645]));
        let named = Filter { title_contains_any: vec!["Harry Potter".into()], ..Default::default() };
        assert_eq!(searches([&named, &named, &named]), (vec!["harry potter".to_string()], vec![1241]));
    }

    /// A word TMDB has no number for would silently widen the question.
    #[test]
    fn every_genre_in_todays_settings_is_known() {
        fn walk(f: &Filter) {
            for genre in f.genres_any.iter().chain(&f.genres_none).filter(|g| *g != "Children") {
                assert_eq!(ids(GENRES, std::slice::from_ref(genre)).count(), 1, "{genre}");
            }
            f.all.iter().chain(&f.any).chain(f.not.as_deref()).for_each(walk);
        }
        for file in ["catalogs.json", "catalogs-kids.json"] {
            for library in settings(file).libraries {
                walk(&library.filter);
                library.rows.iter().for_each(|row| walk(&row.filter));
            }
        }
    }
}
