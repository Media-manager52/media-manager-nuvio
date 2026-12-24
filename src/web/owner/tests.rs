use axum::{body::Body, http::Request};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::{health::*, *};
use crate::{
    playback::{history::Watched, live::Playing},
    web::min_side::{Problem, problems as reported},
};

const PASSWORD: &str = "test-password-test-password-test";
const OURS: (&str, &str) = ("sec-fetch-site", "same-origin");

struct Site(App, Router, tempfile::TempDir);

struct Answer {
    status: u16,
    headers: HeaderMap,
    text: String,
}

impl Answer {
    fn head(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |v| v.to_str().unwrap())
    }
}

impl Site {
    fn new() -> Site {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        Site(app.clone(), crate::server::router(app), folder)
    }

    async fn ask(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Answer {
        let mut request = Request::builder().method(method).uri(path).extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5000))));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let answer = self.1.clone().oneshot(request.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        let (parts, body) = answer.into_parts();
        let text = String::from_utf8(axum::body::to_bytes(body, 1 << 20).await.unwrap().to_vec()).unwrap();
        Answer { status: parts.status.as_u16(), headers: parts.headers, text }
    }

    async fn log_in(&self) -> String {
        let answer = self.ask("POST", "/admin/login", &[OURS], &format!("password={PASSWORD}")).await;
        assert_eq!((answer.status, answer.head("location")), (303, "/admin"));
        answer.head("set-cookie").split(';').next().unwrap().to_string()
    }
}

#[tokio::test]
async fn the_door() {
    let site = Site::new();
    for path in ["/admin", "/admin/", "/admin/personer", "/admin/drift", "/admin/ukendt"] {
        let answer = site.ask("GET", path, &[], "").await;
        assert_eq!((answer.status, answer.head("location")), (303, "/admin/login"), "{path}");
    }
    let door = site.ask("GET", "/admin/login", &[], "").await;
    assert_eq!((door.status, door.head("x-frame-options"), door.head("cache-control")), (200, "DENY", "no-store"));
    let rules = door.head("content-security-policy");
    assert!(rules.starts_with("default-src 'none'") && !rules.contains("unsafe"), "{rules}");
    let nonce = rules.split("'nonce-").nth(1).unwrap().split('\'').next().unwrap();
    assert!(door.text.contains(&format!("<style nonce=\"{nonce}\">")));

    let wrong = site.ask("POST", "/admin/login", &[OURS], "password=nej").await;
    assert_eq!((wrong.status, wrong.head("set-cookie")), (401, ""));

    let answer = site.ask("POST", "/admin/login", &[OURS], &format!("password={PASSWORD}")).await;
    let cookie = answer.head("set-cookie");
    for part in ["HttpOnly", "Secure", "SameSite=Strict", "Path=/admin"] {
        assert!(cookie.contains(part), "{cookie}");
    }
    let cookie = cookie.split(';').next().unwrap();
    let saved = site.0.db.setting::<Value>(SESSIONS).unwrap().unwrap().to_string();
    assert!(!saved.contains(cookie.split('=').nth(1).unwrap()), "only the hash is saved");
    assert_eq!(site.ask("GET", "/admin/personer", &[("cookie", cookie)], "").await.status, 200);
    assert_eq!(site.ask("GET", "/admin/ukendt", &[("cookie", cookie)], "").await.status, 404);
    assert_eq!(site.ask("GET", "/admin/personer", &[("cookie", "mm_admin=0000")], "").await.status, 303);

    // A link from another site leaves the strict cookie behind: load once more.
    let linked = site.ask("GET", "/admin", &[("sec-fetch-site", "cross-site")], "").await;
    assert!(linked.status == 200 && linked.text.contains("http-equiv=\"refresh\""));

    site.ask("POST", "/admin/logout", &[OURS, ("cookie", cookie)], "").await;
    assert_eq!(site.ask("GET", "/admin/personer", &[("cookie", cookie)], "").await.status, 303);
}

/// Both addresses reach the same port; Cosmos' key belongs to the private one.
#[test]
fn the_key_from_cosmos_opens_nothing_on_the_public_address() {
    let site = Site::new();
    for (headers, public) in [
        (&[("host", "addon.test")][..], true),
        (&[("host", "ADDON.test:443")], true),
        (&[("host", "mm:7000"), ("x-forwarded-host", "addon.test")], true),
        (&[("host", "admin.test"), ("x-forwarded-host", "admin.test, addon.test")], true),
        (&[("host", "admin.test")], false),
        (&[("host", "admin.addon.test"), ("x-forwarded-host", "admin.addon.test")], false),
        (&[("host", "127.0.0.1:7000")], false),
    ] {
        let headers = headers.iter().map(|(n, v)| (header::HeaderName::from_static(n), v.parse().unwrap())).collect();
        assert_eq!(on_public_address(&site.0, &headers), public, "{headers:?}");
    }
}

#[tokio::test]
async fn an_old_session_ends() {
    let site = Site::new();
    let cookie = site.log_in().await;
    let mut all = sessions(&site.0);
    all[0].until = now() - 1;
    site.0.db.set_setting(SESSIONS, &all).unwrap();
    assert_eq!(site.ask("GET", "/admin/personer", &[("cookie", &cookie)], "").await.status, 303);
}

#[tokio::test]
async fn guesses_slow_down() {
    let site = Site::new();
    let from = |address| [OURS, ("x-forwarded-for", address)];
    for _ in 0..5 {
        assert_eq!(site.ask("POST", "/admin/login", &from("198.51.100.7"), "password=nej").await.status, 401);
    }
    let right = format!("password={PASSWORD}");
    assert_eq!(site.ask("POST", "/admin/login", &from("198.51.100.7"), &right).await.status, 429);
    assert_eq!(site.ask("POST", "/admin/login", &from("198.51.100.8"), &right).await.status, 303, "the owner is not locked out by others");
    assert_eq!([4, 5, 6, 9, 10, 99].map(wait_after), [0, 30, 60, 480, 900, 900]);
}

#[tokio::test]
async fn writes_from_elsewhere_are_refused() {
    let site = Site::new();
    let cookie = site.log_in().await;
    for (headers, ok) in [
        (vec![], false),
        (vec![("sec-fetch-site", "cross-site")], false),
        (vec![("sec-fetch-site", "same-site")], false),
        (vec![("sec-fetch-site", "none")], false),
        (vec![("origin", "https://evil.test")], false),
        (vec![("origin", "null")], false),
        (vec![OURS, ("origin", "https://evil.test")], false),
        (vec![OURS], true),
        (vec![("origin", "https://addon.test")], true),
        (vec![("origin", "http://10.0.0.5:7000"), ("host", "10.0.0.5:7000")], true),
    ] {
        let mut all = vec![("cookie", cookie.as_str())];
        all.extend(&headers);
        let answer = site.ask("POST", "/admin/job/backup", &all, "").await;
        assert_eq!(answer.status, if ok { 303 } else { 403 }, "{headers:?}");
    }
    assert_eq!(site.0.db.setting::<Value>("job:backup").unwrap().unwrap()["asked"], true);
    assert_eq!(site.ask("POST", "/admin/job/andet", &[OURS, ("cookie", &cookie)], "").await.status, 404);
    assert_eq!(site.ask("POST", "/admin/job/backup", &[OURS], "").await.head("location"), "/admin/login");
}

#[tokio::test]
async fn a_person_from_start_to_end() {
    let site = Site::new();
    let cookie = site.log_in().await;
    let head = [OURS, ("cookie", cookie.as_str())];
    let made = site.ask("POST", "/admin/personer", &head, "name=Liv+%3Cb%3E&profile=teen&guest=48").await;
    let liv = people::all(&site.0).unwrap().remove(0);
    assert_eq!(made.head("location"), format!("/admin/personer/{}?ok=oprettet", liv.id));
    assert!(liv.expires_at.is_some_and(|end| (end - now() - 48 * 3600).abs() < 60));

    let path = format!("/admin/personer/{}", liv.id);
    let shown = site.ask("GET", &path, &head, "").await.text;
    assert!(shown.contains("Liv &lt;b&gt;") && !shown.contains("<b>"));
    assert!(shown.contains(&format!("https://addon.test/{}/manifest.json", liv.token)));
    let list = site.ask("GET", "/admin/personer", &head, "").await.text;
    assert!(list.contains("Liv &lt;b&gt;") && !list.contains(&liv.token), "addresses stay on the person's own page");

    let same_name = site.ask("POST", "/admin/personer", &head, "name=liv+%3CB%3E&profile=kids&guest=").await;
    assert!(same_name.status == 422 && same_name.text.contains("Der er allerede en person med det navn."));
    assert_eq!(site.ask("POST", "/admin/personer", &head, "name=Bo&profile=admin").await.status, 422, "never an adult by mistake");

    let form = "name=Liv&profile=kids&dolby_vision=ja&language=danish_audio&max_streams=2&expires=";
    assert_eq!(site.ask("POST", &path, &head, form).await.status, 303);
    let saved = people::all(&site.0).unwrap().remove(0);
    let want = Person {
        name: "Liv".into(),
        profile: Profile::Kids,
        dolby_vision: Some(true),
        language: "danish_audio".into(),
        max_streams: 2,
        expires_at: None,
        ..liv.clone()
    };
    assert_eq!(saved, want);

    site.ask("POST", &format!("{path}/ny-adresse"), &head, "").await;
    assert_ne!(people::all(&site.0).unwrap()[0].token, liv.token);
    assert_eq!(site.ask("POST", &format!("{path}/fjern"), &head, "").await.head("location"), "/admin/personer?ok=fjernet");
    assert!(people::all(&site.0).unwrap().is_empty());
    assert_eq!(site.ask("GET", &path, &head, "").await.status, 404);
}

#[test]
fn the_guest_date() {
    // 14:00 on 26 December in Denmark.
    let end = "2026-12-26T13:00:00Z".parse::<chrono::DateTime<chrono::Utc>>().unwrap().timestamp();
    let last_second = "2027-06-30T21:59:59Z".parse::<chrono::DateTime<chrono::Utc>>().unwrap().timestamp();
    for (sent, want) in [("2026-12-26", Some(end)), ("", None), ("2027-06-30", Some(last_second))] {
        let mut person = Person { expires_at: Some(end), ..Default::default() };
        change(&mut person, &Form::from([("expires".into(), sent.into())])).unwrap();
        assert_eq!(person.expires_at, want, "{sent}");
    }
    assert!(change(&mut Person::default(), &Form::from([("expires".into(), "i morgen".into())])).is_err());
}

#[test]
fn what_a_job_says() {
    let now = "2026-12-23T09:00:00Z".parse::<chrono::DateTime<chrono::Utc>>().unwrap().timestamp();
    let night = now - 6 * 3600;
    let restarted = now - 3600;
    for (name, time, saved, level, text) in [
        (1, "03:45", json!(null), Level::Note, "Har ikke kørt endnu. Kører hver nat kl. 03.45."),
        (1, "03:45", json!({"started_at": now}), Level::Note, "Har ikke kørt endnu. Kører hver nat kl. 03.45."),
        (1, "", json!({"started_at": now}), Level::Note, "Slået fra."),
        (1, "03:45", json!({"started_at": now - 60, "running": true}), Level::Good, "I gang siden kl. 09.59."),
        (1, "03:45", json!({"started_at": night, "running": true}), Level::Bad, "Blev afbrudt af en genstart i dag kl. 04.00."),
        (
            0,
            "03:15",
            json!({"started_at": night, "finished_at": night + 60, "ok": false, "error": "disk"}),
            Level::Bad,
            "Mislykkedes i dag kl. 04.01.",
        ),
        (0, "03:15", json!({"started_at": night, "ok": true, "report": "a.tar"}), Level::Good, "Færdig i dag kl. 04.00. Gemt."),
        (0, "03:15", json!({"started_at": now - 40 * 3600, "ok": true}), Level::Bad, "Har ikke kørt siden 21. december kl. 18.00."),
        (
            1,
            "03:45",
            json!({"started_at": night, "ok": true, "report": {"rows": 90, "titles": 4000, "problems": ["row x"]}}),
            Level::Note,
            "Færdig i dag kl. 04.00. 90 rækker med 4000 titler. Noget gik ikke helt efter planen.",
        ),
        (
            2,
            "04:15",
            json!({"started_at": night, "ok": true, "report": {"measured": 0, "failed": 7, "skipped": 1}}),
            Level::Note,
            "Færdig i dag kl. 04.00. 0 gjort klar, 7 mislykkedes, 1 sprunget over. 0 titler slået op på forhånd.",
        ),
    ] {
        let job = read_job(JOBS[name], time, &saved, restarted, now);
        assert_eq!((job.check.level, job.check.text.as_str()), (level, text), "{saved}");
    }
}

fn indexer(name: &str, searches: (u32, u32), cooling_until: Option<i64>) -> Indexer {
    Indexer { name: name.into(), disabled: false, searches, grabs: (0, 0), cooling_until }
}

#[test]
fn what_the_checks_say() {
    let now = 1_800_000_000;
    let fine = || indexer("A", (3, 100), Some(now - 1));
    let resting = || indexer("B", (0, 0), Some(now + 600));
    let used = || indexer("C", (100, 100), None);
    for (all, level) in [
        (vec![], Level::Bad),
        (vec![fine()], Level::Good),
        (vec![fine(), resting(), used()], Level::Note),
        (vec![resting(), used()], Level::Bad),
        (vec![Indexer { disabled: true, ..fine() }], Level::Bad),
    ] {
        assert_eq!(indexer_check(&all, now).level, level);
    }
    for (newest, time, level) in [
        (Some(now - 3600), "03:15", Level::Good),
        (Some(now - 40 * 3600), "03:15", Level::Bad),
        (None, "03:15", Level::Note),
        (None, "", Level::Bad),
    ] {
        assert_eq!(backup_check(newest, time, now).level, level, "{newest:?} {time}");
    }
    let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\nmy disk 1000000 400000 600000 40% /data\n";
    assert_eq!(read_df(df), Some((614_400_000, 1_024_000_000)));
    assert_eq!(read_df("df: no such file"), None);
    const GB: u64 = 1_000_000_000;
    for (disk, database, level, text) in [
        (None, 0, Level::Note, "Pladsen kan ikke måles."),
        (Some((13 * GB, 17 * GB)), GB / 20, Level::Good, "Der er 13 GB fri ud af 17 GB. Det er rigeligt."),
        (
            Some((13 * GB, 17 * GB)),
            2 * GB,
            Level::Note,
            "Der er 13 GB fri ud af 17 GB. Det er lidt: Media Manager kan komme til at bruge 17 GB.",
        ),
        (
            Some((GB / 2, 17 * GB)),
            GB / 20,
            Level::Bad,
            "Næsten fuld. Der er 500 MB fri ud af 17 GB. Slet noget andet på serveren, før sikkerhedskopier og afspilning går i stå.",
        ),
    ] {
        let check = disk_check(disk, database);
        assert_eq!((check.level, check.text.as_str()), (level, text));
    }
}

#[test]
fn the_top_line_agrees_with_the_points() {
    let point = |level| Check { level, label: "Punkt", text: String::new() };
    for (levels, reports, class, text) in [
        (vec![Level::Good, Level::Good], Ok(0), "good", "Alt fungerer normalt"),
        (vec![Level::Good, Level::Note], Ok(0), "note", "Ingen fejl, men én ting er værd at vide"),
        (vec![Level::Note, Level::Note], Ok(3), "note", "Ingen fejl, men 3 ting er værd at vide"),
        (vec![Level::Good], Ok(1), "note", "Ingen fejl, men én ting er værd at vide"),
        (vec![Level::Bad, Level::Note], Ok(1), "bad", "Én ting skal du se på"),
        (vec![Level::Bad], Err("x".to_string()), "bad", "2 ting skal du se på"),
    ] {
        let facts = Facts { checks: levels.into_iter().map(point).collect(), jobs: vec![], backups: vec![] };
        let html = pages::overview(&facts, &[], reports, 1_800_000_000);
        assert!(html.contains(&format!("<p class=\"state {class}\">{text}</p>")), "{text}: {html}");
    }
}

#[test]
fn outside_text_is_only_text() {
    let evil = || "\"><script>'&".to_string();
    let now = 1_800_000_000;
    let person = Person { id: evil(), name: evil(), token: evil(), language: evil(), ..Default::default() };
    let playing = Playing {
        key: evil(),
        person: evil(),
        title: evil(),
        quality: evil(),
        release_name: evil(),
        indexer: evil(),
        address: evil(),
        ..Default::default()
    };
    let watched = Watched {
        person_id: evil(),
        person: evil(),
        target: "tt1:2:3".into(),
        title: evil(),
        quality: evil(),
        release_name: evil(),
        indexer: evil(),
        ..Default::default()
    };
    let problem = Problem {
        id: evil(),
        person: evil(),
        title: evil(),
        category: evil(),
        message: evil(),
        release_name: evil(),
        indexer: evil(),
        ..Default::default()
    };
    let job = read_job(JOBS[0], "03:15", &json!({"started_at": now, "ok": false, "error": evil()}), 0, now);
    let facts =
        Facts { checks: vec![indexer_check(&[indexer(&evil(), (9, 9), None)], now)], jobs: vec![job], backups: vec![(evil(), 5, now)] };
    let mut config = crate::config::Config::default();
    config.indexers.push(crate::config::Indexer { name: evil(), api_key: evil(), ..Default::default() });
    let connections = connections::Facts {
        config: &config,
        servers: Ok(vec![crate::altmount::providers::Provider { id: evil(), host: evil(), username: evil(), ..Default::default() }]),
        usage: vec![indexer(&evil(), (1, 2), None)],
        said: ("usenet", Err(&evil())),
        typed: &Form::from([("host".into(), evil()), ("url".into(), evil())]),
        now,
    }
    .page();
    let history = pages::history(&[watched], std::slice::from_ref(&person), &evil(), "", 1, now);
    assert!(history.contains("Sæson 2, afsnit 3") && history.contains("antal=151"));
    for html in [
        history,
        pages::overview(&facts, &[playing], Err(evil()), now),
        pages::problems(&[(&problem, Some(now))], true, now),
        pages::operation(&facts, now),
        pages::people(std::slice::from_ref(&person), now),
        pages::person(&person, "https://addon.test", now),
        connections,
        pages::notice(Err(&evil())),
    ] {
        assert!(html.contains("&quot;&gt;&lt;script&gt;&#39;&amp;") && !html.contains("<script>"), "{html}");
    }
}

#[test]
fn danish_time_and_size() {
    let at = |s: &str| s.parse::<chrono::DateTime<chrono::Utc>>().unwrap().timestamp();
    let now = at("2026-12-31T22:30:00Z");
    for (time, want) in [
        ("2026-12-31T19:14:00Z", "i dag kl. 20.14"),
        ("2026-12-30T22:59:00Z", "i går kl. 23.59"),
        ("2026-12-31T23:10:00Z", "i morgen kl. 00.10"),
        ("2026-07-01T10:00:00Z", "1. juli kl. 12.00"),
        ("2025-07-01T10:00:00Z", "1. juli 2025 kl. 12.00"),
    ] {
        assert_eq!(pages::when(at(time), now), want);
    }
    assert_eq!([12_400_000_000, 1_440_000_000, 820_000_000].map(pages::gigabytes), ["12 GB", "1,4 GB", "820 MB"]);
}

#[tokio::test]
async fn reports_and_the_uploads_they_hid() {
    let site = Site::new();
    let cookie = site.log_in().await;
    let head = [OURS, ("cookie", cookie.as_str())];
    let report = |id: &str, release: &str, target: &str| Problem {
        id: id.into(),
        at: now() - 60,
        person: "Liv".into(),
        title: "Frost".into(),
        target: target.into(),
        category: "Forkert sprog".into(),
        release_name: release.into(),
        indexer: "nzb".into(),
        hidden: true,
        ..Default::default()
    };
    site.0.db.set_setting("problems", &[report("1", "Frost.A", "tt1:1:2"), report("1", "Frost.B", "tt1:1:2")]).unwrap();
    let hide = |upload: &str, title: &str, name: &str, until: i64| {
        site.0.db.with(|c| c.execute("INSERT INTO avoid VALUES(?1,?2,?3,'x',?4)", (upload, title, name, until))).unwrap();
    };
    hide("nzb|a", "tt1", "Frost.A", now() + 9_000);
    hide("nzb|b", "tt1", "Frost.B", now() - 1); // its time is over
    let others = [("nzb|a", "", "Frost.A"), ("nzb|a", "tt9", "Frost.A"), ("nzb2|a", "tt1", "Frost.A")];
    others.iter().for_each(|(upload, title, name)| hide(upload, title, name, now() + 9_000));

    assert_eq!(problems::unread(&site.0).unwrap(), 2);
    let page = site.ask("GET", "/admin/historik", &head, "").await.text;
    assert_eq!((page.matches("Forkert sprog").count(), page.matches("Vis udgaven igen").count()), (2, 1), "{page}");
    assert_eq!(problems::unread(&site.0).unwrap(), 0);

    let done = site.ask("POST", "/admin/problem/vis", &head, "id=1&release=Frost.A").await;
    assert_eq!(done.head("location"), "/admin/historik?ok=vist");
    let left: Vec<(String, String)> = site
        .0
        .db
        .with(|c| {
            c.prepare("SELECT upload, title_id FROM avoid WHERE name='Frost.A' ORDER BY 1, 2")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .unwrap();
    assert_eq!(left, [("nzb2|a", "tt1"), ("nzb|a", ""), ("nzb|a", "tt9")].map(|(a, b)| (a.to_string(), b.to_string())));
    assert!(!site.ask("GET", "/admin/historik", &head, "").await.text.contains("Vis udgaven igen"));

    site.ask("POST", "/admin/problem/fjern", &head, "id=1&release=Frost.A").await;
    assert_eq!(reported(&site.0).unwrap().iter().map(|p| p.release_name.as_str()).collect::<Vec<_>>(), ["Frost.B"]);
    assert_eq!(site.ask("POST", "/admin/problem/vis", &head, "id=1&release=Frost.A").await.status, 422, "already gone");
    site.0.db.set_setting("problems", &"damaged").unwrap();
    assert_eq!(site.ask("POST", "/admin/problem/fjern", &head, "id=1&release=Frost.B").await.status, 422);
    assert_eq!(site.0.db.setting::<String>("problems").unwrap().unwrap(), "damaged", "never overwritten");
}

#[test]
fn what_kom_i_gang_says_about_the_rows() {
    for (titles, tmdb, job, level, text) in [
        (false, false, json!({"started_at": 1}), Level::Note, "når TMDB er på plads"),
        (false, true, json!({"asked": true}), Level::Note, "Går i gang om lidt"),
        (false, true, json!({"running": true}), Level::Note, "Bliver bygget lige nu"),
        (
            false,
            true,
            json!({"ok": false, "error": "Voksne: TMDB svarer ikke"}),
            Level::Bad,
            "Kunne ikke bygges: Voksne: TMDB svarer ikke. Der",
        ),
        (false, true, json!({"asked": true, "error": "x"}), Level::Note, "Går i gang om lidt"),
        (false, true, json!({"ok": true}), Level::Bad, "uden titler"),
        (true, true, json!({"ok": false, "error": "x"}), Level::Good, "Klar."),
    ] {
        let step = connections::rows(titles, tmdb, &job);
        assert!(step.level == level && step.text.contains(text), "{job}: {}", step.text);
    }
}
