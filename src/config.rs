//! One settings file, `config.toml`, holds everything including keys. It must
//! be readable by the owner only. The page Forbindelser changes it (`setup.rs`).
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The file these settings came from.
    #[serde(skip)]
    pub path: PathBuf,
    /// Where the addon and the owner's page listen, e.g. `0.0.0.0:7000`.
    pub listen: String,
    /// The addon's public address, without a trailing slash.
    pub public_url: String,
    /// Holds `mm.sqlite`, the catalog files, artwork and backups.
    pub data_dir: PathBuf,
    /// Opens the owner's page. At least 32 characters.
    pub admin_password: String,
    pub usenet: Usenet,
    pub altmount: AltMount,
    pub keys: Keys,
    pub indexers: Vec<Indexer>,
    /// `HH:MM` in Danish time; empty turns the job off.
    pub catalog_time: String,
    pub measure_time: String,
    pub backup_time: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AltMount {
    pub url: String,
    pub api_key: String,
    /// The read-only folder where AltMount shows its files.
    pub mount: PathBuf,
    pub category: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keys {
    pub tmdb: String,
    pub tvdb: String,
    pub mdblist: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Indexer {
    pub name: String,
    /// `newznab` or `oldboys`.
    pub kind: String,
    pub url: String,
    pub api_key: String,
    pub username: String,
    pub password: String,
    /// Shortest pause between two requests.
    pub pause_ms: u64,
    /// 0: no limit known.
    pub searches_per_day: u32,
    pub grabs_per_day: u32,
    /// Leave sport out (OldBoys has none).
    pub no_sport: bool,
    pub disabled: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Usenet {
    pub mode: Mode,
    pub providers_file: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Altmount,
    Native,
    Auto,
}

macro_rules! hide_keys {
    ($($t:ident: $($f:ident),*;)*) => {$(
        impl std::fmt::Debug for $t {
            fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.debug_struct(stringify!($t))$(.field(stringify!($f), &self.$f))*.finish_non_exhaustive()
            }
        }
    )*};
}
hide_keys! { AltMount: url, mount, category; Keys: ; Indexer: name, kind; }

impl Config {
    pub fn usenet_providers_path(&self) -> Option<PathBuf> {
        if !self.usenet.providers_file.as_os_str().is_empty() {
            return Some(self.usenet.providers_file.clone());
        }
        let path = self.data_dir.join("providers.toml");
        path.is_file().then_some(path)
    }

    pub fn load(path: &Path) -> Result<Config> {
        let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        Self::parse(&text, path)
    }

    pub(crate) fn parse(text: &str, path: &Path) -> Result<Config> {
        // The TOML error quotes the line it stopped at, which can hold a key.
        let mut config: Config = toml::from_str(text)
            .map_err(|e| anyhow::anyhow!("{} is not valid near byte {}", path.display(), e.span().map_or(0, |s| s.start)))?;
        config.public_url = config.public_url.trim_end_matches('/').into();
        config.altmount.url = config.altmount.url.trim_end_matches('/').into();
        if config.altmount.category.is_empty() {
            config.altmount.category = "nuvio".into();
        }
        if config.admin_password.len() < 32 {
            bail!("admin_password must be at least 32 characters");
        }
        if config.data_dir.as_os_str().is_empty() || config.listen.is_empty() || config.public_url.is_empty() {
            bail!("listen, public_url and data_dir must be set");
        }
        config.path = path.into();
        Ok(config)
    }
}
