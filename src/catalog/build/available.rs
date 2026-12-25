//! When a film could first be watched at home, for "Nye film" (`available_desc`).
//!
//! TMDB says where a film is offered today and sometimes the digital release
//! date, but not since when it has been offered. So each build writes down the
//! night a film first showed up, in `availability.json`.
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use anyhow::Result;
use chrono::{Days, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::title::{Title, day, sort_name, text};

const COUNTRIES: [&str; 2] = ["DK", "US"];
/// Older films are not followed: one that returns to a service is not new.
const WATCH_DAYS: i64 = 540;
/// Dates this long after the first release are reruns.
const RERUN_DAYS: i64 = 730;
/// An offer to buy this soon after the premiere is usually a pre-order.
const PREORDER_DAYS: i64 = 45;
const KEEP_DAYS: i64 = 400;
const CINEMA: [u64; 2] = [2, 3];
const DIGITAL: u64 = 4;
/// Digital, physical, TV.
const AT_HOME: [u64; 3] = [DIGITAL, 5, 6];

/// What TMDB says about a film's releases.
#[derive(Clone, Debug, Default)]
pub struct Home {
    /// Country, TMDB release type, day.
    dates: Vec<(String, u64, NaiveDate)>,
    /// Kinds of offer today: `flatrate`, `free`, `ads`, `rent`, `buy`.
    offers: BTreeMap<String, BTreeSet<String>>,
    providers_known: bool,
    released: Option<NaiveDate>,
}

struct Now {
    available: bool,
    exact: Option<NaiveDate>,
    upcoming: Option<NaiveDate>,
}

fn days(from: NaiveDate, to: NaiveDate) -> i64 {
    (to - from).num_days()
}

impl Home {
    pub fn read(d: &Value) -> Home {
        let mut home = Home { released: day(&d["release_date"]), ..Default::default() };
        for entry in d["release_dates"]["results"].as_array().into_iter().flatten() {
            for release in entry["release_dates"].as_array().into_iter().flatten() {
                if let (Some(day), Some(kind)) = (day(&release["release_date"]), release["type"].as_u64()) {
                    home.dates.push((text(&entry["iso_3166_1"]), kind, day));
                }
            }
        }
        if let Some(providers) = d["watch/providers"]["results"].as_object() {
            home.providers_known = !providers.is_empty();
            for country in COUNTRIES {
                let kinds = providers.get(country).and_then(Value::as_object).into_iter().flatten();
                let kinds = kinds.filter(|(kind, list)| *kind != "link" && list.as_array().is_some_and(|l| !l.is_empty()));
                home.offers.insert(country.into(), kinds.map(|(kind, _)| kind.clone()).collect());
            }
        }
        home
    }

    /// Days of these release types that are not reruns.
    fn first_releases<'a>(&'a self, country: Option<&'a str>, kinds: &'a [u64]) -> impl Iterator<Item = NaiveDate> + 'a {
        self.dates
            .iter()
            .filter(move |(c, kind, _)| country.is_none_or(|wanted| wanted == c) && kinds.contains(kind))
            .map(|(_, _, day)| *day)
            .filter(|day| self.released.is_none_or(|first| days(first, *day) <= RERUN_DAYS))
    }

    /// The premiere there (also one still ahead), else the first one anywhere.
    fn cinema(&self, country: &str) -> Option<NaiveDate> {
        self.first_releases(Some(country), &CINEMA).min().or_else(|| self.first_releases(None, &CINEMA).min())
    }

    fn now(&self, country: &str, today: NaiveDate) -> Now {
        let exact = self.first_releases(Some(country), &AT_HOME).filter(|day| *day <= today).min();
        let digital = self.dates.iter().filter(|(c, kind, day)| c == country && *kind == DIGITAL && *day > today);
        let upcoming = digital.map(|(_, _, day)| *day).min();
        let offered = |kind: &str| self.offers.get(country).is_some_and(|o| o.contains(kind));
        let available = if ["flatrate", "free", "ads", "rent"].into_iter().any(offered) {
            true
        } else if offered("buy") {
            let fresh = self.cinema(country).is_some_and(|c| days(c, today) < PREORDER_DAYS);
            exact.is_some() || !(upcoming.is_some() || fresh || self.released.is_some_and(|r| r > today))
        } else {
            exact.is_some()
        };
        Now { available, exact, upcoming }
    }

    /// Counted from the later of the first release and the Danish premiere, so
    /// a festival showing long before does not age the film.
    fn recent(&self, today: NaiveDate) -> bool {
        let premiere = self.first_releases(Some("DK"), &CINEMA).min();
        self.released.max(premiere).is_some_and(|day| days(day, today) <= WATCH_DAYS)
    }

    /// A guess: Danish films reach homes about ten weeks after the premiere,
    /// others about six; one without a premiere came out there directly.
    fn estimate(&self, country: &str, cap: NaiveDate) -> Option<NaiveDate> {
        let guess = match self.cinema(country) {
            Some(day) => day.checked_add_days(Days::new(if country == "DK" { 70 } else { 45 })).unwrap_or(NaiveDate::MAX),
            None => self.released?,
        };
        Some(guess.min(cap))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Since {
    since: NaiveDate,
    /// Already out the first night it was seen, so the day is only a limit.
    seed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    first: NaiveDate,
    #[serde(default)]
    seen: Option<NaiveDate>,
    /// None while the film cannot be watched at home yet. It never goes back
    /// to None: a film that leaves a service is still on Usenet.
    countries: BTreeMap<String, Option<Since>>,
}

pub struct Availability {
    today: NaiveDate,
    titles: BTreeMap<String, Entry>,
}

impl Availability {
    /// A missing or broken file must not stop the build; the days are guessed.
    pub fn load(path: &Path, today: NaiveDate) -> Availability {
        let saved = std::fs::read(path).ok().and_then(|raw| {
            let value = serde_json::from_slice::<Value>(&raw);
            value.inspect_err(|error| tracing::warn!(%error, "availability.json cannot be read; starting a new one")).ok()
        });
        let titles = saved.as_ref().and_then(|v| v["titles"].as_object()).into_iter().flatten();
        let titles = titles.filter_map(|(id, entry)| Some((id.clone(), serde_json::from_value(entry.clone()).ok()?))).collect();
        Availability { today, titles }
    }

    /// Notes which films are out tonight. False: nothing was noted, because
    /// the offers are missing and every film would look unavailable.
    pub fn observe<'a>(&mut self, titles: impl Iterator<Item = &'a Title>) -> bool {
        let recent: Vec<(&Title, &Home)> =
            titles.filter_map(|t| t.home.as_ref().map(|h| (t, h))).filter(|(_, h)| h.recent(self.today)).collect();
        let known = recent.iter().filter(|(_, h)| h.providers_known).count();
        if recent.len() >= 30 && known * 10 < recent.len() * 3 {
            return false;
        }
        for (title, home) in recent {
            let entry = self.titles.entry(title.imdb.clone());
            let entry = entry.or_insert_with(|| Entry { first: self.today, seen: None, countries: BTreeMap::new() });
            entry.seen = Some(self.today);
            for country in COUNTRIES {
                let seed = !entry.countries.contains_key(country);
                let since = entry.countries.entry(country.into()).or_default();
                if since.is_none() && home.now(country, self.today).available {
                    *since = Some(Since { since: self.today, seed });
                }
            }
        }
        true
    }

    /// (watchable at home, since when, known digital date ahead)
    fn country(&self, id: &str, home: &Home, country: &str) -> (bool, Option<NaiveDate>, Option<NaiveDate>) {
        if !home.recent(self.today) {
            return (true, home.estimate(country, self.today), None);
        }
        let now = home.now(country, self.today);
        let record = self.titles.get(id).and_then(|e| e.countries.get(country)).and_then(Option::as_ref);
        if !now.available && record.is_none() {
            return (false, None, now.upcoming);
        }
        let seen = record.filter(|r| !r.seed).map(|r| r.since);
        let known = now.exact.into_iter().chain(seen).min();
        (true, known.or_else(|| home.estimate(country, record.map_or(self.today, |r| r.since))), None)
    }

    /// Newest week at home first, the best known film first within a week;
    /// then those not out yet, soonest first.
    fn place(&self, t: &Title, countries: &[String]) -> (u8, i64, u32) {
        let Some(home) = &t.home else { return (2, 0, 0) };
        let danish = ["DK".to_string()];
        let countries = if countries.is_empty() { &danish } else { countries };
        let all: Vec<_> = countries.iter().map(|c| self.country(&t.imdb, home, c)).collect();
        if all.iter().any(|(available, ..)| *available) {
            let since = all.iter().filter_map(|(_, since, _)| *since).min();
            return (0, since.map_or(i64::MAX, |day| days(day, self.today).div_euclid(7)), t.best_votes());
        }
        (1, all.iter().filter_map(|(.., ahead)| *ahead).min().map_or(i64::MAX, |day| days(self.today, day)), 0)
    }

    /// Can it be watched at home yet, here or in the USA? A film only shown in
    /// cinemas has no good upload.
    pub fn at_home(&self, title: &Title) -> bool {
        title.home.as_ref().is_none_or(|home| COUNTRIES.iter().any(|country| self.country(&title.imdb, home, country).0))
    }

    pub fn compare(&self, a: &Title, b: &Title, countries: &[String]) -> Ordering {
        let ((rank_a, week_a, votes_a), (rank_b, week_b, votes_b)) = (self.place(a, countries), self.place(b, countries));
        (rank_a, week_a)
            .cmp(&(rank_b, week_b))
            .then(votes_b.cmp(&votes_a))
            .then(b.popularity.total_cmp(&a.popularity))
            .then_with(|| sort_name(a).cmp(&sort_name(b)))
    }

    pub fn save(&mut self, path: &Path) -> Result<()> {
        let today = self.today;
        self.titles.retain(|_, entry| days(entry.seen.unwrap_or(entry.first), today) <= KEEP_DAYS);
        super::write(path, &serde_json::to_vec(&serde_json::json!({ "updated": today, "titles": self.titles }))?)
    }
}

#[cfg(test)]
#[path = "available_tests.rs"]
mod tests;
