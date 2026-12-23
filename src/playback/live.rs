//! Who is watching right now, and the limit per person.
use crate::{app::App, model::Viewer, streams::Choice};

#[derive(Default)]
pub struct State {}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Playing {
    pub key: String,
    pub person: String,
    pub title: String,
    pub quality: String,
    pub release_name: String,
    pub indexer: String,
    pub address: String,
    pub started_at: i64,
    pub last_at: i64,
    pub position_percent: u8,
    pub bits_per_second: u64,
}

/// One video answer. Dropping it ends the transfer.
pub struct Transfer {}

impl Transfer {
    pub fn sent(&self, _bytes: u64) {
        todo!()
    }
    /// Resolves when the owner stopped this playback.
    pub async fn stopped(&self) {
        todo!()
    }
}

/// `Err` holds the Danish text to show instead of the video.
pub fn begin(_app: &App, _viewer: &Viewer, _choice: &Choice, _size: u64, _start: u64) -> Result<Transfer, String> {
    todo!()
}

pub fn now_playing(_app: &App) -> Vec<Playing> {
    todo!()
}

pub fn stop(_app: &App, _key: &str) -> bool {
    todo!()
}
