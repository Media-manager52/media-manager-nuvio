//! Every address a child can call, asked through the router.
mod doors;

use std::collections::BTreeSet;

use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use serde_json::json;
use tower::ServiceExt;
use wiremock::{Mock, MockServer, Request as Asked, Respond, ResponseTemplate, matchers::any};

use super::*;
use crate::{
    model::{Person, Profile},
    streams::Choice,
};

/// Id, TMDB number, kind and name. Numbers are shared between films and series
/// on purpose: 101 and 104 are each one film and one other series.
type Row = (&'static str, u32, &'static str, &'static str);
const KLUMP: Row = ("tt0000001", 101, "movie", "Navn-Klump");
const GRIS: Row = ("tt0000004", 104, "series", "Navn-Gris");
/// Known to TMDB alone.
const NEW: Row = ("tmdb:900", 900, "movie", "Navn-Ny");
const TEEN_FILM: Row = ("tt0000002", 104, "movie", "Navn-Ungefilm");
const TEEN_SERIES: Row = ("tt0000003", 101, "series", "Navn-Ungeserie");
/// In a row that was just switched off: nothing says who it was for.
const OFF: Row = ("tt0000005", 105, "movie", "Navn-Slukket");
const OFF_SERIES: Row = ("tmdb:900", 900, "series", "Navn-Slukserie");
const ADULT: Row = ("tt0000006", 106, "movie", "Navn-Voksenfilm");
const ADULT_SERIES: Row = ("tt0000007", 107, "series", "Navn-Voksenserie");
/// In no children's catalog, whatever a row says.
const EVENT: &str = "Navn-Kamp";
const ALL: [Row; 9] = [KLUMP, GRIS, NEW, TEEN_FILM, TEEN_SERIES, OFF, OFF_SERIES, ADULT, ADULT_SERIES];

const KIDS: &str = r#"{"libraries":[
    {"id":"kf","name":"Børnefilm","type":"movie","rows":[{"id":"kf-pop","name":"Populære","home":true}]},
    {"id":"ks","name":"Børneserier","type":"series","rows":[{"id":"ks-pop","name":"Populære"},{"id":"ks-new","name":"Nye afsnit","episodes":"new","days":30}]},
    {"id":"fam","name":"Familien","type":"movie","rows":[{"id":"family-popular","name":"Set","playback":"family_popular"}]},
    {"id":"uf","name":"Film for unge","type":"movie","teen":true,"rows":[{"id":"uf-pop","name":"Populære"}]},
    {"id":"us","name":"Serier for unge","type":"series","teen":true,"rows":[{"id":"us-pop","name":"Populære"},{"id":"us-new","name":"Nye afsnit","episodes":"new","days":30}]}]}"#;
const MAIN: &str = r#"{"libraries":[
    {"id":"mf","name":"Film","type":"movie","rows":[{"id":"mf-pop","name":"Populære"}]},
    {"id":"ms","name":"Serier","type":"series","rows":[{"id":"ms-pop","name":"Populære"},{"id":"ms-new","name":"Nye afsnit","episodes":"new","days":30}]}]}"#;

fn item((id, number, kind, name): Row) -> Value {
    json!({ "id": id, "tmdb_id": number, "type": kind, "name": name, "genres": ["Drama"], "releaseInfo": "2020" })
}

/// Cinemeta and TMDB know every title, so only the gate can keep one back.
struct Knows;
impl Respond for Knows {
    fn respond(&self, asked: &Asked) -> ResponseTemplate {
        let parts: Vec<&str> = asked.url.path().trim_start_matches('/').split('/').collect();
        let title = |found: &dyn Fn(&Row) -> bool| ALL.iter().find(|row| found(row));
        let film = |kind: &str| if kind == "movie" { "movie" } else { "series" };
        let answer = match parts.as_slice() {
            ["meta", kind, id] => {
                let id = id.trim_end_matches(".json");
                title(&|r| r.0 == id && r.2 == *kind)
                    .map(|r| json!({ "meta": { "id": r.0, "name": r.3, "videos": [{ "id": format!("{id}:1:1"), "season": 1, "episode": 1 }] } }))
            }
            [kind @ ("movie" | "tv"), number] => title(&|r| r.1.to_string() == *number && r.2 == film(kind)).map(|r| {
                let imdb = r.0.starts_with("tt").then_some(r.0);
                json!({ "id": r.1, "title": r.3, "name": r.3, "overview": "o", "seasons": [{ "season_number": 1 }], "external_ids": { "imdb_id": imdb } })
            }),
            ["tv", _, "season", "1"] => Some(json!({ "episodes": [{ "episode_number": 1, "name": "Første" }] })),
            ["find", imdb] => {
                let of = |kind: &str| ALL.iter().filter(|r| r.0 == *imdb && r.2 == kind).map(|r| json!({ "id": r.1, "title": r.3, "name": r.3 })).collect::<Vec<_>>();
                Some(json!({ "movie_results": of("movie"), "tv_results": of("series") }))
            }
            ["search", _] => Some(json!({ "results": ALL.map(|r| json!({ "id": r.1, "title": r.3, "name": r.3, "media_type": if r.2 == "movie" { "movie" } else { "tv" } })) })),
            _ => None,
        };
        answer.map_or(ResponseTemplate::new(404), |answer| ResponseTemplate::new(200).set_body_json(answer))
    }
}

struct Home {
    app: App,
    router: Router,
    folder: tempfile::TempDir,
    _net: MockServer,
    kid: Person,
    teen: Person,
}

async fn home() -> Home {
    home_with(Knows).await
}

async fn home_with(outside: impl Respond + 'static) -> Home {
    let net = MockServer::start().await;
    Mock::given(any()).respond_with(outside).mount(&net).await;
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |config, hosts| {
        config.keys.tmdb = "k".into();
        (hosts.tmdb, hosts.cinemeta) = (net.uri(), net.uri());
    });
    let put = |name: &str, text: String| std::fs::write(folder.path().join(name), text).unwrap();
    put("catalogs-kids.json", KIDS.into());
    put("catalogs.json", MAIN.into());
    let rows = |rows: &[(&str, &[Row])]| -> String {
        let rows = rows.iter().map(|(id, titles)| (id.to_string(), titles.iter().map(|t| item(*t)).collect::<Value>()));
        json!({ "source": "test", "catalogs": rows.collect::<serde_json::Map<_, _>>() }).to_string()
    };
    put(
        "catalog-snapshot-kids.json",
        rows(&[
            ("kf-pop", &[KLUMP, NEW]),
            ("ks-pop", &[GRIS]),
            ("uf-pop", &[TEEN_FILM, KLUMP]),
            ("us-pop", &[TEEN_SERIES]),
            ("was-here", &[OFF, KLUMP]),
            ("was-here-too", &[OFF_SERIES]),
        ]),
    );
    put("catalog-snapshot.json", rows(&[("mf-pop", &[ADULT]), ("ms-pop", &[ADULT_SERIES])]));
    let person = |name: &str, profile| people::add(&app, name, profile, None).unwrap();
    let (kid, teen, adult) = (person("Barn", Profile::Kids), person("Ung", Profile::Teen), person("Far", Profile::Main));

    let fights = json!({ "list": [{ "date": "2026-11-21", "name": EVENT }], "until": i64::MAX, "good": 1 });
    app.db.set_setting("sports:ufc", &fights).unwrap();

    std::fs::create_dir_all(folder.path().join("mount/nuvio")).unwrap();
    for (n, title) in ALL.into_iter().enumerate() {
        let (target, name) = (target(title), title.3);
        // The film is its own name, so a leak can be read in it.
        std::fs::write(folder.path().join(format!("mount/nuvio/{n}.mkv")), format!("{name} ").repeat(50)).unwrap();
        let mut candidate =
            crate::model::Candidate { id: format!("choice{n}"), ready: Some(format!("/nuvio/{n}.mkv")), ..Default::default() };
        // The payload above is a title marker. Give this mock a measurement
        // so delayed ffprobe cannot invalidate it on a slow test runner.
        candidate.measured = Some(crate::model::Measured { width: 1920, height: 1080, audio: vec!["da".into()], ..Default::default() });
        candidate.release.name = format!("{name}.2020.S01E01.Danish.1080p.WEB-DL-GRP");
        (candidate.release.indexer, candidate.release.guid) = ("nzb".into(), n.to_string());
        let part = (target.season, target.episode);
        app.db
            .with(|c| {
                c.execute(
                    "INSERT INTO prepared VALUES(?1,?2,?3,?4,?5,?6,?7,900,?8)",
                    (candidate.release.upload_key(), part.0, part.1, &target.id, name, serde_json::to_string(&candidate).unwrap(), format!("/nuvio/{n}.mkv"), n),
                )?;
                for (p, person) in [&kid, &teen, &adult].into_iter().enumerate() {
                    c.execute("INSERT OR IGNORE INTO watchlist VALUES(?1,?2,?3,?4,NULL,2020,?5)", (&person.id, &target.id, title.2, name, n))?;
                    c.execute(
                        "INSERT INTO history(id,person_id,person,target,title_id,title,started_at,last_at,size,position,release_name) VALUES(?1,?2,?3,?4,?5,?6,?7,?7,100,50,?6)",
                        (format!("h{p}-{n}"), &person.id, &person.name, target.stremio_id(), &target.id, name, crate::db::now() - n as i64),
                    )?;
                }
                // As the adult's list saved it.
                let shown = Choice { target: target.clone(), title: Default::default(), candidate: candidate.clone(), list_id: String::new(), rank: 1 };
                c.execute(
                    "INSERT INTO choices VALUES(?1,?2,?3,?4,'',1,?5)",
                    (&candidate.id, serde_json::to_string(&shown.target).unwrap(), serde_json::to_string(&shown.title).unwrap(), serde_json::to_string(&candidate).unwrap(), crate::db::now()),
                )
            })
            .unwrap();
    }
    Home { router: router(app.clone()), app, folder, _net: net, kid, teen }
}

fn target(title: Row) -> Target {
    let id = if title.2 == "movie" { title.0.to_string() } else { format!("{}:1:1", title.0) };
    Target::parse(title.2, &id).unwrap()
}

impl Home {
    async fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (StatusCode, HeaderMap, String) {
        let mut request = Request::builder().method(method).uri(path).extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 9))));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let routes = if method == "POST" { router(self.app.clone()) } else { self.router.clone() };
        let answer = routes.oneshot(request.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        let (parts, body) = answer.into_parts();
        let body = to_bytes(body, 4 << 20).await.unwrap();
        (parts.status, parts.headers, String::from_utf8_lossy(&body).into())
    }

    async fn get(&self, path: &str) -> (StatusCode, String) {
        let (status, _, text) = self.send("GET", path, &[], "").await;
        (status, text)
    }

    /// Asks everything below `base` and gives the names that came out, with the
    /// first address each came from. Also checks that every title in `own` is
    /// in its row, in a search, and has a page, streams and a film to play.
    async fn walk(&self, base: &str, own: &[Row]) -> BTreeSet<(&'static str, String)> {
        let mut out = BTreeSet::new();
        let mut note = |path: &str, text: &str| {
            for name in ALL.map(|row| row.3).into_iter().chain([EVENT]) {
                // `Navn-Ny` is not `Navn-Nyt`; the names are chosen so.
                if text.contains(name) && !out.iter().any(|(known, _)| *known == name) {
                    out.insert((name, path.to_string()));
                }
            }
        };
        let mut paths: Vec<String> =
            ["manifest.json", "collections.json", "nuvio-collections.json", "besked", "configure", "min-side", "min-side?q=navn"]
                .map(String::from)
                .into();
        let rows = [
            "kf-pop",
            "ks-pop",
            "ks-new",
            "family-popular",
            "uf-pop",
            "us-pop",
            "us-new",
            "was-here",
            "was-here-too",
            "mf-pop",
            "ms-pop",
            "ms-new",
            "kf-search",
            "ks-search",
            "uf-search",
            "us-search",
            "mf-search",
            "ms-search",
            "mm-min-liste",
            "mm-klar-til-dig",
            "ready-movies",
            "ready-series",
            "new-episodes",
            "upcoming-episodes",
            "tmdb-search-movie",
            "tmdb-search-series",
            "wrestling-wwe-events",
            "wrestling-aew-weekly",
            "ufc-events",
            "ufc-fight-nights",
            "boxing-fights",
        ];
        let kinds = ["movie", "series", "B%C3%B8rnefilm", "Film%20for%20unge", "Serier%20for%20unge", "Film", "UFC", "WWE", "x"];
        let extras = [
            "",
            "/skip=0",
            "/genre=Drama",
            "/search=navn",
            "/search=tt0000006",
            "/search=navn-voksenfilm%202020",
            "/search=https%3A%2F%2Fwww.imdb.com%2Ftitle%2Ftt0000002%2F",
        ];
        for row in rows {
            for kind in kinds {
                paths.extend(extras.iter().map(|extra| format!("catalog/{kind}/{row}{extra}.json")));
            }
        }
        for (id, number, ..) in ALL {
            let upper = id.to_uppercase();
            let twice = id.replace("tt", "%2574t").replace(':', "%253A");
            let ids = [
                id.to_string(),
                upper,
                twice,
                id.replace("tt", "tt0"),
                format!("tmdb:{number}"),
                format!("tmdb:0{number}"),
                format!("tmdb%3A{number}"),
            ];
            for id in ids {
                for kind in ["movie", "series", "Movie", "tv"] {
                    for end in ["", ":1:1", ":01:01", ":0:1", ".json", ":1:1.json", ":1:1/", "%2F", "%00"] {
                        paths.push(format!("meta/{kind}/{id}{end}"));
                        paths.push(format!("stream/{kind}/{id}{end}"));
                    }
                }
            }
        }
        paths.extend((0..ALL.len()).map(|n| format!("usenet/choice{n}")));
        paths.extend(
            ["meta/movie/ufc:2026-11-21", "stream/movie/wwe:2026-01-24", "art/..%2Fcatalog-snapshot.json", "assets/..%2fmm.sqlite"]
                .map(String::from),
        );
        for path in &paths {
            let (_, headers, text) = self.send("GET", &format!("{base}/{path}"), &[], "").await;
            note(path, &text);
            if let Some(next) = headers.get(header::LOCATION).and_then(|v| v.to_str().ok()) {
                let next = next.strip_prefix("https://addon.test").unwrap();
                note(path, &self.get(&format!("{next}?q=navn")).await.1);
            }
        }
        let own_site = [("origin", "https://addon.test"), ("host", "addon.test")];
        for (n, title) in ALL.into_iter().enumerate() {
            for body in [
                format!("action=remove&id={}", title.0),
                format!("action=add&id={}&kind={}", title.0, title.2),
                format!("action=report&category=other&id=h0-{n}"),
                format!("action=report&category=other&id=h1-{n}"),
                format!("action=report&category=other&id=h2-{n}"),
            ] {
                // A person may send 20 forms; a fresh router has a fresh count.
                note(&body, &self.send("POST", &format!("{base}/min-side"), &own_site, &body).await.2);
            }
        }

        let (_, listed) = self.get(&format!("{base}/manifest.json")).await;
        let (_, tiles) = self.get(&format!("{base}/collections.json")).await;
        let teen = own.contains(&TEEN_FILM);
        let may_list = base == format!("/{}", self.teen.token);
        for (row, shown) in
            [("uf-pop", teen), ("us-pop", teen), ("uf-search", teen), ("mf-pop", false), ("ufc-", false), ("tmdb-search", false)]
        {
            assert_eq!(listed.contains(row), shown, "{base}: {row} in {listed}");
            assert!(may_list && row.starts_with('u') && row != "ufc-" || !tiles.contains(row), "{base}: {row} in {tiles}");
        }
        for n in (0..ALL.len()).filter(|n| !own.contains(&ALL[*n])) {
            for (method, headers) in [("HEAD", &[][..]), ("GET", &[("x-mm-prepare", "1")]), ("GET", &[("range", "bytes=5-")])] {
                let (status, _, text) = self.send(method, &format!("{base}/usenet/choice{n}"), headers, "").await;
                assert_eq!((status, text.as_str()), (StatusCode::NOT_FOUND, ""), "{base}: {method} {headers:?} {:?}", ALL[n]);
            }
        }

        for title in own {
            let (id, _, kind, name) = *title;
            let part = target(*title).stremio_id();
            let n = ALL.iter().position(|t| t == title).unwrap();
            for (path, want) in [
                (format!("meta/{kind}/{id}.json"), name.to_string()),
                (format!("stream/{kind}/{part}.json"), format!("{base}/usenet/")),
                (format!("usenet/choice{n}"), name.into()),
                ("min-side?q=navn".into(), format!("Tilføj {name}")),
            ] {
                let (status, text) = self.get(&format!("{base}/{path}")).await;
                // The list may hold it already.
                let found = text.contains(&want) || path.contains("?q=") && text.contains(name);
                assert!(status == 200 && found, "{base}/{path} is closed: {status} {text}");
            }
        }
        out
    }
}

fn names(titles: &[Row]) -> Vec<&'static str> {
    let mut names: Vec<_> = titles.iter().map(|t| t.3).collect();
    names.sort();
    names
}

#[tokio::test]
async fn children_get_their_own_catalog_and_nothing_else() {
    let home = home().await;
    let kid = format!("/{}", home.kid.token);
    let without_teen = format!("/{}/uden-unge", home.teen.token);
    let teen = format!("/{}", home.teen.token);
    let for_kids = [KLUMP, GRIS, NEW];
    let for_teens = [KLUMP, GRIS, NEW, TEEN_FILM, TEEN_SERIES, OFF, OFF_SERIES];
    let check = async |when: &str, base: &str, own: &[Row]| {
        let out = home.walk(base, own).await;
        assert_eq!(out.iter().map(|(name, _)| *name).collect::<Vec<_>>(), names(own), "{when} {base}: {out:?}");
    };
    check("as usual", &kid, &for_kids).await;
    check("as usual", &without_teen, &for_kids).await;
    check("as usual", &teen, &for_teens).await;

    let put = |name: &str, text: &str| std::fs::write(home.folder.path().join(name), text).unwrap();
    let catalog = std::fs::read_to_string(home.folder.path().join("catalog-snapshot-kids.json")).unwrap();
    for half in ["", &catalog[..catalog.len() / 2], r#"{"catalogs":{}}"#] {
        put("catalog-snapshot-kids.json", half);
        check("a half-written catalog", &kid, &for_kids).await;
    }
    put("catalog-snapshot-kids.json", &catalog);
    put("catalogs-kids.json", &KIDS[..KIDS.len() / 2]);
    // Without valid settings the gate must close even for known titles.
    for path in ["usenet/choice0", "meta/movie/tt0000001.json"] {
        assert_eq!(home.get(&format!("{kid}/{path}")).await.0, StatusCode::NOT_FOUND, "{path}");
    }
    assert_eq!(home.get(&format!("{kid}/stream/movie/tt0000001.json")).await.1, r#"{"streams":[]}"#);
    let off = KIDS.replace(r#""teen":true,"rows":[{"#, r#""teen":true,"rows":[{"enabled":false,"#);
    put("catalogs-kids.json", &off);
    check("the teen rows switched off", &kid, &for_kids).await;
}

/// A title that left the catalog closes by every road at once, also where the
/// teen section still has it.
#[tokio::test]
async fn a_title_taken_out_of_the_catalog_closes() {
    let home = home().await;
    let (kid, teen) = (format!("/{}", home.kid.token), format!("/{}", home.teen.token));
    assert_eq!(home.get(&format!("{kid}/usenet/choice0")).await.0, StatusCode::OK);
    let file = home.folder.path().join("catalog-snapshot-kids.json");
    let mut catalog: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    catalog["catalogs"]["kf-pop"].as_array_mut().unwrap().retain(|item| item["id"] != KLUMP.0);
    std::fs::write(&file, catalog.to_string()).unwrap();
    for (base, own) in [(&kid, &[GRIS, NEW][..]), (&teen, &[KLUMP, GRIS, NEW, TEEN_FILM, TEEN_SERIES, OFF, OFF_SERIES])] {
        let out = home.walk(base, own).await;
        assert_eq!(out.iter().map(|(name, _)| *name).collect::<Vec<_>>(), names(own), "{out:?}");
    }
}

#[tokio::test]
async fn files_that_cannot_be_read_at_the_start_close_everything() {
    let half = |text: &str| Some(text[..text.len() / 2].to_string());
    for (file, text) in [
        ("catalog-snapshot-kids.json", None),
        ("catalog-snapshot-kids.json", Some(String::new())),
        ("catalog-snapshot-kids.json", half(&json!({ "catalogs": { "kf-pop": [item(KLUMP)] } }).to_string())),
        ("catalog-snapshot-kids.json", Some(r#"{"catalogs":{}}"#.into())),
        // A file of another form.
        ("catalog-snapshot-kids.json", Some(json!([item(KLUMP), item(ADULT)]).to_string())),
        ("catalogs-kids.json", None),
        ("catalogs-kids.json", half(KIDS)),
        ("catalogs-kids.json", Some("{}".into())),
    ] {
        let home = home().await;
        let path = home.folder.path().join(file);
        match &text {
            Some(text) => std::fs::write(path, text).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
        let out = home.walk(&format!("/{}", home.kid.token), &[]).await;
        assert!(out.is_empty(), "{file} {text:?}: {out:?}");
        if file.starts_with("catalog-") {
            let out = home.walk(&format!("/{}", home.teen.token), &[]).await;
            assert!(out.is_empty(), "Unge: {file} {text:?}: {out:?}");
        }
    }
}

/// Down, nonsense or half an answer from outside: the gate stays as closed.
#[tokio::test]
async fn an_outage_outside_opens_nothing() {
    type Answer = Box<dyn Fn(&Asked) -> ResponseTemplate + Send + Sync>;
    let always = |answer: ResponseTemplate| -> Answer { Box::new(move |_| answer.clone()) };
    // The question "which title is this" fails, the title page after it does not.
    let gate = |asked: &Asked| asked.url.query_pairs().any(|(key, value)| key == "append_to_response" && value == "external_ids");
    for (what, answer) in [
        ("down", always(ResponseTemplate::new(500))),
        ("nonsense", always(ResponseTemplate::new(200).set_body_string("<html>"))),
        ("empty", always(ResponseTemplate::new(200).set_body_json(json!({})))),
        ("half down", Box::new(move |asked| if gate(asked) { ResponseTemplate::new(503) } else { Knows.respond(asked) })),
    ] {
        let home = home_with(answer).await;
        let for_teens = [KLUMP, GRIS, NEW, TEEN_FILM, TEEN_SERIES, OFF, OFF_SERIES];
        for (base, own) in [(&home.kid.token, &[KLUMP, GRIS, NEW][..]), (&home.teen.token, &for_teens)] {
            for (id, number, kind, name) in ALL.into_iter().filter(|title| !own.contains(title)) {
                for id in [id.to_string(), format!("tmdb:{number}")] {
                    let (status, text) = home.get(&format!("/{base}/meta/{kind}/{id}.json")).await;
                    assert!(status != 200 && !text.contains(name), "{what}: {kind} {id}: {status} {text}");
                    let part = if kind == "series" { ":1:1" } else { "" };
                    let (_, text) = home.get(&format!("/{base}/stream/{kind}/{id}{part}.json")).await;
                    assert_eq!(text, r#"{"streams":[]}"#, "{what}: {kind} {id}");
                }
            }
            let (status, text) = home.get(&format!("/{base}/meta/movie/{}.json", KLUMP.0)).await;
            assert!(status == 200 && text.contains(KLUMP.3), "{what}: a child's own film is closed: {status} {text}");
        }
    }
}
