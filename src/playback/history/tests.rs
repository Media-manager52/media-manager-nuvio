use std::sync::atomic::Ordering;

use super::*;

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 24 * 3600;

fn app(rows: &[(&str, i64, &str)]) -> (App, tempfile::TempDir) {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    app.playback.live.clock.store(NOW * 1000, Ordering::Relaxed);
    for (i, (id, days, failure)) in rows.iter().enumerate() {
        let target = Target::parse("movie", id).or_else(|| Target::parse("series", id)).unwrap();
        let choice = Choice { target, title: Default::default(), candidate: Default::default(), list_id: String::new(), rank: 0 };
        let mut viewer = Viewer::default();
        viewer.person.id = "liv".into();
        let mut row = Row::new(&viewer, &choice, String::new(), 100);
        row.id = i.to_string();
        row.last_at = NOW - days * DAY;
        row.failure = failure.to_string();
        save(&app, &row).unwrap();
    }
    (app, folder)
}

#[test]
fn series_in_progress_is_the_furthest_episode_lately() {
    let (app, _folder) = app(&[
        ("tt1:1:3", 0, ""), // seen again
        ("tt1:2:4", 3, ""),
        ("tt1:2:3", 4, ""),
        ("tt2:1:1", 1, ""),
        ("tmdb:9:1:12", 2, ""),
        ("tmdb:9:1:9", 1, ""),
        ("tt3:5:1", 15, ""), // too long ago
        ("tt4", 0, ""),
        ("tmdb:9", 0, ""),
        ("tt5:0:2", 0, ""), // a special
        ("tt6:1:1", 0, "terminated_by_admin"),
    ]);
    let got: Vec<_> = series_in_progress(&app, "liv").iter().map(Target::stremio_id).collect();
    assert_eq!(got, ["tt2:1:1", "tmdb:9:1:12", "tt1:2:4"]);
    assert!(series_in_progress(&app, "mor").is_empty());
}

#[test]
fn recent_is_newest_first_with_the_current_name() {
    let (app, _folder) = app(&[("tt1", 2, ""), ("tt2:1:1", 1, ""), ("tmdb:3", 3, "")]);
    app.db.with(|c| c.execute("INSERT INTO people (id,name,profile,token,created_at) VALUES('liv','Liv Ny','main','t',0)", [])).unwrap();
    let rows = recent(&app, "liv", 2);
    assert_eq!(rows.iter().map(|r| r.target.as_str()).collect::<Vec<_>>(), ["tt2:1:1", "tt1"]);
    assert_eq!((rows[0].person.as_str(), rows[0].title_id.as_str()), ("Liv Ny", "tt2"));
    assert_eq!(rows[0].poster.as_deref(), Some("https://images.metahub.space/poster/medium/tt2/img"));
    assert_eq!(recent(&app, "", 10).len(), 3);
}

#[test]
fn a_late_write_does_not_undo_a_newer_one() {
    let (app, _folder) = app(&[]);
    let target = Target::parse("movie", "tt1").unwrap();
    let choice = Choice { target, title: Default::default(), candidate: Default::default(), list_id: String::new(), rank: 0 };
    let mut row = Row::new(&Viewer::default(), &choice, String::new(), 100);
    (row.sent, row.position) = (60, 60);
    save(&app, &row).unwrap();
    (row.sent, row.position) = (30, 30);
    save(&app, &row).unwrap();
    assert_eq!(recent(&app, "", 1)[0].percent, 60);
}

#[test]
fn percent_is_bounded() {
    for (position, size, want) in [(0, 0, 0), (5, 0, 0), (899, 1000, 89), (2000, 1000, 100), (u64::MAX, u64::MAX, 100)] {
        assert_eq!(percent(position, size), want);
    }
}
