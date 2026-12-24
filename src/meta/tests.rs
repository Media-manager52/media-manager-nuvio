use serde_json::json;
use tempfile::TempDir;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_json, header, method, path, query_param},
};

use super::*;
use crate::db::now;

/// One server plays all three services.
async fn world() -> (MockServer, App, TempDir) {
    let server = MockServer::builder().start().await;
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |config, hosts| {
        (config.keys.tmdb, config.keys.tvdb) = ("long.tmdb.token".into(), "tvdb-key".into());
        (hosts.tmdb, hosts.tvdb, hosts.cinemeta) = (server.uri(), format!("{}/v4", server.uri()), server.uri());
    });
    (server, app, folder)
}

async fn answers(server: &MockServer, address: &str, body: Value) {
    Mock::given(method("GET")).and(path(address)).respond_with(ResponseTemplate::new(200).set_body_json(body)).mount(server).await;
}

async fn asked(server: &MockServer, address: &str) -> usize {
    server.received_requests().await.unwrap().iter().filter(|r| r.url.path() == address).count()
}

fn target(kind: &str, id: &str) -> Target {
    Target::parse(kind, id).unwrap()
}

fn expire(app: &App, seconds_ago: i64) {
    app.db.with(|c| c.execute("UPDATE cache SET expires_at=?1", [now() - seconds_ago])).unwrap();
}

#[tokio::test]
async fn nordic_titles_are_searched_by_their_own_name() {
    let (server, app, _folder) = world().await;
    for (kind, imdb, entry, want) in [
        (
            "series",
            "tt2960144:1:1",
            json!({"name": "Seaside Hotel", "original_name": "Badehotellet", "original_language": "da", "first_air_date": "2013-12-30"}),
            ("Badehotellet", 2013, Some("Seaside Hotel"), None),
        ),
        (
            "series",
            "tt1520211:1:1",
            json!({"name": "Squid Game", "original_name": "오징어 게임", "original_language": "ko", "first_air_date": "2021-09-17"}),
            ("Squid Game", 2021, None, Some("오징어 게임")),
        ),
        (
            "movie",
            "tt1764651",
            json!({"title": "The Hunt", "original_title": "Jagten", "original_language": "da", "release_date": "2012-08-30"}),
            ("Jagten", 2012, Some("The Hunt"), None),
        ),
        (
            "movie",
            "tt0133093",
            json!({"title": "The Matrix", "original_title": "The Matrix", "original_language": "en", "release_date": "1999-03-30"}),
            ("The Matrix", 1999, None, None),
        ),
    ] {
        let list = if kind == "movie" { "movie_results" } else { "tv_results" };
        let target = target(kind, imdb);
        answers(&server, &format!("/find/{}", target.id), json!({ list: [entry] })).await;
        let got = gather(&app, &target, None).await.unwrap();
        assert_eq!((got.name.as_str(), got.year, got.english_name.as_deref(), got.original_name.as_deref()), want);
        assert_eq!(got.imdb.as_ref(), Some(&target.id));
    }
}

#[tokio::test]
async fn the_whole_page_adds_the_danish_name_and_the_episode() {
    let (server, app, _folder) = world().await;
    answers(&server, "/find/tt1", json!({"tv_results": [{"id": 7, "name": "Moana", "first_air_date": "2016-11-23"}]})).await;
    let page = json!({"id": 7, "name": "Moana", "original_name": "Moana", "original_language": "en", "first_air_date": "2016-11-23",
        "episode_run_time": [30], "poster_path": "/m.jpg", "external_ids": {"imdb_id": "tt1", "tvdb_id": 99},
        "translations": {"translations": [{"iso_639_1": "sv", "data": {"name": "Vajana"}}, {"iso_639_1": "da", "data": {"name": "Vaiana"}},
            {"iso_639_1": "nl", "data": {"name": ""}}]},
        "alternative_titles": {"results": [{"iso_3166_1": "US", "title": "Moana: The Series", "type": ""}, {"iso_3166_1": "FR", "title": "moana"}]}});
    answers(&server, "/tv/7", page).await;
    let season = json!({"episodes": [{"episode_number": 1, "name": "Afsnit 1", "air_date": "2016-11-23"},
        {"episode_number": 2, "name": "Den lange rejse", "air_date": "2016-11-30", "runtime": 41}]});
    Mock::given(path("/tv/7/season/1"))
        .and(query_param("language", "da-DK"))
        .respond_with(ResponseTemplate::new(200).set_body_json(season))
        .mount(&server)
        .await;
    let got = gather(&app, &target("series", "tt1:1:2"), None).await.unwrap();
    let want = Title {
        imdb: Some("tt1".into()),
        tmdb: Some(7),
        tvdb: Some(99),
        name: "Moana".into(),
        danish_name: Some("Vaiana".into()),
        other_names: vec!["Moana: The Series".into(), "Vajana".into()],
        year: 2016,
        original_language: Some("en".into()),
        runtime_minutes: Some(41),
        episode_name: Some("Den lange rejse".into()),
        aired_at: Some("2016-11-30T00:00:00Z".into()),
        poster: Some("https://image.tmdb.org/t/p/w780/m.jpg".into()),
        ..Default::default()
    };
    assert_eq!(got, want);
    let first = gather(&app, &target("series", "tt1:1:1"), None).await.unwrap();
    assert_eq!((first.episode_name, first.runtime_minutes), (None, Some(30)), "a placeholder is not a name");
    for address in ["/find/tt1", "/tv/7", "/tv/7/season/1"] {
        assert_eq!(asked(&server, address).await, 1, "{address}");
    }
}

fn catalog_item(tmdb_id: u32) -> Item {
    Item {
        tmdb_id,
        id: "tt2960144".into(),
        name: "Seaside Hotel".into(),
        release_info: "2013".into(),
        language: "da".into(),
        poster: "https://p/x.jpg".into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn the_catalog_saves_a_question_but_never_changes_the_title() {
    let (server, app, _folder) = world().await;
    let page = |id: u32, name: &str, imdb: &str| json!({"id": id, "name": name, "original_name": name, "original_language": "da", "first_air_date": "2013-12-30", "external_ids": {"imdb_id": imdb}});
    answers(&server, "/tv/5", page(5, "Badehotellet", "tt2960144")).await;
    answers(&server, "/tv/6", page(6, "En anden serie", "tt9999999")).await;
    let target = target("series", "tt2960144:1:1");
    let got = gather(&app, &target, Some(catalog_item(5))).await.unwrap();
    assert_eq!((got.name.as_str(), got.tmdb, got.poster.as_deref()), ("Badehotellet", Some(5), Some("https://p/x.jpg")));
    assert_eq!(asked(&server, "/find/tt2960144").await, 0);

    // An old catalog with another title's number, and one TMDB has deleted.
    answers(&server, "/find/tt2960144", json!({"tv_results": [{"id": 5, "name": "Badehotellet", "first_air_date": "2013-12-30"}]})).await;
    for wrong in [6, 404] {
        let got = gather(&app, &target, Some(catalog_item(wrong))).await.unwrap();
        assert_eq!((got.name.as_str(), got.tmdb), ("Badehotellet", Some(5)));
    }
}

#[tokio::test]
async fn the_catalog_and_then_cinemeta_stand_in_for_tmdb() {
    let (server, app, _folder) = world().await;
    Mock::given(path("/find/tt2960144")).respond_with(ResponseTemplate::new(503)).mount(&server).await;
    let show = target("series", "tt2960144:1:1");
    let got = gather(&app, &show, Some(catalog_item(0))).await.unwrap();
    assert_eq!((got.name.as_str(), got.year, got.original_language.as_deref()), ("Seaside Hotel", 2013, Some("da")));

    Mock::given(path("/meta/movie/tt53055487.json"))
        .and(header("User-Agent", "Stremio/1.0"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"meta": {"name": "Chat", "releaseInfo": "2026", "runtime": "1h 36min"}})),
        )
        .mount(&server)
        .await;
    answers(&server, "/find/tt53055487", json!({"movie_results": [], "tv_results": []})).await;
    let got = gather(&app, &target("movie", "tt53055487"), None).await.unwrap();
    assert_eq!((got.name.as_str(), got.year, got.runtime_minutes), ("Chat", 2026, Some(96)));

    answers(&server, "/meta/movie/tt53055488.json", json!({})).await;
    assert!(gather(&app, &target("movie", "tt53055488"), None).await.is_err(), "nobody knows it");
}

#[tokio::test]
async fn titles_with_only_a_tmdb_id() {
    let (server, app, _folder) = world().await;
    answers(
        &server,
        "/tv/327000",
        json!({"name": "The Secret", "original_name": "Hemmeligheden", "original_language": "da", "first_air_date": "2026-11-01"}),
    )
    .await;
    answers(&server, "/movie/603", json!({"title": "The Matrix", "release_date": "1999-03-30", "imdb_id": "tt0133093"})).await;
    // The page has no date at all, but the search result does.
    answers(&server, "/movie/12", json!({"title": "Da Susan blev Narkosmugler", "release_date": "", "imdb_id": null})).await;
    answers(
        &server,
        "/search/movie",
        json!({"results": [{"id": 1, "release_date": "1990-01-01"}, {"id": 12, "release_date": "2026-11-25"}]}),
    )
    .await;
    answers(&server, "/movie/13", json!({"title": "Uden dato"})).await;
    for (kind, id, want) in [
        ("series", "tmdb:327000:1:1", Some(("Hemmeligheden", 2026, None))),
        ("movie", "tmdb:603", Some(("The Matrix", 1999, Some("tt0133093")))),
        ("movie", "tmdb:12", Some(("Da Susan blev Narkosmugler", 2026, None))),
        ("movie", "tmdb:13", None),
        ("movie", "tmdb:14", None),
    ] {
        let got = gather(&app, &target(kind, id), None).await.ok();
        assert_eq!(got.as_ref().map(|t| (t.name.as_str(), t.year, t.imdb.as_deref())), want, "{id}");
    }
}

#[tokio::test]
async fn wrestling_is_known_by_its_air_date() {
    let (server, app, _folder) = world().await;
    let raw = json!({"tv_results": [{"id": 4656, "name": "Raw", "original_name": "Raw", "original_language": "en", "first_air_date": "1993-01-11"}]});
    answers(&server, "/find/tt0185103", raw).await;
    // TMDB counts the seasons in another way: the same number is another show.
    answers(&server, "/tv/4656/season/34", json!({"episodes": [{"episode_number": 47, "name": "Forkert", "air_date": "2020-01-01"}]}))
        .await;
    let meta = json!({"meta": {"name": "WWE Monday Night RAW", "year": "1993–", "videos": [
        {"season": 34, "episode": 47, "name": "Episode 47", "released": "2026-11-24T04:00:00.000Z"}]}});
    answers(&server, "/meta/series/tt0185103.json", meta).await;
    Mock::given(method("POST"))
        .and(path("/v4/login"))
        .and(body_json(json!({"apikey": "tvdb-key"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"token": "tok"}})))
        .mount(&server)
        .await;
    answers(&server, "/v4/search/remoteid/tt0185103", json!({"data": [{"movie": {}}, {"series": {"id": 76779}}]})).await;
    let episodes = json!({"data": {"episodes": [{"seasonNumber": 34, "number": 48, "name": "TBA", "aired": "2026-11-30", "runtime": null},
        {"seasonNumber": 34, "number": 49, "name": null, "aired": null}]}, "links": {"next": null}});
    answers(&server, "/v4/series/76779/episodes/official", episodes).await;
    for (episode, aired) in [(47, Some("2026-11-24T04:00:00.000Z")), (48, Some("2026-11-30T00:00:00Z")), (49, None), (50, None)] {
        let got = gather(&app, &target("series", &format!("tt0185103:34:{episode}")), None).await.unwrap();
        assert_eq!((got.name.as_str(), got.year, got.aired_at.as_deref()), ("WWE Monday Night RAW", 1993, aired), "{episode}");
        assert_eq!((got.english_name, got.original_name, got.episode_name), (None, None, None));
    }
    assert_eq!(asked(&server, "/v4/login").await, 1);
}

#[test]
fn a_missing_main_date_is_found_elsewhere() {
    let film = json!({"release_date": "", "release_dates": {"results": [
        {"iso_3166_1": "SE", "release_dates": [{"release_date": "2027-01-02T00:00:00.000Z"}]},
        {"iso_3166_1": "DK", "release_dates": [{"release_date": "2026-11-25T00:00:00.000Z"}]}]}});
    let special = json!({"season_number": 0, "air_date": "2020-01-01"});
    for (kind, page, want) in [
        (Kind::Movie, film, "2026-11-25"),
        (Kind::Movie, json!({"release_date": null}), ""),
        (Kind::Series, json!({"first_air_date": "", "seasons": [special, {"season_number": 1, "air_date": "2026-11-20"}]}), "2026-11-20"),
        (Kind::Series, json!({"seasons": [special], "last_air_date": "2026-12-01"}), "2026-12-01"),
        (Kind::Series, json!({"seasons": []}), ""),
    ] {
        assert_eq!(facts::first_date(kind, &page), want);
    }
}

#[test]
fn reads_names_and_years() {
    for (text, want) in [("2003–2020", 2003), ("1999", 1999), ("?", 0), ("", 0), ("0001", 0), ("2é26", 0), ("2026-11-25", 2026)] {
        assert_eq!(facts::year(text), want, "{text}");
    }
    let name = |v: Value| facts::from_cinemeta(&v).year;
    assert_eq!(name(json!({"year": "?", "releaseInfo": "2025"})), 2025);
    for (name, sport, maybe) in [
        ("WWE Friday Night SmackDown!", true, true),
        ("UFC 322", true, true),
        ("Raw", false, true),
        ("SmackDown!", false, true),
        ("Raw Deal", false, false),
        ("Rohan", false, false),
    ] {
        assert_eq!((facts::sport(name), facts::maybe_sport(name)), (sport, maybe), "{name}");
    }
    for (name, want) in [("Afsnit 3", None), ("Episode 12", None), ("Ep. 4", None), ("TBA", None), (" Pilot ", Some("Pilot"))] {
        assert_eq!(facts::episode_name(name).as_deref(), want);
    }
    // A Danish title of a Swedish film is a name uploads use; "xx" is no language.
    let film = json!({"title": "The Girl with the Dragon Tattoo", "original_title": "Män som hatar kvinnor", "original_language": "sv",
        "translations": {"translations": [{"iso_639_1": "da", "data": {"title": "Mænd der hader kvinder"}}]}});
    let got = facts::from_tmdb(Kind::Movie, &film);
    assert_eq!((got.name.as_str(), got.danish_name.as_deref()), ("Män som hatar kvinnor", Some("Mænd der hader kvinder")));
    assert_eq!(facts::from_tmdb(Kind::Movie, &json!({"title": "A", "original_language": "xx"})).original_language, None);
}

#[tokio::test]
async fn an_answer_without_the_other_names_is_asked_for_again() {
    let (server, app, _folder) = world().await;
    let film = json!({"id": 9, "title": "Cop & ½", "original_language": "en", "release_date": "1993-04-02",
        "alternative_titles": {"titles": [{"iso_3166_1": "US", "title": "Cop and a Half"}]}});
    answers(&server, "/movie/9", film).await;
    // As versions before the other names asked.
    tmdb::get(&app, "/movie/9", &[("append_to_response", "external_ids,release_dates,translations")], 60).await.unwrap();
    for _ in 0..2 {
        assert_eq!(gather(&app, &target("movie", "tmdb:9"), None).await.unwrap().other_names, ["Cop and a Half"]);
        assert_eq!(asked(&server, "/movie/9").await, 2);
    }
    let many: Vec<Value> = (0..300).map(|n| json!({"title": format!("Name {n}")})).collect();
    let film = json!({"title": "A", "alternative_titles": {"titles": many}});
    assert_eq!(facts::from_tmdb(Kind::Movie, &film).other_names.len(), 100);
}

#[tokio::test]
async fn an_answer_is_asked_for_once() {
    let (server, app, _folder) = world().await;
    Mock::given(path("/movie/1"))
        .and(header("Authorization", "Bearer long.tmdb.token"))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_millis(50)).set_body_json(json!({"id": 1})))
        .mount(&server)
        .await;
    let ask = || tmdb::get(&app, "/movie/1", &[("language", "da-DK")], 60);
    let (a, b, c) = tokio::join!(ask(), ask(), ask());
    assert_eq!((a.unwrap(), b.unwrap(), c.unwrap()), (json!({"id": 1}), json!({"id": 1}), json!({"id": 1})));
    ask().await.unwrap();
    assert_eq!(asked(&server, "/movie/1").await, 1);
    // Somebody who gives up does not stop it.
    expire(&app, 1);
    assert!(tokio::time::timeout(Duration::from_millis(5), ask()).await.is_err());
    tokio::time::sleep(Duration::from_millis(200)).await;
    ask().await.unwrap();
    assert_eq!(asked(&server, "/movie/1").await, 2);
}

#[tokio::test]
async fn an_old_answer_is_used_when_the_service_is_down() {
    let (server, app, _folder) = world().await;
    let good = Mock::given(path("/movie/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 1})))
        .mount_as_scoped(&server)
        .await;
    let ask = || tmdb::get(&app, "/movie/1", &[], 60);
    ask().await.unwrap();
    expire(&app, 86400);
    drop(good);
    let down = Mock::given(path("/movie/1")).respond_with(ResponseTemplate::new(500)).mount_as_scoped(&server).await;
    assert_eq!(ask().await.unwrap(), json!({"id": 1}));
    ask().await.unwrap();
    assert_eq!(down.received_requests().await.len(), 1, "a service that is down is left alone for a while");
    drop(down);
    // "Unknown" is an answer, is remembered, and is not "down".
    expire(&app, 1);
    for _ in 0..2 {
        assert!(not_found(&ask().await.unwrap_err()));
    }
    // Very old answers go.
    app.db.cache("old", b"1", -100 * 86400).unwrap();
    app.db.cache("expired", b"1", -86400).unwrap();
    fetch::delete_old(&app).unwrap();
    assert_eq!((fetch::known(&app, "old"), fetch::known(&app, "expired")), (None, Some(json!(1))));
}

#[tokio::test]
async fn too_many_requests_gives_a_pause() {
    let (server, app, _folder) = world().await;
    Mock::given(path("/movie/1")).respond_with(ResponseTemplate::new(429)).up_to_n_times(1).mount(&server).await;
    answers(&server, "/movie/1", json!({"id": 1})).await;
    let start = std::time::Instant::now();
    assert_eq!(tmdb::get(&app, "/movie/1", &[], 60).await.unwrap(), json!({"id": 1}));
    assert!(start.elapsed() >= Duration::from_millis(50));

    // A long pause is respected without sending or waiting.
    Mock::given(path("/movie/2")).respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "60")).mount(&server).await;
    for id in [2, 2, 3] {
        let error = tmdb::get(&app, &format!("/movie/{id}"), &[], 60).await.unwrap_err();
        assert!(!not_found(&error) && error.to_string().contains("429"), "{error}");
    }
    assert_eq!((asked(&server, "/movie/2").await, asked(&server, "/movie/3").await), (1, 0));
}

#[tokio::test]
async fn keys_never_show_in_errors() {
    let key = "0123456789abcdef0123456789abcdef";
    let folder = tempfile::tempdir().unwrap();
    let server = MockServer::builder().start().await;
    Mock::given(path("/movie/1"))
        .and(query_param("api_key", key))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>"))
        .mount(&server)
        .await;
    let app = App::test(folder.path(), |config, hosts| {
        config.keys.tmdb = key.into();
        hosts.tmdb = server.uri();
    });
    let nowhere = App::test(folder.path(), |config, _| (config.keys.tmdb, config.keys.tvdb) = (key.into(), key.into()));
    let none = App::test(folder.path(), |_, _| {});
    for error in [
        tmdb::get(&app, "/movie/1", &[], 60).await.unwrap_err(),
        tmdb::get(&app, "/movie/2", &[], 60).await.unwrap_err(),
        tmdb::get(&nowhere, "/movie/1", &[], 60).await.unwrap_err(),
        tvdb::get(&nowhere, "/series/1", 60).await.unwrap_err(),
        tmdb::get(&none, "/movie/9", &[], 60).await.unwrap_err(),
        tvdb::get(&none, "/series/9", 60).await.unwrap_err(),
    ] {
        let text = format!("{error:#} {error:?}");
        assert!(!text.contains(key) && !text.contains("http://"), "{text}");
    }
    let keys: Vec<String> = app.db.with(|c| c.prepare("SELECT key FROM cache")?.query_map([], |r| r.get(0))?.collect()).unwrap();
    assert!(keys.iter().all(|k| !k.contains(key)));
}

#[tokio::test]
async fn tvdb_signs_in_again_when_the_token_is_refused() {
    let (server, app, _folder) = world().await;
    for token in ["first", "second"] {
        Mock::given(method("POST"))
            .and(path("/v4/login"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"token": token}})))
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }
    Mock::given(header("Authorization", "Bearer second"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": 1})))
        .mount(&server)
        .await;
    Mock::given(header("Authorization", "Bearer first")).respond_with(ResponseTemplate::new(401)).mount(&server).await;
    assert_eq!(tvdb::get(&app, "/series/1", 60).await.unwrap(), json!({"ok": 1}));
    assert_eq!(asked(&server, "/v4/login").await, 2);
}

#[tokio::test]
async fn tvdb_episodes_from_every_page() {
    let (server, app, _folder) = world().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"token": "t"}})))
        .mount(&server)
        .await;
    answers(&server, "/v4/search/remoteid/tt30579835", json!({"data": [{"series": {"id": 443062}}]})).await;
    answers(&server, "/v4/search/remoteid/tt2", json!({"data": []})).await;
    let page = |number: u16, next: Value| json!({"data": {"episodes": [{"seasonNumber": 1, "number": number, "name": " Juletræet ", "aired": "2023-12-13", "runtime": 40}]}, "links": {"next": next}});
    for (at, body) in [("0", page(1, json!("https://api4.thetvdb.com/v4/next"))), ("1", page(2, Value::Null))] {
        Mock::given(path("/v4/series/443062/episodes/official"))
            .and(query_param("page", at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&server)
            .await;
    }
    let all = tvdb::episodes(&app, "tt30579835").await.unwrap();
    assert_eq!(
        all.iter().map(|e| (e.number, e.name.as_str(), e.runtime)).collect::<Vec<_>>(),
        [(1, "Juletræet", 40), (2, "Juletræet", 40)]
    );
    for unknown in ["tt2", "tt3"] {
        assert_eq!(tvdb::episodes(&app, unknown).await.unwrap(), []);
    }
}
