//! Which titles, in what order, how long, and what the last nights taught. Pure.
use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Duration, NaiveTime, TimeZone, Utc};
use chrono_tz::Europe::Copenhagen;
use serde::{Deserialize, Serialize};

use crate::{
    catalog::{data::Snapshot, settings::Settings},
    config::Indexer,
    indexers::budget::Usage,
    model::{Kind, Profile, Target},
};

/// Titles of each row that are on the screen before anybody scrolls.
const FIRST_SCREEN: usize = 8;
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

/// The first titles of the front-page rows. A series starts at its first
/// episode. The teen section comes last and does not demand Danish speech.
pub fn front_page(settings: &Settings, snapshot: &Snapshot, profile: Profile, month: u32) -> Vec<Job> {
    let mut jobs = Vec::new();
    for teen in [false, true] {
        for library in settings.libraries.iter().filter(|l| l.teen == teen) {
            let rows = library
                .rows
                .iter()
                .filter(|r| r.enabled && r.home && r.episodes.is_empty() && (r.home_months.is_empty() || r.home_months.contains(&month)));
            for item in rows.filter_map(|r| snapshot.catalogs.get(&r.id)).flat_map(|items| items.iter().take(FIRST_SCREEN)) {
                let id = if library.r#type == "series" { format!("{}:1:1", item.id) } else { item.id.clone() };
                if let Some(target) = Target::parse(&library.r#type, &id) {
                    jobs.push(Job { target, profile: if teen { Profile::Teen } else { profile }, tonight: false });
                }
            }
        }
    }
    jobs
}

/// The first place counts. A series somebody is in the middle of is not also
/// prepared from its first episode, and a children's title is not done twice.
pub fn each_once(jobs: Vec<Job>) -> Vec<Job> {
    let mut seen: HashSet<(Kind, String)> = HashSet::new();
    let tonight: HashSet<_> = jobs.iter().filter(|j| j.tonight).map(|j| j.target.clone()).collect();
    let mut done = HashSet::new();
    jobs.into_iter()
        .filter(|job| {
            let title = (job.target.kind, job.target.id.clone());
            // Two people can be at different episodes of one series.
            let new = if job.tonight && tonight.contains(&job.target) { done.insert(job.target.clone()) } else { !seen.contains(&title) };
            seen.insert(title);
            new
        })
        .collect()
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

/// A quarter of each daily limit is for people. 0: no limit known.
fn share_used(used: u32, limit: u32) -> bool {
    limit > 0 && u64::from(limit.saturating_sub(used)) * 4 <= u64::from(limit)
}

fn in_use<'a>(indexers: &'a [Indexer], usage: &'a [Usage]) -> impl Iterator<Item = (&'a Indexer, &'a Usage)> {
    indexers.iter().filter(|i| !i.disabled).filter_map(|i| usage.iter().find(|u| u.indexer == i.name).map(|u| (i, u)))
}

/// A search asks every indexer, so one used share of searches ends the night.
/// Used downloads end it when no indexer has any left.
pub fn budget_used(indexers: &[Indexer], usage: &[Usage]) -> Option<String> {
    if let Some((i, _)) = in_use(indexers, usage).find(|(i, u)| share_used(u.searches_today, i.searches_per_day)) {
        return Some(format!("Resten af dagens søgninger hos {} er gemt til seerne", i.name));
    }
    let active = indexers.iter().filter(|i| !i.disabled).count();
    let empty = in_use(indexers, usage).filter(|(i, u)| share_used(u.grabs_today, i.grabs_per_day)).count();
    (active > 0 && empty == active).then(|| "Resten af dagens hentninger er gemt til seerne".into())
}

/// Indexers nothing may be fetched from right now.
pub fn held_back(indexers: &[Indexer], usage: &[Usage], now: i64) -> HashSet<String> {
    in_use(indexers, usage)
        .filter(|(i, u)| share_used(u.grabs_today, i.grabs_per_day) || u.cooling_down_until.is_some_and(|at| at > now))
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
        let january = front_page(&settings, &snapshot, Profile::Kids, 1);
        assert_eq!(january.len(), 3 * FIRST_SCREEN);
        assert_eq!(january[0].key(), "da tt100");
        assert!(ids(&january).contains(&"da tt200:1:1".to_string()));
        assert_eq!(january.last().unwrap().key(), "tt407", "the teen section is last and takes any speech");
        assert_eq!(front_page(&settings, &snapshot, Profile::Kids, 12).len(), 4 * FIRST_SCREEN, "Christmas rows in December");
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
        ];
        assert_eq!(ids(&each_once(jobs)), ["tt1:2:5", "tt1:3:1", "da tt2"]);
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
    fn a_quarter_of_each_limit_is_for_people() {
        let indexer = |name: &str, searches, grabs| Indexer {
            name: name.into(),
            searches_per_day: searches,
            grabs_per_day: grabs,
            ..Default::default()
        };
        let used = |name: &str, searches, grabs| Usage {
            indexer: name.into(),
            searches_today: searches,
            grabs_today: grabs,
            ..Default::default()
        };
        let mut indexers = vec![indexer("A", 100, 20), indexer("B", 0, 10)];
        assert_eq!(budget_used(&indexers, &[used("A", 74, 0), used("B", 9000, 0)]), None);
        assert!(budget_used(&indexers, &[used("A", 75, 0)]).unwrap().contains("hos A"));
        let usage = [used("A", 0, 15), used("B", 0, 7)];
        assert_eq!(budget_used(&indexers, &usage), None);
        assert_eq!(held_back(&indexers, &usage, 0), HashSet::from(["A".to_string()]));
        assert!(budget_used(&indexers, &[used("A", 0, 15), used("B", 0, 8)]).is_some());
        indexers[0].disabled = true;
        assert_eq!(budget_used(&indexers, &[used("A", 100, 20)]), None);
        let pausing = Usage { cooling_down_until: Some(50), ..used("B", 0, 0) };
        assert_eq!(held_back(&indexers, std::slice::from_ref(&pausing), 49).len(), 1);
        assert!(held_back(&indexers, &[pausing], 50).is_empty());
        assert_eq!(budget_used(&[], &[]), None);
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
