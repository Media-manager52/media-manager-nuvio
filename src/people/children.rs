//! What Børn and Unge may open. When in doubt the answer is no.
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::SystemTime,
};

use crate::{
    app::App,
    catalog::{
        data::{self, Item, Snapshot},
        settings::{self, Settings},
    },
    model::{Kind, Profile, Target},
};

/// The children's settings as last read, and the time and size of that file.
#[derive(Default)]
pub struct SettingsFile(Mutex<Option<(SystemTime, u64, Arc<Settings>)>>);

/// Adults may open everything. Children only what their own catalog holds.
pub fn may_open(app: &App, profile: Profile, target: &Target) -> bool {
    match profile {
        Profile::Main => true,
        // Unge sees every row, so which rows are for teenagers does not matter.
        Profile::Teen => child_may_open(profile, target, &data::current(app, profile), None),
        Profile::Kids => child_may_open(profile, target, &data::current(app, profile), current_settings(app).as_deref()),
    }
}

/// An episode opens when its series does. Sport is in no children's catalog.
///
/// Unge may open every title in the snapshot. Børn may open a title only when a
/// row that the settings have now, in a library that is not for teenagers,
/// holds it. So a title in both kinds of rows is open, and one from a teen row
/// that was just switched off stays closed until the next build removes it.
fn child_may_open(profile: Profile, target: &Target, snapshot: &Snapshot, settings: Option<&Settings>) -> bool {
    let holds = |row: &str| snapshot.catalogs.get(row).is_some_and(|items| items.iter().any(|item| same_title(item, target)));
    match profile {
        Profile::Main => true,
        Profile::Teen => snapshot.catalogs.keys().any(|row| holds(row)),
        Profile::Kids => settings.is_some_and(|settings| childrens_rows(settings).any(holds)),
    }
}

/// Rows that show a title is for Børn. A row filled from what the family
/// watched or from coming episodes says nothing about who a title is for.
fn childrens_rows(settings: &Settings) -> impl Iterator<Item = &str> {
    let for_teens = |id: &str| settings.libraries.iter().filter(|l| l.teen).any(|l| l.rows.iter().any(|r| r.id.trim() == id));
    let rows = settings.libraries.iter().filter(|l| !l.teen).flat_map(|l| &l.rows);
    rows.filter(|r| r.enabled && r.episodes.is_empty() && r.playback.is_empty()).map(|r| r.id.trim()).filter(move |id| !for_teens(id))
}

/// The kind must fit: TMDB numbers films and series separately, so the same
/// number is two different titles.
fn same_title(item: &Item, target: &Target) -> bool {
    let kind = match target.kind {
        Kind::Movie => "movie",
        Kind::Series => "series",
    };
    if item.r#type != kind {
        return false;
    }
    match target.id.strip_prefix("tmdb:") {
        Some(number) => item.id == target.id || (item.tmdb_id != 0 && number.parse() == Ok(item.tmdb_id)),
        None => target.id.starts_with("tt") && item.id == target.id,
    }
}

/// Read again when the file changed. None when it is missing or broken: then
/// nothing says which rows are for teenagers.
fn current_settings(app: &App) -> Option<Arc<Settings>> {
    let path = settings::path(app, Profile::Kids);
    let read = || -> anyhow::Result<Arc<Settings>> {
        let file = std::fs::metadata(&path)?;
        let (changed, size) = (file.modified()?, file.len());
        let mut kept = app.people.settings.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, bytes, settings)) = &*kept
            && (*at, *bytes) == (changed, size)
        {
            return Ok(settings.clone());
        }
        *kept = None;
        let settings = Arc::new(settings::load(&path)?);
        *kept = Some((changed, size, settings.clone()));
        Ok(settings)
    };
    read().inspect_err(|e| tracing::error!("Børn is closed, the children's catalog settings could not be read: {e:#}")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: &str = r#"{"libraries":[
        {"id":"kids-film","name":"Børnefilm","type":"movie","rows":[{"id":"kids-film-popular","name":"Populære"}]},
        {"id":"kids-serier","name":"Børneserier","type":"series","rows":[{"id":"kids-serier-popular","name":"Populære"}]},
        {"id":"unge-film","name":"Film for unge","type":"movie","teen":true,"rows":[{"id":"unge-film-popular","name":"Populære"}]},
        {"id":"unge-serier","name":"Serier for unge","type":"series","teen":true,"rows":[{"id":"unge-serier-popular","name":"Populære"}]}]}"#;

    /// Rasmus Klump (tt1) is in both sections, the film tt2 and the series tt3
    /// only in the teen one.
    const SNAPSHOT: &str = r#"{"catalogs":{
        "kids-film-popular":[{"id":"tt0000001","tmdb_id":101,"type":"movie"},{"id":"tt0000009","type":"movie"},{"id":"tmdb:900","tmdb_id":900,"type":"movie"}],
        "kids-serier-popular":[{"id":"tt0000004","tmdb_id":104,"type":"series"},{"id":"tt0000008","type":""}],
        "unge-film-popular":[{"id":"tt0000001","tmdb_id":101,"type":"movie"},{"id":"tt0000002","tmdb_id":104,"type":"movie"}],
        "unge-serier-popular":[{"id":"tt0000003","tmdb_id":103,"type":"series"}]}}"#;

    fn settings(text: &str) -> Settings {
        serde_json::from_str(text).unwrap()
    }

    fn snapshot(text: &str) -> Snapshot {
        serde_json::from_str(text).unwrap()
    }

    fn target(kind: &str, id: &str) -> Target {
        Target::parse(kind, id).unwrap_or_else(|| panic!("{kind} {id}"))
    }

    fn kids(target: &Target, snapshot: &Snapshot, settings: &Settings) -> bool {
        child_may_open(Profile::Kids, target, snapshot, Some(settings))
    }

    fn teen(target: &Target, snapshot: &Snapshot, settings: &Settings) -> bool {
        child_may_open(Profile::Teen, target, snapshot, Some(settings))
    }

    #[test]
    fn children_open_only_their_own_catalog() {
        let (settings, snapshot) = (settings(SETTINGS), snapshot(SNAPSHOT));
        for (what, kind, id, for_kids, for_teens) in [
            ("in both sections", "movie", "tt0000001", true, true),
            ("only for teenagers", "movie", "tt0000002", false, true),
            ("a teen episode", "series", "tt0000003:5:13", false, true),
            ("a children's episode", "series", "tt0000004:1:2", true, true),
            ("a special", "series", "tt0000004:0:1", true, true),
            ("an adult film", "movie", "tt0133093", false, false),
            ("an adult episode", "series", "tt0944947:1:1", false, false),
            ("a film asked for as a series", "series", "tt0000001:1:1", false, false),
            ("a series asked for as a film", "movie", "tt0000004", false, false),
            ("a title without a kind", "series", "tt0000008:1:1", false, false),
            ("another spelling of the id", "movie", "tt1", false, false),
            ("a longer id", "movie", "tt00000010", false, false),
            ("a TMDB id in both sections", "movie", "tmdb:101", true, true),
            ("a TMDB id only for teenagers", "series", "tmdb:103:5:13", false, true),
            ("the series behind a number", "series", "tmdb:104:1:1", true, true),
            ("the teen film behind the same number", "movie", "tmdb:104", false, true),
            ("a title TMDB alone knows", "movie", "tmdb:900", true, true),
            ("an unknown TMDB id", "movie", "tmdb:603", false, false),
            ("no TMDB id", "movie", "tmdb:0", false, false),
            ("a number too large", "movie", "tmdb:9999999999", false, false),
            ("UFC", "movie", "ufc:2026-11-21", false, false),
            ("boxing", "movie", "boxing:2026-11-21:a-b", false, false),
            ("wrestling", "movie", "wrestling:raw", false, false),
        ] {
            let target = target(kind, id);
            assert_eq!(kids(&target, &snapshot, &settings), for_kids, "Børn: {what}");
            assert_eq!(teen(&target, &snapshot, &settings), for_teens, "Unge: {what}");
            assert!(child_may_open(Profile::Main, &target, &snapshot, None), "Voksen: {what}");
        }
    }

    #[test]
    fn sport_stays_closed_even_when_a_row_holds_it() {
        let snapshot = snapshot(r#"{"catalogs":{"kids-film-popular":[{"id":"ufc:2026-11-21","type":"movie"}]}}"#);
        let event = target("movie", "ufc:2026-11-21");
        assert!(!kids(&event, &snapshot, &settings(SETTINGS)) && !teen(&event, &snapshot, &settings(SETTINGS)));
    }

    #[test]
    fn nothing_known_means_closed() {
        let film = target("movie", "tt0000001");
        let (full, known) = (snapshot(SNAPSHOT), settings(SETTINGS));
        for empty in ["{}", r#"{"catalogs":{}}"#, r#"{"catalogs":{"kids-film-popular":[]}}"#] {
            assert!(!kids(&film, &snapshot(empty), &known) && !teen(&film, &snapshot(empty), &known), "{empty}");
        }
        assert!(!child_may_open(Profile::Kids, &film, &full, None), "no settings");
        assert!(!kids(&film, &full, &settings("{}")), "empty settings");
        assert!(child_may_open(Profile::Teen, &film, &full, None), "Unge needs only the snapshot");
    }

    /// The snapshot is older than the settings until the next build is done.
    #[test]
    fn a_teen_title_stays_closed_while_the_settings_change() {
        let snapshot = snapshot(SNAPSHOT);
        let (teen_film, both) = (target("movie", "tt0000002"), target("movie", "tt0000001"));
        let change = |f: &dyn Fn(&mut Settings)| {
            let mut changed = settings(SETTINGS);
            f(&mut changed);
            changed
        };
        for (what, changed) in [
            ("the teen row switched off", change(&|s| s.libraries[2].rows[0].enabled = false)),
            ("the teen library gone", change(&|s| drop(s.libraries.remove(2)))),
            ("the whole section gone", change(&|s| s.libraries.retain(|l| !l.teen))),
            ("the teen row gone", change(&|s| s.libraries[2].rows.clear())),
            (
                "the row also named in a children's library",
                change(&|s| s.libraries[0].rows = [s.libraries[0].rows.clone(), s.libraries[2].rows.clone()].concat()),
            ),
        ] {
            assert!(!kids(&teen_film, &snapshot, &changed), "{what}: Børn got a teen title");
            assert!(kids(&both, &snapshot, &changed), "{what}: Børn lost its own title");
            assert!(teen(&teen_film, &snapshot, &changed), "{what}: Unge lost a title");
        }
        let off = change(&|s| s.libraries[0].rows[0].enabled = false);
        assert!(!kids(&both, &snapshot, &off), "only a teen row is left");
        let turned = change(&|s| s.libraries[0].teen = true);
        assert!(!kids(&target("movie", "tt0000009"), &snapshot, &turned), "the library became a teen one");
    }

    /// A teenager's film in "Populært i familien" is not a children's film.
    #[test]
    fn rows_made_from_other_rows_open_nothing() {
        for field in [r#""playback":"family-popular""#, r#""episodes":"new""#] {
            let settings = settings(&format!(
                r#"{{"libraries":[{{"id":"f","name":"F","type":"movie","rows":[{{"id":"family","name":"F",{field}}}]}}]}}"#
            ));
            let snapshot = snapshot(r#"{"catalogs":{"family":[{"id":"tt0000002","type":"movie"}]}}"#);
            assert!(!kids(&target("movie", "tt0000002"), &snapshot, &settings), "{field}");
        }
    }

    #[test]
    fn todays_settings_split_the_rows() {
        let settings = settings::load("assets/catalogs-kids.json".as_ref()).unwrap();
        let rows: Vec<&str> = childrens_rows(&settings).collect();
        assert!(rows.contains(&"kids-film-populaere") && rows.contains(&"kids-serier-populaere"));
        assert!(rows.iter().all(|r| r.starts_with("kids-")), "{rows:?}");
        for library in settings.libraries.iter().filter(|l| l.teen) {
            let row = &library.rows[0].id;
            let kind = &library.r#type;
            let snapshot = snapshot(&format!(r#"{{"catalogs":{{"{row}":[{{"id":"tt0000002","type":"{kind}"}}]}}}}"#));
            let target = target(kind, if kind == "movie" { "tt0000002" } else { "tt0000002:1:1" });
            assert!(!kids(&target, &snapshot, &settings) && teen(&target, &snapshot, &settings), "{row}");
        }
    }

    #[test]
    fn settings_follow_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let path = settings::path(&app, Profile::Kids);
        assert!(current_settings(&app).is_none(), "no file");
        std::fs::write(&path, SETTINGS).unwrap();
        assert_eq!(current_settings(&app).unwrap().libraries.len(), 4);
        assert!(Arc::ptr_eq(&current_settings(&app).unwrap(), &current_settings(&app).unwrap()), "read once");
        std::fs::write(&path, r#"{"libraries":[{"id":"a"}]}"#).unwrap();
        assert_eq!(current_settings(&app).unwrap().libraries.len(), 1);
        std::fs::write(&path, r#"{"libraries":"#).unwrap();
        assert!(current_settings(&app).is_none(), "a broken file");
        assert!(current_settings(&app).is_none(), "still broken");
        std::fs::remove_file(&path).unwrap();
        assert!(current_settings(&app).is_none(), "the file is gone");
        assert!(may_open(&app, Profile::Main, &target("movie", "tt0133093")));
    }
}
