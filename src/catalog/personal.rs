//! Rows that depend on the person or the day: new and coming episodes, ready to
//! start, and the watchlist.
pub mod episodes;
mod tonight;
mod watched;
mod watchlist;

pub use tonight::likely_tonight;
pub use watchlist::{watchlist, watchlist_set};

use crate::{
    app::App,
    catalog::{data, data::Item, settings},
    model::{Kind, Profile, Target, Viewer},
    people,
};

pub const MY_LIST: &str = "mm-min-liste";
pub const READY_FOR_YOU: &str = "mm-klar-til-dig";
pub const READY_MOVIES: &str = "ready-movies";
pub const READY_SERIES: &str = "ready-series";
pub const NEW_EPISODES: &str = "new-episodes";
pub const UPCOMING_EPISODES: &str = "upcoming-episodes";

/// None when `row` is not one of these rows. The answer holds films and series
/// together, in the order to show; a children's address gets only titles from
/// its own catalog.
pub async fn row(app: &App, viewer: &Viewer, row: &str) -> Option<Vec<Item>> {
    let profile = viewer.person.profile;
    Some(match row {
        MY_LIST => watchlist::saved(app, &viewer.person.id, profile),
        READY_FOR_YOU => {
            let mut items = watched::ready(app, profile, Kind::Movie, watched::FOR_YOU_LIMIT, true).await;
            items.extend(watched::ready(app, profile, Kind::Series, watched::FOR_YOU_LIMIT, true).await);
            items
        }
        READY_MOVIES => watched::ready(app, profile, Kind::Movie, watched::READY_LIMIT, false).await,
        READY_SERIES => watched::ready(app, profile, Kind::Series, watched::READY_LIMIT, false).await,
        NEW_EPISODES => episodes::row(app, profile, &load(app, profile)?, None, episodes::Mode::New, 30),
        UPCOMING_EPISODES => episodes::row(app, profile, &load(app, profile)?, None, episodes::Mode::Upcoming, 365),
        _ => {
            let settings = load(app, profile)?;
            let (library, row) =
                settings.libraries.iter().find_map(|l| l.rows.iter().find(|r| r.id == row && r.enabled).map(|r| (l, r)))?;
            let hidden = library.teen && profile == Profile::Kids;
            let mode = match row.episodes.as_str() {
                "new" => Some(episodes::Mode::New),
                "upcoming" => Some(episodes::Mode::Upcoming),
                _ => None,
            };
            match (mode, row.playback.as_str()) {
                (None, playback) if playback != "family_popular" => return None,
                _ if hidden => Vec::new(),
                (Some(mode), _) => episodes::row(app, profile, &settings, Some(&library.id), mode, row.days),
                (None, _) => watched::family_popular(app, profile, row.limit as usize),
            }
        }
    })
}

/// A row the settings do not name but the manifest should list.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: Kind,
    pub home: bool,
}

/// The rows above that have a title for this viewer right now. "Min liste"
/// comes first and belongs at the top; the rest belong after the catalog.
pub async fn listed(app: &App, viewer: &Viewer) -> Vec<Listed> {
    let profile = viewer.person.profile;
    let mut out = Vec::new();
    let saved = watchlist::saved(app, &viewer.person.id, profile);
    for kind in [Kind::Movie, Kind::Series] {
        if saved.iter().any(|i| i.r#type == kind.as_str()) {
            out.push(Listed { id: MY_LIST, name: "Min liste", kind, home: true });
        }
    }
    for kind in [Kind::Movie, Kind::Series] {
        if !watched::ready(app, profile, kind, 1, true).await.is_empty() {
            out.push(Listed { id: READY_FOR_YOU, name: "Klar til dig", kind, home: false });
        }
    }
    for (id, name) in [(NEW_EPISODES, "Nye afsnit"), (UPCOMING_EPISODES, "Kommende afsnit")] {
        if row(app, viewer, id).await.is_some_and(|items| !items.is_empty()) {
            out.push(Listed { id, name, kind: Kind::Series, home: true });
        }
    }
    for (id, name, kind) in
        [(READY_MOVIES, "Klar med det samme · Film", Kind::Movie), (READY_SERIES, "Klar med det samme · Serier", Kind::Series)]
    {
        if !watched::ready(app, profile, kind, 1, false).await.is_empty() {
            out.push(Listed { id, name, kind, home: true });
        }
    }
    out
}

fn load(app: &App, profile: Profile) -> Option<settings::Settings> {
    settings::load(&settings::path(app, profile)).inspect_err(|error| tracing::warn!("catalog settings: {error:#}")).ok()
}

/// A film or series, not a sports event.
fn known_id(id: &str) -> bool {
    (id.starts_with("tt") || id.starts_with("tmdb:")) && Target::parse("movie", id).is_some()
}

fn title_target(kind: Kind, id: &str) -> Target {
    Target { kind, id: id.into(), season: 0, episode: 0 }
}

fn may_open(app: &App, profile: Profile, kind: Kind, id: &str) -> bool {
    !profile.children() || people::may_open(app, profile, &title_target(kind, id))
}

/// What is remembered about a title that may have left the catalog.
#[derive(Clone, Debug, Default, PartialEq)]
struct Known {
    title: String,
    year: u16,
    poster: String,
}

/// The card: from the catalog when it has the title, else from what is
/// remembered. None without a name, for a card that says "tt123" helps nobody.
fn card(app: &App, profile: Profile, kind: Kind, id: &str, known: &Known) -> Option<Item> {
    complete(data::lookup(app, profile, kind, id), kind, id, known)
}

fn complete(found: Option<Item>, kind: Kind, id: &str, known: &Known) -> Option<Item> {
    let mut item = found.unwrap_or_default();
    item.id = id.into();
    item.r#type = kind.as_str().into();
    if item.name.is_empty() {
        item.name = known.title.trim().into();
    }
    if item.release_info.is_empty() && known.year > 0 {
        item.release_info = known.year.to_string();
    }
    if item.poster.is_empty() {
        item.poster = known.poster.clone();
    }
    fill_poster(&mut item);
    (!item.name.is_empty()).then_some(item)
}

fn fill_poster(item: &mut Item) {
    if item.poster.is_empty() && item.id.starts_with("tt") {
        item.poster = format!("https://images.metahub.space/poster/medium/{}/img", item.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_uses_the_catalog_first() {
        let known = Known { title: "Remembered".into(), year: 1999, poster: String::new() };
        let found = Item { name: "Druk".into(), release_info: "2020".into(), poster: "https://img/druk.jpg".into(), ..Default::default() };
        let item = complete(Some(found), Kind::Movie, "tt10288566", &known).unwrap();
        assert_eq!((&*item.name, &*item.release_info, &*item.poster), ("Druk", "2020", "https://img/druk.jpg"));
        let item = complete(None, Kind::Series, "tt0000003", &known).unwrap();
        assert_eq!((&*item.r#type, &*item.name, &*item.release_info), ("series", "Remembered", "1999"));
        assert_eq!(item.poster, "https://images.metahub.space/poster/medium/tt0000003/img");
        assert_eq!(complete(None, Kind::Movie, "tt1", &Known::default()), None);
    }

    #[test]
    fn events_are_not_titles() {
        for (id, want) in [("tt0133093", true), ("tmdb:55", true), ("ufc:2026-11-21", false), ("boxing:a", false), ("", false)] {
            assert_eq!(known_id(id), want, "{id}");
        }
    }
}
