use chrono::NaiveDate;

use super::*;
use crate::{catalog::data::Snapshot, meta::tvdb::Episode};

mod whole;

fn object(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn ids(meta: &Map<String, Value>) -> String {
    list(&meta["videos"]).iter().map(|v| word(&v["id"])).collect::<Vec<_>>().join(" ")
}

fn hindsgavl() -> Map<String, Value> {
    object(
        json!({"id": "tt30579835", "type": "series", "name": "Jul på Hindsgavl", "moviedb_id": 241016, "poster": "https://example.test/p.jpg",
        "videos": [{"id": "tt30579835:1:1", "season": 1, "episode": 1, "released": "2023-12-06T00:00:00.000Z"}]}),
    )
}

fn hindsgavl_tvdb() -> Value {
    json!([
        {"seasonNumber": 1, "number": 1, "name": "Andesteg til 100 gæster", "aired": "2023-12-06", "runtime": 39},
        {"seasonNumber": 1, "number": 2, "name": "Juletræet med sin pynt", "aired": "2023-12-13", "overview": "Der er travlhed på slottet.", "image": "https://tvdb.test/2.jpg", "runtime": 40},
        {"seasonNumber": 1, "number": 3, "name": "Den store aften", "aired": "2023-12-20", "runtime": 40},
        {"seasonNumber": 0, "number": 1, "name": "Special", "aired": "2024-01-01"},
        {"seasonNumber": 2, "number": 2, "name": "TBA", "aired": "2026-11-19", "overview": "TBA", "runtime": null},
        {"seasonNumber": 2, "number": 1, "name": "Når træet bliver tændt", "aired": "2026-11-12", "runtime": 39},
        {"seasonNumber": 2, "number": 3, "name": "TBA", "aired": null}])
}

/// The same list after `tvdb::episodes` has read it.
fn tvdb_list() -> Vec<Episode> {
    let text = |v: &Value| word(v).to_string();
    let small = |v: &Value| v.as_u64().unwrap_or(0) as u16;
    let read = |e: &Value| Episode {
        season: small(&e["seasonNumber"]),
        number: small(&e["number"]),
        name: text(&e["name"]),
        aired: text(&e["aired"]),
        overview: text(&e["overview"]),
        image: text(&e["image"]),
        runtime: small(&e["runtime"]).into(),
        ..Default::default()
    };
    list(&hindsgavl_tvdb()).iter().map(read).collect()
}

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, 14).unwrap()
}

#[test]
fn ids_that_get_a_page() {
    for (id, good) in [
        ("tt0133093", true),
        ("tmdb:603", true),
        ("tt12", false),
        ("tt30579835:1:1", false),
        ("not-an-id", false),
        ("tmdb:0", false),
        ("tmdb:+5", false),
        ("tmdb:5:1:1", false),
        ("../x", false),
    ] {
        assert_eq!(is_imdb(id) || tmdb_number(id).is_some(), good, "{id}");
    }
}

#[test]
fn tvdb_adds_the_episodes_imdb_lacks() {
    let mut meta = hindsgavl();
    assert_eq!(episodes::add_missing(&mut meta, "tt30579835", &tvdb_list(), today()), 4);
    assert_eq!(ids(&meta), "tt30579835:1:1 tt30579835:1:2 tt30579835:1:3 tt30579835:2:1 tt30579835:2:2", "no special, no undated episode");
    assert_eq!(
        meta["videos"][1],
        json!({"id": "tt30579835:1:2", "season": 1, "episode": 2, "number": 2, "name": "Juletræet med sin pynt", "title": "Juletræet med sin pynt",
            "overview": "Der er travlhed på slottet.", "description": "Der er travlhed på slottet.", "thumbnail": "https://tvdb.test/2.jpg",
            "released": "2023-12-13T00:00:00.000Z", "runtime": "40 min"})
    );
    let unnamed = &meta["videos"][4];
    assert_eq!((&unnamed["name"], unnamed.get("overview"), unnamed.get("runtime")), (&json!("Afsnit 2"), None, None));
    assert_eq!(episodes::seasons(&meta), [1, 2]);
}

#[test]
fn tvdb_never_fills_holes_or_renumbers() {
    type List<'a> = &'a [(i64, i64, &'a str)];
    let cases: [(&str, List, List, &str); 7] = [
        (
            "IMDb files by year, TVDB by number",
            &[(2019, 1, "2019-01-01"), (2019, 2, "2019-01-08"), (2020, 1, "2020-01-01")],
            &[(1, 1, "2019-01-01"), (1, 2, "2019-01-08"), (2, 1, "2020-01-01"), (3, 1, "2021-01-01")],
            "",
        ),
        (
            "a hole stays, an episode years away is left out",
            &[(1, 1, "2020-01-01"), (1, 3, "2020-01-15")],
            &[(1, 1, "2020-01-01"), (1, 2, "2020-01-08"), (1, 3, "2020-01-15"), (1, 4, "2020-01-22"), (1, 5, "2028-01-01")],
            "1:4",
        ),
        (
            "TVDB counts cartoon segments",
            &[(1, 1, "2023-01-01"), (1, 2, "2023-01-08"), (1, 3, "2023-01-15"), (1, 4, "2023-01-22")],
            &[
                (1, 1, "2023-01-01"),
                (1, 2, "2023-01-01"),
                (1, 3, "2023-01-08"),
                (1, 4, "2023-01-08"),
                (1, 5, "2023-01-15"),
                (1, 6, "2023-01-15"),
            ],
            "",
        ),
        (
            "a new season from before IMDb's last episode",
            &[(1, 1, "2020-01-01"), (1, 2, "2024-06-01")],
            &[(1, 1, "2020-01-01"), (1, 2, "2024-06-01"), (2, 1, "2021-01-01")],
            "",
        ),
        ("IMDb has no dates", &[(1, 1, "")], &[(1, 1, "2020-01-01"), (1, 2, "2020-01-08")], ""),
        ("days may differ a little", &[(1, 1, "2020-01-01")], &[(1, 1, "2020-01-03"), (1, 2, "2020-01-10")], "1:2"),
        ("nothing new", &[(1, 1, "2020-01-01")], &[(1, 1, "2020-01-01")], ""),
    ];
    for (why, ours, theirs, want) in cases {
        let videos: Vec<Value> = ours
            .iter()
            .map(|(s, e, day)| json!({"id": format!("tt1:{s}:{e}"), "season": *s as f64, "episode": e, "released": format!("{day}T00:00:00.000Z")}))
            .collect();
        let before = videos.len();
        let theirs: Vec<Episode> = theirs
            .iter()
            .map(|(s, e, day)| Episode { season: *s as u16, number: *e as u16, aired: day.to_string(), ..Default::default() })
            .collect();
        let mut meta = object(json!({ "videos": videos }));
        let added = episodes::add_missing(&mut meta, "tt1", &theirs, today());
        assert_eq!(list(&meta["videos"]).len(), before + added, "{why}");
        let new: Vec<&str> = list(&meta["videos"]).iter().filter(|v| v.get("name").is_some()).map(|v| &word(&v["id"])[4..]).collect();
        assert_eq!(new.join(" "), want, "{why}");
    }
}

#[test]
fn danish_names() {
    for (kind, detail, want) in [
        (Kind::Movie, json!({"title": "Frost", "original_title": "Frozen", "original_language": "en"}), "Frost"),
        (Kind::Movie, json!({"title": "The Hunt", "original_title": "Jagten", "original_language": "da"}), "Jagten"),
        (Kind::Series, json!({"name": "The Bridge", "original_name": "Bron", "original_language": "sv"}), "Bron"),
        (Kind::Movie, json!({"title": "Escape", "original_title": "Flukt", "original_language": "no"}), "Flukt"),
        (Kind::Series, json!({"name": "Squid Game", "original_name": "오징어 게임", "original_language": "ko"}), "Squid Game"),
        (Kind::Series, json!({"name": "Seaside Hotel", "original_name": null, "original_language": "da"}), "Seaside Hotel"),
    ] {
        assert_eq!(danish::name(kind, &detail), want);
    }
}

#[test]
fn danish_text_leaves_the_rest_of_the_page_alone() {
    let mut meta = object(json!({"id": "tt2294629", "type": "movie", "name": "Frozen", "description": "English plot.",
        "genres": ["Animation", "Adventure"], "imdbRating": "7.4", "cast": ["Kristen Bell"], "links": [{"name": "7.4", "category": "imdb"}],
        "trailers": [{"source": "x"}], "behaviorHints": {"defaultVideoId": "tt2294629"}, "poster": "https://own.test/p.jpg",
        "background": "https://images.metahub.space/background/medium/tt2294629/img"}));
    let mut want = meta.clone();
    danish::apply(
        &mut meta,
        Kind::Movie,
        &json!({"id": 109445, "title": "Frost", "overview": "Evig vinter.", "genres": [{"name": "Animation"}, {"name": "Eventyr"}],
            "poster_path": "/p.jpg", "backdrop_path": "/b.jpg", "images": {"logos": [
                {"file_path": "/en.png", "iso_639_1": "en", "vote_average": 9.0, "vote_count": 50},
                {"file_path": "/best.svg", "iso_639_1": "da", "vote_average": 9.0},
                {"file_path": "/da.png", "iso_639_1": "da", "vote_average": 5.0, "vote_count": 3}]}}),
    );
    want.extend(object(json!({"name": "Frost", "description": "Evig vinter.", "genres": ["Animation", "Eventyr"],
        "background": "https://image.tmdb.org/t/p/w1280/b.jpg", "logo": "https://image.tmdb.org/t/p/w500/da.png"})));
    assert_eq!(meta, want);
}

#[test]
fn english_is_the_reserve() {
    let mut meta = object(json!({"name": "Game of Thrones", "description": "English plot.", "genres": ["Adventure", "Drama", "Sitcom"]}));
    danish::apply(&mut meta, Kind::Series, &json!({"name": "", "overview": " ", "genres": [], "poster_path": null}));
    assert_eq!(meta, object(json!({"name": "Game of Thrones", "description": "English plot.", "genres": ["Eventyr", "Drama", "Sitcom"]})));
}

#[test]
fn danish_episodes_keep_real_names_and_own_pictures() {
    let mut meta = object(json!({"videos": [
        {"id": "a", "season": 1, "episode": 1, "name": "Summer 1928", "title": "Summer 1928", "overview": "English.", "thumbnail": "https://episodes.metahub.space/1.jpg"},
        {"id": "b", "season": 1, "episode": 2, "name": "The Guests Arrive", "overview": "English 2.", "thumbnail": "https://own.test/t.jpg"},
        {"id": "c", "season": 1, "episode": 3, "released": "2014-01-13T00:00:00.000Z"},
        {"id": "d", "season": 2, "episode": 1, "name": "Later"}]}));
    let answer = json!([
        {"name": "Sommeren 1928", "overview": "Gæsterne kommer.", "still_path": "/1.jpg"},
        {"name": "Afsnit 2", "overview": "Dansk 2.", "still_path": "/2.jpg"},
        {"name": "Afsnit 3", "overview": "", "still_path": null}]);
    let danish = list(&answer).iter().zip(1..).map(|(e, n)| ((1, n), e.clone())).collect();
    danish::apply_episodes(&mut meta, &danish);
    assert_eq!(
        meta["videos"],
        json!([
            {"id": "a", "season": 1, "episode": 1, "name": "Sommeren 1928", "title": "Sommeren 1928", "overview": "Gæsterne kommer.", "thumbnail": "https://image.tmdb.org/t/p/w780/1.jpg"},
            {"id": "b", "season": 1, "episode": 2, "name": "The Guests Arrive", "overview": "Dansk 2.", "thumbnail": "https://own.test/t.jpg"},
            {"id": "c", "season": 1, "episode": 3, "name": "Afsnit 3", "released": "2014-01-13T00:00:00.000Z"},
            {"id": "d", "season": 2, "episode": 1, "name": "Later"}])
    );
}

#[test]
fn tvdb_fills_what_imdb_lacks() {
    let mut meta = object(json!({"videos": [
        {"id": "a", "season": 1, "episode": 1, "name": "Episode 1", "released": "2026-01-01T00:00:00.000Z"},
        {"id": "b", "season": 1, "episode": 2, "name": "The Guests", "overview": "English.", "released": "2026-01-08T00:00:00.000Z", "runtime": "50 min"},
        {"id": "c", "season": 1, "episode": 3, "name": "Own", "released": "2026-01-15T00:00:00.000Z"}]}));
    let episode = |number, aired: &str, name: &str| Episode {
        season: 1,
        number,
        aired: aired.into(),
        name: name.into(),
        overview: "TVDB.".into(),
        image: "https://tvdb.test/1.jpg".into(),
        runtime: 40,
        ..Default::default()
    };
    let mut list = [episode(1, "2026-01-01", "Arrival"), episode(2, "2026-01-08", "Guests"), episode(3, "2026-01-15", "TBA")];
    (list[1].danish_name, list[1].danish_overview) = ("Gæsterne".into(), "Dansk.".into());
    list[2].overview = "TBA".into();
    assert_eq!(episodes::add_missing(&mut meta, "tt1", &list, today()), 0);
    assert_eq!(
        meta["videos"],
        json!([
            {"id": "a", "season": 1, "episode": 1, "name": "Arrival", "overview": "TVDB.", "released": "2026-01-01T00:00:00.000Z", "thumbnail": "https://tvdb.test/1.jpg", "runtime": "40 min"},
            {"id": "b", "season": 1, "episode": 2, "name": "Gæsterne", "overview": "Dansk.", "released": "2026-01-08T00:00:00.000Z", "thumbnail": "https://tvdb.test/1.jpg", "runtime": "50 min"},
            {"id": "c", "season": 1, "episode": 3, "name": "Own", "released": "2026-01-15T00:00:00.000Z", "thumbnail": "https://tvdb.test/1.jpg", "runtime": "40 min"}])
    );
}

#[test]
fn a_danish_name_beats_an_english_one() {
    let danish = Episode { season: 1, number: 1, danish_name: "Gæsterne".into(), ..Default::default() };
    let mut tmdb = [((1, 1), json!({"name": "The Guests", "overview": ""})), ((1, 2), json!({"name": "Later", "overview": ""}))].into();
    episodes::prefer_danish_names(&mut tmdb, std::slice::from_ref(&danish));
    assert_eq!((&tmdb[&(1, 1)]["name"], &tmdb[&(1, 2)]["name"]), (&Value::Null, &json!("Later")));
    let mut both = [((1, 1), json!({"name": "Gæster", "overview": "Dansk."}))].into();
    episodes::prefer_danish_names(&mut both, &[danish]);
    assert_eq!(both[&(1, 1)]["name"], "Gæster");
}

#[test]
fn an_episode_without_votes_has_no_rating() {
    for (own, average, votes, want) in [("0", 8.24, 9, Some("8.2")), ("0", 8.0, 1, None), ("7.5", 8.0, 9, Some("7.5"))] {
        let mut video = object(json!({"rating": own}));
        danish::numbers(&mut video, &json!({"vote_average": average, "vote_count": votes, "runtime": 45}));
        assert_eq!((video.get("rating").and_then(Value::as_str), &video["runtime"]), (want, &json!("45 min")));
    }
}

#[test]
fn faces_age_and_trailers() {
    let mut meta = object(json!({"country": "United States", "status": "Ended", "trailers": [{"source": "old"}]}));
    let video = |key: &str, kind: &str, language: &str| json!({"site": "YouTube", "type": kind, "key": key, "name": key, "iso_639_1": language, "official": true});
    let detail = json!({
        "origin_country": ["DK"], "original_language": "da", "status": "Returning Series", "episode_run_time": [],
        "last_episode_to_air": {"runtime": 44}, "created_by": [{"id": 3, "name": "Skaber"}],
        "content_ratings": {"results": [{"iso_3166_1": "US", "rating": "TV-MA"}, {"iso_3166_1": "SE", "rating": "Från 15 år"}]},
        "seasons": [{"season_number": 1, "poster_path": "/s1.jpg"}, {"season_number": 2, "poster_path": null}],
        "aggregate_credits": {"cast": [
            {"id": 1, "name": "Ida", "profile_path": "/i.jpg", "roles": [{"character": "Amanda (voice)"}]}, {"id": 2, "name": "Bo", "roles": []}, {"name": " "}]},
        "videos": {"results": [video("teaser", "Teaser", "da"), video("en", "Trailer", "en"), video("da", "Trailer", "da")]}});
    extras::add(&mut meta, Kind::Series, &detail);
    assert_eq!(
        meta["app_extras"],
        json!({"cast": [{"name": "Ida", "character": "Amanda (stemme)", "photo": "https://image.tmdb.org/t/p/w500/i.jpg", "tmdbId": 1}, {"name": "Bo", "tmdbId": 2}],
            "writers": [{"name": "Skaber", "tmdbId": 3}], "certificationLocal": "15+",
            "seasonPosterByNumber": {"1": "https://image.tmdb.org/t/p/w500/s1.jpg"}})
    );
    assert_eq!(
        (&meta["country"], &meta["language"], &meta["status"], &meta["runtime"]),
        (&json!("DK"), &json!("da"), &json!("Ended"), &json!("44 min"))
    );
    let trailers: Vec<&str> = list(&meta["trailers"]).iter().map(|t| word(&t["source"])).collect();
    assert_eq!(trailers, ["da", "en"]);

    // An empty answer leaves the page as it was; the card's words win.
    let mut plain = object(json!({"name": "Stolthed og fordom", "trailers": [{"source": "old"}]}));
    extras::add(&mut plain, Kind::Movie, &json!({}));
    extras::like_the_card(&mut plain, &Item { name: "Pride and Prejudice".into(), imdb_rating: Some(7.0), ..Default::default() });
    assert_eq!(plain, object(json!({"name": "Pride and Prejudice", "imdbRating": "7.0", "trailers": [{"source": "old"}]})));
    let mut page = json!({ "meta": plain });
    extras::without_trailers(&mut page);
    assert!(page["meta"].get("trailers").is_none());
}

#[test]
fn dates_tmdb_keeps_elsewhere() {
    use tmdb_only::title_date;
    for (kind, detail, want) in [
        (Kind::Movie, json!({"release_date": "2026-01-01", "release_dates": {"results": []}}), "2026-01-01"),
        (
            Kind::Movie,
            json!({"release_date": "", "release_dates": {"results": [
                {"release_dates": [{"release_date": "2027-01-02T00:00:00.000Z"}]}, {"release_dates": [{"release_date": "2026-11-25T00:00:00.000Z"}]}]}}),
            "2026-11-25",
        ),
        (
            Kind::Series,
            json!({"first_air_date": null, "seasons": [{"season_number": 0, "air_date": "2020-01-01"}, {"season_number": 1, "air_date": "2026-11-20"}]}),
            "2026-11-20",
        ),
        (Kind::Series, json!({"first_air_date": "", "seasons": [], "last_air_date": "2026-11-21"}), "2026-11-21"),
        (Kind::Series, json!({"seasons": []}), ""),
    ] {
        assert_eq!(title_date(kind, &detail), want);
    }
}

#[test]
fn a_page_from_tmdb_alone() {
    let film = json!({"title": "Da Susan blev Narkosmugler", "overview": "", "poster_path": null, "runtime": 58, "genres": [{"name": "Dokumentar"}],
        "images": {"posters": [{"file_path": "/p.jpg"}], "backdrops": []}});
    let page = tmdb_only::build(Kind::Movie, "tmdb:1844141", 1844141, &film, &json!({"overview": "English."}), "2026-11-25", &[]).unwrap();
    assert_eq!(
        page,
        object(json!({"name": "Da Susan blev Narkosmugler", "moviedb_id": 1844141, "description": "English.", "releaseInfo": "2026",
            "released": "2026-11-25T00:00:00.000Z", "poster": "https://image.tmdb.org/t/p/w780/p.jpg", "runtime": "58 min", "genres": ["Dokumentar"]}))
    );
    let seasons = [
        (
            2,
            json!({"episodes": [{"episode_number": 1, "name": "Et", "air_date": "2020-02-01", "overview": "Dansk.", "still_path": "/s.jpg"}]}),
        ),
        (
            1,
            json!({"episodes": [{"episode_number": 3, "name": "Tre"}, {"episode_number": 1, "name": ""}, {"episode_number": 0, "name": "?"}]}),
        ),
        (0, json!({"episodes": [{"episode_number": 1, "name": "Special"}]})),
    ];
    let page = tmdb_only::build(Kind::Series, "tt0000007", 7, &json!({"name": "Serie"}), &Value::Null, "", &seasons).unwrap();
    assert_eq!(ids(&page), "tt0000007:0:1 tt0000007:1:1 tt0000007:1:3 tt0000007:2:1");
    assert_eq!(page["videos"][1], json!({"id": "tt0000007:1:1", "season": 1, "episode": 1, "name": "Afsnit 1"}));
    assert_eq!(
        page["videos"][3],
        json!({"id": "tt0000007:2:1", "season": 2, "episode": 1, "name": "Et", "overview": "Dansk.", "released": "2020-02-01T00:00:00.000Z",
            "thumbnail": "https://image.tmdb.org/t/p/w780/s.jpg"})
    );
    assert!(page.get("description").is_none() && page.get("releaseInfo").is_none());
    assert!(tmdb_only::build(Kind::Movie, "tmdb:1", 1, &json!({"title": " "}), &Value::Null, "", &[]).is_none());
}

#[test]
fn what_a_person_types() {
    for (typed, imdb, year) in [
        ("TT0133093", Some("tt0133093"), None),
        ("https://www.imdb.com/title/tt53055487", Some("tt53055487"), None),
        ("https:/www.imdb.com/title/tt53055487/", Some("tt53055487"), None),
        ("m.imdb.com/title/tt53055487?ref_=x", Some("tt53055487"), None),
        ("https://evil.test/title/tt53055487", None, None),
        ("tt12", None, None),
        ("Chat 2026", None, Some(("Chat", "2026"))),
        ("Chat (2026)", None, Some(("Chat", "2026"))),
        ("Blade Runner 2049", None, Some(("Blade Runner", "2049"))),
        ("2001", None, None),
        ("2001 rumrejsen", None, None),
        ("Badehotellet", None, None),
    ] {
        assert_eq!(find::imdb_in(typed).as_deref(), imdb, "{typed}");
        assert_eq!(find::split_year(typed), year, "{typed}");
    }
}

fn susan() -> Value {
    json!([
        {"id": 1844141, "media_type": "movie", "title": "Da Susan blev Narkosmugler", "overview": "68-årige Susan", "release_date": "2026-11-25", "poster_path": "/p.jpg", "backdrop_path": "/b.jpg"},
        {"id": 0, "media_type": "movie", "title": "broken"},
        {"id": 7, "media_type": "person", "name": "Susan Someone"},
        {"id": 99, "media_type": "tv", "name": "Susan Serie", "first_air_date": ""},
        {"id": 10, "media_type": "movie", "title": "Susan Film"},
        {"id": 1844141, "media_type": "movie", "title": "Da Susan blev Narkosmugler"}])
}

#[test]
fn search_cards() {
    let films = find::hits(Kind::Movie, &susan(), None);
    assert_eq!(
        films,
        [
            json!({"id": "tmdb:1844141", "type": "movie", "name": "Da Susan blev Narkosmugler", "description": "68-årige Susan", "moviedb_id": 1844141,
                "releaseInfo": "2026", "poster": "https://image.tmdb.org/t/p/w500/p.jpg", "background": "https://image.tmdb.org/t/p/w1280/b.jpg"}),
            json!({"id": "tmdb:10", "type": "movie", "name": "Susan Film", "moviedb_id": 10}),
        ]
    );
    assert_eq!(
        find::hits(Kind::Series, &susan(), None),
        [json!({"id": "tmdb:99", "type": "series", "name": "Susan Serie", "moviedb_id": 99})]
    );
    let matrix = find::hits(Kind::Movie, &json!([{"id": 603, "title": "The Matrix"}]), Some("tt0133093"));
    assert_eq!(matrix[0]["id"], "tt0133093");
    assert_eq!(
        find::from_cinemeta(Kind::Movie, "tt53055487", &json!({"name": "Chat", "releaseInfo": "2026–", "imdbRating": "8.0"})),
        Some(json!({"id": "tt53055487", "type": "movie", "name": "Chat", "releaseInfo": "2026", "imdbRating": "8.0",
            "poster": "https://images.metahub.space/poster/medium/tt53055487/img"}))
    );
    assert_eq!(find::from_cinemeta(Kind::Movie, "tt53055487", &json!({"name": " "})), None);
}

#[test]
fn children_find_only_their_own_titles() {
    let item = |id: &str, tmdb_id, kind: &str| Item { id: id.into(), tmdb_id, r#type: kind.into(), ..Default::default() };
    let rows = vec![item("tt0000010", 10, "movie"), item("tt0000099", 99, "movie"), item("tt1844141", 1844141, "movie")];
    let catalog = Snapshot { catalogs: [("børn".to_string(), rows)].into(), ..Default::default() };
    // The teen film is in the shared file, but this child may not open it.
    let may_open = |id: &str| ["tt0000010", "tmdb:10", "tt0000099"].contains(&id);
    let films = find::for_children(find::hits(Kind::Movie, &susan(), None), Kind::Movie, &catalog, may_open);
    assert_eq!(films, [json!({"id": "tt0000010", "type": "movie", "name": "Susan Film", "moviedb_id": 10})]);
    // Film 99 and series 99 are two titles.
    assert!(find::for_children(find::hits(Kind::Series, &susan(), None), Kind::Series, &catalog, may_open).is_empty());
}
