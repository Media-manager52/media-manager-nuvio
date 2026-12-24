//! The whole way, with a local server in place of the services.
use std::net::SocketAddr;

use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode, header},
};
use tower::ServiceExt;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

use super::*;
use crate::{
    catalog::{data, settings},
    people,
};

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
    assert_eq!(search(&app, &viewer, "movie", "susan").await.unwrap().len(), 2);
    assert_eq!(search(&app, &viewer, "series", "susan").await.unwrap()[0]["id"], "tmdb:99");
    assert_eq!(server.received_requests().await.unwrap().len(), 3, "three pages, shared by both rows");
    assert_eq!(
        search(&app, &viewer, "movie", "Susan 2049").await.unwrap().len(),
        2,
        "no film from that year: the number is part of the name"
    );
    assert_eq!(search(&app, &viewer, "movie", "https:/www.imdb.com/title/tt53055487/").await.unwrap()[0]["name"], "Chat");
    assert!(search(&app, &viewer, "movie", " ").await.unwrap().is_empty());
    assert!(search(&app, &viewer, "channel", "susan").await.unwrap().is_empty());
}

/// Asks the real address as `profile`; gives the status, the body and how
/// long the app may keep it.
async fn open(app: &App, profile: Profile, path: &str) -> (StatusCode, Value, String) {
    let known = people::all(app).unwrap().into_iter().find(|p| p.profile == profile);
    let person = known.unwrap_or_else(|| people::add(app, &format!("{profile:?}"), profile, None).unwrap());
    let mut request = Request::get(format!("/{}{path}", person.token)).body(Body::empty()).unwrap();
    request.extensions_mut().insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5))));
    let answer = crate::server::router(app.clone()).oneshot(request).await.unwrap();
    let (status, keep) = (answer.status(), answer.headers().get(header::CACHE_CONTROL).cloned());
    let body = axum::body::to_bytes(answer.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or_default(), keep.map_or_else(String::new, |k| k.to_str().unwrap().into()))
}

#[tokio::test]
async fn the_app_is_told_when_a_service_is_down() {
    let film = |status| ("/movie/1", status, json!({"title": "Film", "overview": "Dansk.", "release_date": "2020-01-01"}));
    let find = |status| ("/search/multi", status, json!({"results": susan()}));
    let row = "/catalog/movie/tmdb-search-movie/search=susan.json";

    let (_server, app, _folder) = world(&[film(200), find(200)]).await;
    let (status, body, keep) = open(&app, Profile::Main, "/meta/movie/tmdb:1.json").await;
    assert_eq!((status, &body["meta"]["name"], keep.as_str()), (StatusCode::OK, &json!("Film"), "private, max-age=3600"));
    let (status, _, _) = open(&app, Profile::Main, "/meta/movie/tmdb:2.json").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body, keep) = open(&app, Profile::Main, row).await;
    assert_eq!((status, list(&body["metas"]).len(), keep.as_str()), (StatusCode::OK, 2, "private, max-age=300"));

    let (_server, app, _folder) = world(&[film(500), find(500)]).await;
    let (status, body, keep) = open(&app, Profile::Main, "/meta/movie/tmdb:1.json").await;
    assert_eq!((status, body, keep.as_str()), (StatusCode::BAD_GATEWAY, json!({"err": "meta unavailable"}), "no-store"));
    let (status, body, keep) = open(&app, Profile::Main, row).await;
    assert_eq!((status, body, keep.as_str()), (StatusCode::OK, json!({"metas": []}), "no-store"));
}

#[tokio::test]
async fn a_pasted_imdb_link_while_a_service_is_down() {
    let none = json!({"movie_results": []});
    let chat = json!({"meta": {"name": "Chat"}});
    for (why, tmdb, cinemeta, want) in [
        ("TMDB is down, Cinemeta knows it", 500, 200, Some(1)),
        ("nobody knows it", 200, 404, Some(0)),
        ("unknown at both", 404, 404, Some(0)),
        ("TMDB is down", 500, 404, None),
        ("Cinemeta is down", 200, 500, None),
    ] {
        let answers = [("/find/tt53055487", tmdb, none.clone()), ("/meta/movie/tt53055487.json", cinemeta, chat.clone())];
        let (_server, app, _folder) = world(&answers).await;
        let got = search(&app, &Viewer::default(), "movie", "tt53055487").await;
        assert_eq!(got.ok().map(|hits| hits.len()), want, "{why}");
    }
}

/// Through the real catalog files: tt1 is for Børn, tt2 only for Unge.
#[tokio::test]
async fn children_open_and_find_what_their_catalog_holds() {
    let film = |name: &str, imdb: &str| json!({"title": name, "overview": "Dansk.", "external_ids": {"imdb_id": imdb}});
    let (_server, app, _folder) = world(&[
        ("/movie/101", 200, film("Rasmus Klump", "tt0000001")),
        ("/movie/102", 200, film("Teenagefilm", "tt0000002")),
        // The catalog lists tt3 without its TMDB number.
        ("/movie/103", 200, film("Uden nummer", "tt0000003")),
        ("/movie/603", 200, film("The Matrix", "tt0133093")),
        ("/movie/500", 500, json!({})),
        ("/meta/movie/tt0000001.json", 200, json!({"meta": {"name": "Rasmus Klump"}})),
        ("/meta/movie/tt0000002.json", 200, json!({"meta": {"name": "Teenagefilm"}})),
        ("/meta/movie/tt0133093.json", 200, json!({"meta": {"name": "The Matrix"}})),
        (
            "/search/multi",
            200,
            json!({"results": [
            {"id": 603, "media_type": "movie", "title": "The Matrix"},
            {"id": 102, "media_type": "movie", "title": "Teenagefilm"},
            {"id": 101, "media_type": "movie", "title": "Rasmus Klump"},
            {"id": 101, "media_type": "tv", "name": "En anden serie"}]}),
        ),
    ])
    .await;
    let rows = json!({"libraries": [
        {"id": "born", "name": "Børnefilm", "type": "movie", "rows": [{"id": "born-pop", "name": "Populære"}]},
        {"id": "unge", "name": "Film for unge", "type": "movie", "teen": true, "rows": [{"id": "unge-pop", "name": "Populære"}]}]});
    let titles = json!({"catalogs": {
        "born-pop": [{"id": "tt0000001", "tmdb_id": 101, "type": "movie", "name": "Rasmus Klump"}, {"id": "tt0000003", "type": "movie", "name": "Uden nummer"}],
        "unge-pop": [{"id": "tt0000002", "tmdb_id": 102, "type": "movie", "name": "Teenagefilm"}]}});
    std::fs::write(settings::path(&app, Profile::Kids), rows.to_string()).unwrap();
    std::fs::write(data::path(&app, Profile::Kids), titles.to_string()).unwrap();

    let (ok, gone, down) = (StatusCode::OK, StatusCode::NOT_FOUND, StatusCode::BAD_GATEWAY);
    for (id, main, teen, kids) in [
        ("movie/tt0000001", ok, ok, ok),
        ("movie/tmdb:101", ok, ok, ok),
        ("movie/tmdb:103", ok, ok, ok),
        ("movie/tt0000002", ok, ok, gone),
        ("movie/tmdb:102", ok, ok, gone),
        ("movie/tt0133093", ok, gone, gone),
        ("movie/tmdb:603", ok, gone, gone),
        ("movie/tmdb:500", down, down, down),
        ("series/tt0000001", gone, gone, gone),
    ] {
        for (profile, want) in [(Profile::Main, main), (Profile::Teen, teen), (Profile::Kids, kids)] {
            assert_eq!(open(&app, profile, &format!("/meta/{id}.json")).await.0, want, "{id} {profile:?}");
        }
    }
    for (profile, kind, want) in [
        (Profile::Main, "movie", vec!["tmdb:603", "tmdb:102", "tmdb:101"]),
        (Profile::Teen, "movie", vec!["tt0000002", "tt0000001"]),
        (Profile::Kids, "movie", vec!["tt0000001"]),
        (Profile::Kids, "series", vec![]),
    ] {
        let viewer = Viewer { person: crate::model::Person { profile, ..Default::default() }, ..Default::default() };
        let hits = search(&app, &viewer, kind, "film").await.unwrap();
        assert_eq!(hits.iter().map(|h| word(&h["id"])).collect::<Vec<_>>(), want, "{profile:?} {kind}");
    }
}
