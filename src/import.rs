//! `mm import <folder>`: one-time move from the old Media Manager. Reads the
//! files `tools/export-old.sh` wrote. Running it twice changes nothing.
use std::path::Path;

use anyhow::Result;

use crate::app::App;

pub fn run(_app: &App, _folder: &Path) -> Result<String> {
    todo!()
}
