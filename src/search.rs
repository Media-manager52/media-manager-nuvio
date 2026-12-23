//! Asks every indexer at once and gives the uploads that really are the title.
use anyhow::Result;

use crate::{
    app::App,
    model::{Candidate, Target, Title},
};

#[derive(Default)]
pub struct State {}

#[derive(Clone, Debug, Default)]
pub struct Found {
    /// Matched, with name facts, same upload merged; not ranked.
    pub candidates: Vec<Candidate>,
    /// False when an indexer was slow or failed; such a list is kept briefly.
    pub complete: bool,
}

pub async fn find(_app: &App, _target: &Target, _title: &Title, _background: bool) -> Result<Found> {
    todo!()
}
