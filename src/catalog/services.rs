//! Everything a streaming service shows in Denmark. These rows are kept apart
//! from the catalogs: there are tens of thousands of titles, and the night
//! job, the children's rules and the search ahead must not work through them.
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, PoisonError, RwLock},
    time::SystemTime,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::data::{Item, genres};
use crate::{app::App, model::Kind};

/// What the rows are listed under in Discover.
pub const SHELF: &str = "Alt på streaming";

pub struct Service {
    /// Its tile on the front page.
    pub tile: &'static str,
    pub name: &'static str,
    /// TMDB's number for the service in Denmark.
    pub provider: u32,
}

pub const ALL: [Service; 9] = [
    Service { tile: "mm-hub-dr", name: "DRTV", provider: 620 },
    Service { tile: "mm-hub-tv2", name: "TV 2", provider: 383 },
    Service { tile: "mm-hub-netflix", name: "Netflix", provider: 8 },
    Service { tile: "mm-hub-disney", name: "Disney+", provider: 337 },
    Service { tile: "mm-hub-hbo-max", name: "HBO Max", provider: 1899 },
    Service { tile: "mm-hub-apple-tv", name: "Apple TV+", provider: 350 },
    Service { tile: "mm-hub-prime", name: "Prime Video", provider: 119 },
    Service { tile: "mm-hub-viaplay", name: "Viaplay", provider: 76 },
    // Paramount's own service in Denmark.
    Service { tile: "mm-hub-paramount", name: "SkyShowtime", provider: 1773 },
];

pub struct Shelf {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub service: &'static Service,
}

/// Two rows for each service, series first.
pub fn rows() -> impl Iterator<Item = Shelf> {
    ALL.iter().flat_map(|service| {
        [(Kind::Series, "serier"), (Kind::Movie, "film")].map(|(kind, word)| Shelf {
            id: format!("alt-{}-{word}", service.tile.trim_start_matches("mm-hub-")),
            name: format!("Alle {word} på {}", service.name),
            kind,
            service,
        })
    })
}

/// `services.json`.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// Row to titles (`movie 603`), most popular first.
    pub rows: HashMap<String, Vec<String>>,
    pub titles: HashMap<String, Known>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    /// The day it was looked up, counted from year 1.
    pub day: i32,
    /// None: TMDB has nothing to show for it.
    pub item: Option<Item>,
}

pub fn key(kind: Kind, id: u32) -> String {
    format!("{} {id}", kind.as_str())
}

/// The file as it is served.
#[derive(Default)]
pub struct Services {
    rows: HashMap<String, Vec<Arc<Item>>>,
    pub genres: HashMap<String, Vec<String>>,
    ids: HashMap<(Kind, String), Arc<Item>>,
}

impl Services {
    pub fn new(saved: Saved) -> Services {
        let titles: HashMap<String, Arc<Item>> =
            saved.titles.into_iter().filter_map(|(key, known)| Some((key, Arc::new(known.item?)))).collect();
        let mut out = Services::default();
        for shelf in rows() {
            let mut seen = HashSet::new();
            let items: Vec<Arc<Item>> =
                saved.rows.get(&shelf.id).into_iter().flatten().filter_map(|key| titles.get(key)).cloned().collect();
            let items: Vec<Arc<Item>> = items.into_iter().filter(|item| seen.insert(item.id.clone())).collect();
            for item in &items {
                out.ids.entry((shelf.kind, item.id.clone())).or_insert_with(|| item.clone());
            }
            if !items.is_empty() {
                out.genres.insert(shelf.id.clone(), genres::options(items.iter().map(|item| item.genres.as_slice())));
                out.rows.insert(shelf.id, items);
            }
        }
        out
    }

    pub fn row(&self, id: &str) -> &[Arc<Item>] {
        self.rows.get(id).map_or(&[], Vec::as_slice)
    }

    pub fn lookup(&self, kind: Kind, id: &str) -> Option<&Item> {
        self.ids.get(&(kind, id.to_string())).map(Arc::as_ref)
    }

    /// The rows with titles of one tile.
    pub fn of_tile(&self, tile: &str) -> Vec<Shelf> {
        rows().filter(|shelf| shelf.service.tile == tile && !self.row(&shelf.id).is_empty()).collect()
    }
}

type Held = (Option<(SystemTime, u64)>, Arc<Services>);

#[derive(Default)]
pub struct State(RwLock<Held>);

pub fn path(app: &App) -> PathBuf {
    app.config.data_dir.join("services.json")
}

/// None when there is no file yet.
pub fn read(app: &App) -> Result<Option<Saved>> {
    let path = path(app);
    match std::fs::read(&path) {
        Ok(raw) => serde_json::from_slice(&raw).with_context(|| format!("{} is not valid", path.display())).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

/// The rows as they are now. One that cannot be read changes nothing.
pub fn current(app: &App) -> Arc<Services> {
    let stamp = || std::fs::metadata(path(app)).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    let slot = &app.catalog.services.0;
    {
        let held = slot.read().unwrap_or_else(PoisonError::into_inner);
        if held.0 == stamp() {
            return held.1.clone();
        }
    }
    let mut held = slot.write().unwrap_or_else(PoisonError::into_inner);
    let now = stamp();
    if held.0 != now {
        held.0 = now;
        match read(app) {
            Ok(saved) => held.1 = Arc::new(Services::new(saved.unwrap_or_default())),
            Err(error) => tracing::warn!("streaming services: keeping the previous rows: {error:#}"),
        }
    }
    held.1.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_in_order_with_what_is_known() {
        let item = |id: &str| Known { day: 1, item: Some(Item { id: id.into(), r#type: "series".into(), ..Default::default() }) };
        let saved = Saved {
            rows: [("alt-dr-serier".to_string(), ["series 2", "series 1", "series 3", "series 4"].map(String::from).to_vec())].into(),
            titles: [
                ("series 1".to_string(), item("tt1")),
                ("series 2".to_string(), item("tmdb:2")),
                ("series 3".to_string(), Known::default()),
            ]
            .into(),
        };
        let services = Services::new(saved);
        let ids: Vec<&str> = services.row("alt-dr-serier").iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["tmdb:2", "tt1"]);
        assert!(services.lookup(Kind::Series, "tmdb:2").is_some() && services.lookup(Kind::Movie, "tt1").is_none());
        let names = |tile: &str| services.of_tile(tile).into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names("mm-hub-dr"), ["Alle serier på DRTV"]);
        assert!(names("mm-hub-tv2").is_empty());
    }

    #[test]
    fn a_broken_file_keeps_the_rows() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        assert!(current(&app).row("alt-dr-film").is_empty());
        let good = r#"{"rows":{"alt-dr-film":["movie 1"]},"titles":{"movie 1":{"item":{"id":"tt1","type":"movie"}}}}"#;
        for text in [good, "{"] {
            std::fs::write(path(&app), text).unwrap();
            assert_eq!(current(&app).row("alt-dr-film").len(), 1, "{text}");
        }
    }
}
