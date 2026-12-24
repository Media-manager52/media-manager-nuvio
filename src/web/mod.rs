//! The owner's page and each person's own page. Plain HTML from the server.
pub mod min_side;
pub mod owner;

use std::time::Duration;

use axum::body::{Body, Bytes, to_bytes};

/// A form of at most `most` bytes. None: too large, or not here in time.
async fn form(body: Body, most: usize) -> Option<Bytes> {
    const WAIT: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(10) };
    tokio::time::timeout(WAIT, to_bytes(body, most)).await.ok()?.ok()
}
