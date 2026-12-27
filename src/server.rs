//! The addresses. Everything a person uses starts with their own token; an
//! unknown token looks exactly like an unknown page.
use std::net::SocketAddr;

use axum::{
    Json, Router,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use serde_json::{Value, json};

use crate::{
    app::App,
    catalog, meta,
    model::{Target, Viewer},
    nightly, people, playback, setup, streams, web,
};

/// Where a request really comes from.
pub fn client_address(headers: &HeaderMap, peer: SocketAddr) -> String {
    let peer = peer.ip().to_canonical();
    // Only the proxy on this server or a private network may name the client.
    let private = match peer {
        std::net::IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
        std::net::IpAddr::V6(ip) => ip.is_loopback(),
    };
    // A proxy adds itself last, on the visitor's own line or on a new one.
    let named = headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .map(|v| v.trim().to_string());
    named.filter(|_| private).unwrap_or_else(|| peer.to_string())
}

/// The person behind a token, or None. `no_teen` is the `uden-unge` address.
pub fn viewer(app: &App, token: &str, no_teen: bool, headers: &HeaderMap, peer: SocketAddr) -> Option<Viewer> {
    let mut person = people::by_token(app, token)?;
    let mut base_url = format!("{}/{token}", app.config.public_url);
    if no_teen {
        if person.profile == crate::model::Profile::Teen {
            person.profile = crate::model::Profile::Kids;
        }
        base_url += "/uden-unge";
    }
    Some(Viewer { person, base_url, address: client_address(headers, peer) })
}

fn json_answer(value: Value, max_age: u32) -> Response {
    let mut answer = Json(value).into_response();
    let cache = if max_age == 0 { "no-store".to_string() } else { format!("private, max-age={max_age}") };
    answer.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_str(&cache).unwrap());
    answer
}

async fn person_page(
    State(app): State<App>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((token, rest)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let app = app.current();
    let not_found = || StatusCode::NOT_FOUND.into_response();
    let (no_teen, rest) = match rest.strip_prefix("uden-unge/") {
        Some(inner) => (true, inner),
        None => (false, rest.as_str()),
    };
    let Some(viewer) = viewer(&app, &token, no_teen, &headers, peer) else { return not_found() };
    let parts: Vec<&str> = rest.split('/').collect();
    if matches!(parts[0], "manifest.json" | "catalog" | "meta" | "stream") {
        nightly::somebody_browses(&app);
    }
    let mut answer = match parts.as_slice() {
        ["manifest.json"] => json_answer(catalog::serve::manifest(&app, &viewer).await, 60),
        ["configure"] => Redirect::temporary(&format!("{}/min-side", viewer.base_url)).into_response(),
        ["catalog", kind, id, extra @ ..] => {
            // A pasted link in the search field holds slashes itself.
            let joined = extra.join("/");
            let (id, extra) =
                if extra.is_empty() { (id.trim_end_matches(".json"), "") } else { (*id, joined.strip_suffix(".json").unwrap_or(&joined)) };
            match catalog::serve::catalog(&app, &viewer, kind, id, extra).await {
                Ok(Some(value)) => json_answer(value, if id == catalog::serve::WATCHLIST { 0 } else { 300 }),
                Ok(None) => not_found(),
                // An empty row, but only for this once.
                Err(error) => {
                    tracing::warn!("row {id}: {error:#}");
                    json_answer(json!({ "metas": [] }), 0)
                }
            }
        }
        ["meta", kind, id] => match meta::page::page(&app, &viewer, kind, id.trim_end_matches(".json")).await {
            Ok(Some(value)) => json_answer(value, 3600),
            Ok(None) => not_found(),
            // Not 404: the app asks its next addon, and this one again later.
            Err(error) => {
                tracing::warn!("title page {kind} {id}: {error:#}");
                let mut answer = json_answer(json!({ "err": "meta unavailable" }), 0);
                *answer.status_mut() = StatusCode::BAD_GATEWAY;
                answer
            }
        },
        ["stream", kind, id] => match Target::parse(kind, id) {
            Some(target) if people::may_open(&app, viewer.person.profile, &target) => {
                let mut cards = streams::list(&app, &viewer, &target).await;
                if cards.is_empty() && !setup::ready(&app) {
                    cards.push(streams::message_card(&viewer, setup::NOT_READY.into()));
                }
                json_answer(json!({ "streams": cards }), 0)
            }
            Some(_) => json_answer(json!({ "streams": [] }), 0),
            None => not_found(),
        },
        [file @ ("collections.json" | "nuvio-collections.json")] => match catalog::collections::collections(&app, &viewer).await {
            Some(value) => {
                let mut answer = json_answer(value, 0);
                if *file == "nuvio-collections.json" {
                    let name = HeaderValue::from_static("attachment; filename=\"nuvio-collections.json\"");
                    answer.headers_mut().insert(header::CONTENT_DISPOSITION, name);
                }
                answer
            }
            None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        },
        ["card", parts @ ..] => catalog::picture::answer(&app, parts).await,
        ["tile", hash] => catalog::collections::uploads::answer(&app, viewer.person.profile, hash),
        ["art", file] => catalog::collections::art(&app, file).await,
        ["besked"] if !setup::ready(&app) => playback::message::answer(&app, setup::NOT_READY, &headers).await,
        ["besked"] => playback::message::answer(&app, &playback::live::message(&app, &viewer), &headers).await,
        ["usenet", id] => {
            let answer = playback::play::play(app.clone(), viewer, id.to_string(), headers, method == Method::HEAD).await;
            // Getting it ready can take minutes; the address may be closed by now.
            if people::by_token(&app, &token).is_none() {
                return not_found();
            }
            answer
        }
        _ => not_found(),
    };
    let set = answer.headers_mut();
    set.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    set.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    answer
}

pub fn router(app: App) -> Router {
    Router::new()
        .route("/", get(|| async { Redirect::temporary("/admin") }))
        .route("/healthz", get(|| async { "ok\n" }))
        .merge(web::owner::routes())
        .merge(web::min_side::routes())
        .route(
            "/assets/{*path}",
            get(|State(app): State<App>, Path(path): Path<String>| async move { catalog::collections::asset(&app, &path) }),
        )
        .route("/{token}/{*rest}", get(person_page))
        .with_state(app)
}

#[cfg(test)]
mod tests;
