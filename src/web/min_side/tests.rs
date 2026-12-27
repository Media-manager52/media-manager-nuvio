use axum::{body::Body, http::Request};
use tower::ServiceExt;

use super::{page::danish_day, *};
use crate::model::{Candidate, Release, Viewer};

const NOW: i64 = 1_765_713_600; // 14 December 2025, 13:00 in Denmark

fn watched(id: &str, target: &str, title: &str, percent: u8, age: i64) -> Watched {
    Watched {
        id: id.into(),
        person_id: "liv".into(),
        target: target.into(),
        title_id: target.split(':').next().unwrap().into(),
        title: title.into(),
        indexer: "nzb".into(),
        release_name: format!("{title}.2013"),
        last_at: NOW - age,
        percent,
        ..Default::default()
    }
}

fn item(id: &str, kind: &str, name: &str) -> Item {
    Item { id: id.into(), r#type: kind.into(), name: name.into(), ..Default::default() }
}

fn liv() -> Person {
    Person { id: "liv".into(), name: "Liv".into(), profile: Profile::Kids, token: "secret".into(), ..Default::default() }
}

fn view(seen: Vec<Watched>) -> View {
    View {
        viewer: Viewer { person: liv(), base_url: "https://addon.test/secret".into(), address: String::new() },
        week: String::new(),
        show_code: false,
        playing: vec![],
        seen,
        reported: HashMap::new(),
        reports: Vec::new(),
        list: vec![],
        query: String::new(),
        results: vec![],
        said: None,
        now: NOW,
    }
}

fn form(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

#[test]
fn forms_from_other_sites_are_refused() {
    let own = "https://addon.test";
    for (name, value, want) in [
        ("origin", "http://addon.test", true),
        ("origin", "https://ADDON.test", true),
        ("referer", "https://addon.test/secret/min-side", true),
        ("sec-fetch-site", "same-origin", true),
        ("x-nothing", "", false),
        ("origin", "https://evil.example", false),
        ("origin", "https://addon.test.evil.example", false),
        ("origin", "https://addon.test:8443", false),
        ("origin", "null", false),
        ("sec-fetch-site", "same-site", false),
        ("sec-fetch-site", "cross-site", false),
        ("referer", "https://evil.example/x", false),
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "addon.test".parse().unwrap());
        headers.insert(name, value.parse().unwrap());
        assert_eq!(same_site(&headers, own), want, "{name}: {value}");
        // The proxy may give another Host; the public address still counts.
        headers.insert(header::HOST, "10.0.0.2:7000".parse().unwrap());
        assert_eq!(same_site(&headers, own), want, "{name}: {value} behind a proxy");
    }
}

#[test]
fn twenty_forms_in_ten_minutes() {
    let limits = Limits::default();
    assert!((0..20).all(|n| limits.allow("liv", NOW + n)));
    assert!(!limits.allow("liv", NOW + 599));
    assert!(limits.allow("far", NOW + 599));
    assert!(limits.allow("liv", NOW + 600));
}

#[test]
fn each_title_once_newest_first_and_only_what_fits() {
    let recent = vec![
        watched("1", "tt1", "Frost", 95, 3600),
        watched("2", "tt1", "Frost", 10, 3 * 3600),
        watched("3", "tt2:2:3", "Bluey", 40, 26 * 3600),
        watched("4", "tt3", "Voksenfilm", 40, 3600),
        watched("5", "tt4", "Gammel", 40, 40 * DAY),
        watched("6", "tt5", "", 40, 60),
    ];
    let seen = seen(recent, NOW, |target| target.id != "tt3");
    assert_eq!(seen.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), ["1", "3"]);
    let html = page(&view(seen));
    assert!(html.contains("Set · i dag") && html.contains("sæson 2, afsnit 3 · 40 % set · i går"), "{html}");
    let resume = html.split("Fortsæt hvor du slap").nth(1).unwrap().split("</section>").next().unwrap();
    assert!(resume.contains("Bluey") && !resume.contains("Frost"));
}

#[test]
fn own_playback_can_be_stopped() {
    let one = |key: &str, person: &str, target: &str| Playing {
        key: key.into(),
        person_id: person.into(),
        target: target.into(),
        title: format!("Titel {target}"),
        started_at: NOW,
        ..Default::default()
    };
    let all = vec![one("a", "liv", "tt1"), one("b", "far", "tt2"), one("c", "liv", "tt3")];
    let mut view = view(vec![]);
    view.playing = own_playing(all, "liv", |target| target.id != "tt3");
    let html = page(&view);
    assert!(html.contains("Titel tt1") && html.contains("I gang siden kl. 13:00") && html.contains(r#"name="id" value="a""#));
    assert!(html.contains("Ukendt titel") && html.contains(r#"value="c""#));
    assert!(!html.contains("Titel tt2") && !html.contains("Titel tt3") && !html.contains(r#"value="b""#));
}

#[test]
fn danish_days() {
    for (age, want) in [(0, "i dag"), (13 * 3600 + 1, "i går"), (2 * DAY, "12. dec."), (20 * DAY, "24. nov.")] {
        assert_eq!(danish_day(NOW - age, NOW), want);
    }
}

#[test]
fn everything_is_escaped() {
    let evil = r#""><script>alert('x')</script>"#;
    let mut seen = watched(evil, "tt1", evil, 40, 0);
    seen.poster = Some(format!("https://img.test/{evil}"));
    let mut other = item(evil, evil, evil);
    (other.release_info, other.poster) = (evil.into(), "javascript:alert(1)".into());
    let mut view = view(vec![seen, watched("known", "tt2", "Frost", 50, 0)]);
    view.viewer.person.name = evil.into();
    view.reported.insert(("known".into(), "Frost.2013".into()), evil.into());
    view.list = vec![other.clone()];
    view.results = vec![Item { id: "tt9".into(), ..other }];
    view.query = evil.into();
    view.said = Some(note(StatusCode::OK, evil));
    let html = page(&view);
    assert!(!html.contains("<script") && !html.contains("\"\">") && !html.contains("javascript:") && !html.contains("alert('"));
    assert!(html.contains("&quot;&gt;&lt;script&gt;alert(&#39;x&#39;)"));
}

#[test]
fn page_shows_the_persons_own_choices() {
    let mut view = view(vec![]);
    let person = &mut view.viewer.person;
    (person.device, person.dolby_vision, person.max_streams, person.expires_at) = ("hd".into(), Some(false), 2, Some(NOW));
    let html = page(&view);
    for want in [
        "Hej Liv",
        "Børn",
        r#"value="hd" selected"#,
        r#"value="no" selected"#,
        r#"value="" selected>Ingen krav"#,
        "2 ting ad gangen",
        "gæstepas. Det virker til 14.12. kl. 13:00",
        "https://addon.test/secret/manifest.json",
        "stremio://addon.test/secret/manifest.json",
        "Du har ikke set noget",
        "Listen er tom",
    ] {
        assert!(html.contains(want), "{want}");
    }
}

#[test]
fn only_known_choices_are_saved() {
    let good = form(&[("device", "4k"), ("dolby_vision", "yes"), ("language", "danish_audio")]);
    let saved = with_choices(&liv(), &good).unwrap();
    assert_eq!((saved.device.as_str(), saved.dolby_vision, saved.language.as_str()), ("4k", Some(true), "danish_audio"));
    assert_eq!((saved.profile, saved.token), (Profile::Kids, "secret".to_string()));
    for (name, value) in [("device", "8k"), ("dolby_vision", "true"), ("language", "en")] {
        let mut bad = good.clone();
        bad.insert(name.into(), value.into());
        assert_eq!(with_choices(&liv(), &bad), None, "{name}");
        bad.remove(name);
        assert_eq!(with_choices(&liv(), &bad), None, "{name} missing");
    }
}

#[test]
fn title_search_best_match_first() {
    let items = ["Den store Frost", "Frost 2", "Frost", "Frosten", "Bluey", "Ærlig frost"];
    let mut rows: Vec<Item> = items.iter().enumerate().map(|(n, name)| item(&format!("tt{n}"), "movie", name)).collect();
    rows.push(rows[2].clone());
    let catalogs = HashMap::from([("a".to_string(), rows.clone()), ("b".to_string(), rows)]);
    let names = |query: &str| find_titles(&catalogs, query, |i| i.name != "Frosten").into_iter().map(|i| i.name).collect::<Vec<_>>();
    assert_eq!(names("FROST"), ["Frost", "Frost 2", "Den store Frost", "Ærlig frost"]);
    assert_eq!(names("ærlig"), ["Ærlig frost"]);
}

fn prepare(app: &App, upload: &str, title_id: &str, name: &str, at: i64) {
    let sql = "INSERT INTO prepared VALUES(?1,0,0,?2,?3,'{}','/x',1,?4)";
    app.db.with(|c| c.execute(sql, params![upload, title_id, name, at])).unwrap();
}

fn measured(app: &App, upload: &str, audio: &[&str], subtitles: &[&str]) {
    let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
    let media = Measured { audio: list(audio), subtitles: list(subtitles), ..Default::default() };
    let sql = "INSERT INTO measured VALUES(?1,'','x',1,?2,1)";
    app.db.with(|c| c.execute(sql, params![upload, serde_json::to_string(&media).unwrap()])).unwrap();
}

fn avoided(app: &App) -> Vec<(String, String, i64)> {
    app.db
        .with(|c| {
            let mut rows = c.prepare("SELECT upload, title_id, until FROM avoid ORDER BY upload")?;
            rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect()
        })
        .unwrap()
}

fn send(app: &App, watched: &Watched, code: &str) -> Note {
    let category = CATEGORIES.iter().find(|(c, ..)| *c == code).unwrap();
    report(app, &liv(), watched, category, "Kun <engelsk>", NOW).unwrap()
}

#[test]
fn a_report_hides_only_this_upload_for_this_title() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let frost = watched("1", "tt1", "Frost", 40, 0);
    prepare(&app, "nzb|old", "tt1", "Frost.2013", 1);
    prepare(&app, "nzb|a", "tt1", "Frost.2013", 2);
    prepare(&app, "nzb2|b", "tt1", "Frost.2013", 3); // same name, other indexer
    prepare(&app, "nzb|c", "tt9", "Frost.2013", 4); // same name, other title
    let (status, text) = send(&app, &frost, "wrong_title");
    assert!(status.is_success() && text.contains("viser vi ikke den udgave"), "{text}");
    assert_eq!(avoided(&app), [("nzb|a".to_string(), "tt1".to_string(), NOW + 365 * DAY)]);
    let saved = problems(&app).unwrap();
    assert_eq!((saved.len(), saved[0].hidden, saved[0].category.as_str()), (1, true, "Forkert film eller afsnit"));
    assert_eq!((saved[0].message.as_str(), saved[0].release_name.as_str()), ("Kun <engelsk>", "Frost.2013"));
    // Once per playback, but the next upload of the same evening counts too.
    assert!(send(&app, &frost, "stutters").1.contains("allerede"));
    assert_eq!(problems(&app).unwrap().len(), 1);
    send(&app, &Watched { release_name: "Frost.Other".into(), ..frost }, "stutters");
    assert_eq!(problems(&app).unwrap().len(), 2);
}

#[test]
fn a_report_never_claims_more_than_it_did() {
    for (code, audio, subtitles, hidden, text) in [
        ("danish_audio", vec!["en"], vec!["da"], true, "viser vi ikke"),
        ("danish_audio", vec!["en", "da"], vec![], false, "danske lydspor"),
        ("wrong_language", vec!["da"], vec![], false, "danske lydspor"),
        ("danish_subtitles", vec!["da"], vec!["da"], false, "danske undertekster"),
        ("danish_subtitles", vec!["da"], vec!["en"], true, "viser vi ikke"),
        ("wont_start", vec!["da"], vec!["da"], true, "viser vi ikke"),
        ("other", vec![], vec![], false, "er gemt."),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        prepare(&app, "nzb|a", "tt1", "Frost.2013", 1);
        measured(&app, "nzb|a", &audio, &subtitles);
        measured(&app, "nzb2|b", &["da"], &["da"]);
        let (_, said) = send(&app, &watched("1", "tt1", "Frost", 40, 0), code);
        assert!(said.contains(text), "{code}: {said}");
        assert_eq!((avoided(&app).len() == 1, problems(&app).unwrap()[0].hidden), (hidden, hidden), "{code}");
    }
}

#[test]
fn uploads_that_never_got_prepared_and_files_without_an_upload() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let release = Release { indexer: "nzb".into(), guid: "g|1".into(), name: "Frost.2013".into(), ..Default::default() };
    let key = release.upload_key();
    let candidate = serde_json::to_string(&Candidate { release, ..Default::default() }).unwrap();
    let sql = "INSERT INTO choices VALUES('c','tt1','{}',?1,'',0,1)";
    app.db.with(|c| c.execute(sql, [&candidate])).unwrap();
    // From the old library, and without a title: nothing may be hidden.
    let library = Watched { indexer: String::new(), ..watched("1", "tt1", "Frost", 0, 0) };
    let untitled = Watched { title_id: String::new(), ..watched("2", "tt1", "Frost", 0, 0) };
    for one in [library, untitled] {
        assert!(send(&app, &one, "wont_start").1.ends_with("er gemt."));
    }
    assert!(avoided(&app).is_empty());
    send(&app, &watched("3", "tt1", "Frost", 0, 0), "wont_start");
    assert_eq!(avoided(&app), [(key, "tt1".to_string(), NOW + 7 * DAY)]);
}

#[test]
fn twenty_reports_a_day_and_damaged_reports_are_kept() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    for n in 0..20 {
        assert!(send(&app, &watched(&n.to_string(), "tt1", "Frost", 0, 0), "other").0.is_success());
    }
    assert_eq!(send(&app, &watched("20", "tt1", "Frost", 0, 0), "other").0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(problems(&app).unwrap().len(), 20);
    app.db.set_setting(PROBLEMS, &"not a list").unwrap();
    assert!(report(&app, &liv(), &watched("21", "tt1", "Frost", 0, 0), &CATEGORIES[0], "", NOW).is_err());
    assert_eq!(app.db.setting::<String>(PROBLEMS).unwrap().unwrap(), "not a list");
}

async fn ask(app: &App, method: &str, path: &str, origin: &str, body: &str) -> (StatusCode, HeaderMap, String) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "addon.test")
        .header("origin", origin)
        .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 9))))
        .body(Body::from(body.to_string()))
        .unwrap();
    let answer = crate::server::router(app.clone()).oneshot(request).await.unwrap();
    let (status, headers) = (answer.status(), answer.headers().clone());
    let body = axum::body::to_bytes(answer.into_body(), 1 << 20).await.unwrap();
    (status, headers, String::from_utf8_lossy(&body).into())
}

#[tokio::test]
async fn a_strangers_address_looks_like_no_page() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    for method in ["GET", "POST"] {
        let (status, headers, body) = ask(&app, method, "/stranger/min-side", "https://addon.test", "action=settings").await;
        assert_eq!((status, body.as_str()), (StatusCode::NOT_FOUND, ""));
        assert!(!headers.contains_key(header::CONTENT_SECURITY_POLICY));
    }
}

#[test]
fn saving_choices_never_changes_the_profile() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let teen = people::add(&app, "Maja", Profile::Teen, None).unwrap();
    // As on an `uden-unge` address.
    let mut shown = Person { profile: Profile::Kids, ..teen.clone() };
    let form = form(&[("device", "hd"), ("dolby_vision", "no"), ("language", "danish_audio")]);
    assert!(save_choices(&app, &mut shown, &form).0.is_success());
    let saved = people::by_token(&app, &teen.token).unwrap();
    assert_eq!((saved.profile, saved.device.as_str(), saved.dolby_vision), (Profile::Teen, "hd", Some(false)));
    assert_eq!((shown.profile, shown.device.as_str()), (Profile::Kids, "hd"));
    people::remove(&app, &teen.id).unwrap();
    assert!(!save_choices(&app, &mut shown, &form).0.is_success());
}

/// `/{token}/{*rest}` only answers GET, so 403 (not 405) means this page won.
#[tokio::test]
async fn the_page_wins_over_the_general_address() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    assert_eq!(ask(&app, "POST", "/secret/min-side", "https://evil.example", "").await.0, StatusCode::FORBIDDEN);
    assert_eq!(ask(&app, "POST", "/secret/other", "https://evil.example", "").await.0, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn the_whole_page() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let person = people::add(&app, "Liv", Profile::Main, None).unwrap();
    let far = people::add(&app, "Far", Profile::Main, None).unwrap();
    let now = db::now();
    for (id, owner, title) in [("h1", &person, "Frost"), ("h2", &far, "Hemmelig")] {
        let sql = "INSERT INTO history(id,person_id,person,target,title_id,title,started_at,last_at) VALUES(?1,?2,?3,'tt1','tt1',?4,?5,?5)";
        app.db.with(|c| c.execute(sql, params![id, owner.id, owner.name, title, now])).unwrap();
    }
    let (address, own) = (format!("/{}/min-side", person.token), "https://addon.test");
    let (status, headers, html) = ask(&app, "GET", &address, "", "").await;
    assert!(status.is_success() && html.contains("Hej Liv") && html.contains("Frost"), "{status}");
    assert!(!html.contains("Hemmelig") && !html.contains(&far.token));
    assert_eq!((&headers["referrer-policy"], &headers["cache-control"]), (&"same-origin".parse().unwrap(), &"no-store".parse().unwrap()));

    let save = "action=settings&device=hd&dolby_vision=no&language=danish_audio";
    assert_eq!(ask(&app, "POST", &address, "https://evil.example", save).await.0, StatusCode::FORBIDDEN);
    assert_eq!(people::by_token(&app, &person.token).unwrap().device, "");
    assert!(ask(&app, "POST", &address, own, save).await.2.contains("Gemt."));
    assert_eq!(people::by_token(&app, &person.token).unwrap().device, "hd");

    assert_eq!(ask(&app, "POST", &address, own, "action=report&id=h2&category=other").await.0, StatusCode::NOT_FOUND);
    assert!(ask(&app, "POST", &address, own, "action=report&id=h1&category=other").await.2.contains("Du har meldt: Andet"));
    assert_eq!(ask(&app, "POST", &address, own, "action=remove&id=tt1&kind=movie").await.0, StatusCode::NOT_FOUND);
    assert_eq!(ask(&app, "POST", &address, own, "action=stop&id=x").await.0, StatusCode::NOT_FOUND);
    assert_eq!(ask(&app, "POST", &address, own, "action=what").await.0, StatusCode::BAD_REQUEST);
    let catalog = data::Snapshot { catalogs: HashMap::from([("films".into(), vec![item("tt1", "movie", "Frost")])]), ..Default::default() };
    let file = folder.path().join("catalog-snapshot.json");
    std::fs::write(file, serde_json::to_vec(&catalog).unwrap()).unwrap();
    assert!(ask(&app, "GET", &format!("{address}?q=fro"), "", "").await.2.contains("Tilføj Frost"));
    assert!(ask(&app, "POST", &address, own, "action=add&id=tt1&kind=movie").await.2.contains("Frost er gemt på Min liste."));
    assert_eq!(ask(&app, "POST", &address, own, "action=add&id=tt2&kind=movie").await.0, StatusCode::NOT_FOUND);
    assert!(ask(&app, "POST", &address, own, "action=remove&id=tt1&kind=movie").await.2.contains("fjernet fra Min liste"));
}

#[test]
fn week_counts_repeats_only_for_this_profile_from_danish_monday() {
    // Monday 00:00 in Copenhagen after the clocks went forward.
    let start = chrono::DateTime::parse_from_rfc3339("2026-03-29T22:00:00Z").unwrap().timestamp();
    let w = Watched {
        person_id: "p".into(),
        target: "tt1234567".into(),
        title_id: "tt1234567".into(),
        title: "<Film>".into(),
        started_at: start,
        duration_seconds: 3600.0,
        percent: 50,
        ..Default::default()
    };
    let rows = [
        w.clone(),
        w.clone(),
        Watched { started_at: start - 1, ..w.clone() },
        Watched { started_at: start + 60, ..w.clone() },
        Watched { failure: "stopped".into(), ..w.clone() },
        Watched { person_id: "q".into(), ..w },
    ];
    let html = page::week(&rows, "p", start, |_| true);
    assert!(html.contains("&lt;Film&gt; · 2 gange") && html.contains("1 t 0 min"));
    assert!(page::week(&rows, "p", start, |_| false).is_empty());
}

#[test]
fn another_episode_cannot_override_a_language_report() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    prepare(&app, "nzb|pack", "tt1", "Frost.2013", 1);
    prepare(&app, "nzb|different", "tt1", "Frost.2013", 2);
    measured(&app, "nzb|pack", &["da"], &[]);
    app.db
        .with(|c| {
            c.execute_batch(
                "UPDATE prepared SET season=1,episode=CASE upload WHEN 'nzb|pack' THEN 2 ELSE 1 END;
      UPDATE measured SET part='S01E01'",
            )
        })
        .unwrap();
    let (_, msg) = send(&app, &watched("1", "tt1:1:2", "Frost", 40, 0), "danish_audio");
    assert!(!msg.contains("Filen har dansk tale"));
    assert_eq!(avoided(&app)[0].0, "nzb|pack");
}
