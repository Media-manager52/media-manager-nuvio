use std::{
    ops::Deref,
    sync::{Arc, Mutex, PoisonError, RwLock},
};

use crate::{altmount, catalog, config::Config, db::Db, indexers, measure, nightly, people, playback, search, sports, streams};

/// Cheap to clone; every part gets it. Each part keeps its own state type.
#[derive(Clone)]
pub struct App {
    /// The settings when this work began. A request or a playing film keeps
    /// them to its end; what goes on for ever takes `current` each round.
    pub config: Arc<Config>,
    shared: Arc<Inner>,
}

pub struct Inner {
    newest: RwLock<Arc<Config>>,
    /// Held while the settings file is read, changed and written.
    pub saving: Mutex<()>,
    pub db: Db,
    /// No redirects to another host with a key: use `http_no_redirect` for those.
    pub http: reqwest::Client,
    pub http_no_redirect: reqwest::Client,
    pub search: search::State,
    pub indexers: indexers::State,
    pub altmount: altmount::State,
    pub measure: measure::State,
    pub streams: streams::State,
    pub playback: playback::State,
    pub people: people::State,
    pub catalog: catalog::data::State,
    pub sports: sports::State,
    pub nightly: nightly::State,
    /// Base addresses of outside services; tests point them at a local server.
    pub hosts: Hosts,
}

#[derive(Clone, Debug)]
pub struct Hosts {
    pub tmdb: String,
    pub tvdb: String,
    pub cinemeta: String,
    pub mdblist: String,
    pub wikipedia: String,
    pub sportsdb: String,
    pub images: String,
}

impl Default for Hosts {
    fn default() -> Self {
        Hosts {
            tmdb: "https://api.themoviedb.org/3".into(),
            tvdb: "https://api4.thetvdb.com/v4".into(),
            cinemeta: "https://v3-cinemeta.strem.io".into(),
            mdblist: "https://api.mdblist.com".into(),
            wikipedia: "https://en.wikipedia.org".into(),
            sportsdb: "https://www.thesportsdb.com/api/v1/json/123".into(),
            images: "https://image.tmdb.org/t/p".into(),
        }
    }
}

impl Deref for App {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.shared
    }
}

impl App {
    pub fn new(config: Config, db: Db) -> App {
        Self::with_hosts(config, db, Hosts::default())
    }

    pub fn with_hosts(config: impl Into<Arc<Config>>, db: Db, hosts: Hosts) -> App {
        let client = || {
            reqwest::Client::builder()
                .user_agent("media-manager/1")
                .connect_timeout(std::time::Duration::from_secs(10))
                .timeout(std::time::Duration::from_secs(60))
                .local_address(std::net::IpAddr::from([0, 0, 0, 0]))
        };
        let config = config.into();
        let shared = Arc::new(Inner {
            http: client().build().expect("HTTP client"),
            http_no_redirect: client().redirect(reqwest::redirect::Policy::none()).build().expect("HTTP client"),
            newest: RwLock::new(config.clone()),
            saving: Mutex::default(),
            db,
            hosts,
            search: Default::default(),
            indexers: Default::default(),
            altmount: Default::default(),
            measure: Default::default(),
            streams: Default::default(),
            playback: Default::default(),
            people: Default::default(),
            catalog: Default::default(),
            sports: Default::default(),
            nightly: Default::default(),
        });
        App { config, shared }
    }

    /// The same app with the settings as they are now.
    pub fn current(&self) -> App {
        let config = self.shared.newest.read().unwrap_or_else(PoisonError::into_inner).clone();
        App { config, shared: self.shared.clone() }
    }

    pub fn use_config(&self, config: Config) {
        *self.shared.newest.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(config);
    }

    /// An app with an empty database and `folder` for its files.
    #[cfg(test)]
    pub fn test(folder: &std::path::Path, change: impl FnOnce(&mut Config, &mut Hosts)) -> App {
        // Nothing in a test may reach the internet by accident.
        let nowhere = || "http://127.0.0.1:9".to_string();
        let mut hosts = Hosts {
            tmdb: nowhere(),
            tvdb: nowhere(),
            cinemeta: nowhere(),
            mdblist: nowhere(),
            wikipedia: nowhere(),
            sportsdb: nowhere(),
            images: nowhere(),
        };
        let mut config = Config {
            listen: "127.0.0.1:0".into(),
            public_url: "https://addon.test".into(),
            data_dir: folder.into(),
            admin_password: "test-password-test-password-test".into(),
            ..Default::default()
        };
        config.altmount.mount = folder.join("mount");
        change(&mut config, &mut hosts);
        Self::with_hosts(config, Db::memory(), hosts)
    }
}
