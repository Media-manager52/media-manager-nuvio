//! The manifest and the rows. The TVs have both installed, so ids, types,
//! names and order may only change together with what is installed there.
use std::{collections::HashMap, sync::LazyLock, time::Duration};

use anyhow::Result;
use chrono::Datelike;
use regex::Regex;
use serde_json::{Value, json};

use crate::{
    app::App,
    catalog::{
        collections,
        data::{self, Item, View, genres, plan::Filled},
        personal, picture, services,
        settings::{DANISH, TOP, made_of},
    },
    meta,
    model::{Kind, Profile, Viewer},
    sports,
};

/// Nuvio shows it, and asks again when it changes.
const VERSION: &str = "3.15.0";
/// Nuvio asks for the next titles when a page has this many.
const PAGE: usize = 100;

pub mod front;
pub const WATCHLIST: &str = "mm-min-liste";
const FOR_YOU: &str = "mm-til-dig";
const READY_FOR_YOU: &str = "mm-klar-til-dig";
const READY_FILMS: &str = "ready-movies";
const READY_SERIES: &str = "ready-series";
const NEW_EPISODES: &str = "new-episodes";
const COMING_EPISODES: &str = "upcoming-episodes";
const SEARCH_FILMS: &str = "tmdb-search-movie";
const SEARCH_SERIES: &str = "tmdb-search-series";
/// The family row is left out until it has this many titles.
const FAMILY_TITLES: usize = 5;
/// The library the mixed Danish row is found under in Discover.
const DANISH_SHELF: &str = "Danske film";

/// Type, id, name and what the row holds.
const SPORTS: [(&str, &str, &str, Kind); 7] = [
    ("WWE", "wrestling-wwe-events", "Store shows", Kind::Movie),
    ("WWE", "wrestling-wwe-weekly", "Ugentlige shows", Kind::Series),
    ("AEW", "wrestling-aew-events", "Store shows", Kind::Movie),
    ("AEW", "wrestling-aew-weekly", "Ugentlige shows", Kind::Series),
    ("UFC", "ufc-events", "Store events", Kind::Movie),
    ("UFC", "ufc-fight-nights", "Fight Nights", Kind::Movie),
    ("Boksning", "boxing-fights", "Seneste kampe", Kind::Movie),
];

/// Wrestling and the episode rows are made from TMDB.
fn sport_shown(id: &str, profile: Profile, tmdb: bool) -> bool {
    !profile.children() && (tmdb || !id.starts_with("wrestling-"))
}

pub async fn manifest(app: &App, viewer: &Viewer) -> Value {
    let view = data::view(app, viewer.person.profile);
    let family = view.plan.rows.iter().filter(|row| row.filled == Filled::Playback).map(|row| row.id.as_str());
    let mut filled = HashMap::new();
    for id in [TOP, DANISH, WATCHLIST, FOR_YOU, READY_FOR_YOU, READY_FILMS, READY_SERIES].into_iter().chain(family) {
        filled.insert(id, personal_row(app, viewer, &view, id).await);
    }
    let month = chrono::Utc::now().with_timezone(&chrono_tz::Europe::Copenhagen).month();
    let mut catalogs = listed(&view, viewer.person.profile, !app.config.keys.tmdb.is_empty(), month, &filled);
    if viewer.person.profile == Profile::Main {
        let services = services::current(app);
        catalogs.extend(services.shelves.iter().map(|shelf| {
            let mut extra = vec![json!({ "name": "skip", "isRequired": false })];
            extra.extend(
                services
                    .genres
                    .get(&shelf.id)
                    .filter(|g| !g.is_empty())
                    .map(|g| json!({ "name": "genre", "isRequired": false, "options": g })),
            );
            json!({ "type": shelf.service, "id": shelf.id, "name": shelf.name, "showInHome": false, "extra": extra })
        }));
    }
    front::apply(app, viewer.person.profile, &view, month, &mut catalogs);
    describe(viewer.person.profile, !app.config.keys.tmdb.is_empty(), &collections::logo_url(app), catalogs)
}

fn describe(profile: Profile, tmdb: bool, logo: &str, catalogs: Vec<Value>) -> Value {
    let (id, name, description) = if profile.children() {
        ("community.media-manager.kids", "Media Manager Børn", "Film og serier for børn. Kun titler i børnekatalogerne kan afspilles.")
    } else {
        (
            "community.media-manager.private",
            "Media Manager",
            "Udvalgte film- og serierækker med streaming af Usenet-udgivelser. Når du vælger en titel, søger Media Manager hos dine indexere.",
        )
    };
    let mut prefixes = vec!["tt", "tmdb:"];
    if !profile.children() {
        prefixes.extend(["ufc:", "boxing:"]);
        if tmdb {
            prefixes.extend(["wwe:", "nxt:", "aew:"]);
        }
    }
    let kinds = ["movie", "series"];
    json!({
        "id": id,
        "version": VERSION,
        "name": name,
        "description": description,
        "logo": logo,
        "types": kinds,
        "idPrefixes": prefixes,
        "resources": [
            "catalog",
            { "name": "stream", "types": kinds, "idPrefixes": prefixes },
            { "name": "meta", "types": kinds, "idPrefixes": prefixes },
        ],
        "catalogs": catalogs,
        "behaviorHints": { "configurable": true, "configurationRequired": false, "adult": false },
    })
}

/// Every row once. A row without titles is left out until it has some.
/// `filled` holds the personal rows that are listed only when they have titles.
fn listed(view: &View, profile: Profile, tmdb: bool, month: u32, filled: &HashMap<&str, Vec<Item>>) -> Vec<Value> {
    let skip = json!({ "name": "skip", "isRequired": false });
    let genre = json!({ "name": "genre", "isRequired": false });
    let entry = |kind: &str, id: &str, name: &str, home: bool, extra: &[&Value]| json!({ "type": kind, "id": id, "name": name, "showInHome": home, "extra": extra });
    let titles = |id: &str| filled.get(id).map_or(&[][..], Vec::as_slice);
    let hidden = |teen: bool| teen && profile == Profile::Kids;
    let mut out = Vec::new();

    if !titles(WATCHLIST).is_empty() {
        out.extend(["movie", "series"].map(|kind| json!({ "type": kind, "id": WATCHLIST, "name": "Min liste" })));
    }
    for row in view.plan.rows.iter().filter(|row| row.filled == Filled::Playback && !hidden(row.teen)) {
        if titles(&row.id).len() >= FAMILY_TITLES {
            out.push(entry(&row.shelf, &row.id, &row.name, row.on_home(month), &[&skip, &genre]));
        }
    }
    let shows_episodes = |library: &str| view.plan.rows.iter().any(|row| row.library == library && row.filled == Filled::Episodes);
    let episodes = tmdb
        && view.plan.rows.iter().any(|row| row.kind == Kind::Series && shows_episodes(&row.library) && has_titles(view, &row.id, row.kind));
    for row in view.plan.rows.iter().filter(|row| !hidden(row.teen)) {
        let shown = match row.filled {
            Filled::Nightly => has_titles(view, &row.id, row.kind),
            Filled::Episodes => episodes,
            Filled::Playback => false,
        };
        if !shown {
            continue;
        }
        let choices = view.genres.get(&row.id).filter(|choices| !choices.is_empty());
        let picker = choices.map(|choices| json!({ "name": "genre", "isRequired": false, "options": choices }));
        let extra: Vec<&Value> = std::iter::once(&skip).chain(&picker).collect();
        out.push(entry(&row.shelf, &row.id, &row.name, row.on_home(month), &extra));
    }
    for search in view.plan.searches.iter().filter(|search| !hidden(search.teen)) {
        if library_rows(view, &search.library).next().is_some() {
            let extra = json!([{ "name": "search", "isRequired": true }, skip]);
            out.push(json!({ "type": search.kind.as_str(), "id": search.id, "name": search.name, "extra": extra }));
        }
    }
    for kind in [Kind::Movie, Kind::Series] {
        if titles(READY_FOR_YOU).iter().any(|item| item.is(kind)) {
            out.push(entry(kind.as_str(), READY_FOR_YOU, "Klar til dig", false, &[&skip]));
        }
    }
    let front = &view.plan.front_page;
    let on_front = |id: &str| front.is_empty() || front.iter().any(|front| front == id);
    if episodes {
        out.push(entry("series", NEW_EPISODES, "Nye afsnit", on_front(NEW_EPISODES), &[&skip]));
        out.push(entry("series", COMING_EPISODES, "Kommende afsnit", on_front(COMING_EPISODES), &[&skip]));
    }
    let personal = [
        ("movie", FOR_YOU, "Anbefalet til dig"),
        ("movie", READY_FILMS, "Klar med det samme · Film"),
        ("series", READY_SERIES, "Klar med det samme · Serier"),
    ];
    for (kind, id, name) in personal {
        if !titles(id).is_empty() {
            out.push(entry(kind, id, name, on_front(id), &[&skip, &genre]));
        }
    }
    for (kind, id, name) in [("movie", TOP, "Top 10 lige nu"), (DANISH_SHELF, DANISH, "Nye danske film og serier")] {
        if front.iter().any(|front| front == id) && !titles(id).is_empty() {
            out.push(entry(kind, id, name, true, &[&skip]));
        }
    }
    if tmdb && !profile.children() {
        for (kind, id) in [("movie", SEARCH_FILMS), ("series", SEARCH_SERIES)] {
            out.push(json!({ "type": kind, "id": id, "name": "Alle titler (TMDB)", "extra": [{ "name": "search", "isRequired": true }] }));
        }
    }
    for (shelf, id, name, _) in SPORTS.iter().filter(|(_, id, ..)| sport_shown(id, profile, tmdb)) {
        out.push(entry(shelf, id, name, false, &[&skip]));
    }
    // The TV shows the front page in this order until somebody changes it there.
    if !front.is_empty() {
        out.sort_by_key(|row| match row["id"].as_str() {
            Some(WATCHLIST) => 0,
            Some(id) if row["showInHome"] == true => front.iter().position(|front| front == id).unwrap_or(front.len()) + 1,
            _ => usize::MAX,
        });
    }
    out
}

fn has_titles(view: &View, row: &str, kind: Kind) -> bool {
    view.row(row).iter().any(|item| !item.id.is_empty() && item.is(kind))
}

/// The nightly rows of a library that have titles.
fn library_rows<'a>(view: &'a View, library: &'a str) -> impl Iterator<Item = &'a str> {
    view.plan.rows.iter().filter(move |row| row.library == library && !view.row(&row.id).is_empty()).map(|row| row.id.as_str())
}

/// What a request for a row asks for.
#[derive(Debug, PartialEq)]
enum Source<'a> {
    /// A row this person has nothing in.
    Empty,
    /// All titles TMDB knows.
    TitleSearch(Kind),
    Sports,
    /// None: films and series together.
    Personal(Option<Kind>),
    Nightly(Kind, Vec<&'a str>),
    LibrarySearch(Kind, Vec<&'a str>),
}

/// None: no such row, or not under this type.
fn source<'a>(view: &'a View, profile: Profile, tmdb: bool, kind: &str, id: &'a str) -> Option<Source<'a>> {
    let media = match kind {
        "movie" => Some(Kind::Movie),
        "series" => Some(Kind::Series),
        _ => None,
    };
    let only = |wanted: Kind| (media == Some(wanted)).then_some(wanted);
    match id {
        WATCHLIST | READY_FOR_YOU => return Some(Source::Personal(Some(media?))),
        DANISH => return Some(Source::Personal(None)),
        READY_FILMS | FOR_YOU | TOP => return Some(Source::Personal(Some(only(Kind::Movie)?))),
        READY_SERIES | NEW_EPISODES | COMING_EPISODES => return Some(Source::Personal(Some(only(Kind::Series)?))),
        SEARCH_FILMS | SEARCH_SERIES => {
            let kind = only(if id == SEARCH_FILMS { Kind::Movie } else { Kind::Series })?;
            return (tmdb && !profile.children()).then_some(Source::TitleSearch(kind));
        }
        _ => {}
    }
    if let Some((shelf, _, _, holds)) = SPORTS.iter().find(|(_, sport, ..)| *sport == id) {
        return (sport_shown(id, profile, tmdb) && (kind == *shelf || media == Some(*holds))).then_some(Source::Sports);
    }
    if let Some(row) = view.plan.row(id) {
        if row.teen && profile == Profile::Kids {
            return Some(Source::Empty);
        }
        return match row.filled {
            Filled::Playback => (media.is_some() || row.answers(kind)).then_some(Source::Personal(media)),
            _ if !row.answers(kind) => None,
            Filled::Episodes => Some(Source::Personal(Some(row.kind))),
            Filled::Nightly => Some(Source::Nightly(row.kind, vec![id])),
        };
    }
    if let Some(search) = view.plan.searches.iter().find(|search| search.id == id) {
        if search.teen && profile == Profile::Kids {
            return Some(Source::Empty);
        }
        return Some(Source::LibrarySearch(only(search.kind)?, library_rows(view, &search.library).collect()));
    }
    // A row just switched off keeps its titles until the next build.
    (!view.row(id).is_empty()).then_some(Source::Nightly(media?, vec![id]))
}

#[derive(Clone, Debug, Default)]
struct Extra {
    search: String,
    genre: String,
    skip: usize,
}

impl Extra {
    fn parse(text: &str) -> Extra {
        let mut extra = Extra::default();
        for (name, value) in url::form_urlencoded::parse(text.as_bytes()) {
            match name.as_ref() {
                "search" => extra.search = value.trim().to_string(),
                "genre" => extra.genre = value.trim().to_string(),
                "skip" => extra.skip = value.parse().unwrap_or(0),
                _ => {}
            }
        }
        extra
    }

    fn has_genre(&self, item: &Item) -> bool {
        self.genre.is_empty() || genres::has(&item.genres, &self.genre)
    }
}

/// `extra` is the last path part: `genre=Drama&skip=100` or empty. None: there
/// is no such row. An error: the service behind the row is down.
pub async fn catalog(app: &App, viewer: &Viewer, kind: &str, id: &str, extra: &str) -> Result<Option<Value>> {
    let profile = viewer.person.profile;
    let view = data::view(app, profile);
    let first_page = extra.is_empty();
    let extra = Extra::parse(extra);
    // Children only see what their own catalog holds. A page has many rows, so
    // no title pages are fetched ahead for them.
    if !profile.children()
        && let Some(shelf) = services::current(app).row(id)
    {
        let items = shelf.items.iter().map(AsRef::as_ref).filter(|item: &&Item| extra.has_genre(item));
        let kind = |item: &Item| if item.is(Kind::Movie) { Kind::Movie } else { Kind::Series };
        let metas = if shelf.wide {
            items.skip(extra.skip).take(PAGE).map(|item| wide_card(item, kind(item), &viewer.base_url, "")).collect()
        } else {
            page(items, None, extra.skip)
        };
        return Ok(Some(json!({ "metas": metas })));
    }
    let Some(source) = source(&view, profile, !app.config.keys.tmdb.is_empty(), kind, id) else { return Ok(None) };
    let metas = match source {
        Source::Empty => Vec::new(),
        // Compared with every title, so a very long one would take seconds.
        _ if extra.search.len() > 120 => Vec::new(),
        Source::TitleSearch(_) if extra.search.is_empty() => Vec::new(),
        Source::TitleSearch(kind) => meta::page::search(app, viewer, kind.as_str(), &extra.search).await?,
        // Each sports row is one page.
        Source::Sports if extra.skip > 0 => Vec::new(),
        Source::Sports => sports::row(app, id).await.unwrap_or_default().iter().map(|item| card(item, None)).collect(),
        Source::Personal(kind) => {
            let items = personal_row(app, viewer, &view, id).await;
            let shown = items.iter().filter(|item| kind.is_none_or(|kind| item.is(kind)) && extra.has_genre(item));
            let shown = shown.enumerate().skip(extra.skip).take(PAGE);
            let base = &viewer.base_url;
            match id {
                TOP => shown.map(|(place, item)| numbered_card(item, base, place + 1)).collect(),
                NEW_EPISODES => shown.map(|(_, item)| wide_card(item, Kind::Series, base, &item.release_info)).collect(),
                _ => shown.map(|(_, item)| card(item, kind)).collect(),
            }
        }
        Source::LibrarySearch(..) if extra.search.is_empty() => Vec::new(),
        Source::Nightly(kind, rows) if view.plan.row(id).is_some_and(|row| row.wide) => titles(&view, profile, kind, &rows, &extra)
            .skip(extra.skip)
            .take(PAGE)
            .map(|item| wide_card(item, kind, &viewer.base_url, ""))
            .collect(),
        Source::Nightly(kind, rows) | Source::LibrarySearch(kind, rows) => {
            page(titles(&view, profile, kind, &rows, &extra), Some(kind), extra.skip)
        }
    };
    if first_page {
        warm(app, viewer, &metas);
    }
    Ok(Some(json!({ "metas": metas })))
}

/// A personal row. Whatever it says, children only see their own titles.
async fn personal_row(app: &App, viewer: &Viewer, view: &View, id: &str) -> Vec<Item> {
    let mut items = match id {
        TOP | DANISH => put_together(view, id),
        _ => personal::row(app, viewer, id).await.unwrap_or_default(),
    };
    items.retain(|item| allowed(view, viewer.person.profile, item));
    items
}

/// The first ten there is a poster for, or one title from each row in turn.
fn put_together(view: &View, id: &str) -> Vec<Item> {
    let rows: Vec<&[Item]> = made_of(id).iter().map(|row| view.row(row)).collect();
    if id == TOP {
        let ten: Vec<Item> = rows.concat().into_iter().filter(|item| !item.cinema && picture::has_poster(item)).take(10).collect();
        return if ten.len() == 10 { ten } else { Vec::new() };
    }
    let longest = rows.iter().map(|row| row.len()).max().unwrap_or(0);
    (0..longest).flat_map(|place| rows.iter().filter_map(move |row| row.get(place))).cloned().collect()
}

fn allowed(view: &View, profile: Profile, item: &Item) -> bool {
    !profile.children()
        || [Kind::Movie, Kind::Series].into_iter().any(|kind| item.is(kind) && view.lookup(profile, kind, &item.id).is_some())
}

/// The titles of some rows in order, each once.
fn titles<'a>(view: &'a View, profile: Profile, kind: Kind, rows: &[&str], extra: &Extra) -> impl Iterator<Item = &'a Item> {
    let mut seen = std::collections::HashSet::new();
    let (extra, search) = (extra.clone(), extra.search.to_lowercase());
    let items: Vec<&Item> = rows.iter().flat_map(|row| view.row(row)).collect();
    items.into_iter().filter(move |item| {
        !item.id.is_empty()
            && item.is(kind)
            && view.shows(profile, kind, &item.id)
            && (search.is_empty() || matches(item, &search))
            && extra.has_genre(item)
            && seen.insert(item.id.as_str())
    })
}

/// `search` is in lower case: part of the name, an IMDb id or address, or a
/// name and a year.
fn matches(item: &Item, search: &str) -> bool {
    static IMDB: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:https?:/{1,2})?(?:(?:www|m)\.)?imdb\.com/title/(tt\d{5,10})(?:[/?#].*)?$|^(tt\d{5,10})$").expect("pattern")
    });
    static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(.+?)\s+\(?(18[89]\d|19\d\d|20\d\d)\)?\s*$").expect("pattern"));
    let name = item.name.to_lowercase();
    if name.contains(search) {
        return true;
    }
    if let Some(found) = IMDB.captures(search) {
        return found.get(1).or(found.get(2)).is_some_and(|id| item.id == id.as_str());
    }
    YEAR.captures(search).is_some_and(|found| name.contains(&found[1]) && item.release_info.contains(&found[2]))
}

fn page<'a>(items: impl Iterator<Item = &'a Item>, kind: Option<Kind>, skip: usize) -> Vec<Value> {
    items.skip(skip).take(PAGE).map(|item| card(item, kind)).collect()
}

/// One title in a row. The type is always `movie` or `series`, also when the
/// row was asked for by its library's name.
fn card(item: &Item, kind: Option<Kind>) -> Value {
    let media = kind.map_or(item.r#type.as_str(), |kind| kind.as_str());
    let mut meta = json!({ "id": item.id, "type": media, "name": item.name });
    let mut set = |name: &str, value: &str| {
        if !value.is_empty() {
            meta[name] = value.into();
        }
    };
    set("poster", &item.poster);
    set("background", &item.background);
    set("logo", &item.logo);
    set("releaseInfo", &item.release_info);
    set("description", &item.description);
    if item.poster.is_empty() && item.id.starts_with("tt") {
        set("poster", &format!("https://images.metahub.space/poster/medium/{}/img", item.id));
    }
    if let Some(minutes) = item.runtime {
        set("runtime", &format!("{minutes} min"));
    }
    if let Some(rating) = item.imdb_rating {
        set("imdbRating", &format!("{rating:.1}"));
    }
    // `ufc:2026-11-21` and `wwe:2026-01-24` are named by their day.
    if let Some((_, day)) = item.id.split_once(':').filter(|(_, day)| day.len() == 10 && day.as_bytes()[4] == b'-') {
        set("released", &format!("{day}T00:00:00.000Z"));
    }
    let genres = genres::danish(&item.genres);
    if !genres.is_empty() {
        meta["genres"] = genres.into();
    }
    meta
}

/// The title's own picture with its name, and `badge` in the corner.
fn wide_card(item: &Item, kind: Kind, base: &str, badge: &str) -> Value {
    let mut meta = card(item, Some(kind));
    // TMDB's picture with the title in it beats one with the name in our letters.
    let ready = item.logo.is_empty() && badge.is_empty() && !item.wide.is_empty();
    let drawn = if ready { None } else { picture::wide(base, item, badge) };
    if let Some(wide) = drawn.or((!item.wide.is_empty()).then(|| item.wide.clone())) {
        meta["poster"] = wide.into();
        meta["posterShape"] = "landscape".into();
    }
    meta
}

fn numbered_card(item: &Item, base: &str, number: usize) -> Value {
    let mut meta = card(item, Some(Kind::Movie));
    if let Some(drawn) = picture::numbered(base, item, number) {
        meta["poster"] = drawn.into();
        meta["posterShape"] = "square".into();
    }
    meta
}

/// Fetches the pages of the first three titles ahead, so they open at once.
/// Only what the rows describe is fetched here, never a stream search.
fn warm(app: &App, viewer: &Viewer, metas: &[Value]) {
    let text = |meta: &Value, name: &str| meta[name].as_str().unwrap_or_default().to_string();
    let titles: Vec<(String, String)> =
        metas.iter().map(|meta| (text(meta, "type"), text(meta, "id"))).filter(|(_, id)| id.starts_with("tt")).take(3).collect();
    if titles.is_empty() {
        return;
    }
    let (app, viewer) = (app.clone(), viewer.clone());
    tokio::spawn(async move {
        let _turn = app.catalog.warming.lock().await;
        for (kind, id) in titles {
            let _ = tokio::time::timeout(Duration::from_secs(4), meta::page::page(&app, &viewer, &kind, &id)).await;
        }
    });
}

#[cfg(test)]
mod tests;
