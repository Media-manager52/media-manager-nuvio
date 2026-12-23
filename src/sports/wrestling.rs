//! WWE and AEW. The big events come from Wikipedia: TMDB names many without
//! the promotion ("WrestleMania 42"), twice or late, so it only adds pictures
//! and text. The id is `<wwe|nxt|aew>:<date>`. The weekly shows are ordinary
//! IMDb series.
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use anyhow::Result;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use futures::{StreamExt, stream};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Event, HOUR, american_date, first, kept, one_line, wiki_link, wikitext, year};
use crate::{app::App, catalog::data::Item, meta::tmdb};

const LIMIT: usize = 60;
const POSTER: &str = "https://image.tmdb.org/t/p/w500";
const BACKGROUND: &str = "https://image.tmdb.org/t/p/w1280";

pub struct Promotion {
    name: &'static str,
    /// Where the lists are saved.
    events: &'static str,
    weekly: &'static str,
    /// Wikipedia's list of events.
    page: &'static str,
    company: &'static str,
    /// Searched with the year: TMDB's company list lags by weeks.
    queries: &'static [&'static str],
    shows: &'static [(&'static str, &'static str)],
}

pub static WWE: Promotion = Promotion {
    name: "WWE",
    events: "sports:wwe",
    weekly: "sports:wwe-weekly",
    page: "List_of_WWE_pay-per-view_and_livestreaming_supercards",
    company: "146598",
    queries: &["WWE", "NXT"],
    shows: &[("tt0185103", "WWE Raw"), ("tt0227972", "WWE SmackDown"), ("tt1601141", "WWE NXT")],
};

pub static AEW: Promotion = Promotion {
    name: "AEW",
    events: "sports:aew",
    weekly: "sports:aew-weekly",
    page: "List_of_All_Elite_Wrestling_pay-per-view_events",
    company: "119828",
    queries: &["AEW"],
    shows: &[("tt10691888", "AEW Dynamite"), ("tt27776045", "AEW Collision")],
};

static MONTH_DAY: LazyLock<Regex> =
    re!(r"^(?:January|February|March|April|May|June|July|August|September|October|November|December) [0-9]{1,2}$");
static TABLE_YEAR: LazyLock<Regex> = re!(r#"id="?Past_events_([0-9]{4})"#);
static YEAR_HEADING: LazyLock<Regex> = re!(r"(?m)^===\s*([0-9]{4})\s*===\s*$");
static SECTION_END: LazyLock<Regex> = re!(r"\n==[^=]");
static ATTRIBUTES: LazyLock<Regex> = re!(r#"^\s*(?:[a-z-]+\s*=\s*"[^"]*"\s*)+\|"#);
static MARKUP: LazyLock<Regex> = re!(r"(?s)<ref[^>/]*/>|<ref[^>]*>.*?</ref>|\{\{[^{}]*\}\}|<[^>]+>|'''?");
static YEAR: LazyLock<Regex> = re!(r"^(?:19|20)[0-9]{2}$");
/// Not the event itself: shows before and after it, and press conferences.
static SIDE_SHOW: LazyLock<Regex> = re!(
    r"(?i)\b(?:countdown|pre[ -]?show|post[ -]?show|kick[ -]?off|buy[ -]?in|zero hour|tailgate brawl|press conference|media day|weigh[ -]?ins?)\b"
);

/// Row colours on WWE's page.
const NXT_ROW: &str = "FFFF80";
const AAA_ROW: &str = "B9E2C9";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Show {
    /// `wwe:2026-01-24`, and `…-2` for a second event that day.
    pub id: String,
    pub date: String,
    /// `WWE Saturday Night's Main Event 2026`
    pub name: String,
    /// Wikipedia's name: `Saturday Night's Main Event`
    pub display: String,
    pub brand: String,
    pub poster: String,
    pub background: String,
    pub description: String,
}

impl Show {
    fn item(&self) -> Item {
        Item {
            id: self.id.clone(),
            r#type: "movie".into(),
            name: self.name.clone(),
            poster: self.poster.clone(),
            background: self.background.clone(),
            release_info: year(&self.date).to_string(),
            genres: vec!["Wrestling".into()],
            description: self.description.clone(),
            ..Default::default()
        }
    }
}

// ---- Wikipedia -------------------------------------------------------------

/// A table cell without its attributes, references and markup.
fn cell(line: &str) -> String {
    let mut text = line.trim_start_matches(['|', '!']);
    if !text.trim_start().starts_with("[[") {
        text = &text[ATTRIBUTES.find(text).map_or(0, |m| m.end())..];
    }
    MARKUP.replace_all(text, "").trim().to_string()
}

/// The "Past events" tables, newest first. WWE has one table per year with the
/// date first; AEW has a heading per year and the event as the row's header.
pub fn parse(wikitext: &str, promotion: &str) -> Vec<Show> {
    let Some((_, section)) = wikitext.split_once("==Past events==") else { return Vec::new() };
    let section = &section[..SECTION_END.find(section).map_or(section.len(), |m| m.start())];
    let mut shows: Vec<Show> = Vec::new();
    let mut days: HashMap<String, usize> = HashMap::new();
    let mut heading = String::new();
    for (i, block) in section.split("\n{|").enumerate() {
        // A block is a table and the text up to the next table, where the
        // heading with the next table's year stands.
        let (table, tail) = if i == 0 { ("", block) } else { block.split_at(block.find("\n|}").unwrap_or(block.len())) };
        let year = TABLE_YEAR.captures(table.lines().next().unwrap_or("")).map_or(heading.clone(), |m| m[1].into());
        if let Some(next) = YEAR_HEADING.captures_iter(tail).last() {
            heading = next[1].into();
        }
        if year.is_empty() {
            continue;
        }
        for mut show in table.split("\n|-").skip(1).filter_map(|row| parse_row(row, &year, promotion)) {
            let n = days.entry(show.id.clone()).or_default();
            *n += 1;
            if *n > 1 {
                show.id = format!("{}-{}", show.id, (*n).min(9));
            }
            shows.push(show);
        }
    }
    shows.sort_by(|a, b| b.date.cmp(&a.date));
    shows
}

fn parse_row(row: &str, year: &str, promotion: &str) -> Option<Show> {
    let (style, _) = row.split_once('\n')?;
    if style.contains(AAA_ROW) && !row.contains("Worlds Collide") {
        return None; // AAA's own event, uploaded as AAA
    }
    let (mut header, mut cells) = (String::new(), Vec::new());
    for line in row.lines().skip(1) {
        if line.starts_with('!') && line.contains(r#"scope="row""#) {
            header = cell(line);
        } else if line.starts_with('|') && !line.starts_with("|}") && !line.starts_with("|+") {
            cells.push(cell(line));
        }
    }
    let at = cells.iter().position(|c| MONTH_DAY.is_match(c))?;
    let date = NaiveDate::parse_from_str(&format!("{year} {}", cells[at]), "%Y %B %d").ok()?;
    let event = if header.is_empty() { cells.get(at + 1)? } else { &header };
    let display = one_line(&wiki_link(event).map_or_else(|| event.replace("[[", "").replace("]]", ""), Into::into));
    // The row of a second night names its main match, not the event.
    let a_match = |text: &str| text.to_lowercase().contains(" vs");
    if !display.chars().any(char::is_alphabetic) || a_match(&display) || a_match(event) || display.len() > 80 {
        return None;
    }
    let brand = if style.contains(NXT_ROW) || display.starts_with("NXT ") { "NXT" } else { promotion };
    let bare = ["WWE ", "NXT ", "AEW "].iter().fold(display.as_str(), |name, start| name.strip_prefix(start).unwrap_or(name)).trim();
    // Uploads say WWE.NXT.Halloween.Havoc.2026.
    let mut name = format!("{}{brand} {bare}", if brand == "NXT" { "WWE " } else { "" });
    // "Royal Rumble 2026", but "WrestleMania 42" has its own number.
    if !bare.contains(|c: char| c.is_ascii_digit()) {
        name = format!("{name} {year}");
    }
    Some(Show {
        id: format!("{}:{date}", brand.to_lowercase()),
        date: date.to_string(),
        name,
        display,
        brand: brand.into(),
        ..Default::default()
    })
}

// ---- TMDB's pictures -------------------------------------------------------

fn words(name: &str) -> HashSet<String> {
    let common = ["wwe", "nxt", "aew", "the", "of", "in", "and", "x", "present", "presents"];
    let name = name.to_lowercase();
    let words = name.split(|c: char| !c.is_alphabetic() && !c.is_ascii_digit());
    words.filter(|w| !w.is_empty() && !common.contains(w) && !YEAR.is_match(w)).map(Into::into).collect()
}

/// Gives the show the pictures of TMDB's entry for it: within a day of its
/// date, not a side show, and sharing most words. False when there is none.
pub fn dress(show: &mut Show, entries: &[Value]) -> bool {
    let text = |entry: &Value, key: &str| entry[key].as_str().unwrap_or("").trim().to_string();
    let Ok(day) = show.date.parse::<NaiveDate>() else { return false };
    let wanted = words(&show.display);
    let score = |entry: &Value| {
        let near = text(entry, "release_date").parse::<NaiveDate>().is_ok_and(|d| (d - day).num_days().abs() <= 1);
        let title = text(entry, "title");
        let shared = words(&title).intersection(&wanted).count();
        let good = near && shared > 0 && !SIDE_SHOW.is_match(&title);
        good.then(|| shared * 2 + usize::from(!text(entry, "backdrop_path").is_empty()))
    };
    let Some((_, best)) = entries.iter().rev().filter_map(|e| Some((score(e)?, e))).max_by_key(|(score, _)| *score) else { return false };
    let picture =
        |key, base: &str| Some(text(best, key)).filter(|path| !path.is_empty()).map_or_else(String::new, |path| format!("{base}{path}"));
    show.poster = picture("poster_path", POSTER);
    show.background = picture("backdrop_path", BACKGROUND);
    show.description = text(best, "overview");
    true
}

/// A show TMDB lacks borrows the newest poster of its brand.
pub fn borrow_posters(shows: &mut [Show]) {
    let newest = |brand: &str| shows.iter().find(|s| s.brand == brand && !s.poster.is_empty()).map_or("", |s| s.poster.as_str());
    let posters = ["WWE", "NXT", "AEW"].map(|brand| (brand, newest(brand).to_string()));
    for show in shows.iter_mut().filter(|show| show.poster.is_empty()) {
        let own = posters.iter().find(|(brand, _)| *brand == show.brand).map_or("", |(_, poster)| poster);
        show.poster = first(&[own, &posters[0].1, &posters[2].1]).into();
    }
}

async fn entries(app: &App, path: &str, query: &[(&str, &str)]) -> Result<Vec<Value>> {
    let answer = tmdb::get(app, path, query, 5 * HOUR).await?;
    Ok(answer["results"].as_array().cloned().unwrap_or_default())
}

/// TMDB's entries for the promotion: by company, and by name for this year
/// and the last. What fails is only missing pictures.
async fn pool(app: &App, promotion: &Promotion, now: DateTime<Utc>) -> Vec<Value> {
    let today = now.date_naive().to_string();
    let mut all = Vec::new();
    for page in ["1", "2"] {
        let query = [
            ("with_companies", promotion.company),
            ("sort_by", "primary_release_date.desc"),
            ("primary_release_date.lte", &today),
            ("include_adult", "false"),
            ("page", page),
        ];
        all.extend(entries(app, "/discover/movie", &query).await.unwrap_or_default());
    }
    for name in promotion.queries {
        for year in [now.year(), now.year() - 1].map(|y| y.to_string()) {
            let query = [("query", &*format!("{name} {year}")), ("primary_release_year", &*year), ("include_adult", "false")];
            all.extend(entries(app, "/search/movie", &query).await.unwrap_or_default());
        }
    }
    all
}

async fn dressed(app: &App, mut show: Show, pool: &[Value], old: &[Show]) -> Show {
    if dress(&mut show, pool) {
        return show;
    }
    let query = [("query", show.display.as_str()), ("primary_release_year", &show.date[..4]), ("include_adult", "false")];
    let found = entries(app, "/search/movie", &query).await;
    if !dress(&mut show, found.as_deref().unwrap_or_default())
        && found.is_err()
        && let Some(old) = old.iter().find(|old| old.id == show.id && !old.background.is_empty())
    {
        // TMDB is away: keep the pictures from last time.
        (show.poster, show.background, show.description) = (old.poster.clone(), old.background.clone(), old.description.clone());
    }
    show
}

async fn fetch(app: App, promotion: &'static Promotion, old: Vec<Show>) -> Result<Vec<Show>> {
    let now = Utc::now();
    let mut held = parse(&wikitext(&app, promotion.page).await?, promotion.name);
    let today = american_date(now);
    held.retain(|show| show.date <= today);
    held.truncate(LIMIT);
    let pool = pool(&app, promotion, now).await;
    let work: Vec<_> = held.into_iter().map(|show| dressed(&app, show, &pool, &old)).collect();
    let mut shows: Vec<Show> = stream::iter(work).buffered(6).collect().await;
    borrow_posters(&mut shows);
    Ok(shows)
}

// ---- the rows --------------------------------------------------------------

async fn shows(app: &App, promotion: &'static Promotion) -> Vec<Show> {
    kept(app, promotion.events, move |app, old| fetch(app, promotion, old)).await
}

pub async fn events_row(app: &App, promotion: &'static Promotion) -> Vec<Item> {
    shows(app, promotion).await.iter().map(Show::item).collect()
}

pub async fn event(app: &App, id: &str) -> Option<Event> {
    let promotion = if id.starts_with("aew:") { &AEW } else { &WWE };
    let show = shows(app, promotion).await.into_iter().find(|show| show.id == id)?;
    // Uploads spell it out: WWE.NXT.Stand.and.Deliver.2026.04.04.
    Some(Event { item: show.item(), search_name: show.name.replace(" & ", " and "), date: show.date })
}

pub async fn weekly_row(app: &App, promotion: &'static Promotion) -> Vec<Item> {
    kept(app, promotion.weekly, move |app, old: Vec<Item>| async move {
        let mut items = Vec::new();
        for (imdb, name) in promotion.shows {
            let found = tmdb::get(&app, &format!("/find/{imdb}"), &[("external_source", "imdb_id")], 5 * HOUR).await;
            let last = old.iter().find(|item| item.id == *imdb).cloned();
            items.push(match (found, last) {
                (Err(_), Some(last)) => last,
                (found, _) => weekly(imdb, name, &found.unwrap_or_default()["tv_results"][0]),
            });
        }
        Ok(items)
    })
    .await
}

pub fn weekly(imdb: &str, name: &str, show: &Value) -> Item {
    let text = |key| show[key].as_str().unwrap_or("").trim();
    let picture = |key, base: &str| Some(text(key)).filter(|path| !path.is_empty()).map(|path| format!("{base}{path}"));
    Item {
        id: imdb.into(),
        r#type: "series".into(),
        name: name.into(),
        poster: picture("poster_path", POSTER).unwrap_or_else(|| format!("https://images.metahub.space/poster/medium/{imdb}/img")),
        background: picture("backdrop_path", BACKGROUND).unwrap_or_default(),
        description: text("overview").into(),
        release_info: text("first_air_date").get(..4).map_or_else(String::new, |year| format!("{year}–")),
        ..Default::default()
    }
}
