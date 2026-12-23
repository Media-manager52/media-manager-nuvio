//! A short video that shows a Danish text, for players that show no errors.
use axum::response::Response;

use crate::app::App;

pub async fn video(_app: &App, _text: &str) -> Response {
    todo!()
}
