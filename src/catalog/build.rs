//! Builds both snapshots from TMDB and MDBList each night. A failed row keeps
//! yesterday's titles, and a failed build changes nothing.
use anyhow::Result;

use crate::app::App;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Report {
    pub finished_at: i64,
    pub rows: u32,
    pub titles: u32,
    pub problems: Vec<String>,
}

pub async fn run(_app: &App) -> Result<Report> {
    todo!()
}
