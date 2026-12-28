//! Everything a streaming service shows in Denmark. These rows are kept apart
//! from the catalogs: there are tens of thousands of titles, and the night
//! job and the children's rules must not work through them.
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, PoisonError, RwLock},
    time::SystemTime,
};

use anyhow::{Context, Result};
use chrono::Datelike;
use serde::{Deserialize, Serialize};

use super::data::{Item, genres};
use crate::{app::App, model::Kind};

pub struct Service {
    /// Its tile on the front page.
    pub tile: &'static str,
    pub name: &'static str,
    /// TMDB's number for the service in Denmark.
    pub provider: u32,
    /// The themes it is known for. They come right after what is new.
    known_for: &'static [&'static str],
}

pub const ALL: [Service; 9] = [
    Service { tile: "mm-hub-dr", name: "DRTV", provider: 620, known_for: &["dansk", "krimi", "dokumentar", "norden", "familie"] },
    Service { tile: "mm-hub-tv2", name: "TV 2", provider: 383, known_for: &["dansk", "krimi", "reality", "norden"] },
    Service { tile: "mm-hub-netflix", name: "Netflix", provider: 8, known_for: &["bedst", "krimi", "korea", "virkelig", "anime"] },
    Service { tile: "mm-hub-disney", name: "Disney+", provider: 337, known_for: &["familie", "action", "scifi", "bedst"] },
    Service { tile: "mm-hub-hbo-max", name: "HBO Max", provider: 1899, known_for: &["bedst", "drama", "scifi", "krimi"] },
    Service { tile: "mm-hub-apple-tv", name: "Apple TV+", provider: 350, known_for: &["bedst", "scifi", "drama", "komedie"] },
    Service { tile: "mm-hub-prime", name: "Prime Video", provider: 119, known_for: &["action", "krimi", "bedst", "komedie"] },
    Service { tile: "mm-hub-viaplay", name: "Viaplay", provider: 76, known_for: &["norden", "dansk", "krimi", "action"] },
    // Paramount's own service in Denmark.
    Service { tile: "mm-hub-paramount", name: "SkyShowtime", provider: 1773, known_for: &["krimi", "action", "bedst", "drama"] },
];

/// One of the two lists TMDB gives for each service.
pub struct List {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub provider: u32,
}

fn list(service: &Service, kind: Kind) -> List {
    let word = if kind == Kind::Movie { "film" } else { "serier" };
    List { id: row_id(service, word), name: format!("Alle {word} på {}", service.name), kind, provider: service.provider }
}

pub fn lists() -> impl Iterator<Item = List> {
    ALL.iter().flat_map(|service| [Kind::Series, Kind::Movie].map(|kind| list(service, kind)))
}

fn row_id(service: &Service, word: &str) -> String {
    format!("alt-{}-{word}", service.tile.trim_start_matches("mm-hub-"))
}

/// A shorter row is not worth a line on the TV.
const FEWEST: usize = 10;
/// A row of a theme. Everything is in the two last rows.
const LONGEST: usize = 500;
/// "Højest vurderet" is chosen among the best known: a title with three votes
/// can have a perfect rating.
const BEST_KNOWN: usize = 400;

/// So many titles at the start of a row are on the screen at once. What an
/// earlier row starts with comes after them in the genre rows, so the page does
/// not show the same ten titles all the way down.
const ON_SCREEN: usize = 8;

/// The rows with a theme, in order: the end of the id, the name and TMDB's genres.
const THEMES: [(&str, &str, &[&str]); 21] = [
    ("populaert", "Populært lige nu", &[]),
    ("nye-serier", "Nye serier", &[]),
    ("nye-film", "Nye film", &[]),
    ("dansk", "Danske film og serier", &[]),
    ("bedst", "Højest vurderet", &[]),
    ("krimi", "Krimi og thriller", &["Crime", "Mystery", "Thriller"]),
    ("komedie", "Komedie", &["Comedy"]),
    ("drama", "Drama", &["Drama"]),
    ("action", "Action og eventyr", &["Action", "Adventure", "Action & Adventure"]),
    ("scifi", "Science fiction og fantasy", &["Science Fiction", "Fantasy", "Sci-Fi & Fantasy"]),
    ("norden", "Fra resten af Norden", &[]),
    ("romantik", "Romantik", &["Romance"]),
    ("gyser", "Gyser", &["Horror"]),
    ("historie", "Krig og historie", &["War", "History", "War & Politics"]),
    ("dokumentar", "Dokumentar", &["Documentary"]),
    ("virkelig", "Virkelige forbrydelser", &["Crime"]),
    ("reality", "Reality og talkshow", &["Reality", "Talk"]),
    ("korea", "Fra Korea", &[]),
    ("anime", "Anime", &["Animation"]),
    ("korte", "Film på højst halvanden time", &[]),
    ("klassikere", "Klassikere", &[]),
];
const FAMILY: (&str, &str, &[&str]) = ("familie", "Børn og familie", &["Kids", "Family"]);
/// These start every page.
const FIRST: [&str; 3] = ["populaert", "nye-serier", "nye-film"];
/// Rows of wide pictures.
const WIDE: [&str; 2] = ["populaert", "bedst"];

/// The themes in the order of one service's page.
fn themes(service: &Service) -> Vec<(&'static str, &'static str, &'static [&'static str])> {
    let mut all: Vec<_> = THEMES.into_iter().chain([FAMILY]).collect();
    // Stable: the others keep their order.
    all.sort_by_key(|(word, ..)| {
        let place = |list: &[&str]| list.iter().position(|w| w == word);
        place(&FIRST).or(place(service.known_for).map(|n| FIRST.len() + n)).unwrap_or(usize::MAX)
    });
    all
}

/// A row on a service's page.
#[derive(Clone)]
pub struct Shelf {
    pub id: String,
    pub name: String,
    /// What it is listed under in Discover.
    pub service: &'static str,
    pub tile: &'static str,
    /// "Alle serier" and "Alle film" come last on the page.
    pub whole: bool,
    /// Its cards are wide pictures.
    pub wide: bool,
    pub items: Vec<Arc<Item>>,
}

/// The rows of one service, from its series and films, both most
/// popular first.
fn shelves(service: &'static Service, series: Vec<Arc<Item>>, films: Vec<Arc<Item>>, year: i32) -> Vec<Shelf> {
    let shelf = |word: &str, name: &str, whole, items| Shelf {
        id: row_id(service, word),
        name: name.into(),
        service: service.name,
        tile: service.tile,
        whole,
        wide: !whole && WIDE.contains(&word),
        items,
    };
    // A card without a picture is only for the rows with everything.
    let mixed: Vec<_> = in_turn(&series, &films).into_iter().filter(|item| !item.poster.is_empty()).collect();
    let mut on_screen: HashSet<(String, String)> = HashSet::new();
    let own = |item: &Item| (item.r#type.clone(), item.id.clone());
    let mut out = Vec::new();
    for (word, name, genres) in themes(service) {
        let mut items: Vec<Arc<Item>> = mixed
            .iter()
            .enumerate()
            .filter(|(place, item)| belongs(word, genres, item, *place, year))
            .map(|(_, item)| item.clone())
            .collect();
        if word == "bedst" {
            items.sort_by(|a, b| b.imdb_rating.unwrap_or(0.0).total_cmp(&a.imdb_rating.unwrap_or(0.0)));
        } else if !genres.is_empty() {
            let (new, shown): (Vec<_>, Vec<_>) = items.into_iter().partition(|item| !on_screen.contains(&own(item)));
            items = new;
            let place = items.len().min(ON_SCREEN);
            items.splice(place..place, shown);
        }
        items.truncate(LONGEST);
        if items.len() >= FEWEST {
            on_screen.extend(items.iter().take(ON_SCREEN).map(|item| own(item)));
            out.push(shelf(word, name, false, items));
        }
    }
    for (word, name, items) in [("serier", "Alle serier", series), ("film", "Alle film", films)] {
        if !items.is_empty() {
            out.push(shelf(word, name, true, items));
        }
    }
    out
}

/// `place`: how far down the service's list of popular titles it is.
fn belongs(word: &str, genres: &[&str], item: &Item, place: usize, year: i32) -> bool {
    let has = |any: &[&str]| item.genres.iter().any(|g| any.contains(&g.as_str()));
    let small_children = has(&["Kids"]) || has(&["Animation"]) && has(&["Family"]);
    let from = item.release_info.get(..4).and_then(|y| y.parse::<i32>().ok());
    let new = from.is_some_and(|from| from >= year - 1);
    let film = item.is(Kind::Movie);
    let rated = |least: f64| item.imdb_rating.is_some_and(|rating| rating >= least);
    let picture = !item.background.is_empty() || !item.wide.is_empty();
    match word {
        "populaert" => picture,
        "nye-serier" => new && !film,
        "nye-film" => new && film,
        "dansk" => item.language == "da",
        "norden" => ["sv", "no", "nb", "nn", "fi", "is"].contains(&item.language.as_str()),
        "korea" => item.language == "ko",
        "bedst" => picture && place < BEST_KNOWN && rated(7.5),
        "korte" => film && !small_children && !has(&["Documentary"]) && item.runtime.is_some_and(|m| (60..=90).contains(&m)),
        "klassikere" => from.is_some_and(|from| from < 1990) && rated(7.0),
        "anime" => has(genres) && item.language == "ja",
        "virkelig" => has(genres) && has(&["Documentary"]),
        "familie" | "dokumentar" | "reality" => has(genres),
        // A cartoon is not what one looks for under comedy, and a true
        // crime story is a documentary.
        _ => has(genres) && !small_children && !has(&["Documentary", "Reality", "Talk"]),
    }
}

fn in_turn(a: &[Arc<Item>], b: &[Arc<Item>]) -> Vec<Arc<Item>> {
    (0..a.len().max(b.len())).flat_map(|place| [a.get(place), b.get(place)]).flatten().cloned().collect()
}

/// `services.json`.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// Row to titles (`movie 603`), most popular first.
    pub rows: HashMap<String, Vec<String>>,
    pub titles: HashMap<String, Known>,
    /// The first fill was stopped, or TMDB was down: go on at the next start.
    pub unfinished: bool,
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
    pub shelves: Vec<Shelf>,
    /// The choices of each row's genre picker.
    pub genres: HashMap<String, Vec<String>>,
    ids: HashMap<(Kind, String), Arc<Item>>,
}

impl Services {
    pub fn new(saved: Saved, year: i32) -> Services {
        let titles: HashMap<String, Arc<Item>> =
            saved.titles.into_iter().filter_map(|(key, known)| Some((key, Arc::new(known.item?)))).collect();
        let mut out = Services::default();
        for service in &ALL {
            let [series, films] = [Kind::Series, Kind::Movie].map(|kind| {
                let mut seen = HashSet::new();
                let keys = saved.rows.get(&list(service, kind).id).into_iter().flatten();
                let items: Vec<Arc<Item>> =
                    keys.filter_map(|key| titles.get(key)).filter(|item| seen.insert(item.id.clone())).cloned().collect();
                for item in &items {
                    out.ids.entry((kind, item.id.clone())).or_insert_with(|| item.clone());
                }
                items
            });
            out.shelves.extend(shelves(service, series, films, year));
        }
        for shelf in out.shelves.iter().filter(|shelf| shelf.whole) {
            out.genres.insert(shelf.id.clone(), genres::options(shelf.items.iter().map(|item| item.genres.as_slice())));
        }
        out
    }

    pub fn row(&self, id: &str) -> Option<&Shelf> {
        self.shelves.iter().find(|shelf| shelf.id == id)
    }

    pub fn lookup(&self, kind: Kind, id: &str) -> Option<&Item> {
        self.ids.get(&(kind, id.to_string())).map(Arc::as_ref)
    }

    pub fn of_tile<'a>(&'a self, tile: &'a str) -> impl Iterator<Item = &'a Shelf> {
        self.shelves.iter().filter(move |shelf| shelf.tile == tile)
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

/// Are there no titles yet, or only some of them?
pub fn unfinished(app: &App) -> bool {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Mark {
        unfinished: bool,
    }
    std::fs::read(path(app)).ok().and_then(|raw| serde_json::from_slice::<Mark>(&raw).ok()).is_none_or(|mark| mark.unfinished)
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
            Ok(saved) => held.1 = Arc::new(Services::new(saved.unwrap_or_default(), chrono::Utc::now().year())),
            Err(error) => tracing::warn!("streaming services: keeping the previous rows: {error:#}"),
        }
    }
    held.1.clone()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn services(series: &[serde_json::Value], films: &[serde_json::Value]) -> Services {
        let (mut titles, mut rows) = (serde_json::Map::new(), serde_json::Map::new());
        for (kind, row, items) in [("series", "alt-dr-serier", series), ("movie", "alt-dr-film", films)] {
            for (n, item) in items.iter().enumerate() {
                let mut item = item.clone();
                item["id"] = json!(format!("{kind}{n}"));
                item["type"] = json!(kind);
                item["poster"] = json!("p");
                item["background"] = json!("b");
                titles.insert(format!("{kind} {n}"), json!({ "item": item }));
            }
            // One that TMDB could not say anything about.
            rows.insert(row.into(), (0..items.len() + 1).map(|n| format!("{kind} {n}")).collect());
        }
        Services::new(serde_json::from_value(json!({ "rows": rows, "titles": titles })).unwrap(), 2026)
    }

    #[test]
    fn a_page_with_a_row_for_each_theme() {
        let krimi = json!({"genres": ["Crime"], "language": "da", "imdbRating": 6.0, "releaseInfo": "2026"});
        let cartoon = json!({"genres": ["Animation", "Family", "Comedy"], "language": "en", "imdbRating": 9.0, "releaseInfo": "1999"});
        let mut films = vec![krimi.clone(); 5];
        films.extend(vec![cartoon; 10]);
        let services = services(&vec![krimi; 5], &films);
        let names: Vec<&str> = services.of_tile("mm-hub-dr").map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Populært lige nu",
                "Danske film og serier",
                "Krimi og thriller",
                "Børn og familie",
                "Højest vurderet",
                "Alle serier",
                "Alle film"
            ],
            "no comedy: the cartoons are for the family"
        );
        let ids = |row: &str| services.row(row).unwrap().items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids("alt-dr-populaert")[..4], ["series0", "movie0", "series1", "movie1"]);
        assert_eq!(ids("alt-dr-film").len(), 15);
        assert!(services.row("alt-dr-film").unwrap().whole && !services.row("alt-dr-dansk").unwrap().whole);
        assert!(services.lookup(Kind::Series, "series2").is_some() && services.lookup(Kind::Movie, "series2").is_none());
        assert_eq!(services.of_tile("mm-hub-tv2").count(), 0);
    }

    #[test]
    fn a_genre_row_does_not_start_with_what_was_just_shown() {
        let scary = json!({"genres": ["Horror"], "language": "en", "releaseInfo": "2001"});
        let services = services(&[], &vec![scary; 30]);
        let row = |id: &str| services.row(id).unwrap();
        assert!(row("alt-dr-populaert").wide && !row("alt-dr-gyser").wide && !row("alt-dr-film").wide);
        let gyser: Vec<&str> = row("alt-dr-gyser").items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!((gyser[0], gyser[8], gyser.len()), ("movie8", "movie0", 30), "the popular ones are further along, and none is lost");
    }

    #[test]
    fn every_theme_a_service_is_known_for_exists() {
        for service in &ALL {
            let page = themes(service);
            let known = |word: &&str| page.iter().any(|(w, ..)| w == word);
            assert!(FIRST.iter().chain(service.known_for).all(known), "{}", service.name);
            assert_eq!(page[3].0, service.known_for[0]);
        }
    }

    #[test]
    fn a_broken_file_keeps_the_rows() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        assert!(current(&app).shelves.is_empty());
        let good = r#"{"rows":{"alt-dr-film":["movie 1"]},"titles":{"movie 1":{"item":{"id":"tt1","type":"movie"}}}}"#;
        for text in [good, "{"] {
            std::fs::write(path(&app), text).unwrap();
            assert_eq!(current(&app).row("alt-dr-film").unwrap().items.len(), 1, "{text}");
        }
    }
}
