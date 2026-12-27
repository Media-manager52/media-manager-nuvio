use std::sync::atomic::Ordering;

use super::*;
use crate::{
    model::{Candidate, Release, Title},
    playback::history::{Watched, recent},
};

const MIB: u64 = 1 << 20;
const T0: i64 = 1_800_000_000_000;

struct Home {
    app: App,
    _folder: tempfile::TempDir,
}

impl Home {
    fn new() -> Home {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        app.playback.live.clock.store(T0, Ordering::Relaxed);
        Home { app, _folder: folder }
    }

    fn wait(&self, seconds: i64) {
        self.app.playback.live.clock.fetch_add(seconds * 1000, Ordering::Relaxed);
    }

    fn open(&self, play: &Play, start: u64) -> Result<Transfer, String> {
        let person =
            Person { id: play.person.into(), name: play.person.to_uppercase(), max_streams: play.max_streams, ..Default::default() };
        let viewer = Viewer { person: person.clone(), address: play.address.into(), ..Default::default() };
        let choice = Choice {
            target: Target::parse("movie", play.id).or_else(|| Target::parse("series", play.id)).unwrap(),
            title: Title { name: format!("Title {}", play.id), runtime_minutes: Some(100), ..Default::default() },
            candidate: Candidate { release: Release { name: play.release.into(), ..Default::default() }, ..Default::default() },
            list_id: String::new(),
            rank: 0,
        };
        admit(&self.app, Row::new(&viewer, &choice, "1080p".into(), play.size), &person, start)
    }

    /// One whole range that ended as asked.
    fn range(&self, play: &Play, start: u64, bytes: u64) {
        let transfer = self.open(play, start).unwrap();
        transfer.sent(bytes);
        transfer.complete();
    }

    fn playing(&self) -> Vec<Playing> {
        now_playing(&self.app)
    }

    fn history(&self) -> Vec<Watched> {
        recent(&self.app, "", 100)
    }
}

#[derive(Clone, Copy)]
struct Play {
    person: &'static str,
    address: &'static str,
    id: &'static str,
    release: &'static str,
    size: u64,
    max_streams: u32,
}

const FILM: Play = Play { person: "liv", address: "192.0.2.1", id: "tt1", release: "A", size: 4000 * MIB, max_streams: 0 };

#[test]
fn many_range_requests_are_one_playback() {
    let home = Home::new();
    for part in 0..50 {
        home.range(&FILM, part * 40 * MIB, 40 * MIB);
        home.wait(2);
    }
    let live = home.playing();
    assert_eq!(live.len(), 1);
    assert_eq!((live[0].position_percent, live[0].started_at, live[0].paused), (50, T0 / 1000, false));
    // 40 MiB every 2 s.
    assert!((160_000_000..180_000_000).contains(&live[0].bits_per_second), "{}", live[0].bits_per_second);
    let rows = home.history();
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].title.as_str(), rows[0].percent, rows[0].duration_seconds), ("Title tt1", 50, 6000.0));
    // Two quiet minutes: paused. Then forgotten, but still in the history.
    home.wait(120);
    assert!(home.playing()[0].paused);
    assert_eq!(home.playing()[0].bits_per_second, 0);
    home.wait(120);
    assert!(home.playing().is_empty());
    assert_eq!(home.history().len(), 1);
}

#[test]
fn a_short_look_is_not_watched() {
    let home = Home::new();
    home.range(&FILM, 0, MIB - 1);
    assert!(home.playing().is_empty());
    home.wait(300);
    assert!(home.playing().is_empty() && home.history().is_empty());
    assert!(home.app.playback.live.lock().sessions.is_empty());
}

#[test]
fn the_limit_names_the_screens() {
    for (max_streams, active, refused) in [
        (0, 3, None),
        (1, 1, Some("Der ses allerede på 1 skærm")),
        (2, 1, None),
        (2, 2, Some("Der ses allerede på 2 skærme")),
        (5, 5, Some("Der ses allerede på 5 skærme")),
    ] {
        let home = Home::new();
        let play = Play { max_streams, ..FILM };
        let ids = ["tt11", "tt12", "tt13", "tt14", "tt15"];
        let open: Vec<_> = ids[..active].iter().map(|id| home.open(&Play { id, ..play }, 0).unwrap()).collect();
        assert_eq!(home.open(&Play { id: "tt99", address: "192.0.2.9", ..play }, 0).err().as_deref(), refused, "{max_streams} {active}");
        // Another person is not affected, and a seek in an open film never is.
        assert!(home.open(&Play { person: "mor", id: "tt99", ..play }, 0).is_ok());
        assert!(home.open(&Play { id: "tt11", ..play }, 9).is_ok());
        drop(open);
    }
}

#[test]
fn a_screen_is_free_after_the_grace() {
    let film = Play { max_streams: 1, ..FILM };
    let other = Play { id: "tt2", address: "192.0.2.2", ..film };
    // (bytes sent, from, seconds later) and whether the other screen may start.
    for (start, sent, seconds, free) in [
        (0, 5 * MIB, 0, false),
        (0, 5 * MIB, 49, false),
        (0, 5 * MIB, 50, true),
        // Only a look at the file.
        (0, 1000, 0, true),
        // The end credits are in the buffer.
        (3700 * MIB, 200 * MIB, 19, false),
        (3700 * MIB, 200 * MIB, 20, true),
    ] {
        let home = Home::new();
        home.range(&film, start, sent);
        home.wait(seconds);
        assert_eq!(home.open(&other, 0).is_ok(), free, "{start} {sent} {seconds}");
    }
    // Paused with an open connection: the screen is still taken.
    let home = Home::new();
    let open = home.open(&film, 0).unwrap();
    open.sent(5 * MIB);
    home.wait(3600);
    assert!(home.open(&other, 0).is_err());
    drop(open);
    // The first screen may not come back while the second one plays.
    let second = home.open(&other, 0).unwrap();
    second.sent(5 * MIB);
    assert!(home.open(&film, 0).is_err());
}

#[test]
fn the_next_episode_replaces_the_previous() {
    let home = Home::new();
    let first = Play { id: "tt5:1:9", max_streams: 1, size: 650 * MIB, ..FILM };
    let next = Play { id: "tt5:1:10", ..first };
    home.range(&first, 0, 20 * MIB);
    home.wait(5);
    assert!(home.open(&Play { address: "192.0.2.2", ..next }, 0).is_err());
    home.range(&next, 0, 20 * MIB);
    let live = home.playing();
    assert_eq!(live.iter().map(|p| p.target.as_str()).collect::<Vec<_>>(), ["tt5:1:10"]);
    assert_eq!(home.history().len(), 2);
}

#[test]
fn two_screens_in_one_home_both_stay() {
    let home = Home::new();
    home.range(&FILM, 0, 30 * MIB);
    home.wait(20);
    let show = home.open(&Play { id: "tt5:1:1", ..FILM }, 0).unwrap();
    show.sent(10 * MIB);
    assert_eq!(home.playing().len(), 2);
    // The film is not read again.
    home.wait(45);
    show.sent(10 * MIB);
    assert_eq!(home.playing().iter().map(|p| p.target.as_str()).collect::<Vec<_>>(), ["tt5:1:1"]);
}

#[test]
fn a_player_that_hangs_up_leaves_quickly() {
    let home = Home::new();
    let film = home.open(&FILM, 0).unwrap();
    let second = home.open(&FILM, 20 * MIB).unwrap();
    film.sent(20 * MIB);
    second.sent(20 * MIB);
    drop(film);
    home.wait(4);
    assert!(!home.playing()[0].paused, "another range is open");
    drop(second);
    assert!(home.playing()[0].paused);
    // A failed try without bytes does not bring it back.
    home.wait(3);
    let retry = home.open(&FILM, 40 * MIB).unwrap();
    assert!(home.playing().is_empty());
    drop(retry);
    assert!(home.playing().is_empty());
    // A seek does, as the same watching.
    let seek = home.open(&FILM, 60 * MIB).unwrap();
    seek.sent(MIB);
    let live = home.playing();
    assert_eq!((live.len(), live[0].paused, live[0].started_at), (1, false, T0 / 1000));
    // Read to the end of the file: not a hang-up, also without `complete`.
    drop(seek);
    let last = home.open(&FILM, 3000 * MIB).unwrap();
    last.sent(1000 * MIB);
    drop(last);
    home.wait(10);
    assert_eq!((home.playing()[0].position_percent, home.playing()[0].paused), (100, false));
}

#[tokio::test]
async fn stop_ends_every_transfer_and_refuses_for_two_minutes() {
    let home = Home::new();
    let one = home.open(&FILM, 0).unwrap();
    let two = home.open(&FILM, 0).unwrap();
    one.sent(5 * MIB);
    let key = home.playing()[0].key.clone();
    assert!(!stop(&home.app, "unknown") && !stop_own(&home.app, "mor", &key));
    assert!(stop(&home.app, &key));
    one.stopped().await;
    two.stopped().await;
    one.sent(5 * MIB);
    drop((one, two));
    assert!(home.playing().is_empty());
    let rows = home.history();
    assert_eq!((rows.len(), rows[0].failure.as_str()), (1, "terminated_by_admin"));
    home.wait(119);
    let text = "Afspilningen blev afsluttet af administratoren.";
    // Another upload would only be the player trying the next one by itself.
    assert_eq!(home.open(&Play { release: "B", ..FILM }, 0).err().as_deref(), Some(text));
    assert!(home.open(&Play { id: "tt2", ..FILM }, 0).is_ok());
    home.wait(1);
    home.range(&FILM, 0, 2 * MIB);
    assert_eq!((home.history().len(), home.history()[0].failure.as_str()), (1, ""));
    // The person's own stop is no failure, and may be asked twice.
    let key = home.playing()[0].key.clone();
    assert!(stop_own(&home.app, "liv", &key) && stop_own(&home.app, "liv", &key) && !stop(&home.app, &key));
    assert_eq!(home.history()[0].failure, "");
}

#[test]
fn the_index_at_the_end_is_not_the_end() {
    let home = Home::new();
    let size = 2048 * MIB;
    let film = Play { size, ..FILM };
    let position = || home.app.playback.live.lock().sessions.values().next().unwrap().position;
    home.range(&film, 0, 64 * MIB);
    for _ in 0..10 {
        home.range(&film, size - 2 * MIB, 2 * MIB);
    }
    home.range(&film, 64 * MIB, 16 * MIB);
    assert_eq!(position(), 80 * MIB);
    // A real seek, then short ranges after each other.
    for i in 0..12 {
        home.range(&film, size - (64 - i) * MIB, MIB);
    }
    assert_eq!(position(), size - 52 * MIB);
    home.range(&film, size + 1, MIB);
    home.range(&film, size - 52 * MIB, 60 * MIB);
    assert_eq!(position(), size);
}

#[test]
fn speed() {
    let speed = |samples: &[(i64, u64)], burst| Speed { samples: samples.iter().copied().collect(), burst };
    let (first, last) = ((6000, 100), (8000, 500));
    for (name, speed, open, want) in [
        ("empty", speed(&[], first), true, 0),
        ("wire speed", speed(&[first, last], first), true, 1600),
        ("buffer drains", speed(&[first, last], last), false, 800),
        ("first burst", speed(&[last], first), true, 800),
        ("one second floor", speed(&[(10_000, 150)], (9999, 100)), true, 400),
        ("counter reset", speed(&[(10_000, 10)], first), false, 0),
    ] {
        assert_eq!(speed.bits_per_second(open, 10_000), want, "{name}");
    }
    // Thousands of small blocks keep few samples.
    let mut many = Speed::default();
    for i in 1..100_000 {
        many.add(i * 10, i as u64 * 1000);
    }
    assert!(many.samples.len() < 50, "{}", many.samples.len());
    assert!((790_000..=810_000).contains(&many.bits_per_second(true, 1_000_000)));
}

#[test]
fn history_is_written_now_and_then() {
    let home = Home::new();
    let film = home.open(&FILM, 0).unwrap();
    film.waited(4000);
    home.wait(1);
    film.sent(40 * MIB);
    let percent = || home.history()[0].percent;
    assert_eq!((percent(), home.history()[0].first_byte_ms), (1, Some(5000)));
    home.wait(14);
    film.sent(360 * MIB);
    assert_eq!(percent(), 1);
    home.wait(1);
    film.sent(400 * MIB);
    assert_eq!(percent(), 20);
    home.wait(5);
    film.sent(400 * MIB);
    drop(film);
    assert_eq!((percent(), home.history()[0].last_at), (30, T0 / 1000 + 21));
}

#[test]
fn coming_back_continues_the_row() {
    let home = Home::new();
    let long = 3 * 3600;
    home.range(&FILM, 0, 2000 * MIB);
    // Just before three hours, another upload: its own size and position.
    home.wait(long - 1);
    home.range(&Play { release: "B", size: 1000 * MIB, ..FILM }, 700 * MIB, 50 * MIB);
    let rows = home.history();
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].started_at, rows[0].release_name.as_str(), rows[0].percent), (T0 / 1000, "B", 75));
    // The same file from the start again does not lose how far they came.
    home.wait(600);
    home.range(&Play { release: "B", size: 1000 * MIB, ..FILM }, 0, 50 * MIB);
    assert_eq!((home.history().len(), home.history()[0].percent), (1, 75));
    home.wait(long);
    home.range(&FILM, 0, 400 * MIB);
    assert_eq!(home.history().iter().map(|r| r.percent).collect::<Vec<_>>(), [10, 75]);
}

#[test]
fn changing_upload_while_playing() {
    let home = Home::new();
    let old = home.open(&FILM, 2000 * MIB).unwrap();
    old.sent(40 * MIB);
    let new = home.open(&Play { release: "B", size: 1000 * MIB, ..FILM }, 0).unwrap();
    new.sent(100 * MIB);
    old.sent(40 * MIB);
    let live = home.playing();
    assert_eq!((live.len(), live[0].release_name.as_str(), live[0].position_percent), (1, "B", 10));
}

#[test]
fn different_people_episodes_and_addresses_get_their_own_rows() {
    let home = Home::new();
    let plays = [
        FILM,
        Play { address: "192.0.2.2", ..FILM },
        Play { person: "mor", ..FILM },
        Play { id: "tt5:1:1", ..FILM },
        Play { id: "tt5:1:2", ..FILM },
        // The same number is another title for films and series.
        Play { id: "tmdb:7", ..FILM },
        Play { id: "tmdb:7:1:1", ..FILM },
    ];
    for play in &plays {
        home.range(play, 0, 5 * MIB);
        home.wait(60);
    }
    assert_eq!(home.history().len(), plays.len());
    assert_eq!(recent(&home.app, "mor", 10).len(), 1);
    home.wait(300);
    assert!(home.playing().is_empty());
}

#[test]
fn many_at_once_never_pass_the_limit() {
    let home = Home::new();
    let ids = ["tt1", "tt2", "tt3", "tt4", "tt5", "tt6"];
    let open: Vec<_> = std::thread::scope(|scope| {
        let threads = ids.map(|id| {
            let home = &home;
            scope.spawn(move || home.open(&Play { id, max_streams: 2, ..FILM }, 0).ok())
        });
        threads.into_iter().filter_map(|t| t.join().unwrap()).collect()
    });
    assert_eq!(open.len(), 2);
}

#[test]
fn the_next_episode_is_wanted_when_this_one_is_really_watched() {
    let home = Home::new();
    let transfer = home.open(&Play { id: "tt1:1:4", size: 100 * MIB, ..FILM }, 0).unwrap();
    // Everything in the first minutes is a player filling its buffer.
    assert!(!transfer.sent(50 * MIB));
    home.wait(301);
    assert!(!transfer.sent(5 * MIB));
    home.wait(2);
    assert!(transfer.sent(5 * MIB));
}

#[test]
fn the_message_address_says_what_is_in_the_way() {
    let home = Home::new();
    let person = Person { id: "liv".into(), max_streams: 1, ..Default::default() };
    let viewer = Viewer { person, address: "192.0.2.9".into(), ..Default::default() };
    let text = || message(&home.app, &viewer);
    assert!(text().starts_with("Der er plads igen"));
    let film = home.open(&FILM, 0).unwrap();
    film.sent(2 * MIB);
    assert_eq!(text(), "Der ses allerede på 1 skærm");
    assert!(stop(&home.app, &home.playing()[0].key));
    drop(film);
    assert_eq!(text(), STOPPED_TEXT);
    home.wait(120);
    assert!(text().starts_with("Der er plads igen"));
}

#[test]
fn a_player_with_a_full_buffer_is_still_watching() {
    let home = Home::new();
    let watching = || anybody_watching(&home.app);
    assert!(!watching());
    home.range(&FILM, 0, MIB - 1);
    assert!(!watching(), "a short look");
    // It takes 200 MiB of the rest of the film, hangs up and plays those.
    let transfer = home.open(&FILM, 0).unwrap();
    transfer.sent(200 * MIB);
    assert!(watching());
    drop(transfer);
    home.wait(60);
    assert!(home.playing().is_empty() && watching());
    home.wait(FORGET / 1000);
    assert!(!watching());
}

#[test]
fn simultaneous_public_streams_warn_without_blocking() {
    let home = Home::new();
    let at = || home.app.db.setting::<i64>("sharing:liv").unwrap();
    home.range(&FILM, 0, 2 * MIB);
    for other in [
        Play { address: "10.1.2.3", ..FILM },
        Play { person: "joe", address: "192.0.2.2", ..FILM },
        Play { address: "::ffff:192.0.2.1", ..FILM },
    ] {
        home.range(&other, 0, 2 * MIB);
    }
    assert_eq!(at(), None);
    home.range(&Play { address: "192.0.2.3", ..FILM }, 0, 2 * MIB);
    assert_eq!(at(), Some(T0 / 1000));
    assert_eq!(home.playing().len(), 5);
}
