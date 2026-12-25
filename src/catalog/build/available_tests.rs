use serde_json::json;

use super::*;

const TODAY: &str = "2026-12-09";

fn on(day: &str) -> NaiveDate {
    day.parse().unwrap()
}

/// `dk`: release type and day in Denmark. `offers`: None when TMDB only
/// knows another country's.
fn film(id: &str, release: &str, dk: &[(u8, &str)], offers: Option<&[&str]>) -> Title {
    let releases: Vec<_> = dk.iter().map(|(kind, day)| json!({"type": kind, "release_date": format!("{day}T00:00:00.000Z")})).collect();
    let providers = match offers {
        Some(kinds) => {
            json!({"DK": kinds.iter().map(|k| (k.to_string(), json!([{"provider_id": 76}]))).collect::<serde_json::Map<_, _>>()})
        }
        None => json!({"SE": {"flatrate": [{"provider_id": 8}]}}),
    };
    let home = Home::read(&json!({
        "release_date": release,
        "release_dates": {"results": [{"iso_3166_1": "DK", "release_dates": releases}]},
        "watch/providers": {"results": providers},
    }));
    Title { imdb: id.into(), name: id.into(), imdb_votes: 100, popularity: 1.0, home: Some(home), ..Default::default() }
}

fn empty(today: &str) -> Availability {
    Availability { today: on(today), titles: BTreeMap::new() }
}

fn order(state: &mut Availability, mut films: Vec<Title>, countries: &[&str]) -> Vec<String> {
    state.observe(films.iter());
    let countries: Vec<String> = countries.iter().map(|c| c.to_string()).collect();
    films.sort_by(|a, b| state.compare(a, b, &countries));
    films.into_iter().map(|f| f.imdb).collect()
}

#[test]
fn what_can_be_watched_at_home_today() {
    type Case<'a> = (&'a str, &'a str, &'a [(u8, &'a str)], &'a [&'a str], bool);
    let cases: [Case; 10] = [
        ("streamed", "2026-09-24", &[(3, "2026-09-24")], &["flatrate"], true),
        ("rented soon after the premiere", "2026-09-24", &[(3, "2026-12-01")], &["rent"], true),
        ("in the shops", "2026-09-24", &[(3, "2026-09-24")], &["buy"], true),
        ("pre-order with a date", "2026-09-24", &[(3, "2026-09-24"), (4, "2026-12-14")], &["buy"], false),
        ("pre-order right after the premiere", "2026-09-24", &[(3, "2026-12-01")], &["buy"], false),
        ("digital date passed", "2026-09-24", &[(3, "2026-09-01"), (4, "2026-11-20")], &[], true),
        ("cinema only", "2026-09-24", &[(3, "2026-11-20")], &[], false),
        ("Danish premiere next week", "2026-11-20", &[(3, "2026-12-18")], &["buy"], false),
        ("not out anywhere", "2027-01-10", &[], &["buy"], false),
        ("only a link", "2026-09-24", &[(3, "2026-09-24")], &["link"], false),
    ];
    for (name, release, dk, offers, want) in cases {
        let film = film(name, release, dk, Some(offers));
        assert_eq!(film.home.unwrap().now("DK", on(TODAY)).available, want, "{name}");
    }
}

#[test]
fn the_night_a_film_reaches_homes_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("availability.json");
    let cinema: &[(u8, &str)] = &[(3, "2026-11-01")];
    let night = |day: &str, offers: &[&str]| {
        let film = film("tt1", "2026-09-24", cinema, Some(offers));
        let mut state = Availability::load(&path, on(day));
        assert!(state.observe([&film].into_iter()));
        state.save(&path).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        (saved["titles"]["tt1"]["countries"]["DK"].clone(), state.country("tt1", film.home.as_ref().unwrap(), "DK"))
    };
    assert_eq!(night("2026-12-08", &[]), (Value::Null, (false, None, None)));
    assert_eq!(night("2026-12-09", &["rent"]).0, json!({"since": "2026-12-09", "seed": false}));
    // Leaving the shop later does not make it unavailable again.
    assert_eq!(night("2026-12-20", &[]).1, (true, Some(on("2026-12-09")), None));
}

#[test]
fn a_guess_does_not_creep_forward() {
    let film = film("tt2", "2026-11-15", &[(3, "2026-11-15")], Some(&["flatrate"]));
    let mut state = empty(TODAY);
    state.observe([&film].into_iter());
    state.today = on("2026-12-30");
    state.observe([&film].into_iter());
    // Premiere + 70 days lies after the first night it was seen.
    assert_eq!(state.country("tt2", film.home.as_ref().unwrap(), "DK"), (true, Some(on(TODAY)), None));
}

#[test]
fn newest_at_home_first_and_then_those_still_to_come() {
    let mut months_ago = film("months-ago", "2026-09-24", &[(3, "2026-03-01"), (4, "2026-06-01")], Some(&["flatrate"]));
    months_ago.imdb_votes = 50_000;
    let films = vec![
        film("old", "2020-02-01", &[(3, "2020-02-01")], Some(&[])),
        film("cinema-only", "2026-09-24", &[(3, "2026-11-20"), (4, "2026-12-22")], Some(&[])),
        months_ago,
        film("sooner", "2026-09-24", &[(3, "2026-11-20"), (4, "2026-12-14")], Some(&[])),
        film("just-out", "2026-09-24", &[(3, "2026-09-24")], Some(&["buy"])),
        Title { imdb: "series".into(), ..Default::default() },
    ];
    let want = ["just-out", "months-ago", "old", "sooner", "cinema-only", "series"];
    assert_eq!(order(&mut empty(TODAY), films, &[]), want);
}

#[test]
fn a_rerun_does_not_make_an_old_film_new() {
    let mut rerun = film("rerun", "2016-03-01", &[(3, "2016-03-01"), (3, "2026-11-01"), (6, "2026-12-01")], Some(&["flatrate"]));
    rerun.imdb_votes = 90_000;
    let new = film("new", "2026-09-24", &[(3, "2026-09-24")], Some(&["buy"]));
    let mut state = empty(TODAY);
    assert_eq!(order(&mut state, vec![rerun, new], &["DK"]), ["new", "rerun"]);
    assert!(!state.titles.contains_key("rerun"));
}

#[test]
fn the_american_home_release_counts_when_asked_for() {
    let mut film = film("us-first", "2026-10-01", &[(3, "2026-10-01")], Some(&[]));
    film.home.as_mut().unwrap().offers.insert("US".into(), ["rent".to_string()].into());
    let mut state = empty(TODAY);
    state.observe([&film].into_iter());
    assert_eq!(state.place(&film, &["DK".into()]).0, 1);
    assert_eq!(state.place(&film, &["DK".into(), "US".into()]).0, 0);
}

#[test]
fn missing_offers_do_not_mark_every_film_as_unavailable() {
    let mut films: Vec<Title> = (0..40).map(|n| film(&format!("tt{n}"), "2026-09-24", &[(3, "2026-11-01")], None)).collect();
    let mut state = empty(TODAY);
    assert!(state.observe(films.iter()));
    films.iter_mut().for_each(|f| f.home.as_mut().unwrap().providers_known = false);
    let mut state = empty(TODAY);
    assert!(!state.observe(films.iter()));
    assert!(state.titles.is_empty());
}

#[test]
fn odd_dates_a_broken_file_and_forgotten_films() {
    for (value, ok) in [(json!("2025-02-29"), false), (json!("2020"), false), (json!(null), false), (json!("2026-01-02T00"), true)] {
        assert_eq!(day(&value).is_some(), ok, "{value}");
    }
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("availability.json");
    std::fs::write(&path, r#"{"titles": {"tt1": "#).unwrap();
    let mut state = Availability::load(&path, on(TODAY));
    assert!(state.titles.is_empty());
    let undated = film("undated", "", &[], Some(&[]));
    state.observe([&undated].into_iter());
    assert_eq!(state.place(&undated, &[]).0, 0);
    // One bad entry does not cost the others; a film not seen for long goes.
    let entry = |day: &str| json!({"first": day, "seen": day, "countries": {"DK": null}});
    let saved = json!({"titles": {"tt8": {"first": "x"}, "tt9": entry("2025-01-01"), "tt1": entry("2026-12-01")}});
    std::fs::write(&path, saved.to_string()).unwrap();
    let mut state = Availability::load(&path, on(TODAY));
    assert_eq!(state.titles.len(), 2);
    state.save(&path).unwrap();
    assert_eq!(Availability::load(&path, on(TODAY)).titles.keys().collect::<Vec<_>>(), ["tt1"]);
}

#[test]
fn films_only_in_cinemas_are_last_in_their_row() {
    let mut state = empty(TODAY);
    let films = [
        film("cinema", "2026-12-01", &[(3, "2026-12-01")], Some(&[])),
        film("streamed", "2026-09-24", &[(3, "2026-09-24")], Some(&["flatrate"])),
        film("old", "1999-03-31", &[], Some(&[])),
    ];
    state.observe(films.iter());
    assert_eq!(films.each_ref().map(|f| state.at_home(f)), [false, true, true]);
    assert!(state.at_home(&Title::default()), "a series");
}
