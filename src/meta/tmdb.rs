use anyhow::Result;
use serde_json::Value;

use crate::app::App;

/// GET below `https://api.themoviedb.org/3`, cached for `cache_seconds`.
pub async fn get(_app: &App, _path: &str, _query: &[(&str, &str)], _cache_seconds: i64) -> Result<Value> {
    todo!()
}
