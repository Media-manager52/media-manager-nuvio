//! "Nye afsnit" and "Kommende afsnit". TMDB knows each show's last and next
//! episode. `refresh_forever` asks in the background and saves the answers, so a
//! row never waits. A card on the TV is a series, not an episode, so the day and
//! the number go in the line under the poster: "I morgen · S2 E5".
use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
    time::Duration,
};

use anyhow::{Result, bail};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use chrono_tz::Europe::Copenhagen;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{fill_poster, known_id, load, may_open};
use crate::{
    app::App,
    catalog::{data, data::Item, settings::Settings},
    db,
    meta::{not_found, tmdb},
    model::{Kind, Profile},
};

const SAVED: &str = "episodes";
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// A show counts as running this long after its last episode.
const RUNNING_DAYS: i64 = 120;
/// TMDB or the network is down after this many failures in a row.
const MAX_FAILURES: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    New,
    Upcoming,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Episode {
    pub season: u16,
    pub episode: u16,
    pub name: String,
    pub air_date: NaiveDate,
    pub overview: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Show {
    pub tmdb_id: u32,
    pub running: bool,
    pub backdrop: String,
    /// Only kept while it is recent enough to matter.
    pub last: Option<Episode>,
    pub next: Option<Episode>,
    pub checked_at: i64,
    pub failed: bool,
}

pub type Shows = HashMap<String, Show>;

pub fn today(now: DateTime<Utc>) -> NaiveDate {
    now.with_timezone(&Copenhagen).date_naive()
}

fn nordic(item: &Item) -> bool {
    matches!(item.language.trim().to_lowercase().as_str(), "da" | "sv" | "no" | "nb" | "nn")
}

/// The day an episode is out in Denmark: a Nordic show on its air date; an
/// American date means that evening over there, so the day after here.
pub fn out_on(air_date: NaiveDate, item: &Item) -> NaiveDate {
    air_date + chrono::Duration::days(i64::from(!nordic(item)))
}

impl Show {
    fn both(&self) -> impl Iterator<Item = &Episode> {
        self.last.iter().chain(&self.next)
    }

    /// The newest episode that is out. The announced one counts once its day
    /// has come, so the rows stay right between two checks.
    fn latest(&self, item: &Item, today: NaiveDate) -> Option<&Episode> {
        self.both().filter(|e| out_on(e.air_date, item) <= today).last()
    }

    /// TMDB calls an American episode the last one from its date on, while it
    /// is still to come here.
    fn upcoming(&self, item: &Item, today: NaiveDate) -> Option<&Episode> {
        self.both().find(|e| out_on(e.air_date, item) > today)
    }

    /// The episode that is new in Denmark exactly today.
    pub fn out_today(&self, item: &Item, today: NaiveDate) -> Option<&Episode> {
        self.both().find(|e| out_on(e.air_date, item) == today)
    }

    /// Running shows every few hours, because TMDB often adds the next episode
    /// on the day itself; ended ones each week; failures after an hour.
    fn due(&self, now: DateTime<Utc>) -> bool {
        let today = today(now);
        let aired = self.next.as_ref().is_some_and(|e| e.air_date <= today);
        let recent = self.last.as_ref().is_some_and(|e| (today - e.air_date).num_days() <= RUNNING_DAYS);
        let wait = if self.failed || aired {
            HOUR
        } else if self.running || self.next.is_some() || recent {
            3 * HOUR
        } else {
            7 * DAY
        };
        now.timestamp() - self.checked_at >= wait
    }
}

/// Shows with an episode nearly every day would push the series these rows are
/// for out of sight. Children's programmes belong in the children's rows only,
/// and of the reality shows only the Nordic ones stay.
fn crowds_out(item: &Item, children: bool) -> bool {
    let genres: HashSet<String> = item.genres.iter().map(|g| g.trim().to_lowercase()).collect();
    let has = |genre: &str| genres.contains(genre);
    if has("talk") || has("news") || has("soap") {
        return true;
    }
    if children {
        return false;
    }
    has("kids") || has("animation") && has("family") || has("reality") && !item.language.trim().is_empty() && !nordic(item)
}

/// The series behind the episode rows, each once, in library and row order.
/// `library` None means every library with such a row.
pub fn shows<'a>(settings: &Settings, snapshot: &'a data::Snapshot, profile: Profile, library: Option<&str>) -> Vec<&'a Item> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for lib in &settings.libraries {
        let wanted = library.is_none_or(|id| lib.id == id) && lib.r#type == "series" && !(lib.teen && profile == Profile::Kids);
        if !wanted || !lib.rows.iter().any(|r| r.enabled && !r.episodes.is_empty()) {
            continue;
        }
        for item in lib.rows.iter().filter(|r| r.enabled).filter_map(|r| snapshot.catalogs.get(&r.id)).flatten() {
            let series = item.r#type.is_empty() || item.r#type == "series";
            let excluded = settings.episodes_exclude.contains(&item.id) || crowds_out(item, profile.children());
            if series && !item.id.is_empty() && !excluded && seen.insert(&item.id) {
                out.push(item);
            }
        }
    }
    out
}

pub fn saved(app: &App) -> Shows {
    app.db.setting(SAVED).inspect_err(|error| tracing::warn!("saved episodes: {error:#}")).ok().flatten().unwrap_or_default()
}

/// `first`: the series this person follows.
pub fn row(
    app: &App,
    profile: Profile,
    settings: &Settings,
    library: Option<&str>,
    mode: Mode,
    days: u32,
    first: impl Fn(&str, &Episode) -> bool,
) -> Vec<Item> {
    let snapshot = data::current(app, profile);
    let shows = shows(settings, &snapshot, profile, library);
    let mut items = cards(&shows, &saved(app), mode, days, today(Utc::now()), first);
    items.retain(|item| may_open(app, profile, Kind::Series, &item.id));
    items
}

/// New: aired in the last `days`, newest first. Upcoming: in the coming `days`,
/// soonest first. The same day keeps library order: Danish series before English.
/// This week's episodes of the series in `first` come before all others.
fn cards(shows: &[&Item], saved: &Shows, mode: Mode, days: u32, today: NaiveDate, first: impl Fn(&str, &Episode) -> bool) -> Vec<Item> {
    let mut found: Vec<((bool, i64), Item)> = Vec::new();
    for item in shows {
        let Some(show) = saved.get(&item.id) else { continue };
        let episode = match mode {
            Mode::New => show.latest(item, today),
            Mode::Upcoming => show.upcoming(item, today),
        };
        let Some(episode) = episode else { continue };
        let distance = (out_on(episode.air_date, item) - today).num_days().abs();
        if days == 0 || distance <= i64::from(days) {
            // Each row looks one way only, so the distance orders both.
            let later = distance > 7 || !first(&item.id, episode);
            found.push(((later, distance), episode_card(item, show, episode, mode, today)));
        }
    }
    found.sort_by_key(|(order, _)| *order);
    found.into_iter().map(|(_, item)| item).collect()
}

fn episode_card(item: &Item, show: &Show, episode: &Episode, mode: Mode, today: NaiveDate) -> Item {
    static GENERIC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^(episode|afsnit|episodio|folge|aflevering|avsnitt|jakso)\s*\d+$|^(tba|tbd|tbc)$").expect("fixed pattern")
    });
    let label = day_label(out_on(episode.air_date, item), today);
    let code = format!("S{} E{}", episode.season, episode.episode);
    let lead = if mode == Mode::New { "Nyt afsnit" } else { "Næste afsnit" };
    let name = match episode.name.as_str() {
        name if name.is_empty() || GENERIC.is_match(name) => String::new(),
        name => format!(" «{name}»"),
    };
    let about = if episode.overview.is_empty() { &item.description } else { &episode.overview };
    let mut card = item.clone();
    card.r#type = "series".into();
    card.release_info = format!("{label} · {code}");
    card.description = format!("{lead}: {code}{name} · {label}\n\n{about}").trim_end().into();
    if !show.backdrop.is_empty() {
        card.background = show.backdrop.clone();
    }
    fill_poster(&mut card);
    card
}

/// "I dag", "I morgen", "I går", else "Søn. 11. okt.", with the year when it is
/// another one.
fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    const DAYS: [&str; 7] = ["Søn.", "Man.", "Tir.", "Ons.", "Tor.", "Fre.", "Lør."];
    const MONTHS: [&str; 12] = ["jan.", "feb.", "mar.", "apr.", "maj", "jun.", "jul.", "aug.", "sep.", "okt.", "nov.", "dec."];
    match (day - today).num_days() {
        0 => return "I dag".into(),
        1 => return "I morgen".into(),
        -1 => return "I går".into(),
        _ => {}
    }
    let label = format!("{} {}. {}", DAYS[day.weekday().num_days_from_sunday() as usize], day.day(), MONTHS[day.month0() as usize]);
    if day.year() == today.year() { label } else { format!("{label} {}", day.year()) }
}

/// Keeps the episode rows fresh. Start it once with `tokio::spawn`.
pub async fn refresh_forever(app: App) {
    loop {
        match refresh(&app.current()).await {
            Ok((0, _)) => {}
            Ok((checked, failed)) => tracing::info!(checked, failed, "episodes refreshed"),
            Err(error) => tracing::warn!("episodes: {error:#}"),
        }
        tokio::time::sleep(Duration::from_secs(15 * 60)).await;
    }
}

/// Asks TMDB about the shows that are due and saves the answers. Gives how many
/// were asked and how many of them failed.
pub async fn refresh(app: &App) -> Result<(u32, u32)> {
    if app.config.keys.tmdb.is_empty() {
        return Ok((0, 0));
    }
    let mut listed: Vec<Item> = Vec::new();
    // Teen, not Kids: the same file with the teen section in it.
    for profile in [Profile::Main, Profile::Teen] {
        let Some(settings) = load(app, profile) else { continue };
        let snapshot = data::current(app, profile);
        listed.extend(shows(&settings, &snapshot, profile, None).into_iter().cloned());
    }
    let mut seen = HashSet::new();
    listed.retain(|item| seen.insert(item.id.clone()));
    refresh_with(app, &listed, Utc::now(), Duration::from_millis(300), |item, tmdb_id| fetch(app, item, tmdb_id)).await
}

async fn refresh_with<F>(
    app: &App,
    listed: &[Item],
    now: DateTime<Utc>,
    pace: Duration,
    fetch: impl Fn(Item, u32) -> F,
) -> Result<(u32, u32)>
where
    F: Future<Output = Result<Show>>,
{
    let mut saved = saved(app);
    let (mut checked, mut failed, mut in_a_row) = (0, 0, 0);
    for item in listed {
        let before = saved.get(&item.id).cloned().unwrap_or_default();
        if !before.due(now) {
            continue;
        }
        if checked > 0 {
            tokio::time::sleep(pace).await;
        }
        checked += 1;
        let answer = fetch(item.clone(), before.tmdb_id).await;
        let error = answer.as_ref().err().map(|e| format!("{e:#}"));
        // A failure keeps what was known.
        let mut show = answer.unwrap_or(before);
        show.checked_at = now.timestamp();
        show.failed = error.is_some();
        saved.insert(item.id.clone(), show);
        in_a_row = if error.is_some() { in_a_row + 1 } else { 0 };
        failed += u32::from(error.is_some());
        if checked % 50 == 0 {
            app.db.set_setting(SAVED, &saved)?;
        }
        if let Some(error) = error.filter(|_| in_a_row >= MAX_FAILURES) {
            app.db.set_setting(SAVED, &saved)?;
            bail!("stopped after {in_a_row} failures in a row: {error}");
        }
    }
    if checked > 0 {
        // A show no row has listed for a month is forgotten.
        let listed: HashSet<&str> = listed.iter().map(|i| i.id.as_str()).collect();
        saved.retain(|id, show| listed.contains(id.as_str()) || now.timestamp() - show.checked_at < 30 * DAY);
        app.db.set_setting(SAVED, &saved)?;
    }
    Ok((checked, failed))
}

/// A show TMDB does not have is an empty answer, not a failure.
async fn fetch(app: &App, item: Item, known: u32) -> Result<Show> {
    let id = tmdb_id(app, &item, known).await?;
    if id == 0 {
        return Ok(Show::default());
    }
    match tmdb::get(app, &format!("/tv/{id}"), &[("language", "da-DK")], 60).await {
        Ok(show) => Ok(read_show(&show, id, db::now())),
        Err(error) if not_found(&error) => Ok(Show::default()),
        Err(error) => Err(error),
    }
}

/// 0 when TMDB does not know the series.
pub async fn tmdb_id(app: &App, item: &Item, known: u32) -> Result<u32> {
    if let Some(id) = item.id.strip_prefix("tmdb:") {
        return Ok(id.parse().unwrap_or(0));
    }
    let id = if item.tmdb_id > 0 { item.tmdb_id } else { known };
    if id > 0 || !known_id(&item.id) {
        return Ok(id);
    }
    let found = tmdb::find(app, Kind::Series, &item.id).await?;
    Ok(found.and_then(|show| show["id"].as_u64()?.try_into().ok()).unwrap_or(0))
}

fn read_show(show: &Value, tmdb_id: u32, now: i64) -> Show {
    let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_string();
    // Specials, and episodes without a number or a date, are not announced yet.
    let episode = |value: &Value| {
        let number = |key: &str| value[key].as_u64().and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0);
        Some(Episode {
            season: number("season_number")?,
            episode: number("episode_number")?,
            name: text(&value["name"]),
            air_date: value["air_date"].as_str()?.parse().ok()?,
            overview: text(&value["overview"]),
        })
    };
    let today = DateTime::from_timestamp(now, 0).map(today).unwrap_or_default();
    Show {
        tmdb_id,
        running: matches!(show["status"].as_str(), Some("Returning Series" | "In Production" | "Planned" | "Pilot")),
        backdrop: show["backdrop_path"]
            .as_str()
            .filter(|p| p.starts_with('/'))
            .map(|p| format!("https://image.tmdb.org/t/p/w1280{p}"))
            .unwrap_or_default(),
        last: episode(&show["last_episode_to_air"]).filter(|e| (today - e.air_date).num_days() <= RUNNING_DAYS),
        next: episode(&show["next_episode_to_air"]),
        ..Default::default()
    }
}

#[cfg(test)]
#[path = "episodes_tests.rs"]
mod tests;
