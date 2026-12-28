//! The questions to TMDB and MDBList, at the pace they have always had.
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering::Relaxed},
    },
    time::Duration,
};

use anyhow::{Context, Result, bail};
use futures::future::BoxFuture;
use reqwest::StatusCode;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{discover::Query, filter::number, title::Title};
use crate::{app::App, model::Kind};

type Fetch = Box<dyn Fn(String, Query) -> BoxFuture<'static, Result<Value>> + Send + Sync>;

const TRIES: u32 = 3;
/// After this many lost questions in a row the service is down.
const DOWN: u32 = 20;
/// 1,000 titles, enough for an "Alle A–Å" row.
const MAX_PAGES: usize = 50;

pub struct Tmdb {
    fetch: Fetch,
    /// Shortest time between two questions.
    gap: Duration,
    /// Wait before asking again.
    pub patience: Duration,
    next: Mutex<Instant>,
    lost: AtomicU32,
    /// Rows of one library search for the same words.
    asked: Mutex<HashMap<String, Vec<u32>>>,
}

/// The body as JSON. An error never holds the address: a key can be in it.
async fn read(request: reqwest::RequestBuilder) -> Result<Value> {
    const LIMIT: usize = 48 << 20;
    let send = async {
        let mut answer = request.send().await?.error_for_status()?;
        let mut body = Vec::new();
        while let Some(part) = answer.chunk().await? {
            body.extend_from_slice(&part);
            if body.len() > LIMIT {
                break;
            }
        }
        Ok(body)
    };
    let body = send.await.map_err(|e: reqwest::Error| e.without_url())?;
    if body.len() > LIMIT {
        bail!("the answer is too large");
    }
    Ok(serde_json::from_slice(&body)?)
}

fn path(kind: Kind) -> &'static str {
    if kind == Kind::Movie { "movie" } else { "tv" }
}

fn found_ids(list: &Value) -> impl Iterator<Item = u32> + '_ {
    list.as_array().into_iter().flatten().filter_map(|r| number(&r["id"])).filter(|id| *id > 0)
}

impl Tmdb {
    pub fn new(fetch: Fetch, gap: Duration, patience: Duration) -> Tmdb {
        Tmdb { fetch, gap, patience, next: Mutex::new(Instant::now()), lost: Default::default(), asked: Default::default() }
    }

    /// Asks TMDB itself, not `meta::tmdb::get`: that one saves every answer for
    /// months and hands out old ones when TMDB is down, without saying so.
    /// Here an answer is tonight's or missing. Half of TMDB's pace is left for
    /// people.
    pub fn live(app: &App) -> Tmdb {
        let app = app.clone();
        let fetch = move |path: String, query: Query| -> BoxFuture<'static, Result<Value>> {
            let request = app.http_no_redirect.get(format!("{}{path}", app.hosts.tmdb)).query(&query);
            Box::pin(read(crate::meta::tmdb::with_key(request, app.config.keys.tmdb.trim())))
        };
        Tmdb::new(Box::new(fetch), Duration::from_millis(50), Duration::from_secs(2))
    }

    pub fn down(&self) -> bool {
        self.lost.load(Relaxed) >= DOWN
    }

    /// None: TMDB does not have it (404), which is an answer.
    async fn get(&self, path: &str, query: &Query) -> Result<Option<Value>> {
        let mut last = anyhow::anyhow!("TMDB does not answer");
        for attempt in 0..TRIES {
            if self.down() {
                break;
            }
            let slot = {
                let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
                let slot = (*next).max(Instant::now());
                *next = slot + self.gap;
                slot
            };
            tokio::time::sleep_until(slot).await;
            match (self.fetch)(path.into(), query.clone()).await {
                Ok(value) => {
                    self.lost.store(0, Relaxed);
                    return Ok(Some(value));
                }
                Err(error) => {
                    let status = error.downcast_ref::<reqwest::Error>().and_then(reqwest::Error::status);
                    if status == Some(StatusCode::NOT_FOUND) {
                        self.lost.store(0, Relaxed);
                        return Ok(None);
                    }
                    if status == Some(StatusCode::TOO_MANY_REQUESTS) {
                        // Everything waits, not only this question.
                        *self.next.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now() + self.patience * 5;
                    }
                    last = error;
                }
            }
            tokio::time::sleep(self.patience * (attempt + 1)).await;
        }
        self.lost.fetch_add(1, Relaxed);
        Err(last)
    }

    /// Adds to `ids` page by page, so what came before an error is kept.
    pub async fn discover(&self, kind: Kind, query: &Query, wanted: usize, ids: &mut Vec<u32>) -> Result<()> {
        self.pages(kind, query, wanted.min(MAX_PAGES * 20), ids).await
    }

    /// Everything TMDB gives: it stops at page 500.
    pub async fn discover_all(&self, kind: Kind, query: &Query, ids: &mut Vec<u32>) -> Result<()> {
        self.pages(kind, query, 500 * 20, ids).await
    }

    async fn pages(&self, kind: Kind, query: &Query, wanted: usize, ids: &mut Vec<u32>) -> Result<()> {
        for page in 1..=wanted.div_ceil(20) {
            let mut query = query.clone();
            query.insert("page".into(), page.to_string());
            let answer = self.get(&format!("/discover/{}", path(kind)), &query).await?.context("no such page")?;
            ids.extend(found_ids(&answer["results"]));
            if ids.len() >= wanted || page as u64 >= answer["total_pages"].as_u64().unwrap_or(1) {
                break;
            }
        }
        Ok(())
    }

    async fn once(&self, path: String, query: Query, field: &str) -> Result<Vec<u32>> {
        let key = format!("{path} {query:?}");
        if let Some(known) = self.asked.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return Ok(known.clone());
        }
        let answer = self.get(&path, &query).await?.unwrap_or_default();
        let ids: Vec<u32> = found_ids(&answer[field]).collect();
        self.asked.lock().unwrap_or_else(|e| e.into_inner()).insert(key, ids.clone());
        Ok(ids)
    }

    pub async fn search(&self, kind: Kind, words: &str) -> Result<Vec<u32>> {
        let query = [("query", words), ("page", "1"), ("include_adult", "false")];
        let query = query.map(|(k, v)| (k.to_string(), v.to_string())).into();
        self.once(format!("/search/{}", path(kind)), query, "results").await
    }

    pub async fn film_series(&self, id: u32) -> Result<Vec<u32>> {
        self.once(format!("/collection/{id}"), Query::new(), "parts").await
    }

    /// None: not at TMDB, or nothing that can be played.
    pub async fn title(&self, kind: Kind, id: u32) -> Result<Option<Title>> {
        Ok(self.any_title(kind, id).await?.filter(|title| title.imdb.starts_with("tt")))
    }

    /// Also one that IMDb does not have; its `imdb` is then `tmdb:<number>`.
    pub async fn any_title(&self, kind: Kind, id: u32) -> Result<Option<Title>> {
        let more = if kind == Kind::Movie { "release_dates,translations,watch/providers" } else { "content_ratings,translations" };
        let query =
            [("append_to_response", format!("external_ids,keywords,images,{more}")), ("include_image_language", "da,en,null".to_string())];
        let answer = self.get(&format!("/{}/{id}", path(kind)), &query.map(|(k, v)| (k.to_string(), v)).into()).await?;
        Ok(answer.and_then(|details| Title::read(kind, id, &details)))
    }
}

/// `user/slug` from a setting that may also be the list's address.
pub fn list_name(value: &Value) -> Option<(String, String)> {
    let name = value.as_str()?.trim().trim_start_matches("https://mdblist.com/lists/").trim_end_matches("/json").trim_matches('/');
    let (user, slug) = name.split_once('/')?;
    let plain = |part: &str| !part.is_empty() && !part.contains(['/', '?', '#', ':']) && part != "..";
    (plain(user) && plain(slug)).then(|| (user.into(), slug.into()))
}

pub struct MdbList<'a> {
    app: &'a App,
    patience: Duration,
    /// The key was refused or the service is down: read public addresses only.
    api_lost: bool,
    lost: u32,
}

impl<'a> MdbList<'a> {
    pub fn new(app: &'a App, patience: Duration) -> Self {
        MdbList { app, patience, api_lost: app.config.keys.mdblist.is_empty(), lost: 0 }
    }

    fn address(&self, api: bool, parts: &[&str]) -> Result<url::Url> {
        // The website shows public lists without a key.
        let host = &self.app.hosts.mdblist;
        let mut address = url::Url::parse(&if api { host.clone() } else { host.replace("://api.", "://") })?;
        address.path_segments_mut().map_err(|_| anyhow::anyhow!("not a web address"))?.extend(parts);
        Ok(address)
    }

    /// The TMDB ids of a list in its own order.
    pub async fn list(&mut self, kind: Kind, user: &str, slug: &str) -> Result<Vec<u32>> {
        if !self.api_lost {
            match self.list_by_key(user, slug).await {
                Ok(items) => return Ok(list_ids(kind, &items)),
                Err(error) => {
                    tracing::warn!(%error, "MDBList refused the key or is down; reading public lists without it");
                    self.api_lost = true;
                }
            }
        }
        if self.lost >= 3 {
            bail!("MDBList does not answer");
        }
        let address = self.address(false, &["lists", user, slug, "json"])?;
        let answer = read(self.app.http_no_redirect.get(address)).await;
        match answer.and_then(|a| if let Value::Array(items) = a { Ok(items) } else { bail!("not a list") }) {
            Ok(items) => {
                self.lost = 0;
                Ok(list_ids(kind, &items))
            }
            Err(error) => {
                self.lost += 1;
                Err(error)
            }
        }
    }

    async fn list_by_key(&self, user: &str, slug: &str) -> Result<Vec<Value>> {
        let mut items = Vec::new();
        for page in 0..20 {
            let mut address = self.address(true, &["lists", user, slug, "items"])?;
            let query = [("apikey", self.app.config.keys.mdblist.as_str()), ("limit", "1000"), ("offset", &(page * 1000).to_string())];
            address.query_pairs_mut().extend_pairs(query);
            let mut answer = read(self.app.http_no_redirect.get(address)).await?;
            let before = items.len();
            for part in ["movies", "shows"] {
                if let Some(part) = answer[part].as_array_mut() {
                    items.append(part);
                }
            }
            if items.len() - before < 1000 {
                break;
            }
        }
        Ok(items)
    }

    /// Fills in IMDb ratings and Common Sense ages. True when every title was asked for.
    pub async fn enrich(&self, titles: &mut [&mut Title]) -> bool {
        let key = &self.app.config.keys.mdblist;
        for (kind, series) in [("movie", false), ("show", true)] {
            let mut group: Vec<&mut &mut Title> = titles.iter_mut().filter(|t| t.series == series && !t.enriched).collect();
            for batch in group.chunks_mut(100) {
                let body = json!({ "ids": batch.iter().map(|t| &t.imdb).collect::<Vec<_>>() });
                let mut answer = Err(anyhow::anyhow!("not asked"));
                for _ in 0..TRIES {
                    // MDBList allows about one of these a second.
                    tokio::time::sleep(self.patience).await;
                    let Ok(mut address) = self.address(true, &["imdb", kind]) else { return false };
                    address.query_pairs_mut().append_pair("apikey", key);
                    answer = read(self.app.http_no_redirect.post(address).json(&body)).await;
                    if answer.as_ref().is_ok_and(Value::is_array) {
                        break;
                    }
                }
                let rows = match answer {
                    Ok(Value::Array(rows)) => rows,
                    Ok(_) => return false,
                    Err(error) => {
                        tracing::warn!(%error, "MDBList gave no ratings");
                        return false;
                    }
                };
                let id = |row: &Value| row["ids"]["imdb"].as_str().or_else(|| row["imdb_id"].as_str()).map(String::from);
                let rows: HashMap<String, Value> = rows.into_iter().filter_map(|row| Some((id(&row)?, row))).collect();
                for title in batch {
                    match rows.get(&title.imdb) {
                        Some(row) => title.enrich(row),
                        None => title.enriched = true,
                    }
                }
            }
        }
        true
    }
}

/// A list can hold films and series, and their TMDB numbers overlap: number
/// 1399 is one film and another series.
fn list_ids(kind: Kind, items: &[Value]) -> Vec<u32> {
    let other = if kind == Kind::Movie { "show" } else { "movie" };
    let mut seen = std::collections::HashSet::new();
    let right = items.iter().filter(|item| item["mediatype"] != other);
    right.filter_map(|item| number(&item["ids"]["tmdb"]).or_else(|| number(&item["id"]))).filter(|id| *id > 0 && seen.insert(*id)).collect()
}
