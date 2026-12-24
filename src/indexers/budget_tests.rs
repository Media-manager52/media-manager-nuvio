use super::*;

fn app(folder: &std::path::Path, indexer: Indexer) -> (App, Indexer) {
    let app = App::test(folder, |c, _| c.indexers.push(indexer.clone()));
    (app, indexer)
}

fn indexer() -> Indexer {
    Indexer { name: "one".into(), kind: "newznab".into(), searches_per_day: 10, grabs_per_day: 4, ..Default::default() }
}

fn refused(result: Result<Permit>) -> String {
    let error = result.err().expect("refused");
    assert!(error.is::<Unavailable>());
    error.to_string()
}

#[test]
fn no_indexer_is_asked_faster_than_the_floor() {
    for (kind, ms, want) in [("newznab", 0, 3000), ("newznab", 500, 3000), ("newznab", 5000, 5000), ("oldboys", 0, 2000)] {
        assert_eq!(pause(kind, ms), Duration::from_millis(want), "{kind} {ms}");
    }
}

#[test]
fn stated_numbers_only_make_us_more_careful() {
    let at = 1_000_000;
    let says = |used, max| Some(Stated { at, used, max });
    // name, own limit, own count, sent since, stated, seconds later, used up?
    for (name, limit, used, since, stated, later, want) in [
        ("nothing stated", 100, 99, 0, None, 0, false),
        ("own limit", 100, 100, 0, None, 0, true),
        ("no limit known", 0, 5000, 0, None, 0, false),
        ("the indexer counted fewer", 100, 100, 0, says(Some(5), 1000), 0, true),
        ("the indexer counted more", 100, 40, 0, says(Some(100), 1000), 0, true),
        ("the indexer allows less", 100, 50, 0, says(Some(5), 50), 0, true),
        ("only a limit stated", 100, 60, 0, says(None, 50), 0, true),
        ("only a limit stated, none of our own", 0, 49, 0, says(None, 50), 0, false),
        ("what we sent since is added", 100, 10, 5, says(Some(95), 100), 600, true),
        ("room left after what we sent", 100, 10, 4, says(Some(95), 100), 600, false),
        ("used up is believed for an hour", 1000, 3, 0, says(Some(100), 100), HOUR - 1, true),
        ("then one request asks again", 1000, 3, 0, says(Some(100), 100), HOUR, false),
        ("not used up is believed all day", 100, 3, 40, says(Some(60), 100), DAY - 1, true),
        ("a day old says nothing", 1000, 200, 0, says(Some(90), 100), DAY, false),
    ] {
        assert_eq!(used_up(Use::Search, limit, used, since, stated, For::People, at + later), want, "{name}");
    }
}

#[test]
fn background_leaves_a_reserve_for_people() {
    for (use_, limit, used, want) in [
        (Use::Search, 1000, 599, false),
        (Use::Search, 1000, 600, true),
        (Use::Grab, 100, 74, false),
        (Use::Grab, 100, 75, true),
        (Use::Search, 0, 600, true),
        (Use::Grab, 0, 75, true),
        (Use::Grab, 1, 0, false),
    ] {
        assert_eq!(used_up(use_, limit, used, 0, None, For::Night, 0), want, "{use_:?} {used}/{limit}");
        assert!(!want || used_up(use_, limit, used, 0, None, For::Ahead, 0));
    }
    // A household needs no more searches because the indexer allows more.
    for (for_, limit, most) in [(For::Night, 5000, 4000), (For::Ahead, 5000, 3500), (For::Ahead, 100, 40), (For::Ahead, 1, 1)] {
        let full = |used| used_up(Use::Search, limit, used, 0, None, for_, 0);
        assert!(!full(most - 1) && full(most), "{for_:?} {limit}");
    }
}

#[tokio::test]
async fn searches_and_downloads_have_their_own_daily_limit() {
    let folder = tempfile::tempdir().unwrap();
    let (app, one) = app(folder.path(), indexer());
    app.db.with(|c| c.execute("INSERT INTO indexer_requests VALUES('one','grab',?1)", [now() - DAY])).unwrap();
    for _ in 0..3 {
        permit(&app, &one, Use::Grab, true).await.unwrap();
    }
    assert!(refused(permit(&app, &one, Use::Grab, true).await).contains("background"));
    permit(&app, &one, Use::Grab, false).await.unwrap();
    assert_eq!(refused(permit(&app, &one, Use::Grab, false).await), "one has no downloads left today");
    permit(&app, &one, Use::Search, false).await.unwrap();
    let usage = usage(&app);
    assert_eq!((usage[0].searches_today, usage[0].grabs_today, usage[0].cooling_down_until), (1, 4, None));
    // The row a day old is gone.
    assert_eq!(app.db.with(|c| c.query_row("SELECT count(*) FROM indexer_requests", [], |r| r.get::<_, i64>(0))).unwrap(), 5);
}

#[tokio::test]
async fn cool_downs_are_kept_and_never_shortened() {
    let folder = tempfile::tempdir().unwrap();
    let (app, one) = app(folder.path(), indexer());
    cool_down(&app, &one, 600);
    cool_down(&app, &one, 5);
    let until = saved(&app, &one).until;
    assert!((until - now() - 600).abs() <= 1);
    assert_eq!(usage(&app)[0].cooling_down_until, Some(until));
    refused(permit(&app, &one, Use::Search, false).await);
    assert_eq!(usage(&app)[0].searches_today, 0);

    let two = Indexer { name: "two".into(), ..indexer() };
    cool_down(&app, &two, u64::MAX);
    assert!(saved(&app, &two).until <= now() + DAY);

    let three = Indexer { name: "three".into(), ..indexer() };
    stop(&app, &three, Use::Grab, 60);
    refused(permit(&app, &three, Use::Grab, false).await);
    permit(&app, &three, Use::Search, false).await.unwrap();
}

#[test]
fn failures_in_a_row_wait_longer() {
    let folder = tempfile::tempdir().unwrap();
    let (app, one) = app(folder.path(), indexer());
    for want in [10, 20, 40, 80, 160, 320, 640, 1280, 1800, 1800] {
        change(&app, &one, |s| s.until = 0);
        back_off(&app, &one);
        assert!((saved(&app, &one).until - now() - want).abs() <= 1, "{want}");
    }
    answered(&app, &one);
    assert_eq!(saved(&app, &one).failures, 0);
}

#[test]
fn a_limit_alone_keeps_the_last_count() {
    let folder = tempfile::tempdir().unwrap();
    let (app, one) = app(folder.path(), indexer());
    let at = now();
    stated(&app, &one, None, Some(Stated { at, used: Some(29), max: 30 }));
    stated(&app, &one, None, Some(Stated { at: at + 5, used: None, max: 25 }));
    assert_eq!(saved(&app, &one).grabs, Some(Stated { at, used: Some(29), max: 25 }));
    assert_eq!(saved(&app, &one).searches, None);
}

#[tokio::test]
async fn one_request_at_a_time_with_a_pause_after_it() {
    let folder = tempfile::tempdir().unwrap();
    let (app, one) = app(folder.path(), Indexer { pause_ms: 80, ..indexer() });
    let first = permit(&app, &one, Use::Search, false).await.unwrap();
    let waiting = tokio::spawn({
        let (app, one) = (app.clone(), one.clone());
        async move {
            let _second = permit(&app, &one, Use::Search, false).await.unwrap();
            Instant::now()
        }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!waiting.is_finished());
    let ended = Instant::now();
    drop(first);
    assert!(waiting.await.unwrap() - ended >= Duration::from_millis(80));
}

#[tokio::test]
async fn a_person_goes_before_waiting_background_work() {
    let folder = tempfile::tempdir().unwrap();
    let (app, one) = app(folder.path(), Indexer { pause_ms: 150, ..indexer() });
    let running = permit(&app, &one, Use::Search, false).await.unwrap();
    let order = Arc::new(Mutex::new(Vec::new()));
    let ask = |background: bool| {
        let (app, one, order) = (app.clone(), one.clone(), order.clone());
        tokio::spawn(async move {
            let _permit = permit(&app, &one, Use::Search, background).await.unwrap();
            order.lock().unwrap().push(background);
        })
    };
    let mut asked = vec![ask(true), ask(true)];
    tokio::time::sleep(Duration::from_millis(20)).await;
    drop(running);
    tokio::time::sleep(Duration::from_millis(20)).await;
    asked.push(ask(false));
    for task in asked {
        task.await.unwrap();
    }
    assert_eq!(*order.lock().unwrap(), [false, true, true]);
}

#[test]
fn the_pause_also_counts_across_a_restart() {
    let folder = tempfile::tempdir().unwrap();
    let (app, one) = app(folder.path(), indexer());
    let wait = |ago: i64| {
        app.db.with(|c| c.execute("DELETE FROM indexer_requests", [])).unwrap();
        app.db.with(|c| c.execute("INSERT INTO indexer_requests VALUES('one','grab',?1)", [now() - ago])).unwrap();
        after_restart(&app, &one, Duration::from_secs(20)).unwrap().saturating_duration_since(Instant::now()).as_secs()
    };
    assert!((17..=20).contains(&wait(1)));
    assert_eq!(wait(60), 0);
}

#[test]
fn usage_names_the_indexer_as_the_settings_do() {
    let folder = tempfile::tempdir().unwrap();
    let (app, one) = app(folder.path(), Indexer { name: "NZB Finder (Æ)".into(), ..indexer() });
    cool_down(&app, &one, 60);
    let usage = usage(&app);
    assert_eq!(usage[0].indexer, "NZB Finder (Æ)");
    assert!((usage[0].cooling_down_until.unwrap() - chrono::Utc::now().timestamp() - 60).abs() <= 1);
}

#[test]
fn a_download_outlasts_the_slow_search_before_it() {
    // `newznab::fetch` gives a search 20 seconds.
    assert!(PERSON_WAIT > Duration::from_secs(20) + pause("newznab", 0));
}

#[test]
fn a_small_indexer_is_for_people_when_there_are_larger_ones() {
    let folder = tempfile::tempdir().unwrap();
    let named = |name: &str, searches_per_day| Indexer { name: name.into(), searches_per_day, ..indexer() };
    for (limits, want) in [(&[100, 5000][..], &[true, false][..]), (&[100, 200], &[false, false]), (&[0, 5000], &[false, false])] {
        let all: Vec<Indexer> = limits.iter().enumerate().map(|(n, limit)| named(&n.to_string(), *limit)).collect();
        let app = App::test(folder.path(), |c, _| c.indexers = all);
        assert_eq!(usage(&app).iter().map(|u| u.people_only).collect::<Vec<_>>(), want, "{limits:?}");
    }
    let (app, one) = app(folder.path(), named("one", 5000));
    stop(&app, &one, Use::Grab, 600);
    assert!(usage(&app)[0].no_searches_until.is_none() && usage(&app)[0].cooling_down_until.is_some(), "it can still be searched");
}
