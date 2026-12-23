use axum::Router;

use crate::app::App;

/// Everything below `/{token}/min-side`. Handlers find the person with
/// `crate::server::viewer`.
pub fn routes() -> Router<App> {
    Router::new()
}
