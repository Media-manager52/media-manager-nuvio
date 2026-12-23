use std::{cell::RefCell, collections::HashMap};

use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path, query_param},
};

use super::*;

const NZB: &str = r#"<?xml version="1.0" encoding="iso-8859-1"?><!DOCTYPE nzb PUBLIC "-//newzBin//DTD NZB 1.1//EN" "http://www.newzbin.com/DTD/nzb/nzb-1.1.dtd"><nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><head><meta type="password">package-password</meta></head><file subject="&quot;video.rar&quot; yEnc"><groups><group>alt.binaries.test</group></groups><segments><segment bytes="12" number="1">message@test</segment></segments></file></nzb>"#;

fn title(name: &str, year: u16) -> Title {
    Title { name: name.into(), year, ..Default::default() }
}

fn film() -> Target {
    Target { kind: Kind::Movie, id: "tt1".into(), season: 0, episode: 0 }
}

fn episode(season: u16, episode: u16) -> Target {
    Target { kind: Kind::Series, id: "tt1".into(), season, episode }
}

fn indexer(url: &str) -> Indexer {
    Indexer {
        name: "OldBoys".into(),
        kind: "oldboys".into(),
        url: url.into(),
        api_key: "api-secret".into(),
        password: "pid/secret".into(),
        ..Default::default()
    }
}

fn texts(plan: &[Query]) -> Vec<String> {
    plan.iter().map(|q| format!("{}/{}", q.text, q.page)).collect()
}

#[test]
fn film_questions() {
    let first = |t: &Title| texts(&query::plan(&film(), t)).first().cloned().unwrap_or_default();
    assert_eq!(first(&title("The Matrix", 1999)), "The Matrix 1999/1");
    assert_eq!(first(&title("The Matrix", 0)), "The Matrix/1");
    assert_eq!(first(&title("\"That's Awesome!\": The Story", 2020)), "Thats Awesome The Story 2020/1");

    let mut ghibli = title("千と千尋の神隠し", 2001);
    ghibli.english_name = Some("Spirited Away".into());
    ghibli.danish_name = Some("Chihiro og heksene".into());
    assert_eq!(
        texts(&query::plan(&film(), &ghibli)),
        ["Spirited Away 2001/1", "Spirited Away 2001/2", "Spirited Away 2001/3", "Spirited Away 2001/4"]
            .into_iter()
            .chain(["Chihiro og heksene 2001/1", "Chihiro og heksene 2001/2", "Chihiro og heksene 2001/3", "Chihiro og heksene 2001/4"])
            .collect::<Vec<_>>()
    );
}

#[test]
fn danish_letters_are_asked_for_both_ways() {
    for (name, want) in [
        ("Forræder: Under kutten", vec!["Forraeder Under kutten"]),
        ("80 års fødselsdagen", vec!["80 aars foedselsdagen", "80 ars fodselsdagen"]),
        ("Chat - En film om Rasmus Søndergaard", vec!["Chat En film om Rasmus Soendergaard", "Chat En film om Rasmus Sondergaard"]),
        ("Mikkel Klint Thorius: 100% Måske", vec!["Mikkel Klint Thorius 100 Maaske", "Mikkel Klint Thorius 100 Maske"]),
        ("Amélie", vec!["Amelie"]),
        ("Klar Til Krig?", vec!["Klar Til Krig"]),
    ] {
        let got: Vec<String> = query::plan(&film(), &title(name, 0)).into_iter().filter(|q| q.page == 1).map(|q| q.text).collect();
        assert_eq!(got, want, "{name}");
    }
}

#[test]
fn series_questions() {
    let mut show = title("Operation X", 2004);
    show.english_name = Some("Operation Ten".into());
    show.aired_at = Some("2026-06-09T22:30:00Z".into());
    let plan = query::plan(&episode(23, 2), &show);
    assert!(plan.iter().all(|q| q.category == 2));
    assert_eq!(
        texts(&plan),
        [
            "Operation X/1",
            "Operation X S23/1",
            "Operation X S23E02/1",
            "Operation Ten S23/1",
            "Operation X 2026/1",
            "Operation X 2026 06 10/1",
            "Operation X/2",
            "Operation X/3",
            "Operation X/4"
        ]
    );
}

#[test]
fn a_whole_answer_covers_narrower_questions() {
    for (seen, other, want) in [
        ("SEAL Team", "seal team S01", true),
        ("SEAL Team S01", "SEAL Team S01E05", true),
        ("SEAL Team S01", "SEAL Team S010", false),
        ("SEAL Team S01", "SEAL Team S02E05", false),
        ("SEAL Team S01", "SEAL Team 2017", false),
        ("It 2017", "Bitter 2017", false),
        ("SEAL Team", "Team", false),
    ] {
        let q = |text: &str| Query { text: text.into(), category: 2, page: 1 };
        assert_eq!(q(seen).covers(&q(other)), want, "{seen} / {other}");
    }
}

#[test]
fn never_sport() {
    let event = |id: &str| Target { id: id.into(), ..film() };
    for (target, name) in [
        (event("ufc:2026-11-21"), "Fight Night"),
        (event("boxing:2026-10-31"), "Canelo Álvarez vs. Christian Mbilli"),
        (event("wrestling:x"), "Full Gear"),
        (film(), "UFC 300"),
        (film(), "WWE WrestleMania 41"),
        (film(), "WrestleMania 42"),
        (episode(2025, 1), "WWE Raw"),
    ] {
        assert!(query::sport(&target, &title(name, 2025)), "{name}");
    }
    for name in ["Frozen", "Fight Club", "Raw", "Badehotellet"] {
        assert!(!query::sport(&film(), &title(name, 2013)), "{name}");
    }
    let mut other = title("Fight Night 100", 2024);
    other.original_name = Some("UFC Fight Night 100".into());
    assert!(query::sport(&film(), &other));
}

#[test]
fn danish_names() {
    for (name, want) in [
        ("Frozen.2013.NORDiC.ENG.1080p.WEB-DL.H.264-GRP", true),
        ("Frozen.2013.ENG.DK.Bluray.1080p.DTS-HD.MA.7.1-GRP", true),
        ("Frozen.2013.DK.ENG.1080p.BluRay.x264.HYBRiD", true),
        ("Example.2020.DANiSH.1080p.WEB.H264-GRP", true),
        ("Example.2020.DKsubs.720p.BluRay.x264-GRP", true),
        ("Example 2020 DK 1080p", true),
        ("Frozen.2013.MultiSubs.2160p.MA.WEB-DL.TrueHD.Atmos.7.1.H.265-GRP", false),
        ("Frozen.2013.Multi.2160p.DSNP.WEB-DL.DDP.5.1.HDR10.H.265-GRP", false),
        ("DKNY.Story.2020.1080p.WEB.H264-GRP", false),
        ("Example.2020.1080p.WEB.H264-DKZ", false),
        ("Example.2020.1080p.WEB.H264-DK", false),
        ("Æ.DKØ.2020.1080p", false),
    ] {
        assert_eq!(answer::danish(name), want, "{name}");
    }
}

#[test]
fn rows_keep_only_what_oldboys_said() {
    let row = |id: Value, name: &str, category: u8| json!({"id": id, "attributes": {"name": name, "category_id": category}});
    let body = json!({"data": [
        {"id": "198540", "attributes": {"name": "Operation.X.S2026E01.DANiSH.1080p.WEB-DL", "category_id": 2, "size": null, "imdb_id": "0000000",
            "tvdb_id": 0, "details_link": "https://evil.invalid/?key=api-secret", "media_info": null}},
        row(json!(12), "Foreign.Show.S01E01.DANiSH", 1),
        {"id": 13, "attributes": {"name": "Law.&amp;.Order.S01E01.NORDiC", "category_id": "2", "size": "1234", "imdb_id": "tt0098844", "tmdb_id": 549,
            "created_at": "2026-06-10T12:00:00.000000Z"}},
        row(json!(13), "Law.Again.S01E01.NORDiC", 2),
        row(json!("../14"), "Bad.Id.S01E01.NORDiC", 2),
        row(json!(15), "English.Show.S01E01.1080p", 2),
        row(json!(16), "Leak.api-secret.S01E01.NORDiC", 2),
        {"id": 17}
    ]});
    let page = answer::read(body.to_string().as_bytes(), &indexer(""), 2).unwrap();
    assert!(!page.full);
    let want = [
        Release {
            indexer: "OldBoys".into(),
            guid: "198540".into(),
            name: "Operation.X.S2026E01.DANiSH.1080p.WEB-DL".into(),
            ..Default::default()
        },
        Release {
            indexer: "OldBoys".into(),
            guid: "13".into(),
            name: "Law.&.Order.S01E01.NORDiC".into(),
            size: 1234,
            published: 1_781_092_800,
            imdb: Some("tt0098844".into()),
            tmdb: Some(549),
            ..Default::default()
        },
    ];
    assert_eq!(page.rows, want);
    for body in ["<html>login</html>", r#"{"data":null}"#, r#"{"data":{}}"#, "{}"] {
        assert!(answer::read(body.as_bytes(), &indexer(""), 2).is_err(), "{body}");
    }
    // Rows that are left out still fill the page.
    let other: Vec<Value> = (1..=answer::PAGE_SIZE).map(|n| row(json!(n), "English.Show.S01E01", 2)).collect();
    let page = answer::read(json!({"data": other}).to_string().as_bytes(), &indexer(""), 2).unwrap();
    assert!(page.full && page.rows.is_empty());
}

#[test]
fn nzb_check() {
    assert!(answer::check_nzb(NZB.as_bytes()).is_ok());
    for bad in [
        "",
        "<html><body>login</body></html>",
        "{\"error\":\"limit\"}",
        "<nzb></nzb>",
        "<nzb><file><segments></segments></file></nzb>",
        "<nzb><file><segments><segment bytes=\"1\" number=\"1\"/></segments></file></nzb>",
        &NZB[..NZB.len() - 6],
        &NZB[..NZB.len() - 40],
        &format!("{NZB}<nzb/>"),
    ] {
        assert!(answer::check_nzb(bad.as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn download_address_takes_only_a_number() {
    let site = indexer("https://oldboys.test/");
    assert_eq!(download_address(&site, "198540").unwrap().as_str(), "https://oldboys.test/nzbs/download/198540.pid%2Fsecret");
    assert_eq!(download_address(&indexer(""), "1").unwrap().host_str(), Some("oldboys.pw"));
    for id in ["https://evil.invalid/123", "../123", "123.key", "0", "-2", "123?key=x", ""] {
        let error = format!("{:#}", download_address(&site, id).unwrap_err());
        assert!(!error.contains("secret"), "{id}");
    }
}

type Walked = Result<(Vec<Release>, Option<Query>)>;

/// Plays `answers` (question -> names; 25 names make a full page) and gives
/// the names found, where to read on, and what was asked.
fn play(target: &Target, title: &Title, hurry: bool, answers: &[(&str, Vec<String>)], hit: &str) -> (Walked, Vec<String>) {
    let answers: HashMap<&str, &Vec<String>> = answers.iter().map(|(q, names)| (*q, names)).collect();
    let asked = RefCell::new(Vec::new());
    let ask = |q: Query| {
        let question = format!("{}/{}", q.text, q.page);
        let page = answers.get(question.as_str()).map(|names| Page {
            rows: names
                .iter()
                .enumerate()
                .map(|(n, name)| Release { guid: format!("{question}{n}"), name: name.clone(), ..Default::default() })
                .collect(),
            full: names.len() >= answer::PAGE_SIZE,
        });
        asked.borrow_mut().push(question);
        async move { page.context("unexpected question") }
    };
    let found =
        futures::executor::block_on(walk(&query::plan(target, title), target.kind, hurry, |_| false, ask, |r| r.name.contains(hit)));
    (found, asked.into_inner())
}

fn crowd(name: &str) -> Vec<String> {
    vec![name.into(); answer::PAGE_SIZE]
}

#[test]
fn a_series_is_narrowed_only_when_the_page_is_full() {
    let show = title("Robinson Ekspeditionen", 1998);
    let late = || crowd("Robinson.Ekspeditionen.S27E19.DANiSH.720p.WEB-DL");
    let answers = [
        ("Robinson Ekspeditionen/1", late()),
        ("Robinson Ekspeditionen S13/1", vec!["Robinson.Ekspeditionen.S13.DANiSH.480p.SDTV.XViD.MP3-P2P".into()]),
        ("Robinson Ekspeditionen S27/1", late()),
        ("Robinson Ekspeditionen S27E01/1", vec!["Robinson.Ekspeditionen.S27E01.DANiSH.1080p.WEB-DL".into()]),
        ("Robinson Ekspeditionen S02/1", vec![]),
        ("Robinson Ekspeditionen/2", late()),
        ("Robinson Ekspeditionen/3", vec!["Robinson.Ekspeditionen.S2.E1.DANiSH".into()]),
    ];
    for (wanted, hit, requests) in [
        (episode(27, 19), "S27E19", 1),
        (episode(13, 4), "S13.", 2),
        (episode(27, 1), "S27E01", 3),
        // S02 came back whole, so S02E01 is not asked.
        (episode(2, 1), "S2.E1", 4),
        // Page three was the last one.
        (episode(2, 9), "nothing", 4),
    ] {
        let (found, asked) = play(&wanted, &show, true, &answers, hit);
        assert_eq!(asked.len(), requests, "{asked:?}");
        assert_eq!(found.unwrap().0.iter().any(|r| r.name.contains(hit)), hit != "nothing");
    }
}

#[test]
fn another_name_is_asked_only_when_the_first_gives_nothing() {
    let mut show = title("Original", 2020);
    show.danish_name = Some("Forræder".into());
    let answers = [("Original/1", vec![]), ("Forraeder S01/1", vec!["Forraeder.S01.E01.DANISH".into()])];
    let (found, asked) = play(&episode(1, 1), &show, true, &answers, "S01.E01");
    assert_eq!((found.unwrap().0.len(), asked.len()), (1, 2));

    // "Frozen 2013" already gave every "Frozen ... 2013".
    let mut frozen = title("Frozen", 2013);
    frozen.english_name = Some("Frozen: The Movie".into());
    let (found, asked) = play(&film(), &frozen, true, &[("Frozen 2013/1", vec![])], "x");
    assert_eq!((found.unwrap().0.len(), asked.len()), (0, 1));
}

#[test]
fn a_waiting_viewer_gets_the_first_page_of_a_film() {
    let film_title = title("Example", 2020);
    let row = || crowd("Example.2020.1080p.WEB-DL.DANiSH");
    let answers = [("Example 2020/1", row()), ("Example 2020/2", vec!["Example.2020.720p.DANiSH".into()])];
    let (found, asked) = play(&film(), &film_title, true, &answers, "Example");
    let (rows, rest) = found.unwrap();
    assert_eq!((rows.len(), asked.len()), (25, 1));
    assert_eq!(rest.map(|q| q.page), Some(2));

    // Nobody waits: every page, and a short one is the last.
    let (found, asked) = play(&film(), &film_title, false, &answers, "Example");
    assert_eq!((found.unwrap().0.len(), asked.len()), (26, 2));

    // At most four pages.
    let full: Vec<(&str, Vec<String>)> =
        ["Example 2020/1", "Example 2020/2", "Example 2020/3", "Example 2020/4"].into_iter().map(|q| (q, row())).collect();
    assert_eq!(play(&film(), &film_title, false, &full, "Example").1.len(), 4);
}

#[test]
fn a_failure_is_not_an_empty_answer() {
    assert!(play(&film(), &title("Example", 2020), true, &[], "x").0.is_err());
    // What was found before a later page failed is still shown.
    let answers = [("Example 2020/1", crowd("Example.2020.DANiSH"))];
    assert_eq!(play(&film(), &title("Example", 2020), false, &answers, "Example").0.unwrap().0.len(), 25);
}

#[test]
fn kept_pages_expire_and_stay_few() {
    let state = State::default();
    let keep = |key: &str, until: Instant| {
        let _ = state.cell(key.into()).set(Kept { page: Page::default(), until });
    };
    let now = Instant::now();
    keep("old", now);
    keep("new", now + KEEP);
    assert!(state.kept("old").is_none() && state.kept("new").is_some());
    assert!(!state.cell("old".into()).initialized() && state.cell("new".into()).initialized());
    for n in 0..MAX_KEPT * 2 {
        keep(&n.to_string(), now + KEEP);
    }
    assert!(state.pages.lock().unwrap().len() <= MAX_KEPT);
}

fn app(folder: &tempfile::TempDir) -> App {
    App::test(folder.path(), |_, _| {})
}

#[tokio::test]
async fn requests_carry_the_token_and_failures_hide_it() {
    let folder = tempfile::tempdir().unwrap();
    let app = app(&folder);
    let server = MockServer::start().await;
    let site = indexer(&server.uri());
    Mock::given(method("GET"))
        .and(path("/api/nzbs/filter"))
        .and(query_param("name", "Operation X S2026"))
        .and(query_param("categories[]", "2"))
        .and(query_param("page", "3"))
        .and(header("authorization", "Bearer api-secret"))
        .respond_with(ResponseTemplate::new(200).set_body_string("0123456789"))
        .expect(2)
        .mount(&server)
        .await;
    let ask = || Query { text: "Operation X S2026".into(), category: 2, page: 3 }.address(&site.url).unwrap();
    assert_eq!(send(&app, &site, ask(), 10).await.unwrap(), b"0123456789");
    assert!(send(&app, &site, ask(), 9).await.unwrap_err().error.to_string().contains("too large"));

    for (id, status, wait, pause) in [
        ("1", 302, None, None),
        ("2", 401, None, Some(LONGEST_PAUSE)),
        ("3", 403, None, Some(LONGEST_PAUSE)),
        ("4", 404, None, None),
        ("5", 429, Some("17"), Some(17)),
        ("6", 429, Some("99999999"), Some(LONGEST_PAUSE)),
        ("7", 503, Some("0"), Some(60)),
        ("8", 500, None, None),
    ] {
        let mut answer = ResponseTemplate::new(status)
            .set_body_string("api-secret")
            .insert_header("location", format!("{}/elsewhere/pid%2Fsecret", server.uri()));
        if let Some(wait) = wait {
            answer = answer.insert_header("retry-after", wait);
        }
        Mock::given(path(format!("/nzbs/download/{id}.pid%2Fsecret"))).respond_with(answer).expect(1).mount(&server).await;
        let failure = send(&app, &site, download_address(&site, id).unwrap(), 100).await.unwrap_err();
        let text = format!("{:#}", failure.error);
        assert_eq!(failure.pause, pause, "{status}");
        assert!(text.contains(&status.to_string()) && !text.contains("secret"), "{text}");
    }
    let nowhere = indexer("http://127.0.0.1:9");
    let failure = send(&app, &nowhere, download_address(&nowhere, "1").unwrap(), 100).await.unwrap_err();
    assert!(!format!("{:#}", failure.error).contains("secret"), "{:#}", failure.error);
}

#[tokio::test]
async fn sport_and_missing_keys_ask_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let app = app(&folder);
    let event = Target { id: "ufc:2026-11-21".into(), ..film() };
    assert!(search(&app, &indexer("http://127.0.0.1:9"), &event, &title("UFC 322", 2026), false).await.unwrap().is_empty());
    let site = Indexer { password: String::new(), ..indexer("http://127.0.0.1:9") };
    assert!(search(&app, &site, &film(), &title("Example", 2020), false).await.is_err());
}

fn rows(count: usize, page: usize) -> Value {
    let row = |n| json!({"id": page * 100 + n, "attributes": {"name": format!("Example.2020.1080p.WEB-DL.DANiSH-P{page}R{n}"), "category_id": 1}});
    json!({"data": (0..count).map(row).collect::<Vec<_>>()})
}

#[tokio::test]
#[ignore = "needs budget, names and matching"]
async fn the_other_pages_arrive_for_the_next_viewer() {
    let folder = tempfile::tempdir().unwrap();
    let app = app(&folder);
    let server = MockServer::start().await;
    for (page, count) in [(1, 25), (2, 7)] {
        Mock::given(path("/api/nzbs/filter"))
            .and(query_param("page", page.to_string()))
            .respond_with(ResponseTemplate::new(200).set_body_json(rows(count, page)))
            .expect(1)
            .mount(&server)
            .await;
    }
    let (site, target, film_title) = (indexer(&server.uri()), film(), title("Example", 2020));
    let ask = || search(&app, &site, &target, &film_title, false);
    let (one, two) = tokio::join!(ask(), ask());
    assert!(one.unwrap().len() >= 25 && two.unwrap().len() >= 25);
    let deadline = Instant::now() + Duration::from_secs(10);
    while unfinished(&app, &site, &target, &film_title) {
        assert!(Instant::now() < deadline, "the second page never arrived");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(ask().await.unwrap().len(), 32);
}

#[tokio::test]
#[ignore = "needs budget"]
async fn download_gives_the_file_unchanged() {
    let folder = tempfile::tempdir().unwrap();
    let app = app(&folder);
    let server = MockServer::start().await;
    let site = indexer(&server.uri());
    for (id, body) in [("198540", NZB), ("198541", "<html>login</html>")] {
        Mock::given(path(format!("/nzbs/download/{id}.pid%2Fsecret")))
            .and(header("authorization", "Bearer api-secret"))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .expect(1)
            .mount(&server)
            .await;
    }
    let release = |id: &str| Release { guid: id.into(), ..Default::default() };
    assert_eq!(download(&app, &site, &release("198540"), false).await.unwrap(), NZB.as_bytes());
    assert!(download(&app, &site, &release("198541"), false).await.is_err());
}
