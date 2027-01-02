//! Private provider storage shared by playback, Forbindelser and the CLI.
use std::{
    fs::{self, File},
    io::{BufRead, Write},
    os::unix::fs::PermissionsExt,
};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    altmount::providers::Provider as Server,
    config::{Config, Mode},
};

#[derive(Default, Deserialize, Serialize)]
pub(super) struct ProviderFile {
    pub providers: Vec<Provider>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct Provider {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub password: Option<String>,
    pub max_connections: Option<usize>,
    pub backup: Option<bool>,
    // Never downgrade an AltMount TLS connection on a nonstandard port.
    pub require_tls: Option<bool>,
}

impl Provider {
    fn matches(&self, server: &Server) -> bool {
        self.host == server.host && self.port == server.port && self.user.as_deref() == Some(&server.username)
    }
}

pub fn mirror(config: &Config, old: Option<&Server>, new: Option<(&Server, &str)>) {
    if config.usenet.mode != Mode::Altmount && update(config, old, new).is_err() {
        tracing::warn!("Kunne ikke opdatere den lokale Usenet-fil.");
    }
}

fn update(config: &Config, old: Option<&Server>, new: Option<(&Server, &str)>) -> Result<()> {
    ensure!(config.usenet.mode != Mode::Altmount, "Vælg native eller auto først.");
    let root = config.data_dir.canonicalize()?;
    let path = config.usenet_providers_path().unwrap_or_else(|| root.join("providers.toml"));
    let parent = path.parent().context("Mangler mappe")?.canonicalize()?;
    ensure!(parent.starts_with(&root) && path.extension().is_some_and(|s| s == "toml"), "Ugyldig sti til providerfil.");
    // Lock the directory, since rename replaces the file inode.
    let directory = File::open(&parent)?;
    directory.lock()?;
    let mut file: ProviderFile = match path.symlink_metadata() {
        Ok(meta) => {
            ensure!(
                meta.is_file() && (config.path.as_os_str().is_empty() || path.canonicalize()? != config.path.canonicalize()?),
                "Ugyldig providerfil."
            );
            toml::from_str(&fs::read_to_string(&path)?).map_err(|_| anyhow::anyhow!("Ugyldig providerfil."))?
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ProviderFile::default(),
        Err(e) => return Err(e.into()),
    };
    let entries = &mut file.providers;
    let previous = old.and_then(|s| entries.iter().position(|p| p.matches(s)));
    if let Some((server, password)) = new.filter(|(s, _)| s.enabled) {
        let current = entries.iter().position(|p| p.matches(server));
        if password.is_empty() && current.is_none() {
            return Ok(());
        }
        ensure!(!server.username.contains(['\r', '\n']) && !password.contains(['\r', '\n']), "Ugyldige loginoplysninger.");
        let index = current.or(previous);
        let saved = index.map(|i| &entries[i]);
        let entry = Provider {
            name: saved.filter(|p| p.name != p.host).map_or_else(|| server.host.clone(), |p| p.name.clone()),
            host: server.host.clone(),
            port: server.port,
            user: Some(server.username.clone()),
            password: if password.is_empty() { saved.and_then(|p| p.password.clone()) } else { Some(password.into()) },
            max_connections: Some(server.max_connections as usize),
            backup: Some(saved.and_then(|p| p.backup).unwrap_or(false)),
            require_tls: if server.tls && !matches!(server.port, 563 | 443) {
                Some(true)
            } else {
                current.and_then(|i| entries[i].require_tls)
            },
        };
        match index {
            Some(i) => entries[i] = entry,
            None => entries.push(entry),
        }
        if let Some(i) = previous
            && Some(i) != index
        {
            entries.remove(i);
        }
    } else {
        let count = entries.len();
        entries.retain(|p| !old.is_some_and(|s| p.matches(s)) && !new.is_some_and(|(s, _)| p.matches(s)));
        if count == entries.len() {
            return Ok(());
        }
    }
    let data = toml::to_string(&file).map_err(|_| anyhow::anyhow!("Ugyldig providerfil."))?;
    let mut tmp = tempfile::NamedTempFile::new_in(&parent)?;
    tmp.as_file().set_permissions(fs::Permissions::from_mode(0o600))?;
    tmp.write_all(data.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    directory.sync_all()?;
    Ok(())
}

pub fn command(config: &Config, args: &[String], input: impl BufRead) -> Result<()> {
    let [action, host, port, connections] = args else { bail!("mm usenet-providers set HOST PORT CONNECTIONS") };
    ensure!(
        action == "set" && !host.is_empty() && host.len() <= 253 && host.bytes().all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)),
        "Ugyldig kommando eller server."
    );
    let mut lines = input.lines();
    let username = lines.next().context("Mangler brugernavn.")??;
    let password = lines.next().context("Mangler adgangskode.")??;
    ensure!(!username.is_empty() && !password.is_empty() && lines.next().is_none(), "Forventer to linjer på stdin.");
    let server = Server {
        host: host.clone(),
        port: port.parse().ok().filter(|n| *n > 0).context("Ugyldig port.")?,
        username,
        max_connections: connections.parse().ok().filter(|n| (1..=500).contains(n)).context("Ugyldigt antal forbindelser.")?,
        enabled: true,
        tls: true,
        ..Default::default()
    };
    update(config, None, Some((&server, &password)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_path_and_cli() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config { data_dir: dir.path().into(), path: dir.path().join("config.toml"), ..Default::default() };
        fs::write(&config.path, "").unwrap();
        let path = dir.path().join("providers.toml");
        let args = ["set", "news.example.org", "563", "8"].map(String::from);
        let run = |c: &Config| command(c, &args, &b"test\n dummy \n"[..]);
        assert!(run(&config).is_err());
        assert!(config.usenet_providers_path().is_none());
        config.usenet.mode = Mode::Native;
        run(&config).unwrap();
        assert_eq!(config.usenet_providers_path(), Some(path.clone()));
        run(&config).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let data = fs::read_to_string(&path).unwrap();
        assert!(super::super::nntp::Client::new(&data).is_ok());
        let file = toml::from_str::<ProviderFile>(&data).ok().unwrap();
        assert_eq!(file.providers.len(), 1);
        assert!(file.providers[0].password.as_deref() == Some(" dummy "));
        config.usenet.providers_file = dir.path().join("other.toml");
        assert_eq!(config.usenet_providers_path().as_ref(), Some(&config.usenet.providers_file));
        run(&config).unwrap();
        assert!(config.usenet.providers_file.exists());
        let external = tempfile::tempdir().unwrap();
        config.usenet.providers_file = external.path().join("providers.toml");
        assert!(run(&config).is_err());
        assert!(!config.usenet.providers_file.exists());
    }

    #[test]
    fn mirror_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config { data_dir: dir.path().into(), ..Default::default() };
        let path = dir.path().join("providers.toml");
        let read = || toml::from_str::<ProviderFile>(&fs::read_to_string(&path).unwrap()).ok().unwrap().providers;
        let server = Server {
            host: "news.example.org".into(),
            port: 563,
            username: "test".into(),
            enabled: true,
            tls: true,
            max_connections: 4,
            ..Default::default()
        };
        mirror(&config, None, Some((&server, "dummy")));
        assert!(!path.exists());
        config.usenet.mode = Mode::Auto;
        mirror(&config, Some(&server), Some((&server, "")));
        assert!(!path.exists());
        mirror(&config, None, Some((&server, "dummy")));
        let mut file = ProviderFile { providers: read() };
        file.providers[0].backup = Some(true);
        fs::write(&path, toml::to_string(&file).unwrap()).unwrap();
        let edited = Server { max_connections: 8, ..server.clone() };
        mirror(&config, Some(&server), Some((&edited, "")));
        let entries = read();
        assert_eq!(entries[0].max_connections, Some(8));
        assert!(entries[0].password.as_deref() == Some("dummy"));
        let moved = Server { port: 8443, ..edited.clone() };
        mirror(&config, Some(&edited), Some((&moved, "replacement")));
        let entries = read();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].matches(&moved) && entries[0].password.as_deref() == Some("replacement"));
        assert_eq!(entries[0].backup, Some(true));
        assert_eq!(entries[0].require_tls, Some(true));
        mirror(&config, Some(&moved), Some((&Server { enabled: false, ..moved.clone() }, "")));
        assert!(read().is_empty());
        mirror(&config, None, Some((&server, "dummy")));
        mirror(&config, Some(&server), None);
        assert!(read().is_empty());
    }
}
