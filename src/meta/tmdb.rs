use anyhow::Result;
use reqwest::RequestBuilder;
use serde_json::Value;

use super::fetch::{self, Failure};
use crate::{app::App, model::Kind};

/// GET below `https://api.themoviedb.org/3`, cached for `cache_seconds`.
pub async fn get(app: &App, path: &str, query: &[(&str, &str)], cache_seconds: i64) -> Result<Value> {
    let path = format!("/{}", path.trim_start_matches('/'));
    let text = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(query).finish();
    let place = app.hosts.tmdb.trim_end_matches('/').to_string();
    let request = app.http_no_redirect.get(format!("{place}{path}")).query(query);
    let key = app.config.keys.tmdb.trim().to_string();
    fetch::cached(app, &place, format!("tmdb {path}?{text}"), async move {
        if key.is_empty() {
            return Err(Failure::Other("TMDB has no key in the settings file".into()));
        }
        let value = fetch::json("TMDB", with_key(request, &key)).await?;
        let seconds = keep(&path, &value, cache_seconds);
        Ok((value, seconds))
    })
    .await
}

/// The old kind of key goes in the address, the long token does not.
pub fn with_key(request: RequestBuilder, key: &str) -> RequestBuilder {
    let old = key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit());
    if old { request.query(&[("api_key", key)]) } else { request.bearer_auth(key) }
}

/// A new title gets its IMDb link on TMDB within days, so an answer without
/// one is asked again sooner.
fn keep(path: &str, value: &Value, seconds: i64) -> i64 {
    let nothing = |v: &Value| v.as_array().is_none_or(|list| list.is_empty());
    if path.starts_with("/find/") && nothing(&value["movie_results"]) && nothing(&value["tv_results"]) {
        return seconds.min(3600);
    }
    let external = &value["external_ids"];
    if external.is_object() && external["imdb_id"].as_str().is_none_or(str::is_empty) {
        return seconds.min(6 * 3600);
    }
    seconds
}

/// The TMDB entry for an IMDb id: id, names, original language and date.
/// None when TMDB has no film (or series) with that id.
pub async fn find(app: &App, kind: Kind, imdb: &str) -> Result<Option<Value>> {
    let mut found = get(app, &format!("/find/{imdb}"), &[("external_source", "imdb_id")], 86400).await?;
    let list = match kind {
        Kind::Movie => &mut found["movie_results"],
        Kind::Series => &mut found["tv_results"],
    };
    Ok(list.get_mut(0).map(Value::take))
}

/// The name releases are uploaded under. Danish uploads of Badehotellet are
/// never called "Seaside Hotel", so Nordic titles keep their own name. Korean
/// or French titles are uploaded under the English one.
pub fn search_name<'a>(name: &'a str, original: &'a str, language: &str) -> &'a str {
    let nordic = matches!(language.trim().to_ascii_lowercase().as_str(), "da" | "sv" | "no" | "nb" | "nn");
    if nordic && !original.trim().is_empty() { original.trim() } else { name.trim() }
}
