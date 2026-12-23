//! Hands an NZB to AltMount and waits until the video can be read.
use crate::{
    app::App,
    model::{Candidate, Target},
};

#[derive(Default)]
pub struct State {}

#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    /// The articles are gone; this upload can never play.
    Dead,
    /// AltMount or the indexer could not open this upload.
    Failed,
    /// The upload plays but does not hold the asked episode.
    EpisodeMissing,
    /// AltMount or the indexer is not answering; nothing is wrong with the upload.
    Unavailable,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prepared {
    /// Path below the mount, starting with `/`.
    pub path: String,
    pub size: u64,
}

/// Reuses a prepared file when it is still there; else downloads the NZB and
/// prepares it. Two calls for one upload share the work.
pub async fn prepare(_app: &App, _target: &Target, _candidate: &Candidate, _background: bool) -> Result<Prepared, Failure> {
    todo!()
}

/// The full path of a prepared file, refused when it leaves the mount.
pub fn on_mount(_app: &App, _path: &str) -> Option<std::path::PathBuf> {
    todo!()
}

/// Prepared files for a target, also from season packs, that are still there.
pub fn ready_for(_app: &App, _target: &Target) -> Vec<Candidate> {
    todo!()
}

/// `Ok` with AltMount's version when it answers.
pub async fn status(_app: &App) -> anyhow::Result<String> {
    todo!()
}
