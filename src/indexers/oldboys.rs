use anyhow::Result;

use crate::{
    app::App,
    config::Indexer,
    model::{Release, Target, Title},
};

#[derive(Default)]
pub struct State {}

pub async fn search(_app: &App, _indexer: &Indexer, _target: &Target, _title: &Title, _background: bool) -> Result<Vec<Release>> {
    todo!()
}

pub async fn download(_app: &App, _indexer: &Indexer, _release: &Release, _background: bool) -> Result<Vec<u8>> {
    todo!()
}
