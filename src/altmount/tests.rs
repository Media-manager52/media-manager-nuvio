use serde_json::json;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_string_contains, header, method, path as at, query_param},
};

use super::{files::tests::write, nzbs::tests::NZB, *};
use crate::config::Indexer;

struct Place {
    app: App,
    server: MockServer,
    folder: tempfile::TempDir,
}

impl Place {
    async fn new() -> Place {
        let (folder, server) = (tempfile::tempdir().unwrap(), MockServer::start().await);
        let app = App::test(folder.path(), |config, _| {
            config.altmount.url = server.uri();
            config.altmount.api_key = "the-api-key".into();
            // Nobody listens there: a test that needs a grab fails.
            config.indexers = vec![Indexer { name: "One".into(), url: "http://127.0.0.1:9".into(), ..Default::default() }];
        });
        std::fs::create_dir_all(&app.config.altmount.mount).unwrap();
        Place { app, server, folder }
    }

    fn file(&self, path: &str, size: usize) {
        write(&self.app.config.altmount.mount, path, size);
    }

    /// An upload whose NZB is already on the disk.
    fn upload(&self, name: &str) -> Candidate {
        let release = Release {
            indexer: "One".into(),
            guid: format!("guid-{name}"),
            name: name.into(),
            link: "http://x/?apikey=s".into(),
            ..Default::default()
        };
        nzbs::store(&self.folder.path().join("nzb"), &release.upload_key(), NZB).unwrap();
        Candidate { id: "old".into(), release, ..Default::default() }
    }

    async fn answer(&self, answer: ResponseTemplate, times: u64) {
        self.server.reset().await;
        Mock::given(method("POST")).and(at("/api/nzb/streams")).respond_with(answer).expect(times).mount(&self.server).await;
    }

    fn avoided(&self) -> Vec<(String, String, String, i64)> {
        let sql = "SELECT upload, title_id, reason, until FROM avoid ORDER BY title_id";
        let rows = self.app.db.with(|c| c.prepare(sql)?.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect());
        let hours = |until: i64| (until - now() + 60) / 3600;
        rows.map(|rows: Vec<(String, String, String, i64)>| rows.into_iter().map(|(a, b, c, until)| (a, b, c, hours(until))).collect())
            .unwrap()
    }
}

fn film() -> Target {
    Target { kind: Kind::Movie, id: "tt0133093".into(), season: 0, episode: 0 }
}

fn episode(season: u16, episode: u16) -> Target {
    Target { kind: Kind::Series, id: "tt1234567".into(), season, episode }
}

fn streams(paths: &[&str]) -> ResponseTemplate {
    let list: Vec<_> =
        paths.iter().map(|p| json!({ "url": format!("http://altmount/api/files/stream?path={p}&download_key=k"), "name": "x" })).collect();
    ResponseTemplate::new(200).set_body_json(json!({ "streams": list, "_queue_item_id": 7 }))
}

fn error(status: u16, text: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "success": false, "error": { "message": text } }))
}

#[tokio::test]
async fn prepares_a_film_once() {
    let place = Place::new().await;
    let upload = place.upload("Film 2024: Æ/1080p");
    let import = import_name(&upload.release.name, NZB);
    assert!(import.starts_with("Film 2024_ _1080p.mm-") && import.len() == 21 + 24, "{import}");
    let path = format!("/nuvio/{import}/film.mkv");
    place.file(&path, 7);
    Mock::given(method("POST"))
        .and(at("/api/nzb/streams"))
        .and(header("X-Api-Key", "the-api-key"))
        .and(body_string_contains(format!("filename=\"{import}.nzb\"")))
        .and(body_string_contains("name=\"category\"\r\n\r\nnuvio\r\n"))
        .and(body_string_contains("name=\"timeout\"\r\n\r\n100\r\n"))
        .and(body_string_contains("<segment bytes"))
        .respond_with(streams(&[&path]))
        .expect(1)
        .mount(&place.server)
        .await;
    assert!(ready_for(&place.app, &film()).is_empty());
    for _ in 0..2 {
        assert_eq!(prepare(&place.app, &film(), &upload, false).await, Ok(Prepared { path: path.clone(), size: 7 }));
    }
    let ready = ready_for(&place.app, &film());
    assert_eq!((ready.len(), ready[0].ready.as_deref()), (1, Some(path.as_str())));
    assert!(ready[0].id != "old" && ready[0].release == upload.release);
    assert!(on_mount(&place.app, &path).is_some());
    std::fs::remove_file(on_mount(&place.app, &path).unwrap()).unwrap();
    assert!(ready_for(&place.app, &film()).is_empty(), "a file that is gone is not ready");
}

#[tokio::test]
async fn two_people_share_a_job_that_outlives_them() {
    let place = Place::new().await;
    let upload = place.upload("Film.2024");
    place.file("/nuvio/f/film.mkv", 7);
    place.answer(streams(&["/nuvio/f/film.mkv"]).set_delay(Duration::from_millis(150)), 1).await;
    let film = film();
    let ask = || prepare(&place.app, &film, &upload, false);
    let leaves = tokio::time::timeout(Duration::from_millis(30), ask());
    let (left, a, b) = tokio::join!(leaves, ask(), ask());
    assert!(left.is_err() && a.is_ok() && a == b);
    // Alone and gone: the work still ends.
    let other = place.upload("Other.2024");
    place.answer(streams(&["/nuvio/f/film.mkv"]).set_delay(Duration::from_millis(50)), 1).await;
    assert!(tokio::time::timeout(Duration::from_millis(10), prepare(&place.app, &film, &other, false)).await.is_err());
    for _ in 0..100 {
        if ready_for(&place.app, &film).len() == 2 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the work stopped with the person");
}

#[tokio::test]
async fn a_person_does_not_inherit_the_night_jobs_refusal() {
    let flights = Flights::<Option<u8>>::default();
    let slow = flights.share("a", true, async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        None
    });
    let (night, person) = tokio::join!(slow, flights.share("a", false, async { Some(1) }));
    assert_eq!((night, person), ((Some(None), true), (Some(None), true)), "joined, and told it was a background job");
    assert_eq!(flights.share("a", false, async { Some(1) }).await, (Some(Some(1)), false));
    assert_eq!(flights.share("b", false, async { panic!("broken") }).await, (None, false));
    assert_eq!(flights.share("b", false, async { Some(2) }).await, (Some(Some(2)), false), "a panic leaves nothing behind");
}

#[tokio::test]
async fn an_indexer_that_is_out_is_not_the_uploads_fault() {
    for (answer, want, avoided) in [
        (ResponseTemplate::new(200).set_body_bytes(NZB), Ok(7), 0),
        (ResponseTemplate::new(503), Err(Failure::NotDelivered), 0),
        (ResponseTemplate::new(200).set_body_string("<nzb><file>"), Err(Failure::Failed), 1),
    ] {
        let mut place = Place::new().await;
        let (indexer, altmount) = (place.server.uri(), place.server.uri());
        place.app = App::test(place.folder.path(), |config, _| {
            config.altmount.url = altmount;
            config.indexers =
                vec![Indexer { name: "One".into(), kind: "newznab".into(), url: indexer, api_key: "k".into(), ..Default::default() }];
        });
        place.file("/nuvio/f/film.mkv", 7);
        place.answer(streams(&["/nuvio/f/film.mkv"]), want.is_ok() as u64).await;
        Mock::given(method("GET")).respond_with(answer).expect(1).mount(&place.server).await;
        let release = Release { indexer: "One".into(), guid: "abc123".into(), name: "Film".into(), ..Default::default() };
        let upload = Candidate { release, ..Default::default() };
        assert_eq!(prepare(&place.app, &film(), &upload, false).await.map(|file| file.size), want);
        assert_eq!(place.avoided().len(), avoided);
        if want.is_ok() {
            // The NZB is kept: another try costs no grab.
            place.app.db.with(|c| c.execute("DELETE FROM prepared", [])).unwrap();
            place.server.reset().await;
            place.answer(streams(&["/nuvio/f/film.mkv"]), 1).await;
            assert!(prepare(&place.app, &film(), &upload, false).await.is_ok());
        }
    }
    let place = Place::new().await;
    let mut upload = place.upload("Film");
    upload.release.indexer = "Removed".into();
    assert_eq!(prepare(&place.app, &film(), &upload, false).await, Err(Failure::NotDelivered));
}

#[tokio::test]
async fn a_season_pack_gives_every_episode() {
    let place = Place::new().await;
    let upload = place.upload("Show.S01.1080p");
    let import = format!("/nuvio/{}", import_name("Show.S01.1080p", NZB));
    for (file, size) in [("Show.S01E01.mkv", 5), ("Season 1/Show.S01E02.mkv", 6), ("Sample/Show.S01E03.mkv", 7), ("Show.S01E04-E05.mkv", 8)]
    {
        place.file(&format!("{import}/{file}"), size);
    }
    place.file("/nuvio/Another.Show/Show.S01E03.mkv", 9);
    place.answer(streams(&[&format!("{import}/Season%201/Show.S01E02.mkv")]), 1).await;
    let got = prepare(&place.app, &episode(1, 2), &upload, false).await.unwrap();
    assert_eq!(got, Prepared { path: format!("{import}/Season 1/Show.S01E02.mkv"), size: 6 });
    for (number, size) in [(1, 5), (4, 8), (5, 8)] {
        let ready = ready_for(&place.app, &episode(1, number));
        assert_eq!(ready.len(), 1, "{number}");
        assert_eq!(prepare(&place.app, &episode(1, number), &upload, false).await.unwrap().size, size);
    }
    assert!(ready_for(&place.app, &episode(1, 3)).is_empty(), "a sample is no episode, nor is another show's file");
    // Another episode that came later is found without AltMount.
    place.file(&format!("{import}/Show.S01E06.mkv"), 4);
    assert_eq!(prepare(&place.app, &episode(1, 6), &upload, false).await.unwrap().size, 4);
    // One that is not there: the pack stays good for the others.
    place.answer(streams(&[]), 1).await;
    assert_eq!(prepare(&place.app, &episode(1, 9), &upload, false).await, Err(Failure::EpisodeMissing));
    assert!(place.avoided().is_empty());
}

#[tokio::test]
async fn a_double_episode_is_ready_for_both() {
    for (file, asked, answered) in [("Show.S04E19-20.mkv", 19, true), ("Show.S04E19-20.mkv", 20, false), ("a8f3.mkv", 20, true)] {
        let place = Place::new().await;
        let mut upload = place.upload("Show.S04E19-20.1080p");
        (upload.facts.seasons, upload.facts.episodes) = (vec![4], vec![19, 20]);
        let path = format!("/nuvio/{}/{file}", import_name(&upload.release.name, NZB));
        place.file(&path, 5);
        // AltMount itself does not know that `E19-20` holds episode 20.
        place.answer(if answered { streams(&[&path]) } else { streams(&[]) }, 1).await;
        assert_eq!(prepare(&place.app, &episode(4, asked), &upload, false).await.unwrap().path, path);
        for number in [19, 20] {
            assert_eq!(ready_for(&place.app, &episode(4, number)).len(), 1, "{file} {asked} {number}");
            assert_eq!(prepare(&place.app, &episode(4, number), &upload, false).await.unwrap().path, path);
        }
        assert!(ready_for(&place.app, &episode(4, 21)).is_empty());
    }
}

#[tokio::test]
async fn specials() {
    let place = Place::new().await;
    let upload = place.upload("Show.Complete");
    let import = format!("/nuvio/{}", import_name("Show.Complete", NZB));
    place.file(&format!("{import}/Show.S00E03.mkv"), 5);
    place.file(&format!("{import}/Show.S01E03.mkv"), 6);
    place.answer(error(400, "Episode not specified"), 1).await;
    assert_eq!(prepare(&place.app, &episode(0, 3), &upload, false).await.unwrap().size, 5);
    let single = place.upload("Single");
    place.answer(streams(&[&format!("{import}/Show.S01E03.mkv")]), 1).await;
    assert_eq!(prepare(&place.app, &episode(0, 4), &single, false).await, Err(Failure::EpisodeMissing));
}

#[test]
fn unsupported_format_never_hides_the_upload() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let release = Release { indexer: "One".into(), guid: "compressed".into(), ..Default::default() };
    let trouble = client::failure(reqwest::StatusCode::INTERNAL_SERVER_ERROR, "compressed media files are not supported");
    assert_eq!(trouble, Trouble::Unsupported);
    for _ in 0..=TOO_OFTEN {
        assert_eq!(note_failure(&app, &film(), &release, trouble), Failure::Unsupported);
    }
    assert_eq!(app.db.with(|db| db.query_row("SELECT COUNT(*) FROM avoid", [], |r| r.get::<_, i64>(0))).unwrap(), 0);
}

#[tokio::test(start_paused = true)]
async fn timeout_spares_other_waiters_and_background_jobs() {
    for background in [false, true] {
        let flights = Flights::default();
        let (done, finished) = tokio::sync::oneshot::channel();
        let work = flights.share("film", background, async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            done.send(()).unwrap();
        });
        let mut work = Box::pin(work);
        assert!(tokio::time::timeout(Duration::from_secs(1), &mut work).await.is_err());
        if background {
            drop(work);
        }
        flights.cancel_unused("film");
        finished.await.unwrap();
    }
}

#[tokio::test]
async fn failures_are_remembered_as_they_should() {
    let gone = "no such article";
    let broken = "failed to iterate RAR archive: rardecode: x";
    for (name, answer, want, avoided) in [
        ("dead", error(500, gone), Failure::Dead, Some(("dead", 168))),
        ("broken", error(500, broken), Failure::Failed, Some(("failed", 2))),
        ("several", streams(&["/a.mkv", "/b.mkv"]), Failure::Failed, Some(("failed", 2))),
        ("nothing known", streams(&[]), Failure::Failed, Some(("failed", 2))),
        ("only info", streams(&[]), Failure::Dead, Some(("dead", 168))),
        ("slow", error(408, "NZB processing timed out"), Failure::Failed, None),
        ("not json", ResponseTemplate::new(200).set_body_string("<html>"), Failure::Failed, None),
        ("outage", error(500, "dial tcp: i/o timeout"), Failure::Unavailable, None),
        ("busy", error(503, "importer busy"), Failure::Unavailable, None),
        ("wrong key", error(401, "Invalid X-Api-Key"), Failure::Unavailable, None),
        ("moved", ResponseTemplate::new(302).insert_header("location", "http://127.0.0.1:9/"), Failure::Unavailable, None),
        ("not on the mount", streams(&["/nuvio/hidden.mkv"]), Failure::Unavailable, None),
    ] {
        let place = Place::new().await;
        let upload = place.upload(name);
        if name == "only info" {
            place.file(&format!("/nuvio/{}/info.nfo", import_name(name, NZB)), 1);
        }
        place.answer(answer, 1).await;
        assert_eq!(prepare(&place.app, &film(), &upload, false).await, Err(want.clone()), "{name}");
        let expected: Vec<_> =
            avoided.iter().map(|(reason, hours)| (format!("One|guid-{name}"), String::new(), reason.to_string(), *hours)).collect();
        assert_eq!(place.avoided(), expected, "{name}");
        if want == Failure::Dead {
            // Known to be gone: AltMount is not asked again.
            assert_eq!(prepare(&place.app, &film(), &upload, false).await, Err(Failure::Dead));
        }
    }
    let place = Place::new().await;
    let upload = place.upload("Film");
    let off = App::test(place.folder.path(), |config, _| {
        config.indexers = place.app.config.indexers.clone();
        config.altmount.url = "http://127.0.0.1:9".into();
    });
    assert_eq!(prepare(&off, &film(), &upload, false).await, Err(Failure::Unavailable), "AltMount is off");
}

#[tokio::test]
async fn three_unclear_failures_hide_an_upload_for_the_title() {
    let place = Place::new().await;
    let upload = place.upload("Film");
    place.answer(error(408, "timed out"), 2).await;
    for _ in 0..2 {
        assert_eq!(prepare(&place.app, &film(), &upload, false).await, Err(Failure::Failed));
    }
    place.file("/nuvio/f/film.mkv", 7);
    place.answer(streams(&["/nuvio/f/film.mkv"]), 1).await;
    prepare(&place.app, &film(), &upload, false).await.unwrap();
    std::fs::remove_file(on_mount(&place.app, "/nuvio/f/film.mkv").unwrap()).unwrap();
    place.answer(error(408, "timed out"), 3).await;
    for left in [0, 0, 1] {
        prepare(&place.app, &film(), &upload, false).await.unwrap_err();
        assert_eq!(place.avoided().len(), left, "a success starts the count again");
    }
    assert_eq!(place.avoided(), [("One|guid-Film".into(), "tt0133093".into(), "failed".into(), 168)]);
}

#[tokio::test]
async fn avoided_uploads_are_not_ready() {
    let place = Place::new().await;
    let upload = place.upload("Film");
    place.file("/nuvio/f/film.mkv", 7);
    let rows = BTreeMap::from([((0, 0), Prepared { path: "/nuvio/f/film.mkv".into(), size: 7 })]);
    save(&place.app, &film(), &upload, &rows);
    let ban = |upload: &str, title: &str, until: i64| {
        let sql = "INSERT OR REPLACE INTO avoid VALUES(?1,?2,'film','banned',?3)";
        place.app.db.with(|c| c.execute("DELETE FROM avoid", []).and(c.execute(sql, params![upload, title, now() + until]))).unwrap();
        ready_for(&place.app, &film()).len()
    };
    for (key, title, until, want) in [
        ("One|guid-Film", "", 60, 0),
        ("One|guid-Film", "tt0133093", 60, 0),
        ("One|guid-Film", "tt9", 60, 1),
        ("One|guid-Film", "", -1, 1),
        ("Two|guid-Film", "", 60, 1),
        ("film", "", 60, 0),
    ] {
        assert_eq!(ban(key, title, until), want, "{key} {title} {until}");
    }
    // A short failure never replaces the owner's longer ban.
    ban("One|guid-Film", "", 900_000);
    note_failure(&place.app, &film(), &upload.release, Trouble::Broken);
    assert_eq!(place.avoided()[0].2, "banned");
}

#[tokio::test]
async fn old_library_files() {
    let place = Place::new().await;
    place.file("/library/film.mkv", 3);
    let old = |path: &str| Candidate { library: true, ready: Some(path.into()), ..Default::default() };
    assert_eq!(prepare(&place.app, &film(), &old("/library/film.mkv"), false).await.unwrap().size, 3);
    assert_eq!(prepare(&place.app, &film(), &old("/library/../../secret"), false).await, Err(Failure::Failed));
    assert_eq!(prepare(&place.app, &film(), &old("/library/gone.mkv"), false).await, Err(Failure::Failed));
    std::fs::remove_dir_all(&place.app.config.altmount.mount).unwrap();
    assert_eq!(prepare(&place.app, &film(), &old("/library/film.mkv"), false).await, Err(Failure::Unavailable), "the mount is gone");
    assert!(place.avoided().is_empty());
}

#[tokio::test]
async fn a_file_that_turned_bad() {
    let place = Place::new().await;
    let upload = place.upload("Film");
    for (status, pack, want) in [
        ("healthy", false, None),
        ("degraded", false, Some("failed")),
        ("corrupted", false, Some("dead")),
        ("corrupted", true, Some("failed")),
    ] {
        place.server.reset().await;
        place.app.db.with(|c| c.execute("DELETE FROM avoid", [])).unwrap();
        Mock::given(at("/api/health"))
            .and(query_param("search", "film.mkv"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "success": true, "data": [
                { "file_path": "nuvio/other/film.mkv", "status": "corrupted" }, { "file_path": "nuvio/f/film.mkv", "status": status } ] })))
            .mount(&place.server)
            .await;
        let mut upload = upload.clone();
        upload.facts.season_pack = pack;
        assert_eq!(turned_bad(&place.app, &upload, "/nuvio/f/film.mkv").await, want.is_some());
        assert_eq!(place.avoided().first().map(|row| row.2.clone()).as_deref(), want, "{status} {pack}");
    }
    place.server.reset().await;
    assert!(!turned_bad(&place.app, &upload, "/nuvio/f/film.mkv").await, "no answer is no verdict");
}

#[tokio::test]
async fn tells_whether_altmount_can_be_used() {
    let place = Place::new().await;
    for (code, want) in [(401, "AltMount afviser nøglen"), (404, "Afspilning (Stremio) er slået fra i AltMount"), (400, "ukendt version")]
    {
        place.answer(error(code, "x"), 1).await;
        let got = status(&place.app).await.unwrap_or_else(|e| e.to_string());
        assert_eq!(got, want);
    }
    place.server.reset().await;
    let stats = json!({ "success": true, "data": { "system": { "version": "v0.4.0-mm.11" } } });
    Mock::given(at("/api/system/stats")).respond_with(ResponseTemplate::new(200).set_body_json(stats)).mount(&place.server).await;
    Mock::given(at("/api/nzb/streams")).respond_with(error(400, "No file provided")).mount(&place.server).await;
    assert_eq!(status(&place.app).await.unwrap(), "v0.4.0-mm.11");
    let off = App::test(place.folder.path(), |config, _| {
        config.altmount.url = "http://127.0.0.1:9".into();
        config.altmount.api_key = "the-api-key".into();
    });
    let error = format!("{:?}", status(&off).await.unwrap_err());
    assert!(error.contains("svarer ikke") && !error.contains("the-api-key") && !error.contains("127.0.0.1"), "{error}");
}

#[tokio::test]
async fn cancelled_file_work_keeps_its_slot_until_the_thread_exits() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let slots = &app.altmount.file_slots;
    let available = slots.available_permits();
    let (started, wait) = tokio::sync::oneshot::channel();
    let (release, blocked) = std::sync::mpsc::channel();
    let worker = app.clone();
    let task = tokio::spawn(async move {
        aside(&worker, move |_| {
            started.send(()).unwrap();
            blocked.recv_timeout(Duration::from_secs(5)).unwrap();
        })
        .await
    });
    wait.await.unwrap();
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert_eq!(slots.available_permits(), available - 1);
    release.send(()).unwrap();
    let _all = tokio::time::timeout(Duration::from_secs(2), slots.acquire_many(available as u32)).await.unwrap().unwrap();
}

#[tokio::test]
async fn unavailable_file_workers_are_not_a_cache_miss() {
    let place = Place::new().await;
    let mut candidate = place.upload("Film.2026.1080p");
    candidate.ready = Some("/nuvio/film.mkv".into());
    place.app.altmount.file_slots.close();
    assert_eq!(reuse(&place.app, &film(), &candidate).await, Err(Failure::Unavailable));
    assert_eq!(fetch_nzb(&place.app, &candidate.release, false).await, Err(Trouble::Outage));
}
