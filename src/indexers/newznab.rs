//! Searches a Newznab indexer and fetches NZB files from it.
mod fetch;
mod parse;
mod query;
#[cfg(test)]
mod tests;

use anyhow::{Result, anyhow, bail};
use url::Url;

use self::{
    parse::{Feed, Nzb},
    query::{Modes, Request},
};
use super::budget::{self, Unavailable, Use};
use crate::{
    app::App,
    config::Indexer,
    matching,
    model::{Kind, Release, Target, Title},
    names,
};

/// A season's answer serves the next episodes of the evening too.
const SEASON_SECONDS: i64 = 2 * 3600;
const MODES_SECONDS: i64 = 30 * 24 * 3600;

pub async fn search(app: &App, indexer: &Indexer, target: &Target, title: &Title, background: bool) -> Result<Vec<Release>> {
    let wanted = |release: &Release| matching::matches(target, title, release, &names::parse(&release.name));
    search_until(app, indexer, target, title, background, wanted).await
}

/// Sends the searches for a title one after another and stops as soon as an
/// answer holds a wanted upload: every request counts on the indexer's limit.
async fn search_until(
    app: &App,
    indexer: &Indexer,
    target: &Target,
    title: &Title,
    background: bool,
    wanted: impl Fn(&Release) -> bool,
) -> Result<Vec<Release>> {
    let sport = query::is_sport(target, title);
    if sport && indexer.no_sport {
        return Ok(vec![]);
    }
    let known = known_modes(app, indexer);
    let modes = match &known {
        Some(modes) => modes.clone(),
        None if background && !sport => ask_modes(app, indexer).await,
        None => Modes::default(),
    };
    let mut found: Vec<Release> = vec![];
    let mut failure = None;
    for request in query::requests(target, title, &modes) {
        match answer(app, indexer, target, &request, background).await {
            Ok(releases) => {
                for release in releases {
                    if !found.iter().any(|r| r.guid == release.guid) {
                        found.push(release);
                    }
                }
            }
            // The first one says why; the next is often only "cooling down".
            Err(error) => _ = failure.get_or_insert(error),
        }
        if found.iter().any(&wanted) {
            failure = None;
            break;
        }
    }
    if known.is_none() && !background && !sport {
        // Learn it for the next time, after the person has an answer.
        let (app, indexer) = (app.clone(), indexer.clone());
        tokio::spawn(async move { ask_modes(&app, &indexer).await });
    }
    match failure {
        // Nothing fits, but not everything was asked: that is not "no uploads".
        Some(error) => Err(error),
        None => Ok(found),
    }
}

async fn answer(app: &App, indexer: &Indexer, target: &Target, request: &Request, background: bool) -> Result<Vec<Release>> {
    let key = request.whole_season.map(|season| format!("newznab-season:{}:{}:{season}", indexer.name, target.id));
    if let Some(key) = &key
        && let Some(saved) = app.db.cached(key)?
        && let Ok(releases) = serde_json::from_slice(&saved)
    {
        return Ok(releases);
    }
    let mut params = vec![("t", request.mode)];
    params.extend(request.params.iter().map(|(name, value)| (*name, value.as_str())));
    params.extend([("limit", "100"), ("extended", "1")]);
    let body = fetch::get(app, indexer, fetch::api(indexer, &params)?, Use::Search, background).await?;
    let releases = match parse::feed(&body, indexer) {
        Feed::Releases { releases, searches, grabs } => {
            budget::answered(app, indexer);
            budget::stated(app, indexer, searches, grabs);
            releases
        }
        Feed::Error(code) => return Err(fetch::refused(app, indexer, Use::Search, code)),
        Feed::Unreadable => {
            budget::back_off(app, indexer);
            return Err(Unavailable::new(indexer, "sent an answer that is not a search result").into());
        }
    };
    if let Some(key) = key {
        app.db.cache(&key, &serde_json::to_vec(&releases)?, SEASON_SECONDS)?;
    }
    Ok(releases)
}

fn modes_key(indexer: &Indexer) -> String {
    format!("newznab-modes:{}", indexer.name)
}

fn known_modes(app: &App, indexer: &Indexer) -> Option<Modes> {
    serde_json::from_slice(&app.db.cached(&modes_key(indexer)).ok()??).ok()
}

async fn request_modes(app: &App, indexer: &Indexer) -> Result<Modes> {
    let body = fetch::get(app, indexer, fetch::api(indexer, &[("t", "caps")])?, Use::Search, true).await?;
    if let Some(code) = parse::error_code(&body) {
        return Err(fetch::refused(app, indexer, Use::Search, code));
    }
    parse::modes(&body).ok_or_else(|| anyhow!("{} did not say which searches it knows", indexer.name))
}

/// The owner's test of an address and a key. Most indexers tell everybody what
/// they can search for, so only a search proves the key.
pub async fn check(app: &App, indexer: &Indexer) -> Result<()> {
    request_modes(app, indexer).await?;
    let nothing = Target { kind: Kind::Movie, id: String::new(), season: 0, episode: 0 };
    let request = Request { mode: "search", params: vec![("q", "test".into())], whole_season: None };
    answer(app, indexer, &nothing, &request, false).await.map(drop)
}

/// Asks the indexer which searches it knows (`t=caps`), once a month.
async fn ask_modes(app: &App, indexer: &Indexer) -> Modes {
    let (modes, seconds) = match request_modes(app, indexer).await {
        Ok(modes) => (modes, MODES_SECONDS),
        Err(error) => {
            tracing::warn!(%error, "using the common Newznab searches");
            (Modes::default(), 6 * 3600)
        }
    };
    let _ = serde_json::to_vec(&modes).map(|json| app.db.cache(&modes_key(indexer), &json, seconds));
    modes
}

pub async fn download(app: &App, indexer: &Indexer, release: &Release, background: bool) -> Result<Vec<u8>> {
    let body = fetch::get(app, indexer, download_address(indexer, release)?, Use::Grab, background).await?;
    let (nzb, body) = tokio::task::spawn_blocking(move || (parse::nzb(&body), body)).await?;
    match nzb {
        Nzb::Good => {
            budget::answered(app, indexer);
            Ok(body)
        }
        Nzb::Broken => bail!("{} sent a broken NZB", indexer.name),
        Nzb::Error(code) => Err(fetch::refused(app, indexer, Use::Grab, code)),
        Nzb::Other => {
            budget::back_off(app, indexer);
            Err(Unavailable::new(indexer, "sent something else than an NZB").into())
        }
    }
}

/// The id for `t=get`. A guid can be the id itself or the address of the
/// upload's page on the indexer's own site.
fn upload_id(indexer: &Indexer, guid: &str) -> Option<String> {
    let plain = |id: &str| {
        id.len() <= 200
            && id.starts_with(|c: char| c.is_ascii_alphanumeric())
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b))
    };
    if plain(guid) {
        return Some(guid.into());
    }
    let (page, site) = (Url::parse(guid).ok()?, Url::parse(&indexer.url).ok()?);
    let bare = page.query().is_none() && page.fragment().is_none() && page.username().is_empty() && page.password().is_none();
    let id = page.path().strip_prefix("/details/")?;
    (bare && page.origin() == site.origin() && plain(id)).then(|| id.into())
}

/// Most indexers take `t=get`. Those named here are fetched the way the old
/// program was verified to work with them. The key was taken out of the link
/// when it was read and is put back here.
fn download_address(indexer: &Indexer, release: &Release) -> Result<Url> {
    let id = upload_id(indexer, &release.guid).ok_or_else(|| anyhow!("{} gave this upload no usable id", indexer.name))?;
    let site = Url::parse(&indexer.url).map_err(|_| anyhow!("{} has no valid address", indexer.name))?;
    let link = Url::parse(&release.link).ok().filter(|link| link.origin() == site.origin());
    match (site.host_str().unwrap_or_default(), link) {
        ("treasure-maps.com", _) => {
            let mut address = Url::parse(&format!("https://file.treasure-maps.com/getnzb/{id}"))?;
            address.query_pairs_mut().append_pair("r", &indexer.api_key);
            Ok(address)
        }
        ("nzbfinder.ws", Some(mut link))
            if link.path() == "/api/v1/getnzb" && link.query().is_some_and(|q| q.eq_ignore_ascii_case(&format!("id={id}.nzb"))) =>
        {
            link.query_pairs_mut().append_pair("apikey", &indexer.api_key);
            Ok(link)
        }
        (
            "abnzb.com" | "api.althub.co.za" | "api.nzb.life" | "drunkenslug.com" | "msgnews.live" | "www.msgnews.live"
            | "ninjacentral.co.za",
            Some(mut link),
        ) if link.query().is_none() && is_numbered_link(link.path(), &id) => {
            if link.host_str() == Some("msgnews.live") {
                link.set_host(Some("www.msgnews.live"))?;
            }
            link.set_path(&format!("{}&r={}", link.path(), indexer.api_key));
            Ok(link)
        }
        _ => fetch::api(indexer, &[("t", "get"), ("id", &id)]),
    }
}

/// `/getnzb/<id>.nzb&i=<number>`
fn is_numbered_link(path: &str, id: &str) -> bool {
    let number = path.strip_prefix("/getnzb/").and_then(|rest| {
        let (file, number) = rest.split_once(".nzb&i=")?;
        file.eq_ignore_ascii_case(id).then_some(number)
    });
    number.is_some_and(|n| !n.is_empty() && n.len() <= 20 && n.bytes().all(|b| b.is_ascii_digit()))
}
