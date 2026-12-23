//! Reads the real languages, picture and length of a prepared file.
use crate::{
    app::App,
    model::{Candidate, Measured, Target},
};

#[derive(Default)]
pub struct State {}

/// Runs ffprobe with a time and byte limit and saves the answer for this exact upload.
pub async fn measure(_app: &App, _target: &Target, _candidate: &Candidate, _path: &str) -> anyhow::Result<Measured> {
    todo!()
}

/// Puts saved measurements on the candidates (a season pack's first episode
/// speaks for the whole pack).
pub fn apply(_app: &App, _target: &Target, _candidates: &mut [Candidate]) {
    todo!()
}
