//! Nuvio's collection tiles and their pictures.
//!
//! The TVs have these collections installed: ids, order, types and picture
//! addresses must stay as they are. Nuvio replaces a collection when the same
//! id is imported again.
pub mod editor;
pub mod uploads;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use axum::{
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use futures::future::join_all;
use serde_json::{Map, Value, json};

use crate::{
    app::App,
    catalog::{
        data::{self, Snapshot},
        personal,
        services::{self, Services},
        settings::{self, Library, Row, Settings},
    },
    model::{Profile, Viewer},
    sports,
};

#[cfg(test)]
mod tests;

/// A shorter "most watched in the family" row is not shown.
const FAMILY_ROW_MIN: usize = 5;

type Hub = (&'static str, &'static str, &'static [&'static str]);

const STREAMING_ID: &str = "media-manager-streaming";
/// The tiles of these open as a page like the front page, a row for each
/// theme. The rest have one or two rows each and stay a grid with tabs.
const PAGES: &[&str] = &["media-manager-libraries", "media-manager-kids", STREAMING_ID];

const STREAMING: &[Hub] = &[
    ("mm-hub-dr", "DR", &["streaming-nyt-pa-drtv", "streaming-dr"]),
    ("mm-hub-tv2", "TV 2", &["streaming-nyt-pa-tv-2-play", "streaming-tv-2"]),
    ("mm-hub-netflix", "Netflix", &["streaming-nyt-pa-netflix", "streaming-netflix", "studier-netflix"]),
    (
        "mm-hub-disney",
        "Disney+",
        &["streaming-nyt-pa-disney", "streaming-disney", "studier-disney", "studier-pixar", "studier-marvel", "studier-lucasfilm"],
    ),
    ("mm-hub-hbo-max", "HBO Max", &["streaming-nyt-pa-hbo-max", "streaming-hbo-max", "studier-warner-bros"]),
    ("mm-hub-apple-tv", "Apple TV+", &["streaming-apple-tv", "studier-apple"]),
    ("mm-hub-prime", "Prime Video", &["streaming-prime-video", "studier-amazon"]),
    ("mm-hub-viaplay", "Viaplay", &["streaming-nyt-pa-viaplay", "streaming-viaplay"]),
    ("mm-hub-paramount", "Paramount+", &["streaming-paramount"]),
    ("mm-hub-bbc", "BBC", &["streaming-bbc"]),
];

const KIDS_HUBS: &[Hub] = &[
    ("mm-kidshub-ramasjang", "DR Ramasjang", &["kids-kanaler-ramasjang"]),
    (
        "mm-kidshub-disney",
        "Disney",
        &[
            "kids-studier-disney",
            "kids-studier-disney-klassikere",
            "kids-kanaler-disney-plus",
            "kids-kanaler-disney-junior",
            "kids-kanaler-disney-channel",
        ],
    ),
    ("mm-kidshub-pixar", "Pixar", &["kids-studier-pixar"]),
    ("mm-kidshub-dreamworks", "DreamWorks", &["kids-studier-dreamworks"]),
    ("mm-kidshub-illumination", "Illumination", &["kids-studier-illumination"]),
    ("mm-kidshub-ghibli", "Studio Ghibli", &["kids-studier-ghibli"]),
    ("mm-kidshub-nickelodeon", "Nickelodeon", &["kids-kanaler-nickelodeon", "kids-kanaler-nick-jr"]),
    ("mm-kidshub-cartoon-network", "Cartoon Network", &["kids-kanaler-cartoon-network"]),
    ("mm-kidshub-dr-ultra", "DR Ultra", &["unge-serier-dr-ultra"]),
];

/// Tile, title (also the type its rows are listed under), emoji and rows. The
/// first row gives the tile its picture until one is drawn.
const SPORTS: &[(&str, &str, &str, &[&str])] = &[
    ("mm-wrestling-wwe", "WWE", "🤼", &["wrestling-wwe-events", "wrestling-wwe-weekly"]),
    ("mm-wrestling-aew", "AEW", "🤼", &["wrestling-aew-events", "wrestling-aew-weekly"]),
    ("mm-ufc", "UFC", "🥊", &["ufc-events", "ufc-fight-nights"]),
    ("mm-boxing", "Boksning", "🥊", &["boxing-fights"]),
];

/// What the answer needs besides the settings and the built catalog.
#[derive(Default)]
struct Live {
    /// TMDB can be asked, so episode rows and wrestling are there.
    tmdb: bool,
    /// Rows filled from what people watched that have enough titles.
    popular: HashSet<String>,
    /// Newest event's backdrop by sports tile.
    sports: HashMap<&'static str, String>,
    /// Everything on each streaming service.
    services: Arc<Services>,
}

pub async fn collections(app: &App, viewer: &Viewer) -> Option<Value> {
    let profile = viewer.person.profile;
    let settings = match settings::load(&settings::path(app, profile)) {
        Ok(settings) => settings,
        Err(error) => {
            // An error leaves the TV as it is; an empty list would clear it.
            tracing::error!("collections: {error:#}");
            return None;
        }
    };
    let art = Art::read(app, profile);
    let mut live = Live { tmdb: !app.config.keys.tmdb.is_empty(), ..Default::default() };
    let from_playback: Vec<String> =
        shelves(&settings).into_iter().flat_map(|(_, rows)| rows).filter(|r| !r.playback.is_empty()).map(|r| r.id.clone()).collect();
    for row in from_playback {
        if personal::row(app, viewer, &row).await.is_some_and(|items| items.len() >= FAMILY_ROW_MIN) {
            live.popular.insert(row);
        }
    }
    if profile == Profile::Main {
        live.services = services::current(app);
        let art = &art;
        let lookups =
            SPORTS.iter().filter(|(tile, ..)| live.sports_tile(tile) && !art.complete(tile)).map(|(tile, _, _, rows)| async move {
                let items = tokio::time::timeout(Duration::from_secs(15), sports::row(app, rows[0])).await.ok()??;
                items.into_iter().map(|item| item.background).find(|b| !b.is_empty()).map(|b| (*tile, b))
            });
        live.sports = join_all(lookups).await.into_iter().flatten().collect();
    }
    let base = viewer.base_url.strip_suffix("/uden-unge").unwrap_or(&viewer.base_url);
    let mut groups = build(&settings, &data::current(app, profile), profile, base, &art, &live);
    editor::apply(app, profile, &mut groups);
    uploads::apply(app, viewer, &mut groups);
    Some(groups)
}

/// The rows in use by library, each id once.
fn shelves(settings: &Settings) -> Vec<(&Library, Vec<&Row>)> {
    let mut seen = HashSet::new();
    let known = |library: &Library| matches!(library.r#type.as_str(), "movie" | "series") && !library.id.is_empty();
    let mut out = Vec::new();
    for library in settings.libraries.iter().filter(|l| known(l)) {
        let rows: Vec<&Row> = library.rows.iter().filter(|r| r.enabled && !r.id.is_empty() && seen.insert(r.id.as_str())).collect();
        if !rows.is_empty() {
            out.push((library, rows));
        }
    }
    out
}

struct Source {
    shelf: String,
    row: String,
    teen: bool,
}

#[derive(Default)]
struct Folder {
    id: String,
    title: String,
    emoji: &'static str,
    /// Used until a tile is drawn.
    backdrop: String,
    sources: Vec<Source>,
}

fn build(settings: &Settings, snapshot: &Snapshot, profile: Profile, base: &str, art: &Art, live: &Live) -> Value {
    let shelves = shelves(settings);
    let titles = |row: &Row| snapshot.catalogs.get(&row.id).map(Vec::as_slice).unwrap_or_default();
    let episodes = live.tmdb
        && shelves.iter().any(|(library, rows)| {
            library.r#type == "series"
                && rows.iter().any(|r| !r.episodes.is_empty())
                && rows.iter().flat_map(|r| titles(r)).any(|item| !settings.episodes_exclude.contains(&item.id))
        });
    // Before the first nightly build every row is listed, so the tiles can be
    // installed at once.
    let shown = |row: &Row| {
        snapshot.catalogs.is_empty() || !titles(row).is_empty() || (episodes && !row.episodes.is_empty()) || live.popular.contains(&row.id)
    };
    let source = |library: &Library, row: &Row| Source { shelf: library.name.trim().into(), row: row.id.clone(), teen: library.teen };

    let libraries = shelves
        .iter()
        .map(|(library, rows)| Folder {
            id: format!("mm-{}", library.id),
            title: library.name.trim().into(),
            emoji: emoji(library),
            backdrop: rows.iter().flat_map(|r| titles(r)).map(|item| &item.background).find(|b| !b.is_empty()).cloned().unwrap_or_default(),
            sources: rows.iter().filter(|r| shown(r)).map(|r| source(library, r)).collect(),
        })
        .collect();

    let hubs = |hubs: &[Hub]| -> Vec<Folder> {
        hubs.iter()
            .map(|(id, title, rows)| {
                // Two tabs with the same name cannot be told apart on the TV.
                let mut tabs = HashSet::new();
                let mut sources: Vec<Source> = rows
                    .iter()
                    .filter_map(|id| shelves.iter().find_map(|(library, rows)| Some((*library, *rows.iter().find(|r| r.id == *id)?))))
                    .filter(|(library, row)| shown(row) && tabs.insert(tab(library, row)))
                    .map(|(library, row)| source(library, row))
                    .collect();
                // What is popular and new there first, then the themes, the channel's own
                // and at last everything.
                let place = usize::from(rows[0].starts_with("streaming-nyt-") && sources.first().is_some_and(|s| s.row == rows[0]));
                let source = |s: &services::Shelf| Source { shelf: s.service.into(), row: s.id.clone(), teen: false };
                let (whole, themes): (Vec<_>, Vec<_>) = live.services.of_tile(id).partition(|s| s.whole);
                sources.splice(place..place, themes.into_iter().map(source));
                // The first title is the large picture at the top: a known one.
                if place == 1 && sources.get(1).is_some_and(|s| s.row.ends_with("-populaert")) {
                    sources.swap(0, 1);
                }
                sources.extend(whole.into_iter().map(source));
                Folder { id: id.to_string(), title: title.to_string(), emoji: "📺", sources, ..Default::default() }
            })
            .collect()
    };

    let sports = || -> Vec<Folder> {
        let tiles = SPORTS.iter().filter(|(tile, ..)| live.sports_tile(tile));
        tiles
            .map(|(id, title, emoji, rows)| Folder {
                id: id.to_string(),
                title: title.to_string(),
                emoji,
                backdrop: live.sports.get(id).cloned().unwrap_or_default(),
                sources: rows.iter().map(|row| Source { shelf: title.to_string(), row: row.to_string(), teen: false }).collect(),
            })
            .collect()
    };

    let mut out = Vec::new();
    let mut add = |id: &str, title: &str, pinned: bool, mut folders: Vec<Folder>| {
        folders.retain(|f| !f.sources.is_empty());
        if folders.is_empty() && !pinned {
            return;
        }
        if profile == Profile::Kids {
            folders.iter_mut().for_each(|f| f.sources.retain(|s| !s.teen));
            folders.retain(|f| !f.sources.is_empty());
        }
        let folders: Vec<Value> = folders.iter().map(|f| tile(f, profile, base, art)).collect();
        // Without everything on each service its tiles have few rows too.
        let page = PAGES.contains(&id) && (id != STREAMING_ID || live.services_shown());
        out.push(json!({
            "id": id, "title": title, "pinToTop": pinned, "focusGlowEnabled": true,
            "viewMode": if page { "FOLLOW_LAYOUT" } else { "TABBED_GRID" }, "showAllTab": false, "folders": folders,
        }));
    };
    if profile.children() {
        add("media-manager-kids", "Børn", true, libraries);
        add("media-manager-kids-hubs", "Kanaler & Studier", false, hubs(KIDS_HUBS));
    } else {
        add("media-manager-libraries", "Biblioteker", true, libraries);
        add(STREAMING_ID, "Streaming", false, hubs(STREAMING));
        add("media-manager-wrestling", "Kampsport", false, sports());
    }
    Value::Array(out)
}

impl Live {
    fn services_shown(&self) -> bool {
        !self.services.shelves.is_empty()
    }

    fn sports_tile(&self, tile: &str) -> bool {
        self.tmdb || !tile.starts_with("mm-wrestling-")
    }
}

/// A drawn tile already shows its title, so Nuvio must not write it again.
fn tile(folder: &Folder, profile: Profile, base: &str, art: &Art) -> Value {
    let addon = if profile.children() { "community.media-manager.kids" } else { "community.media-manager.private" };
    let (picture, logo) = (format!("{}.jpg", folder.id), format!("{}-logo.png", folder.id));
    let drawn = art.has(&picture);
    let mut out = Map::new();
    let mut text = |key: &str, value: &str| {
        if !value.is_empty() {
            out.insert(key.into(), value.into());
        }
    };
    text("id", &folder.id);
    text("title", &folder.title);
    text("tileShape", "LANDSCAPE");
    if drawn {
        text("coverImageUrl", &format!("{base}/art/{picture}"));
    } else if folder.backdrop.is_empty() {
        text("coverEmoji", folder.emoji);
    } else {
        text("coverImageUrl", &folder.backdrop);
    }
    text("heroBackdropUrl", art.heroes.get(&folder.id).unwrap_or(&folder.backdrop));
    if art.has(&logo) {
        text("titleLogoUrl", &format!("{base}/art/{logo}"));
    }
    out.insert("hideTitle".into(), drawn.into());
    let source = |s: &Source| json!({ "provider": "addon", "addonId": addon, "type": s.shelf, "catalogId": s.row });
    out.insert("sources".into(), folder.sources.iter().map(source).collect());
    Value::Object(out)
}

fn tab(library: &Library, row: &Row) -> String {
    let name = row.name.trim();
    name.strip_prefix(&format!("{} · ", library.name)).unwrap_or(name).trim().to_lowercase()
}

fn emoji(library: &Library) -> &'static str {
    let name = library.name.to_lowercase();
    match () {
        _ if name.contains("jul") => "🎄",
        _ if name.contains("tegnefilm") => "🎨",
        _ if name.contains("børn") => "🧸",
        _ if library.r#type == "series" => "📺",
        _ => "🎬",
    }
}

/// `art/` for adults and `art/kids/` for children. A separate script draws
/// them each night: `<tile>.jpg`, `<tile>-logo.png` and `art.json` with the
/// picture behind each tile.
struct Art {
    folder: PathBuf,
    heroes: HashMap<String, String>,
}

impl Art {
    fn read(app: &App, profile: Profile) -> Art {
        let folder = app.config.data_dir.join(if profile.children() { "art/kids" } else { "art" });
        let manifest: HashMap<String, Value> =
            std::fs::read(folder.join("art.json")).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        let hero = |entry: &Value| entry["hero"].as_str().filter(|h| !h.is_empty()).map(String::from);
        Art { folder, heroes: manifest.iter().filter_map(|(id, entry)| Some((id.clone(), hero(entry)?))).collect() }
    }

    fn has(&self, file: &str) -> bool {
        self.folder.join(file).is_file()
    }

    fn complete(&self, tile: &str) -> bool {
        self.has(&format!("{tile}.jpg")) && self.heroes.contains_key(tile)
    }
}

/// `/{token}/art/{file}`. No tile id is in both folders, so the file name
/// alone finds the picture.
pub async fn art(app: &App, file: &str) -> Response {
    let not_found = || StatusCode::NOT_FOUND.into_response();
    let Some((name, kind)) = file.rsplit_once('.') else { return not_found() };
    let plain = !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let kind = match kind {
        "jpg" if plain => "image/jpeg",
        "png" if plain => "image/png",
        _ => return not_found(),
    };
    for folder in ["art", "art/kids"] {
        let path = app.config.data_dir.join(folder).join(file);
        let Ok(info) = tokio::fs::metadata(&path).await else { continue };
        if !info.is_file() {
            continue;
        }
        let Ok(bytes) = tokio::fs::read(&path).await else { continue };
        let mut answer = picture(kind, bytes);
        let saved =
            info.modified().ok().map(|at| chrono::DateTime::<chrono::Utc>::from(at).format("%a, %d %b %Y %H:%M:%S GMT").to_string());
        if let Some(value) = saved.and_then(|at| at.parse().ok()) {
            answer.headers_mut().insert(header::LAST_MODIFIED, value);
        }
        return answer;
    }
    match built_in(file).or_else(|| built_in(&format!("badges/{file}"))) {
        Some(bytes) => picture(kind, bytes),
        None => not_found(),
    }
}

/// The address stays the same when a tile is drawn again, so a day at most.
fn picture(kind: &'static str, bytes: impl IntoResponse) -> Response {
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "public, max-age=86400")], bytes).into_response()
}

macro_rules! assets {
    ($($name:literal)*) => {
        fn built_in(name: &str) -> Option<&'static [u8]> {
            match name {
                $($name => Some(include_bytes!(concat!("../../assets/", $name)).as_slice()),)*
                _ => None,
            }
        }
        #[cfg(test)]
        const ASSETS: &[&str] = &[$($name),*];
    };
}
// 180 kB in all.
assets! {
    "logo.png"
    "badges/1080p.png" "badges/4k.png" "badges/720p.png" "badges/anbefalet.png" "badges/atmos.png"
    "badges/bibliotek.png" "badges/bluray.png" "badges/dansk-tale.png" "badges/dansk-tekst-maaske.png"
    "badges/dansk-tekst.png" "badges/ddplus.png" "badges/dolby-vision.png" "badges/dts.png"
    "badges/engelsk-tale.png" "badges/hdr.png" "badges/hdr10plus.png" "badges/mindre-fil.png"
    "badges/ready.png" "badges/remux.png" "badges/saesonpakke.png" "badges/truehd.png" "badges/webdl.png"
    "badges/webrip.png"
}

/// Change this when a badge is drawn again: Nuvio keeps pictures by address.
const BADGE_VERSION: &str = "3";

/// `/assets/{*path}`: pictures with nothing private in them, without a token,
/// so the addresses can be in Nuvio's shared settings. `badges/badges.json` is
/// the badge rules a person imports in Nuvio by address.
pub fn asset(app: &App, path: &str) -> Response {
    if path == "badges/badges.json" {
        let rules = include_str!("../../assets/badges.json")
            .replace("\"/assets/badges/", &format!("\"{}/assets/badges/", app.config.public_url))
            .replace(".png\"", &format!(".png?v={BADGE_VERSION}\""));
        return ([(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "public, no-cache")], rules).into_response();
    }
    built_in(path).map_or_else(|| StatusCode::NOT_FOUND.into_response(), |bytes| picture("image/png", bytes))
}

/// The addon's icon in the manifest; Nuvio shows it on every card.
pub fn logo_url(app: &App) -> String {
    format!("{}/assets/logo.png", app.config.public_url)
}
