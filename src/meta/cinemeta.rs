use anyhow::Result;
use serde_json::Value;

use crate::{app::App, model::Kind};

pub async fn meta(_app: &App, _kind: Kind, _imdb: &str) -> Result<Value> {
    todo!()
}
