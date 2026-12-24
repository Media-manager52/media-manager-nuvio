//! Sports uploads carry no ids and other names than the title: wrestling is
//! named by air date, UFC by card number or fighters, boxing by fighters.
use std::sync::LazyLock;

use chrono::{DateTime, Datelike, NaiveDate};
use regex::Regex;

use super::title::{dates, is_year, spellings};
use crate::model::{Kind, NameFacts, Target, Title};

/// None when the ordinary film or episode rules decide.
pub fn matches(target: &Target, title: &Title, names: &[&str], words: &[String], facts: &NameFacts) -> Option<bool> {
    if target.kind == Kind::Series {
        return weekly_show(title, names, words, facts);
    }
    // `wwe:2026-05-23-2` is the second event that day. A fight has a number
    // instead of a date (`boxing:3002`), and its day is in the title.
    let day = target.id.split(':').find_map(|part| part.get(..10)?.parse::<NaiveDate>().ok());
    let day = day.or_else(|| {
        Some(DateTime::parse_from_rfc3339(title.aired_at.as_deref().filter(|_| target.is_event())?.trim()).ok()?.to_utc().date_naive())
    });
    if target.id.starts_with("boxing:") {
        return Some(day.is_some_and(|day| boxing(day, names, words, facts)));
    }
    // WWE holds several events of the same name in a year.
    if let (Some(day), Some((_, uploaded))) = (day, dates(words).first())
        && !near(*uploaded, day)
    {
        return Some(false);
    }
    if let Some(card) = names.iter().find_map(|name| Card::parse(name)) {
        return Some(card.matches(words) && !extra(words));
    }
    (names.iter().any(|name| is_event(name)) && extra(words)).then_some(false)
}

fn near(uploaded: NaiveDate, day: NaiveDate) -> bool {
    (uploaded - day).num_days().abs() <= 1 // Time zones.
}

fn is_event(name: &str) -> bool {
    static EVENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:WWE|AEW|NXT|TNA|ROH|NJPW|UFC|Bellator|PFL)\b").unwrap());
    EVENT.is_match(name)
}

/// The separate shows around an event. `PPV.with.Zero.Hour` is the whole event.
fn extra(words: &[String]) -> bool {
    static WHOLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" with (?:the )?(?:zero ?hour|buy ?in|pre ?show|kick ?off)").unwrap());
    static EXTRA: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?:^| )(?:(?:pre|post) ?show|kick ?off|zero ?hour|buy ?in|countdown|embedded|vlog|press ?conference|weigh ?ins?|media ?day)(?: |$)",
        )
        .unwrap()
    });
    EXTRA.is_match(&WHOLE.replace_all(&words.join(" "), " "))
}

/// A weekly wrestling show named by date (`WWE.SmackDown.2026.11.27`). Uploads
/// shorten the name, so its first and last word must frame what stands before
/// the date, with at most one unknown word between.
fn weekly_show(title: &Title, names: &[&str], words: &[String], facts: &NameFacts) -> Option<bool> {
    // The library may know WWE Raw only as "Raw"; another name says WWE.
    let name = names.iter().find(|name| is_event(name))?;
    let [(at, date)] = dates(words)[..] else { return None };
    let Some(aired) = title.aired_at.as_deref().and_then(|day| DateTime::parse_from_rfc3339(day.trim()).ok()) else {
        // Indexers count these seasons from another year, so their own number
        // for a dated upload is the wrong episode.
        return facts.seasons.is_empty().then_some(false);
    };
    // SmackDown on Friday night is 04:00 UTC on Saturday and is named by the
    // Friday. An air time known only as a date arrives as midnight UTC.
    let eastern = aired.with_timezone(&chrono_tz::America::New_York).date_naive();
    if (date != eastern && date != aired.to_utc().date_naive()) || extra(&words[at + 3..]) {
        return Some(false);
    }
    let shown = &words[..at];
    Some(spellings(name).iter().any(|full| {
        shown.first() == full.first() && shown.last() == full.last() && shown.iter().filter(|word| !full.contains(word)).count() <= 1
    }))
}

/// Both surnames, each in every spelling. "Rosas Jr." is Rosas and the 2 in
/// "Van vs. Pantoja 2" is the rematch.
fn fighters(name: &str) -> Option<[Vec<String>; 2]> {
    static FIGHT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:[^:]*:\s*)?(.+?)\s+vs\.?\s+(.+?)\s*$").unwrap());
    let suffix = |w: &String| matches!(w.as_str(), "jr" | "sr" | "ii" | "iii" | "iv") || w.bytes().all(|b| b.is_ascii_digit());
    let surname = |text: &str| -> Vec<String> { spellings(text).iter().filter_map(|w| w.iter().rfind(|w| !suffix(w)).cloned()).collect() };
    let found = FIGHT.captures(name)?;
    let (a, b) = (surname(&found[1]), surname(&found[2]));
    (!a.is_empty() && !b.is_empty() && a != b).then_some([a, b])
}

fn boxing(day: NaiveDate, names: &[&str], words: &[String], facts: &NameFacts) -> bool {
    // A TV episode can be called "Flores vs. Flores".
    if !facts.episodes.is_empty() || extra(words) {
        return false;
    }
    let Some([a, b]) = names.iter().find_map(|name| fighters(name)) else { return false };
    let place = |surname: &[String]| words.iter().position(|w| surname.contains(w));
    let (Some(a), Some(b), Some(vs)) = (place(&a), place(&b), words.iter().position(|w| w == "vs")) else { return false };
    if vs < a.min(b) || vs > a.max(b) {
        return false;
    }
    if let Some((_, uploaded)) = dates(words).first() {
        return near(*uploaded, day);
    }
    // Some series number their cards instead (`Zuffa.Boxing.13`): then both
    // fighters are enough.
    let mut years = words.iter().filter(|w| is_year(w)).peekable();
    years.peek().is_none() || years.any(|year| *year == day.year().to_string())
}

/// How uploads name a UFC event: UFC.322.Prelims, UFC.Fight.Night.293.A.vs.B,
/// UFC.on.ESPN.70.A.vs.B or UFC.Freedom.250.
#[derive(Debug, PartialEq)]
enum Card {
    /// The first words of every upload: `ufc 322`, `ufc fight night 7`, `ufc freedom 250`.
    Named(Vec<String>),
    /// A Fight Night without a number, perhaps named after its broadcaster.
    Fighters { network: Option<String>, surnames: [Vec<String>; 2] },
}

impl Card {
    fn parse(name: &str) -> Option<Card> {
        let words = spellings(name).pop()?;
        let word = |i: usize| words.get(i).map_or("", String::as_str);
        let number = |i: usize| (1..=3).contains(&word(i).len()) && word(i).parse::<u16>().is_ok_and(|n| n > 0);
        if word(0) != "ufc" {
            return None;
        }
        let night = word(1) == "fight" && word(2) == "night";
        if number(1) || night && number(3) {
            return Some(Card::Named(words[..if night { 4 } else { 2 }].to_vec()));
        }
        let network = (word(1) == "on" && matches!(word(2), "espn" | "abc" | "fox")).then(|| word(2).to_string());
        if night || network.is_some() {
            return Some(Card::Fighters { network, surnames: fighters(name)? });
        }
        let special = spellings(name.split(':').next()?).pop()?;
        (3..=6).contains(&special.len()).then_some(Card::Named(special))
    }

    /// Any part of the card counts: main card, prelims, early prelims.
    fn matches(&self, words: &[String]) -> bool {
        match self {
            Card::Named(start) => words.starts_with(start),
            Card::Fighters { network, surnames } => {
                let [ufc, kind, place, rest @ ..] = words else { return false };
                let night = kind == "fight" && place == "night" || kind == "on" && network.as_ref() == Some(place);
                ufc == "ufc" && night && surnames.iter().all(|surname| rest.iter().any(|w| surname.contains(w)))
            }
        }
    }
}
