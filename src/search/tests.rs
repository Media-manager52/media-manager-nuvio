use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use tokio::sync::Semaphore;

use super::{
    merge::{Avoid, full_disc, is_sport, merge},
    *,
};
use crate::model::{NameFacts, Resolution};

const FAST: Limits = Limits {
    enough: Duration::from_millis(60),
    oldboys: Duration::from_millis(120),
    no_danish: Duration::from_millis(240),
    indexer: Duration::from_secs(5),
    keep: Duration::from_secs(60),
    keep_failure: Duration::from_secs(60),
    keep_season: Duration::from_secs(60),
};

fn indexers(names: &[&str]) -> Vec<Indexer> {
    let kind = |n: &str| if n == "oldboys" { "oldboys" } else { "newznab" };
    names.iter().map(|n| Indexer { name: n.to_string(), kind: kind(n).into(), ..Default::default() }).collect()
}

fn release(indexer: &str, guid: &str, name: &str) -> Release {
    Release { indexer: indexer.into(), guid: guid.into(), name: name.into(), size: 1000, ..Default::default() }
}

fn movie() -> Target {
    Target { kind: Kind::Movie, id: "tt1".into(), season: 0, episode: 0 }
}

fn episode(episode: u16) -> Target {
    Target { kind: Kind::Series, id: "tt2".into(), season: 1, episode }
}

/// `Film…` is the film; `E2…` holds episode 2 and `Pack…` them all.
fn read(target: Target) -> impl Fn(&Release) -> Option<Upload> + Clone + Send + 'static {
    move |r| {
        let wanted = match target.kind {
            Kind::Movie => r.name.starts_with("Film"),
            Kind::Series => r.name.starts_with("Pack") || r.name.starts_with(&format!("E{}.", target.episode)),
        };
        let audio = if r.name.contains("DANiSH") { vec!["da".into()] } else { vec![] };
        wanted.then(|| Upload { release: r.clone(), facts: NameFacts { audio, ..Default::default() }, key: r.name.to_lowercase() })
    }
}

type Asking = futures::future::BoxFuture<'static, Result<(Vec<Release>, bool)>>;

/// `ask` gives everything the indexer has.
fn search<F: Future<Output = Result<Vec<Release>>> + Send + 'static>(
    target: Target,
    background: bool,
    ask: impl Fn(Indexer) -> F + Clone + Send + 'static,
) -> Search<impl Fn(Indexer) -> Asking + Clone + Send + 'static, impl Fn(&Release) -> Option<Upload> + Clone + Send + 'static> {
    let ask = move |i: Indexer| -> Asking {
        let answer = ask(i);
        Box::pin(async move { Ok((answer.await?, true)) })
    };
    Search { read: read(target.clone()), target, background, ask }
}

fn names(uploads: &[Upload]) -> Vec<&str> {
    uploads.iter().map(|u| u.release.name.as_str()).collect()
}

#[tokio::test]
async fn one_search_is_shared_and_survives_who_started_it() {
    let (state, asked, gate) = (Arc::new(State::default()), Arc::new(AtomicUsize::new(0)), Arc::new(Semaphore::new(0)));
    let ask = {
        let (asked, gate) = (asked.clone(), gate.clone());
        move |i: Indexer| {
            let (asked, gate) = (asked.clone(), gate.clone());
            async move {
                asked.fetch_add(1, SeqCst);
                let _ = gate.acquire().await?;
                Ok(vec![release(&i.name, "1", "Film.DANiSH"), release(&i.name, "2", "Other"), release(&i.name, "1", "Film.DANiSH")])
            }
        }
    };
    let person = || {
        let (state, ask) = (state.clone(), ask.clone());
        tokio::spawn(async move { gather(&state, &indexers(&["a", "b"]), search(movie(), false, ask), &LIMITS, |_| true).await })
    };
    let first = person();
    while asked.load(SeqCst) < 2 {
        tokio::task::yield_now().await;
    }
    let others = [person(), person()];
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    gate.add_permits(10);
    for other in others {
        let (uploads, complete) = other.await.unwrap().unwrap();
        assert_eq!((names(&uploads), complete), (vec!["Film.DANiSH"; 2], true));
    }
    // And the answer is kept.
    person().await.unwrap().unwrap();
    assert_eq!(asked.load(SeqCst), 2);
}

/// Indexer `slow` waits for the gate; the others answer at once.
async fn waited(fast: &'static str, slow: &'static str) -> (Duration, Vec<String>, bool, Arc<Semaphore>, State) {
    let (state, gate) = (State::default(), Arc::new(Semaphore::new(0)));
    let open = gate.clone();
    let ask = move |i: Indexer| {
        let gate = gate.clone();
        async move {
            if i.name == slow {
                let _ = gate.acquire().await?;
            }
            Ok(vec![release(&i.name, "1", if i.name == slow { "Film.Late" } else { fast })])
        }
    };
    let started = Instant::now();
    let (uploads, complete) = gather(&state, &indexers(&["a", slow]), search(movie(), false, ask), &FAST, |_| true).await.unwrap();
    (started.elapsed(), uploads.into_iter().map(|u| u.release.name).collect(), complete, open, state)
}

#[tokio::test]
async fn waits_longer_for_oldboys_and_without_danish() {
    for (fast, slow, least) in [
        ("Film.DANiSH", "b", FAST.enough),
        ("Film.DANiSH", "oldboys", FAST.oldboys),
        ("Film.English", "b", FAST.no_danish),
        ("Film.English", "oldboys", FAST.oldboys),
    ] {
        let (time, found, complete, ..) = waited(fast, slow).await;
        assert!(time >= least, "{fast} {slow}: {time:?}");
        assert!(slow != "oldboys" || time < FAST.no_danish, "{fast} {slow}: {time:?}");
        assert_eq!((found, complete), (vec![fast.to_string()], false));
    }
}

#[tokio::test]
async fn a_late_answer_is_used_next_time_and_not_waited_for_twice() {
    let (_, _, _, gate, state) = waited("Film.English", "b").await;
    let never = |_: Indexer| async { panic!("asked again") };
    let both = indexers(&["a", "b"]);
    let again = || gather(&state, &both, search(movie(), false, never), &FAST, |_| true);
    let started = Instant::now();
    let (uploads, complete) = again().await.unwrap();
    assert_eq!((names(&uploads), complete), (vec!["Film.English"], false));
    assert!(started.elapsed() < FAST.no_danish);

    gate.add_permits(1);
    let mut late = lock(&state.0).queries[&("b".to_string(), movie())].answer.clone();
    late.wait_for(Option::is_some).await.unwrap();
    let (uploads, complete) = again().await.unwrap();
    assert_eq!((names(&uploads), complete), (vec!["Film.English", "Film.Late"], true));
}

#[tokio::test]
async fn pages_that_come_later_are_in_the_next_list() {
    let (state, asked) = (State::default(), Arc::new(AtomicUsize::new(0)));
    for (requests, want, all) in [(1, vec!["Film.1"], false), (2, vec!["Film.1", "Film.2"], true), (2, vec!["Film.1", "Film.2"], true)] {
        let counter = asked.clone();
        let ask = move |_: Indexer| {
            let first = counter.fetch_add(1, SeqCst) == 0;
            let mut pages = vec![release("oldboys", "1", "Film.1"), release("oldboys", "2", "Film.2")];
            pages.truncate(if first { 1 } else { 2 });
            async move { Ok((pages, !first)) }
        };
        let search = Search { target: movie(), background: false, ask, read: read(movie()) };
        let (uploads, complete) = gather(&state, &indexers(&["oldboys"]), search, &FAST, |_| true).await.unwrap();
        assert_eq!((names(&uploads), complete, asked.load(SeqCst)), (want, all, requests));
    }
}

#[tokio::test]
async fn failures() {
    static FORGETS: Limits = Limits { keep: Duration::ZERO, keep_failure: Duration::ZERO, ..FAST };
    for (working, limits, asked_twice, want) in [
        // One failed: a shorter list, and the broken indexer gets a pause.
        (true, &FAST, 2, Ok(false)),
        (true, &FORGETS, 4, Ok(false)),
        // All failed: an error, and trying again asks again.
        (false, &FAST, 4, Err(())),
    ] {
        let (state, asked) = (State::default(), Arc::new(AtomicUsize::new(0)));
        for _ in 0..2 {
            let asked = asked.clone();
            let ask = move |i: Indexer| {
                asked.fetch_add(1, SeqCst);
                async move {
                    match i.name.as_str() {
                        "a" if working => Ok(vec![release("a", "1", "Film.DANiSH")]),
                        "a" => bail!("down"),
                        _ => panic!("a bug in one indexer"),
                    }
                }
            };
            let got = gather(&state, &indexers(&["a", "b"]), search(movie(), false, ask), limits, |_| true).await;
            assert_eq!(got.map(|(_, complete)| complete).map_err(|_| ()), want);
        }
        assert_eq!(asked.load(SeqCst), asked_twice, "working {working}");
    }
}

#[tokio::test]
async fn a_season_answer_serves_the_next_episodes() {
    let (state, asked) = (State::default(), Arc::new(AtomicUsize::new(0)));
    for (number, requests, want) in
        [(1, 1, vec!["E1.x"]), (2, 1, vec!["E2.x"]), (3, 2, vec!["E3.new"]), (3, 2, vec!["E3.new"]), (2, 2, vec!["E2.x"])]
    {
        let counter = asked.clone();
        let ask = move |_: Indexer| {
            let first = counter.fetch_add(1, SeqCst) == 0;
            async move {
                let locked = Release { password: true, ..release("a", "3", "E3.locked") };
                Ok(if first {
                    vec![release("a", "1", "E1.x"), release("a", "2", "E2.x"), locked]
                } else {
                    vec![release("a", "4", "E3.new"), release("a", "2", "E2.x")]
                })
            }
        };
        let (uploads, _) = gather(&state, &indexers(&["a"]), search(episode(number), false, ask), &FAST, |_| true).await.unwrap();
        assert_eq!((names(&uploads), asked.load(SeqCst)), (want, requests), "episode {number}");
    }
    assert_eq!(lock(&state.0).seasons.values().next().unwrap().releases.len(), 4);
}

#[tokio::test]
async fn a_person_never_waits_for_a_background_search() {
    let state = Arc::new(State::default());
    let (busy, entered) = (state.clone(), Arc::new(Semaphore::new(0)));
    let inside = entered.clone();
    let background = tokio::spawn(async move {
        let ask = move |_: Indexer| {
            inside.add_permits(1);
            std::future::pending::<Result<Vec<Release>>>()
        };
        gather(&busy, &indexers(&["a"]), search(movie(), true, ask), &LIMITS, |_| true).await
    });
    let _ = entered.acquire().await.unwrap();
    let ask = |_: Indexer| async { Ok(vec![release("a", "1", "Film.DANiSH")]) };
    let (uploads, complete) = gather(&state, &indexers(&["a"]), search(movie(), false, ask), &LIMITS, |_| true).await.unwrap();
    assert_eq!((uploads.len(), complete), (1, true));
    // A background search uses what the person found.
    let never = |_: Indexer| async { panic!("asked again") };
    gather(&state, &indexers(&["a"]), search(movie(), true, never), &LIMITS, |_| true).await.unwrap();
    background.abort();
}

#[tokio::test]
async fn unusable_danish_does_not_end_the_wait() {
    let state = State::default();
    let ask = |i: Indexer| async move {
        if i.name == "b" {
            std::future::pending::<()>().await;
        }
        Ok(vec![release(&i.name, "1", "Film.DANiSH")])
    };
    let started = Instant::now();
    let (uploads, _) = gather(&state, &indexers(&["a", "b"]), search(movie(), false, ask), &FAST, |_| false).await.unwrap();
    assert!(uploads.is_empty() && started.elapsed() >= FAST.no_danish);
}

#[test]
fn memory_stays_bounded() {
    let mut memory = Memory::default();
    let (_send, answer) = watch::channel(Some(Answer { at: Instant::now(), uploads: Some(Default::default()), whole: true }));
    for n in 0..MOST_QUERIES + 5 {
        memory.make_room(&FAST);
        let query = Query { started: Instant::now(), background: false, answer: answer.clone() };
        memory.queries.insert((n.to_string(), movie()), query);
        memory.add_to_season((n.to_string(), "tt2".into(), 1), &[release("a", "1", "E1.x")]);
    }
    assert_eq!((memory.queries.len(), memory.seasons.len()), (MOST_QUERIES, MOST_SEASONS));
    assert!(!memory.queries.contains_key(&("0".to_string(), movie())));
}

fn upload(indexer: &str, key: &str, change: impl FnOnce(&mut Upload)) -> Upload {
    let mut upload = Upload { release: release(indexer, key, key), key: key.into(), ..Default::default() };
    change(&mut upload);
    upload
}

#[test]
fn copies_become_one_choice_from_the_best_source() {
    let danish = |u: &mut Upload| (u.release.subtitles, u.release.size) = (vec!["da".into(), "sv".into()], 1010);
    let english = |u: &mut Upload| (u.release.subtitles, u.release.audio) = (vec!["en".into(), "da".into()], vec!["en".into()]);
    let copies = || {
        vec![
            upload("a", "film", |u| u.release.size = 900),
            upload("b", "film", danish),
            upload("c", "film", english),
            upload("c", "film", |u| u.release.guid = "twice".into()),
            upload("a", "other", |u| u.facts.resolution = Resolution::P2160),
        ]
    };
    let merged = merge(copies(), |_| false);
    assert_eq!(merged.len(), 2);
    let film = &merged[0];
    assert_eq!((film.release.indexer.as_str(), film.sources), ("c", 3));
    assert_eq!((film.release.subtitles.join(" "), film.release.audio.join(" ")), ("en da sv".into(), "en".into()));
    assert_eq!(uuid::Uuid::parse_str(&film.id).unwrap().get_version_num(), 4);
    assert_ne!(film.id, merge(copies(), |_| false)[0].id);
    assert_eq!(merge(copies(), |i| i == "c")[0].release.indexer, "b");
    // Nothing to compare: never the same upload.
    let nameless = |guid: &str| upload("a", "", |u| u.release.guid = guid.into());
    assert_eq!(merge(vec![nameless("1"), nameless("2")], |_| false).len(), 2);
}

#[test]
fn a_very_long_list_keeps_danish_and_sharp() {
    let mut many: Vec<Upload> = (0..MOST + 50).map(|n| upload("a", &format!("{n:04}"), |_| {})).collect();
    many.push(upload("a", "x-sharp", |u| u.facts.resolution = Resolution::P2160));
    many.push(upload("a", "y-nordic", |u| u.facts.nordic_audio = true));
    many.push(upload("a", "z-danish", |u| u.release.audio = vec!["da".into()]));
    let merged = merge(many, |_| false);
    assert_eq!(merged.len(), MOST);
    assert_eq!(merged[..3].iter().map(|c| c.release.name.as_str()).collect::<Vec<_>>(), ["z-danish", "y-nordic", "x-sharp"]);
}

#[test]
fn avoided_uploads() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let later = crate::db::now() + 1000;
    app.db
        .with(|c| {
            for (upload, title, name, until) in [
                ("a|dead", "", "dead", later),
                ("a|over", "", "over", 5),
                ("a|here", "tt1", "here", later),
                ("a|here2", "tmdb:9", "here2", later),
                ("a|elsewhere", "tt7", "elsewhere", later),
                ("ban", "", "BANNED", later),
                ("nameless", "", "", later),
            ] {
                c.execute("INSERT INTO avoid VALUES(?1,?2,?3,'test',?4)", (upload, title, name, until))?;
            }
            Ok(())
        })
        .unwrap();
    let title = Title { tmdb: Some(9), ..Default::default() };
    let avoid = Avoid::read(&app, &movie(), &title, str::to_lowercase).unwrap();
    for (indexer, key, covered) in [
        ("a", "dead", true),
        ("b", "dead", false),
        ("a", "over", false),
        ("a", "here", true),
        ("a", "here2", true),
        ("a", "elsewhere", false),
        ("b", "banned", true),
        ("b", "", false),
    ] {
        assert_eq!(avoid.covers(&upload(indexer, key, |_| {})), covered, "{indexer} {key}");
    }
}

#[test]
fn full_discs() {
    let discs = "1080p.Blu-ray.AVC.DTS-HD.MA.5.1-GRP|1080p.Blu-ray.DTS-HD.MA.2.0|1080p USA Blu-ray VC-1 DTS-HD MA 5.1|\
        1080p.BluRay.AVC.LPCM.1.0-GRP|2160p.UHD.Blu-ray.DV.HDR.HEVC.TrueHD.Atmos.7.1|2160p.UHD.BluRay.HEVC.TrueHD-GRP|\
        NORDiC.COMPLETE.BLURAY-GRP|COMPLETE.UHD.BLURAY-GRP|1080p.BluRay.MVC.DTS-HDMA-GRP|German.DL.1080p.Untouched.BluRay-GRP|\
        NTSC.DVD5.DD2.0|WIDESCREEN.NTSC.USA.DVD9-GRP|PAL.DVDR-GRP|BDMV-GRP|BD50-GRP|VIDEO_TS|ISO";
    let files = "1080p.BluRay.x264-GRP|1080p.BluRay.H.264.DTS-HD.MA.5.1-GRP|1080p.BluRay.REMUX.AVC.DTS-HD.MA.5.1-GRP|\
        1080p.Blu-ray.RemuxAVC.DTS-HD.MA-GRP|1080p.Blu-ray.x265.10bit-GRP|NORDiC.1080p.HDR.BluRay.HEVC.TrueHD.7.1-GRP|\
        1080p.BluRay.HDR10.HEVC.10bit.DTS-HD.MA-GRP|German.DL.1080p.BluRay.VC1-GRP|1080p.Bluray.Half-SBS.DTSHD-MA.5.1-GRP|\
        DANiSH.720p.DVDr.H.264.DD2.0-GRP|DVDRip.XviD-GRP|1080p.BDRip.x264-GRP|1080p.WEB-DL.AVC.DDP5.1-GRP|\
        2160p.UHD.BluRay.x265.HDR-GRP|Isolation.2005.1080p.BluRay.x264-GRP|1080p.AMZN.WEB-DL.DDP5.1.H.264-GRP";
    for (list, want) in [(discs, true), (files, false)] {
        for name in list.split('|') {
            assert_eq!(full_disc(&format!("Some.Movie.2001.{name}")), want, "{name}");
        }
    }
}

#[test]
fn sport() {
    for (id, name, want) in [
        ("ufc:2026-11-21", "", true),
        ("boxing:2026-11-21:x", "Fury vs. Usyk", true),
        ("tt1", "WWE Monday Night RAW", true),
        ("tt1", "UFC 300: Pereira vs. Hill", true),
        ("tt1", "WrestleMania 42", true),
        ("tt1", "Rohan", false),
        ("tt1", "The Wrestler", false),
    ] {
        let target = Target { id: id.into(), ..movie() };
        assert_eq!(is_sport(&target, &Title { name: name.into(), ..Default::default() }), want, "{id} {name}");
    }
}
