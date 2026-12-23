//! Reads a release name. Pure: no network, no database.
use crate::model::NameFacts;

pub fn parse(_name: &str) -> NameFacts {
    todo!()
}

/// The name in the form used to recognise the same upload at two indexers.
pub fn same_upload_key(_name: &str) -> String {
    todo!()
}

/// A title for comparing: no accents, case, punctuation or articles that differ.
pub fn title_key(_title: &str) -> String {
    todo!()
}
