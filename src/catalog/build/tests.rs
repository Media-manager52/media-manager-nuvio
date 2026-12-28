//! Whole builds against a made-up TMDB and MDBList.
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex as StdMutex},
};

use serde_json::{Value, json};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path, query_param},
};

use super::*;

#[derive(Default)]
struct World {
    films: BTreeMap<u32, Value>,
    /// What every discover question finds.
    found: Vec<u32>,
    /// Paths that fail.
    broken: BTreeSet<String>,
    asked: Vec<String>,
}

use std::collections::BTreeMap;

type Shared = Arc<StdMutex<World>>;

fn tmdb(world: &Shared) -> Tmdb {
    let world = world.clone();
    let answer = move |path: String, _query: discover::Query| {
        let mut w = world.lock().unwrap();
        w.asked.push(path.clone());
        let broken = w.broken.iter().any(|b| path.starts_with(b.as_str()));
        let answer = if broken {
            Err(anyhow::anyhow!("HTTP 503"))
        } else if path.starts_with("/discover/") {
            Ok(json!({"results": w.found.iter().map(|id| json!({"id": id})).collect::<Vec<_>>(), "total_pages": 1}))
        } else if let Some(id) = path.strip_prefix("/movie/") {
            w.films.get(&id.parse().unwrap()).cloned().ok_or_else(|| anyhow::anyhow!("no such film"))
        } else {
            Ok(json!({}))
        };
        Box::pin(async move { answer }) as futures::future::BoxFuture<'static, Result<Value>>
    };
    Tmdb::new(Box::new(answer), Duration::ZERO, Duration::ZERO)
}

fn film(name: &str, id: u32, age: &str) -> Value {
    json!({"imdb_id": format!("tt{id}"), "title": name, "release_date": "2021-06-03", "genres": [{"name": "Family"}],
        "popularity": 1000 - id, "release_dates": {"results": [{"iso_3166_1": "DK", "release_dates": [{"certification": age}]}]}})
}

fn world(ids: &[u32]) -> Shared {
    let films = ids.iter().map(|id| (*id, film(&format!("Film {id}"), *id, "7"))).collect();
    Arc::new(StdMutex::new(World { films, found: ids.to_vec(), ..Default::default() }))
}

fn app(folder: &tempfile::TempDir, mdblist: Option<&MockServer>, key: &str, settings: Value) -> App {
    let app = App::test(folder.path(), |config, hosts| {
        config.keys.tmdb = "tmdb-key".into();
        config.keys.mdblist = key.into();
        if let Some(server) = mdblist {
            hosts.mdblist = server.uri();
        }
    });
    for profile in PROFILES {
        std::fs::write(settings::path(&app, profile), settings.to_string()).unwrap();
    }
    app
}

fn one_row() -> Value {
    json!({"libraries": [{"id": "film", "name": "Film", "type": "movie", "match": {"max_age": 7}, "rows": [{"id": "pop", "name": "Populære"}]}]})
}

fn ids(app: &App, profile: Profile, row: &str) -> Vec<u32> {
    previous(app, profile).unwrap_or_default().get(row).into_iter().flatten().map(|i| i.tmdb_id).collect()
}

fn today() -> NaiveDate {
    "2026-12-09".parse().unwrap()
}

async fn night(app: &App, world: &Shared, profile: Profile) -> Result<Report> {
    build(app, &tmdb(world), &[profile], today()).await
}

#[tokio::test]
async fn builds_both_catalogs_and_asks_for_each_film_once() {
    let folder = tempfile::tempdir().unwrap();
    let app = app(&folder, None, "", one_row());
    let world = world(&[1, 2]);
    world.lock().unwrap().films.insert(3, film("Too old", 3, "15"));
    world.lock().unwrap().found.push(3);
    let report = build(&app, &tmdb(&world), &PROFILES, today()).await.unwrap();
    assert_eq!((report.rows, report.titles, report.problems.len()), (2, 4, 0), "{:?}", report.problems);
    for profile in PROFILES {
        assert_eq!(ids(&app, profile, "pop"), [1, 2]);
    }
    let raw = std::fs::read_to_string(snapshot_path(&app, Profile::Kids)).unwrap();
    let saved: Value = serde_json::from_str(&raw).unwrap();
    let first = &saved["catalogs"]["pop"][0];
    assert_eq!((&first["id"], &first["tmdb_id"], &first["type"], &first["age"]), (&json!("tt1"), &json!(1), &json!("movie"), &json!(7)));
    let asked = world.lock().unwrap().asked.clone();
    assert_eq!(asked.iter().filter(|p| *p == "/movie/1").count(), 1);
    assert!(!folder.path().join("catalog-snapshot.json.new").exists());
}

#[tokio::test]
async fn a_failed_row_keeps_yesterdays_titles_but_children_only_confirmed_ones() {
    for (profile, want) in [(Profile::Main, vec![1, 2, 3, 4, 5]), (Profile::Kids, vec![1, 3, 4, 5])] {
        let folder = tempfile::tempdir().unwrap();
        let app = app(&folder, None, "", one_row());
        let world = world(&[1, 2, 3, 4, 5, 6]);
        night(&app, &world, profile).await.unwrap();
        {
            let mut w = world.lock().unwrap();
            w.broken = ["/discover/".to_string(), "/movie/2".into()].into();
            // Film 6 got a stricter rating overnight.
            w.films.insert(6, film("Film 6", 6, "15"));
        }
        let result = night(&app, &world, profile).await;
        if profile == Profile::Main {
            let report = result.unwrap();
            assert!(report.problems.iter().any(|p| p.contains("gårsdagens titler: pop")), "{:?}", report.problems);
            assert!(report.problems.iter().any(|p| p.contains("1 titler kunne ikke slås op")));
            assert_eq!(ids(&app, profile, "pop"), want);
        } else {
            // Two of six gone is too much; the current catalog stays.
            assert!(result.unwrap_err().to_string().contains("mistede for meget"));
            world.lock().unwrap().films.insert(6, film("Film 6", 6, "7"));
            night(&app, &world, profile).await.unwrap();
            assert_eq!(ids(&app, profile, "pop"), [want, vec![6]].concat());
        }
    }
}

#[tokio::test]
async fn a_dead_tmdb_changes_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let app = app(&folder, None, "", one_row());
    let world = world(&(1..=30).collect::<Vec<_>>());
    night(&app, &world, Profile::Main).await.unwrap();
    let before = std::fs::read(snapshot_path(&app, Profile::Main)).unwrap();
    world.lock().unwrap().broken.insert("/".into());
    let error = night(&app, &world, Profile::Main).await.unwrap_err().to_string();
    assert!(error.contains("TMDB svarer ikke"), "{error}");
    assert_eq!(std::fs::read(snapshot_path(&app, Profile::Main)).unwrap(), before);
    // It gave up instead of asking for every film.
    assert!(world.lock().unwrap().asked.len() < 31 + 100);
}

#[tokio::test]
async fn a_smaller_catalog_is_refused_unless_the_settings_changed() {
    let folder = tempfile::tempdir().unwrap();
    let app = app(&folder, None, "", one_row());
    let world = world(&[1, 2, 3, 4]);
    night(&app, &world, Profile::Main).await.unwrap();
    world.lock().unwrap().found = vec![1, 2];
    assert!(night(&app, &world, Profile::Main).await.unwrap_err().to_string().contains("titler 4 -> 2"));
    assert_eq!(ids(&app, Profile::Main, "pop").len(), 4);
    let mut changed = one_row();
    changed["libraries"][0]["rows"][0]["name"] = json!("Mest sete");
    std::fs::write(settings::path(&app, Profile::Main), changed.to_string()).unwrap();
    assert!(settings_changed(&app, Profile::Main));
    night(&app, &world, Profile::Main).await.unwrap();
    assert_eq!(ids(&app, Profile::Main, "pop"), [1, 2]);
    // The same settings do not excuse the next loss.
    world.lock().unwrap().found = vec![1];
    assert!(night(&app, &world, Profile::Main).await.is_err());
}

#[tokio::test]
async fn questions_to_tmdb_are_never_answered_from_an_old_cache() {
    let server = MockServer::start().await;
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |config, hosts| {
        config.keys.tmdb = "long-token".into();
        hosts.tmdb = format!("{}/3", server.uri());
    });
    let answer = |status: u16| {
        let answer = ResponseTemplate::new(status).set_body_json(film("Frost", 5, "7"));
        Mock::given(method("GET")).and(path("/3/movie/5")).and(header("authorization", "Bearer long-token")).respond_with(answer)
    };
    let tmdb = || {
        let mut tmdb = Tmdb::live(&app);
        tmdb.patience = Duration::ZERO;
        tmdb
    };
    let first = answer(200).mount_as_scoped(&server).await;
    assert_eq!(tmdb().title(Kind::Movie, 5).await.unwrap().unwrap().imdb, "tt5");
    drop(first);
    let down = answer(503).mount_as_scoped(&server).await;
    let error = format!("{:#}", tmdb().title(Kind::Movie, 5).await.unwrap_err());
    assert!(error.contains("503") && !error.contains("127.0.0.1") && !error.contains("long-token"), "{error}");
    drop(down);
    let busy = answer(429).up_to_n_times(1).mount_as_scoped(&server).await;
    let _then = answer(200).with_priority(9).mount_as_scoped(&server).await;
    assert!(tmdb().title(Kind::Movie, 5).await.unwrap().is_some());
    drop((busy, _then));
    // Not found is an answer: the title is gone.
    assert!(tmdb().title(Kind::Movie, 6).await.unwrap().is_none());
    // Thousands of answers a night have no place in the shared cache.
    let rows: i64 = app.db.with(|c| c.query_row("SELECT count(*) FROM cache", [], |r| r.get(0))).unwrap();
    assert_eq!(rows, 0);
}

#[tokio::test]
async fn an_empty_first_build_is_an_error() {
    let folder = tempfile::tempdir().unwrap();
    let app = app(&folder, None, "", one_row());
    assert!(night(&app, &world(&[]), Profile::Main).await.unwrap_err().to_string().contains("ingen titler"));
    assert!(!snapshot_path(&app, Profile::Main).exists());
    let keyless = App::test(folder.path(), |_, _| {});
    assert!(night(&keyless, &world(&[1]), Profile::Main).await.unwrap_err().to_string().contains("TMDB-nøgle"));
}

fn list_row() -> Value {
    json!({"libraries": [{"id": "jul", "name": "Jul", "type": "movie", "match": {"title_contains_any": ["jul"]}, "rows": [
        {"id": "top", "name": "Top", "mdblist": "me/børnefilm-06-år", "sort": "list", "trust_list": true, "match": {"max_age": 7}},
        {"id": "strict", "name": "Strict", "mdblist": "me/børnefilm-06-år", "sort": "list"}
    ]}]})
}

#[tokio::test]
async fn a_list_is_read_with_the_key_and_else_from_its_public_address() {
    let server = MockServer::start().await;
    let public = json!([{"id": 3, "mediatype": "movie"}, {"id": 1}, {"id": 2, "mediatype": "show"}, {"id": 1}]);
    Mock::given(method("GET"))
        .and(path("/lists/me/b%C3%B8rnefilm-06-%C3%A5r/json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&public))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/lists/me/b%C3%B8rnefilm-06-%C3%A5r/items"))
        .and(query_param("apikey", "good"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"movies": [{"id": 9, "ids": {"tmdb": 2}}, {"id": 3}], "shows": []})))
        .mount(&server)
        .await;
    let world = world(&[1, 2, 3]);
    world.lock().unwrap().films.insert(1, film("Juleaften", 1, "7"));
    for (key, want) in [("", [3, 1]), ("refused", [3, 1]), ("good", [2, 3])] {
        let folder = tempfile::tempdir().unwrap();
        let app = app(&folder, Some(&server), key, list_row());
        let report = night(&app, &world, Profile::Main).await.unwrap();
        assert_eq!(ids(&app, Profile::Main, "top"), want, "{key}");
        // Without trust_list the library's own rule counts.
        assert_eq!(ids(&app, Profile::Main, "strict"), want.into_iter().filter(|id| *id == 1).collect::<Vec<_>>());
        assert!(!report.problems.join(" ").contains("refused"), "{:?}", report.problems);
    }
}

#[tokio::test]
async fn a_lost_list_keeps_yesterdays_row_in_its_order() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"id": 3}, {"id": 1}])))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let folder = tempfile::tempdir().unwrap();
    let app = app(&folder, Some(&server), "", list_row());
    let world = world(&[1, 2, 3]);
    night(&app, &world, Profile::Main).await.unwrap();
    let report = night(&app, &world, Profile::Main).await.unwrap();
    assert_eq!(ids(&app, Profile::Main, "top"), [3, 1]);
    assert!(report.problems.iter().any(|p| p.contains("kunne ikke læses")), "{:?}", report.problems);
}

#[tokio::test]
async fn children_need_mdblists_answer_once_there_is_a_catalog() {
    let server = MockServer::start().await;
    let rows = json!([{"ids": {"imdb": "tt1"}, "commonsense": true, "age_rating": 5, "ratings": [{"source": "imdb", "value": 8.12, "votes": 9}]},
        {"imdb_id": "tt2", "commonsense": true, "age_rating": 12}]);
    Mock::given(method("POST"))
        .and(path("/imdb/movie"))
        .respond_with(ResponseTemplate::new(200).set_body_json(rows))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let folder = tempfile::tempdir().unwrap();
    let app = app(&folder, Some(&server), "secret-key", one_row());
    let world = world(&[1, 2]);
    night(&app, &world, Profile::Kids).await.unwrap();
    assert_eq!(ids(&app, Profile::Kids, "pop"), [1]);
    let error = format!("{:#}", night(&app, &world, Profile::Kids).await.unwrap_err());
    assert!(error.contains("aldersgrænser") && !error.contains("secret-key"), "{error}");
    assert_eq!(ids(&app, Profile::Kids, "pop"), [1]);
    // Adults keep their TMDB rows, and it is said.
    let report = night(&app, &world, Profile::Main).await.unwrap();
    assert!(report.problems.iter().any(|p| p.contains("kun fra TMDB")));
}

#[test]
fn built_in_settings_follow_new_versions_unless_changed_here() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let main = settings::path(&app, Profile::Main);
    install_settings(&app).unwrap();
    let built_in = std::fs::read(&main).unwrap();
    assert_eq!(built_in, std::fs::read("assets/catalogs.json").unwrap());
    // An older built-in version is replaced.
    std::fs::write(&main, "older").unwrap();
    app.db.set_setting("catalog:builtin:Voksne", &hash(b"older")).unwrap();
    install_settings(&app).unwrap();
    assert_eq!(std::fs::read(&main).unwrap(), built_in);
    // The owner's own is not.
    std::fs::write(&main, "own").unwrap();
    install_settings(&app).unwrap();
    assert_eq!(std::fs::read(&main).unwrap(), b"own");
}

#[test]
fn list_names() {
    let name = |v: &str| sources::list_name(&json!(v)).map(|(user, slug)| format!("{user} {slug}"));
    for (value, want) in [
        ("me/films", Some("me films")),
        ("https://mdblist.com/lists/me/films/json", Some("me films")),
        ("https://evil.test/me/films", None),
        ("films", None),
        ("me/../x", None),
    ] {
        assert_eq!(name(value).as_deref(), want, "{value}");
    }
}

#[test]
fn only_one_build_at_a_time() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let first = Busy::new(&app).unwrap();
    assert!(Busy::new(&app).is_err());
    drop(first);
    assert!(Busy::new(&app).is_ok());
}

#[tokio::test]
async fn a_new_install_gets_the_front_page_before_the_rest() {
    let folder = tempfile::tempdir().unwrap();
    let rows = json!([{"id": "all", "name": "Alle"}, {"id": "pop", "name": "Populære", "home": true}]);
    let app = app(&folder, None, "", json!({"libraries": [{"id": "film", "name": "Film", "type": "movie", "rows": rows}]}));
    let (tmdb, today) = (tmdb(&world(&[1, 2])), today());
    let (mut titles, mut available) = (Titles::new(), Availability::load(&folder.path().join("a.json"), today));
    build_one(&app, &tmdb, Profile::Main, true, today, &mut titles, &mut available).await.unwrap();
    assert_eq!((ids(&app, Profile::Main, "pop").len(), ids(&app, Profile::Main, "all").len()), (2, 0));
    build(&app, &tmdb, &[Profile::Main], today).await.unwrap();
    assert_eq!((ids(&app, Profile::Main, "pop").len(), ids(&app, Profile::Main, "all").len()), (2, 2));
}

#[tokio::test]
async fn whole_streaming_services() {
    let folder = tempfile::tempdir().unwrap();
    let app = app(&folder, None, "", one_row());
    let world = world(&[1, 2]);
    // DR has much that IMDb does not know.
    world.lock().unwrap().films.insert(3, json!({"title": "Kun hos DR", "release_date": "2020-01-01"}));
    world.lock().unwrap().found.push(3);
    let row =
        |id: &str| crate::catalog::services::current(&app).row(id).unwrap().items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
    assert!(services::run(&app, &tmdb(&world), today()).await.unwrap().is_empty());
    assert_eq!(row("alt-dr-film"), ["tt1", "tt2", "tmdb:3"]);

    // The next night nothing is looked up again.
    world.lock().unwrap().asked.clear();
    services::run(&app, &tmdb(&world), today()).await.unwrap();
    assert!(!world.lock().unwrap().asked.iter().any(|path| path.starts_with("/movie/")));

    world.lock().unwrap().broken.insert("/discover/movie".into());
    let problems = services::run(&app, &tmdb(&world), today()).await.unwrap();
    assert!(problems[0].starts_with("Alle film på DRTV beholder"), "{problems:?}");
    assert_eq!(row("alt-dr-film").len(), 3);
}

/// An app with both catalogs built, so only the streaming services are left.
async fn with_catalogs(folder: &tempfile::TempDir, world: &Shared) -> App {
    let app = app(folder, None, "", one_row());
    build(&app, &tmdb(world), &PROFILES, today()).await.unwrap();
    app
}

#[tokio::test]
async fn a_restart_during_the_first_fill_goes_on_afterwards() {
    let folder = tempfile::tempdir().unwrap();
    let world = world(&[1, 2]);
    let app = with_catalogs(&folder, &world).await;
    world.lock().unwrap().found.push(3);
    let hangs = move |path: String, _query: discover::Query| {
        let list = path.starts_with("/discover/");
        Box::pin(async move {
            if !list {
                std::future::pending::<()>().await;
            }
            Ok(json!({"results": [{"id": 1}, {"id": 3}], "total_pages": 1}))
        }) as futures::future::BoxFuture<'static, Result<Value>>
    };
    let hangs = Tmdb::new(Box::new(hangs), Duration::ZERO, Duration::ZERO);
    let stopped = tokio::time::timeout(Duration::from_millis(500), services::run(&app, &hangs, today())).await;
    assert!(stopped.is_err() && crate::catalog::services::path(&app).exists());
    assert!(wanted(&app).unwrap(), "most titles are missing");

    // One title without an answer is not worth a new build at every start.
    services::run(&app, &tmdb(&world), today()).await.unwrap();
    assert!(!wanted(&app).unwrap());

    // Nothing at all came: the file must not look like a finished one.
    std::fs::remove_file(crate::catalog::services::path(&app)).unwrap();
    world.lock().unwrap().broken.insert("/".into());
    services::run(&app, &tmdb(&world), today()).await.unwrap();
    assert!(wanted(&app).unwrap());
}

#[tokio::test]
async fn an_empty_answer_does_not_empty_a_service() {
    let folder = tempfile::tempdir().unwrap();
    let app = app(&folder, None, "", one_row());
    let world = world(&[1, 2]);
    services::run(&app, &tmdb(&world), today()).await.unwrap();
    world.lock().unwrap().found.clear();
    world.lock().unwrap().asked.clear();
    let problems = services::run(&app, &tmdb(&world), today()).await.unwrap();
    assert_eq!(crate::catalog::services::current(&app).row("alt-dr-film").map(|row| row.items.len()), Some(2));
    assert!(problems.iter().any(|p| p.starts_with("Alle film på DRTV beholder")), "{problems:?}");
}

#[tokio::test]
async fn a_broken_childrens_catalog_does_not_stop_the_services() {
    let server = MockServer::start().await;
    let list = json!({"results": [{"id": 1}], "total_pages": 1});
    Mock::given(path("/discover/movie")).respond_with(ResponseTemplate::new(200).set_body_json(&list)).mount(&server).await;
    Mock::given(path("/discover/tv")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"results": []}))).mount(&server).await;
    Mock::given(path("/movie/1")).respond_with(ResponseTemplate::new(200).set_body_json(film("Film 1", 1, "7"))).mount(&server).await;
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |config, hosts| {
        config.keys.tmdb = "tmdb-key".into();
        hosts.tmdb = server.uri();
    });
    std::fs::write(settings::path(&app, Profile::Main), one_row().to_string()).unwrap();
    std::fs::write(settings::path(&app, Profile::Kids), "{").unwrap();
    assert!(run(&app).await.unwrap_err().to_string().contains("Børn"), "the failure is still told");
    assert_eq!(crate::catalog::services::current(&app).row("alt-dr-film").map(|row| row.items.len()), Some(1));
}
