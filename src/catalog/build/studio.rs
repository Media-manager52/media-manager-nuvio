//! Edit fixed rows and their local subsets. The browser never
//! supplies source definitions, row ids to create, or age and profile rules.
use super::{Busy, hash, label};
use crate::{
    app::App,
    catalog::settings::{self, Row, Settings},
    model::Profile,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{fs, io::Write, os::unix::fs::OpenOptionsExt, path::Path};

pub const SORTS: &[(&str, &str)] = &[
    ("", "Standard"),
    ("created_desc", "Popularitet og år"),
    ("available_desc", "Senest udgivet til hjemmet"),
    ("votes_desc", "Popularitet og stemmer"),
    ("most_voted", "Flest stemmer"),
    ("rating_desc", "Højeste bedømmelse"),
    ("year_desc", "Nyeste først"),
    ("year_asc", "Ældste først"),
    ("title", "Alfabetisk"),
    ("list", "Listens rækkefølge"),
];

pub struct Catalog {
    pub revision: String,
    pub settings: Settings,
    pub undo: bool,
    text: String,
}

fn previous(profile: Profile) -> String {
    format!("catalog:undo:{}", label(profile))
}

pub fn load(app: &App, profile: Profile) -> Result<Catalog> {
    let text = fs::read_to_string(settings::path(app, profile)).context("Kataloget er ikke klar endnu.")?;
    let settings: Settings = serde_json::from_str(&text).map_err(|_| anyhow::anyhow!("Katalogindstillingerne kan ikke læses."))?;
    let revision = hash(text.as_bytes());
    let undo = app.db.setting::<(String, String)>(&previous(profile))?.is_some_and(|(after, _)| after == revision);
    Ok(Catalog { revision, settings, undo, text })
}

pub fn editable(row: &Row) -> bool {
    row.enabled && !row.id.trim().is_empty() && row.playback.is_empty() && row.episodes.is_empty() && !row.union
}

pub const LOCAL_SORTS: &[(&str, &str)] = &[
    ("", "Kildens rækkefølge"),
    ("list", "Valgte id’er i rækkefølge"),
    ("rating_desc", "Højeste bedømmelse"),
    ("year_desc", "Nyeste først"),
    ("year_asc", "Ældste først"),
    ("title", "Alfabetisk"),
];

#[derive(Default)]
pub struct Local<'a> {
    pub language: &'a str,
    pub genre: &'a str,
    pub runtime: Option<u32>,
    pub ids: &'a str,
}

pub struct Edit<'a> {
    pub local: Option<Local<'a>>,
    pub id: &'a str,
    pub name: &'a str,
    pub sort: &'a str,
    pub limit: u32,
    pub from: Option<i32>,
    pub to: Option<i32>,
    pub rating: Option<f64>,
}

fn update(current: &Catalog, edit: Edit<'_>) -> Result<String> {
    ensure!(
        !edit.name.trim().is_empty() && edit.name.chars().count() <= 100 && !edit.name.chars().any(char::is_control),
        "Vælg et navn på 1–100 tegn."
    );
    ensure!(SORTS.iter().any(|(s, _)| *s == edit.sort) && edit.limit <= 3000, "Vælg en gyldig rækkefølge og højst 3.000 titler.");
    ensure!(
        [edit.from, edit.to].into_iter().flatten().all(|n| (1800..=2200).contains(&n))
            && edit.from.zip(edit.to).is_none_or(|(a, b)| a <= b),
        "Kontrollér årstallene og deres rækkefølge."
    );
    ensure!(edit.rating.is_none_or(|n| (0.0..=10.0).contains(&n)), "Bedømmelsen skal være mellem 0 og 10.");
    let mut found = None;
    for (i, library) in current.settings.libraries.iter().enumerate() {
        for (j, row) in library.rows.iter().enumerate().filter(|(_, r)| r.id.trim() == edit.id) {
            ensure!(found.is_none() && editable(row), "Rækken er låst eller har et id, som bruges flere gange.");
            ensure!(
                row.filter.year.is_none_or(|y| edit.from.is_none_or(|v| v <= y) && edit.to.is_none_or(|v| v >= y)),
                "Intervallet udelukker rækkens faste år."
            );
            found = Some((i, j));
        }
    }
    let (i, j) = found.context("Rækken findes ikke længere.")?;
    // Patch the raw object to preserve fields from older catalog versions.
    let mut raw: Value = serde_json::from_str(&current.text)?;
    let row = &mut raw["libraries"][i]["rows"][j];
    let local = !current.settings.libraries[i].rows[j].studio_source.is_empty();
    ensure!(local == edit.local.is_some(), "Rækkens type er ændret.");
    if let Some(extra) = edit.local {
        ensure!(LOCAL_SORTS.iter().any(|(s, _)| *s == edit.sort), "Ugyldig rækkefølge.");
        ensure!(extra.runtime.is_none_or(|n| (1..=1440).contains(&n)), "Vælg mellem 1 og 1.440 minutter.");
        ensure!(
            extra.language.is_empty() || extra.language.len() == 2 && extra.language.bytes().all(|b| b.is_ascii_alphabetic()),
            "Angiv en sprogkode på to bogstaver."
        );
        ensure!(extra.genre.chars().count() <= 50 && !extra.genre.chars().any(char::is_control), "Ugyldig genre.");
        let ids: Vec<_> = extra.ids.split(|c: char| c == ',' || c.is_whitespace()).filter(|s| !s.is_empty()).collect();
        ensure!(
            ids.len() <= 200
                && ids.iter().all(|s| crate::model::Target::parse("movie", s)
                    .is_some_and(|t| t.id == *s && (s.starts_with("tt") || s.starts_with("tmdb:")))),
            "Brug op til 200 IMDb- eller TMDB-id’er."
        );
        row["studio_ids"] = json!(ids);
        row["match"]["runtime_max"] = json!(extra.runtime);
        let one = |v: &str| if v.is_empty() { json!([]) } else { json!([v]) };
        row["match"]["original_language_any"] = one(&extra.language.to_lowercase());
        row["match"]["genres_any"] = one(extra.genre);
    }
    row["name"] = json!(edit.name.trim());
    row["sort"] = json!(edit.sort);
    row["limit"] = json!(edit.limit);
    for (key, value) in [("year_min", json!(edit.from)), ("year_max", json!(edit.to)), ("rating_min", json!(edit.rating))] {
        if value.is_null() {
            if let Some(rule) = row["match"].as_object_mut() {
                rule.remove(key);
            }
        } else {
            row["match"][key] = value;
        }
    }
    Ok(serde_json::to_string_pretty(&raw)? + "\n")
}

pub fn save(app: &App, profile: Profile, revision: &str, edit: Option<Edit<'_>>) -> Result<()> {
    change(app, profile, revision, |current| match edit {
        Some(edit) => update(current, edit),
        None => Ok(app
            .db
            .setting::<(String, String)>(&previous(profile))?
            .filter(|(after, _)| after == revision)
            .context("Ingen tidligere version at gendanne.")?
            .1),
    })
}

pub fn subset(app: &App, profile: Profile, revision: &str, id: &str, name: Option<&str>) -> Result<String> {
    let new_id = format!("local-{}", uuid::Uuid::new_v4().simple());
    change(app, profile, revision, |current| {
        let mut matches = current
            .settings
            .libraries
            .iter()
            .enumerate()
            .flat_map(|(i, l)| l.rows.iter().enumerate().map(move |(j, r)| (i, j, r)))
            .filter(|(_, _, r)| r.id.trim() == id);
        let (i, j, row) = matches.next().context("Rækken findes ikke længere.")?;
        ensure!(matches.next().is_none() && editable(row), "Vælg én entydig fast række.");
        let mut raw: Value = serde_json::from_str(&current.text)?;
        let rows = raw["libraries"][i]["rows"].as_array_mut().context("Ingen rækker.")?;
        if let Some(name) = name {
            ensure!(row.studio_source.is_empty(), "Vælg en fast kilderække.");
            ensure!(
                !name.trim().is_empty() && name.chars().count() <= 100 && !name.chars().any(char::is_control),
                "Vælg et navn på 1–100 tegn."
            );
            ensure!(
                !current.settings.libraries[i].rows.iter().any(|r| r.name.trim().to_lowercase() == name.trim().to_lowercase()),
                "Navnet er allerede i brug i biblioteket."
            );
            rows.insert(
                j + 1,
                json!({"name":name.trim(),"id":new_id,"studio_source":id,"limit":100,"wide":row.wide,"home_months":row.home_months}),
            );
        } else {
            ensure!(id.starts_with("local-") && !row.studio_source.is_empty(), "Kun egne udvalg kan fjernes.");
            rows.remove(j);
        }
        Ok(serde_json::to_string_pretty(&raw)? + "\n")
    })?;
    Ok(if name.is_some() { new_id } else { String::new() })
}

fn change(app: &App, profile: Profile, revision: &str, mutate: impl FnOnce(&Catalog) -> Result<String>) -> Result<()> {
    let _saving = app.saving.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let _busy = Busy::new(app)?;
    let current = load(app, profile)?;
    ensure!(current.revision == revision, "Kataloget er ændret imens. Kontrollér den nye version.");
    let key = previous(profile);
    let next = mutate(&current)?;
    serde_json::from_str::<Settings>(&next).map_err(|_| anyhow::anyhow!("Ændringen gav et ugyldigt katalog."))?;
    if next == current.text {
        return Ok(());
    }
    let path = settings::path(app, profile);
    let after = hash(next.as_bytes());
    let prior = app.db.setting::<(String, String)>(&key)?;
    app.db.set_setting(&key, &(after, current.text))?;
    if let Err(error) = replace(&path, &next, revision) {
        // Keep the existing undo usable when the filesystem rejects the edit.
        if let Some(prior) = prior {
            app.db.set_setting(&key, &prior)?;
        } else {
            app.db.with(|c| c.execute("DELETE FROM settings WHERE key=?1", [&key]))?;
        }
        return Err(error);
    }
    Ok(())
}

fn replace(path: &Path, next: &str, revision: &str) -> Result<()> {
    let temp = path.with_extension(format!("{}.new", uuid::Uuid::new_v4()));
    let mut file = fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&temp).context("Kataloget kan ikke skrives.")?;
    let mut write = || -> Result<()> {
        file.write_all(next.as_bytes())?;
        file.sync_all()?;
        ensure!(hash(&fs::read(path)?) == revision, "Kataloget er ændret imens.");
        fs::rename(&temp, path)?;
        Ok(())
    };
    let result = write();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn edit() -> Edit<'static> {
        Edit { local: None, id: "A", name: "Nye titler", sort: "year_desc", from: Some(1999), to: Some(2025), rating: Some(7.5), limit: 23 }
    }
    #[test]
    fn only_the_intended_fields_change_and_the_previous_file_is_recoverable() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let p = Profile::Kids;
        let path = settings::path(&app, p);
        let text = r#"{"custom":9,"libraries":[{"id":"age","name":"Ung","type":"movie","teen":true,"rows":[
            {"id":"A","name":"Film","match":{"max_age":15},"unknown":"kept"},
            {"id":"B","name":"Skjult","enabled":false}]}]}"#;
        fs::write(&path, text).unwrap();
        let before = load(&app, p).unwrap().revision;
        for bad in [
            Edit { from: Some(2026), ..edit() },
            Edit { rating: Some(f64::NAN), ..edit() },
            Edit { id: "B", ..edit() },
            Edit { sort: "wrong", ..edit() },
        ] {
            assert!(save(&app, p, &before, Some(bad)).is_err());
        }
        let busy = Busy::new(&app).unwrap();
        assert!(save(&app, p, &before, Some(edit())).is_err());
        drop(busy);
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        save(&app, p, &before, Some(edit())).unwrap();
        let after = load(&app, p).unwrap();
        let lib = &after.settings.libraries[0];
        let row = &lib.rows[0];
        assert!(lib.teen && !lib.rows[1].enabled && after.undo);
        assert_eq!((row.name.as_str(), row.limit, row.filter.max_age, row.filter.rating_min), ("Nye titler", 23, Some(15), Some(7.5)));
        let extra: Value = serde_json::from_str(&after.text).unwrap();
        assert_eq!(extra["custom"], 9);
        assert_eq!(extra["libraries"][0]["rows"][0]["unknown"], "kept");
        assert!(save(&app, p, &before, Some(edit())).is_err());
        save(&app, p, &after.revision, None).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }

    #[test]
    fn only_a_generated_subset_can_be_removed_and_undo_restores_it() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::test(dir.path(), |_, _| {});
        let p = Profile::Main;
        let path = settings::path(&app, p);
        let text = r#"{"libraries":[{"id":"s","type":"series","name":"Serier","rows":[{"id":"A","name":"Kilde","match":{"max_age":12},"home_months":[12]}]}]}"#;
        fs::write(&path, text).unwrap();
        let revision = || load(&app, p).unwrap().revision;
        let before = revision();
        assert!(subset(&app, p, &before, "A", None).is_err());
        let id = subset(&app, p, &before, "A", Some("Mit valg")).unwrap();
        assert!(subset(&app, p, &before, "A", Some("Forældet")).is_err());
        assert!(subset(&app, p, &revision(), &id, Some("Kæde")).is_err());
        assert!(
            save(
                &app,
                p,
                &revision(),
                Some(Edit { id: &id, local: Some(Local { ids: "https://example.test", ..Default::default() }), ..edit() })
            )
            .is_err()
        );
        let after = load(&app, p).unwrap();
        let rows = &after.settings.libraries[0].rows;
        assert_eq!(rows[0].filter.max_age, Some(12));
        assert_eq!(rows[1].home_months, [12]);
        assert_eq!(rows[1].studio_source, "A");
        subset(&app, p, &revision(), &id, None).unwrap();
        assert_eq!(load(&app, p).unwrap().settings.libraries[0].rows.len(), 1);
        save(&app, p, &revision(), None).unwrap();
        assert_eq!(revision(), after.revision);
    }
}
