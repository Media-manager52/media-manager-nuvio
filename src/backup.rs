//! A checked copy of the database and the settings file every night.
use std::path::PathBuf;

use anyhow::Result;

use crate::app::App;

pub async fn run(_app: &App) -> Result<PathBuf> {
    todo!()
}

/// Newest first: name, bytes, Unix seconds.
pub fn list(_app: &App) -> Vec<(String, u64, i64)> {
    todo!()
}
