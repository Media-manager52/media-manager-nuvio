//! While somebody uses the TV: one upload of an open list, and the next
//! episode. One at a time, so they never get in the way of a real playback.
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::Duration,
};

use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Europe::Copenhagen;
use serde_json::Value;
use tokio::{
    sync::Mutex as Turn,
    time::{Instant, timeout},
};

use super::{Trouble, choose, plan, prepare_and_measure, ready};
use crate::{
    app::App,
    cards,
    db::now,
    indexers::budget,
    meta,
    model::{Kind, Resolution, Target, Viewer},
    streams::{self, Choice},
};

/// Uploads tried for an open list.
const MOST_FOR_A_LIST: usize = 4;
const LONGEST_FOR_A_LIST: Duration = Duration::from_secs(180);
/// Children have their own share, however much the adults browse.
const LISTS_PER_DAY: u32 = 100;
const NEXT_PER_DAY: u32 = 200;
/// A title is not prepared ahead again for this long.
const TITLE_PAUSE: i64 = 30 * 60;
/// A playback asks for its next episode once.
const PLAYBACK_PAUSE: i64 = 6 * 3600;
const WAIT: Duration = Duration::from_secs(600);

#[derive(Default)]
pub struct Ahead {
    turn: Turn<()>,
    memory: Mutex<Memory>,
}

#[derive(Default)]
struct Memory {
    /// What was asked for, and until when it is not done again.
    pauses: HashMap<String, i64>,
    /// When a person last started a title.
    pressed: HashMap<String, Instant>,
    day: NaiveDate,
    used: [u32; 3],
}

#[derive(Clone, Copy)]
enum Why {
    AdultList,
    ChildList,
    NextEpisode,
}

impl Memory {
    /// True the first time within `seconds`.
    fn claim(&mut self, key: String, now: i64, seconds: i64) -> bool {
        self.pauses.retain(|_, until| *until > now);
        if self.pauses.contains_key(&key) {
            return false;
        }
        self.pauses.insert(key, now + seconds);
        true
    }

    fn within_day(&mut self, why: Why, now: DateTime<Utc>) -> bool {
        let day = now.with_timezone(&Copenhagen).date_naive();
        if self.day != day {
            (self.day, self.used) = (day, [0; 3]);
        }
        let limit = if matches!(why, Why::NextEpisode) { NEXT_PER_DAY } else { LISTS_PER_DAY };
        let used = &mut self.used[why as usize];
        let free = *used < limit;
        *used += free as u32;
        free
    }
}

fn memory<T>(app: &App, f: impl FnOnce(&mut Memory) -> T) -> T {
    f(&mut app.nightly.ahead.memory.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A person starts the title now. The playback finds a file that works by
/// itself, so no further one is prepared ahead for it.
pub fn play_pressed(app: &App, target: &Target) {
    memory(app, |m| {
        m.pressed.retain(|_, at| at.elapsed() < WAIT);
        m.pressed.insert(title_key(target), Instant::now());
    });
}

/// Is a person well into an episode? About two thirds, counted against the
/// upload's size, which is a little larger than the video. A quarter must have
/// been sent, so a jump forward alone does not count.
pub fn well_into(size: u64, position: u64, sent: u64, watched_seconds: i64) -> bool {
    size > 0 && watched_seconds >= 5 * 60 && position as f64 >= 0.6 * size as f64 && sent as f64 >= 0.25 * size as f64
}

/// For `streams::list`, with the finished list: prepares and measures the most
/// useful upload while the person reads. Returns at once. When it is dead the
/// next is tried, so the card finds one that plays; never with the downloads
/// kept for people. Does nothing when something good can start already or
/// another title is being prepared ahead.
pub fn list_opened(app: &App, viewer: &Viewer, choices: &[Choice]) {
    let children = viewer.person.profile.children();
    if covered(viewer, choices) {
        return;
    }
    let held = plan::held_back(&app.config.indexers, &budget::usage(app), now());
    let (mut order, mut skip) = (Vec::new(), HashSet::new());
    while order.len() < MOST_FOR_A_LIST
        && let Some(choice) = choose::pick(choices, children, &skip, &held, order.is_empty())
    {
        skip.insert(choice.candidate.release.upload_key());
        order.push(choice.clone());
    }
    if order.is_empty() {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let Ok(_turn) = app.nightly.ahead.turn.try_lock() else { return };
        let why = if children { Why::ChildList } else { Why::AdultList };
        let key = format!("list {children} {}", title_key(&order[0].target));
        if memory(&app, |m| m.claim(key, now(), TITLE_PAUSE) && m.within_day(why, Utc::now())) {
            // The turn is needed for next episodes too.
            let _ = timeout(LONGEST_FOR_A_LIST, first_that_works(&app, &order, true)).await;
        }
    });
}

/// Can something good start at once? For a child only with Danish speech.
fn covered(viewer: &Viewer, choices: &[Choice]) -> bool {
    let children = viewer.person.profile.children();
    choices.iter().any(|choice| {
        let c = &choice.candidate;
        if children {
            return choose::covers(&choice.target, &choice.title, c, true);
        }
        c.library || c.ready.is_some() && !c.facts.cam && !cards::last_resort(viewer, &choice.target, &choice.title, c)
    })
}

/// Somebody is well into an episode (see `well_into`): get the next one ready.
/// Cheap to call again; each playback does it once.
pub fn next_episode(app: &App, viewer: &Viewer, playing: &Choice) {
    let target = &playing.target;
    if target.kind != Kind::Series
        || !memory(app, |m| m.claim(format!("after {} {}", viewer.person.id, target.stremio_id()), now(), PLAYBACK_PAUSE))
    {
        return;
    }
    let (app, viewer, playing) = (app.clone(), viewer.clone(), playing.clone());
    tokio::spawn(async move {
        let _ = timeout(WAIT, prepare_next(&app, &viewer, &playing)).await;
    });
}

async fn prepare_next(app: &App, viewer: &Viewer, playing: &Choice) {
    let Ok(Some(page)) = meta::page::page(app, viewer, "series", &playing.target.id).await else { return };
    let Some(next) = next_aired(&page, &playing.target, Utc::now()) else { return };
    // Usually the season pack being watched holds it already.
    // A child who hears Danish now must not wait because an adult's file is here.
    let danish = viewer.person.profile.children() && cards::danish_speech(&playing.title, &playing.candidate) == 2;
    if ready(app, &next, danish).await != Some(false) {
        return;
    }
    let Ok(choices) = streams::ranked(app, viewer, &next, true).await else { return };
    let order = for_next_episode(&choices, choose::resolution(&playing.candidate), danish);
    if order.is_empty() {
        return;
    }
    let _turn = app.nightly.ahead.turn.lock().await;
    // Another person may have got it ready during the wait.
    if memory(app, |m| m.claim(title_key(&next), now(), TITLE_PAUSE) && m.within_day(Why::NextEpisode, Utc::now())) {
        first_that_works(app, &order, true).await;
    }
}

fn title_key(target: &Target) -> String {
    format!("{} {}", target.kind.as_str(), target.stremio_id())
}

async fn first_that_works(app: &App, order: &[Choice], background: bool) {
    for choice in order {
        let title = choice.target.stremio_id();
        // Also when that was before this began: the full list can be ready after.
        if memory(app, |m| m.pressed.get(&title_key(&choice.target)).is_some_and(|at| at.elapsed() < WAIT)) {
            return;
        }
        match prepare_and_measure(app, choice, background).await {
            Ok(_) => return tracing::info!(title, "prepared ahead"),
            Err(Trouble::Silent) => return tracing::info!(title, "could not prepare ahead: no answer"),
            Err(Trouble::NotMeasured) => return tracing::info!(title, "prepared ahead, but not measured"),
            Err(Trouble::Upload { reason, .. }) => tracing::info!(title, reason, "could not prepare ahead"),
        }
    }
}

fn starts_at_once(choices: &[Choice]) -> bool {
    choices.iter().any(|c| c.candidate.ready.is_some() || c.candidate.library)
}

/// The player goes on in the same picture quality, so that choice is first; else
/// a season pack, else the best. Never sharper than what the person chose.
/// `danish`: only those with Danish speech count, when there are any.
fn for_next_episode(choices: &[Choice], playing: Resolution, danish: bool) -> Vec<Choice> {
    let spoken: Vec<Choice> = choices.iter().filter(|c| danish && cards::danish_speech(&c.title, &c.candidate) == 2).cloned().collect();
    let choices = if spoken.is_empty() { choices } else { &spoken };
    if starts_at_once(choices) {
        return Vec::new();
    }
    let known = playing != Resolution::Unknown;
    let mut order: Vec<&Choice> =
        choices.iter().filter(|c| !choose::whole_series(&c.candidate) && (!known || choose::resolution(&c.candidate) <= playing)).collect();
    if let Some(first) = order
        .iter()
        .position(|c| known && choose::resolution(&c.candidate) == playing)
        .or_else(|| order.iter().position(|c| choose::good_pack(&c.candidate)))
    {
        let first = order.remove(first);
        order.insert(0, first);
    }
    order.into_iter().take(super::MAX_TRIES).cloned().collect()
}

/// The episode after this one, also across a season, when it has been shown.
fn next_aired(page: &Value, after: &Target, now: DateTime<Utc>) -> Option<Target> {
    let number = |v: &Value, key: &str| v[key].as_u64().and_then(|n| u16::try_from(n).ok());
    let (season, episode, released) = page["meta"]["videos"]
        .as_array()?
        .iter()
        .filter_map(|v| Some((number(v, "season")?, number(v, "episode")?, v["released"].as_str().unwrap_or_default())))
        .filter(|(s, e, _)| *s > 0 && (*s, *e) > (after.season, after.episode))
        .min()?;
    let shown = DateTime::parse_from_rfc3339(released).is_ok_and(|at| at <= now);
    shown.then(|| Target { season, episode, ..after.clone() })
}

#[cfg(test)]
mod tests {
    use super::{super::choose::tests::choice, *};
    use crate::model::{Candidate, Measured, Profile};

    fn names(order: &[Choice]) -> Vec<&str> {
        order.iter().map(|c| c.candidate.release.name.as_str()).collect()
    }

    fn list(names: &[&str]) -> Vec<Choice> {
        names.iter().map(|n| choice(n)).collect()
    }

    #[test]
    fn two_thirds_really_watched() {
        for (size, position, sent, seconds, want) in [
            (1000, 500, 500, 3600, false),
            (1000, 700, 100, 3600, false), // a jump forward
            (1000, 700, 700, 3600, true),
            (1000, 700, 700, 120, false),
            (0, 700, 700, 3600, false),
        ] {
            assert_eq!(well_into(size, position, sent, seconds), want, "{position} {sent} {seconds}");
        }
    }

    #[test]
    fn next_episode_that_has_been_shown() {
        let page = serde_json::json!({ "meta": { "videos": [
            { "season": 0, "episode": 1, "released": "2020-01-01T00:00:00Z" },
            { "season": 1, "episode": 2, "released": "2020-01-08T00:00:00.000Z" },
            { "season": 1, "episode": 1, "released": "2020-01-01T00:00:00Z" },
            { "season": 2, "episode": 1, "released": "2021-01-01T00:00:00Z" },
            { "season": 2, "episode": 2, "released": "2099-01-01T00:00:00Z" },
            { "season": 2, "episode": 3 }] } });
        let now = "2026-12-05T00:00:00Z".parse().unwrap();
        for (after, want) in [("tt1:1:1", "tt1:1:2"), ("tt1:1:2", "tt1:2:1"), ("tt1:2:1", ""), ("tt1:2:2", ""), ("tt1:2:3", "")] {
            let got = next_aired(&page, &Target::parse("series", after).unwrap(), now);
            assert_eq!(got.map(|t| t.stremio_id()).unwrap_or_default(), want, "after {after}");
        }
        assert_eq!(next_aired(&Value::Null, &Target::parse("series", "tt1:1:1").unwrap(), now), None);
    }

    #[test]
    fn the_next_episode_follows_the_picture_being_watched() {
        let (hd, uhd) = ("S.S01E02.1080p-A", "S.S01E02.2160p-B");
        let (pack, small_pack) = ("S.S01.1080p-C", "S.S01.720p-D");
        for (playing, choices, want) in [
            (Resolution::P1080, &[uhd, hd][..], &[hd][..]),
            (Resolution::P2160, &[uhd, hd], &[uhd, hd]),
            (Resolution::P720, &[uhd, hd], &[]),
            (Resolution::Unknown, &[uhd, hd], &[uhd, hd]),
            // The first of the same quality plays next, a pack or not.
            (Resolution::P1080, &[hd, pack], &[hd, pack]),
            (Resolution::P1080, &[pack, hd], &[pack, hd]),
            // No such quality: the pack covers the season.
            (Resolution::P2160, &[hd, small_pack], &[small_pack, hd]),
            (Resolution::P1080, &["S.S01-S05.1080p-E"], &[]),
        ] {
            assert_eq!(names(&for_next_episode(&list(choices), playing, false)), want, "{playing:?} {choices:?}");
        }
    }

    #[test]
    fn nothing_to_prepare_when_something_starts_at_once() {
        let mut adult = Viewer::default();
        let mut child = Viewer::default();
        child.person.profile = Profile::Kids;
        let with = |change: &dyn Fn(&mut Candidate)| {
            let mut choices = list(&["F.1080p-A", "F.720p-B"]);
            change(&mut choices[1].candidate);
            choices
        };
        let read = |c: &mut Candidate, audio: &str, dolby_vision| {
            c.ready = Some("/f.mkv".into());
            c.measured = Some(Measured { audio: vec![audio.into()], dolby_vision, ..Default::default() });
        };
        for (name, choices, adults, children) in [
            ("nothing ready", with(&|_| {}), false, false),
            ("ready", with(&|c| c.ready = Some("/f.mkv".into())), true, false),
            ("library", with(&|c| c.library = true), true, false),
            ("English speech", with(&|c| read(c, "en", None)), true, false),
            ("Danish speech", with(&|c| read(c, "da", None)), true, true),
            ("Dolby Vision only", with(&|c| read(c, "da", Some(5))), false, false),
            ("a foreign dub", with(&|c| read(c, "de", None)), false, false),
            ("a cinema recording", with(&|c| (c.ready, c.facts.cam) = (Some("/f.mkv".into()), true)), false, false),
        ] {
            assert_eq!((covered(&adult, &choices), covered(&child, &choices)), (adults, children), "{name}");
        }
        adult.person.dolby_vision = Some(true);
        assert!(covered(&adult, &with(&|c| read(c, "da", Some(5)))));
        assert!(for_next_episode(&with(&|c| c.library = true), Resolution::P1080, false).is_empty());
        // An English file that is ready does not help a child who hears Danish.
        let mut english_ready = list(&["S.S01E02.1080p-A", "S.S01E02.DKDUB.1080p-B"]);
        read(&mut english_ready[0].candidate, "en", None);
        english_ready[1].candidate.release.audio = vec!["da".into()];
        assert!(for_next_episode(&english_ready, Resolution::P1080, false).is_empty());
        assert_eq!(names(&for_next_episode(&english_ready, Resolution::P1080, true)), ["S.S01E02.DKDUB.1080p-B"]);
        assert!(for_next_episode(&english_ready[..1], Resolution::P1080, true).is_empty(), "nothing Danish: what is ready will do");
    }

    #[test]
    fn once_per_title_and_a_daily_limit() {
        let mut memory = Memory::default();
        assert!(memory.claim("a".into(), 0, TITLE_PAUSE));
        assert!(!memory.claim("a".into(), TITLE_PAUSE - 1, TITLE_PAUSE));
        assert!(memory.claim("a".into(), TITLE_PAUSE, TITLE_PAUSE));
        let day: DateTime<Utc> = "2026-12-05T10:00:00Z".parse().unwrap();
        assert_eq!((0..LISTS_PER_DAY + 9).filter(|_| memory.within_day(Why::AdultList, day)).count(), LISTS_PER_DAY as usize);
        assert!(memory.within_day(Why::ChildList, day) && memory.within_day(Why::NextEpisode, day), "each has its own limit");
        assert!(!memory.within_day(Why::AdultList, "2026-12-05T22:59:00Z".parse().unwrap()));
        assert!(memory.within_day(Why::AdultList, "2026-12-05T23:00:00Z".parse().unwrap()), "a new day in Denmark");
    }
}
