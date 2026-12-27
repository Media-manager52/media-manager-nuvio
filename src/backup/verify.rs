//! Offline validation on a recovery host. Never open the configured live data
//! directory or include saved settings, paths or identities in the summary.
use super::{CATALOGS, CONFIG, check};
use crate::{catalog::settings::Settings, config::Config};
use anyhow::{Context, Result, ensure};
use std::path::Path;

pub fn verify(file: &Path) -> Result<String> {
    ensure!(file.is_file(), "Vælg en lokal, dekrypteret backupfil.");
    let saved = check(file)?;
    let config = std::str::from_utf8(saved.file(CONFIG).context("Backuppen mangler config.toml")?)?;
    let parsed = Config::parse(config, Path::new(CONFIG))?;
    ensure!(
        saved.file("data_dir").is_some_and(|p| p.as_slice() == parsed.data_dir.as_os_str().as_encoded_bytes()),
        "Datamappen stemmer ikke med indstillingerne."
    );
    let mut catalogs = 0;
    for name in CATALOGS {
        if let Some(raw) = saved.file(name) {
            serde_json::from_slice::<Settings>(raw).map_err(|_| anyhow::anyhow!("Ugyldig katalogfil i backuppen."))?;
            catalogs += 1;
        }
    }
    let [people, files] = saved.counts;
    Ok(format!("Backup kontrolleret. {people} personer, {files} biblioteksfiler og {catalogs} katalogfiler."))
}
