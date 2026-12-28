//! The built catalog: `catalog-snapshot.json`, the same format as today.
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, PoisonError, RwLock},
    time::SystemTime,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    app::App,
    catalog::settings,
    model::{Kind, Profile},
};

pub mod genres;
pub mod plan;
mod subsets;

use plan::{Filled, Plan};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub tmdb_id: u32,
    pub id: String,
    pub r#type: String,
    pub name: String,
    #[serde(deserialize_with = "or_empty")]
    pub poster: String,
    #[serde(deserialize_with = "or_empty")]
    pub background: String,
    /// The title as a picture; the TV shows it on top of the background.
    #[serde(deserialize_with = "or_empty", skip_serializing_if = "String::is_empty")]
    pub logo: String,
    /// A wide picture with the title in it, for a row of wide cards.
    #[serde(deserialize_with = "or_empty", skip_serializing_if = "String::is_empty")]
    pub wide: String,
    /// Minutes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<u32>,
    /// It cannot be watched at home yet.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cinema: bool,
    #[serde(rename = "releaseInfo", deserialize_with = "or_empty")]
    pub release_info: String,
    #[serde(rename = "imdbRating")]
    pub imdb_rating: Option<f64>,
    #[serde(deserialize_with = "or_empty")]
    pub genres: Vec<String>,
    #[serde(deserialize_with = "or_empty")]
    pub description: String,
    #[serde(deserialize_with = "or_empty")]
    pub language: String,
    pub age: Option<u8>,
}

/// One `null` must not make the whole file unreadable.
fn or_empty<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(value: D) -> Result<T, D::Error> {
    Ok(Option::deserialize(value)?.unwrap_or_default())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub generated_at: String,
    pub source: String,
    pub catalogs: HashMap<String, Vec<Item>>,
}

pub struct State {
    main: RwLock<Held>,
    kids: RwLock<Held>,
    pub services: super::services::State,
    /// How many pictures are drawn at a time.
    pub drawing: tokio::sync::Semaphore,
    /// One title page is fetched ahead at a time.
    pub warming: tokio::sync::Mutex<()>,
}

impl Default for State {
    fn default() -> Self {
        State {
            main: RwLock::default(),
            kids: RwLock::default(),
            services: Default::default(),
            drawing: tokio::sync::Semaphore::new(4),
            warming: Default::default(),
        }
    }
}

/// Time and size; None when the file is not there.
type Stamp = Option<(SystemTime, u64)>;

#[derive(Default)]
struct Held {
    /// Of the settings and the snapshot, also when they could not be read, so
    /// a broken file is tried once and not at every request.
    stamps: [Stamp; 2],
    view: Arc<View>,
}

/// A snapshot together with the settings it is shown by.
#[derive(Default)]
pub struct View {
    pub plan: Arc<Plan>,
    pub snapshot: Arc<Snapshot>,
    /// The choices of each row's genre picker.
    pub genres: HashMap<String, Vec<String>>,
    /// `tt…` and `tmdb:…` to a row and a place in it.
    films: HashMap<String, (String, usize)>,
    series: HashMap<String, (String, usize)>,
    /// What Børn may see: titles in a row the settings have outside the teen
    /// section. A row just switched off is still in the snapshot, and nothing
    /// says there whether it was for teenagers.
    for_children: HashMap<Kind, HashSet<String>>,
}

impl View {
    pub fn new(plan: Arc<Plan>, snapshot: Arc<Snapshot>) -> View {
        let (mut films, mut series, mut for_children, mut genres) =
            (HashMap::new(), HashMap::new(), HashMap::<Kind, HashSet<String>>::new(), HashMap::new());
        // The order of the settings decides which row answers for a title.
        let mut left: Vec<&str> = snapshot.catalogs.keys().map(String::as_str).filter(|id| plan.row(id).is_none()).collect();
        left.sort();
        let planned = plan.rows.iter().map(|row| (row.id.as_str(), (!row.teen && row.filled == Filled::Nightly).then_some(row.kind)));
        for (row, children) in planned.chain(left.into_iter().map(|id| (id, None))) {
            let Some(items) = snapshot.catalogs.get(row) else { continue };
            for (place, item) in items.iter().enumerate().filter(|(_, item)| !item.id.is_empty()) {
                if let Some(kind) = children
                    && item.is(kind)
                {
                    for_children.entry(kind).or_default().insert(item.id.clone());
                }
                for (kind, index) in [(Kind::Movie, &mut films), (Kind::Series, &mut series)] {
                    if !item.is(kind) {
                        continue;
                    }
                    index.entry(item.id.clone()).or_insert_with(|| (row.to_string(), place));
                    if item.tmdb_id > 0 {
                        index.entry(format!("tmdb:{}", item.tmdb_id)).or_insert_with(|| (row.to_string(), place));
                    }
                }
            }
            genres.insert(row.to_string(), genres::options(items.iter().map(|item| item.genres.as_slice())));
        }
        View { plan, snapshot, genres, films, series, for_children }
    }

    pub fn row(&self, id: &str) -> &[Item] {
        self.snapshot.catalogs.get(id).map_or(&[], Vec::as_slice)
    }

    pub fn lookup(&self, profile: Profile, kind: Kind, id: &str) -> Option<&Item> {
        let (row, place) = if kind == Kind::Movie { &self.films } else { &self.series }.get(id)?;
        self.row(row).get(*place).filter(|item| self.shows(profile, kind, &item.id))
    }

    /// False for a title Børn must not see. Only for titles already known to
    /// be in this profile's snapshot.
    pub fn shows(&self, profile: Profile, kind: Kind, id: &str) -> bool {
        profile != Profile::Kids || self.for_children.get(&kind).is_some_and(|ids| ids.contains(id))
    }
}

impl Item {
    /// A snapshot without types counts as both.
    pub fn is(&self, kind: Kind) -> bool {
        self.r#type.is_empty() || self.r#type == kind.as_str()
    }
}

pub fn path(app: &App, profile: Profile) -> std::path::PathBuf {
    app.config.data_dir.join(if profile.children() { "catalog-snapshot-kids.json" } else { "catalog-snapshot.json" })
}

fn read(path: &Path) -> Result<Snapshot> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let snapshot: Snapshot = serde_json::from_slice(&bytes).with_context(|| format!("{} is not valid", path.display()))?;
    ensure!(!snapshot.catalogs.is_empty(), "{} has no rows", path.display());
    Ok(snapshot)
}

/// The rows and titles as they are now. A file is read again when it changed;
/// one that cannot be read changes nothing.
pub fn view(app: &App, profile: Profile) -> Arc<View> {
    let slot = if profile.children() { &app.catalog.kids } else { &app.catalog.main };
    let files = [settings::path(app, profile), path(app, profile)];
    let stamps = || files.each_ref().map(|file| std::fs::metadata(file).ok().and_then(|m| Some((m.modified().ok()?, m.len()))));
    {
        let held = slot.read().unwrap_or_else(PoisonError::into_inner);
        if held.stamps == stamps() {
            return held.view.clone();
        }
    }
    let mut held = slot.write().unwrap_or_else(PoisonError::into_inner);
    let now = stamps();
    if held.stamps == now {
        return held.view.clone();
    }
    let keep = |error: &anyhow::Error| tracing::warn!("catalog: keeping the previous one: {error:#}");
    let mut plan = held.view.plan.clone();
    if held.stamps[0] != now[0] {
        match settings::load(&files[0]) {
            Ok(new) => plan = Arc::new(Plan::new(&new)),
            Err(error) => keep(&error),
        }
    }
    let mut snapshot = held.view.snapshot.clone();
    if held.stamps[1] != now[1] {
        match read(&files[1]) {
            Ok(new) => snapshot = Arc::new(new),
            Err(error) => keep(&error),
        }
    }
    subsets::rebuild(&mut snapshot, &held.view.plan, &plan);
    *held = Held { stamps: now, view: Arc::new(View::new(plan, snapshot)) };
    held.view.clone()
}

/// Reads the files again when they changed. Teen and Kids share one file.
pub fn current(app: &App, profile: Profile) -> Arc<Snapshot> {
    view(app, profile).snapshot.clone()
}

/// The item for an id (`tt…` or `tmdb:…`) in any row of the profile's catalog.
/// For Børn never a title that only the teen section has.
pub fn lookup(app: &App, profile: Profile, kind: Kind, id: &str) -> Option<Item> {
    view(app, profile).lookup(profile, kind, id).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: &str = r#"{"libraries":[
        {"id":"born","name":"Børnefilm","type":"movie","rows":[{"id":"born-pop","name":"Populære"}]},
        {"id":"unge","name":"Serier for unge","type":"series","teen":true,"rows":[{"id":"unge-pop","name":"Populære"}]}]}"#;
    const CATALOG: &str = r#"{"source":"test","catalogs":{
        "born-pop":[{"id":"tt0000001","tmdb_id":11,"type":"movie","name":"Rasmus Klump","poster":null,"genres":null}],
        "unge-pop":[{"id":"tt0000001","type":"movie","name":"Rasmus Klump"},{"id":"tt0388595","tmdb_id":11,"type":"series","name":"EMHE"}]}}"#;

    fn write(app: &App, settings: &str, catalog: &str) {
        std::fs::write(settings::path(app, Profile::Kids), settings).unwrap();
        std::fs::write(path(app, Profile::Kids), catalog).unwrap();
    }

    #[test]
    fn children_find_only_their_own() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let sees = |profile, kind, id: &str| lookup(&app, profile, kind, id).map(|item| item.id);
        assert_eq!(sees(Profile::Teen, Kind::Series, "tt0388595"), None, "no files yet");
        write(&app, SETTINGS, CATALOG);
        for (profile, kind, id, want) in [
            (Profile::Kids, Kind::Movie, "tt0000001", Some("tt0000001")),
            (Profile::Kids, Kind::Movie, "tmdb:11", Some("tt0000001")),
            (Profile::Kids, Kind::Series, "tt0000001", None),
            (Profile::Kids, Kind::Series, "tt0388595", None),
            (Profile::Kids, Kind::Series, "tmdb:11", None),
            (Profile::Teen, Kind::Series, "tmdb:11", Some("tt0388595")),
            (Profile::Teen, Kind::Series, "tt0388595", Some("tt0388595")),
            (Profile::Teen, Kind::Movie, "tt0133093", None),
            (Profile::Main, Kind::Movie, "tt0000001", None),
        ] {
            assert_eq!(sees(profile, kind, id).as_deref(), want, "{profile:?} {kind:?} {id}");
        }
    }

    #[test]
    fn child_movie_does_not_authorize_teen_series_with_same_tmdb_id() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let catalog = CATALOG.replace("tt0000001", "tmdb:11").replace("tt0388595", "tmdb:11");
        for catalog in [&catalog, &catalog.replace(r#""type":"movie","#, "")] {
            write(&app, SETTINGS, catalog);
            assert!(lookup(&app, Profile::Kids, Kind::Movie, "tmdb:11").is_some());
            assert!(lookup(&app, Profile::Kids, Kind::Series, "tmdb:11").is_none());
            assert!(lookup(&app, Profile::Teen, Kind::Series, "tmdb:11").is_some());
        }
    }

    /// Until the next build the switched-off section is still in the snapshot.
    #[test]
    fn a_teen_section_switched_off_stays_hidden_for_children() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        for settings in [
            r#"{"libraries":[{"id":"born","name":"Børnefilm","type":"movie","rows":[{"id":"born-pop","name":"Populære"}]}]}"#.to_string(),
            SETTINGS.replace(r#""id":"unge-pop","#, r#""id":"unge-pop","enabled":false,"#),
        ] {
            write(&app, &settings, CATALOG);
            assert!(lookup(&app, Profile::Kids, Kind::Series, "tt0388595").is_none());
            assert!(lookup(&app, Profile::Kids, Kind::Movie, "tt0000001").is_some());
        }
    }

    #[test]
    fn follows_the_files_and_keeps_the_last_good_one() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        write(&app, SETTINGS, CATALOG);
        let first = view(&app, Profile::Kids);
        assert!(Arc::ptr_eq(&first, &view(&app, Profile::Teen)), "not built again for each request");

        for broken in [r#"{"catalogs":"#, r#"{"catalogs":{}}"#, "[]"] {
            std::fs::write(path(&app, Profile::Kids), broken).unwrap();
            assert!(Arc::ptr_eq(&first.snapshot, &current(&app, Profile::Kids)), "{broken}");
        }
        std::fs::remove_file(path(&app, Profile::Kids)).unwrap();
        std::fs::write(settings::path(&app, Profile::Kids), "{").unwrap();
        assert!(lookup(&app, Profile::Kids, Kind::Movie, "tt0000001").is_some());

        std::fs::write(path(&app, Profile::Kids), CATALOG.replace("tt0000001", "tt00000022")).unwrap();
        assert!(lookup(&app, Profile::Kids, Kind::Movie, "tt0000001").is_none());
        assert!(lookup(&app, Profile::Kids, Kind::Movie, "tt00000022").is_some());
    }

    /// `people::may_open` relies on this: an empty snapshot closes everything
    /// for children.
    #[test]
    fn a_missing_or_unreadable_file_at_start_is_an_empty_catalog() {
        for start in [None, Some(""), Some("{"), Some("[]"), Some(r#"{"catalogs":null}"#), Some(r#"{"catalogs":{}}"#)] {
            let folder = tempfile::tempdir().unwrap();
            let app = App::test(folder.path(), |_, _| {});
            for profile in [Profile::Main, Profile::Teen, Profile::Kids] {
                if let Some(text) = start {
                    std::fs::write(path(&app, profile), text).unwrap();
                }
                assert!(current(&app, profile).catalogs.is_empty(), "{profile:?} {start:?}");
                assert!(current(&app, profile).catalogs.is_empty(), "asked again: {profile:?} {start:?}");
            }
        }
    }

    /// Without readable settings nothing says what is for teenagers.
    #[test]
    fn children_see_nothing_without_settings() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        std::fs::write(path(&app, Profile::Kids), CATALOG).unwrap();
        assert!(lookup(&app, Profile::Kids, Kind::Movie, "tt0000001").is_none());
    }
}
