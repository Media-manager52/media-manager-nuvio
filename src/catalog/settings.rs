//! `catalogs.json` and `catalogs-kids.json`, the same format as today.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The ten films most people watch now, with numbers.
pub const TOP: &str = "mm-top-10";
/// New Danish films and series in turn.
pub const DANISH: &str = "mm-dansk";

/// The rows a row of the front page is put together from. They need not be on
/// it themselves.
pub fn made_of(id: &str) -> &'static [&'static str] {
    match id {
        TOP => &["english-movies-populre-film-lige-nu"],
        DANISH => &["danish-movies-nye-danske-film", "danish-series-nyeste-danske-serier"],
        _ => &[],
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Applies to every row.
    #[serde(rename = "match")]
    pub filter: Filter,
    pub libraries: Vec<Library>,
    /// The rows of the front page, in order, also the ones made for each person
    /// (`new-episodes`, `ready-movies`). Empty: every row with `home`, in the
    /// order of the libraries.
    pub front_page: Vec<String>,
    /// IMDb ids kept out of the episode rows.
    pub episodes_exclude: Vec<String>,
    pub danish_titles: bool,
    /// `all` or empty.
    pub danish_posters: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub id: String,
    pub name: String,
    /// `movie` or `series`.
    pub r#type: String,
    #[serde(rename = "match")]
    pub filter: Filter,
    pub prefix: bool,
    pub all_languages: bool,
    pub candidates: u32,
    /// Extra TMDB discover parameters.
    pub tmdb: Map<String, Value>,
    /// MDBList lists: an address or an object; see the old generator.
    pub mdblist: Vec<Value>,
    pub curated: Vec<Value>,
    pub rows: Vec<Row>,
    /// The section `uden-unge` leaves out.
    pub teen: bool,
}

impl Default for Library {
    fn default() -> Self {
        Library {
            id: String::new(),
            name: String::new(),
            r#type: String::new(),
            filter: Filter::default(),
            prefix: true,
            all_languages: false,
            candidates: 0,
            tmdb: Map::new(),
            mdblist: Vec::new(),
            curated: Vec::new(),
            rows: Vec::new(),
            teen: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Row {
    /// A local subset of one fixed row in this same library.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub studio_source: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub studio_ids: Vec<String>,
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub prefix: Option<bool>,
    #[serde(rename = "match")]
    pub filter: Filter,
    /// `created_desc`, `available_desc`, `votes_desc`, `most_voted`,
    /// `rating_desc`, `year_desc`, `year_asc`, `title` or `list`.
    pub sort: String,
    pub limit: u32,
    pub home: bool,
    /// Wide cards with the title in the picture.
    pub wide: bool,
    /// Months (1-12) the row may be on the front page; empty: all year.
    pub home_months: Vec<u32>,
    pub mdblist: Option<Value>,
    pub tmdb: Map<String, Value>,
    pub candidates: u32,
    pub union: bool,
    pub trust_list: bool,
    pub extend_from_snapshot: bool,
    pub all_languages: bool,
    pub available_in: Vec<String>,
    /// `new` or `upcoming`: an episode row covering `days`.
    pub episodes: String,
    pub days: u32,
    /// Filled from what people watched instead of the snapshot.
    pub playback: String,
    pub note: String,
}

impl Default for Row {
    fn default() -> Self {
        Row {
            studio_source: String::new(),
            studio_ids: Vec::new(),
            id: String::new(),
            name: String::new(),
            enabled: true,
            prefix: None,
            filter: Filter::default(),
            sort: String::new(),
            limit: 100,
            home: false,
            wide: false,
            home_months: Vec::new(),
            mdblist: None,
            tmdb: Map::new(),
            candidates: 0,
            union: false,
            trust_list: false,
            extend_from_snapshot: false,
            all_languages: false,
            available_in: Vec::new(),
            episodes: String::new(),
            days: 0,
            playback: String::new(),
            note: String::new(),
        }
    }
}

/// A title rule. Unknown fields are an error, so a typing mistake cannot
/// quietly let a title into a children's row.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Filter {
    pub all: Vec<Filter>,
    pub any: Vec<Filter>,
    pub not: Option<Box<Filter>>,
    pub countries_any: Vec<String>,
    pub genres_any: Vec<String>,
    pub genres_none: Vec<String>,
    pub keywords_any: Vec<String>,
    pub companies_any: Vec<String>,
    pub networks_any: Vec<String>,
    pub collections_any: Vec<Value>,
    pub tmdb_ids_any: Vec<u32>,
    pub status_any: Vec<String>,
    pub original_language_any: Vec<String>,
    pub year: Option<i32>,
    pub year_min: Option<i32>,
    pub year_max: Option<i32>,
    pub rating_min: Option<f64>,
    pub votes_min: Option<u32>,
    pub runtime_min: Option<u32>,
    pub runtime_max: Option<u32>,
    pub title_contains_any: Vec<String>,
    pub title_not_contains_any: Vec<String>,
    pub max_age: Option<u8>,
    pub min_age: Option<u8>,
    pub unrated_genres_ok: Vec<String>,
    pub unrated_networks_ok: Vec<String>,
    pub unrated_networks_not_ok: Vec<String>,
    pub commonsense: Option<bool>,
}

impl Settings {
    /// `front_page` decides alone which rows are on it, or are part of one that is.
    fn with_front_page(mut self) -> Settings {
        if !self.front_page.is_empty() {
            let rows = self.libraries.iter_mut().flat_map(|library| &mut library.rows);
            rows.for_each(|row| row.home = self.front_page.iter().any(|id| *id == row.id || made_of(id).contains(&row.id.as_str())));
        }
        self
    }
}

pub fn load(path: &std::path::Path) -> Result<Settings> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let settings: Settings = serde_json::from_str(&text).with_context(|| format!("{} is not valid", path.display()))?;
    Ok(settings.with_front_page())
}

/// `catalogs.json` for adults, `catalogs-kids.json` for Børn and Unge.
pub fn path(app: &crate::app::App, profile: crate::model::Profile) -> std::path::PathBuf {
    app.config.data_dir.join(if profile.children() { "catalogs-kids.json" } else { "catalogs.json" })
}

#[cfg(test)]
mod tests {
    #[test]
    fn todays_settings_can_be_read() {
        for (file, libraries) in [("catalogs.json", 12), ("catalogs-kids.json", 12)] {
            let settings = super::load(&std::path::Path::new("assets").join(file)).unwrap();
            assert_eq!(settings.libraries.len(), libraries, "{file}");
            assert!(settings.libraries.iter().all(|l| !l.rows.is_empty()));
        }
    }
}
