use axum::Router;

use crate::app::App;

/// Everything below `/admin`, behind the admin password.
pub fn routes() -> Router<App> {
    Router::new()
}
