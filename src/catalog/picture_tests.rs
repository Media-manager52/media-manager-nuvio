use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path};

use super::*;

const BASE: &str = "https://addon.test/token";

fn item() -> Item {
    Item {
        name: "Fro/st: 100% æøå".into(),
        background: format!("{TMDB}w1280/back1.jpg"),
        logo: format!("{TMDB}w500/logo1.png"),
        poster: format!("{TMDB}w500/poster1.jpg"),
        ..Default::default()
    }
}

/// What the server gets of an address, decoded.
fn parts(address: &str) -> Vec<String> {
    let url = url::Url::parse(address).unwrap();
    let decoded = |part: &str| url::form_urlencoded::parse(format!("x={part}").as_bytes()).next().unwrap().1.into_owned();
    url.path_segments().unwrap().skip(2).map(decoded).collect()
}

#[test]
fn an_address_says_what_to_draw() {
    let all = parts(&wide(BASE, &item(), "I dag · S1 E10").unwrap());
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    assert_eq!(
        parse(&all).unwrap(),
        Drawing::Wide { back: "back1.jpg", logo: Some("logo1.png"), name: "Fro st: 100% æøå", badge: "I dag · S1 E10" }
    );
    let plain = parts(&wide(BASE, &Item { logo: String::new(), ..item() }, "").unwrap());
    assert_eq!(plain[1..], ["back1.jpg", "-", "Fro st: 100% æøå", "-.jpg"]);
    let top = parts(&numbered(BASE, &item(), 10).unwrap());
    assert_eq!(top, ["top", "10", "poster1.jpg.jpg"]);
    for other in
        ["https://evil.test/t/p/w500/a.jpg", "https://image.tmdb.org/t/p/w500/../a.jpg", "https://image.tmdb.org/t/p/w500/a.svg", ""]
    {
        assert_eq!(wide(BASE, &Item { background: other.into(), ..item() }, ""), None, "{other}");
    }
}

#[test]
fn nothing_else_can_be_drawn() {
    let long = "x".repeat(LONGEST_TEXT + 1);
    for parts in [
        &["wide", "../a.jpg", "-", "n", "-.jpg"][..],
        &["wide", "a.jpg", "http://a.png", "n", "-.jpg"],
        &["wide", "a.jpg", "-", &long, "-.jpg"],
        &["wide", "a.jpg", "-", "n", "-"],
        &["top", "0", "a.jpg.jpg"],
        &["top", "11", "a.jpg.jpg"],
        &["top", "1", "a.jpg"],
        &["other"],
        &[],
    ] {
        assert_eq!(parse(parts), None, "{parts:?}");
    }
}

#[tokio::test]
async fn draws_once_and_falls_back_to_the_plain_picture() {
    let folder = tempfile::tempdir().unwrap();
    let make = |colour: &str, name: &str| {
        let source = format!("color=c={colour}:s=300x170");
        let made = std::process::Command::new("ffmpeg")
            .args(["-loglevel", "error", "-f", "lavfi", "-i", &source, "-frames:v", "1", name])
            .current_dir(folder.path())
            .status();
        made.is_ok_and(|status| status.success()).then(|| std::fs::read(folder.path().join(name)).unwrap())
    };
    let (Some(photo), Some(logo)) = (make("red", "a.jpg"), make("black", "b.png")) else {
        eprintln!("ffmpeg is not here; not tested");
        return;
    };
    let server = MockServer::start().await;
    for (address, bytes) in [("/w780/back1.jpg", &photo), ("/w300/logo1.png", &logo), ("/w342/poster1.jpg", &photo)] {
        Mock::given(path(address)).respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.clone())).expect(1).mount(&server).await;
    }
    let app = App::test(folder.path(), |_, hosts| hosts.images = server.uri());
    let ask = async |all: &[String]| answer(&app, &all.iter().map(String::as_str).collect::<Vec<_>>()).await;
    for all in [parts(&wide(BASE, &item(), "I dag · S1 E10: 100% 'x'").unwrap()), parts(&numbered(BASE, &item(), 10).unwrap())] {
        for _ in 0..2 {
            let answer = ask(&all).await;
            assert_eq!(answer.status(), StatusCode::OK, "{all:?}");
            let bytes = axum::body::to_bytes(answer.into_body(), 1 << 20).await.unwrap();
            assert_eq!(&bytes[..3], [0xff, 0xd8, 0xff]);
        }
    }
    assert_eq!(std::fs::read_dir(folder.path().join("cards")).unwrap().count(), 2, "no work left behind");
    tidy(&app);
    assert_eq!(std::fs::read_dir(folder.path().join("cards")).unwrap().count(), 2, "new ones stay");

    // A title that did not come this time is not a film without one.
    Mock::given(path("/w780/back2.jpg")).respond_with(ResponseTemplate::new(200).set_body_bytes(photo)).mount(&server).await;
    Mock::given(path("/w300/slow.png")).respond_with(ResponseTemplate::new(503)).mount(&server).await;
    for (logo, status) in [("slow", StatusCode::TEMPORARY_REDIRECT), ("none", StatusCode::OK)] {
        let item = Item { background: format!("{TMDB}w1280/back2.jpg"), logo: format!("{TMDB}w500/{logo}.png"), ..item() };
        assert_eq!(ask(&parts(&wide(BASE, &item, "").unwrap())).await.status(), status, "{logo}");
    }

    let gone = Item { background: format!("{TMDB}w1280/gone.jpg"), logo: String::new(), ..item() };
    let answer = ask(&parts(&wide(BASE, &gone, "").unwrap())).await;
    assert_eq!(answer.headers()[header::LOCATION], "https://image.tmdb.org/t/p/w780/gone.jpg");
    assert_eq!(answer.headers()[header::CACHE_CONTROL], "no-store");
}
