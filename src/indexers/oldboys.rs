//! OldBoys, the Danish indexer with its own JSON API. It knows names only: no
//! ids, no languages, 25 rows per page. It is asked for films and series,
//! never sport, and only uploads named as Danish or Nordic are kept.
//!
//! Settings: `api_key` is the API token (every request), `password` is the
//! pass key (PID, in the download address). There is no sign-in; `username`
//! is not used.
mod answer;
mod query;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use reqwest::{StatusCode, header};
use tokio::sync::OnceCell;
use url::Url;

use crate::{
    app::App,
    config::Indexer,
    matching,
    model::{Kind, Release, Target, Title},
    names,
};
use answer::Page;
use query::{MAX_PAGE, Query};

use super::budget::{self, Use};

const SEARCH_LIMIT: usize = 4 << 20;
const NZB_LIMIT: usize = 128 << 20;
/// Pages are shared by every episode and viewer of a title.
const KEEP: Duration = Duration::from_secs(30 * 60);
const KEEP_EMPTY: Duration = Duration::from_secs(5 * 60);
const MAX_KEPT: usize = 200;
const LONGEST_PAUSE: u64 = 30 * 60;

#[derive(Clone)]
struct Kept {
    page: Page,
    until: Instant,
}

type Cell = Arc<OnceCell<Kept>>;

#[derive(Default)]
pub struct State {
    pages: Mutex<HashMap<String, Cell>>,
}

impl State {
    /// The place for one page. Those who ask at the same time share one request.
    fn cell(&self, key: String) -> Cell {
        let mut pages = self.pages.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let fresh = |cell: &Cell| cell.get().is_none_or(|k| k.until > now);
        if pages.len() >= MAX_KEPT && !pages.contains_key(&key) {
            pages.retain(|_, cell| fresh(cell) && (cell.initialized() || Arc::strong_count(cell) > 1));
            if pages.len() >= MAX_KEPT {
                pages.clear();
            }
        }
        let cell = pages.entry(key).or_default();
        if !fresh(cell) {
            *cell = Cell::default();
        }
        cell.clone()
    }

    fn kept(&self, key: &str) -> Option<Page> {
        let pages = self.pages.lock().unwrap_or_else(|e| e.into_inner());
        pages.get(key)?.get().filter(|k| k.until > Instant::now()).map(|k| k.page.clone())
    }
}

/// For someone waiting, a film is answered as soon as a page has it; its other
/// pages are read afterwards, and `unfinished` is true until they are here.
pub async fn search(app: &App, indexer: &Indexer, target: &Target, title: &Title, background: bool) -> Result<Vec<Release>> {
    if query::sport(target, title) {
        return Ok(Vec::new());
    }
    if indexer.api_key.is_empty() || indexer.password.is_empty() {
        bail!("OldBoys needs api_key (API token) and password (pass key)");
    }
    let (app, indexer, target, title) = (app.clone(), indexer.clone(), target.clone(), title.clone());
    // A task of its own: a viewer who stops waiting still leaves the pages for
    // the next one.
    tokio::spawn(async move {
        let (rows, rest) = walk(
            &query::plan(&target, &title),
            target.kind,
            !background,
            |q| app.indexers.oldboys.kept(&key(&indexer, q)).is_some(),
            |q| page(&app, &indexer, q, background),
            |release| matching::matches_oldboys(&target, &title, release, &names::parse(&release.name)),
        )
        .await?;
        if let Some(rest) = rest {
            tokio::spawn(read_on(app, indexer, rest));
        }
        Ok(rows)
    })
    .await
    .context("OldBoys search stopped")?
}

/// The owner's test of the token. The pass key is first used by a download.
pub async fn check(app: &App, indexer: &Indexer) -> Result<()> {
    let query = Query { text: "danish".into(), category: 1, page: 1 };
    let body = request(app, indexer, query.address(&indexer.url)?, Use::Search, false, SEARCH_LIMIT).await?;
    answer::read(&body, indexer, query.category).map(drop)
}

/// True while pages of this film are still to be read: the list lacks uploads
/// and should be kept only briefly.
pub fn unfinished(app: &App, indexer: &Indexer, target: &Target, title: &Title) -> bool {
    let kept = |q: &Query| app.indexers.oldboys.kept(&key(indexer, q));
    target.kind == Kind::Movie
        && !query::sport(target, title)
        && query::plan(target, title)
            .iter()
            .filter(|q| q.page < MAX_PAGE)
            .any(|q| kept(q).is_some_and(|page| page.full) && kept(&q.next()).is_none())
}

/// Asks in order until something matches. A question that can only repeat an
/// answer already seen whole is left out. The second value is where to read on.
async fn walk<F: Future<Output = Result<Page>>>(
    plan: &[Query],
    kind: Kind,
    hurry: bool,
    kept: impl Fn(&Query) -> bool,
    ask: impl Fn(Query) -> F,
    matches: impl Fn(&Release) -> bool,
) -> Result<(Vec<Release>, Option<Query>)> {
    let mut rows: Vec<Release> = Vec::new();
    let mut whole: Vec<&Query> = Vec::new();
    let mut found = false;
    for query in plan {
        // A film wants every page of the name it was found by; an episode is
        // content with the first page that has it.
        if found && (kind == Kind::Series || query.page == 1) {
            break;
        }
        if whole.iter().any(|seen| seen.covers(query)) {
            continue;
        }
        if found && hurry && !kept(query) {
            return Ok((rows, Some(query.clone())));
        }
        let page = match ask(query.clone()).await {
            Ok(page) => page,
            Err(error) if found => {
                tracing::info!(page = query.page, "OldBoys pages stopped early: {error:#}");
                break;
            }
            Err(error) => return Err(error),
        };
        if !page.full {
            whole.push(query);
        }
        for release in page.rows {
            if rows.iter().all(|r| r.guid != release.guid) {
                found |= matches(&release);
                rows.push(release);
            }
        }
    }
    Ok((rows, None))
}

async fn read_on(app: App, indexer: Indexer, mut query: Query) {
    loop {
        match page(&app, &indexer, query.clone(), false).await {
            Ok(page) if page.full && query.page < MAX_PAGE => query = query.next(),
            Ok(_) => return,
            Err(error) => return tracing::info!(page = query.page, "OldBoys pages stopped early: {error:#}"),
        }
    }
}

fn key(indexer: &Indexer, query: &Query) -> String {
    format!("{}|{}|{}|{}", indexer.name, query.category, query.page, query.text.to_lowercase())
}

async fn page(app: &App, indexer: &Indexer, query: Query, background: bool) -> Result<Page> {
    let cell = app.indexers.oldboys.cell(key(indexer, &query));
    let kept = cell
        .get_or_try_init(|| async {
            let body = request(app, indexer, query.address(&indexer.url)?, Use::Search, background, SEARCH_LIMIT).await?;
            let page = answer::read(&body, indexer, query.category)?;
            let keep = if page.full || !page.rows.is_empty() { KEEP } else { KEEP_EMPTY };
            anyhow::Ok(Kept { page, until: Instant::now() + keep })
        })
        .await?;
    Ok(kept.page.clone())
}

pub async fn download(app: &App, indexer: &Indexer, release: &Release, background: bool) -> Result<Vec<u8>> {
    let address = download_address(indexer, &release.guid)?;
    let body = request(app, indexer, address, Use::Grab, background, NZB_LIMIT).await?;
    // A big NZB takes long enough to read to hold up other viewers.
    tokio::task::spawn_blocking(move || answer::check_nzb(&body).map(|()| body)).await.context("NZB check stopped")?
}

fn download_address(indexer: &Indexer, id: &str) -> Result<Url> {
    if !answer::valid_id(id) {
        bail!("OldBoys release has no valid id");
    }
    if indexer.password.is_empty() {
        bail!("OldBoys needs password (pass key)");
    }
    let mut address = query::base(&indexer.url)?;
    // `push` encodes the key; it never reaches a log or an error.
    let file = format!("{id}.{}", indexer.password);
    address.path_segments_mut().map_err(|()| anyhow!("OldBoys address is not valid"))?.pop_if_empty().extend(["nzbs", "download", &file]);
    Ok(address)
}

async fn request(app: &App, indexer: &Indexer, address: Url, kind: Use, background: bool, limit: usize) -> Result<Vec<u8>> {
    // Held until the answer is read and a pause is noted.
    let _permit = budget::permit(app, indexer, kind, background).await?;
    let body = send(app, indexer, address, limit).await.map_err(|failure| -> anyhow::Error {
        match failure.pause {
            Some(seconds) => budget::cool_down(app, indexer, seconds),
            None => budget::back_off(app, indexer),
        }
        // None of these say anything about the upload that was asked for.
        budget::Unavailable::new(indexer, failure.error).into()
    })?;
    budget::answered(app, indexer);
    Ok(body)
}

#[derive(Debug)]
struct Failure {
    error: anyhow::Error,
    /// Ask nothing more for this many seconds.
    pause: Option<u64>,
}

impl From<reqwest::Error> for Failure {
    fn from(error: reqwest::Error) -> Self {
        Failure { error: anyhow!("OldBoys did not answer: {}", error.without_url()), pause: None }
    }
}

/// One request, without redirects: the address can hold the pass key.
async fn send(app: &App, indexer: &Indexer, address: Url, limit: usize) -> Result<Vec<u8>, Failure> {
    let request = app.http_no_redirect.get(address).bearer_auth(&indexer.api_key);
    let mut response =
        request.timeout(Duration::from_secs(30)).header(header::ACCEPT, "application/json, application/x-nzb;q=0.9").send().await?;
    let status = response.status();
    if status != StatusCode::OK {
        let pause = match status.as_u16() {
            // A refused key does not get better by asking again at once.
            401 | 403 => Some(LONGEST_PAUSE),
            429 | 503 => Some(retry_after(response.headers()).unwrap_or(60).clamp(1, LONGEST_PAUSE)),
            _ => None,
        };
        return Err(Failure { error: anyhow!("OldBoys answered HTTP {}", status.as_u16()), pause });
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > limit {
            return Err(Failure { error: anyhow!("OldBoys answer is too large"), pause: None });
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Seconds, or a date.
fn retry_after(headers: &header::HeaderMap) -> Option<u64> {
    let text = headers.get(header::RETRY_AFTER)?.to_str().ok()?.trim();
    text.parse().ok().filter(|seconds| *seconds > 0).or_else(|| {
        let at = chrono::DateTime::parse_from_rfc2822(text).ok()?.timestamp();
        u64::try_from(at - crate::db::now()).ok().filter(|seconds| *seconds > 0)
    })
}
