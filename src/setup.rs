//! The settings file, and what the page Forbindelser does with it. The page
//! itself is `web/owner/connections.rs`.
//!
//! In Cosmos the owner is known by a credential Cosmos adds on the
//! administrators' address only. The address for the TVs shares the port but
//! must never show the owner's pages.
pub mod connections;
#[cfg(test)]
mod tests;

use std::{
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::PoisonError,
};

use anyhow::{Context, Result, anyhow, ensure};
use axum::http::{HeaderMap, header};
use subtle::ConstantTimeEq;

use crate::{
    app::App,
    config::{AltMount, Config},
};

pub const NOT_READY: &str = "Media Manager er ikke sat op endnu. Åbn Media Manager i din browser, og følg “Kom i gang”.";

pub fn enabled() -> bool {
    std::env::var_os("MM_COSMOS_TOKEN").is_some()
}

fn valid_token(token: &str) -> bool {
    token.len() >= 32 && !token.contains("{Passwords.")
}

fn matches_token(headers: &HeaderMap, token: &str) -> bool {
    valid_token(token)
        && headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .is_some_and(|s| bool::from(token.as_bytes().ct_eq(s.as_bytes())))
}

pub fn authorized(headers: &HeaderMap) -> bool {
    std::env::var("MM_COSMOS_TOKEN").is_ok_and(|token| matches_token(headers, &token))
}

/// Can Nuvio find and play anything? Asks nobody.
pub fn ready(app: &App) -> bool {
    let config = &app.config;
    !config.keys.tmdb.is_empty() && !config.altmount.api_key.is_empty() && config.indexers.iter().any(|i| !i.disabled)
}

/// The settings file of a new Cosmos install: addresses, but no connections.
pub fn create(path: &Path) -> Result<()> {
    let read = |name: &str| std::env::var(name).with_context(|| format!("{name} mangler i Cosmos"));
    ensure!(valid_token(&read("MM_COSMOS_TOKEN")?), "Cosmos skal oprette en nøgle på mindst 32 tegn");
    let config = first(path, read("MM_PUBLIC_URL")?, read("MM_ALTMOUNT_URL")?)?;
    write(path, &config).with_context(|| format!("{} kan ikke skrives", path.display()))
}

fn first(path: &Path, public_url: String, altmount: String) -> Result<Config> {
    ensure!(site(&public_url, "https") && site(&altmount, "http"), "Kontrollér adresserne i Cosmos");
    Ok(Config {
        listen: "0.0.0.0:7000".into(),
        public_url,
        data_dir: path.parent().unwrap_or(Path::new("/data")).into(),
        admin_password: hex::encode(rand::random::<[u8; 32]>()),
        altmount: AltMount { url: altmount, mount: "/mnt/altmount".into(), category: "nuvio".into(), api_key: String::new() },
        backup_time: "03:30".into(),
        catalog_time: "03:45".into(),
        // Off: nothing is asked for before somebody opens a title.
        measure_time: String::new(),
        ..Default::default()
    })
}

/// A bare address: no user, key or other parameters in it.
fn site(value: &str, scheme: &str) -> bool {
    url::Url::parse(value).is_ok_and(|u| {
        u.scheme() == scheme
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
    })
}

/// Changes the file and then the running program. It starts from the file, so
/// what the owner wrote there by hand since the start stays and also counts.
pub fn change(app: &App, edit: impl FnOnce(&mut Config) -> Result<()>) -> Result<()> {
    let _saving = app.saving.lock().unwrap_or_else(PoisonError::into_inner);
    let path = &app.config.path;
    let mut config = Config::load(path).map_err(|error| {
        tracing::error!("settings: {error:#}");
        anyhow!("Indstillingsfilen config.toml kan ikke læses.")
    })?;
    edit(&mut config)?;
    write(path, &config).map_err(|error| {
        tracing::error!("settings: {error:#}");
        anyhow!("Indstillingerne kunne ikke gemmes. Kontrollér, at Media Manager må skrive i sin datamappe, og at disken ikke er fuld.")
    })?;
    // These two are in use and need a restart.
    config.listen = app.config.listen.clone();
    config.data_dir = app.config.data_dir.clone();
    app.use_config(config);
    Ok(())
}

/// Written beside the file, checked and renamed: a power cut leaves the old
/// file or the new one, never half of one.
fn write(path: &Path, config: &Config) -> Result<()> {
    // The error could quote a key.
    let text = toml::to_string(config).map_err(|_| anyhow!("the settings cannot be written as TOML"))?;
    let temporary: PathBuf = path.with_extension("toml.new");
    let _ = std::fs::remove_file(&temporary);
    let mut file = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&temporary)?;
    let written = (|| {
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Config::load(&temporary)?;
        std::fs::rename(&temporary, path)?;
        anyhow::Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written?;
    // Without this the rename itself could be lost. The file is already in use.
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let _ = std::fs::File::open(folder).and_then(|folder| folder.sync_all());
    Ok(())
}
