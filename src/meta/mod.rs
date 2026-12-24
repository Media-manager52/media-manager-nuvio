//! Titles in Danish from TMDB, TVDB and Cinemeta.
pub mod cinemeta;
mod facts;
mod fetch;
pub mod page;
#[cfg(test)]
mod tests;
pub mod tmdb;
pub mod tvdb;

use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{
    app::App,
    catalog::data::{self, Item},
    model::{Kind, Profile, Target, Title},
};

/// Somebody waits, so TMDB gets this long per step. A later answer is still
/// saved for the next time.
const STEP: Duration = Duration::from_secs(2);

/// True when a service answered that it does not know the title. Every other
/// error means that nobody knows.
pub fn not_found(error: &anyhow::Error) -> bool {
    error.downcast_ref::<fetch::Failure>() == Some(&fetch::Failure::NotFound)
}

/// Everything the search and the cards need to know. Always has a name and a
/// year: without a year a search finds the wrong film. The other names are
/// only set when they differ from `name`.
pub async fn title(app: &App, target: &Target) -> Result<Title> {
    if target.is_event() {
        return crate::sports::title(app, target).await.context("the sports event is not known");
    }
    let item = [Profile::Main, Profile::Kids].into_iter().find_map(|profile| data::lookup(app, profile, target.kind, &target.id));
    gather(app, target, item).await
}

/// TMDB knows best what uploads are called, the catalog saves a question to it
/// and stands in when it is down, and Cinemeta has the rest.
async fn gather(app: &App, target: &Target, item: Option<Item>) -> Result<Title> {
    let kind = target.kind;
    let imdb = target.id.starts_with("tt").then(|| target.id.clone());
    // Asked at the same time, but only waited for when it is needed.
    let asked = imdb.clone().map(|imdb| {
        let app = app.clone();
        tokio::spawn(async move { cinemeta::meta(&app, kind, &imdb).await })
    });
    let item = item.as_ref().map(facts::from_item);
    let mut title = from_tmdb(app, target, item.as_ref().and_then(|item| item.tmdb)).await.unwrap_or_else(|error| {
        tracing::info!(id = target.id, %error, "no title from TMDB");
        Title::default()
    });
    if let Some(item) = item {
        // The poster the person knows from the catalog.
        title.poster = item.poster.clone().or(title.poster);
        facts::fill(&mut title, item);
    }
    let missing = title.name.is_empty() || title.year == 0 || kind == Kind::Series && facts::maybe_sport(&title.name);
    let meta = match (asked, &imdb) {
        (Some(asked), _) if missing || asked.is_finished() => asked.await.context("Cinemeta").flatten().ok(),
        (_, Some(imdb)) => cinemeta::known(app, kind, imdb),
        _ => None,
    };
    if let (Some(meta), Some(imdb)) = (meta, &imdb) {
        add_cinemeta(app, target, imdb, &meta, &mut title).await;
    }
    if title.name.is_empty() || title.year == 0 {
        bail!("no name and year found for {}", target.id);
    }
    title.imdb = imdb.or(title.imdb);
    if facts::maybe_sport(&title.name) {
        // "WWF Raw" and the like are other shows and years; the date decides.
        title.other_names.clear();
    }
    Ok(title)
}

/// The person chose the episode from Cinemeta's list, so its numbers count.
async fn add_cinemeta(app: &App, target: &Target, imdb: &str, meta: &Value, title: &mut Title) {
    let known = facts::from_cinemeta(meta);
    let (name, series) = (known.name.clone(), target.kind == Kind::Series);
    facts::fill(title, known);
    if !series {
        return;
    }
    // TMDB says "Raw", uploads and IMDb say "WWE Monday Night RAW".
    if facts::sport(&name) && !facts::sport(&title.name) {
        *title = Title { name, original_name: None, english_name: None, danish_name: None, ..std::mem::take(title) };
    }
    let mut episode = facts::cinemeta_episode(meta, target.season, target.episode);
    if facts::sport(&title.name) {
        // Found by date only, and TMDB numbers the seasons in its own way: a
        // date from there is another show. TVDB has the newest episodes first,
        // and the title page shows those as well.
        (title.aired_at, title.episode_name) = (None, None);
        if episode.as_ref().is_none_or(|e| e.aired_at.is_none()) {
            let all = tokio::time::timeout(2 * STEP, tvdb::episodes(app, imdb)).await.ok().and_then(Result::ok).unwrap_or_default();
            let found = all.into_iter().find(|e| (e.season, e.number) == (target.season, target.episode));
            episode = found.map(|e| facts::Episode {
                name: facts::episode_name(&e.name),
                aired_at: facts::midnight(&e.aired),
                runtime: facts::number(&e.runtime.into()),
            });
        }
    }
    if let Some(episode) = episode {
        title.aired_at = episode.aired_at.or(title.aired_at.take());
        // TMDB's name is the Danish one.
        title.episode_name = title.episode_name.take().or(episode.name);
        title.runtime_minutes = title.runtime_minutes.or(episode.runtime);
    }
}

async fn soon<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(STEP, work).await.context("TMDB is slow")?
}

/// `hint` is the catalog's TMDB id. It saves the first question, but only
/// counts when TMDB confirms that it is the same IMDb title.
async fn from_tmdb(app: &App, target: &Target, hint: Option<u32>) -> Result<Title> {
    let own = target.id.strip_prefix("tmdb:").and_then(|id| id.parse().ok());
    if let Some(id) = own.or(hint) {
        match by_id(app, target, id).await {
            Ok(title) if own.is_some() || title.imdb.as_ref() == Some(&target.id) => return Ok(title),
            Err(error) if own.is_some() || !not_found(&error) => return Err(error),
            _ => {}
        }
    }
    let entry = soon(tmdb::find(app, target.kind, &target.id)).await?.ok_or(fetch::Failure::NotFound)?;
    let short = facts::from_tmdb(target.kind, &entry);
    let Some(id) = short.tmdb else { return Ok(short) };
    match by_id(app, target, id).await {
        Ok(mut title) => {
            facts::fill(&mut title, short);
            Ok(title)
        }
        // Enough to search with.
        Err(_) => Ok(short),
    }
}

async fn by_id(app: &App, target: &Target, id: u32) -> Result<Title> {
    const DAY: i64 = 86400;
    let (kind, section, more) = match target.kind {
        Kind::Movie => (Kind::Movie, "movie", "external_ids,release_dates,translations,alternative_titles"),
        Kind::Series => (Kind::Series, "tv", "external_ids,translations,alternative_titles"),
    };
    let path = format!("/{section}/{id}");
    let details = async { soon(tmdb::get(app, &path, &[("append_to_response", more)], DAY)).await };
    let season = async {
        let path = format!("/tv/{id}/season/{}", target.season);
        // The same question as the title page asks.
        if kind == Kind::Series { soon(tmdb::get(app, &path, &[("language", "da-DK")], DAY)).await.ok() } else { None }
    };
    let (details, season) = tokio::join!(details, season);
    let mut title = facts::from_tmdb(kind, &details?);
    title.tmdb = Some(id);
    if title.year == 0 && !title.name.is_empty() {
        // TMDB's search can know the date of a new title before its own page.
        let query = [("query", title.name.as_str()), ("language", "da-DK")];
        if let Ok(found) = soon(tmdb::get(app, &format!("/search/{section}"), &query, 3600)).await {
            let same = found["results"].as_array().and_then(|list| list.iter().find(|r| r["id"] == id));
            title.year = same.map_or(0, |r| facts::year(&facts::first_date(kind, r)));
        }
    }
    if let Some(episode) = season.and_then(|season| facts::tmdb_episode(&season, target.episode)) {
        title.episode_name = episode.name;
        title.aired_at = episode.aired_at;
        title.runtime_minutes = episode.runtime.or(title.runtime_minutes);
    }
    Ok(title)
}
