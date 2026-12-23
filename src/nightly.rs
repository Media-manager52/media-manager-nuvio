//! Prepares and measures titles before anybody asks for them.
use anyhow::Result;

use crate::app::App;

#[derive(Default)]
pub struct State {}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Report {
    pub finished_at: i64,
    pub measured: u32,
    pub failed: u32,
    pub skipped: u32,
    pub stopped_because: String,
}

pub async fn run(_app: &App) -> Result<Report> {
    todo!()
}

/// Somebody is close to the end of an episode: get the next one ready.
pub fn next_episode(_app: &App, _viewer: &crate::model::Viewer, _playing: &crate::streams::Choice) {
    todo!()
}
