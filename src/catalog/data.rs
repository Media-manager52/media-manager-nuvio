//! The built catalog: `catalog-snapshot.json`, the same format as today.
use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
};

use serde::{Deserialize, Serialize};

use crate::{
    app::App,
    model::{Kind, Profile},
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub tmdb_id: u32,
    pub id: String,
    pub r#type: String,
    pub name: String,
    pub poster: String,
    pub background: String,
    #[serde(rename = "releaseInfo")]
    pub release_info: String,
    #[serde(rename = "imdbRating")]
    pub imdb_rating: Option<f64>,
    pub genres: Vec<String>,
    pub description: String,
    pub language: String,
    pub age: Option<u8>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub generated_at: String,
    pub source: String,
    pub catalogs: HashMap<String, Vec<Item>>,
}

#[derive(Default)]
pub struct State {
    pub main: RwLock<Arc<Snapshot>>,
    pub kids: RwLock<Arc<Snapshot>>,
}

/// Reads the files again when they changed. Teen and Kids share one file.
pub fn current(_app: &App, _profile: Profile) -> Arc<Snapshot> {
    todo!()
}

/// The item for an id in any row of the profile's catalog.
pub fn lookup(_app: &App, _profile: Profile, _kind: Kind, _id: &str) -> Option<Item> {
    todo!()
}
