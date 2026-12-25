use std::cell::Cell;

use serde_json::json;

use super::*;
use crate::catalog::settings::{Library, Row};

fn day(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

fn series(id: &str, language: &str, genres: &[&str]) -> Item {
    Item {
        id: id.into(),
        r#type: "series".into(),
        name: format!("Serie {id}"),
        language: language.into(),
        genres: genres.iter().map(|g| g.to_string()).collect(),
        ..Default::default()
    }
}

fn episode(season: u16, episode: u16, name: &str, air: &str) -> Episode {
    Episode { season, episode, name: name.into(), air_date: day(air), overview: String::new() }
}

#[test]
fn danish_day_labels() {
    for (air, want) in [
        ("2026-11-30", "I dag"),
        ("2026-12-01", "I morgen"),
        ("2026-11-29", "I går"),
        ("2026-12-06", "Søn. 6. dec."),
        ("2027-01-04", "Man. 4. jan. 2027"),
    ] {
        assert_eq!(day_label(day(air), day("2026-11-30")), want);
    }
}

#[test]
fn the_day_changes_at_danish_midnight() {
    for (now, want) in
        [("2026-12-23T22:59:00Z", "2026-12-23"), ("2026-12-23T23:00:00Z", "2026-12-24"), ("2026-07-01T22:00:00Z", "2026-07-02")]
    {
        assert_eq!(today(now.parse().unwrap()), day(want));
    }
}

#[test]
fn an_american_date_is_the_day_after_in_denmark() {
    let show = Show { next: Some(episode(1, 1, "", "2026-12-01")), ..Default::default() };
    let first = day("2026-12-01");
    for (language, today, new, upcoming, out) in [
        ("da", first, true, false, true),
        ("en", first, false, true, false),
        ("", first, false, true, false),
        ("en", first.succ_opt().unwrap(), true, false, true),
        ("da", first.succ_opt().unwrap(), true, false, false),
    ] {
        let item = series("tt1", language, &[]);
        assert_eq!(show.latest(&item, today).is_some(), new, "{language} {today}");
        assert_eq!(show.upcoming(&item, today).is_some(), upcoming, "{language} {today}");
        assert_eq!(show.out_today(&item, today).is_some(), out, "{language} {today}");
    }
}

/// 21:00 in New York on 1 December is the night to 2 December here.
#[test]
fn an_american_evening_gets_the_danish_day() {
    let item = series("tt1", "en", &[]);
    // From its date on TMDB calls it the last episode.
    for (last, next) in
        [(None, Some(episode(1, 5, "", "2026-12-01"))), (Some(episode(1, 5, "", "2026-12-01")), Some(episode(1, 6, "", "2026-12-08")))]
    {
        let saved = Shows::from([("tt1".into(), Show { last, next, ..Default::default() })]);
        let line = |mode, today: &str| {
            cards(&[&item], &saved, mode, 30, day(today), |_, _| false).pop().map(|card| card.release_info).unwrap_or_default()
        };
        assert_eq!((&*line(Mode::New, "2026-12-01"), &*line(Mode::Upcoming, "2026-12-01")), ("", "I morgen · S1 E5"));
        assert_eq!(line(Mode::New, "2026-12-02"), "I dag · S1 E5");
        assert_eq!(line(Mode::New, "2026-12-03"), "I går · S1 E5");
    }
}

#[test]
fn rows_show_new_newest_first_and_upcoming_soonest_first() {
    let today = day("2026-11-30");
    let mut borgen = series("tt1", "da", &[]);
    borgen.description = "Om magt.".into();
    let (matador, other, gone) = (series("tt2", "da", &[]), series("tt3", "en", &[]), series("tt4", "da", &[]));
    let mut last = episode(4, 4, "Afsnit 4", "2026-11-28");
    last.overview = "Birgitte rejser.".into();
    let saved = Shows::from([
        (
            "tt1".into(),
            Show {
                backdrop: "https://b".into(),
                last: Some(last),
                next: Some(episode(4, 5, "Finalen", "2026-12-03")),
                ..Default::default()
            },
        ),
        ("tt2".into(), Show { last: Some(episode(1, 24, "Slut", "2026-10-01")), ..Default::default() }),
        (
            "tt3".into(),
            Show { last: Some(episode(2, 1, "", "2026-11-29")), next: Some(episode(2, 2, "TBA", "2026-12-01")), ..Default::default() },
        ),
    ]);
    let shows = [&borgen, &matador, &other, &gone];
    let row = |mode, days, today| cards(&shows, &saved, mode, days, today, |_, _| false);
    let lines = |items: &[Item]| items.iter().map(|i| format!("{} {}", i.id, i.release_info)).collect::<Vec<_>>();

    let new = row(Mode::New, 30, today);
    assert_eq!(lines(&new), ["tt3 I dag · S2 E1", "tt1 Lør. 28. nov. · S4 E4"]);
    // A title that only repeats the number is left out.
    assert_eq!(new[1].description, "Nyt afsnit: S4 E4 · Lør. 28. nov.\n\nBirgitte rejser.");
    assert_eq!((&*new[1].background, &*new[1].poster), ("https://b", "https://images.metahub.space/poster/medium/tt1/img"));
    let upcoming = row(Mode::Upcoming, 365, today);
    assert_eq!(lines(&upcoming), ["tt3 Ons. 2. dec. · S2 E2", "tt1 Tor. 3. dec. · S4 E5"]);
    assert_eq!(upcoming[0].description, "Næste afsnit: S2 E2 · Ons. 2. dec.");
    assert_eq!(upcoming[1].description, "Næste afsnit: S4 E5 «Finalen» · Tor. 3. dec.\n\nOm magt.");
    assert_eq!(lines(&row(Mode::Upcoming, 2, today)), ["tt3 Ons. 2. dec. · S2 E2"]);
    // The announced episode moves to the other row without asking TMDB again.
    let later = day("2026-12-04");
    assert_eq!(lines(&row(Mode::New, 30, later)), ["tt1 I går · S4 E5", "tt3 Ons. 2. dec. · S2 E2"]);
    // This week's episodes of a series somebody follows come first.
    let followed = |today: &str| lines(&cards(&shows, &saved, Mode::New, 30, day(today), |id, _| id == "tt3")).remove(0);
    assert_eq!(followed("2026-12-04"), "tt3 Ons. 2. dec. · S2 E2");
    assert_eq!(followed("2026-12-15"), "tt1 Tor. 3. dec. · S4 E5");
    assert_eq!(lines(&row(Mode::Upcoming, 365, later)), [""; 0]);
}

#[test]
fn daily_shows_and_the_wrong_age_stay_out() {
    for (genres, language, adults, children) in [
        (&["Talk"][..], "", true, true),
        (&["News"], "da", true, true),
        (&["Animation", "Kids"], "", true, false),
        (&["Animation", "Comedy", "Family"], "", true, false),
        (&["Animation", "Comedy"], "", false, false),
        (&["Reality"], "en", true, false),
        (&["Reality"], "da", false, false),
        (&["Reality"], "", false, false),
    ] {
        let item = series("tt1", language, genres);
        assert_eq!((crowds_out(&item, false), crowds_out(&item, true)), (adults, children), "{genres:?} {language}");
    }
}

#[test]
fn shows_come_from_the_libraries_with_an_episode_row() {
    let library = |id: &str, kind: &str, teen, episodes: bool| Library {
        id: id.into(),
        r#type: kind.into(),
        teen,
        rows: vec![
            Row { id: format!("{id}-all"), ..Default::default() },
            Row { id: format!("{id}-off"), enabled: false, ..Default::default() },
            Row { id: format!("{id}-new"), episodes: if episodes { "new".into() } else { String::new() }, ..Default::default() },
        ],
        ..Default::default()
    };
    let settings = Settings {
        libraries: vec![
            library("dk", "series", false, true),
            library("en", "series", false, false),
            library("film", "movie", false, true),
            library("unge", "series", true, true),
        ],
        episodes_exclude: vec!["tt0414777".into()],
        ..Default::default()
    };
    let items = |ids: &[&str]| ids.iter().map(|id| series(id, "da", &[])).collect::<Vec<_>>();
    let snapshot = data::Snapshot {
        catalogs: HashMap::from([
            ("dk-all".into(), items(&["tt1", "tt2", "tt0414777", "tt1"])),
            ("dk-off".into(), items(&["tt5"])),
            ("en-all".into(), items(&["tt3"])),
            ("film-all".into(), items(&["tt4"])),
            ("unge-all".into(), items(&["tt6", "tt2"])),
        ]),
        ..Default::default()
    };
    for (profile, library, want) in [
        (Profile::Teen, None, "tt1 tt2 tt6"),
        (Profile::Kids, None, "tt1 tt2"),
        (Profile::Teen, Some("unge"), "tt6 tt2"),
        (Profile::Kids, Some("unge"), ""),
    ] {
        let got: Vec<&str> = shows(&settings, &snapshot, profile, library).iter().map(|i| i.id.as_str()).collect();
        assert_eq!(got.join(" "), want, "{profile:?} {library:?}");
    }
}

#[test]
fn running_shows_are_asked_within_hours_and_ended_ones_weekly() {
    let now: DateTime<Utc> = "2026-12-02T16:00:00Z".parse().unwrap();
    let show = |running, next: Option<&str>, last: Option<&str>, failed| Show {
        running,
        failed,
        next: next.map(|d| episode(1, 2, "", d)),
        last: last.map(|d| episode(1, 1, "", d)),
        ..Default::default()
    };
    for (show, minutes, want) in [
        (show(true, None, None, false), 240, true),
        (show(true, None, None, false), 30, false),
        (show(true, Some("2026-12-02"), None, false), 90, true),
        (show(false, None, Some("2026-11-20"), false), 240, true),
        (show(false, None, None, false), 48 * 60, false),
        (show(false, None, None, false), 7 * 24 * 60, true),
        (show(false, None, None, true), 60, true),
        (show(false, None, None, true), 59, false),
    ] {
        let show = Show { checked_at: now.timestamp() - minutes * 60, ..show };
        assert_eq!(show.due(now), want, "{minutes} {show:?}");
    }
    assert!(Show::default().due(now));
}

#[test]
fn reads_tmdbs_answer() {
    let now = "2026-12-01T12:00:00Z".parse::<DateTime<Utc>>().unwrap().timestamp();
    let read = |last, next| {
        read_show(
            &json!({"status": "Returning Series", "backdrop_path": "/b.jpg", "last_episode_to_air": last, "next_episode_to_air": next}),
            11,
            now,
        )
    };
    let one = |s, e, air: &str| json!({"season_number": s, "episode_number": e, "name": " Premiere ", "air_date": air});
    let show = read(one(1, 10, "2026-11-24"), one(2, 1, "2026-12-08"));
    assert_eq!((show.tmdb_id, show.running, &*show.backdrop), (11, true, "https://image.tmdb.org/t/p/w1280/b.jpg"));
    assert_eq!((show.last, show.next), (Some(episode(1, 10, "Premiere", "2026-11-24")), Some(episode(2, 1, "Premiere", "2026-12-08"))));
    let missing = json!({"season_number": 2, "air_date": "2026-12-08"});
    for not_announced in [one(0, 1, "2026-12-01"), one(2, 0, "2026-12-08"), one(2, 1, ""), missing, Value::Null] {
        assert_eq!(read(Value::Null, not_announced.clone()).next, None, "{not_announced}");
    }
    assert_eq!(read(one(1, 10, "2026-06-01"), Value::Null).last, None, "too old to keep");
    assert_eq!(read_show(&Value::Null, 11, now), Show { tmdb_id: 11, ..Default::default() });
}

#[tokio::test]
async fn refresh_asks_only_what_is_due_and_keeps_what_it_knew() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let now: DateTime<Utc> = "2026-11-30T09:00:00Z".parse().unwrap();
    let known = Show { tmdb_id: 11, next: Some(episode(4, 5, "Finalen", "2026-12-01")), ..Default::default() };
    let listed = [series("tt1", "da", &[]), series("tt2", "da", &[])];
    let asked = Cell::new(0);
    let answer = |item: Item, _| {
        asked.set(asked.get() + 1);
        let show = known.clone();
        async move { if item.id == "tt1" { Ok(show) } else { Ok(Show::default()) } }
    };
    assert_eq!(refresh_with(&app, &listed, now, Duration::ZERO, answer).await.unwrap(), (2, 0));
    let hour = now + chrono::Duration::hours(1);
    assert_eq!(refresh_with(&app, &listed, hour, Duration::ZERO, answer).await.unwrap(), (0, 0));
    assert_eq!(asked.get(), 2);
    // A day later only the running show is due, and a failure forgets nothing.
    let fails = |_, tmdb_id| async move {
        assert_eq!(tmdb_id, 11);
        bail!("TMDB is unreachable")
    };
    let day = now + chrono::Duration::days(1);
    assert_eq!(refresh_with(&app, &listed, day, Duration::ZERO, fails).await.unwrap(), (1, 1));
    let show = &saved(&app)["tt1"];
    assert_eq!((show.next.as_ref(), show.failed, show.checked_at), (known.next.as_ref(), true, day.timestamp()));
}

#[tokio::test]
async fn refresh_stops_when_tmdb_is_down() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let listed: Vec<Item> = (1..8).map(|n| series(&format!("tt{n}"), "", &[])).collect();
    let now = "2026-11-30T09:00:00Z".parse().unwrap();
    let error = refresh_with(&app, &listed, now, Duration::ZERO, |_, _| async { bail!("HTTP 500") }).await.unwrap_err();
    assert_eq!(error.to_string(), "stopped after 5 failures in a row: HTTP 500");
    assert_eq!(saved(&app).len(), 5);
}

#[tokio::test]
async fn the_loop_can_run_in_the_background() {
    fn can_spawn<T: Send>(_: T) {}
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    // Without a TMDB key there is nothing to ask.
    assert_eq!(refresh(&app).await.unwrap(), (0, 0));
    can_spawn(refresh_forever(app));
}

#[tokio::test]
async fn asks_tmdb_and_knows_a_missing_show_from_a_failure() {
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::path, matchers::query_param};
    let server = MockServer::start().await;
    let answer = |body: Value| ResponseTemplate::new(200).set_body_json(body);
    Mock::given(path("/find/tt0000001")).respond_with(answer(json!({"tv_results": [{"id": 11}]}))).mount(&server).await;
    Mock::given(path("/find/tt0000003")).respond_with(answer(json!({"tv_results": []}))).mount(&server).await;
    let borgen = json!({"status": "Ended", "next_episode_to_air": {"season_number": 4, "episode_number": 5, "air_date": "2026-12-01"}});
    Mock::given(path("/tv/11")).and(query_param("language", "da-DK")).respond_with(answer(borgen)).mount(&server).await;
    Mock::given(path("/tv/22")).respond_with(ResponseTemplate::new(404)).mount(&server).await;
    Mock::given(path("/tv/33")).respond_with(ResponseTemplate::new(500)).mount(&server).await;
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |config, hosts| {
        config.keys.tmdb = "key".into();
        hosts.tmdb = server.uri();
    });
    let show = fetch(&app, series("tt0000001", "da", &[]), 0).await.unwrap();
    assert_eq!((show.tmdb_id, show.next.map(|e| e.episode)), (11, Some(5)));
    for id in ["tt0000003", "tmdb:22"] {
        assert_eq!(fetch(&app, series(id, "da", &[]), 0).await.unwrap(), Show::default(), "{id}");
    }
    assert!(fetch(&app, series("tmdb:33", "da", &[]), 0).await.is_err());
}
