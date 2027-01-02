//! The page Forbindelser from the outside: every form goes through the router,
//! and everything it asks answers from a local server.
use std::{
    fs,
    net::SocketAddr,
    os::unix::fs::PermissionsExt,
    sync::{Arc, Mutex},
};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::Request,
};
use serde_json::{Value, json};
use tower::ServiceExt;
use wiremock::{
    Mock, MockServer, Request as Asked, Respond, ResponseTemplate,
    matchers::{body_partial_json, header as has_header, path, path_regex, query_param},
};

use super::*;
use crate::{config::Indexer, indexers::budget, model::Profile, people};

const PASSWORD: &str = "test-password-test-password-test";
const KEY: &str = "private-old-key-1234";
const NEW: &str = "private-new-key-5678";

struct Site {
    app: App,
    router: Router,
    net: MockServer,
    cookie: String,
    folder: tempfile::TempDir,
}

impl Site {
    async fn new(edit: impl FnOnce(&mut Config)) -> Site {
        let (net, folder) = (MockServer::start().await, tempfile::tempdir().unwrap());
        let app = App::test(folder.path(), |c, hosts| {
            c.path = folder.path().join("config.toml");
            (c.altmount.url, c.altmount.category) = (net.uri(), "nuvio".into());
            (hosts.tmdb, hosts.tvdb, hosts.mdblist) = (net.uri(), net.uri(), net.uri());
            edit(c);
        });
        write(&app.config.path, &app.config).unwrap();
        let mut site = Site { router: crate::server::router(app.clone()), app, net, cookie: String::new(), folder };
        let request = site.request("POST", "/admin/login").header("sec-fetch-site", "same-origin");
        let answer = site.router.clone().oneshot(request.body(Body::from(format!("password={PASSWORD}"))).unwrap()).await.unwrap();
        site.cookie = answer.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().into();
        site
    }

    fn request(&self, method: &str, path: &str) -> axum::http::request::Builder {
        let peer = ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5000)));
        Request::builder().method(method).uri(path).extension(peer).header("cookie", &self.cookie)
    }

    async fn get(&self, path: &str) -> String {
        let answer = self.router.clone().oneshot(self.request("GET", path).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(answer.status(), 200, "{path}");
        String::from_utf8(to_bytes(answer.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap()
    }

    /// Done: the new address. Not done: the page. No key may come back in either.
    async fn send(&self, what: &str, fields: &[(&str, &str)]) -> Result<String, String> {
        let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish();
        let request = self.request("POST", &format!("/admin/forbindelser/{what}")).header("sec-fetch-site", "same-origin");
        let answer = self.router.clone().oneshot(request.body(Body::from(body)).unwrap()).await.unwrap();
        let (status, to) = (answer.status().as_u16(), answer.headers().get("location").map(|to| to.to_str().unwrap().to_string()));
        let text = String::from_utf8(to_bytes(answer.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap();
        assert!(!text.contains("private-"), "a key came back: {text}");
        match to {
            Some(to) => Ok(to),
            None => {
                assert_eq!(status, 422, "{text}");
                Err(text)
            }
        }
    }

    fn now(&self) -> Config {
        let (file, running) = (Config::load(&self.app.config.path).unwrap(), self.app.current().config);
        assert_eq!(toml::to_string(&file).unwrap(), toml::to_string(&*running).unwrap(), "the file and the program agree");
        file
    }
}

fn indexer(name: &str, url: &str) -> Indexer {
    Indexer { name: name.into(), kind: "newznab".into(), url: url.into(), api_key: KEY.into(), pause_ms: 1, ..Default::default() }
}

#[test]
fn only_the_cosmos_credential_opens() {
    let good = "a-long-random-secret-generated-by-cosmos";
    for (sent, token, want) in [
        (format!("Bearer {good}"), good, true),
        ("Bearer wrong".into(), good, false),
        (good.into(), good, false),
        ("Bearer short".into(), "short", false),
        ("Bearer {Passwords.0}{Passwords.1}{Passwords.2}".into(), "{Passwords.0}{Passwords.1}{Passwords.2}", false),
    ] {
        let headers = HeaderMap::from_iter([(header::AUTHORIZATION, sent.parse().unwrap())]);
        assert_eq!(matches_token(&headers, token), want, "{sent}");
    }
    assert!(!matches_token(&HeaderMap::new(), good));
}

#[tokio::test]
async fn a_new_install_starts_empty_and_polite() {
    let made = tempfile::tempdir().unwrap();
    let file = made.path().join("config.toml");
    assert!(first(&file, "http://tv.example.org".into(), "http://altmount:8080".into()).is_err());
    write(&file, &first(&file, "https://tv.example.org/".into(), "http://altmount:8080".into()).unwrap()).unwrap();
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    let config = Config::load(&file).unwrap();
    assert_eq!((config.public_url.as_str(), config.catalog_time.as_str()), ("https://tv.example.org", "03:45"));
    assert!(config.indexers.is_empty() && config.data_dir == made.path());

    let site = Site::new(|_| {}).await;
    assert!(!ready(&site.app));
    let front = site.get("/admin").await;
    assert!(front.contains("Kom i gang") && front.contains("Der mangler 5 ting"), "{front}");
    for profile in [Profile::Main, Profile::Kids] {
        let person = people::add(&site.app, &format!("{profile:?}"), profile, None).unwrap();
        let manifest: Value = serde_json::from_str(&site.get(&format!("/{}/manifest.json", person.token)).await).unwrap();
        assert!(manifest["catalogs"].is_array());
        let streams: Value = serde_json::from_str(&site.get(&format!("/{}/stream/movie/tt0000001.json", person.token)).await).unwrap();
        // A child has no titles yet, so nothing it asks for is allowed.
        let cards = streams["streams"].as_array().unwrap();
        assert_eq!(cards.len(), usize::from(profile == Profile::Main));
        assert!(cards.iter().all(|card| card["title"].as_str().unwrap().contains("ikke sat op endnu")));
    }
    assert!(site.get("/admin").await.contains("kopiér adressen ind i Nuvio, og start en film"));
    assert!(site.get("/admin/forbindelser").await.contains("Mangler: Usenet-server, TMDB, Indexer"));
}

/// AltMount with its list of servers. The right password is `private-news`.
#[derive(Clone, Default)]
struct AltMount(Arc<Mutex<(Vec<Value>, bool)>>);

impl Respond for AltMount {
    fn respond(&self, asked: &Asked) -> ResponseTemplate {
        let (servers, playback) = &mut *self.0.lock().unwrap();
        let body: Value = asked.body_json().unwrap_or_default();
        let at: Vec<&str> = asked.url.path().trim_start_matches("/api/").split('/').collect();
        let answer = match (asked.method.as_str(), at.as_slice()) {
            ("GET", ["config"]) => json!({ "providers": servers, "stremio": { "enabled": playback }, "api_key": "private-alt" }),
            ("PATCH", ["config", "stremio"]) => {
                *playback = body["stremio"]["enabled"] == true;
                json!({})
            }
            ("POST", ["providers", "test"]) if body["password"] == "private-news" && body["tls"] == true => json!({ "success": true }),
            ("POST", ["providers", "test"]) => json!({ "success": false, "error_message": "481 bad login private-wrong" }),
            ("POST", ["providers"]) => {
                servers.push(body);
                servers.last_mut().unwrap()["id"] = "provider_1".into();
                json!({})
            }
            ("PUT", ["providers", "provider_1"]) => {
                servers[0].as_object_mut().unwrap().extend(body.as_object().unwrap().clone());
                json!({})
            }
            ("DELETE", ["providers", "provider_1"]) => {
                servers.clear();
                json!({})
            }
            _ => return ResponseTemplate::new(404),
        };
        ResponseTemplate::new(200).set_body_json(json!({ "success": true, "data": answer }))
    }
}

#[tokio::test]
async fn usenet_servers_live_in_altmount() {
    let site = Site::new(|_| {}).await;
    let altmount = AltMount::default();
    let server = |id, port, password, most, on| {
        [
            ("id", id),
            ("host", "news.example.org"),
            ("port", port),
            ("username", "member"),
            ("password", password),
            ("connections", most),
            ("on", on),
        ]
    };
    let down = site.send("usenet", &server("", "563", "private-news", "20", "ja")).await.unwrap_err();
    assert!(down.contains("AltMount sagde nej (fejl 404)"), "{down}");

    Mock::given(path_regex("^/api/")).respond_with(altmount.clone()).mount(&site.net).await;
    let wrong = site.send("usenet", &server("", "563", "private-wrong", "20", "ja")).await.unwrap_err();
    assert!(wrong.contains("afviste brugernavnet eller adgangskoden") && wrong.contains("value=\"news.example.org\""), "{wrong}");
    assert!(altmount.0.lock().unwrap().0.is_empty() && site.now().altmount.api_key.is_empty());
    assert!(site.send("usenet", &server("", "563", "", "20", "ja")).await.unwrap_err().contains("Skriv adgangskoden."));

    // Sent twice, as after a lost answer: still one server.
    for _ in 0..2 {
        assert_eq!(
            site.send("usenet", &server("", "563", "private-news", "20", "ja")).await.unwrap(),
            "/admin/forbindelser?ok=usenet&sted=usenet#usenet"
        );
    }
    assert_eq!(site.now().altmount.api_key, "private-alt");
    assert!(!site.app.config.data_dir.join("providers.toml").exists());
    altmount.0.lock().unwrap().0[0]["min_connections_alive"] = 3.into();
    // The password stays when the field is empty, but never goes to another server.
    let moved = site.send("usenet", &server("provider_1", "443", "", "8", "ja")).await.unwrap_err();
    assert!(moved.contains("Skriv også adgangskoden"), "{moved}");
    assert!(site.send("usenet", &server("provider_1", "563", "", "8", "nej")).await.unwrap().contains("ok=usenet-uproevet"));
    {
        let state = altmount.0.lock().unwrap();
        let saved = &state.0[0];
        assert!(state.1 && state.0.len() == 1);
        assert_eq!((&saved["password"], &saved["min_connections_alive"]), (&json!("private-news"), &json!(3)));
        assert_eq!((&saved["max_connections"], &saved["enabled"]), (&json!(8), &json!(false)));
    }
    let page = site.get("/admin/forbindelser").await;
    assert!(page.contains("news.example.org") && page.contains("Slået fra") && !page.contains("private-"));
    assert!(site.send("usenet/fjern", &[("id", "provider_9")]).await.is_err());
    site.send("usenet/fjern", &[("id", "provider_1")]).await.unwrap();
    assert!(altmount.0.lock().unwrap().0.is_empty());
}

#[tokio::test]
async fn an_altmount_with_its_own_login_is_left_to_the_owner() {
    let site = Site::new(|c| c.altmount.api_key = "by-hand".into()).await;
    Mock::given(path("/api/config")).respond_with(ResponseTemplate::new(401)).mount(&site.net).await;
    let page = site.get("/admin/forbindelser").await;
    assert!(page.contains("kan kun rettes i AltMount") && page.contains("Mangler: TMDB, Indexer"), "{page}");
}

/// Everybody may ask what it can do; only a search looks at the key.
async fn newznab(net: &MockServer, key: &str) {
    let xml = |text: &str| ResponseTemplate::new(200).set_body_string(text);
    let search = Mock::given(path("/api")).and(query_param("t", "search"));
    let caps = r#"<caps><searching><search available="yes"/></searching></caps>"#;
    Mock::given(path("/api")).and(query_param("t", "caps")).respond_with(xml(caps)).mount(net).await;
    let good = r#"<rss><channel><apilimits apicurrent="1" apimax="100"/></channel></rss>"#;
    search.and(query_param("apikey", key)).respond_with(xml(good)).with_priority(1).mount(net).await;
    let refused = format!(r#"<error code="100" description="{NEW} is wrong"/>"#);
    Mock::given(path("/api")).and(query_param("t", "search")).respond_with(xml(&refused)).mount(net).await;
}

#[tokio::test]
async fn an_indexer_is_added_changed_and_removed() {
    let site = Site::new(|c| {
        c.indexers.push(Indexer { username: "by hand".into(), ..indexer("Old", "https://old.example.org") });
        c.measure_time = "04:44".into();
    })
    .await;
    newznab(&site.net, KEY).await;
    let address = site.net.uri();
    for (choice, url, key, says) in [
        ("", "", KEY, "Vælg en indexer"),
        ("Ukendt", "", KEY, "Vælg en indexer"),
        ("andet", "http://one.example.org", KEY, "https"),
        ("andet", "https://key@one.example.org/api", KEY, "https"),
        ("andet", "https://one.example.org/api?apikey=x", KEY, "https"),
        ("andet", "one.example.org", "", "Indsæt nøglen"),
        ("andet", "one.example.org", "to nøgler", "mellemrum"),
        ("andet", "https://www.old.example.org/api", KEY, "Old er der allerede"),
        ("OldBoys", "", KEY, "både token og PID"),
        ("andet", address.as_str(), NEW, "afviste nøglen"),
    ] {
        let page = site.send("indexer", &[("choice", choice), ("url", url), ("key", key)]).await.unwrap_err();
        assert!(page.contains(says), "{choice} {url}: {page}");
    }
    assert_eq!(site.now().indexers.len(), 1);

    // The wrong key a moment ago does not hold the right one back.
    site.send("indexer", &[("choice", "andet"), ("url", &address), ("key", KEY), ("searches", "50")]).await.unwrap();
    let app = site.app.current();
    let added = site.now().indexers[1].clone();
    assert_eq!((added.name.as_str(), added.api_key.as_str(), added.searches_per_day), ("127.0.0.1", KEY, 50));
    assert!(budget::usage(&app).iter().all(|u| u.cooling_down_until.is_none()));
    let page = site.get("/admin/forbindelser").await;
    assert!(page.contains("slutter på 1234") && !page.contains(KEY));

    // A wrong new key: the old one stays, and the indexer in use is not stopped.
    let page = site.send("indexer", &[("name", "127.0.0.1"), ("key", NEW), ("searches", "60")]).await.unwrap_err();
    assert!(page.contains("Der er ikke ændret noget.") && page.contains("value=\"60\""), "{page}");
    let same = site.now().indexers[1].clone();
    assert_eq!((same.api_key.as_str(), same.searches_per_day), (KEY, 50));
    assert!(budget::usage(&app).iter().all(|u| u.cooling_down_until.is_none()));

    // No key: the saved one is kept, tested and saved with the rest.
    site.send("indexer", &[("name", "127.0.0.1"), ("key", ""), ("searches", "60"), ("grabs", "5")]).await.unwrap();
    let kept = site.now().indexers[1].clone();
    assert_eq!((kept.api_key.as_str(), kept.searches_per_day, kept.grabs_per_day), (KEY, 60, 5));

    // Switched off: nobody is asked.
    let before = site.net.received_requests().await.unwrap().len();
    assert!(site.send("indexer", &[("name", "Old"), ("on", "nej")]).await.unwrap().contains("ok=indexer-slukket"));
    site.send("indexer", &[("choice", "NZBgeek"), ("key", KEY), ("on", "nej")]).await.unwrap();
    assert_eq!(site.net.received_requests().await.unwrap().len(), before);
    let config = site.now();
    assert!(config.indexers[0].disabled && config.indexers[0].username == "by hand" && config.indexers[0].pause_ms == 1);
    assert_eq!(config.indexers[2].url, "https://api.nzbgeek.info/api");
    assert_eq!((config.measure_time.as_str(), config.admin_password.as_str()), ("04:44", PASSWORD));

    site.send("indexer/fjern", &[("name", "127.0.0.1")]).await.unwrap();
    assert_eq!(site.now().indexers.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Old", "NZBgeek"]);
    assert!(site.send("indexer", &[("name", "127.0.0.1"), ("key", KEY)]).await.is_err());
}

#[tokio::test]
async fn oldboys_has_a_token_and_a_pid() {
    let site = Site::new(|c| {
        c.indexers.push(Indexer { kind: "oldboys".into(), password: "private-old-pid".into(), ..indexer("OldBoys", &c.altmount.url) })
    })
    .await;
    let list = Mock::given(path("/api/nzbs/filter"));
    list.and(has_header("authorization", format!("Bearer {NEW}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [] })))
        .mount(&site.net)
        .await;
    Mock::given(path("/api/nzbs/filter")).respond_with(ResponseTemplate::new(401)).with_priority(9).mount(&site.net).await;
    assert!(site.send("indexer", &[("name", "OldBoys"), ("key", "private-wrong")]).await.unwrap_err().contains("afviste nøglen"));
    assert!(site.send("indexer", &[("name", "OldBoys"), ("key", NEW)]).await.unwrap().contains("ok=oldboys"));
    let saved = &site.now().indexers[0];
    assert_eq!((saved.api_key.as_str(), saved.password.as_str()), (NEW, "private-old-pid"));
}

#[tokio::test]
async fn the_three_keys() {
    let site = Site::new(|c| c.keys.tmdb = KEY.into()).await;
    let ok = |body| ResponseTemplate::new(200).set_body_json(body);
    for key in [KEY, NEW] {
        let good = Mock::given(path("/configuration")).and(has_header("authorization", format!("Bearer {key}").as_str()));
        good.respond_with(ok(json!({ "images": {} }))).mount(&site.net).await;
    }
    Mock::given(path("/configuration")).respond_with(ResponseTemplate::new(401)).with_priority(9).mount(&site.net).await;
    Mock::given(path("/login"))
        .and(body_partial_json(json!({ "apikey": NEW })))
        .respond_with(ok(json!({ "data": { "token": "t" } })))
        .mount(&site.net)
        .await;
    Mock::given(path("/user")).and(query_param("apikey", NEW)).respond_with(ok(json!({ "user_id": 1 }))).mount(&site.net).await;
    Mock::given(path("/user"))
        .respond_with(ok(json!({ "error": "Invalid API key private-wrong" })))
        .with_priority(9)
        .mount(&site.net)
        .await;

    let asked = || site.app.db.setting::<Value>("job:catalog").unwrap().unwrap_or_default()["asked"] == true;
    // The right key first: the wrong one must not be hidden by that answer.
    site.send("tmdb", &[("key", "")]).await.unwrap();
    assert!(asked(), "nothing has been built yet");
    for (service, says) in [("tmdb", "TMDB afviste nøglen"), ("tvdb", "TVDB svarer med fejl 404"), ("mdblist", "MDBList afviste nøglen")]
    {
        let page = site.send(service, &[("key", "private-wrong")]).await.unwrap_err();
        assert!(page.contains(says), "{service}: {page}");
    }
    let config = site.now();
    assert_eq!((config.keys.tmdb.as_str(), config.keys.tvdb.as_str(), config.keys.mdblist.as_str()), (KEY, "", ""));

    // Written by hand since the start: it stays and counts.
    let mut by_hand = config;
    by_hand.catalog_time = "05:05".into();
    write(&site.app.config.path, &by_hand).unwrap();
    for service in ["tmdb", "tvdb", "mdblist"] {
        site.send(service, &[("key", NEW)]).await.unwrap();
    }
    let config = site.now();
    assert_eq!([&config.keys.tmdb, &config.keys.tvdb, &config.keys.mdblist], [NEW; 3]);
    assert_eq!(config.catalog_time, "05:05");
    assert_eq!(*site.app.config.keys.tmdb, *KEY, "a film that is playing keeps the settings it began with");
    assert!(site.send("tmdb/fjern", &[]).await.is_err(), "nothing works without it");
    site.send("tvdb/fjern", &[]).await.unwrap();
    assert_eq!(site.now().keys.tvdb, "");
}

#[tokio::test]
async fn a_file_that_cannot_be_read_or_written_stays_as_it_is() {
    let site = Site::new(|c| c.keys.tvdb = KEY.into()).await;
    let file = &site.app.config.path;
    std::fs::write(file, "halvt skrevet = \"private-").unwrap();
    assert!(site.send("tvdb/fjern", &[]).await.unwrap_err().contains("kan ikke læses"));
    assert_eq!(std::fs::read_to_string(file).unwrap(), "halvt skrevet = \"private-");
    assert_eq!(site.app.current().config.keys.tvdb, KEY);
    assert!(write(file, &Config::default()).is_err(), "settings that could not start the program");
    assert_eq!(std::fs::read_dir(site.folder.path()).unwrap().count(), 1, "nothing is left behind");
}

#[tokio::test]
async fn usenet_mirrors_only_successful_changes() {
    let site = Site::new(|c| c.usenet.mode = crate::config::Mode::Auto).await;
    Mock::given(path_regex("^/api/")).respond_with(AltMount::default()).mount(&site.net).await;
    let path = site.app.config.data_dir.join("providers.toml");
    let server = |port, password, most, on| {
        [("host", "news.example.org"), ("port", port), ("username", "member"), ("password", password), ("connections", most), ("on", on)]
    };
    assert!(site.send("usenet", &server("563", "private-wrong", "8", "ja")).await.is_err());
    assert!(!path.exists());
    site.send("usenet", &server("563", "private-news", "8", "ja")).await.unwrap();
    let read = || fs::read_to_string(&path).unwrap().parse::<toml::Value>().ok().unwrap();
    let mut file = read();
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(file["providers"][0]["user"].as_str() == Some("member"));
    file["providers"][0]["backup"] = true.into();
    fs::write(&path, toml::to_string(&file).unwrap()).unwrap();
    let edit = |port, password, on| {
        let mut fields = server(port, password, "12", on).to_vec();
        fields.push(("id", "provider_1"));
        fields
    };
    site.send("usenet", &edit("563", "", "ja")).await.unwrap();
    let file = read();
    let saved = &file["providers"][0];
    assert!(saved["password"].as_str() == Some("private-news"));
    assert_eq!(saved["max_connections"].as_integer(), Some(12));
    site.send("usenet", &edit("443", "private-news", "ja")).await.unwrap();
    let file = read();
    assert_eq!(file["providers"].as_array().unwrap().len(), 1);
    assert_eq!(file["providers"][0]["port"].as_integer(), Some(443));
    assert_eq!(file["providers"][0]["backup"].as_bool(), Some(true));
    site.send("usenet", &edit("443", "", "nej")).await.unwrap();
    assert!(read()["providers"].as_array().unwrap().is_empty());
    fs::remove_file(&path).unwrap();
    site.send("usenet", &edit("443", "", "ja")).await.unwrap();
    assert!(!path.exists());
    site.send("usenet", &edit("443", "private-news", "ja")).await.unwrap();
    site.send("usenet/fjern", &[("id", "provider_1")]).await.unwrap();
    assert!(read()["providers"].as_array().unwrap().is_empty());
    fs::write(&path, "[").unwrap();
    site.send("usenet", &server("563", "private-news", "8", "ja")).await.unwrap();
    assert!(fs::read_to_string(&path).unwrap() == "[");
}
