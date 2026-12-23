use anyhow::Result;
use serde_json::Value;

use super::fetch::{self, Failure};
use crate::{app::App, model::Kind};

fn key(kind: Kind, imdb: &str) -> String {
    format!("cinemeta {} {imdb}", kind.as_str())
}

/// Cinemeta's whole `meta` object for an IMDb id, untouched.
pub async fn meta(app: &App, kind: Kind, imdb: &str) -> Result<Value> {
    let place = app.hosts.cinemeta.trim_end_matches('/').to_string();
    // Its front door refuses a client without a name it knows.
    let request = app.http.get(format!("{place}/meta/{}/{imdb}.json", kind.as_str())).header("User-Agent", "Stremio/1.0");
    fetch::cached(app, &place, key(kind, imdb), async move {
        let mut answer = fetch::json("Cinemeta", request).await?;
        let meta = answer.get_mut("meta").map(Value::take).unwrap_or_default();
        // An unknown title is an empty object, not a 404.
        match meta["name"].as_str() {
            Some(name) if !name.trim().is_empty() => Ok((meta, 6 * 3600)),
            _ => Err(Failure::NotFound),
        }
    })
    .await
}

/// What is already saved, also when it is old. Asks nobody.
pub fn known(app: &App, kind: Kind, imdb: &str) -> Option<Value> {
    fetch::known(app, &key(kind, imdb))
}
