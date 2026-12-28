use std::sync::atomic::{AtomicUsize, Ordering};

use wiremock::{
    Mock, MockServer, Request as Sent, ResponseTemplate,
    matchers::{method, path, query_param, query_param_is_missing},
};

use super::*;
use crate::model::Kind;

const KEY: &str = "s3cret-key";
const NZB: &str = r#"<?xml version="1.0" encoding="iso-8859-1"?><!DOCTYPE nzb PUBLIC "-//newzBin//DTD NZB 1.0//EN" "x"><nzb xmlns="n"><head/><file poster="p" subject="s"><groups><group>a.b</group></groups><segments><segment bytes="12" number="1">one@example</segment></segments></file></nzb>"#;

fn indexer(url: &str) -> Indexer {
    Indexer { name: "one".into(), kind: "newznab".into(), url: url.into(), api_key: KEY.into(), ..Default::default() }
}

fn items(names: &[&str]) -> String {
    let item = |n: &&str| format!(r#"<item><title>{n}</title><guid>{n}</guid><newznab:attr name="size" value="7"/></item>"#);
    format!(r#"<rss xmlns:newznab="x"><channel>{}</channel></rss>"#, names.iter().map(item).collect::<String>())
}

struct World {
    server: MockServer,
    app: App,
    one: Indexer,
    _folder: tempfile::TempDir,
}

/// A local indexer whose list of searches is already known.
async fn world() -> World {
    let server = MockServer::start().await;
    let folder = tempfile::tempdir().unwrap();
    let one = indexer(&format!("{}/api", server.uri()));
    let app = App::test(folder.path(), |c, _| c.indexers.push(one.clone()));
    app.db.cache(&modes_key(&one), &serde_json::to_vec(&Modes::default()).unwrap(), 60).unwrap();
    World { server, app, one, _folder: folder }
}

impl World {
    async fn on(&self, name: &str, value: &str, answer: ResponseTemplate) {
        Mock::given(method("GET")).and(path("/api")).and(query_param(name, value)).respond_with(answer).mount(&self.server).await;
    }

    async fn sent(&self) -> Vec<Sent> {
        self.server.received_requests().await.unwrap()
    }

    async fn find(&self, target: &Target, title: &Title, want: &str) -> Result<Vec<String>> {
        let found = search_until(&self.app, &self.one, target, title, false, |r| r.name == want).await?.0;
        Ok(found.into_iter().map(|r| r.name).collect())
    }

    async fn fetch(&self) -> Result<Vec<u8>> {
        download(&self.app, &self.one, &Release { guid: "id1".into(), ..Default::default() }, false).await
    }

    fn cooling_down(&self) -> i64 {
        let until = budget::usage(&self.app)[0].cooling_down_until;
        until.map_or(0, |until| until - crate::db::now())
    }
}

fn xml(body: impl Into<String>) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_string(body.into())
}

fn film() -> (Target, Title) {
    let title = Title { name: "Søndergaard".into(), year: 2019, imdb: Some("tt0000042".into()), ..Default::default() };
    (Target { kind: Kind::Movie, id: "tt0000042".into(), season: 0, episode: 0 }, title)
}

fn episode(n: u16) -> (Target, Title) {
    let title = Title { name: "Show".into(), tvdb: Some(77), ..Default::default() };
    (Target { kind: Kind::Series, id: "tt0000043".into(), season: 1, episode: n }, title)
}

#[tokio::test]
async fn a_film_is_asked_for_again_in_the_other_spelling_only_when_missing() {
    let w = world().await;
    w.on("q", "Soendergaard", xml(items(&["Other.2019"]))).await;
    w.on("q", "Sondergaard", xml(items(&["Other.2019", "Sondergaard.2019"]))).await;
    let (target, title) = film();
    assert_eq!(w.find(&target, &title, "Other.2019").await.unwrap(), ["Other.2019"]);
    let sent = w.sent().await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].url.query().unwrap(), format!("apikey={KEY}&o=xml&t=movie&q=Soendergaard&imdbid=0000042&limit=100&extended=1"));
    assert_eq!(w.find(&target, &title, "Sondergaard.2019").await.unwrap(), ["Other.2019", "Sondergaard.2019"]);
    assert_eq!(w.sent().await.len(), 3);
}

#[tokio::test]
async fn the_season_answer_serves_the_next_episodes() {
    let w = world().await;
    let season = Mock::given(query_param("season", "1")).and(query_param_is_missing("ep"));
    season.respond_with(xml(items(&["Show.S01E01", "Show.S01E02"]))).mount(&w.server).await;
    w.on("ep", "3", xml(items(&["Show.S01E03"]))).await;
    for (n, name, requests) in [(1, "Show.S01E01", 1), (2, "Show.S01E02", 1), (3, "Show.S01E03", 2)] {
        let (target, title) = episode(n);
        assert!(w.find(&target, &title, name).await.unwrap().contains(&name.to_string()));
        assert_eq!(w.sent().await.len(), requests, "{name}");
    }
    assert!(w.sent().await[0].url.query().unwrap().contains("t=tvsearch&q=Show&tvdbid=77&season=1&"));
    let kept = w.app.db.with(|c| c.query_row("SELECT expires_at FROM cache WHERE key LIKE 'newznab-season:%'", [], |r| r.get::<_, i64>(0)));
    assert!((kept.unwrap() - crate::db::now() - 2 * 3600).abs() <= 1);
    // Another season is another question.
    let (target, title) = episode(1);
    assert!(w.find(&Target { season: 2, ..target }, &title, "x").await.is_err());
    assert_eq!(w.sent().await.len(), 3);
}

/// Seven of ten popular seasons have more than the 100 uploads an answer holds.
#[tokio::test]
async fn a_cut_season_is_filled_up_behind_the_persons_back() {
    let w = world().await;
    let mut newest: Vec<String> = (0..99).map(|n| format!("Show.S01E09-{n}")).collect();
    newest.push("Show.S01E01-New".into());
    let newest: Vec<&str> = newest.iter().map(String::as_str).collect();
    let season = Mock::given(query_param("season", "1")).and(query_param_is_missing("ep"));
    season.respond_with(xml(items(&newest))).mount(&w.server).await;
    w.on("ep", "1", xml(items(&["Show.S01E01-New", "Show.S01E01-Old"]))).await;
    let old_row = |key: &str| w.app.db.cache(key, b"[]", -1).unwrap();
    old_row("newznab-season:one:tt9:1");
    old_row("tmdb /tv/9");
    let (target, title) = episode(1);
    // background, uploads, is there more, requests so far
    for (background, uploads, more, requests) in [(false, 100, true, 1), (true, 101, false, 2), (false, 101, false, 2)] {
        let wanted = |r: &Release| r.name.starts_with("Show.S01E01");
        let (found, rest) = search_until(&w.app, &w.one, &target, &title, background, wanted).await.unwrap();
        assert_eq!((found.len(), rest, w.sent().await.len()), (uploads, more, requests), "background {background}");
    }
    let left =
        w.app.db.with(|c| c.prepare("SELECT key FROM cache WHERE expires_at<?1")?.query_map([crate::db::now()], |r| r.get(0))?.collect());
    let left: Vec<String> = left.unwrap();
    assert_eq!(left, ["tmdb /tv/9"], "old seasons go, old title pages stay");
}

#[tokio::test]
async fn a_failed_search_is_not_an_empty_answer() {
    // answer, longest wait it may cause, words in the error
    for (answer, wait, says) in [
        (ResponseTemplate::new(429).insert_header("Retry-After", "120"), 120, "HTTP 429"),
        (ResponseTemplate::new(503).insert_header("Retry-After", "90"), 90, "HTTP 503"),
        (ResponseTemplate::new(429), 10, "HTTP 429"),
        (ResponseTemplate::new(403), 1800, "HTTP 403"),
        (ResponseTemplate::new(500), 10, "HTTP 500"),
        (ResponseTemplate::new(302).insert_header("Location", "https://other.invalid/?r=s3cret-key"), 10, "another host"),
        (xml(format!(r#"<error code="100" description="bad key {KEY}"/>"#)), 1800, "error 100"),
        (xml(r#"<error code="500" description="Request limit reached"/>"#), 3600, "error 500"),
        (xml(r#"<error code="910"/>"#), 10, "error 910"),
        (xml(r#"<error code="201"/>"#), 0, "error 201"),
        (xml("<html><body>maintenance</body></html>"), 10, "not a search result"),
        (xml("<rss><channel><item><title>Cut"), 10, "not a search result"),
    ] {
        let w = world().await;
        Mock::given(method("GET")).respond_with(answer).mount(&w.server).await;
        let (target, title) = episode(1);
        let error = search_until(&w.app, &w.one, &target, &title, false, |_| true).await.unwrap_err();
        let first = if wait > 0 { w.sent().await.len() } else { 1 };
        assert_eq!(first, 1, "{says}: nothing more is sent to an indexer that said stop");
        assert!((w.cooling_down() - wait).abs() <= 1, "{says}: {}", w.cooling_down());
        let text = format!("{error:#}");
        assert!(text.contains(says), "{text}");
        assert_eq!(error.is::<Unavailable>(), wait > 0, "{text}");
        assert!(!text.contains(KEY) && !text.contains("http://") && !text.contains("invalid"), "{text}");
    }
}

#[tokio::test]
async fn the_stated_limit_is_respected() {
    let w = world().await;
    let limits = r#"<newznab:apilimits apicurrent="100" apimax="100"/>"#;
    w.on("t", "movie", xml(items(&["Film"]).replace("<channel>", &format!("<channel>{limits}")))).await;
    let (target, title) = film();
    w.find(&target, &title, "Film").await.unwrap();
    assert!(w.find(&target, &title, "Film").await.unwrap_err().to_string().contains("no searches left"));
}

#[tokio::test]
async fn the_searches_an_indexer_has_are_asked_for_once() {
    let w = world().await;
    w.app.db.with(|c| c.execute("DELETE FROM cache", [])).unwrap();
    w.on("t", "caps", xml(r#"<caps><searching><search available="yes" supportedParams="q"/></searching></caps>"#)).await;
    w.on("t", "search", xml(items(&["Film"]))).await;
    let (target, title) = film();
    for _ in 0..2 {
        search_until(&w.app, &w.one, &target, &title, true, |_| true).await.unwrap();
    }
    let sent = w.sent().await;
    assert_eq!(sent.len(), 3);
    assert!(sent[1].url.query().unwrap().contains("t=search&q=Soendergaard+2019&cat=2000&"));
}

#[tokio::test]
async fn no_sport_where_it_is_not_wanted() {
    let mut w = world().await;
    w.one.no_sport = true;
    let target = Target { kind: Kind::Movie, id: "ufc:2026-11-21".into(), season: 0, episode: 0 };
    assert!(w.find(&target, &Title { name: "UFC 322".into(), ..Default::default() }, "x").await.unwrap().is_empty());
    assert!(w.sent().await.is_empty());
}

#[tokio::test]
async fn downloads_an_nzb_also_gzipped_and_by_redirect() {
    use std::io::Write;
    let mut packed = flate2::write::GzEncoder::new(vec![], Default::default());
    packed.write_all(NZB.as_bytes()).unwrap();
    let w = world().await;
    let files = MockServer::start().await;
    let calls = AtomicUsize::new(0);
    let away = format!("{}/file?id=1&r={KEY}", files.uri());
    Mock::given(path("/file")).respond_with(xml(NZB)).mount(&files).await;
    Mock::given(path("/moved")).respond_with(ResponseTemplate::new(302).insert_header("Location", away)).mount(&w.server).await;
    let packed = packed.finish().unwrap();
    let get = Mock::given(query_param("t", "get")).and(query_param("id", "id1"));
    get.respond_with(move |_: &Sent| match calls.fetch_add(1, Ordering::SeqCst) {
        0 => xml(NZB),
        1 => ResponseTemplate::new(200).set_body_bytes(packed.clone()),
        _ => ResponseTemplate::new(302).insert_header("Location", format!("/moved?r={KEY}").as_str()),
    })
    .mount(&w.server)
    .await;
    for _ in 0..3 {
        assert_eq!(w.fetch().await.unwrap(), NZB.as_bytes());
    }
    assert!(w.sent().await[3].url.as_str().ends_with(&format!("/moved?r={KEY}")));
    assert_eq!(files.received_requests().await.unwrap()[0].url.query(), Some("id=1"));
    assert_eq!(budget::usage(&w.app)[0].grabs_today, 3);
}

#[tokio::test]
async fn a_failed_download_says_whose_fault_it_is() {
    // answer, wait, is the indexer (and not the upload) the problem
    for (answer, wait, indexer) in [
        (ResponseTemplate::new(404), 0, false),
        (xml(r#"<error code="300" description="No such item"/>"#), 0, false),
        (xml("<nzb></nzb>"), 0, false),
        (xml(&NZB[..NZB.len() - 9]), 0, false),
        (xml(r#"<error code="501" description="Download limit reached"/>"#), 3600, true),
        (xml("<!DOCTYPE html><html><body><p>log in</body></html>"), 10, true),
        (ResponseTemplate::new(302).insert_header("Location", "https://10.0.0.1/x"), 10, true),
        (ResponseTemplate::new(302).insert_header("Location", "/api?t=get&id=id1"), 10, true),
    ] {
        let w = world().await;
        w.on("t", "get", answer).await;
        w.on("t", "movie", xml(items(&["Film"]))).await;
        let error = w.fetch().await.unwrap_err();
        assert_eq!(error.is::<Unavailable>(), indexer, "{error:#}");
        assert!((w.cooling_down() - wait).abs() <= 1, "{error:#}: {}", w.cooling_down());
        if wait == 3600 {
            // The search limit is another one.
            let (target, title) = film();
            w.find(&target, &title, "Film").await.unwrap();
        }
    }
}

#[test]
fn upload_ids() {
    let id = "0e415c0b-6943-4f00-88ab-415d70388531";
    for (guid, want) in [
        (id.to_string(), true),
        (format!("https://nzbfinder.ws/details/{id}"), true),
        (format!("https://nzbfinder.ws/details/{id}/"), false),
        (format!("https://nzbfinder.ws/details/{id}?apikey=secret"), false),
        (format!("https://user:secret@nzbfinder.ws/details/{id}"), false),
        (format!("https://other.example/details/{id}"), false),
        (format!("http://nzbfinder.ws/details/{id}"), false),
        (format!("https://nzbfinder.ws/download/{id}"), false),
        ("https://nzbfinder.ws/details/0e41%2F6943".into(), false),
        ("weak:abcdef".into(), false),
        (String::new(), false),
    ] {
        assert_eq!(upload_id(&indexer("https://nzbfinder.ws/api"), &guid).as_deref(), want.then_some(id), "{guid}");
    }
}

#[test]
fn download_addresses() {
    let hex = "0123456789abcdef0123456789abcdef";
    for (site, link, want) in [
        (
            "https://news.example/api",
            "https://news.example/getnzb/x",
            format!("https://news.example/api?apikey={KEY}&o=xml&t=get&id={hex}"),
        ),
        ("https://news.example", "", format!("https://news.example/api?apikey={KEY}&o=xml&t=get&id={hex}")),
        ("https://abnzb.com/api", "https://abnzb.com/getnzb/{id}.nzb&i=42", format!("https://abnzb.com/getnzb/{hex}.nzb&i=42&r={KEY}")),
        (
            "https://msgnews.live/api",
            "https://msgnews.live/getnzb/{id}.nzb&i=4",
            format!("https://www.msgnews.live/getnzb/{hex}.nzb&i=4&r={KEY}"),
        ),
        // Another upload's link, or another host's, is not trusted.
        (
            "https://abnzb.com/api",
            "https://abnzb.com/getnzb/ffff.nzb&i=42",
            format!("https://abnzb.com/api?apikey={KEY}&o=xml&t=get&id={hex}"),
        ),
        (
            "https://abnzb.com/api",
            "https://evil.example/getnzb/{id}.nzb&i=42",
            format!("https://abnzb.com/api?apikey={KEY}&o=xml&t=get&id={hex}"),
        ),
        (
            "https://nzbfinder.ws/api",
            "https://nzbfinder.ws/api/v1/getnzb?id={id}.nzb",
            format!("https://nzbfinder.ws/api/v1/getnzb?id={hex}.nzb&apikey={KEY}"),
        ),
        ("https://treasure-maps.com/api", "", format!("https://file.treasure-maps.com/getnzb/{hex}?r={KEY}")),
    ] {
        let release = Release { guid: hex.into(), link: link.replace("{id}", hex), ..Default::default() };
        assert_eq!(download_address(&indexer(site), &release).unwrap().as_str(), want, "{site} {link}");
    }
}

#[tokio::test]
async fn a_cut_connection_is_tried_once_more() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let one = indexer(&format!("http://{}/api", listener.local_addr().unwrap()));
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |c, _| c.indexers.push(one.clone()));
    // Cut, answered, and then only cut.
    let server = tokio::spawn(async move {
        for n in 0..4 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0; 4096]).await;
            if n == 1 {
                let answer = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{NZB}", NZB.len());
                socket.write_all(answer.as_bytes()).await.unwrap();
            }
        }
    });
    let release = Release { guid: "id1".into(), ..Default::default() };
    assert!(download(&app, &one, &release, false).await.is_ok());
    assert!(budget::usage(&app)[0].cooling_down_until.is_none());
    assert_eq!(budget::usage(&app)[0].grabs_today, 2, "both count");
    let error = download(&app, &one, &release, false).await.unwrap_err();
    assert!(error.is::<Unavailable>() && budget::usage(&app)[0].cooling_down_until.is_some());
    server.await.unwrap();
}
