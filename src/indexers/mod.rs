//! Talks to the indexers and keeps their limits.
pub mod budget;
pub mod newznab;
pub mod oldboys;

use anyhow::{Result, bail};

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
/// `background`: must leave room for people who are waiting. The second value
/// is true when the indexer has more, which the next call may bring.
pub async fn search(app: &App, indexer: &Indexer, target: &Target, title: &Title, background: bool) -> Result<(Vec<Release>, bool)> {
    match indexer.kind.as_str() {
        "oldboys" => {
            let releases = oldboys::search(app, indexer, target, title, background).await?;
            Ok((releases, oldboys::unfinished(app, indexer, target, title)))
        }
        _ => newznab::search(app, indexer, target, title, background).await,
    }
}

/// Tries an indexer before it is saved. The test has its own name in the budget:
/// a wrong new key must not stop the one in use. Errors are Danish sentences.
pub async fn test(app: &App, indexer: &Indexer) -> Result<()> {
    let name = &indexer.name;
    let trial = Indexer { name: format!("{name} (prøve)"), searches_per_day: 0, grabs_per_day: 0, ..indexer.clone() };
    let tested = match indexer.kind.as_str() {
        "oldboys" => oldboys::check(app, &trial).await,
        _ => newznab::check(app, &trial).await,
    };
    let Err(error) = tested else {
        budget::passed(app, &trial, indexer);
        return Ok(());
    };
    tracing::info!("indexer test: {error:#}");
    let text = error.to_string();
    let says = |words: &[&str]| words.iter().any(|word| text.contains(word));
    if says(&["refused the key", "HTTP 401", "HTTP 403"]) {
        // The next try has another key and need not wait for this one's pause.
        budget::forget(app, &trial);
        bail!("{name} afviste nøglen. Kontrollér, at hele nøglen er kopieret, og at din konto er aktiv.");
    } else if says(&["left today", "are used"]) {
        bail!("Dagens søgninger hos {name} er brugt, så nøglen kan ikke prøves. Prøv igen i morgen.");
    } else if says(&["must not be asked", "HTTP 429", "HTTP 503", "is busy"]) {
        bail!("{name} beder om en pause. Prøv igen om nogle minutter.");
    } else if says(&["did not say which searches", "not a search result", "not JSON", "has no list", "HTTP 404", "could not do this"]) {
        bail!("Adressen svarer, men ikke som en indexer. Kontrollér API-adressen på {name}s hjemmeside.");
    }
    bail!("{name} svarer ikke lige nu. Kontrollér adressen, eller prøv igen om lidt.")
}

/// The NZB file of one release.
pub async fn download(app: &App, indexer: &Indexer, release: &Release, background: bool) -> Result<Vec<u8>> {
    match indexer.kind.as_str() {
        "oldboys" => oldboys::download(app, indexer, release, background).await,
        _ => newznab::download(app, indexer, release, background).await,
    }
}
