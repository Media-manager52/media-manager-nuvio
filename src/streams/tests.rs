use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use anyhow::Context;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

use super::*;
use crate::{
    catalog::data,
    config::Indexer,
    db::now,
    model::{Kind, Measured, NameFacts, Profile, Release, Resolution},
    search::Found,
};

fn movie() -> Target {
    Target { kind: Kind::Movie, id: "tt0133093".into(), season: 0, episode: 0 }
}

fn upload(indexer: &str, name: &str) -> Candidate {
    Candidate {
        release: Release { indexer: indexer.into(), guid: format!("guid-{name}"), name: name.into(), ..Default::default() },
        facts: NameFacts { resolution: Resolution::P1080, ..Default::default() },
        sources: 1,
        ..Default::default()
    }
}

fn ready(name: &str, languages: &[&str], width: u32) -> Candidate {
    let measured = Measured { audio: languages.iter().map(|l| l.to_string()).collect(), width, ..Default::default() };
    Candidate { ready: Some(format!("/nuvio/{name}/film.mkv")), measured: Some(measured), ..upload("A", name) }
}

fn option(id: &str, rank: u32, change: impl FnOnce(&mut Choice)) -> Choice {
    let mut candidate = upload("A", &format!("Film.1999.1080p-{id}"));
    candidate.id = id.into();
    let title = Title { name: "Film".into(), year: 1999, original_language: Some("en".into()), ..Default::default() };
    let mut choice = Choice { target: movie(), title, candidate, list_id: "list".into(), rank };
    change(&mut choice);
    choice
}

fn app(change: impl FnOnce(&App)) -> (tempfile::TempDir, App) {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    change(&app);
    (folder, app)
}

fn ids(choices: &[Choice]) -> Vec<&str> {
    choices.iter().map(|c| c.candidate.id.as_str()).collect()
}

fn viewer(profile: Profile, dolby_vision: Option<bool>) -> Viewer {
    let mut viewer = Viewer::default();
    (viewer.person.profile, viewer.person.dolby_vision) = (profile, dolby_vision);
    viewer
}

fn avoid(app: &App, upload: &str, title: &str, name: &str, until: i64) {
    app.db.with(|c| c.execute("INSERT INTO avoid VALUES(?1,?2,?3,'dead',?4)", (upload, title, name, until))).unwrap();
}

#[test]
fn a_ready_file_stands_for_the_same_upload_and_keeps_the_others() {
    let mut twice = upload("B", "film.1999.1080p-g");
    twice.sources = 3;
    let all = merge(vec![ready("Film.1999.1080p-G", &["da"], 1920)], vec![twice, upload("B", "Other")], |n| n.to_lowercase());
    assert_eq!(all.len(), 2);
    assert_eq!((all[0].release.indexer.as_str(), all[0].sources, all[0].ready.is_some()), ("A", 3, true));
    assert_eq!(all[1].release.name, "Other");
}

#[test]
fn shows_what_was_ranked_and_keeps_the_rest_behind_it() {
    let all: Vec<_> = (0..30).map(|n| upload("A", &format!("{n:02}"))).collect();
    let four = |mut all: Vec<Candidate>| {
        let rest = all.split_off(4);
        Ranking { shown: all, rest }
    };
    let list = arrange(&movie(), &Title::default(), &mut Ids::default(), all, four);
    assert_eq!((list.shown, list.choices.len()), (4, KEPT));
    for (at, choice) in list.choices.iter().enumerate() {
        assert_eq!((choice.rank as usize, choice.candidate.release.name.as_str()), (at + 1, format!("{at:02}").as_str()));
        assert_eq!(choice.list_id, list.choices[0].list_id);
    }
    // What the ranking refuses is not offered at all.
    let list = arrange(&movie(), &Title::default(), &mut Ids::default(), vec![upload("A", "x")], |_| Ranking::default());
    assert!(list.choices.is_empty() && list.shown == 0);
}

/// The real ranking and cards, from candidates to what the TV gets and back.
#[test]
fn every_card_plays_the_choice_it_describes() {
    let (_folder, app) = app(|_| {});
    let mut viewer = viewer(Profile::Main, None);
    viewer.base_url = "https://addon.test/token".into();
    let mut heavy = upload("B", "Film.1999.2160p.WEB-DL-H");
    (heavy.facts.resolution, heavy.release.size) = (Resolution::P2160, 20 << 30);
    let mut dub = upload("B", "Film.1999.German.1080p-D");
    (dub.facts.audio, dub.release.size) = (vec!["de".into()], 9 << 30);
    // Posted twice: one card, but both can play.
    let (mut plain, mut twin) = (upload("B", "Film.1999.1080p-P"), upload("C", "Film.1999.1080p-P@X"));
    (plain.release.size, twin.release.size) = (8 << 30, 8 << 30);
    let title = Title { name: "Film".into(), original_language: Some("en".into()), ..Default::default() };
    let list =
        arrange(&movie(), &title, &mut Ids::default(), vec![dub, twin, plain, heavy], |c| cards::rank_all(&viewer, &movie(), &title, c));
    assert!(choices::save(&app, &list.choices, true));
    let cards = render(&viewer, &movie(), &list);
    assert_eq!((cards.len(), list.choices.len()), (3, 4));
    for (card, shown) in cards.iter().zip(&list.choices) {
        let id = card.url.strip_prefix("https://addon.test/token/usenet/").unwrap();
        assert_eq!(choice(&app, id).unwrap().candidate, shown.candidate);
    }
    let names = |list: &[Choice]| list.iter().map(|c| c.candidate.release.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&list.choices)[0], "Film.1999.2160p.WEB-DL-H");
    // The German copy is on the list, but never plays by itself.
    let next = names(&alternatives(&app, &list.choices[0]));
    assert!(next.len() == 2 && next.iter().all(|n| n.contains("-P")), "{next:?}");
}

#[test]
fn an_upload_keeps_its_id_within_a_list() {
    let mut list = Ids::default();
    let mut first = [ready("Film", &[], 0)];
    list.assign(&mut first);
    let mut later = [upload("A", "New"), upload("A", "Film"), upload("B", "Film")];
    list.assign(&mut later);
    assert_eq!(first[0].id, later[1].id);
    assert!(later[0].id != later[1].id && later[1].id != later[2].id);
    // Library files have no upload behind them.
    let file = |path: &str| Candidate { library: true, ready: Some(path.into()), ..Default::default() };
    let mut files = [file("/a"), file("/b"), file("/a")];
    list.assign(&mut files);
    assert!(files[0].id != files[1].id && files[0].id == files[2].id);
    let mut another = [upload("A", "Film")];
    Ids::default().assign(&mut another);
    assert_ne!(another[0].id, first[0].id);
}

#[test]
fn a_refused_person_gets_the_reason_as_the_only_card() {
    let viewer = Viewer { base_url: "https://addon.test/token".into(), ..Default::default() };
    let card = serde_json::to_value(message_card(&viewer, "Der ses allerede på 2 skærme".into())).unwrap();
    let want = serde_json::json!({
        "name": "Media Manager", "title": "Der ses allerede på 2 skærme",
        "url": "https://addon.test/token/besked", "behaviorHints": { "notWebReady": false },
    });
    assert_eq!(card, want);
}

#[tokio::test]
async fn a_child_gets_nothing_outside_the_catalog_and_nobody_searches() {
    let (_folder, app) = app(|_| {});
    for profile in [Profile::Kids, Profile::Teen] {
        assert!(list(&app, &viewer(profile, None), &movie()).await.is_empty());
        assert!(ranked(&app, &viewer(profile, None), &movie(), false).await.unwrap().is_empty());
    }
    assert!(app.streams.searches.open(&movie()).is_none());
}

#[test]
fn waits_only_as_long_as_the_ready_files_deserve() {
    let (hd, uhd, unknown) = (ready("hd", &["da"], 1920), ready("uhd", &["en"], 3840), ready("x", &[], 0));
    let mut name_only = ready("DANISH", &[], 0);
    name_only.measured = None;
    name_only.facts.audio = vec!["da".into()];
    for (children, files, want) in [
        (false, vec![], None),
        (false, vec![&hd], Some((1, 300))),
        (false, vec![&uhd], Some((1, 1200))),
        (false, vec![&uhd, &hd], Some((2, 0))),
        (false, vec![&unknown], Some((1, 300))),
        (true, vec![&hd], Some((1, 300))),
        // A child waits for the search until Danish speech is certain.
        (true, vec![&uhd], None),
        (true, vec![&name_only], None),
        (true, vec![&uhd, &hd], Some((1, 300))),
    ] {
        let files: Vec<_> = files.into_iter().cloned().collect();
        let got = rules::early_answer(children, &files).map(|(ready, delay)| (ready.len(), delay.as_millis() as u64));
        assert_eq!(got, want, "children {children}, {} files", files.len());
    }
}

#[tokio::test]
async fn a_slow_search_does_not_hold_a_ready_file() {
    let soon = || Instant::now() + Duration::from_millis(20);
    let slow = || {
        tokio::spawn(async {
            tokio::time::sleep(Duration::from_millis(80)).await;
            Ok("full")
        })
    };
    assert_eq!(full_or_early(tokio::spawn(async { Ok("full") }), soon(), async { Some("early") }).await, Some("full"));
    let failed = || tokio::spawn(async { Err("without the search") });
    assert_eq!(full_or_early(failed(), soon(), async { Some("early") }).await, Some("early"));
    assert_eq!(full_or_early(failed(), soon(), async { None }).await, Some("without the search"));
    assert_eq!(full_or_early(slow(), soon(), async { Some("early") }).await, Some("early"));
    // The ready file could not be offered after all.
    assert_eq!(full_or_early(slow(), soon(), async { None }).await, Some("full"));
}

#[tokio::test]
async fn everybody_shares_one_search_and_a_failed_one_is_forgotten() {
    let (searches, calls) = (Searches::default(), Arc::new(AtomicUsize::new(0)));
    let start = |target: &Target, answer: Option<Found>| {
        let calls = calls.clone();
        searches.start(target, async { Ok(Title { name: "Film".into(), ..Default::default() }) }, move |_| async move {
            calls.fetch_add(1, SeqCst);
            tokio::time::sleep(Duration::from_millis(20)).await;
            answer.context("offline")
        })
    };
    let found = |complete, count| Found { candidates: vec![upload("A", "Film"); count], complete, ..Default::default() };
    // The one who started it leaves; the others still get the answer.
    assert!(searches.open(&movie()).is_none());
    drop(start(&movie(), Some(found(true, 1))));
    let (one, two) = (start(&movie(), None), start(&movie(), None));
    assert_eq!(one.title().await.unwrap().name, "Film");
    assert!(!one.succeeded());
    assert_eq!(one.found().await.unwrap().candidates.len(), 1);
    assert!(two.succeeded() && Arc::ptr_eq(&two, &start(&movie(), None)) && searches.open(&movie()).is_some());
    assert_eq!(calls.load(SeqCst), 1);
    // Adults and children have their own list of the same search.
    let list = |v: &Viewer| one.with_ids(v, |ids| ids.list.clone());
    let (adult, child) = (viewer(Profile::Main, None), viewer(Profile::Kids, None));
    assert_eq!(list(&adult), list(&adult));
    assert!(list(&adult) != list(&child) && list(&adult) != list(&viewer(Profile::Main, Some(false))));

    for (n, (answer, seconds)) in [
        (Some(found(true, 1)), 300),
        (Some(found(false, 1)), 90),
        (Some(Found { loading: true, ..found(false, 1) }), 3),
        (Some(found(true, 0)), 30),
        (None, 0),
    ]
    .into_iter()
    .enumerate()
    {
        let target = Target { id: format!("tt{n}"), ..movie() };
        let search = start(&target, answer);
        assert_eq!(search.found().await.is_none(), seconds == 0);
        let kept = search.kept_for().unwrap().as_secs_f64();
        assert!(kept <= seconds as f64 && kept > seconds as f64 - 2.0, "{n}: kept {kept}");
        assert_eq!(searches.open(&target).is_some(), seconds > 0);
    }
}

#[tokio::test]
async fn an_unknown_title_or_a_crash_ends_the_wait() {
    let searches = Searches::default();
    let none = |_| async { Ok(Found::default()) };
    let search = searches.start(&movie(), async { anyhow::bail!("unknown") }, none);
    assert!(search.title().await.is_none() && search.found().await.is_none());
    let search = searches.start(&movie(), async { panic!("a crash in this test is expected") }, none);
    assert!(search.title().await.is_none() && search.found().await.is_none());
    assert!(searches.open(&movie()).is_none());
}

#[test]
fn a_choice_plays_after_a_restart_and_is_forgotten_after_a_day() {
    let (_folder, app) = app(|_| {});
    let shown = option("one", 1, |c| c.candidate.ready = Some("/nuvio/a.mkv".into()));
    assert!(choices::save(&app, std::slice::from_ref(&shown), true));
    let got = choice(&app, "one").unwrap();
    assert_eq!((got.target, got.title, got.candidate), (shown.target.clone(), shown.title.clone(), shown.candidate.clone()));
    assert_eq!((got.list_id.as_str(), got.rank), ("list", 1));
    assert!(choice(&app, "two").is_none());

    // An early answer never changes the order the full list saved.
    let mut early = shown.clone();
    early.rank = 7;
    assert!(choices::save(&app, &[early.clone()], false));
    assert_eq!(choice(&app, "one").unwrap().rank, 1);
    assert!(choices::save(&app, &[early], true));
    assert_eq!(choice(&app, "one").unwrap().rank, 7);

    app.db.with(|c| c.execute("UPDATE choices SET created_at=?1", [now() - 25 * 3600])).unwrap();
    assert!(choices::save(&app, &[option("two", 1, |_| {})], true));
    assert!(choice(&app, "one").is_none() && choice(&app, "two").is_some());

    app.db.with(|c| c.execute("UPDATE choices SET candidate='broken'", [])).unwrap();
    assert!(choice(&app, "two").is_none());
    app.db.with(|c| c.execute("DROP TABLE choices", [])).unwrap();
    assert!(!choices::save(&app, &[shown], true));
}

#[test]
fn alternatives_follow_the_list_the_person_saw() {
    let (_folder, app) = app(|_| {});
    let mut all: Vec<_> = ["a", "b", "c", "d", "e"].iter().zip(1..).map(|(id, rank)| option(id, rank, |_| {})).collect();
    all.push(option("other-film", 3, |c| c.target.id = "tt1".into()));
    all.push(option("other-list", 3, |c| c.list_id = "newer".into()));
    assert!(choices::save(&app, &all, true));
    let next = |id| choices_of(&app, id);
    assert_eq!(next("b"), ["c", "d", "e"]);
    assert_eq!(next("e"), [""; 0]);
    assert_eq!(next("other-list"), [""; 0]);

    // Dead since, dead for another title, and no longer avoided.
    let key = |at: usize| all[at].candidate.release.upload_key();
    avoid(&app, &key(2), "", "", now() + 60);
    avoid(&app, &key(3), "tt1", "", now() + 60);
    avoid(&app, &key(4), "", "", now() - 60);
    assert_eq!(next("b"), ["d", "e"]);
    avoid(&app, &key(3), "tt0133093", "", now() + 60);
    assert_eq!(next("b"), ["e"]);
}

fn choices_of(app: &App, id: &str) -> Vec<String> {
    ids(&alternatives(app, &choice(app, id).unwrap())).into_iter().map(String::from).collect()
}

#[test]
fn a_ban_counts_everywhere_but_a_dead_upload_only_at_its_indexer() {
    let (_folder, app) = app(|_| {});
    let holds = |app: &App, c: &Candidate| choices::avoided(app, &movie()).holds(c, |n| n.to_lowercase().replace('.', " "));
    let (one, two) = (upload("A", "Film.1080p"), upload("B", "film 1080p"));
    assert!(!holds(&app, &one));
    avoid(&app, &one.release.upload_key(), "", "Film.1080p", now() + 60);
    assert!(holds(&app, &one) && !holds(&app, &two));
    avoid(&app, "Film.1080p", "", "Film.1080p", now() + 60);
    assert!(holds(&app, &two) && !holds(&app, &upload("A", "Film.2160p")));
}

#[test]
fn only_an_equal_copy_replaces_a_choice() {
    let words = |list: &[&str]| list.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    let danish = |c: &mut Choice| c.candidate.facts.audio = vec!["da".into()];
    let tagged = |c: &mut Choice| c.candidate.facts.nordic = true;
    let measured = |c: &mut Choice, m: Measured| c.candidate.measured = Some(m);
    let nothing = |_: &mut Choice| {};
    type Change<'a> = &'a dyn Fn(&mut Choice);
    let cases: &[(&str, Change, Change, bool)] = &[
        ("the same", &nothing, &nothing, true),
        ("another episode", &nothing, &|c| c.target.episode = 5, false),
        ("another season", &nothing, &|c| c.target.season = 2, false),
        ("another title", &nothing, &|c| c.target.id = "tt1".into(), false),
        ("no Danish speech", &danish, &nothing, false),
        ("also Danish speech", &danish, &danish, true),
        (
            "measured without the promised speech",
            &danish,
            &|c| measured(c, Measured { audio: words(&["en"]), ..Default::default() }),
            false,
        ),
        ("fewer subtitles", &tagged, &nothing, false),
        ("reported subtitles", &tagged, &|c| c.candidate.release.subtitles = words(&["en", "da"]), true),
        ("a tag for reported subtitles", &|c| c.candidate.release.subtitles = words(&["da"]), &tagged, true),
        ("subtitles without Danish", &nothing, &|c| c.candidate.release.subtitles = words(&["en"]), false),
        ("heavier picture", &nothing, &|c| c.candidate.facts.resolution = Resolution::P2160, false),
        ("lighter picture", &nothing, &|c| c.candidate.facts.resolution = Resolution::P720, true),
        ("unknown picture", &nothing, &|c| c.candidate.facts.resolution = Resolution::Unknown, false),
        (
            "4K accepts all",
            &|c| c.candidate.facts.resolution = Resolution::P2160,
            &|c| c.candidate.facts.resolution = Resolution::Unknown,
            true,
        ),
        (
            "a cropped 1080p film is 1080p",
            &nothing,
            &|c| measured(c, Measured { width: 1920, height: 800, subtitles: words(&["da"]), ..Default::default() }),
            true,
        ),
        (
            "Dolby Vision only",
            &nothing,
            &|c| measured(c, Measured { width: 1920, dolby_vision: Some(5), subtitles: words(&["da"]), ..Default::default() }),
            false,
        ),
        (
            "Dolby Vision with HDR10",
            &nothing,
            &|c| measured(c, Measured { width: 1920, dolby_vision: Some(8), subtitles: words(&["da"]), ..Default::default() }),
            true,
        ),
        ("a cinema recording", &nothing, &|c| c.candidate.facts.cam = true, false),
        (
            "an empty measurement",
            &danish,
            &|c| {
                danish(c);
                measured(c, Measured::default())
            },
            true,
        ),
        (
            "the indexer lists another speech than the name",
            &danish,
            &|c| {
                danish(c);
                c.candidate.release.audio = words(&["en"])
            },
            false,
        ),
        ("3D", &nothing, &|c| c.candidate.facts.three_d = true, false),
        ("a German dub", &nothing, &|c| c.candidate.facts.audio = words(&["de"]), false),
        (
            "German and a track without a name",
            &nothing,
            &|c| {
                measured(
                    c,
                    Measured { width: 1920, audio: words(&["de"]), unnamed_audio: true, subtitles: words(&["da"]), ..Default::default() },
                )
            },
            true,
        ),
        (
            "reported Danish on a track without a name",
            &danish,
            &|c| {
                c.candidate.release.audio = words(&["da"]);
                measured(
                    c,
                    Measured { width: 1920, audio: words(&["en"]), unnamed_audio: true, subtitles: words(&["da"]), ..Default::default() },
                )
            },
            true,
        ),
        ("German and English", &nothing, &|c| c.candidate.facts.audio = words(&["de", "en"]), true),
        ("MULTi", &nothing, &|c| c.candidate.facts.audio = words(&["fr", "multi"]), true),
        (
            "the title's own language",
            &|c| c.title.original_language = Some("no".into()),
            &|c| c.candidate.facts.audio = words(&["nb"]),
            true,
        ),
        (
            "a file in English for a perhaps Danish one",
            &|c| c.candidate.facts.nordic_audio = true,
            &|c| measured(c, Measured { width: 1920, audio: words(&["en"]), subtitles: words(&["da"]), ..Default::default() }),
            false,
        ),
        ("the whole series", &nothing, &|c| c.candidate.facts.complete_series = true, false),
        ("one season", &nothing, &|c| c.candidate.facts.seasons = vec![1], true),
        (
            "prelims for the main card",
            &|c| c.candidate.release.name = "UFC.325.1080p-A".into(),
            &|c| c.candidate.release.name = "UFC.325.Prelims.1080p-B".into(),
            false,
        ),
        (
            "early prelims for prelims",
            &|c| c.candidate.release.name = "UFC.325.Prelims.1080p-A".into(),
            &|c| c.candidate.release.name = "UFC.325.Early.Prelims-B".into(),
            false,
        ),
        (
            "the same part",
            &|c| c.candidate.release.name = "UFC.325.Prelims.1080p-A".into(),
            &|c| c.candidate.release.name = "UFC 325 Prelims 720p-B".into(),
            true,
        ),
        ("a film called Prelims", &nothing, &|c| c.candidate.release.name = "The.Prelims.1999".into(), true),
    ];
    for (name, chosen, other, want) in cases {
        let (chosen, other) = (option("a", 1, chosen), option("b", 2, other));
        assert_eq!(rules::may_replace(&chosen, &other), *want, "{name}");
    }
    let one = option("a", 1, nothing);
    assert!(!rules::may_replace(&one, &one));
}

/// One slow local indexer, a catalog that knows the film, and AltMount's folder.
async fn world(uploads: &[(&str, u64)]) -> (MockServer, tempfile::TempDir, App) {
    let server = MockServer::start().await;
    let item = |(name, size): &(&str, u64)| {
        format!(r#"<item><title>{name}</title><guid>{name}</guid><newznab:attr name="size" value="{size}"/></item>"#)
    };
    let items: String = uploads.iter().map(item).collect();
    let feed = format!(r#"<rss xmlns:newznab="x"><channel>{items}</channel></rss>"#);
    let answer = ResponseTemplate::new(200).set_body_string(feed).set_delay(Duration::from_millis(700));
    Mock::given(any()).respond_with(answer).mount(&server).await;
    let folder = tempfile::tempdir().unwrap();
    let url = format!("{}/api", server.uri());
    let app = App::test(folder.path(), |c, _| {
        c.indexers.push(Indexer { name: "one".into(), kind: "newznab".into(), url, api_key: "key".into(), ..Default::default() });
    });
    let film = serde_json::json!({ "id": "tt0133093", "type": "movie", "name": "The Matrix", "releaseInfo": "1999" });
    let snapshot = serde_json::json!({ "catalogs": { "films": [film] } });
    std::fs::write(data::path(&app, Profile::Main), snapshot.to_string()).unwrap();
    (server, folder, app)
}

fn prepared(app: &App, name: &str) {
    let path = format!("/nuvio/{name}/film.mkv");
    let file = app.config.altmount.mount.join(&path[1..]);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, "video").unwrap();
    let candidate = upload("one", name);
    let row = (candidate.release.upload_key(), name, serde_json::to_string(&candidate).unwrap(), path);
    let sql = "INSERT INTO prepared(upload, title_id, name, candidate, path, prepared_at) VALUES(?1,'tt0133093',?2,?3,?4,1)";
    app.db.with(|c| c.execute(sql, row)).unwrap();
}

#[tokio::test]
async fn a_prepared_film_is_on_the_tv_before_the_slow_indexer_answers() {
    let (_server, _folder, app) = world(&[]).await;
    prepared(&app, "The.Matrix.1999.1080p-R");
    let adult = Viewer { base_url: "https://addon.test/token".into(), ..Default::default() };
    let started = std::time::Instant::now();
    let early = list(&app, &adult, &movie()).await;
    assert!(started.elapsed() < Duration::from_millis(650), "{:?}", started.elapsed());
    assert_eq!(early.len(), 1);
    let id = early[0].url.strip_prefix("https://addon.test/token/usenet/").unwrap();
    let chosen = choice(&app, id).unwrap();
    assert_eq!((chosen.title.name.as_str(), chosen.title.year, chosen.candidate.ready.is_some()), ("The Matrix", 1999, true));

    let choices = ranked(&app, &adult, &movie(), true).await.unwrap();
    assert_eq!(ids(&choices), [id], "the same address when the search is done");
    assert!(choices[0].candidate.ready.is_some());
    assert_eq!(list(&app, &adult, &movie()).await[0].url, early[0].url);
    // It died since: gone at once, though the search is kept.
    avoid(&app, &chosen.candidate.release.upload_key(), "", "", now() + 60);
    assert!(list(&app, &adult, &movie()).await.is_empty() && ranked(&app, &adult, &movie(), false).await.unwrap().is_empty());
}

#[tokio::test]
async fn the_search_adds_other_uploads_behind_the_prepared_one() {
    let (server, _folder, app) = world(&[
        ("The.Matrix.1999.1080p.BluRay.x264-R", 9 << 30),
        ("The.Matrix.1999.720p.BluRay.x264-S", 4 << 30),
        ("The.Matrix.Reloaded.2003.1080p.BluRay.x264-T", 9 << 30),
    ])
    .await;
    prepared(&app, "The.Matrix.1999.1080p.BluRay.x264-R");
    let adult = Viewer::default();
    let early = list(&app, &adult, &movie()).await;
    assert_eq!(early.len(), 1);
    let chosen = choice(&app, early[0].url.rsplit('/').next().unwrap()).unwrap();
    app.streams.searches.open(&movie()).unwrap().found().await.unwrap();
    let full = list(&app, &adult, &movie()).await;
    assert_eq!((full.len(), &full[0].url), (2, &early[0].url));
    // The person who got only the early card can still be helped on.
    let next: Vec<_> = alternatives(&app, &chosen).into_iter().map(|c| c.candidate.release.name).collect();
    assert_eq!(next, ["The.Matrix.1999.720p.BluRay.x264-S"]);
    let grabs = server.received_requests().await.unwrap().iter().filter(|r| r.url.query().is_some_and(|q| q.contains("t=get"))).count();
    assert_eq!(grabs, 0, "nothing is fetched when something is ready");
}

/// The folder hangs: every open list must not leave one more stuck thread.
#[tokio::test]
async fn a_hanging_mount_has_a_limited_number_of_threads() {
    let (_folder, app) = app(|_| {});
    prepared(&app, "The.Matrix.1999.1080p-R");
    assert_eq!(local_files(&app, &movie()).await.len(), 1);
    let (release, hang) = std::sync::mpsc::channel::<()>();
    let hang = Arc::new(std::sync::Mutex::new(hang));
    let (tell, mut stuck) = tokio::sync::mpsc::unbounded_channel();
    for _ in 0..16 {
        let (app, hang, tell) = (app.clone(), hang.clone(), tell.clone());
        tokio::spawn(async move {
            altmount::aside(&app, move |_| {
                tell.send(()).unwrap();
                let _ = hang.lock().unwrap().recv();
            })
            .await
        });
    }
    for _ in 0..16 {
        stuck.recv().await.unwrap();
    }
    assert!(local_files(&app, &movie()).await.is_empty(), "no thread is free");
    drop(release);
}

/// A title searched for before opens at once, also when no indexer answers.
#[tokio::test]
async fn the_last_answer_is_shown_while_the_search_runs() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |config, _| {
        let one = Indexer { name: "A".into(), kind: "newznab".into(), url: "http://127.0.0.1:9".into(), ..Default::default() };
        config.indexers = vec![one];
    });
    let title = Title { name: "Film".into(), year: 1999, original_language: Some("en".into()), ..Default::default() };
    search::tests::save(&app, &movie(), &title, &["Film.1999.1080p.WEB-DL-A", "Film.1999.2160p.WEB-DL-B", "Film.1999.1080p-Dead"]);
    avoid(&app, "A|Film.1999.1080p-Dead", "tt0133093", "Film.1999.1080p-Dead", now() + 60);
    let started = Instant::now();
    let prepare_from = ranked(&app, &viewer(Profile::Main, None), &movie(), true).await.unwrap();
    assert_eq!(prepare_from.len(), 2, "the night asks nobody again");
    let cards = list(&app, &viewer(Profile::Main, None), &movie()).await;
    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
    assert_eq!(cards.len(), 2, "{cards:?}");
    let id = cards[0].url.rsplit('/').next().unwrap();
    assert_eq!(choice(&app, id).unwrap().title.name, "Film");
}

/// An indexer that is too slow for the list: what the person saw first is made
/// ready when it has answered, and what a small indexer said is not lost.
#[tokio::test]
async fn a_slow_indexer_does_not_stop_the_first_card_from_being_prepared() {
    let feed = |name: &str| {
        let item = format!(r#"<item><title>{name}</title><guid>{name}</guid><newznab:attr name="size" value="9000000000"/></item>"#);
        ResponseTemplate::new(200).set_body_string(format!(r#"<rss xmlns:newznab="x"><channel>{item}</channel></rss>"#))
    };
    for (late, grabs) in [("The.Matrix.1999.720p.BluRay.x264-L", 1), ("The.Matrix.1999.2160p.BluRay.x265-L", 0)] {
        let (_unused, _folder, app) = world(&[]).await;
        let (fast, slow) = (MockServer::start().await, MockServer::start().await);
        Mock::given(any()).respond_with(feed("The.Matrix.1999.1080p.BluRay.x264-F")).mount(&fast).await;
        Mock::given(any()).respond_with(feed(late).set_delay(Duration::from_millis(5500))).mount(&slow).await;
        let mut config = (*app.config).clone();
        let one = |name: &str, server: &MockServer, searches_per_day| Indexer {
            name: name.into(),
            kind: "newznab".into(),
            url: format!("{}/api", server.uri()),
            api_key: "key".into(),
            searches_per_day,
            ..Default::default()
        };
        config.indexers = vec![one("small", &fast, 100), one("slow", &slow, 0)];
        app.use_config(config);
        let app = app.current();
        assert_eq!(list(&app, &Viewer::default(), &movie()).await.len(), 1);
        let fetched = || async {
            let sent = fast.received_requests().await.unwrap();
            sent.iter().filter(|r| r.url.query().is_some_and(|q| q.contains("t=get"))).count()
        };
        assert_eq!(fetched().await, 0, "not before every indexer has answered");
        for _ in 0..60 {
            if search::saved(&app, &movie()).is_some() && fetched().await == grabs {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(fetched().await, grabs, "{late}");
        assert_eq!(search::saved(&app, &movie()).unwrap().candidates.len(), 2, "the small indexer's upload is saved too");
    }
}
