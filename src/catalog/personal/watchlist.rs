//! "Min liste": what a person saved on Min side, newest first.
use anyhow::{Context, Result, ensure};
use rusqlite::params;

use super::{Known, card, known_id, may_open};
use crate::{
    app::App,
    catalog::data::Item,
    db,
    model::{Kind, Profile},
    people,
};

const MOST: u32 = 200;

/// Empty for somebody unknown, whose age limit cannot be known either.
pub fn watchlist(app: &App, person_id: &str) -> Vec<Item> {
    let person = people::all(app)
        .inspect_err(|error| tracing::warn!("watchlist: {error:#}"))
        .ok()
        .and_then(|all| all.into_iter().find(|p| p.id == person_id));
    person.map(|p| saved(app, person_id, p.profile)).unwrap_or_default()
}

/// The titles this profile may open; the profile is a child's on `uden-unge`.
pub fn saved(app: &App, person_id: &str, profile: Profile) -> Vec<Item> {
    rows(app, person_id)
        .unwrap_or_else(|error| {
            tracing::warn!("watchlist: {error:#}");
            Vec::new()
        })
        .into_iter()
        .filter(|(kind, id, _)| may_open(app, profile, *kind, id))
        .filter_map(|(kind, id, known)| card(app, profile, kind, &id, &known))
        .collect()
}

fn rows(app: &App, person_id: &str) -> Result<Vec<(Kind, String, Known)>> {
    app.db.with(|c| {
        // Two titles saved in the same second: the last one written first.
        let mut query = c.prepare(
            "SELECT kind, title_id, title, year, COALESCE(poster,'') FROM watchlist WHERE person_id=?1
             ORDER BY added_at DESC, rowid DESC",
        )?;
        query
            .query_map([person_id], |r| {
                let kind = if r.get::<_, String>(0)? == "series" { Kind::Series } else { Kind::Movie };
                Ok((kind, r.get(1)?, Known { title: r.get(2)?, year: r.get(3)?, poster: r.get(4)? }))
            })?
            .collect()
    })
}

/// Saves or removes one title. An error of a wrong title or a full list is in
/// Danish and can be shown to the person.
pub fn watchlist_set(app: &App, person_id: &str, item: &Item, on: bool) -> Result<()> {
    if !on {
        app.db.with(|c| c.execute("DELETE FROM watchlist WHERE person_id=?1 AND title_id=?2", [person_id, &item.id]))?;
        return Ok(());
    }
    let person = people::all(app)?.into_iter().find(|p| p.id == person_id).context("Personen findes ikke længere.")?;
    add(app, person_id, person.profile, item)
}

fn add(app: &App, person_id: &str, profile: Profile, item: &Item) -> Result<()> {
    let kind = match item.r#type.as_str() {
        "movie" => Some(Kind::Movie),
        "series" => Some(Kind::Series),
        _ => None,
    };
    let kind = kind.filter(|kind| known_id(&item.id) && !item.name.trim().is_empty() && may_open(app, profile, *kind, &item.id));
    let kind = kind.context("Den titel kan ikke gemmes her.")?;
    let year: u16 = item.release_info.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0);
    let poster = Some(&item.poster).filter(|p| !p.is_empty());
    let saved = app.db.with(|c| {
        c.execute(
            // Replacing moves a title that was already there to the front.
            "INSERT OR REPLACE INTO watchlist (person_id, title_id, kind, title, poster, year, added_at)
             SELECT ?1,?2,?3,?4,?5,?6,?7 WHERE (SELECT COUNT(*) FROM watchlist WHERE person_id=?1 AND title_id<>?2) < ?8",
            params![person_id, item.id, kind.as_str(), item.name.trim(), poster, year, db::now(), MOST],
        )
    })?;
    ensure!(saved == 1, "Listen er fuld. Fjern noget først.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(id: &str, kind: &str) -> Item {
        Item { id: id.into(), r#type: kind.into(), name: format!("Titel {id}"), release_info: "2003–2012".into(), ..Default::default() }
    }

    #[test]
    fn newest_first_and_each_person_their_own() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let add = |person: &str, id: &str, kind: &str| add(&app, person, Profile::Main, &title(id, kind));
        for id in ["tt0000001", "tt0000002", "tt0000003", "tt0000001"] {
            add("liv", id, "movie").unwrap();
        }
        add("far", "tt0000009", "series").unwrap();
        let ids = |person: &str| rows(&app, person).unwrap().into_iter().map(|(_, id, _)| id).collect::<Vec<_>>();
        assert_eq!(ids("liv"), ["tt0000001", "tt0000003", "tt0000002"]);
        let far = rows(&app, "far").unwrap();
        assert_eq!(far, [(Kind::Series, "tt0000009".into(), Known { title: "Titel tt0000009".into(), year: 2003, poster: String::new() })]);
        watchlist_set(&app, "liv", &title("tt0000003", "movie"), false).unwrap();
        assert_eq!(ids("liv"), ["tt0000001", "tt0000002"]);
        for (id, kind) in [("tt1", "channel"), ("ufc:2026-11-21", "movie"), ("../etc", "movie")] {
            assert_eq!(add("liv", id, kind).unwrap_err().to_string(), "Den titel kan ikke gemmes her.", "{id}");
        }
    }

    #[test]
    fn a_full_list_says_so_but_a_saved_title_can_move() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        for n in 0..MOST {
            add(&app, "liv", Profile::Main, &title(&format!("tt{n:07}"), "movie")).unwrap();
        }
        let full = add(&app, "liv", Profile::Main, &title("tt9999999", "movie")).unwrap_err();
        assert_eq!(full.to_string(), "Listen er fuld. Fjern noget først.");
        add(&app, "liv", Profile::Main, &title("tt0000000", "movie")).unwrap();
        assert_eq!(rows(&app, "liv").unwrap()[0].1, "tt0000000");
    }
}
