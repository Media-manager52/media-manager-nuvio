use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use anyhow::Result;
use serde_json::{Value, json};

use super::fetch::{self, Failure};
use crate::{app::App, db::now};

/// The token per base address and when to get a new one. It lasts a month at
/// TVDB. Kept in memory only, so it is never in a backup.
static TOKENS: LazyLock<Mutex<HashMap<String, (String, i64)>>> = LazyLock::new(Default::default);

fn tokens() -> std::sync::MutexGuard<'static, HashMap<String, (String, i64)>> {
    TOKENS.lock().unwrap_or_else(|e| e.into_inner())
}

/// GET below `https://api4.thetvdb.com/v4`, cached for `cache_seconds`.
pub async fn get(app: &App, path: &str, cache_seconds: i64) -> Result<Value> {
    let path = format!("/{}", path.trim_start_matches('/'));
    let place = app.hosts.tvdb.trim_end_matches('/').to_string();
    let (client, key) = (app.http_no_redirect.clone(), app.config.keys.tvdb.trim().to_string());
    let address = place.clone();
    fetch::cached(app, &place, format!("tvdb {path}"), async move {
        if key.is_empty() {
            return Err(Failure::Other("TVDB has no key in the settings file".into()));
        }
        let ask = async |token: String| fetch::json("TVDB", client.get(format!("{address}{path}")).bearer_auth(token)).await;
        let token = sign_in(&client, &address, &key).await?;
        let mut answer = ask(token.clone()).await;
        if matches!(answer, Err(Failure::Refused(_))) {
            // The token ran out early. Another lookup may have renewed it already.
            tokens().retain(|place, (old, _)| *place != address || *old != token);
            answer = ask(sign_in(&client, &address, &key).await?).await;
        }
        Ok((answer?, cache_seconds))
    })
    .await
}

async fn sign_in(client: &reqwest::Client, place: &str, key: &str) -> Result<String, Failure> {
    if let Some((token, until)) = tokens().get(place)
        && *until > now()
    {
        return Ok(token.clone());
    }
    let request = client.post(format!("{place}/login")).json(&json!({ "apikey": key }));
    let answer = fetch::once(format!("{place} login"), async move { fetch::json("TVDB sign-in", request).await }).await;
    let answer = answer.map_err(|e| if e == Failure::NotFound { Failure::Other("TVDB sign-in answered HTTP 404".into()) } else { e })?;
    let token = answer["data"]["token"].as_str().filter(|t| !t.is_empty());
    let token = token.ok_or_else(|| Failure::Other("TVDB sign-in gave no token".into()))?;
    tokens().insert(place.into(), (token.into(), now() + 86400));
    Ok(token.into())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Episode {
    pub season: u16,
    pub number: u16,
    pub name: String,
    /// `2026-11-12`, or empty.
    pub aired: String,
    pub overview: String,
    pub image: String,
    pub runtime: u32,
    /// Empty when TVDB has no Danish text.
    pub danish_name: String,
    pub danish_overview: String,
}

const KEEP: i64 = 6 * 3600;

/// The series entry behind an IMDb id: its number and the languages it has.
async fn series(app: &App, imdb: &str) -> Result<Option<Value>> {
    let found = match get(app, &format!("/search/remoteid/{imdb}"), KEEP).await {
        Ok(found) => found,
        Err(error) if super::not_found(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let hits = found["data"].as_array().map(Vec::as_slice).unwrap_or_default();
    Ok(hits.iter().map(|hit| &hit["series"]).find(|s| s["id"].as_u64().is_some_and(|id| id > 0)).cloned())
}

fn in_danish(series: &Value, what: &str) -> bool {
    series[what].as_array().is_some_and(|languages| languages.iter().any(|l| l == "dan"))
}

/// Empty when TVDB has none.
pub async fn danish_overview(app: &App, imdb: &str) -> Result<String> {
    let Some(series) = series(app, imdb).await?.filter(|s| in_danish(s, "overviewTranslations")) else { return Ok(String::new()) };
    let answer = get(app, &format!("/series/{}/translations/dan", series["id"]), KEEP).await?;
    Ok(answer["data"]["overview"].as_str().unwrap_or_default().trim().to_string())
}

/// All episodes in aired order; season 0 holds the specials. Empty when TVDB
/// does not know the series.
pub async fn episodes(app: &App, imdb: &str) -> Result<Vec<Episode>> {
    let Some(series) = series(app, imdb).await? else { return Ok(Vec::new()) };
    let id = &series["id"];
    let danish = async {
        if !in_danish(&series, "nameTranslations") && !in_danish(&series, "overviewTranslations") {
            return Vec::new();
        }
        pages(app, &format!("/series/{id}/episodes/official/dan")).await.unwrap_or_else(|error| {
            tracing::info!("TVDB's Danish episodes for {imdb}: {error:#}");
            Vec::new()
        })
    };
    let path = format!("/series/{id}/episodes/official");
    let (all, danish) = tokio::join!(pages(app, &path), danish);
    let mut all = all?;
    let mut danish: HashMap<_, _> = danish.into_iter().map(|e| ((e.season, e.number), e)).collect();
    for episode in &mut all {
        if let Some(ours) = danish.remove(&(episode.season, episode.number)) {
            (episode.danish_name, episode.danish_overview) = (ours.name, ours.overview);
        }
    }
    Ok(all)
}

async fn pages(app: &App, path: &str) -> Result<Vec<Episode>> {
    let mut all = Vec::new();
    for page in 0..10 {
        let answer = match get(app, &format!("{path}?page={page}"), KEEP).await {
            Ok(answer) => answer,
            Err(error) if super::not_found(&error) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        all.extend(answer["data"]["episodes"].as_array().into_iter().flatten().filter_map(episode));
        if answer["links"]["next"].as_str().is_none_or(str::is_empty) {
            break;
        }
    }
    Ok(all)
}

fn episode(raw: &Value) -> Option<Episode> {
    let text = |name: &str| raw[name].as_str().unwrap_or_default().trim().to_string();
    let number = |name: &str| raw[name].as_u64().and_then(|n| u16::try_from(n).ok());
    Some(Episode {
        season: number("seasonNumber")?,
        number: number("number")?,
        name: text("name"),
        aired: text("aired"),
        overview: text("overview"),
        image: text("image"),
        runtime: number("runtime").unwrap_or(0).into(),
        ..Default::default()
    })
}
