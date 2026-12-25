//! What a title is, and which rows it may be in.
use std::collections::HashSet;

use serde_json::{Value, json};

use super::{
    filter::matches,
    rows::{self, Rows},
    title::{Title, certification_age, rating_age},
};
use crate::{
    catalog::{
        data::Item,
        settings::{Filter, Row, Settings},
    },
    model::Kind,
};

fn filter(value: Value) -> Filter {
    serde_json::from_value(value).unwrap()
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn settings(file: &str) -> Settings {
    crate::catalog::settings::load(&std::path::Path::new("assets").join(file)).unwrap()
}

#[test]
fn age_of_a_rating() {
    for (country, value, want) in [
        ("DK", "7", Some(7)),
        ("DK", "A", Some(0)),
        ("DK", "F", Some(18)),
        ("DK", "", None),
        ("DK", "NR", None),
        ("SE", "Btl", Some(0)),
        ("SE", "Från 15 år", Some(15)),
        ("DE", "ab 12", Some(12)),
        ("NO", "alle", Some(0)),
        ("GB", "12A", Some(12)),
        ("GB", "?", None),
        ("US", "TV-MA", Some(17)),
        ("US", "PG-13", Some(13)),
        ("US", "13", None),
    ] {
        assert_eq!(rating_age(country, value), want, "{country} {value}");
    }
    for (value, want) in [("TV-Y7", Some(7)), ("R18", Some(18)), ("12", Some(12)), ("btl", Some(0)), ("", None), ("unrated", None)] {
        assert_eq!(certification_age(value), want, "{value}");
    }
}

fn film(ratings: &[(&str, &[&str])]) -> Title {
    let results: Vec<Value> = ratings
        .iter()
        .map(|(c, all)| json!({"iso_3166_1": c, "release_dates": all.iter().map(|r| json!({"certification": r})).collect::<Vec<_>>()}))
        .collect();
    let details = json!({"imdb_id": "tt1", "title": "Frost", "release_date": "2013-11-19", "release_dates": {"results": results}});
    Title::read(Kind::Movie, 1, &details).unwrap()
}

#[test]
fn the_danish_rating_decides_and_else_the_strictest() {
    for (ratings, want) in [
        (&[("DK", &["7", "11"][..]), ("US", &["R"])][..], Some(11)),
        (&[("SE", &["7"]), ("US", &["PG-13"])], Some(13)),
        (&[("FR", &["16"])], None),
        (&[("DK", &[""]), ("DE", &["6"])], Some(6)),
        (&[], None),
    ] {
        assert_eq!(film(ratings).age, want, "{ratings:?}");
    }
    let series = json!({"external_ids": {"imdb_id": "tt2"}, "name": "X", "first_air_date": "2020-01-01",
        "content_ratings": {"results": [{"iso_3166_1": "US", "rating": "TV-14"}, {"iso_3166_1": "DE", "rating": "6"}]}});
    assert_eq!(Title::read(Kind::Series, 2, &series).unwrap().age, Some(14));
}

#[test]
fn common_sense_replaces_foreign_ratings_but_not_the_danish() {
    for (ratings, mdblist, want) in [
        // Common Sense says 6, Sweden said 11.
        (&[("SE", &["11"][..])][..], json!({"commonsense": true, "age_rating": 6}), Some(6)),
        (&[("DK", &["11"])], json!({"commonsense": true, "age_rating": 6}), Some(11)),
        (&[], json!({"commonsense": true, "age_rating": 2, "certification": "TV-MA"}), Some(17)),
        // The age field is not from Common Sense, so it says nothing.
        (&[("DK", &["7"])], json!({"commonsense": false, "age_rating": 2}), Some(7)),
        (&[("DK", &["7"])], json!({"certification": "PG-13"}), Some(13)),
        (&[], json!({"age_rating": 5}), None),
    ] {
        let mut title = film(ratings);
        title.enrich(&mdblist);
        assert_eq!(title.age, want, "{ratings:?} {mdblist}");
    }
}

#[test]
fn unrated_titles_only_pass_when_trusted() {
    let rule = filter(json!({"max_age": 7, "unrated_genres_ok": ["Kids"], "unrated_networks_not_ok": ["DR Ultra"]}));
    let teen = filter(json!({"max_age": 14, "unrated_networks_ok": ["DR Ultra"]}));
    let title = |age: Option<u8>, genre: &str, network: &str, curated: bool| Title {
        age,
        genres: strings(&[genre]),
        networks: strings(&[network]),
        curated,
        ..Default::default()
    };
    for (t, small, older) in [
        (title(Some(7), "Drama", "", false), true, true),
        (title(Some(8), "Kids", "", true), false, true),
        (title(None, "Kids", "DR Ramasjang", false), true, false),
        (title(None, "Kids", "DR Ultra", false), false, true),
        (title(None, "Family", "", false), false, false),
        (title(None, "Drama", "", true), true, true),
        (title(Some(15), "Kids", "DR Ultra", false), false, false),
    ] {
        assert_eq!((matches(&rule, &t), matches(&teen, &t)), (small, older), "{t:?}");
    }
    let rated = filter(json!({"min_age": 8}));
    assert_eq!([None, Some(7), Some(8)].map(|age| matches(&rated, &title(age, "", "", true))), [false, false, true]);
}

#[test]
fn every_rule_of_a_filter() {
    let full = Title {
        tmdb_id: 603,
        name: "Matrix  Jul".into(),
        year: 1999,
        genres: strings(&["Action", "Science Fiction"]),
        countries: strings(&["us"]),
        language: "en".into(),
        companies: strings(&["Warner Bros. Pictures"]),
        networks: strings(&["DR1"]),
        collection: 2344,
        keywords: strings(&["dystopia"]),
        status: "Released".into(),
        runtime: 136,
        rating: 6.0,
        votes: 400,
        imdb_rating: 8.7,
        imdb_votes: 2_000_000,
        ..Default::default()
    };
    for (rule, known, unknown) in [
        (json!({}), true, true),
        (json!({"year": 1999}), true, false),
        (json!({"year_min": 2000}), false, false),
        (json!({"year_max": 1999}), true, false),
        (json!({"countries_any": ["USA"]}), true, false),
        (json!({"original_language_any": [" EN "]}), true, false),
        (json!({"genres_any": ["science fiction", "Drama"]}), true, false),
        (json!({"genres_none": ["Action"]}), false, true),
        (json!({"keywords_any": ["dys"]}), false, false),
        (json!({"companies_any": ["warner bros."]}), true, false),
        (json!({"networks_any": ["DR"]}), true, false),
        (json!({"collections_any": [10, "2344"]}), true, false),
        (json!({"tmdb_ids_any": [603]}), true, false),
        (json!({"status_any": ["ended"]}), false, false),
        // IMDb's numbers count when they are known.
        (json!({"rating_min": 8.0, "votes_min": 5000}), true, false),
        (json!({"runtime_min": 137}), false, false),
        (json!({"runtime_max": 136}), true, false),
        (json!({"title_contains_any": ["matrix jul"]}), true, false),
        (json!({"title_not_contains_any": ["jul"]}), false, true),
        (json!({"commonsense": false}), true, true),
        (json!({"commonsense": true}), false, false),
        (json!({"any": [{"year": 1}, {"year": 1999}]}), true, false),
        (json!({"all": [{"year": 1999}, {"year": 1}]}), false, false),
        (json!({"not": {"genres_any": ["Action"]}}), false, true),
    ] {
        let f = filter(rule.clone());
        assert_eq!((matches(&f, &full), matches(&f, &Title::default())), (known, unknown), "{rule}");
    }
}

#[test]
fn english_series_have_no_talk_news_or_soap() {
    let main = settings("catalogs.json");
    let library = main.libraries.iter().find(|l| l.id == "english-series").unwrap();
    for (genres, want) in
        [(["Drama", "Sci-Fi & Fantasy"], true), (["Comedy", "Talk"], false), (["Comedy", "News"], false), (["Drama", "Soap"], false)]
    {
        let title = Title { language: "en".into(), countries: strings(&["us"]), genres: strings(&genres), ..Default::default() };
        assert_eq!(matches(&library.filter, &title), want, "{genres:?}");
    }
}

#[test]
fn names_and_posters_in_danish() {
    let details = |language: &str, original: &str| {
        json!({"imdb_id": "tt1", "title": "English", "original_title": original, "original_language": language,
            "poster_path": "/en.jpg", "overview": "English text",
            "images": {"posters": [{"iso_639_1": "da", "file_path": "/low.jpg", "vote_average": 1.0, "vote_count": 1},
                {"iso_639_1": "da", "file_path": "/best.jpg", "vote_average": 5.0, "vote_count": 3}, {"iso_639_1": "en", "file_path": "/x.jpg", "vote_average": 9}]},
            "translations": {"translations": [{"iso_639_1": "da", "iso_3166_1": "DK", "data": {"title": "Dansk", "overview": "Dansk tekst"}}]}})
    };
    let main = Settings::default();
    let kids = Settings { danish_titles: true, danish_posters: "all".into(), ..Default::default() };
    for (language, original, settings, name, poster) in [
        ("da", "Badehotellet", &main, "Badehotellet", "/best.jpg"),
        ("sv", "Bron", &kids, "Bron", "/best.jpg"),
        ("en", "English", &main, "English", "/en.jpg"),
        ("en", "English", &kids, "Dansk", "/best.jpg"),
        ("ja", "日本", &main, "English", "/en.jpg"),
    ] {
        let mut title = Title::read(Kind::Movie, 77, &details(language, original)).unwrap();
        title.dress(settings);
        let item = title.item();
        assert_eq!((item.name.as_str(), item.description.as_str()), (name, "Dansk tekst"));
        assert_eq!(item.poster, format!("https://image.tmdb.org/t/p/w500{poster}"));
        // The child rule needs both, also when the answer leaves them out.
        assert_eq!((item.tmdb_id, item.r#type.as_str()), (77, "movie"));
    }
    assert!(Title::read(Kind::Movie, 1, &json!({"title": "No IMDb id"})).is_none());
}

fn item(id: &str, language: &str, genre: &str, kind: &str, rating: f64) -> Item {
    Item {
        id: id.into(),
        name: id.into(),
        language: language.into(),
        genres: strings(&[genre]),
        r#type: kind.into(),
        imdb_rating: Some(rating),
        ..Default::default()
    }
}

fn ids(rows: &Rows, row: &str) -> Vec<String> {
    rows.get(row).into_iter().flatten().map(|i| i.id.clone()).collect()
}

#[test]
fn a_genre_row_takes_what_other_rows_found() {
    let mut rows: Rows = [
        ("english-movies-action".to_string(), vec![item("seed", "en", "Action", "movie", 5.0)]),
        (
            "other".into(),
            vec![
                item("extra", "en", "Action", "movie", 9.0),
                item("extra", "en", "Action", "movie", 9.0),
                item("danish", "da", "Action", "movie", 7.0),
                item("french", "fr", "Action", "movie", 7.0),
                item("silent", "", "Action", "movie", 7.0),
                item("romance", "en", "Romance", "movie", 7.0),
                item("series", "en", "Action & Adventure", "series", 7.0),
            ],
        ),
    ]
    .into();
    rows::extend(&settings("catalogs.json"), &mut rows, &HashSet::from(["seed".to_string()]));
    assert_eq!(ids(&rows, "english-movies-action"), ["extra", "seed"], "the one in the cinemas is last");
    assert_eq!(ids(&rows, "english-series-action-og-eventyr"), ["series"]);
    assert_eq!(rows["other"].len(), 7);
}

#[test]
fn a_union_row_holds_its_siblings() {
    let settings: Settings = serde_json::from_value(json!({"libraries": [{"id": "f", "type": "movie", "rows": [
        {"id": "a"}, {"id": "b"}, {"id": "off", "enabled": false, "union": true},
        {"id": "all", "union": true, "limit": 3}, {"id": "own", "union": true, "candidates": 20}
    ]}]}))
    .unwrap();
    let one = |id: &str| item(id, "en", "Drama", "movie", 1.0);
    let mut rows: Rows = [("a", vec![one("d"), one("B")]), ("b", vec![one("B"), one("a"), one("c")]), ("own", vec![one("0")])]
        .into_iter()
        .map(|(id, items)| (id.to_string(), items))
        .collect();
    rows::unions(&settings, &mut rows);
    assert_eq!(ids(&rows, "all"), ["a", "B", "c"]);
    assert_eq!(ids(&rows, "own"), ["0", "a", "B", "c", "d"]);
    assert!(!rows.contains_key("off"));
}

#[test]
fn a_row_without_an_id_gets_the_one_the_addon_uses() {
    let mut settings: Settings = serde_json::from_value(json!({"libraries": [{"id": "film", "rows": [
        {"name": "Uden id"}, {"name": " Søde & sjove! ", "id": " "}, {"name": "Fast", "id": " film-fast "}]}]}))
    .unwrap();
    rows::fill_ids(&mut settings);
    let got: Vec<&str> = settings.libraries[0].rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(got, ["film-uden-id", "film-s-de-sjove", "film-fast"]);
}

#[test]
fn a_catalog_that_lost_much_is_refused() {
    let rows = |sizes: &[(&str, usize)]| -> Rows {
        let row = |id: &str, n: usize| (0..n).map(|i| item(&format!("tt{id}{i}"), "", "", "", 0.0)).collect();
        sizes.iter().map(|(id, n)| (id.to_string(), row(id, *n))).collect()
    };
    let old = rows(&[("a", 30), ("b", 30), ("c", 30)]);
    for (new, want) in [
        (rows(&[("a", 30), ("b", 30), ("c", 30)]), false),
        (rows(&[("a", 40), ("b", 30), ("c", 30)]), false),
        (rows(&[("a", 30), ("b", 30), ("c", 13)]), false),
        (rows(&[("a", 30), ("b", 30)]), true),
        (rows(&[("a", 15), ("b", 15), ("c", 15)]), true),
    ] {
        assert_eq!(rows::lost_too_much(&old, &new), want);
    }
    assert_eq!(rows::shrunk(&old, &rows(&[("a", 7), ("b", 8)])), [("a".to_string(), 30, 7), ("c".to_string(), 30, 0)]);
    assert!(!rows::lost_too_much(&Rows::new(), &old));
}

#[test]
fn sorting_a_row() {
    let title = |name: &str, year: i32, popularity: f64, votes: u32, rating: f64| Title {
        imdb: name.into(),
        english_name: name.into(),
        year,
        popularity,
        imdb_votes: votes,
        imdb_rating: rating,
        ..Default::default()
    };
    let titles = [title("hype", 2026, 900.0, 500, 6.0), title("Classic", 1994, 40.0, 1_500_000, 9.3), title("B", 2000, 50.0, 10, 9.3)];
    let settings = Settings::default();
    let library = Default::default();
    let today = "2026-12-09".parse().unwrap();
    let available = super::Availability::load(std::path::Path::new("/nowhere"), today);
    for (sort, want) in [
        ("most_voted", ["Classic", "hype", "B"]),
        ("rating_desc", ["Classic", "B", "hype"]),
        ("votes_desc", ["hype", "B", "Classic"]),
        ("created_desc", ["hype", "B", "Classic"]),
        ("year_asc", ["Classic", "B", "hype"]),
        ("year_desc", ["hype", "B", "Classic"]),
        ("title", ["B", "Classic", "hype"]),
        ("list", ["hype", "Classic", "B"]),
    ] {
        let row = Row { sort: sort.into(), ..Default::default() };
        let got = rows::select(&settings, &library, &row, titles.iter().cloned(), &available, today);
        assert_eq!(got.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), want, "{sort}");
    }
    let row = Row { limit: 2, ..Default::default() };
    assert_eq!(rows::select(&settings, &library, &row, titles.iter().cloned(), &available, today).len(), 2);
}

#[test]
fn a_title_is_among_the_first_of_one_front_page_row_only() {
    let settings: Settings = serde_json::from_value(json!({ "front_page": ["new", "jul", "a", "b", "short"], "libraries": [
        { "id": "l", "type": "movie", "rows": [{ "id": "new", "sort": "available_desc" }, { "id": "jul", "home_months": [12] }, { "id": "a" }, { "id": "b" }, { "id": "short" }] }] }))
    .unwrap();
    let films = |ids: std::ops::Range<usize>| ids.map(|n| item(&n.to_string(), "en", "Drama", "movie", 5.0)).collect::<Vec<_>>();
    let ids = |rows: &rows::Rows, id: &str| rows[id].iter().map(|i| i.id.parse::<usize>().unwrap()).collect::<Vec<_>>();
    let before = rows::Rows::from(
        [("new", 0..20), ("jul", 12..36), ("a", 0..40), ("b", 0..60), ("short", 0..15)].map(|(id, r)| (id.to_string(), films(r))),
    );
    let mut all = before.clone();
    rows::vary(&settings, &mut all, &HashSet::new(), 3);
    assert_eq!(ids(&all, "new"), (0..20).collect::<Vec<_>>());
    assert_eq!(ids(&all, "a"), (12..24).chain(0..12).chain(24..40).collect::<Vec<_>>());
    assert_eq!(ids(&all, "b"), (24..36).chain(0..24).chain(36..60).collect::<Vec<_>>());
    assert_eq!(ids(&all, "short"), (0..15).collect::<Vec<_>>(), "too few others");
    let mut all = before.clone();
    rows::vary(&settings, &mut all, &HashSet::new(), 12);
    assert_eq!(ids(&all, "a")[..12], (24..36).collect::<Vec<_>>(), "after the Christmas row");
    let mut all = before;
    rows::vary(&settings, &mut all, &(12..20).map(|n| n.to_string()).collect(), 3);
    assert_eq!(ids(&all, "a")[..12], (20..32).collect::<Vec<_>>(), "none from the cinemas");
}
