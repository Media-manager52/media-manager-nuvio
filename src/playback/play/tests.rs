use super::*;
use crate::model::{Candidate, Kind, Person, Profile, Target, Title};

fn choice(id: &str, rank: u32, indexer: &str, name: &str) -> Choice {
    let mut candidate = Candidate { id: id.into(), ..Default::default() };
    candidate.release.indexer = indexer.into();
    candidate.release.guid = format!("guid-{id}");
    candidate.release.name = name.into();
    Choice {
        target: Target { kind: Kind::Series, id: "tt7631058".into(), season: 1, episode: 4 },
        title: Title { name: "Rings".into(), year: 2022, ..Default::default() },
        candidate,
        list_id: "list".into(),
        rank,
    }
}

fn viewer(profile: Profile) -> Viewer {
    let person = Person { id: "p1".into(), name: "Liv".into(), profile, ..Default::default() };
    Viewer { person, base_url: "https://addon.test/token".into(), address: "198.51.100.7".into() }
}

#[test]
fn the_same_upload_first_then_the_next_card() {
    let selected = choice("a", 2, "A", "Rings.S01.1080p-X");
    let next = |others: Vec<Choice>| in_order(&selected, others).1.map(|c| c.candidate.id);
    let third = choice("third", 3, "B", "Rings.S01.1080p-Y");
    let fourth = choice("fourth", 4, "B", "Rings.S01.1080p-Z");
    assert_eq!(next(vec![fourth.clone(), third.clone(), choice("copy", 9, "C", "rings s01 1080p x")]), Some("copy".into()));
    assert_eq!(next(vec![fourth, third]), Some("third".into()));
    assert_eq!(next(vec![choice("the same dead files", 5, "A", "Rings.S01.1080p.X")]), None);
    assert_eq!(next(vec![]), None);
}

#[test]
fn ready_ones_smallest_first() {
    let mut others = Vec::new();
    for (id, size, ready) in [("unknown", 0, true), ("large", 9, true), ("cold", 1, false), ("small", 4, true)] {
        let mut c = choice(id, 5, "B", id);
        (c.candidate.release.size, c.candidate.ready) = (size, ready.then(|| "/x.mkv".into()));
        others.push(c);
    }
    let (ready, _) = in_order(&choice("a", 1, "A", "a"), others);
    assert_eq!(ready.iter().map(|c| c.candidate.id.as_str()).collect::<Vec<_>>(), ["small", "large", "unknown"]);
}

#[test]
fn only_a_fault_in_the_upload_is_worth_another_grab() {
    for (failure, want) in [
        (Failure::Dead, true),
        (Failure::Unsupported, true),
        (Failure::Failed, true),
        (Failure::EpisodeMissing, true),
        (Failure::NotDelivered, true),
        (Failure::Unavailable, false),
    ] {
        assert_eq!(Trouble::from(failure.clone()).upload, want, "{failure:?}");
    }
    assert!(Trouble::from(ReadError::Broken).upload);
    assert!(!Trouble::from(ReadError::Missing).upload);
    let hangs = Trouble::from(ReadError::Hangs);
    assert!(hangs.hangs && !hangs.upload);
}

#[test]
fn an_unplayable_upload_is_known_until_it_is_forgotten() {
    let home = home();
    let (film, mut library) = (choice("a", 1, "A", "a"), choice("a", 1, "A", "a"));
    library.candidate.library = true;
    avoid(&home.app, &library, "unplayable", "", UNPLAYABLE);
    avoid(&home.app, &film, "unreadable", "", UNREADABLE);
    assert!(!unplayable(&home.app, &film));
    avoid(&home.app, &film, "unplayable", "", UNPLAYABLE);
    // A shorter verdict never replaces a longer one.
    avoid(&home.app, &film, "unreadable", "", UNREADABLE);
    assert!(unplayable(&home.app, &film));
    assert!(!unplayable(&home.app, &choice("b", 1, "A", "a")));
    home.app.db.with(|db| db.execute("UPDATE avoid SET until=1", [])).unwrap();
    assert!(!unplayable(&home.app, &film));
}

// The rest needs streams::choice, streams::alternatives, altmount::on_mount,
// altmount::ready_for, altmount::prepare (reuse of a prepared file) and cards.

/// Through a real connection: the server adds `Content-Length: 0` by itself.
#[tokio::test]
async fn head_does_not_call_an_unprepared_film_empty() {
    let app = home().app;
    let answer = move || {
        let app = app.clone();
        async move { about(&app, &choice("cold", 1, "A", "Rings.S01E04"), &HeaderMap::new()).await }
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, axum::Router::new().route("/", axum::routing::get(answer))).await });
    let answer = reqwest::Client::new().head(address).send().await.unwrap();
    assert_eq!((answer.status().as_u16(), &answer.headers()[header::ACCEPT_RANGES]), (200, &header::HeaderValue::from_static("bytes")));
    assert!(!answer.headers().contains_key(header::CONTENT_LENGTH), "{:?}", answer.headers());
}

struct Home {
    folder: tempfile::TempDir,
    app: App,
}

fn home() -> Home {
    home_with("http://127.0.0.1:9")
}

fn home_with(altmount: &str) -> Home {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join("mount")).unwrap();
    let app = App::test(folder.path(), |config, _| config.altmount.url = altmount.into());
    Home { folder, app }
}

impl Home {
    fn file(&self, name: &str, body: &str) {
        std::fs::write(self.folder.path().join("mount").join(name), body).unwrap();
    }

    fn save(&self, c: &Choice) {
        let json = |v: serde_json::Value| v.to_string();
        let (target, title, candidate) =
            (json(serde_json::json!(c.target)), json(serde_json::json!(c.title)), json(serde_json::json!(c.candidate)));
        let row = params![c.candidate.id, target, title, candidate, c.list_id, c.rank, now()];
        self.app.db.with(|db| db.execute("INSERT INTO choices VALUES(?1,?2,?3,?4,?5,?6,?7)", row)).unwrap();
    }

    /// A card for a file from the old library.
    fn library(&self, id: &str, rank: u32) {
        let mut c = choice(id, rank, "", id);
        (c.candidate.library, c.candidate.ready) = (true, Some(format!("/{id}.mkv")));
        self.save(&c);
    }

    async fn ask(&self, profile: Profile, id: &str, head: bool, headers: &[(&'static str, &'static str)]) -> (u16, HeaderMap, String) {
        let headers = headers.iter().map(|(n, v)| (header::HeaderName::from_static(n), header::HeaderValue::from_static(v))).collect();
        let (parts, body) = play(self.app.clone(), viewer(profile), id.into(), headers, head).await.into_parts();
        let body = axum::body::to_bytes(body, 4 << 20).await.unwrap();
        (parts.status.as_u16(), parts.headers, String::from_utf8_lossy(&body).into())
    }
}

#[tokio::test]
async fn plays_a_library_file_and_prepares_without_playing() {
    let home = home();
    home.library("film", 1);
    home.file("film.mkv", "0123456789");
    let (status, headers, body) = home.ask(Profile::Main, "film", false, &[("range", "bytes=2-4")]).await;
    assert_eq!((status, body.as_str()), (206, "234"));
    assert_eq!(headers[header::CONTENT_TYPE], "video/x-matroska");
    let (status, headers, body) = home.ask(Profile::Main, "film", false, &[("range", "bytes=2-4"), ("x-mm-prepare", "1")]).await;
    assert_eq!((status, body.as_str()), (204, ""));
    assert!(!headers.contains_key(header::CONTENT_RANGE));
    let (status, headers, body) = home.ask(Profile::Main, "film", true, &[]).await;
    assert_eq!((status, headers[header::CONTENT_LENGTH].to_str().unwrap(), body.as_str()), (200, "10", ""));
    assert_eq!(home.ask(Profile::Main, "unknown", false, &[]).await.0, 410);
}

#[tokio::test]
async fn head_never_prepares_and_does_not_call_the_film_empty() {
    let home = home();
    home.save(&choice("cold", 1, "A", "Rings.S01E04"));
    let (status, headers, _) = home.ask(Profile::Main, "cold", true, &[]).await;
    assert_eq!((status, headers[header::ACCEPT_RANGES].to_str().unwrap()), (200, "bytes"));
    assert!(!headers.contains_key(header::CONTENT_LENGTH));
}

#[tokio::test]
async fn children_open_nothing_outside_their_catalog() {
    let home = home();
    home.library("film", 1);
    home.file("film.mkv", "0123456789");
    for profile in [Profile::Kids, Profile::Teen] {
        for (head, headers) in
            [(false, vec![]), (true, vec![]), (false, vec![("range", "bytes=2-4")]), (false, vec![("x-mm-prepare", "1")])]
        {
            let (status, _, body) = home.ask(profile, "film", head, &headers).await;
            assert_eq!((status, body.as_str()), (404, ""), "{profile:?} {head} {headers:?}");
        }
    }
}

#[tokio::test]
async fn another_file_takes_over_and_stays_for_seeks() {
    let home = home();
    home.library("gone", 1);
    home.library("also-gone", 2);
    home.library("here", 3);
    home.library("later", 4);
    home.file("here.mkv", "HEALTHY111");
    let (status, _, body) = home.ask(Profile::Main, "gone", false, &[("range", "bytes=0-6")]).await;
    assert_eq!((status, body.as_str()), (206, "HEALTHY"));
    // Neither a file that turns up later nor the first one is mixed in.
    home.file("gone.mkv", "XXXXXXXXXX");
    home.file("also-gone.mkv", "YYYYYYYYYY");
    let (status, _, body) = home.ask(Profile::Main, "gone", false, &[("range", "bytes=7-9")]).await;
    assert_eq!((status, body.as_str()), (206, "111"));
    // When that one goes as well, a third is only played from the beginning.
    std::fs::remove_file(home.folder.path().join("mount/here.mkv")).unwrap();
    home.file("later.mkv", "ZZZZZZZZZZ");
    let (status, _, body) = home.ask(Profile::Main, "gone", false, &[("range", "bytes=7-9")]).await;
    assert_eq!(status, 503);
    assert!(body.contains("Vælg en anden kilde"), "{body}");
    let (status, _, body) = home.ask(Profile::Main, "gone", false, &[]).await;
    assert_eq!((status, body.as_str()), (200, "YYYYYYYYYY"));
}

#[tokio::test]
async fn another_episode_never_takes_over() {
    let home = home();
    home.library("gone", 1);
    let mut other = choice("other", 2, "", "other");
    (other.candidate.library, other.candidate.ready, other.target.episode) = (true, Some("/other.mkv".into()), 5);
    home.save(&other);
    home.file("other.mkv", "0123456789");
    assert_eq!(home.ask(Profile::Main, "gone", false, &[]).await.0, 503);
}

#[tokio::test]
async fn the_first_replacement_is_kept_when_two_requests_meet() {
    let home = home();
    let (a, b, c) = (choice("a", 1, "A", "a"), choice("b", 2, "B", "b"), choice("c", 3, "C", "c"));
    for choice in [&a, &b, &c] {
        home.save(choice);
    }
    let now = || replacement(&home.app, &a).map(|r| (r.choice.candidate.id, r.tried));
    let replace = |before, other| replace(&home.app, &a, before, other, vec!["x".into(), "x".into()]);
    assert!(now().is_none());
    assert!(replace(None, &b) && !replace(None, &c));
    assert_eq!(now().unwrap(), ("b".into(), vec!["x".into()]));
    // It turned out not to play either.
    assert!(replace(Some("b"), &c) && !replace(Some("b"), &a));
    assert_eq!(now().unwrap().0, "c");
    // Neither one that is forgotten nor one an earlier version wrote is in the way.
    for old in [&br#"["gone",[]]"#[..], b"5f0c-not-json"] {
        home.app.db.with(|db| db.execute("UPDATE cache SET value=?1 WHERE key='play:a'", [old])).unwrap();
        assert!(now().is_none() && replace(None, &b));
        assert_eq!(now().unwrap().0, "b");
    }
}

#[tokio::test]
async fn a_stopped_film_does_not_come_back_as_another_upload() {
    let home = home();
    home.library("film", 1);
    home.library("other", 2);
    home.file("film.mkv", &"x".repeat(3 << 20));
    home.file("other.mkv", "0123456789");
    assert_eq!(home.ask(Profile::Main, "film", false, &[("range", "bytes=0-2097151")]).await.0, 206);
    let playing = live::now_playing(&home.app);
    assert_eq!(playing.len(), 1, "a whole short range is not a player that left");
    assert!(live::stop(&home.app, &playing[0].key));
    std::fs::remove_file(home.folder.path().join("mount/film.mkv")).unwrap();
    for id in ["film", "other"] {
        let (_, headers, body) = home.ask(Profile::Main, id, false, &[]).await;
        assert!(headers[header::CONTENT_TYPE] == "video/mp4" || body.contains("afsluttet"), "{id}");
        assert_ne!(body, "0123456789");
    }
}

#[tokio::test]
async fn a_dead_upload_gives_way_to_a_prepared_one() {
    let home = home();
    let (dead, cold, ready) = (choice("dead", 1, "A", "a"), choice("cold", 2, "B", "b"), choice("ready", 3, "C", "c"));
    home.save(&dead);
    home.save(&cold);
    avoid(&home.app, &dead, "dead", "", UNPLAYABLE);
    // No indexer in this test can deliver, so nothing plays and it says so.
    let (status, _, body) = home.ask(Profile::Main, "cold", false, &[("x-mm-prepare", "1")]).await;
    assert_eq!((status, body.is_empty()), (503, false));
    // Prepared since the list was shown.
    home.save(&ready);
    std::fs::create_dir(home.folder.path().join("mount/c")).unwrap();
    home.file("c/c.mkv", "0123456789");
    let candidate = serde_json::json!(ready.candidate).to_string();
    let row = params![ready.candidate.release.upload_key(), candidate, now()];
    let sql = "INSERT INTO prepared VALUES(?1, 1, 4, 'tt7631058', 'c', ?2, '/c/c.mkv', 10, ?3)";
    home.app.db.with(|db| db.execute(sql, row)).unwrap();
    let middle = home.ask(Profile::Main, "dead", false, &[("range", "bytes=2-4")]).await;
    assert_eq!(middle.0, 503, "another file has other bytes there");
    let (status, _, body) = home.ask(Profile::Main, "dead", false, &[("range", "bytes=0-2")]).await;
    assert_eq!((status, body.as_str()), (206, "012"));
    assert_eq!(replacement(&home.app, &dead).unwrap().choice.candidate.id, "ready");
    // Its own list held nothing else.
    let alone = Choice { list_id: "another".into(), ..choice("alone", 1, "A", "a") };
    home.save(&alone);
    let (status, _, body) = home.ask(Profile::Main, "alone", false, &[("range", "bytes=0-2")]).await;
    assert_eq!((status, body.as_str()), (206, "012"));
}

#[tokio::test]
async fn a_file_that_turned_bad_is_replaced_at_the_beginning_only() {
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};
    let altmount = MockServer::start().await;
    let verdict = serde_json::json!({ "data": [{ "file_path": "/bad.mkv", "status": "degraded" }] });
    Mock::given(path("/api/health")).respond_with(ResponseTemplate::new(200).set_body_json(verdict)).mount(&altmount).await;
    let home = home_with(&altmount.uri());
    home.library("bad", 1);
    home.library("good", 2);
    home.file("bad.mkv", "DEGRADED00");
    home.file("good.mkv", "HEALTHY111");
    // A seek in a film that is playing never changes the file.
    let (status, _, body) = home.ask(Profile::Main, "bad", false, &[("range", "bytes=2-5")]).await;
    assert_eq!((status, body.as_str()), (206, "GRAD"));
    let (status, _, body) = home.ask(Profile::Main, "bad", false, &[("range", "bytes=0-6")]).await;
    assert_eq!((status, body.as_str()), (206, "HEALTHY"));
}

#[tokio::test]
async fn the_message_address() {
    use tower::ServiceExt;
    let app = home().app;
    let person = people::add(&app, "Liv", Profile::Main, None).unwrap();
    let mut request = axum::http::Request::get(format!("/{}/besked", person.token)).body(Body::empty()).unwrap();
    request.extensions_mut().insert(axum::extract::ConnectInfo(std::net::SocketAddr::from(([127, 0, 0, 1], 1))));
    let answer = crate::server::router(app).oneshot(request).await.unwrap();
    // Without ffmpeg the text itself is the answer.
    let found = (answer.status().as_u16(), answer.headers()[header::CONTENT_TYPE].to_str().unwrap());
    assert!(matches!(found, (200, "video/mp4") | (429, "text/plain; charset=utf-8")), "{found:?}");
}

#[tokio::test]
async fn head_describes_the_file_that_plays_instead() {
    let home = home();
    home.library("gone", 1);
    home.library("here", 2);
    home.file("here.mkv", "HEALTHY111");
    assert_eq!(home.ask(Profile::Main, "gone", false, &[]).await.0, 200);
    home.file("gone.mkv", "BACK");
    let (_, headers, _) = home.ask(Profile::Main, "gone", true, &[]).await;
    assert_eq!(headers[header::CONTENT_LENGTH], "10");
}

#[tokio::test]
async fn an_indexer_that_cannot_deliver_gives_way_to_another_indexers_card() {
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};
    let (busy, works, altmount) = (MockServer::start().await, MockServer::start().await, MockServer::start().await);
    // One refused download; its next card is not even asked for.
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(429)).expect(1).mount(&busy).await;
    let nzb = r#"<?xml version="1.0"?><nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><file poster="p" date="1" subject="s"><groups><group>a.b.c</group></groups><segments><segment bytes="100" number="1">id@host</segment></segments></file></nzb>"#;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_string(nzb)).expect(1).mount(&works).await;
    let file = serde_json::json!({ "streams": [{ "url": "http://altmount/api/files/stream?path=/nuvio/c/film.mkv", "name": "x" }] });
    Mock::given(method("POST")).respond_with(ResponseTemplate::new(200).set_body_json(file)).expect(1).mount(&altmount).await;
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(folder.path().join("mount/nuvio/c")).unwrap();
    let app = App::test(folder.path(), |config, _| {
        config.altmount.url = altmount.uri();
        for (name, server) in [("A", &busy), ("B", &works)] {
            let (name, url) = (name.into(), server.uri());
            config.indexers.push(crate::config::Indexer { name, url, kind: "newznab".into(), api_key: "k3y".into(), ..Default::default() });
        }
    });
    let home = Home { folder, app };
    home.file("nuvio/c/film.mkv", "0123456789");
    for choice in [choice("a", 1, "A", "X.a"), choice("b", 2, "A", "X.b"), choice("c", 3, "B", "X.c")] {
        home.save(&choice);
    }
    let (status, _, body) = home.ask(Profile::Main, "a", false, &[("range", "bytes=0-3")]).await;
    assert_eq!((status, body.as_str()), (206, "0123"));
}

fn with_mode(folder: &std::path::Path, mode: Mode) -> App {
    App::test(folder, |config, _| {
        config.usenet.mode = mode;
        config.usenet.providers_file = folder.join("providers.toml");
        config.indexers.push(crate::config::Indexer { name: "A".into(), ..Default::default() });
    })
}

fn cached_pack(home: &Home) {
    let mut c = choice("pack", 1, "A", "Rings.S01");
    c.candidate.ready = Some("/mount.mkv".into());
    home.save(&c);
    let nzb = br#"<nzb>
    <file subject="Rings.S01E03.mkv"><segments><segment bytes="200000" number="1">other</segment></segments></file>
    <file subject="Rings.S01E04.mkv"><segments><segment bytes="160000" number="1">wanted</segment></segments></file>
    </nzb>"#;
    altmount::nzbs::store(&home.folder.path().join("nzb"), &c.candidate.release.upload_key(), nzb).unwrap();
}

#[tokio::test]
async fn native_pack_survives_restart_and_seeks_without_preparing_again() {
    let mut home = home();
    home.app = with_mode(home.folder.path(), Mode::Native);
    cached_pack(&home);
    let film = "0123456789".repeat(16000);
    let other = vec![42; 200000];
    home.app.playback.play.providers.install(vec![("other", &other), ("wanted", film.as_bytes())]);
    let (status, h, body) = home.ask(Profile::Main, "pack", false, &[("x-mm-relay", "1")]).await;
    assert_eq!(status, 200);
    assert_eq!(h[header::CONTENT_LENGTH], "160000");
    assert_eq!(h[header::ACCEPT_RANGES], "bytes");
    assert_eq!(body.as_bytes(), film.as_bytes());
    // A cold prepare would now fail fetching the first file of this pack.
    home.app = with_mode(home.folder.path(), Mode::Native);
    cached_pack(&home);
    home.app.playback.play.providers.install(vec![("wanted", film.as_bytes())]);
    let (status, head, body) = home.ask(Profile::Main, "pack", true, &[]).await;
    assert_eq!((status, body.as_str()), (200, ""));
    assert_eq!(head[header::CONTENT_LENGTH], "160000");
    let (status, range, body) = home.ask(Profile::Main, "pack", false, &[("range", "bytes=65530-140008"), ("x-mm-relay", "1")]).await;
    assert_eq!(status, 206);
    assert_eq!(range["x-mm-source"], h["x-mm-source"]);
    assert_eq!(range[header::CONTENT_RANGE], "bytes 65530-140008/160000");
    assert_eq!(range[header::CONTENT_LENGTH], "74479");
    assert_eq!(body, &film[65530..140009]);
    let (status, range, body) = home.ask(Profile::Main, "pack", true, &[("range", "bytes=-3")]).await;
    assert_eq!((status, body.as_str()), (206, ""));
    assert_eq!(range[header::CONTENT_RANGE], "bytes 159997-159999/160000");
    let (status, range, _) = home.ask(Profile::Main, "pack", false, &[("range", "bytes=160000-")]).await;
    assert_eq!(status, 416);
    assert_eq!(range[header::CONTENT_RANGE], "bytes */160000");
}

#[tokio::test]
async fn mode_controls_mount_fallback_on_missing_articles() {
    for mode in [Mode::Altmount, Mode::Auto, Mode::Native] {
        let mut home = home();
        home.app = with_mode(home.folder.path(), mode);
        cached_pack(&home);
        home.file("mount.mkv", "mounted");
        let articles = if mode == Mode::Altmount { vec![("other", &b"other"[..]), ("wanted", &b"native"[..])] } else { vec![] };
        home.app.playback.play.providers.install(articles);
        let (status, _, body) = home.ask(Profile::Main, "pack", false, &[("range", "bytes=1-")]).await;
        if mode == Mode::Native {
            assert_eq!(status, 503);
            assert!(body.contains("Usenet"));
        } else {
            assert_eq!((status, body.as_str()), (206, "ounted"));
        }
    }
}

#[test]
fn old_settings_default_to_altmount_and_native_settings_roundtrip() {
    use crate::config::Config;
    let home = home();
    let mut old = toml::Value::try_from(&*home.app.config).unwrap();
    old.as_table_mut().unwrap().remove("usenet");
    let mut config = Config::parse(&toml::to_string(&old).unwrap(), home.folder.path()).unwrap();
    assert_eq!(config.usenet.mode, Mode::Altmount);
    assert!(config.usenet.providers_file.as_os_str().is_empty());
    config.usenet.mode = Mode::Auto;
    config.usenet.providers_file = "/data/providers.toml".into();
    let copy = Config::parse(&toml::to_string(&config).unwrap(), home.folder.path()).unwrap();
    assert_eq!(copy.usenet.mode, Mode::Auto);
    assert_eq!(copy.usenet.providers_file, config.usenet.providers_file);
}

#[tokio::test]
async fn native_probe_http_ranges_and_measurement_failure() {
    use tower::ServiceExt;
    let mut home = home();
    home.app = with_mode(home.folder.path(), Mode::Native);
    cached_pack(&home);
    let app = &home.app;
    let choice = choice("pack", 1, "A", "Rings.S01");
    let providers = &app.playback.play.providers;
    providers.install(vec![("other", b"other"), ("wanted", b"0123456789")]);
    let stream = native::Stream::open(app, providers, &choice.target, &choice.candidate).await.unwrap();
    let route = probe_route(stream, Default::default());
    let router = axum::Router::new().route("/video", route);
    for (method, range, status, length, content_range, expected) in [
        ("GET", "", 200, "10", None, "0123456789"),
        ("HEAD", "", 200, "10", None, ""),
        ("GET", "bytes=3-6", 206, "4", Some("bytes 3-6/10"), "3456"),
        ("GET", "bytes=8-", 206, "2", Some("bytes 8-9/10"), "89"),
        ("HEAD", "bytes=-3", 206, "3", Some("bytes 7-9/10"), ""),
        ("GET", "bytes=10-", 416, "0", Some("bytes */10"), ""),
    ] {
        let mut req = axum::http::Request::builder().method(method).uri("/video");
        if !range.is_empty() {
            req = req.header(header::RANGE, range);
        }
        let response = router.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status().as_u16(), status);
        let h = response.headers();
        assert_eq!(h[header::ACCEPT_RANGES], "bytes");
        assert_eq!(h[header::CONTENT_LENGTH], length);
        assert_eq!(h.get(header::CONTENT_RANGE).map(|v| v.to_str().unwrap()), content_range);
        assert_eq!(axum::body::to_bytes(response.into_body(), 10).await.unwrap(), expected);
    }
    measure_native(app, &choice, async { anyhow::bail!("start ffprobe") }).await;
    assert!(!unplayable(app, &choice));
    let (status, _, body) = home.ask(Profile::Main, "pack", false, &[]).await;
    assert_eq!((status, body.as_str()), (200, "0123456789"));
    assert_eq!(app.playback.play.measured.lock().unwrap().len(), 1);
    measure_native(app, &choice, async { Ok(crate::model::Measured { width: 1920, audio: vec!["da".into()], ..Default::default() }) })
        .await;
    let mut candidates = [choice.candidate];
    measure::apply(app, &choice.target, &mut candidates);
    let saved = candidates[0].measured.as_ref().unwrap();
    assert_eq!(saved.width, 1920);
    assert_eq!(saved.audio, ["da"]);
}

fn seven_zip(mode: Mode) -> Home {
    let mut home = home();
    home.app = with_mode(home.folder.path(), mode);
    // Synthetic 7z containing an LZMA2-compressed x.mkv (40 bytes).
    let archive = hex::decode(concat!(
        "377abcaf271c0004fa6120600e0000000000000028000000000000006b4e7b2ce0002700065d003c6e26000000000104",
        "060001090e00070b010001212101100c2800000501110d0078002e006d006b00760000000000"
    ))
    .unwrap();
    home.app.playback.play.providers.install(vec![("compressed", &archive)]);
    let c = choice("archive", 1, "A", "Rings.7z");
    home.save(&c);
    let nzb = br#"<nzb><file subject="Rings.7z"><segments><segment bytes="200000" number="1">compressed</segment></segments></file></nzb>"#;
    altmount::nzbs::store(&home.folder.path().join("nzb"), &c.candidate.release.upload_key(), nzb).unwrap();
    home
}

#[tokio::test]
async fn native_7z_reports_unsupported_format() {
    let home = seven_zip(Mode::Native);
    let (status, _, body) = home.ask(Profile::Main, "archive", false, &[("range", "bytes=1-")]).await;
    assert_eq!(status, 503);
    assert!(body.contains("Formatet understøttes ikke af Native Usenet"), "{body}");
}

#[tokio::test]
async fn auto_7z_tries_altmount_then_another_upload_without_avoidance() {
    let home = seven_zip(Mode::Auto);
    home.library("other", 2);
    home.file("other.mkv", "another upload");
    let (tx, mut requests) = tokio::sync::mpsc::unbounded_channel();
    home.app.altmount.mock_requests.set(tx).unwrap();
    let answer = async {
        requests.recv().await.unwrap().send("compressed media files are not supported").unwrap();
    };
    let play = home.ask(Profile::Main, "archive", false, &[]);
    tokio::pin!(play);
    tokio::select! {
        _ = answer => (),
        _ = &mut play => panic!("expected AltMount fallback"),
    }
    let (status, _, body) = play.await;
    assert_eq!((status, body.as_str()), (200, "another upload"));
    assert_eq!(home.app.db.with(|db| db.query_row("SELECT COUNT(*) FROM avoid", [], |r| r.get::<_, i64>(0))).unwrap(), 0);
}

#[tokio::test(start_paused = true)]
async fn all_attempts_share_one_play_budget_and_cancel_unused_preparation() {
    let home = home();
    home.save(&choice("one", 1, "A", "first"));
    home.save(&choice("two", 2, "A", "second"));
    let (tx, mut requests) = tokio::sync::mpsc::unbounded_channel();
    home.app.altmount.mock_requests.set(tx).unwrap();
    let start = tokio::time::Instant::now();
    let slow = async {
        let first = requests.recv().await.unwrap();
        tokio::time::advance(Duration::from_secs(80)).await;
        first.send("compressed files are not supported").unwrap();
        // Keep paused time from jumping ahead while the mount worker runs.
        let mut second = loop {
            if let Ok(request) = requests.try_recv() {
                break request;
            }
            tokio::task::yield_now().await;
        };
        second.closed().await;
    };
    let play = home.ask(Profile::Main, "one", false, &[]);
    tokio::pin!(slow);
    let (status, _, body) = tokio::select! {
        result = play => result,
        _ = &mut slow => panic!("preparation stopped before timeout"),
    };
    assert_eq!(status, 504);
    assert!(body.contains("Tidsgrænsen"));
    assert_eq!(start.elapsed(), PLAY_LIMIT);
    tokio::time::timeout(Duration::from_secs(1), slow).await.expect("unused preparation was not cancelled");
}
