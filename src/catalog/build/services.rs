//! Fills `services.json`: which titles each streaming service has tonight, and
//! what each title looks like. A title is looked up again once a month.
use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};
use chrono::{Datelike, NaiveDate};
use futures::StreamExt;

use super::{
    AT_ONCE, Busy,
    discover::Query,
    settings,
    sources::{MdbList, Tmdb},
    write,
};
use crate::{
    app::App,
    catalog::{
        data::{self, Item},
        services::{self, Known, Saved, key},
    },
    model::{Kind, Profile},
};

/// Days before a title is looked up again.
const FRESH: i32 = 30;
/// Titles looked up between two saves, so a restart does not begin again.
const PART: usize = 2000;

fn query(provider: u32, kind: Kind, today: NaiveDate) -> Query {
    let date = if kind == Kind::Movie { "primary_release_date.lte" } else { "first_air_date.lte" };
    [
        ("include_adult", "false".to_string()),
        ("language", "en-US".into()),
        ("sort_by", "popularity.desc".into()),
        ("watch_region", "DK".into()),
        ("with_watch_monetization_types", "flatrate|free|ads".into()),
        ("with_watch_providers", provider.to_string()),
        (date, today.to_string()),
    ]
    .map(|(name, value)| (name.to_string(), value))
    .into()
}

/// So many titles without an answer are left for the next night.
const A_FEW: usize = 50;

/// What went wrong. A service that does not answer keeps yesterday's titles.
pub async fn run(app: &App, tmdb: &Tmdb, today: NaiveDate) -> Result<Vec<String>> {
    if app.config.keys.tmdb.is_empty() {
        bail!("Der mangler en TMDB-nøgle i indstillingerne");
    }
    let _busy = Busy::new(app)?;
    let mut problems = Vec::new();
    let mut saved = services::read(app).unwrap_or_else(|error| {
        tracing::warn!("streaming services: starting again: {error:#}");
        None
    });
    let mut saved = saved.take().unwrap_or_default();
    for shelf in services::lists() {
        let mut ids = Vec::new();
        match tmdb.discover_all(shelf.kind, &query(shelf.provider, shelf.kind, today), &mut ids).await {
            // Nothing at all is a mistake at TMDB, not a service without titles.
            Ok(()) if ids.is_empty() => {
                problems.push(format!("{} beholder gårsdagens titler: TMDB gav en tom liste", shelf.name));
            }
            Ok(()) => {
                let mut seen = HashSet::new();
                let keys = ids.into_iter().filter(|id| seen.insert(*id)).map(|id| key(shelf.kind, id)).collect();
                saved.rows.insert(shelf.id, keys);
            }
            Err(error) => problems.push(format!("{} beholder gårsdagens titler: {error:#}", shelf.name)),
        }
    }
    let shown: HashSet<&String> = saved.rows.values().flatten().collect();
    saved.titles.retain(|key, _| shown.contains(key));

    let day = today.num_days_from_ce();
    let catalog = data::current(app, Profile::Main);
    let mut have: HashMap<String, &Item> = HashMap::new();
    for item in catalog.catalogs.values().flatten().filter(|item| item.tmdb_id > 0) {
        if let Some(kind) = [Kind::Movie, Kind::Series].into_iter().find(|kind| item.r#type == kind.as_str()) {
            have.insert(key(kind, item.tmdb_id), item);
        }
    }
    let mut seen = HashSet::new();
    let mut wanted = Vec::new();
    // In row order: what people see first is there first.
    let longest = saved.rows.values().map(Vec::len).max().unwrap_or(0);
    let lists: Vec<Vec<String>> = services::lists().filter_map(|shelf| saved.rows.get(&shelf.id).cloned()).collect();
    for name in (0..longest).flat_map(|place| lists.iter().filter_map(move |list| list.get(place))) {
        if !seen.insert(name) {
            continue;
        }
        if let Some(item) = have.get(name) {
            // The night's catalog has just looked it up.
            saved.titles.insert(name.clone(), Known { day, item: Some(Item { cinema: false, ..(*item).clone() }) });
        } else if saved.titles.get(name).is_none_or(|known| day - known.day >= FRESH) {
            wanted.push(name);
        }
    }
    saved.unfinished = saved.unfinished || unknown(&saved) > 0;
    save(app, &saved)?;

    let settings = settings::load(&settings::path(app, Profile::Main))?;
    let mdblist = MdbList::new(app, tmdb.patience.min(std::time::Duration::from_millis(1100)));
    let mut unanswered = 0;
    for part in wanted.chunks(PART) {
        let ask = part.iter().filter_map(|name| {
            let (kind, id) = name.split_once(' ')?;
            Some((name.to_string(), if kind == "movie" { Kind::Movie } else { Kind::Series }, id.parse::<u32>().ok()?))
        });
        let mut answers = futures::stream::iter(ask.collect::<Vec<_>>())
            .map(|(name, kind, id)| async move { (name, tmdb.any_title(kind, id).await) })
            .buffer_unordered(AT_ONCE);
        let (mut found, mut gone) = (Vec::new(), Vec::new());
        while let Some((name, answer)) = answers.next().await {
            match answer {
                Ok(Some(title)) => found.push((name, title)),
                Ok(None) => gone.push(name),
                Err(_) => unanswered += 1,
            }
        }
        if !app.config.keys.mdblist.is_empty() {
            // Without an answer the rating is TMDB's own until next month.
            mdblist
                .enrich(&mut found.iter_mut().map(|(_, title)| title).filter(|title| title.imdb.starts_with("tt")).collect::<Vec<_>>())
                .await;
        }
        for (name, mut title) in found {
            title.dress(&settings);
            saved.titles.insert(name, Known { day, item: Some(title.item()) });
        }
        for name in gone {
            saved.titles.insert(name, Known { day, item: None });
        }
        save(app, &saved)?;
        if tmdb.down() {
            break;
        }
    }
    // A few titles without an answer wait for the next night.
    saved.unfinished = tmdb.down() || unknown(&saved) > A_FEW;
    save(app, &saved)?;
    if unanswered > 0 {
        problems.push(format!("{unanswered} titler på streamingtjenesterne kunne ikke slås op"));
    }
    Ok(problems)
}

/// Titles that have never been looked up. A list that has never been fetched
/// counts as many.
fn unknown(saved: &Saved) -> usize {
    let list = |id: &String| match saved.rows.get(id).filter(|keys| !keys.is_empty()) {
        Some(keys) => keys.iter().filter(|key| !saved.titles.contains_key(*key)).count(),
        None => A_FEW + 1,
    };
    services::lists().map(|shelf| list(&shelf.id)).sum()
}

fn save(app: &App, saved: &Saved) -> Result<()> {
    write(&services::path(app), &serde_json::to_vec(saved)?)
}
