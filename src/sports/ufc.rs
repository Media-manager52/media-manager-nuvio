//! UFC: every card from Wikipedia's "List of UFC events", pictures and text
//! from TheSportsDB. TMDB had 26 cards when this was written; Wikipedia has
//! them all within hours. The id is `ufc:<date>`.
use std::{
    collections::{BTreeMap, HashSet},
    sync::LazyLock,
};

use anyhow::Result;
use chrono::{DateTime, Days, NaiveDate, TimeDelta, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Event, american_date, change, describe, first, kept, one_line, saved, sportsdb, wiki_link, wikitext, year};
use crate::{app::App, catalog::data::Item};

const LIST: &str = "sports:ufc";
const ART: &str = "sports:ufc-art";
const LEAGUE: &str = "4443";
const BIG_CARDS: usize = 40;
const FIGHT_NIGHTS: usize = 60;
const NO_POSTER: &str = "https://r2.thesportsdb.com/images/media/league/badge/bewnz31717531281.png";

static DATE: LazyLock<Regex> = re!(r"\{\{dts\|([0-9]{4})\|([A-Za-z]+|[0-9]{1,2})\|([0-9]{1,2})\}\}");
static MARKUP: LazyLock<Regex> = re!(r"\{\{[^}]*\}\}|<ref[^>]*/>|<ref.*?</ref>|'''?");
static FIGHT_NIGHT: LazyLock<Regex> = re!(r"(?i)^UFC\s+(?:Fight\s+Night|on\s+(?:ESPN|ABC|FOX|FX|Fuel|Versus))\b");
static NUMBER: LazyLock<Regex> = re!(r"(?i)^UFC\s+Fight\s+Night\s+([0-9]{1,3})\b");
static NO_NUMBER: LazyLock<Regex> = re!(r"(?i)^UFC\s+Fight\s+Night\s*:\s*");
static WORD: LazyLock<Regex> = re!(r"[\p{L}0-9]+");

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    /// The local date as Wikipedia lists it.
    pub date: String,
    /// `UFC 334: Gane vs. Hokit`, `UFC Fight Night: Procházka vs. Stirling`
    pub name: String,
}

/// What TheSportsDB knows about a card; the same form as the old program saved.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Art {
    /// `UFC Fight Night 294 Procházka vs Stirling`
    event: String,
    poster: String,
    background: String,
    description: String,
    venue: String,
    /// Ask again after this.
    until: DateTime<Utc>,
}

type Arts = BTreeMap<String, Art>;

impl Card {
    fn fight_night(&self) -> bool {
        FIGHT_NIGHT.is_match(&self.name)
    }

    /// Wikipedia's name with the Fight Night number TheSportsDB knows.
    fn shown_name(&self, art: &Art) -> String {
        match (NUMBER.captures(&art.event), NO_NUMBER.find(&self.name)) {
            (Some(number), Some(start)) => format!("UFC Fight Night {}: {}", &number[1], &self.name[start.end()..]),
            _ => self.name.clone(),
        }
    }

    fn item(&self, art: &Art) -> Item {
        Item {
            id: format!("ufc:{}", self.date),
            r#type: "movie".into(),
            name: self.shown_name(art),
            poster: first(&[&art.poster, NO_POSTER]).into(),
            background: art.background.clone(),
            release_info: year(&self.date).to_string(),
            genres: vec!["UFC".into()],
            description: describe(&art.venue, &art.description),
            ..Default::default()
        }
    }
}

/// The tables "Scheduled events" and "Past events", newest first.
pub fn parse(wikitext: &str) -> Vec<Card> {
    let mut seen = HashSet::new();
    let mut cards = Vec::new();
    for section in ["==Scheduled events==", "==Past events=="] {
        let Some(start) = wikitext.find(section) else { continue };
        let table = wikitext[start..].split("\n|}").next().unwrap_or("");
        for row in table.split("\n|-").skip(1) {
            // Two cards on one day last happened in 2014; keep the first.
            if let Some(card) = parse_row(row).filter(|card| seen.insert(card.date.clone())) {
                cards.push(card);
            }
        }
    }
    cards.sort_by(|a, b| b.date.cmp(&a.date));
    cards
}

fn parse_row(row: &str) -> Option<Card> {
    let date = DATE.captures(row)?;
    let text = format!("{} {} {}", &date[1], &date[2], &date[3]);
    let date = NaiveDate::parse_from_str(&text, "%Y %B %d").or_else(|_| NaiveDate::parse_from_str(&text, "%Y %m %d")).ok()?;
    row.lines().filter(|line| line.starts_with('|') && !DATE.is_match(line)).find_map(|line| {
        let plain = MARKUP.replace_all(line, "");
        let name = one_line(&wiki_link(line).unwrap_or(plain.trim_start_matches('|')).replace("&nbsp;", " "));
        let ours = name.to_uppercase().starts_with("UFC") && name.len() <= 120;
        ours.then(|| Card { date: date.to_string(), name })
    })
}

async fn cards(app: &App) -> Vec<Card> {
    kept(app, LIST, |app, _| async move { Ok(parse(&wikitext(&app, "List_of_UFC_events").await?)) }).await
}

fn arts(app: &App) -> Arts {
    app.db.setting(ART).ok().flatten().unwrap_or_default()
}

/// The cards of one row: held already, newest first.
fn listed(cards: &[Card], fight_nights: bool, now: DateTime<Utc>) -> impl Iterator<Item = &Card> {
    let today = american_date(now);
    let limit = if fight_nights { FIGHT_NIGHTS } else { BIG_CARDS };
    cards.iter().filter(move |c| c.date <= today && c.fight_night() == fight_nights).take(limit)
}

pub async fn row(app: &App, fight_nights: bool, now: DateTime<Utc>) -> Vec<Item> {
    let cards = cards(app).await;
    sportsdb::wake(app);
    let arts = arts(app);
    let none = Art::default();
    listed(&cards, fight_nights, now).map(|card| card.item(arts.get(&card.date).unwrap_or(&none))).collect()
}

/// Uploads carry the fighters more often than the Fight Night number, so the
/// search gets Wikipedia's name.
pub async fn event(app: &App, id: &str) -> Option<Event> {
    let date = id.strip_prefix("ufc:")?;
    let card = cards(app).await.into_iter().find(|card| card.date == date)?;
    let item = card.item(&arts(app).remove(date).unwrap_or_default());
    Some(Event { item, date: card.date, search_name: card.name })
}

// ---- pictures --------------------------------------------------------------

/// The newest card in the menus that has no picture yet or an old answer.
pub fn missing(app: &App, now: DateTime<Utc>) -> Option<Card> {
    let (cards, arts) = (saved::<Card>(app, LIST).list, arts(app));
    let mut wanted: Vec<&Card> = [false, true].iter().flat_map(|nights| listed(&cards, *nights, now)).collect();
    wanted.sort_by(|a, b| b.date.cmp(&a.date));
    wanted.into_iter().find(|card| arts.get(&card.date).is_none_or(|art| art.until <= now)).cloned()
}

/// Looks one card up. False when none is missing.
pub async fn fill_one(app: &App, now: DateTime<Utc>) -> Result<bool> {
    let Some(card) = missing(app, now) else { return Ok(false) };
    let found = look_up(app, &card).await;
    if matches!(found, Ok(None)) {
        return Ok(true); // refused; the same card again after the wait
    }
    let day: NaiveDate = card.date.parse()?;
    // Pictures of a new card come later.
    let new = now.date_naive() - day < TimeDelta::days(14);
    let days = |n| TimeDelta::days(if new { 1 } else { n });
    change(app, ART, |arts: &mut Arts| {
        let art = arts.entry(card.date.clone()).or_default();
        art.until = match &found {
            Ok(Some(Some(fresh))) => {
                *art = fresh.clone();
                now + days(30)
            }
            // Not there (yet). What it had before stays.
            Ok(_) => now + days(7),
            Err(_) => now + TimeDelta::hours(1),
        };
    })?;
    found.map(|_| true)
}

/// TheSportsDB files cards by UTC date, so an American evening is often on
/// the next day. None: refused. Some(None): not there.
async fn look_up(app: &App, card: &Card) -> Result<Option<Option<Art>>> {
    let day: NaiveDate = card.date.parse()?;
    for date in [Some(day), day.checked_add_days(Days::new(1)), day.checked_sub_days(Days::new(1))].into_iter().flatten() {
        let Some(events) = sportsdb::day(app, LEAGUE, &date.to_string()).await? else { return Ok(None) };
        if let Some(art) = best(card, &events, date == day) {
            return Ok(Some(Some(art)));
        }
    }
    Ok(Some(None))
}

/// The event that shares most words with the card. Another day's event must
/// name the same fighters or the same number.
pub fn best(card: &Card, events: &[Value], same_day: bool) -> Option<Art> {
    // The first one wins when two share as many words.
    let (score, event) =
        events.iter().rev().map(|e| (shared_words(&card.name, sportsdb::text(e, "strEvent")), e)).max_by_key(|(n, _)| *n)?;
    let text = |key| sportsdb::text(event, key);
    (same_day || score > 0).then(|| Art {
        event: text("strEvent").into(),
        poster: first(&[text("strPoster"), text("strThumb")]).into(),
        background: first(&[text("strFanart"), text("strThumb")]).into(),
        description: text("strDescriptionEN").into(),
        venue: sportsdb::place(event),
        until: DateTime::default(),
    })
}

fn shared_words(a: &str, b: &str) -> usize {
    let words = |text: &str| WORD.find_iter(&text.to_lowercase()).map(|m| m.as_str().to_string()).collect::<HashSet<_>>();
    let common = ["ufc", "fight", "night", "vs", "on", "espn", "abc", "fox"];
    words(a).intersection(&words(b)).filter(|word| !common.contains(&word.as_str())).count()
}

/// Pictures the old program saved. Those found since are kept.
pub fn import(app: &App, old: Arts) -> Result<()> {
    change(app, ART, |arts: &mut Arts| {
        for (date, art) in old {
            arts.entry(date).or_insert(art);
        }
    })
}
