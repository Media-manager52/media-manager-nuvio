use axum::{http::HeaderMap, response::Response};

use crate::{app::App, model::Viewer};

#[derive(Default)]
pub struct State {}

/// `GET|HEAD /usenet/{id}`: prepares when needed, then sends the asked range.
/// `X-MM-Prepare: 1` only prepares and answers 204.
pub async fn play(_app: App, _viewer: Viewer, _id: String, _headers: HeaderMap, _head: bool) -> Response {
    todo!()
}
