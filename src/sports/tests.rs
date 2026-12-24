//! The old program's stored answers, and the menus against a local server.
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers::path};

use super::*;
use crate::model::Kind;

fn file(name: &str) -> Value {
    let path = Path::new("src/sports/testdata").join(name);
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn page_text(name: &str) -> String {
    file(name)["parse"]["wikitext"].as_str().unwrap_or_default().into()
}

fn at(text: &str) -> DateTime<Utc> {
    text.parse().unwrap()
}

const BROKEN: [&str; 5] = [
    "",
    "==Past events==",
    "==Past events==\n|-\n|{{dts|2026|Nov|21}}",
    "==Scheduled events==\n{|",
    "==Past events==\n{|id=\"Past_events_2026\"\n|-\n|May 1\n|-\n|May 2\n|[[\n|}",
];

#[test]
fn ufc_page() {
    let cards = ufc::parse(&page_text("ufc_events.json"));
    let got: Vec<_> = cards.iter().map(|c| (c.date.as_str(), c.name.as_str())).collect();
    let want = [
        ("2027-01-09", "UFC 335: Oliveira vs. Lopes"),
        ("2026-11-28", "UFC Fight Night: Adesanya vs. Magomedov"),
        ("2026-11-21", "UFC Fight Night: Procházka vs. Stirling"),
        ("2026-11-14", "UFC 334: Gane vs. Hokit"),
        ("2026-06-14", "UFC Freedom 250"),
        ("2025-12-13", "UFC on ESPN: Royval vs. Kape"),
    ];
    assert_eq!(got, want);
    assert!(ufc::parse(&page_text("malformed_wikitext.json")).is_empty());
    for text in BROKEN {
        assert!(ufc::parse(text).is_empty(), "{text}");
    }
}

#[test]
fn wrestling_pages() {
    for (page, promotion, want) in [
        (
            "wrestling_wwe_wiki.json",
            "WWE",
            &[
                ("wwe:2026-05-23", "WWE Saturday Night's Main Event 2026"),
                ("wwe:2026-04-18", "WWE WrestleMania 42"),
                ("nxt:2026-03-07", "WWE NXT Vengeance Day 2026"),
                ("wwe:2026-01-31", "WWE Royal Rumble 2026"),
                ("wwe:2026-01-24", "WWE Saturday Night's Main Event 2026"),
                ("wwe:2025-02-01", "WWE Royal Rumble 2025"),
            ][..],
        ),
        (
            "wrestling_aew_wiki.json",
            "AEW",
            &[
                ("aew:2026-06-28", "AEW Forbidden Door 2026"),
                ("aew:2026-03-15", "AEW Revolution 2026"),
                ("aew:2025-03-09", "AEW Revolution 2025"),
            ],
        ),
    ] {
        let shows = wrestling::parse(&page_text(page), promotion);
        assert_eq!(shows.iter().map(|s| (s.id.as_str(), s.name.as_str())).collect::<Vec<_>>(), want);
    }
    assert!(wrestling::parse(&page_text("malformed_wikitext.json"), "WWE").is_empty());
    for text in BROKEN {
        assert!(wrestling::parse(text, "WWE").is_empty(), "{text}");
    }
}

#[test]
fn two_events_on_one_day() {
    let table = "==Past events==\n{|id=\"Past_events_2026\"\n|-\n|May 1\n|[[One]]\n|-\n|May 1\n| rowspan=\"2\" |[[WWE Two & a Half]]\n|}";
    let got: Vec<_> = wrestling::parse(table, "WWE").into_iter().map(|s| (s.id, s.name)).collect();
    assert_eq!(got, [("wwe:2026-05-01".into(), "WWE One 2026".into()), ("wwe:2026-05-01-2".into(), "WWE Two & a Half 2026".to_string())]);
}

#[test]
fn wrestling_pictures() {
    let pool = [
        json!({"title": "WrestleMania 42 Kickoff", "poster_path": "/k.jpg", "backdrop_path": "/kb.jpg", "release_date": "2026-04-18"}),
        json!({"title": "WrestleMania 42", "poster_path": "/wm.jpg", "backdrop_path": "/wmb.jpg", "release_date": "2026-04-19", "overview": "Las Vegas"}),
        json!({"title": "WWE Saturday Night's Main Event", "poster_path": "/snme.jpg", "release_date": "2026-05-23"}),
        json!({"title": "Royal Rumble 2026", "poster_path": "/rr.jpg", "release_date": "bad"}),
        json!({"title": null}),
    ];
    let mut shows = wrestling::parse(&page_text("wrestling_wwe_wiki.json"), "WWE");
    let dressed: Vec<bool> = shows.iter_mut().map(|show| wrestling::dress(show, &pool)).collect();
    assert_eq!(dressed, [true, true, false, false, false, false]);
    assert_eq!(shows[1].poster, "https://image.tmdb.org/t/p/w500/wm.jpg");
    assert_eq!(shows[1].background, "https://image.tmdb.org/t/p/w1280/wmb.jpg");
    assert_eq!(shows[1].description, "Las Vegas");
    // The others borrow the newest poster of their brand, or WWE's.
    wrestling::borrow_posters(&mut shows);
    for i in [2, 3, 4, 5] {
        assert_eq!(shows[i].poster, "https://image.tmdb.org/t/p/w500/snme.jpg", "{}", shows[i].name);
    }
}

#[test]
fn weekly_shows() {
    let found =
        json!({"poster_path": "/raw.jpg", "backdrop_path": "/rawb.jpg", "first_air_date": "1993-01-11", "overview": "Monday nights"});
    let raw = wrestling::weekly("tt0185103", "WWE Raw", &found);
    assert_eq!(
        (raw.r#type.as_str(), raw.poster.as_str(), raw.release_info.as_str()),
        ("series", "https://image.tmdb.org/t/p/w500/raw.jpg", "1993–")
    );
    let bare = wrestling::weekly("tt0185103", "WWE Raw", &Value::Null);
    assert_eq!(bare.poster, "https://images.metahub.space/poster/medium/tt0185103/img");
}

#[test]
fn boxing_day() {
    let events = file("boxing_day.json")["events"].as_array().unwrap().clone();
    let events: Vec<Value> = events.into_iter().filter(|e| e["idLeague"] != "9999").collect();
    let fights = boxing::parse_day("2026-11-28", &events);
    let got: Vec<_> =
        fights.iter().map(|f| [&f.id, &f.date, &f.name, &f.poster, &f.background, &f.description, &f.venue].map(|s| s.as_str())).collect();
    let mbilli = "Canelo Álvarez vs. Christian Mbilli";
    let small = "https://img/canelo_t.jpg";
    let want = [
        [
            "3001",
            "2026-11-28",
            "Agit Kabayel vs Nelson Hysa",
            "https://img/kab.jpg",
            "https://img/kab_fan.jpg",
            "",
            "Arena, Cologne, Germany",
        ],
        ["3002", "2026-11-27", mbilli, small, small, "Super fight.", "T-Mobile Arena, Las Vegas, USA"],
        ["3006", "2026-11-28", "Bad Local vs Date", "https://img/badlocal.jpg", "", "", ""],
    ];
    assert_eq!(got, want);
}

#[test]
fn a_broken_page_keeps_the_last_list() {
    let count = |new: usize, before, hours| sound(vec![(); new], before, hours * HOUR).is_ok();
    assert!(count(1, 0, 0) && count(400, 799, 1) && !count(399, 799, 1) && !count(0, 799, 1000) && !count(0, 0, 0));
    assert!(count(100, 799, 73), "a list that stays short is the new truth");
}

#[test]
fn ids_and_dates() {
    for (id, ours) in [("ufc:2026-11-21", true), ("boxing:1", true), ("nxt:2026-03-07", true), ("tt0185103", false), ("tmdb:5", false)] {
        assert_eq!(Target { kind: Kind::Movie, id: id.into(), season: 0, episode: 0 }.is_event(), ours, "{id}");
    }
    // Evening in America is already the next day here.
    assert_eq!(american_date(at("2026-11-22T03:00:00Z")), "2026-11-21");
}

/// Wikipedia and TheSportsDB with the stored answers of 29 November 2026.
async fn servers() -> MockServer {
    let server = MockServer::start().await;
    let wiki = ResponseTemplate::new(200).set_body_json(file("ufc_events.json"));
    Mock::given(path("/w/api.php")).respond_with(wiki).expect(1).mount(&server).await;
    Mock::given(path("/eventsday.php"))
        .respond_with(|request: &Request| {
            let query: std::collections::HashMap<_, _> = request.url.query_pairs().into_owned().collect();
            let events = match (query["l"].as_str(), query["d"].as_str()) {
                ("4443", "2026-11-21") => file("ufc_artwork.json")["events"].take(),
                ("4443", "2026-11-14") => {
                    json!([{"strEvent": "UFC 334 Gane vs Hokit", "idLeague": "4443", "strThumb": "https://img/t334.jpg"}])
                }
                // Filed under the UTC date.
                ("4443", "2025-12-14") => json!([{"strEvent": "UFC Fight Night 266 Royval vs Kape", "strPoster": "https://img/p266.jpg"}]),
                // The day after Adesanya vs. Magomedov holds another card.
                ("4443", "2026-11-29") => {
                    json!([{"strEvent": "UFC Fight Night 999 Someone vs Other", "strPoster": "https://img/wrong.jpg"}])
                }
                ("4445", "2026-11-28") => file("boxing_day.json")["events"].take(),
                _ => Value::Null,
            };
            ResponseTemplate::new(200).set_body_json(json!({ "events": events }))
        })
        .mount(&server)
        .await;
    server
}

fn app(server: &MockServer) -> (App, tempfile::TempDir) {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, hosts| {
        hosts.wikipedia = server.uri();
        hosts.sportsdb = server.uri();
    });
    (app, folder)
}

fn names(items: &[Item]) -> Vec<&str> {
    items.iter().map(|item| item.name.as_str()).collect()
}

#[tokio::test]
async fn ufc_menus_page_and_search() {
    let (server, now) = (servers().await, at("2026-11-29T12:00:00Z"));
    let (app, _folder) = app(&server);
    ufc::row(&app, true, now).await;
    while ufc::fill_one(&app, now).await.unwrap() {}
    finished(&app, sportsdb::WORK, Duration::from_secs(20)).await;

    let nights = row_at(&app, "ufc-fight-nights", now).await.unwrap();
    let want = ["UFC Fight Night: Adesanya vs. Magomedov", "UFC Fight Night 294: Procházka vs. Stirling", "UFC on ESPN: Royval vs. Kape"];
    assert_eq!(names(&nights), want);
    assert_eq!(nights[0].id, "ufc:2026-11-28");
    assert!(nights[0].poster.contains("league/badge"), "another card's poster: {}", nights[0].poster);
    assert_eq!((nights[1].poster.as_str(), nights[1].background.as_str()), ("https://img/p294.jpg", "https://img/f294.jpg"));
    assert_eq!(nights[2].poster, "https://img/p266.jpg");
    let big = row_at(&app, "ufc-events", now).await.unwrap();
    assert_eq!(names(&big), ["UFC 334: Gane vs. Hokit", "UFC Freedom 250"], "UFC 335 is not held yet");
    assert_eq!(big[0].background, "https://img/t334.jpg");

    let page = page(&app, "ufc:2026-11-21").await.unwrap();
    assert_eq!(page["meta"]["name"], "UFC Fight Night 294: Procházka vs. Stirling");
    assert_eq!(page["meta"]["released"], "2026-11-21T00:00:00.000Z");
    assert_eq!(page["meta"]["releaseInfo"], "2026");
    assert_eq!(page["meta"]["description"], "Arena, Al Rayyan, Qatar\n\nLight heavyweight main event.");
    assert_eq!(page["meta"]["behaviorHints"]["defaultVideoId"], "ufc:2026-11-21");

    let title = title(&app, &Target::parse("movie", "ufc:2026-11-21").unwrap()).await.unwrap();
    assert_eq!((title.name.as_str(), title.year), ("UFC Fight Night: Procházka vs. Stirling", 2026));
    assert_eq!(title.aired_at.as_deref(), Some("2026-11-21T12:00:00Z"));
    assert!(super::page(&app, "ufc:1999-01-01").await.is_none());
}

#[tokio::test]
async fn boxing_menu_hides_fights_nobody_uploaded() {
    let (server, now) = (MockServer::start().await, at("2026-11-29T12:00:00Z"));
    let day = ResponseTemplate::new(200).set_body_json(file("boxing_day.json"));
    Mock::given(path("/eventsday.php")).and(wiremock::matchers::query_param("d", "2026-11-28")).respond_with(day).mount(&server).await;
    let empty = ResponseTemplate::new(200).set_body_json(json!({ "events": null }));
    Mock::given(path("/eventsday.php")).respond_with(empty).mount(&server).await;
    let (app, _folder) = app(&server);
    // No worker beside this test, so its requests can be counted.
    let _busy = Busy::begin(&app, sportsdb::WORK).unwrap();
    while boxing::fill_one(&app, now).await.unwrap() {}
    let requests = async || server.received_requests().await.unwrap().len();
    assert_eq!(requests().await, 120);

    let row = |now| names(&boxing::row(&app, now)).into_iter().map(|n| n[..4].to_string()).collect::<Vec<_>>();
    assert_eq!(row(now), ["Bad ", "Agit", "Cane"], "nobody has asked yet");
    boxing::record(&app, "3002", 4, true, now).unwrap();
    boxing::record(&app, "3001", 0, true, now).unwrap();
    // An indexer was missing: not certain before the third night.
    boxing::record(&app, "3006", 0, false, now).unwrap();
    boxing::record(&app, "3006", 0, false, now).unwrap();
    assert_eq!(row(now), ["Bad ", "Cane"]);
    boxing::record(&app, "3006", 0, false, now).unwrap();
    assert_eq!(row(now), ["Cane"]);

    // Only the new days are asked for again, and the answers are kept.
    let later = now + chrono::TimeDelta::hours(13);
    while boxing::fill_one(&app, later).await.unwrap() {}
    assert_eq!(requests().await, 123);
    assert_eq!(row(later), ["Cane"]);

    let title = title(&app, &Target { kind: Kind::Movie, id: "boxing:3002".into(), season: 0, episode: 0 }).await.unwrap();
    assert_eq!((title.name.as_str(), title.aired_at.as_deref()), ("Canelo Álvarez vs. Christian Mbilli", Some("2026-11-27T12:00:00Z")));
    assert!(page(&app, "boxing:3001").await.unwrap()["meta"]["description"].as_str().unwrap().contains("Cologne"));
    assert!(page(&app, "boxing:abc").await.is_none());
}

#[tokio::test]
async fn an_outage_keeps_the_last_list_and_the_picture() {
    let server = MockServer::start().await;
    Mock::given(path("/w/api.php")).respond_with(ResponseTemplate::new(503)).expect(1).mount(&server).await;
    Mock::given(path("/eventsday.php")).respond_with(ResponseTemplate::new(500)).mount(&server).await;
    let (app, _folder) = app(&server);
    let cards = ufc::parse(&page_text("ufc_events.json"));
    app.db.set_setting("sports:ufc", &Saved { list: cards, until: 0, good: 5 }).unwrap();
    let art = json!({ "2026-11-14": { "poster": "https://img/old.jpg", "until": "2026-11-20T00:00:00Z" } });
    app.db.set_setting("sports:ufc-art", &art).unwrap();
    let _busy = Busy::begin(&app, sportsdb::WORK).unwrap();
    let now = at("2026-11-29T12:00:00Z");
    assert!(ufc::fill_one(&app, now).await.is_err());
    for _ in 0..2 {
        let big = ufc::row(&app, false, now).await;
        assert_eq!((big.len(), big[0].poster.as_str()), (2, "https://img/old.jpg"));
        finished(&app, "sports:ufc", Duration::from_secs(20)).await;
    }
    let after: Saved<ufc::Card> = saved(&app, "sports:ufc");
    assert_eq!((after.list.len(), after.good), (6, 5));
    assert!(after.until > db::now(), "asked again in a quarter of an hour, not at once");
}

#[tokio::test]
async fn a_refusal_is_tried_again() {
    let (server, now) = (MockServer::start().await, at("2026-11-29T12:00:00Z"));
    let refused = ResponseTemplate::new(429);
    Mock::given(path("/eventsday.php")).respond_with(refused).up_to_n_times(2).mount(&server).await;
    let day = ResponseTemplate::new(200).set_body_json(file("boxing_day.json"));
    Mock::given(path("/eventsday.php")).respond_with(day).mount(&server).await;
    let (app, _folder) = app(&server);
    for _ in 0..2 {
        assert!(boxing::fill_one(&app, now).await.unwrap());
        assert_eq!(boxing::missing(&app, now).as_deref(), Some("2026-11-29"));
    }
    assert!(boxing::fill_one(&app, now).await.unwrap());
    assert_eq!(boxing::missing(&app, now).as_deref(), Some("2026-11-28"));
}

#[tokio::test]
async fn takes_over_the_old_state() {
    let (server, now) = (MockServer::start().await, at("2026-11-29T12:00:00Z"));
    let (app, folder) = app(&server);
    let days = r#"{"2026-11-28":{"fights":[
        {"id":"1","date":"2026-11-28","name":"A vs B","checked":"0001-01-01T00:00:00Z"},
        {"id":"2","date":"2026-11-28","name":"C vs D","checked":"2026-11-29T04:00:00.123456789+01:00"}],"fetched":"2026-11-29T01:00:00Z"},
        "2026-11-27":{"fights":null,"fetched":"2026-11-28T01:00:00Z"}}"#;
    std::fs::write(folder.path().join("boxing-days.json"), days).unwrap();
    std::fs::write(folder.path().join("ufc-artwork.json"), "{broken").unwrap();
    import(&app, folder.path()).unwrap();
    let _busy = Busy::begin(&app, sportsdb::WORK).unwrap();
    assert_eq!(names(&boxing::row(&app, now)), ["A vs B"]);
}

/// The Kampsport collection asks for these rows and shows the first
/// `background` as the tile.
#[tokio::test]
async fn every_row_has_backgrounds() {
    let (server, now) = (MockServer::start().await, at("2026-11-29T12:00:00Z"));
    let (app, _folder) = app(&server);
    let _busy = Busy::begin(&app, sportsdb::WORK).unwrap();
    let until = i64::MAX;
    let keep = |key: &str, list: Value| app.db.set_setting(key, &json!({ "list": list, "until": until, "good": 0 })).unwrap();
    for name in ["wwe", "aew"] {
        keep(&format!("sports:{name}"), json!([{ "id": format!("{name}:2026-11-01"), "date": "2026-11-01", "background": "b" }]));
        let show = wrestling::weekly("tt1", "Show", &json!({ "backdrop_path": "/b.jpg" }));
        keep(&format!("sports:{name}-weekly"), json!([show]));
    }
    let cards = [("2026-11-14", "UFC 334: Gane vs. Hokit"), ("2026-11-21", "UFC Fight Night: A vs. B")];
    keep("sports:ufc", json!(cards.map(|(date, name)| json!({ "date": date, "name": name }))));
    let art = json!({ "2026-11-14": { "background": "b" }, "2026-11-21": { "background": "b" } });
    app.db.set_setting("sports:ufc-art", &art).unwrap();
    let day = json!({ "2026-11-28": { "fights": [{ "id": "1", "date": "2026-11-28", "name": "A vs B", "background": "b" }] } });
    app.db.set_setting("sports:boxing", &day).unwrap();
    let rows = [
        "wrestling-wwe-events",
        "wrestling-wwe-weekly",
        "wrestling-aew-events",
        "wrestling-aew-weekly",
        "ufc-events",
        "ufc-fight-nights",
        "boxing-fights",
    ];
    assert_eq!(ROWS.map(|(_, id, _)| id), rows);
    for id in rows {
        let items = row_at(&app, id, now).await.unwrap();
        assert!(items.len() == 1 && !items[0].background.is_empty(), "{id}");
    }
    assert!(row_at(&app, "popular", now).await.is_none());
}

#[tokio::test]
async fn wrestling_from_wikipedia_and_tmdb() {
    let server = MockServer::start().await;
    let wiki = ResponseTemplate::new(200).set_body_json(file("wrestling_wwe_wiki.json"));
    Mock::given(path("/w/api.php")).respond_with(wiki).mount(&server).await;
    let mania =
        json!({"id": 1, "title": "WrestleMania 42", "poster_path": "/wm.jpg", "backdrop_path": "/wmb.jpg", "release_date": "2026-04-19"});
    let company = ResponseTemplate::new(200).set_body_json(json!({ "results": [mania] }));
    Mock::given(path("/discover/movie")).respond_with(company).mount(&server).await;
    // Only a search by name knows the Royal Rumble.
    let rumble = json!({"id": 4, "title": "Royal Rumble 2026", "poster_path": "/rr.jpg", "release_date": "2026-01-31"});
    let named = ResponseTemplate::new(200).set_body_json(json!({ "results": [rumble] }));
    let query = wiremock::matchers::query_param("query", "Royal Rumble");
    Mock::given(path("/search/movie")).and(query).respond_with(named).mount(&server).await;
    let raw = ResponseTemplate::new(200).set_body_json(json!({ "tv_results": [{ "backdrop_path": "/rawb.jpg" }], "movie_results": [] }));
    Mock::given(path("/find/tt0185103")).respond_with(raw).mount(&server).await;
    let none = ResponseTemplate::new(200).set_body_json(json!({ "results": [] }));
    Mock::given(path("/search/movie")).respond_with(none).mount(&server).await;
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |config, hosts| {
        config.keys.tmdb = "key".into();
        (hosts.wikipedia, hosts.tmdb) = (server.uri(), server.uri());
    });

    let shows = row(&app, "wrestling-wwe-events").await.unwrap();
    let show = |id: &str| shows.iter().find(|show| show.id == id).unwrap();
    assert_eq!(show("wwe:2026-04-18").background, "https://image.tmdb.org/t/p/w1280/wmb.jpg");
    assert_eq!(show("wwe:2026-01-31").poster, "https://image.tmdb.org/t/p/w500/rr.jpg");
    assert!(shows.iter().all(|show| !show.poster.is_empty()));
    let weekly = row(&app, "wrestling-wwe-weekly").await.unwrap();
    assert_eq!((weekly.len(), weekly[0].background.as_str()), (3, "https://image.tmdb.org/t/p/w1280/rawb.jpg"));
    let target = Target { kind: Kind::Movie, id: "nxt:2026-03-07".into(), season: 0, episode: 0 };
    assert_eq!(title(&app, &target).await.unwrap().name, "WWE NXT Vengeance Day 2026");
}
