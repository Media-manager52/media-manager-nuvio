//! Which titles, in what order, how long, and what the last nights taught. Pure.
use std::{
    collections::{BTreeMap, HashSet},
    ops::Range,
};

use chrono::{DateTime, Duration, NaiveTime, TimeZone, Utc};
use chrono_tz::Europe::Copenhagen;
use serde::{Deserialize, Serialize};

use crate::{
    catalog::{
        data::Snapshot,
        settings::{Library, Row, Settings},
    },
    config::Indexer,
    indexers::budget::Usage,
    model::{Profile, Target},
};

/// Titles of each row that are on the screen before anybody scrolls.
const FIRST_SCREEN: usize = 8;
/// Of each front-page row, the titles made ready to start. In December 2026
/// half of what people opened was among these, and a fifth on the first screen.
pub(super) const PREPARED: usize = 20;
/// Of every row, the titles searched for ahead: three quarters of what people
/// opened.
const SEARCHED: usize = 100;
const NIGHT_ENDS_AT: u32 = 7;
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub target: Target,
    /// Kids: only measured Danish speech is good enough.
    pub profile: Profile,
    pub tonight: bool,
}

impl Job {
    pub fn danish(&self) -> bool {
        self.profile == Profile::Kids
    }

    pub fn key(&self) -> String {
        format!("{}{}", if self.danish() { "da " } else { "" }, self.target.stremio_id())
    }

    /// Somebody waits for these, and a new episode can be uploaded any day.
    pub fn longest_pause_days(&self) -> i64 {
        if self.tonight { 2 } else { 7 }
    }
}

/// The titles made ready to start: what is on the screen first.
pub fn parts(depth: usize) -> [Range<usize>; 2] {
    let first = depth.min(FIRST_SCREEN);
    [0..first, first..depth]
}

/// One part of the front-page rows. A series starts at its first episode. The teen section comes after the
/// children's and does not demand Danish speech.
pub fn front_page(settings: &Settings, snapshot: &Snapshot, profile: Profile, month: u32, part: &Range<usize>) -> Vec<Job> {
    let mut jobs = Vec::new();
    for teen in [false, true] {
        let profile = if teen { Profile::Teen } else { profile };
        for (library, row) in rows(settings, true, month).filter(|(l, _)| l.teen == teen) {
            jobs.extend(titles(snapshot, library, row, part.clone()).map(|target| Job { target, profile, tonight: false }));
        }
    }
    jobs
}

pub const SEARCH_PARTS: usize = 4;

/// Titles to have a fresh search answer for, the likeliest first.
pub fn to_search(settings: &Settings, snapshot: &Snapshot, month: u32) -> [Vec<Target>; SEARCH_PARTS] {
    [(true, 0..PREPARED), (false, 0..PREPARED), (true, PREPARED..SEARCHED), (false, PREPARED..SEARCHED)]
        .map(|(home, part)| rows(settings, home, month).flat_map(|(library, row)| titles(snapshot, library, row, part.clone())).collect())
}

/// The rows in use this month, on the front page or not.
fn rows(settings: &Settings, home: bool, month: u32) -> impl Iterator<Item = (&Library, &Row)> {
    let all = settings.libraries.iter().flat_map(|l| l.rows.iter().map(move |r| (l, r)));
    all.filter(move |(_, r)| {
        let on_front = r.home && (r.home_months.is_empty() || r.home_months.contains(&month));
        r.enabled && r.episodes.is_empty() && on_front == home
    })
}

fn titles<'a>(snapshot: &'a Snapshot, library: &'a Library, row: &Row, part: Range<usize>) -> impl Iterator<Item = Target> + 'a {
    let items = snapshot.catalogs.get(&row.id).map(Vec::as_slice).unwrap_or_default();
    items.iter().skip(part.start).take(part.len()).filter_map(|item| {
        let id = if library.r#type == "series" { format!("{}:1:1", item.id) } else { item.id.clone() };
        Target::parse(&library.r#type, &id)
    })
}

/// The first place counts. A series somebody is in the middle of is not also
/// prepared from its first episode. A title in both catalogs stays in both: when
/// no Danish speech is found, adults still get a file that starts at once.
pub fn each_once(jobs: Vec<Job>) -> Vec<Job> {
    let title = |job: &Job| (job.target.kind, job.target.id.clone());
    let tonight: HashSet<_> = jobs.iter().filter(|j| j.tonight).map(title).collect();
    let mut seen = HashSet::new();
    jobs.into_iter().filter(|j| (j.tonight || !tonight.contains(&title(j))) && seen.insert(j.key())).collect()
}

/// 07:00 in Denmark. A run that starts by day (the server was off at night)
/// gets two hours, so the other daily jobs are not held up.
pub fn end_time(start: DateTime<Utc>) -> i64 {
    let here = start.with_timezone(&Copenhagen);
    let morning = |date: chrono::NaiveDate| {
        let at = date.and_time(NaiveTime::from_hms_opt(NIGHT_ENDS_AT, 0, 0).unwrap_or_default());
        Copenhagen.from_local_datetime(&at).earliest().map(|at| at.with_timezone(&Utc))
    };
    [here.date_naive(), here.date_naive() + Duration::days(1)]
        .into_iter()
        .filter_map(morning)
        .find(|end| *end > start && *end - start <= Duration::hours(10))
        .unwrap_or(start + Duration::hours(2))
        .timestamp()
}

fn in_use<'a>(indexers: &'a [Indexer], usage: &'a [Usage]) -> impl Iterator<Item = (&'a Indexer, &'a Usage)> {
    indexers.iter().filter(|i| !i.disabled).filter_map(|i| usage.iter().find(|u| u.indexer == i.name).map(|u| (i, u)))
}

/// A search asks every indexer, so one used share of searches ends the night.
/// Used downloads end it when no indexer has any left.
pub fn budget_used(indexers: &[Indexer], usage: &[Usage]) -> Option<String> {
    if let Some((i, _)) = in_use(indexers, usage).find(|(_, u)| u.searches_kept && !u.people_only) {
        return Some(format!("Resten af dagens søgninger hos {} er gemt til seerne", i.name));
    }
    let active = indexers.iter().filter(|i| !i.disabled).count();
    let empty = in_use(indexers, usage).filter(|(_, u)| u.grabs_kept).count();
    (active > 0 && empty == active).then(|| "Resten af dagens hentninger er gemt til seerne".into())
}

/// Can titles be searched for ahead now? Not while an indexer is only pausing
/// for a while, because the answers would miss its uploads. One that is away
/// for longer, or fails again and again, is not waited for.
pub fn may_search_ahead(indexers: &[Indexer], usage: &[Usage], now: i64) -> bool {
    let away = |u: &Usage| u.no_searches_until.map_or(0, |until| (until - now).max(0));
    let mut any = false;
    for (_, u) in in_use(indexers, usage).filter(|(_, u)| !u.people_only) {
        if u.searches_ahead_kept || !u.failing && (1..=HOUR).contains(&away(u)) {
            return false;
        }
        any = any || away(u) == 0;
    }
    any
}

/// Indexers nothing may be fetched from right now.
pub fn held_back(indexers: &[Indexer], usage: &[Usage], now: i64) -> HashSet<String> {
    in_use(indexers, usage)
        .filter(|(_, u)| u.grabs_kept || u.cooling_down_until.is_some_and(|at| at > now))
        .map(|(i, _)| i.name.clone())
        .collect()
}

/// What earlier nights learned about a title that is still not ready.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    pub nights: u32,
    pub until: i64,
    pub reason: String,
    /// Uploads that failed, and when they may be tried again.
    pub uploads: BTreeMap<String, i64>,
}

impl Note {
    /// One, two, four and then seven days. Four hours less, so a night that
    /// starts a little earlier is not a night lost.
    pub fn failed(&mut self, reason: &str, now: i64, longest_days: i64) {
        let days = (1_i64 << self.nights.min(5)).min(longest_days);
        self.nights = self.nights.saturating_add(1);
        self.until = now + days * DAY - 4 * HOUR;
        self.reason = reason.into();
    }

    pub fn skip_upload(&mut self, upload: String, now: i64, days: i64) {
        self.uploads.insert(upload, now + days * DAY - 4 * HOUR);
    }

    pub fn skipped_uploads(&self, now: i64) -> HashSet<String> {
        self.uploads.iter().filter(|(_, until)| **until > now).map(|(upload, _)| upload.clone()).collect()
    }

    pub fn worth_keeping(&self, now: i64) -> bool {
        self.until + 14 * DAY > now || self.uploads.values().any(|until| *until > now)
    }
}

pub fn forget_old(notes: &mut BTreeMap<String, Note>, now: i64) {
    notes.retain(|_, note| {
        note.uploads.retain(|_, until| *until > now);
        note.worth_keeping(now)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{data::Item, settings};

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn ids(jobs: &[Job]) -> Vec<String> {
        jobs.iter().map(Job::key).collect()
    }

    fn job(kind: &str, id: &str, profile: Profile, tonight: bool) -> Job {
        Job { target: Target::parse(kind, id).unwrap(), profile, tonight }
    }

    #[test]
    fn front_page_rows_of_todays_settings() {
        let items = |prefix: u32| (0..20).map(|n| Item { id: format!("tt{prefix}{n:02}"), ..Default::default() }).collect::<Vec<_>>();
        let rows = ["kids-film-populaere", "kids-serier-populaere", "kids-jul-populaere", "unge-film-populaere", "not-on-the-front-page"];
        let catalogs = rows.iter().zip(1..).map(|(row, n)| (row.to_string(), items(n))).collect();
        let snapshot = Snapshot { catalogs, ..Default::default() };
        let settings = settings::load("assets/catalogs-kids.json".as_ref()).unwrap();
        let january = front_page(&settings, &snapshot, Profile::Kids, 1, &parts(PREPARED)[0]);
        assert_eq!(january.len(), 3 * FIRST_SCREEN);
        assert_eq!(january[0].key(), "da tt100");
        assert!(ids(&january).contains(&"da tt200:1:1".to_string()));
        assert_eq!(january.last().unwrap().key(), "tt407", "the teen section is last and takes any speech");
        assert_eq!(
            front_page(&settings, &snapshot, Profile::Kids, 12, &parts(PREPARED)[0]).len(),
            4 * FIRST_SCREEN,
            "Christmas rows in December"
        );
        let second = front_page(&settings, &snapshot, Profile::Kids, 1, &parts(PREPARED)[1]);
        assert_eq!((second.len(), second[0].key().as_str()), (3 * (PREPARED - FIRST_SCREEN), "da tt108"));
        let [front, others, front_rest, others_rest] = to_search(&settings, &snapshot, 1).map(|t| t.len());
        assert_eq!((front, others, front_rest, others_rest), (3 * PREPARED, PREPARED, 0, 0), "the Christmas row is not on the front page");
    }

    #[test]
    fn each_title_once_and_tonight_first() {
        let jobs = vec![
            job("series", "tt1:2:5", Profile::Main, true),
            job("series", "tt1:3:1", Profile::Main, true),
            job("series", "tt1:2:5", Profile::Main, true),
            job("series", "tt1:1:1", Profile::Kids, false),
            job("movie", "tt2", Profile::Kids, false),
            job("movie", "tt2", Profile::Main, false),
            job("movie", "tt2", Profile::Teen, false),
        ];
        assert_eq!(ids(&each_once(jobs)), ["tt1:2:5", "tt1:3:1", "da tt2", "tt2"]);
    }

    #[test]
    fn the_night_ends_in_the_morning() {
        for (start, end) in [
            ("2026-12-23T03:15:00Z", "2026-12-23T06:00:00Z"),
            ("2026-12-22T22:00:00Z", "2026-12-23T06:00:00Z"),
            ("2026-07-01T02:15:00Z", "2026-07-01T05:00:00Z"),
            // The clock changes this night.
            ("2027-03-28T00:30:00Z", "2027-03-28T05:00:00Z"),
            ("2026-12-23T06:00:00Z", "2026-12-23T08:00:00Z"),
            ("2026-12-23T11:00:00Z", "2026-12-23T13:00:00Z"),
        ] {
            assert_eq!(end_time(at(start)), at(end).timestamp(), "{start}");
        }
    }

    #[test]
    fn what_is_kept_for_people() {
        let mut indexers = ["A", "B"].map(|name| Indexer { name: name.into(), ..Default::default() });
        let used = |name: &str, searches_kept, grabs_kept| Usage { indexer: name.into(), searches_kept, grabs_kept, ..Default::default() };
        assert_eq!(budget_used(&indexers, &[used("A", false, false), used("B", false, true)]), None);
        assert!(budget_used(&indexers, &[used("A", true, false)]).unwrap().contains("hos A"));
        assert_eq!(held_back(&indexers, &[used("A", false, true), used("B", false, false)], 0), HashSet::from(["A".to_string()]));
        assert!(budget_used(&indexers, &[used("A", false, true), used("B", false, true)]).is_some());
        indexers[0].disabled = true;
        assert_eq!(budget_used(&indexers, &[used("A", true, true)]), None);
        let pausing = Usage { cooling_down_until: Some(50), ..used("B", false, false) };
        assert_eq!(held_back(&indexers, std::slice::from_ref(&pausing), 49).len(), 1);
        assert!(held_back(&indexers, &[pausing], 50).is_empty());
        assert_eq!(budget_used(&[], &[]), None);
    }

    #[test]
    fn when_to_search_ahead() {
        let indexers = ["A", "B"].map(|name| Indexer { name: name.into(), ..Default::default() });
        let usage = |name: &str, until: Option<i64>| Usage { indexer: name.into(), no_searches_until: until, ..Default::default() };
        for (a, b, want) in [
            (None, None, true),
            (None, Some(50), false),
            (None, Some(2 * HOUR), true),
            (Some(2 * HOUR), Some(2 * HOUR), false),
            (Some(-5), None, true),
        ] {
            assert_eq!(may_search_ahead(&indexers, &[usage("A", a), usage("B", b)], 0), want, "{a:?} {b:?}");
        }
        assert!(!may_search_ahead(&indexers, &[usage("A", None), Usage { searches_ahead_kept: true, ..usage("B", None) }], 0));
        assert!(!may_search_ahead(&[], &[], 0));
        let small = Usage { searches_ahead_kept: true, people_only: true, ..usage("B", Some(50)) };
        assert!(may_search_ahead(&indexers, &[usage("A", None), small], 0), "a free account does not stop the rest");
        let failing = Usage { failing: true, ..usage("B", Some(50)) };
        assert!(may_search_ahead(&indexers, &[usage("A", None), failing], 0), "one broken key does not stop the rest");
    }

    #[test]
    fn the_pause_grows_and_is_forgotten() {
        let mut note = Note::default();
        let days = |note: &mut Note, longest| {
            note.failed("x", 0, longest);
            (note.until + 4 * HOUR) / DAY
        };
        assert_eq!([1; 6].map(|_| days(&mut note, 7)), [1, 2, 4, 7, 7, 7]);
        assert_eq!(days(&mut note, 2), 2, "an episode somebody waits for");
        note.skip_upload("a".into(), 0, 7);
        assert_eq!(note.skipped_uploads(0).len(), 1);
        assert!(note.skipped_uploads(7 * DAY).is_empty());
        let mut notes = BTreeMap::from([("t".to_string(), note)]);
        forget_old(&mut notes, 10 * DAY);
        assert!(notes["t"].uploads.is_empty() && notes["t"].nights == 7);
        forget_old(&mut notes, 20 * DAY);
        assert!(notes.is_empty());
        assert!(!Note::default().worth_keeping(20 * DAY), "nothing learned");
    }
}
