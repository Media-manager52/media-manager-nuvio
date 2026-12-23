//! Is this upload the asked film or episode? Pure.
use crate::model::{NameFacts, Release, Target, Title};

/// True only when the upload is, or contains, exactly the asked target.
pub fn matches(_target: &Target, _title: &Title, _release: &Release, _facts: &NameFacts) -> bool {
    todo!()
}
