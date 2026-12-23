use crate::{app::App, model::Target};

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Watched {
    pub id: String,
    pub person_id: String,
    pub person: String,
    pub target: String,
    pub title_id: String,
    pub title: String,
    pub poster: Option<String>,
    pub quality: String,
    pub release_name: String,
    pub indexer: String,
    pub started_at: i64,
    pub last_at: i64,
    pub percent: u8,
}

/// Newest first; `person_id` empty for everybody.
pub fn recent(_app: &App, _person_id: &str, _limit: u32) -> Vec<Watched> {
    todo!()
}

/// Series this person is in the middle of, with the last episode seen.
pub fn series_in_progress(_app: &App, _person_id: &str) -> Vec<Target> {
    todo!()
}
