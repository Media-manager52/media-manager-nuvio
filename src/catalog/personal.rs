//! Rows that depend on the person or the day: new and coming episodes, ready to
//! start, and the watchlist.
use crate::{
    app::App,
    catalog::data::Item,
    model::{Target, Viewer},
};

/// None when `row` is not one of these rows.
pub async fn row(_app: &App, _viewer: &Viewer, _row: &str) -> Option<Vec<Item>> {
    todo!()
}

pub fn watchlist(_app: &App, _person_id: &str) -> Vec<Item> {
    todo!()
}

pub fn watchlist_set(_app: &App, _person_id: &str, _item: &Item, _on: bool) -> anyhow::Result<()> {
    todo!()
}

/// What people probably open tonight: next episodes first.
pub async fn likely_tonight(_app: &App) -> Vec<Target> {
    todo!()
}
