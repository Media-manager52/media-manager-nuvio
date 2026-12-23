use chrono::NaiveDate;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

use super::*;
use crate::{catalog::data::Snapshot, meta::tvdb::Episode};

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

/// One server plays TMDB, TVDB and Cinemeta. What it does not know is a 404.
async fn world(answers: &[(&str, u16, Value)]) -> (MockServer, App, tempfile::TempDir) {
    let server = MockServer::start().await;
    for (path, status, answer) in answers {
        let answer = ResponseTemplate::new(*status).set_body_json(answer);
        Mock::given(matchers::path(*path)).respond_with(answer).mount(&server).await;
    }
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |config, hosts| {
        (config.keys.tmdb, config.keys.tvdb) = ("key".into(), "key".into());
        (hosts.tmdb, hosts.tvdb, hosts.cinemeta) = (server.uri(), server.uri(), server.uri());
    });
    (server, app, folder)
}

fn hindsgavl_world() -> Vec<(&'static str, u16, Value)> {
    vec![
        ("/login", 200, json!({"data": {"token": "t"}})),
        ("/meta/series/tt30579835.json", 200, json!({ "meta": hindsgavl() })),
        ("/find/tt30579835", 200, json!({"tv_results": [{"id": 241016}]})),
        (
            "/tv/241016",
            200,
            json!({"id": 241016, "name": "Jul på Hindsgavl", "overview": "Slottet pyntes.", "external_ids": {"imdb_id": "tt30579835"}}),
        ),
        ("/tv/241016/season/1", 200, json!({"episodes": [{"episode_number": 1, "name": "Andesteg", "overview": "Mange gæster."}]})),
        ("/search/remoteid/tt30579835", 200, json!({"data": [{"movie": {"id": 1}}, {"series": {"id": 443062}}]})),
        ("/series/443062/episodes/official", 200, json!({"data": {"episodes": hindsgavl_tvdb()}, "links": {"next": null}})),
    ]
}

#[tokio::test]
async fn a_whole_series_page() {
    let (server, app, _folder) = world(&hindsgavl_world()).await;
    let item = Item { tmdb_id: 241016, ..Default::default() };
    let answer = title_page(&app, Kind::Series, "tt30579835", Some(&item)).await.unwrap().unwrap();
    let meta = object(answer["meta"].clone());
    assert_eq!((&meta["id"], &meta["type"], &meta["description"]), (&json!("tt30579835"), &json!("series"), &json!("Slottet pyntes.")));
    assert!(ids(&meta).starts_with("tt30579835:1:1 tt30579835:1:2 tt30579835:1:3"), "{}", ids(&meta));
    assert_eq!(meta["videos"][0]["name"], "Andesteg");
    let asked = server.received_requests().await.unwrap();
    assert!(!asked.iter().any(|r| r.url.path().starts_with("/find/")), "the catalog knew the TMDB id");

    // A wrong number in the catalog never gives another show's text.
    let wrong = Item { tmdb_id: 5, ..Default::default() };
    let answer = title_page(&app, Kind::Series, "tt30579835", Some(&wrong)).await.unwrap().unwrap();
    assert_eq!(answer["meta"]["description"], "Slottet pyntes.");
}

#[tokio::test]
async fn a_page_without_tmdb_or_tvdb_is_still_a_page() {
    let mut answers = hindsgavl_world();
    for (path, status, _) in &mut answers {
        if !path.starts_with("/meta/") {
            *status = 500;
        }
    }
    let (_server, app, _folder) = world(&answers).await;
    let answer = title_page(&app, Kind::Series, "tt30579835", None).await.unwrap().unwrap();
    assert_eq!(ids(&object(answer["meta"].clone())), "tt30579835:1:1");
}

/// 404 lets the app forget the title; a service that is down must not.
#[tokio::test]
async fn down_is_not_unknown() {
    #[derive(Debug, PartialEq)]
    enum Want {
        Page,
        Unknown,
        Down,
    }
    let film = "tt0000001";
    let (none, found) = (json!({"movie_results": []}), json!({"movie_results": [{"id": 1}]}));
    let item = Item { name: "Film".into(), ..Default::default() };
    for (why, id, cinemeta, find, detail, item, want) in [
        ("nobody knows it", film, 404, (200, &none), 404, None, Want::Unknown),
        ("two films behind one id", film, 404, (200, &json!({"movie_results": [{"id": 1}, {"id": 2}]})), 200, None, Want::Unknown),
        ("only TMDB answered", film, 500, (200, &none), 404, None, Want::Down),
        ("only Cinemeta answered", film, 404, (500, &none), 404, None, Want::Down),
        ("TMDB found it and then fell", film, 404, (200, &found), 500, None, Want::Down),
        ("TMDB stands in", film, 500, (200, &found), 200, None, Want::Page),
        ("all down, but in the catalog", film, 500, (500, &none), 500, Some(&item), Want::Page),
        ("a TMDB title that is gone", "tmdb:1", 404, (404, &none), 404, None, Want::Unknown),
        ("a TMDB title while TMDB is down", "tmdb:1", 404, (404, &none), 503, None, Want::Down),
    ] {
        let (_server, app, _folder) = world(&[
            ("/meta/movie/tt0000001.json", cinemeta, json!({"meta": {"name": "Film"}})),
            ("/find/tt0000001", find.0, find.1.clone()),
            ("/movie/1", detail, json!({"title": "Film", "overview": "Dansk.", "release_date": "2020-01-01"})),
        ])
        .await;
        let got = match title_page(&app, Kind::Movie, id, item).await {
            Ok(Some(_)) => Want::Page,
            Ok(None) => Want::Unknown,
            Err(_) => Want::Down,
        };
        assert_eq!(got, want, "{why}");
    }
}

#[tokio::test]
async fn a_new_title_gets_its_date_from_the_search() {
    let (_server, app, _folder) = world(&[
        ("/movie/1844141", 200, json!({"title": "Da Susan blev Narkosmugler", "release_date": ""})),
        (
            "/search/movie",
            200,
            json!({"results": [{"id": 7, "release_date": "1999-01-01"}, {"id": 1844141, "release_date": "2026-11-25"}]}),
        ),
    ])
    .await;
    let film = title_page(&app, Kind::Movie, "tmdb:1844141", None).await.unwrap().unwrap();
    assert_eq!((&film["meta"]["id"], &film["meta"]["releaseInfo"]), (&json!("tmdb:1844141"), &json!("2026")));
}

#[tokio::test]
async fn an_adult_searches() {
    let (server, app, _folder) = world(&[
        ("/search/multi", 200, json!({"results": susan(), "total_pages": 9})),
        ("/search/movie", 200, json!({"results": []})),
        ("/find/tt53055487", 200, json!({"movie_results": []})),
        ("/meta/movie/tt53055487.json", 200, json!({"meta": {"name": "Chat", "releaseInfo": "2026"}})),
    ])
    .await;
    let viewer = Viewer::default();
    assert_eq!(search(&app, &viewer, "movie", "susan").await.len(), 2);
    assert_eq!(search(&app, &viewer, "series", "susan").await[0]["id"], "tmdb:99");
    assert_eq!(server.received_requests().await.unwrap().len(), 3, "three pages, shared by both rows");
    assert_eq!(search(&app, &viewer, "movie", "Susan 2049").await.len(), 2, "no film from that year: the number is part of the name");
    assert_eq!(search(&app, &viewer, "movie", "https:/www.imdb.com/title/tt53055487/").await[0]["name"], "Chat");
    assert!(search(&app, &viewer, "movie", " ").await.is_empty());
    assert!(search(&app, &viewer, "channel", "susan").await.is_empty());
}
