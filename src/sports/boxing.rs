//! Boxing: there is no list of all fights, so they come from TheSportsDB a day
//! at a time, the last four months. The id is `boxing:<TheSportsDB's number>`.
//!
//! Most fights are never uploaded. The nightly job asks the indexers about
//! each fight and saves the answer; the menu only reads what is saved.
use std::{collections::BTreeMap, sync::LazyLock};

use anyhow::Result;
use chrono::{DateTime, Datelike, NaiveDate, TimeDelta, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Event, change, describe, first, one_line, sportsdb, year};
use crate::{
    app::App,
    catalog::data::Item,
    model::{Kind, Target},
    search,
};

const DAYS: &str = "sports:boxing";
const LEAGUE: &str = "4445";
/// How far back the menu goes.
const PERIOD: i64 = 120;
/// Asked again: results and pictures come late.
const RECENT: i64 = 3;
const LIMIT: usize = 80;
const NO_POSTER: &str = "https://r2.thesportsdb.com/images/media/league/poster/wow5br1784784356.jpg";

static FIGHT: LazyLock<Regex> = re!(r"(?i)\S\s+vs\.?\s+\S");

/// The same form as the old program saved.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fight {
    pub id: String,
    /// The local date of the fight.
    pub date: String,
    pub name: String,
    pub poster: String,
    pub background: String,
    pub description: String,
    pub venue: String,
    /// Uploads found when the indexers last were asked, at `checked`.
    pub streams: usize,
    pub checked: Option<DateTime<Utc>>,
    /// Nights in a row with no upload while an indexer was missing.
    pub unsure: u8,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Day {
    #[serde(deserialize_with = "list_or_null")]
    fights: Vec<Fight>,
    fetched: DateTime<Utc>,
    /// The last try failed; try again after this.
    retry: Option<DateTime<Utc>>,
}

fn list_or_null<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<Fight>, D::Error> {
    Ok(Option::deserialize(d)?.unwrap_or_default())
}

/// By UTC date, as TheSportsDB files them.
type Days = BTreeMap<String, Day>;

impl Fight {
    fn item(&self) -> Item {
        Item {
            id: format!("boxing:{}", self.id),
            r#type: "movie".into(),
            name: self.name.clone(),
            poster: first(&[&self.poster, NO_POSTER]).into(),
            background: self.background.clone(),
            release_info: year(&self.date).to_string(),
            genres: vec!["Boksning".into()],
            description: describe(&self.venue, &self.description),
            ..Default::default()
        }
    }

    fn event(self) -> Event {
        Event { item: self.item(), date: self.date, search_name: self.name }
    }

    /// Not asked about yet, or without uploads: again each night while the
    /// fight is new, since uploads come late, and then weekly.
    fn due(&self, now: DateTime<Utc>) -> bool {
        let Some(checked) = self.checked else { return true };
        let new = self.date.parse::<NaiveDate>().is_ok_and(|day| now.date_naive() - day < TimeDelta::days(14));
        self.streams == 0 && now - checked > if new { TimeDelta::hours(12) } else { TimeDelta::days(7) }
    }
}

fn day_name(now: DateTime<Utc>, back: i64) -> String {
    (now.date_naive() - TimeDelta::days(back)).to_string()
}

fn days(app: &App) -> Days {
    app.db.setting(DAYS).ok().flatten().unwrap_or_default()
}

/// The fights of the period that have been fought, newest first.
fn fought(app: &App, now: DateTime<Utc>) -> Vec<Fight> {
    let today = day_name(now, 0);
    let mut fights: Vec<Fight> =
        days(app).split_off(&day_name(now, PERIOD)).into_values().flat_map(|day| day.fights).filter(|fight| fight.date <= today).collect();
    fights.sort_by(|a, b| (&b.date, &b.id).cmp(&(&a.date, &a.id)));
    fights
}

/// A fight nobody has asked about yet is listed; one without uploads is not.
pub fn row(app: &App, now: DateTime<Utc>) -> Vec<Item> {
    sportsdb::wake(app);
    fought(app, now).iter().filter(|fight| fight.checked.is_none() || fight.streams > 0).take(LIMIT).map(Fight::item).collect()
}

pub fn event(app: &App, id: &str) -> Option<Event> {
    let id = id.strip_prefix("boxing:")?;
    days(app).into_values().flat_map(|day| day.fights).find(|fight| fight.id == id).map(Fight::event)
}

// ---- the fights ------------------------------------------------------------

/// The newest day to ask TheSportsDB about.
pub fn missing(app: &App, now: DateTime<Utc>) -> Option<String> {
    let days = days(app);
    (0..PERIOD).map(|back| (back, day_name(now, back))).find_map(|(back, date)| {
        let wanted = match days.get(&date) {
            None => true,
            Some(Day { retry: Some(retry), .. }) => *retry <= now,
            Some(day) => back < RECENT && now - day.fetched > TimeDelta::hours(12),
        };
        wanted.then_some(date)
    })
}

/// Fetches one day. False when none is missing.
pub async fn fill_one(app: &App, now: DateTime<Utc>) -> Result<bool> {
    let Some(date) = missing(app, now) else { return Ok(false) };
    let answer = sportsdb::day(app, LEAGUE, &date).await;
    if matches!(answer, Ok(None)) {
        return Ok(true); // refused; the same day again after the wait
    }
    change(app, DAYS, |days: &mut Days| {
        let day = days.entry(date.clone()).or_default();
        match &answer {
            Ok(events) => {
                let mut fights = parse_day(&date, events.as_deref().unwrap_or_default());
                for fight in &mut fights {
                    if let Some(old) = day.fights.iter().find(|old| old.id == fight.id) {
                        (fight.streams, fight.checked, fight.unsure) = (old.streams, old.checked, old.unsure);
                    }
                }
                *day = Day { fights, fetched: now, retry: None };
            }
            Err(_) => day.retry = Some(now + TimeDelta::hours(1)),
        }
        // Somebody may still open a fight from their history.
        days.retain(|date, _| *date >= day_name(now, 365));
    })?;
    answer.map(|_| true)
}

pub fn parse_day(date: &str, events: &[Value]) -> Vec<Fight> {
    let fight = |event: &Value| {
        let text = |key| sportsdb::text(event, key);
        let (id, name) = (text("idEvent"), one_line(text("strEvent")));
        let number = (1..=10).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit());
        if !number || !FIGHT.is_match(&name) || text("strPostponed").eq_ignore_ascii_case("yes") {
            return None;
        }
        let local = first(&[text("dateEventLocal"), text("dateEvent"), date]);
        let local = if local.len() == 10 && local.parse::<NaiveDate>().is_ok() { local } else { date };
        Some(Fight {
            id: id.into(),
            date: local.into(),
            name,
            poster: first(&[text("strPoster"), text("strThumb")]).into(),
            background: first(&[text("strFanart"), text("strThumb")]).into(),
            description: text("strDescriptionEN").into(),
            venue: sportsdb::place(event),
            ..Default::default()
        })
    };
    events.iter().filter_map(fight).collect()
}

// ---- is it uploaded? -------------------------------------------------------

/// Asks the indexers about the fights that are due, newest first, as a
/// background search. For the nightly job only: a menu on a TV never leads to
/// a request. Gives the number of fights asked about.
pub async fn check_uploads(app: &App) -> Result<u32> {
    let (mut asked, mut failures) = (0, 0);
    for fight in fought(app, Utc::now()).into_iter().filter(|fight| fight.due(Utc::now())) {
        let id = fight.id.clone();
        let target = Target { kind: Kind::Movie, id: format!("boxing:{id}"), season: 0, episode: 0 };
        match search::find(app, &target, &fight.event().title(), true).await {
            Ok(found) => {
                record(app, &id, found.candidates.len(), found.complete, Utc::now())?;
                (asked, failures) = (asked + 1, 0);
            }
            // Usually a daily limit that is used up. The fight stays unknown.
            Err(error) => {
                failures += 1;
                tracing::warn!(fight = id, "uploads not checked: {error:#}");
                if failures == 3 {
                    break;
                }
            }
        }
    }
    Ok(asked)
}

/// Saves how many uploads a fight has. "None" while an indexer was missing is
/// not certain, so the fight stays listed until the third such night: an
/// indexer that is gone for good must not keep every fight in the menu.
pub fn record(app: &App, id: &str, uploads: usize, complete: bool, now: DateTime<Utc>) -> Result<()> {
    change(app, DAYS, |days: &mut Days| {
        for fight in days.values_mut().flat_map(|day| &mut day.fights).filter(|fight| fight.id == id) {
            fight.unsure = if uploads == 0 && !complete { fight.unsure + 1 } else { 0 };
            if matches!(fight.unsure, 0 | 3..) {
                (fight.streams, fight.checked, fight.unsure) = (uploads, Some(now), 0);
            }
        }
    })
}

/// Days the old program saved. It wrote "never" as year 1.
pub fn import(app: &App, mut old: Days) -> Result<()> {
    for fight in old.values_mut().flat_map(|day| &mut day.fights) {
        fight.checked = fight.checked.filter(|at| at.year() > 2000);
    }
    change(app, DAYS, |days: &mut Days| {
        for (date, day) in old {
            days.entry(date).or_insert(day);
        }
    })
}
