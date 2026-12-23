//! Nuvio's collection tiles and their pictures.
use axum::response::Response;
use serde_json::Value;

use crate::{app::App, model::Viewer};

pub async fn collections(_app: &App, _viewer: &Viewer) -> Value {
    todo!()
}

pub async fn art(_app: &App, _file: &str) -> Response {
    todo!()
}
