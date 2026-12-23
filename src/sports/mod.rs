//! WWE, AEW, UFC and boxing: the menus and what to search for.
pub mod boxing;
pub mod ufc;
pub mod wrestling;

use serde_json::Value;

use crate::{
    app::App,
    catalog::data::Item,
    model::{Target, Title},
};

#[derive(Default)]
pub struct State {}

/// None when `row` is not a sports row.
pub async fn row(_app: &App, _row: &str) -> Option<Vec<Item>> {
    todo!()
}

pub async fn title(_app: &App, _target: &Target) -> Option<Title> {
    todo!()
}

pub async fn page(_app: &App, _id: &str) -> Option<Value> {
    todo!()
}
