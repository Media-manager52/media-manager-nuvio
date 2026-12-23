//! `/stream`: puts library, prepared files and search together into cards.
use crate::{
    app::App,
    model::{Candidate, Card, Target, Title, Viewer},
};

#[derive(Default)]
pub struct State {}

/// Fast when something is ready; never waits longer than the TV allows.
pub async fn list(_app: &App, _viewer: &Viewer, _target: &Target) -> Vec<Card> {
    todo!()
}

#[derive(Clone, Debug)]
pub struct Choice {
    pub target: Target,
    pub title: Title,
    pub candidate: Candidate,
    pub list_id: String,
    pub rank: u32,
}

/// The choice behind a play address.
pub fn choice(_app: &App, _id: &str) -> Option<Choice> {
    todo!()
}

/// The next choices of the same list, for when this one cannot play.
pub fn alternatives(_app: &App, _choice: &Choice) -> Vec<Choice> {
    todo!()
}

/// Ranked choices without cards, for the nightly preparation.
pub async fn ranked(_app: &App, _viewer: &Viewer, _target: &Target, _background: bool) -> anyhow::Result<Vec<Choice>> {
    todo!()
}
