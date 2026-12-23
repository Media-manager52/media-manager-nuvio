//! Pauses, daily limits and cool-downs per indexer. They survive a restart.
use anyhow::Result;

use crate::{app::App, config::Indexer};

#[derive(Default)]
pub struct State {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    Search,
    Grab,
}

/// Held while one request runs; the next request to the indexer waits for it.
pub struct Permit {}

/// Waits for the indexer's pause and counts the request, or fails when the
/// indexer is cooling down or its daily limit is used. Background requests
/// keep a reserve free for people.
pub async fn permit(_app: &App, _indexer: &Indexer, _use: Use, _background: bool) -> Result<Permit> {
    todo!()
}

/// The indexer said stop (429, 503, limit reached): nothing is sent before then.
pub fn cool_down(_app: &App, _indexer: &Indexer, _seconds: u64) {
    todo!()
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Usage {
    pub indexer: String,
    pub searches_today: u32,
    pub grabs_today: u32,
    pub cooling_down_until: Option<i64>,
}

pub fn usage(_app: &App) -> Vec<Usage> {
    todo!()
}
