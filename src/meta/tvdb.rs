use anyhow::Result;
use serde_json::Value;

use crate::app::App;

pub async fn get(_app: &App, _path: &str, _cache_seconds: i64) -> Result<Value> {
    todo!()
}
