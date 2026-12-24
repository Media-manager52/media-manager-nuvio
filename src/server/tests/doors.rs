//! The owner's door, personal links and files, asked through the router.
use std::{io::Write, sync::Arc, time::Duration};

use futures::StreamExt;

use super::*;

const PASSWORD: &str = "password=test-password-test-password-test";
const OURS: (&str, &str) = ("sec-fetch-site", "same-origin");

impl Home {
    async fn log_in(&self) -> String {
        let (_, headers, _) = self.send("POST", "/admin/login", &[OURS], PASSWORD).await;
        headers[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_string()
    }
}

/// Some proxies add their own `X-Forwarded-For` line below the visitor's.
#[test]
fn a_visitor_cannot_choose_their_address() {
    let proxy = SocketAddr::from(([172, 18, 0, 1], 9));
    for (lines, want) in [
        (&["198.51.100.7"][..], "198.51.100.7"),
        (&["203.0.113.1, 198.51.100.7"], "198.51.100.7"),
        (&["203.0.113.1", "198.51.100.7"], "198.51.100.7"),
        (&[], "172.18.0.1"),
    ] {
        let headers = lines.iter().map(|line| (header::HeaderName::from_static("x-forwarded-for"), line.parse().unwrap())).collect();
        assert_eq!(client_address(&headers, proxy), want, "{lines:?}");
    }
    let mut headers = HeaderMap::new();
    headers.insert("x-forwarded-for", "203.0.113.1".parse().unwrap());
    assert_eq!(client_address(&headers, SocketAddr::from(([198, 51, 100, 9], 9))), "198.51.100.9", "not through a proxy");
}

#[tokio::test]
async fn a_replaced_or_removed_address_stops_what_it_plays() {
    for button in ["ny-adresse", "fjern"] {
        let home = home().await;
        let film = home.folder.path().join("mount/nuvio/0.mkv");
        std::fs::File::options().write(true).open(film).unwrap().set_len(16 << 20).unwrap();
        let cookie = home.log_in().await;
        let old = format!("/{}/usenet/choice0", home.kid.token);
        let request = Request::builder().uri(&old).extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 9))));
        let answer = home.router.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(answer.status(), 200);
        let mut film = answer.into_body().into_data_stream();
        assert!(film.next().await.unwrap().is_ok());

        let path = format!("/admin/personer/{}/{button}", home.kid.id);
        assert_eq!(home.send("POST", &path, &[OURS, ("cookie", &cookie)], "").await.0, 303);
        let mut sent = 0;
        let ended = loop {
            match film.next().await {
                Some(Ok(part)) => sent += part.len(),
                end => break end,
            }
        };
        assert!(matches!(ended, Some(Err(_))) && sent < 8 << 20, "{button}: the film went on, {sent} bytes");
        for path in ["usenet/choice0", "manifest.json", "min-side", "uden-unge/min-side", "configure", "art/logo.png"] {
            let (status, headers, text) = home.send("GET", &format!("/{}/{path}", home.kid.token), &[], "").await;
            assert_eq!((status, text.as_str(), headers.get("location")), (StatusCode::NOT_FOUND, "", None), "{button}: {path}");
        }
        if button == "ny-adresse" {
            let new = people::all(&home.app).unwrap().into_iter().find(|p| p.id == home.kid.id).unwrap().token;
            assert!(new.len() == 48 && new != home.kid.token);
            let (status, _, text) = home.send("GET", &format!("/{new}/usenet/choice0"), &[("range", "bytes=0-9")], "").await;
            assert_eq!((status, text.as_str()), (StatusCode::PARTIAL_CONTENT, "Navn-Klump"), "the new address may go on at once");
        }
    }
}

/// A form that never ends must not hold a connection for ever.
#[tokio::test]
async fn a_form_that_never_ends_is_given_up() {
    let home = home().await;
    for path in ["/admin/login".to_string(), format!("/{}/min-side", home.kid.token)] {
        let never = Body::from_stream(futures::stream::pending::<Result<Vec<u8>, std::io::Error>>());
        let request = Request::builder().method("POST").uri(&path).header(OURS.0, OURS.1).header("content-type", "text/plain");
        let request = request.extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 9)))).body(never).unwrap();
        let answer = tokio::time::timeout(Duration::from_secs(5), home.router.clone().oneshot(request)).await;
        assert_eq!(answer.expect("still waiting").unwrap().status(), 413, "{path}");
    }
    let large = "x".repeat(20 << 10);
    assert_eq!(home.send("POST", "/admin/login", &[OURS], &large).await.0, 413);
}

/// The database, the settings and the backups hold every key and address.
#[tokio::test]
async fn no_address_leads_to_the_data_folder() {
    let home = home().await;
    let data = home.folder.path();
    for file in ["config.toml", "mm.sqlite", "backups/mm-1.backup", "backups/a.jpg", "art/a.json", "outside.mkv"] {
        std::fs::create_dir_all(data.join(file).parent().unwrap()).unwrap();
        std::fs::write(data.join(file), "Navn-Hemmelig").unwrap();
    }
    std::fs::write(data.join("art/a.jpg"), "Navn-Billede").unwrap();
    // An upload can hold a link.
    std::fs::remove_file(data.join("mount/nuvio/0.mkv")).unwrap();
    std::os::unix::fs::symlink(data.join("outside.mkv"), data.join("mount/nuvio/0.mkv")).unwrap();
    let base = format!("/{}", home.kid.token);
    assert_eq!(home.get(&format!("{base}/art/a.jpg")).await.1, "Navn-Billede");
    assert!(!home.get(&format!("{base}/usenet/choice0")).await.1.contains("Navn-"), "a link out of the mount");
    let ups = ["", "../", "..%2f", "%2e%2e/", "%2e%2e%2f", "..%252f", "..%5c", "/", "%2f", "./", "kids/../../", "badges/../../"];
    let folder = data.display();
    for start in ["/", "/assets/", "/assets/badges/", "/admin/", &format!("{base}/"), &format!("{base}/art/"), &format!("{base}/usenet/")] {
        for up in ups {
            for file in [
                "config.toml",
                "mm.sqlite",
                "backups/mm-1.backup",
                "backups%2fa.jpg",
                "backups/a.jpg",
                "a.json",
                "a.jpg%00",
                &format!("{folder}/mm.sqlite"),
            ] {
                let path = format!("{start}{up}{file}");
                let (status, text) = home.get(&path).await;
                assert!(!text.contains("Hemmelig") && status != 200, "{path}: {status}");
            }
        }
    }
}

#[derive(Clone, Default)]
struct Log(Arc<std::sync::Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(text);
        Ok(text.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Whoever reads the log must not get anybody's address, whatever fails.
#[tokio::test]
async fn personal_addresses_are_never_logged() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt().with_max_level(tracing::Level::TRACE).with_writer(move || writer.clone()).finish();
    // With only one, `tracing` lets a test on another thread switch a log line
    // off for everybody.
    let _second = tracing::Dispatch::new(tracing_subscriber::registry());
    let _kept = tracing::subscriber::set_default(subscriber);
    // With only one, a line that another test reaches first is switched off for
    // everybody: `tracing` then asks that test's thread, which has none.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let home = home_with(ResponseTemplate::new(500)).await;
    let adult = people::all(&home.app).unwrap().into_iter().find(|p| p.name == "Far").unwrap().token;
    for path in [
        "manifest.json",
        "meta/movie/tt0000006.json",
        "meta/movie/tmdb:106.json",
        "catalog/movie/tmdb-search-movie/search=navn.json",
        "stream/movie/tt0000006.json",
        "usenet/choice7",
        "usenet/nej",
        "min-side?q=navn",
        "collections.json",
        "besked",
        "configure",
    ] {
        home.get(&format!("/{adult}/{path}")).await;
    }
    home.send("POST", "/admin/login", &[OURS], "password=forkert-hemmelig").await;
    let cookie = home.log_in().await;
    home.send("POST", &format!("/admin/personer/{}/ny-adresse", home.kid.id), &[OURS, ("cookie", &cookie)], "").await;
    let log = String::from_utf8_lossy(&log.0.lock().unwrap()).to_string();
    assert!(log.contains("wrong admin password") && log.contains("tmdb-search-movie"), "nothing was logged: {log}");
    let secrets = [adult.as_str(), &home.kid.token, "forkert-hemmelig", cookie.split('=').nth(1).unwrap(), "test-password"];
    for secret in secrets {
        assert!(!log.contains(secret), "{log}");
    }
}

/// Matching 60,000 letters against every title kept a thread busy for ten seconds.
#[tokio::test]
async fn a_search_as_long_as_a_book_is_not_made() {
    let home = home().await;
    for row in ["kf-search", "kf-pop"] {
        for (spaces, found) in [(5, true), (200, false)] {
            let search = format!("navn-klump{}2020", "%20".repeat(spaces));
            let (status, text) = home.get(&format!("/{}/catalog/movie/{row}/search={search}.json", home.kid.token)).await;
            assert!(status == 200 && text.contains(KLUMP.3) == found, "{row} {spaces}: {text}");
        }
    }
}
