//! An optional order for each profile, applied only after the manifest has
//! removed inaccessible rows. It never grants access or edits catalog files.
use super::*;
use anyhow::{Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn key(profile: Profile) -> &'static str {
    match profile {
        Profile::Main => "front:main",
        Profile::Teen => "front:teen",
        Profile::Kids => "front:kids",
    }
}

pub struct Front {
    pub names: BTreeMap<String, String>,
    pub order: Vec<String>,
    pub revision: String,
}

impl Front {
    pub fn load(app: &App, profile: Profile) -> Result<Self> {
        let view = data::view(app, profile);
        let plan = &view.plan;
        let mut names = BTreeMap::new();
        let mut defaults = Vec::new();
        for row in &plan.rows {
            if row.teen && profile == Profile::Kids {
                continue;
            }
            names.insert(row.id.clone(), format!("{} · {}", row.shelf, row.name));
            if (1..=12).any(|m| row.on_home(m)) {
                defaults.push(row.id.clone());
            }
        }
        for (id, name) in [
            (NEW_EPISODES, "Nye afsnit"),
            (COMING_EPISODES, "Kommende afsnit"),
            (FOR_YOU, "Anbefalet til dig"),
            (READY_FILMS, "Klar med det samme · Film"),
            (READY_SERIES, "Klar med det samme · Serier"),
        ] {
            names.insert(id.into(), name.into());
            defaults.push(id.into());
        }
        for (id, name) in [(TOP, "Top 10 lige nu"), (DANISH, "Nye danske film og serier")] {
            if plan.front_page.iter().any(|v| v == id) {
                names.insert(id.into(), name.into());
            }
        }
        let saved = app.db.setting::<Vec<String>>(key(profile))?.unwrap_or_default();
        let revision = hex::encode(Sha256::digest(serde_json::to_vec(&(profile, &names, &saved, &plan.front_page, &defaults))?));
        let mut order = if !saved.is_empty() {
            saved
        } else if !plan.front_page.is_empty() {
            plan.front_page.clone()
        } else {
            defaults
        };
        order.retain(|id| names.contains_key(id));
        Ok(Self { names, order, revision })
    }
}

pub fn edit(app: &App, profile: Profile, revision: &str, id: &str, action: &str) -> Result<()> {
    let _guard = app.saving.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut front = Front::load(app, profile)?;
    ensure!(revision == front.revision, "Forsiden er ændret. Prøv igen med den nye rækkefølge.");
    let order = &mut front.order;
    let pos = order.iter().position(|v| v == id);
    match (action, pos) {
        ("reset", _) => order.clear(),
        ("add", None) if front.names.contains_key(id) => order.push(id.into()),
        ("remove", Some(i)) if order.len() > 1 => {
            order.remove(i);
        }
        ("up", Some(i)) if i > 0 => order.swap(i, i - 1),
        ("down", Some(i)) if i + 1 < order.len() => order.swap(i, i + 1),
        _ => bail!("Rækken kan ikke ændres sådan."),
    }
    app.db.set_setting(key(profile), order)
}

pub(super) fn apply(app: &App, profile: Profile, view: &View, month: u32, rows: &mut [Value]) {
    let Ok(Some(order)) = app.db.setting::<Vec<String>>(key(profile)) else { return };
    if order.is_empty() {
        return;
    }
    let rank = |row: &Value| {
        let id = row["id"].as_str()?;
        if id == WATCHLIST {
            return Some(0);
        }
        if !row["showInHome"].is_boolean() || view.plan.row(id).is_some_and(|r| !r.in_season(month)) {
            return None;
        }
        order.iter().position(|s| s == id).map(|i| i + 1)
    };
    for row in rows.iter_mut().filter(|r| r["showInHome"].is_boolean()) {
        row["showInHome"] = Value::Bool(rank(row).is_some());
    }
    rows.sort_by_key(|r| rank(r).unwrap_or(usize::MAX));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_listed_rows_can_move_and_stale_tabs_do_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::test(dir.path(), |_, _| {});
        let p = Profile::Kids;
        let path = crate::catalog::settings::path(&app, p);
        let raw = r#"{"libraries":[
            {"id":"films","type":"movie","name":"Film","rows":[{"id":"winter","name":"Jul","home":true,"home_months":[12]}]},
            {"id":"teens","type":"movie","teen":true,"name":"Unge","rows":[{"id":"older","name":"Ældre"}]}]}"#;
        std::fs::write(&path, raw).unwrap();
        let current = || Front::load(&app, p).unwrap().revision;
        let before = current();
        assert!(edit(&app, p, &before, "older", "add").is_err());
        assert!(edit(&app, p, &before, "sports", "add").is_err());
        edit(&app, p, &before, NEW_EPISODES, "up").unwrap();
        assert!(edit(&app, p, &before, "winter", "remove").is_err());
        let view = data::view(&app, p);
        let original = vec![json!({"id":"winter","showInHome":true}), json!({"id":NEW_EPISODES,"showInHome":true})];
        let mut rows = original.clone();
        apply(&app, Profile::Teen, &view, 12, &mut rows);
        assert_eq!(rows, original);
        apply(&app, p, &view, 12, &mut rows);
        assert_eq!(rows[0]["id"], NEW_EPISODES);
        apply(&app, p, &view, 6, &mut rows);
        assert_eq!(rows[1]["showInHome"], false);
        edit(&app, p, &current(), "winter", "remove").unwrap();
        apply(&app, p, &view, 12, &mut rows);
        assert_eq!(rows[1]["showInHome"], false);
        edit(&app, p, &current(), "winter", "add").unwrap();
        apply(&app, p, &view, 12, &mut rows);
        assert_eq!(rows[1]["showInHome"], true);
        edit(&app, p, &current(), "", "reset").unwrap();
        assert_eq!(before, current());
        assert_eq!(std::fs::read_to_string(path).unwrap(), raw);
    }
}
