use super::*;
use crate::catalog::data::Item;

const BASE: &str = "https://addon.test/0123456789abcdef0123456789abcdef-test";

fn app_with(files: &[(&str, &str)]) -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let app = App::test(dir.path(), |_, _| {});
    (dir, app)
}

fn shipped(file: &str) -> Settings {
    settings::load(&std::path::Path::new("assets").join(file)).unwrap()
}

fn item(id: &str, background: &str) -> Item {
    Item { id: id.into(), background: background.into(), ..Default::default() }
}

fn ids(value: &Value) -> Vec<&str> {
    value.as_array().unwrap().iter().map(|v| v["id"].as_str().unwrap()).collect()
}

/// `main.json`, `teen.json` and `kids.json` are the old Go program's tiles
/// with these pictures. The rows inside them are the new program's own.
#[test]
fn same_tiles_as_the_old_program() {
    let pictures = [
        "mm-danish-movies.jpg",
        "mm-danish-movies-logo.png",
        "mm-hub-dr.jpg",
        "mm-ufc.jpg",
        "mm-boxing-logo.png",
        "mm-kids-film.jpg",
        "mm-kidshub-disney.jpg",
        "mm-kidshub-disney-logo.png",
    ];
    let heroes = r#"{"mm-danish-movies":{"hero":"https://img.test/a.jpg"},"mm-ufc":{"hero":"https://img.test/b.jpg"},
        "mm-hub-bbc":{"hero":"https://img.test/c.jpg"},"mm-kids-film":{"hero":"https://img.test/d.jpg"}}"#;
    let mut files = Vec::new();
    for folder in ["art", "art/kids"] {
        files.extend(pictures.iter().map(|p| (format!("{folder}/{p}"), "x")));
        files.push((format!("{folder}/art.json"), heroes));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(name, text)| (name.as_str(), *text)).collect();
    let (_dir, app) = app_with(&files);
    let live = Live { tmdb: true, ..Default::default() };
    for (profile, file, want) in [
        (Profile::Main, "catalogs.json", include_str!("main.json")),
        (Profile::Teen, "catalogs-kids.json", include_str!("teen.json")),
        (Profile::Kids, "catalogs-kids.json", include_str!("kids.json")),
    ] {
        let settings = shipped(file);
        let rows = settings.libraries.iter().flat_map(|l| &l.rows);
        let catalogs = rows.map(|row| (row.id.clone(), vec![item("tt1", "")])).collect();
        let snapshot = Snapshot { catalogs, ..Default::default() };
        let mut got = build(&settings, &snapshot, profile, BASE, &Art::read(&app, profile), &live);
        for group in got.as_array_mut().unwrap() {
            group.as_object_mut().unwrap().remove("viewMode");
        }
        for tile in editor::folders(&mut got) {
            let sources = tile.as_object_mut().unwrap().remove("sources").unwrap();
            assert!(!sources.as_array().unwrap().is_empty(), "{profile:?}: {tile}");
        }
        let want: Value = serde_json::from_str(want).unwrap();
        assert_eq!(got, want, "{profile:?}");
    }
}

/// Two rows with one name cannot be told apart, and a tile that opens as a
/// page needs more than one.
#[test]
fn the_rows_of_a_page() {
    for file in ["catalogs.json", "catalogs-kids.json"] {
        let settings = shipped(file);
        for (library, rows) in shelves(&settings) {
            let names: HashSet<String> = rows.iter().map(|row| tab(library, row)).collect();
            assert_eq!(names.len(), rows.len(), "{}", library.id);
            assert!(rows.len() > 1 || !rows[0].playback.is_empty(), "{}", library.id);
            let all = rows.iter().position(|row| row.union);
            assert!(all.is_none_or(|place| place + 1 == rows.len()), "{}: everything comes last", library.id);
        }
    }
    let (_dir, app) = app_with(&[]);
    let settings = shipped("catalogs-kids.json");
    let got = build(&settings, &Snapshot::default(), Profile::Kids, BASE, &Art::read(&app, Profile::Kids), &Live::default());
    assert_eq!((&got[0]["viewMode"], &got[1]["viewMode"]), (&json!("FOLLOW_LAYOUT"), &json!("TABBED_GRID")));
}

/// The age limits stand in each library and hold for all its rows.
#[test]
fn every_library_for_children_has_an_age_limit() {
    fn limit(filter: &settings::Filter) -> Option<u8> {
        filter.max_age.or_else(|| filter.all.iter().find_map(limit))
    }
    for library in shipped("catalogs-kids.json").libraries {
        let most = if library.teen { 14 } else { 9 };
        let watched = library.rows.iter().all(|row| !row.playback.is_empty());
        assert!(watched || limit(&library.filter).is_some_and(|age| age <= most), "{}", library.id);
        assert!(library.rows.iter().all(|row| !row.trust_list), "{}: a list may not pass the limit", library.id);
    }
}

fn small() -> Settings {
    serde_json::from_value(json!({ "libraries": [
        { "id": "a", "name": "Danske film", "type": "movie", "rows": [
            { "id": "a-new", "name": "Danske film · Nye" }, { "id": "a-off", "name": "Slukket", "enabled": false }, { "id": "a-empty", "name": "Tom" }] },
        { "id": "s", "name": "Streaming og kanaler", "type": "series", "rows": [
            { "id": "streaming-nyt-pa-drtv", "name": "dr" }, { "id": "streaming-dr", "name": "DR" }, { "id": "s-ep", "name": "Nye afsnit", "episodes": "new" }] },
        { "id": "family", "name": "Familien", "type": "movie", "rows": [{ "id": "family-popular", "name": "Mest set", "playback": "family_popular" }] },
        { "id": "teen", "name": "Film for unge", "type": "movie", "teen": true, "rows": [{ "id": "t", "name": "T" }] },
        { "id": "odd", "name": "Forkert", "type": "music", "rows": [{ "id": "o", "name": "O" }] },
    ]}))
    .unwrap()
}

fn rows(value: &Value, collection: usize, folder: usize) -> Vec<&str> {
    value[collection]["folders"][folder]["sources"].as_array().unwrap().iter().map(|s| s["catalogId"].as_str().unwrap()).collect()
}

#[test]
fn rows_tabs_and_backdrops() {
    let (_dir, app) = app_with(&[]);
    let art = Art::read(&app, Profile::Main);
    let filled = |ids: &[&str]| Snapshot {
        catalogs: ids.iter().map(|id| (id.to_string(), vec![item("tt1", ""), item("tt2", "https://img.test/2.jpg")])).collect(),
        ..Default::default()
    };
    let snapshot = filled(&["a-new", "a-off", "streaming-nyt-pa-drtv", "streaming-dr", "t", "o"]);
    let sports = HashMap::from([("mm-boxing", "https://img.test/box.jpg".to_string())]);

    let got = build(&small(), &snapshot, Profile::Main, BASE, &art, &Live { sports, ..Default::default() });
    assert_eq!(ids(&got), ["media-manager-libraries", "media-manager-streaming", "media-manager-wrestling"]);
    assert_eq!(ids(&got[0]["folders"]), ["mm-a", "mm-s", "mm-teen"], "a tile without titles, and an unknown type, are left out");
    assert_eq!(rows(&got, 0, 0), ["a-new"]);
    assert_eq!(rows(&got, 0, 1), ["streaming-nyt-pa-drtv", "streaming-dr"], "no episode row without TMDB");
    assert_eq!(rows(&got, 1, 0), ["streaming-nyt-pa-drtv"], "one tab per name");
    let danish = &got[0]["folders"][0];
    assert_eq!(
        (&danish["coverImageUrl"], &danish["heroBackdropUrl"]),
        (&json!("https://img.test/2.jpg"), &json!("https://img.test/2.jpg"))
    );
    assert_eq!((danish.get("coverEmoji"), &danish["hideTitle"]), (None, &json!(false)));
    assert_eq!(ids(&got[2]["folders"]), ["mm-ufc", "mm-boxing"], "no wrestling without TMDB");
    assert_eq!(got[2]["folders"][0]["coverEmoji"], "🥊");
    assert_eq!(got[2]["folders"][1]["coverImageUrl"], "https://img.test/box.jpg");

    let live = Live { tmdb: true, popular: ["family-popular".to_string()].into(), ..Default::default() };
    let got = build(&small(), &snapshot, Profile::Main, BASE, &art, &live);
    assert_eq!(ids(&got[0]["folders"]), ["mm-a", "mm-s", "mm-family", "mm-teen"]);
    assert_eq!(rows(&got, 0, 1), ["streaming-nyt-pa-drtv", "streaming-dr", "s-ep"]);

    let got = build(&small(), &snapshot, Profile::Kids, BASE, &art, &live);
    assert_eq!(ids(&got), ["media-manager-kids"], "children get no streaming or sport");
    assert_eq!(ids(&got[0]["folders"]), ["mm-a", "mm-s", "mm-family"], "and nothing from the teen section");
    assert_eq!(got[0]["folders"][0]["sources"][0]["addonId"], "community.media-manager.kids");

    let got = build(&small(), &Snapshot::default(), Profile::Main, BASE, &art, &Live::default());
    assert_eq!(ids(&got[0]["folders"]), ["mm-a", "mm-s", "mm-family", "mm-teen"], "all rows before the first build");
}

#[test]
fn the_shipped_settings_fit_the_tiles() {
    let (main, kids) = (shipped("catalogs.json"), shipped("catalogs-kids.json"));
    for (settings, hubs) in [(&main, STREAMING), (&kids, KIDS_HUBS)] {
        let shelves = shelves(settings);
        for (hub, _, rows) in hubs {
            let mut tabs = HashSet::new();
            for id in *rows {
                let found = shelves.iter().find_map(|(library, rows)| Some((*library, *rows.iter().find(|r| r.id == *id)?)));
                let (library, row) = found.unwrap_or_else(|| panic!("{hub}: no row {id}"));
                assert!(tabs.insert(tab(library, row)), "{hub}: two tabs with the name of {id}");
            }
        }
    }
    // art() finds a picture by name alone.
    let ids = |s: &Settings| s.libraries.iter().map(|l| l.id.clone()).collect::<HashSet<_>>();
    assert!(ids(&main).is_disjoint(&ids(&kids)));
}

async fn read(answer: Response) -> (StatusCode, String, String, Vec<u8>) {
    let head = |name| answer.headers().get(name).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
    let (status, kind, cache) = (answer.status(), head(header::CONTENT_TYPE), head(header::CACHE_CONTROL));
    (status, kind, cache, axum::body::to_bytes(answer.into_body(), 10 << 20).await.unwrap().to_vec())
}

#[tokio::test]
async fn pictures() {
    let (dir, app) =
        app_with(&[("art/mm-a.jpg", "adult"), ("art/kids/mm-k-logo.png", "kids"), ("art/art.json", "{\"mm-a\":"), ("secret.jpg", "no")]);
    std::fs::create_dir(dir.path().join("art/mm-dir.jpg")).unwrap();
    std::os::unix::fs::symlink("nothing.jpg", dir.path().join("art/mm-broken.jpg")).unwrap();
    let day = "public, max-age=86400";
    for (file, kind, bytes) in [("mm-a.jpg", "image/jpeg", "adult"), ("mm-k-logo.png", "image/png", "kids")] {
        let answer = art(&app, file).await;
        assert!(answer.headers()[header::LAST_MODIFIED].to_str().unwrap().ends_with(" GMT"));
        assert_eq!(read(answer).await, (StatusCode::OK, kind.into(), day.into(), bytes.into()));
    }
    for file in [
        "art.json",
        "../secret.jpg",
        "..%2Fsecret.jpg",
        "Mm.jpg",
        ".jpg",
        "mm-a",
        "missing.jpg",
        "mm-dir.jpg",
        "mm-broken.jpg",
        "kids/mm-k-logo.png",
    ] {
        assert_eq!(art(&app, file).await.status(), StatusCode::NOT_FOUND, "{file}");
    }
    // A broken art.json, a folder and a dead link leave the plain tile.
    let found = Art::read(&app, Profile::Main);
    assert!(found.has("mm-a.jpg") && !found.complete("mm-a") && !found.has("mm-dir.jpg") && !found.has("mm-broken.jpg"));
}

#[tokio::test]
async fn built_in_pictures() {
    let (_dir, app) = app_with(&[]);
    for name in ASSETS {
        let (status, kind, _, bytes) = read(asset(&app, name)).await;
        assert_eq!((status, kind.as_str(), &bytes[1..4]), (StatusCode::OK, "image/png", b"PNG".as_slice()), "{name}");
    }
    assert_eq!(art(&app, "logo.png").await.status(), StatusCode::OK);
    for name in ["", "badges/", "../Cargo.toml", "missing.png", "badges.json", "catalogs.json"] {
        assert_eq!(asset(&app, name).status(), StatusCode::NOT_FOUND, "{name}");
    }
    let (_, kind, cache, rules) = read(asset(&app, "badges/badges.json")).await;
    assert_eq!((kind.as_str(), cache.as_str()), ("application/json", "public, no-cache"));
    let rules: Value = serde_json::from_slice(&rules).unwrap();
    let filters = rules["filters"].as_array().unwrap();
    assert!(!filters.is_empty());
    for filter in filters {
        let address = filter["imageURL"].as_str().unwrap();
        let name =
            address.strip_prefix("https://addon.test/assets/").and_then(|a| a.strip_suffix("?v=3")).unwrap_or_else(|| panic!("{address}"));
        assert!(built_in(name).is_some(), "{address}");
    }
    assert_eq!(logo_url(&app), "https://addon.test/assets/logo.png");
    // The route the server needs can stand beside the personal addresses.
    let page = || axum::routing::get(|| async {});
    let _ = axum::Router::<()>::new().route("/{token}/{*rest}", page()).route("/assets/{*path}", page());
}

#[test]
fn a_service_tile_has_everything_after_what_is_new() {
    let settings = shipped("catalogs.json");
    let catalogs = settings.libraries.iter().flat_map(|l| &l.rows).map(|row| (row.id.clone(), vec![item("tt1", "")])).collect();
    let snapshot = Snapshot { catalogs, ..Default::default() };
    let saved = json!({"rows": {"alt-dr-serier": ["series 1"], "alt-dr-film": ["movie 2"], "alt-paramount-film": ["movie 2"]},
        "titles": {"series 1": {"item": {"id": "tt1"}}, "movie 2": {"item": {"id": "tt2"}}}});
    let services = Arc::new(Services::new(serde_json::from_value(saved).unwrap(), 2026));
    let (_dir, app) = app_with(&[]);
    let got = build(&settings, &snapshot, Profile::Main, BASE, &Art::read(&app, Profile::Main), &Live { services, ..Default::default() });
    let rows = |tile: &str| -> Vec<String> {
        let tiles = got.as_array().unwrap().iter().flat_map(|group| group["folders"].as_array().unwrap());
        let tile = tiles.clone().find(|t| t["id"] == tile).unwrap();
        tile["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| format!("{}/{}", s["type"].as_str().unwrap(), s["catalogId"].as_str().unwrap()))
            .collect()
    };
    let library = "Streaming og kanaler";
    let dr = ["streaming-nyt-pa-drtv", "streaming-dr"].map(|row| format!("{library}/{row}"));
    assert_eq!(rows("mm-hub-dr"), [dr[0].as_str(), &dr[1], "DRTV/alt-dr-serier", "DRTV/alt-dr-film"]);
    assert_eq!(rows("mm-hub-paramount"), [format!("{library}/streaming-paramount"), "SkyShowtime/alt-paramount-film".into()]);
    assert_eq!((&got[0]["viewMode"], &got[1]["viewMode"]), (&json!("FOLLOW_LAYOUT"), &json!("FOLLOW_LAYOUT")));
}
