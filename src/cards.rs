//! Orders the choices and writes the Danish cards. Pure.
use crate::model::{Candidate, Card, Target, Title, Viewer};

/// Best first, duplicates merged, already limited to what a TV shows.
pub fn rank(_viewer: &Viewer, _target: &Target, _title: &Title, _candidates: Vec<Candidate>) -> Vec<Candidate> {
    todo!()
}

pub fn card(_viewer: &Viewer, _target: &Target, _title: &Title, _candidate: &Candidate) -> Card {
    todo!()
}

/// `1080p`, `4K`, … for history and the live view.
pub fn quality(_candidate: &Candidate) -> String {
    todo!()
}
