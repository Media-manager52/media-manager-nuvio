//! Which searches to send for a title. Pure.
use std::sync::LazyLock;

use chrono_tz::America::New_York;
use regex::Regex;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::model::{Kind, Target, Title};

/// The parameters an indexer's film and series searches take. Empty: it has
/// no such search, so the general one is used.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Modes {
    pub movie: Vec<String>,
    pub series: Vec<String>,
}

impl Default for Modes {
    /// What nearly every Newznab indexer takes.
    fn default() -> Modes {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        Modes { movie: list(&["q", "imdbid"]), series: list(&["q", "tvdbid", "season", "ep"]) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub mode: &'static str,
    pub params: Vec<(&'static str, String)>,
    /// Set for a search that serves every episode of this season.
    pub whole_season: Option<u16>,
}

/// The searches in the order to send them; the later ones only when the
/// earlier ones found nothing that fits.
pub fn requests(target: &Target, title: &Title, modes: &Modes) -> Vec<Request> {
    if is_sport(target, title) {
        return sport(target, title);
    }
    let name = search_name(title);
    let mut list = vec![];
    // "Forraeder" first, then "Forrader" for groups that write it that way.
    let spellings = [scene_spelling(name), single_letters(name)];
    match target.kind {
        Kind::Movie => list.extend(spellings.iter().map(|words| movie(target, title, words, &modes.movie))),
        Kind::Series => {
            // The season first: it brings packs and the next episodes along.
            if target.season > 0 {
                list.push(series(target, title, &spellings[0], &modes.series, false));
            }
            list.push(series(target, title, &spellings[0], &modes.series, true));
        }
    }
    list.dedup();
    list
}

/// Only what the indexer takes, or None when that leaves nothing to go by.
fn supported(params: Vec<(&'static str, Option<String>)>, takes: &[String]) -> Option<Vec<(&'static str, String)>> {
    let mut kept: Vec<_> = params
        .into_iter()
        .filter(|(name, _)| takes.iter().any(|t| t == name))
        .filter_map(|(name, value)| Some((name, value.filter(|v| !v.is_empty())?)))
        .collect();
    let by_id = kept.iter().any(|(name, _)| matches!(*name, "imdbid" | "tmdbid" | "tvdbid"));
    if by_id {
        kept.retain(|(name, value)| *name != "q" || !too_short(value));
    }
    (by_id || kept.iter().any(|(name, _)| *name == "q")).then_some(kept)
}

/// Some indexers refuse a search for fewer than three characters.
fn too_short(words: &str) -> bool {
    words.chars().count() < 3
}

fn general(words: String, category: &str) -> Request {
    Request { mode: "search", params: vec![("q", words), ("cat", category.into())], whole_season: None }
}

fn imdb(target: &Target, title: &Title) -> Option<String> {
    let id = if target.id.starts_with("tt") { &target.id } else { title.imdb.as_ref()? };
    id.strip_prefix("tt").map(String::from)
}

fn tmdb(target: &Target, title: &Title) -> Option<String> {
    title.tmdb.map(|n| n.to_string()).or_else(|| target.id.strip_prefix("tmdb:").map(String::from))
}

fn year(title: &Title) -> Option<String> {
    (title.year > 0).then(|| title.year.to_string())
}

fn movie(target: &Target, title: &Title, words: &str, takes: &[String]) -> Request {
    // "It" alone is refused by some indexers, "It 2017" is not.
    let q = if too_short(words) { with_year(words, title.year) } else { words.into() };
    let params = vec![("q", Some(q)), ("imdbid", imdb(target, title)), ("tmdbid", tmdb(target, title)), ("year", year(title))];
    match supported(params, takes) {
        Some(params) => Request { mode: "movie", params, whole_season: None },
        None => general(with_year(words, title.year), "2000"),
    }
}

fn series(target: &Target, title: &Title, words: &str, takes: &[String], exact: bool) -> Request {
    let (season, episode) = (target.season, target.episode);
    let params = vec![
        ("q", Some(words.into())),
        ("tvdbid", title.tvdb.map(|n| n.to_string())),
        ("tmdbid", tmdb(target, title)),
        ("imdbid", imdb(target, title)),
        ("season", Some(season.to_string())),
        ("ep", exact.then(|| episode.to_string())),
        ("year", year(title)),
    ];
    let mut request = match supported(params, takes) {
        Some(params) => Request { mode: "tvsearch", params, whole_season: None },
        None if exact => general(format!("{words} S{season:02}E{episode:02}"), "5000"),
        None => general(format!("{words} S{season:02}"), "5000"),
    };
    request.whole_season = (!exact).then_some(season);
    request
}

fn with_year(words: &str, year: u16) -> String {
    if year == 0 || words.contains(&year.to_string()) { words.into() } else { format!("{words} {year}") }
}

/// Indexers know titles by names in Latin letters.
fn search_name(title: &Title) -> &str {
    let others = [&title.english_name, &title.original_name, &title.danish_name];
    let latin = |name: &&str| scene_spelling(name).bytes().any(|b| b.is_ascii_alphanumeric());
    std::iter::once(title.name.as_str()).chain(others.into_iter().flatten().map(String::as_str)).find(latin).unwrap_or(&title.name)
}

/// "Forræder: Under kutten" as uploads write it: "Forraeder Under kutten".
fn scene_spelling(title: &str) -> String {
    let mut text = String::new();
    for letter in title.nfc() {
        match letter {
            'æ' | 'ä' => text.push_str("ae"),
            'ø' | 'ö' => text.push_str("oe"),
            'å' => text.push_str("aa"),
            'ü' => text.push_str("ue"),
            'Æ' | 'Ä' => text.push_str("Ae"),
            'Ø' | 'Ö' => text.push_str("Oe"),
            'Å' => text.push_str("Aa"),
            'Ü' => text.push_str("Ue"),
            _ => text.push(letter),
        }
    }
    single_letters(&text)
}

/// The other way: "Søndergaard" as "Sondergaard". Apostrophes go, all other
/// signs become spaces.
fn single_letters(title: &str) -> String {
    let mut text = String::new();
    let mut latin = false;
    for letter in title.nfd() {
        match letter {
            'æ' => text.push_str("ae"),
            'Æ' => text.push_str("Ae"),
            'ø' => text.push('o'),
            'Ø' => text.push('O'),
            'ß' => text.push_str("ss"),
            'œ' => text.push_str("oe"),
            'Œ' => text.push_str("Oe"),
            'ł' => text.push('l'),
            'Ł' => text.push('L'),
            'đ' | 'ð' => text.push('d'),
            'Đ' | 'Ð' => text.push('D'),
            'þ' => text.push_str("th"),
            'Þ' => text.push_str("Th"),
            'ı' => text.push('i'),
            '\'' | '’' | '‘' | '`' => {}
            // Accents of Latin letters; in other scripts they are part of the letter.
            '\u{300}'..='\u{36f}' if latin => {}
            _ if letter.is_alphanumeric() || unicode_normalization::char::is_combining_mark(letter) => text.push(letter),
            _ => text.push(' '),
        }
        latin = letter < '\u{250}' || (latin && ('\u{300}'..='\u{36f}').contains(&letter));
    }
    text.nfc().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Wrestling and fights: listed as films, uploaded as TV/Sport without ids.
static SPORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(WWE|AEW|NXT|TNA|ROH|NJPW|UFC|Bellator|PFL)\b").unwrap());

fn sport_name(title: &Title) -> Option<&str> {
    let others = [&title.english_name, &title.original_name, &title.danish_name];
    std::iter::once(title.name.as_str()).chain(others.into_iter().flatten().map(String::as_str)).map(str::trim).find(|n| SPORT.is_match(n))
}

pub fn is_sport(target: &Target, title: &Title) -> bool {
    match target.kind {
        Kind::Movie => target.id.contains(':') && !target.id.starts_with("tmdb:") || SPORT.is_match(title.name.trim()),
        // A weekly show is uploaded by date; without a date, by episode.
        Kind::Series => sport_name(title).is_some() && !air_dates(title).is_empty(),
    }
}

/// The dates an episode can be named by: the American one first (SmackDown on
/// Friday night is Saturday in UTC), then the UTC one.
fn air_dates(title: &Title) -> Vec<String> {
    let aired = title.aired_at.as_deref().and_then(|a| chrono::DateTime::parse_from_rfc3339(a.trim()).ok());
    let Some(aired) = aired else { return vec![] };
    let day = |date: chrono::NaiveDate| date.format("%Y %m %d").to_string();
    let mut dates = vec![day(aired.with_timezone(&New_York).date_naive()), day(aired.to_utc().date_naive())];
    dates.dedup();
    dates
}

fn sport(target: &Target, title: &Title) -> Vec<Request> {
    if target.kind == Kind::Series {
        // "WWE Friday Night SmackDown" is mostly uploaded as WWE.SmackDown.<date>.
        let name = scene_spelling(sport_name(title).unwrap_or(&title.name));
        let words: Vec<&str> = name.split(' ').collect();
        let short = if words.len() > 2 { format!("{} {}", words[0], words[words.len() - 1]) } else { name.clone() };
        return air_dates(title).iter().map(|date| general(format!("{short} {date}"), "5000")).collect();
    }
    let name = title.name.trim();
    if target.id.starts_with("boxing:") {
        let words = fighters(name).unwrap_or_else(|| scene_spelling(name));
        // Fights are also uploaded as films.
        return vec![general(words, "5000,2000")];
    }
    vec![general(ufc_card(name).unwrap_or_else(|| with_year(&scene_spelling(name), title.year)), "5000")]
}

/// The surnames in "Canelo Álvarez vs. Christian Mbilli": "alvarez mbilli".
fn fighters(name: &str) -> Option<String> {
    static VS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:[^:]*:\s*)?(.+?)\s+vs\.?\s+(.+?)\s*$").unwrap());
    let found = VS.captures(name)?;
    Some(format!("{} {}", surname(&found[1])?, surname(&found[2])?))
}

fn surname(name: &str) -> Option<String> {
    let name = single_letters(name).to_lowercase();
    // "Rosas Jr." and the rematch number in "Pantoja 2" are not surnames.
    let suffix = |w: &str| matches!(w, "jr" | "sr" | "ii" | "iii" | "iv") || w.bytes().all(|b| b.is_ascii_digit());
    let words: Vec<&str> = name.split(' ').collect();
    words.iter().rev().find(|w| !suffix(w)).or(words.first()).filter(|w| !w.is_empty()).map(|w| w.to_string())
}

/// A numbered card is found by its number, a Fight Night by the surnames.
/// Uploads of a UFC card carry no year.
fn ufc_card(name: &str) -> Option<String> {
    static CARD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^UFC\s*:?\s*(?:(?<night>Fight\s+Night)\s*:?\s*(?<nightno>\d{1,3}\b)?|(?<net>on\s+(?:ESPN|ABC|FOX)\b)|(?<no>\d{1,3})\b|(?<named>[A-Za-z][^:]*))")
            .unwrap()
    });
    let card = CARD.captures(name)?;
    if let Some(number) = card.name("no") {
        return Some(format!("UFC {}", number.as_str()));
    }
    if let Some(number) = card.name("nightno") {
        return Some(format!("UFC Fight Night {}", number.as_str()));
    }
    if card.name("night").is_some() {
        return Some(format!("UFC Fight Night {}", fighters(name)?));
    }
    if card.name("net").is_some() {
        return Some(format!("UFC {}", fighters(name)?));
    }
    // "UFC Freedom 250"
    let words = scene_spelling(card.name("named")?.as_str()).to_lowercase();
    (2..=5).contains(&words.split(' ').count()).then(|| format!("UFC {words}"))
}

#[cfg(test)]
#[path = "query_tests.rs"]
mod tests;
