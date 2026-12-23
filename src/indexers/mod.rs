//! Talks to the indexers and keeps their limits.
pub mod budget;
pub mod newznab;
pub mod oldboys;

use anyhow::Result;

use crate::{
    app::App,
    config::Indexer,
    model::{Release, Target, Title},
};

#[derive(Default)]
pub struct State {
    pub budget: budget::State,
    pub oldboys: oldboys::State,
}

/// Raw answers for one title from one indexer. Not matched or ranked.
/// `background`: must leave room for people who are waiting.
pub async fn search(app: &App, indexer: &Indexer, target: &Target, title: &Title, background: bool) -> Result<Vec<Release>> {
    match indexer.kind.as_str() {
        "oldboys" => oldboys::search(app, indexer, target, title, background).await,
        _ => newznab::search(app, indexer, target, title, background).await,
    }
}

/// The NZB file of one release.
pub async fn download(app: &App, indexer: &Indexer, release: &Release, background: bool) -> Result<Vec<u8>> {
    match indexer.kind.as_str() {
        "oldboys" => oldboys::download(app, indexer, release, background).await,
        _ => newznab::download(app, indexer, release, background).await,
    }
}
