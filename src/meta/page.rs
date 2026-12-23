use serde_json::Value;

use crate::{app::App, model::Viewer};

/// `/meta/{kind}/{id}` for Stremio and Nuvio, in Danish.
pub async fn page(_app: &App, _viewer: &Viewer, _kind: &str, _id: &str) -> Option<Value> {
    todo!()
}

/// The search row: `kind` and what the person typed.
pub async fn search(_app: &App, _viewer: &Viewer, _kind: &str, _text: &str) -> Vec<Value> {
    todo!()
}
