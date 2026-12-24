use super::*;
use crate::app::App;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use tower::ServiceExt;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_partial_json, method, path, query_param},
};

const TOKEN: &str = "a-long-random-secret-generated-by-cosmos";
fn state(path: &Path) -> Arc<Install> {
    Arc::new(Install {
        path: path.join("config.toml"),
        public: "https://tv.example.org".into(),
        alt: "http://altmount:8080".into(),
        token: TOKEN.into(),
        gate: Mutex::new(()),
        done: Notify::new(),
    })
}
fn fields() -> Fields {
    [
        ("tmdb", "private-tmdb"),
        ("url1", "https://one.example.org/api"),
        ("key1", "private-index"),
        ("host", "news.example.org"),
        ("username", "member"),
        ("password", "private-news"),
        ("port", "563"),
        ("connections", "4"),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .collect()
}

#[tokio::test]
async fn setup_only_behind_cosmos_and_same_origin() {
    let dir = tempfile::tempdir().unwrap();
    let router = routes(state(dir.path()));
    for (verb, token, origin, status) in [
        ("GET", "", "", 404),
        ("GET", "wrong", "", 404),
        ("GET", TOKEN, "", 200),
        ("POST", TOKEN, "cross-site", 403),
        ("POST", TOKEN, "", 403),
        ("POST", TOKEN, "same-origin", 422),
    ] {
        let req = Request::builder()
            .method(verb)
            .uri("/admin")
            .header("authorization", format!("Bearer {token}"))
            .header("sec-fetch-site", origin)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from("tmdb=private-tmdb"))
            .unwrap();
        let r = router.clone().oneshot(req).await.unwrap();
        assert_eq!(r.status(), status);
        let body = String::from_utf8(to_bytes(r.into_body(), 65536).await.unwrap().to_vec()).unwrap();
        assert!(!body.contains(TOKEN) && !body.contains("private-tmdb"));
        if status == 200 {
            assert!(body.contains("Gør Nuvio klar") && body.contains("key12"))
        }
    }
    assert!(!dir.path().join("config.toml").exists());
}

#[test]
fn rejects_partial_or_unsafe_indexers() {
    let dir = tempfile::tempdir().unwrap();
    let s = state(dir.path());
    for (k, v) in [
        ("tmdb", ""),
        ("key1", ""),
        ("url1", "http://one.example.org"),
        ("url1", "https://key@one.example.org/api"),
        ("url1", "https://one.example.org/api?apikey=x"),
        ("oldboys", "only-token"),
        ("url2", "https://one.example.org"),
    ] {
        let mut f = fields();
        f.insert(k.into(), v.into());
        f.insert("key2".into(), if k == "url2" { "another".into() } else { "".into() });
        assert!(settings(&s, &f).is_err(), "{k}");
    }
}

#[tokio::test]
async fn cosmos_install_retries_without_duplicating_news_login() {
    let dir = tempfile::tempdir().unwrap();
    let state = state(dir.path());
    let net = MockServer::start().await;
    let mut cfg = settings(&state, &fields()).unwrap();
    cfg.altmount.url = net.uri();
    cfg.indexers[0].url = net.uri();
    let app = App::test(dir.path(), |c, h| {
        *c = cfg.clone();
        h.tmdb = net.uri()
    });
    let response = |data| ResponseTemplate::new(200).set_body_json(data);
    Mock::given(path("/configuration"))
        .respond_with(response(json!({"images":{"secure_base_url":"https://images.test/"}})))
        .mount(&net)
        .await;
    Mock::given(path("/api"))
        .and(query_param("t", "caps"))
        .and(query_param("apikey", "private-index"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"<caps><searching><search available="yes"/></searching></caps>"#))
        .mount(&net)
        .await;
    let provider = json!({"name":"news.example.org","host":"news.example.org","port":563,"tls":true,"username":"member","enabled":true});
    let setting =
        |providers, enabled| response(json!({"data":{"providers":providers,"stremio":{"enabled":enabled},"api_key":"private-alt"}}));
    Mock::given(path("/api/config")).respond_with(setting(json!([]), false)).up_to_n_times(1).mount(&net).await;
    Mock::given(path("/api/config")).respond_with(setting(json!([provider]), true)).mount(&net).await;
    for endpoint in ["/api/providers/test", "/api/providers"] {
        Mock::given(method("POST"))
            .and(path(endpoint))
            .and(body_partial_json(json!({"tls":true,"password":"private-news"})))
            .respond_with(response(json!({"data":{"success":true}})))
            .expect(1)
            .mount(&net)
            .await;
    }
    Mock::given(method("PATCH")).and(path("/api/config/stremio")).respond_with(response(json!({"data":{}}))).expect(1).mount(&net).await;
    for _ in 0..2 {
        connections::validate(&app, &mut cfg, connections::login(&fields()).unwrap()).await.unwrap();
    }
    persist(&state.path, &cfg).unwrap();
    let loaded = Config::load(&state.path).unwrap();
    assert_eq!(loaded.altmount.api_key, "private-alt");
    assert_eq!(loaded.indexers[0].api_key, "private-index");
    assert_eq!(std::fs::metadata(&state.path).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!std::fs::read_to_string(&state.path).unwrap().contains("private-news"));
    cfg.keys.tmdb = "different".into();
    assert!(persist(&state.path, &cfg).is_err());
    assert_eq!(Config::load(&state.path).unwrap().keys.tmdb, "private-tmdb");
}
