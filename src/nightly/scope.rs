//! Which fixed rows the owner wants prepared. This does not affect personal
//! suggestions, measurements during playback, search warming or any quota.
use super::plan;
use crate::{
    app::App,
    catalog::{
        data::{self, plan::Filled},
        serve::front::Front,
        settings::{self, Settings},
    },
    model::Profile,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Home,
    Selected,
    Catalog,
    Personal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    pub mode: Mode,
    pub depth: usize,
    pub selected: BTreeSet<String>,
}

impl Default for Scope {
    fn default() -> Self {
        Self { mode: Mode::Home, depth: plan::PREPARED, selected: BTreeSet::new() }
    }
}

fn key(p: Profile) -> &'static str {
    if p.children() { "nightly:scope:family" } else { "nightly:scope:main" }
}

#[derive(Serialize)]
pub struct OptionRow {
    pub id: String,
    pub name: String,
    pub teen: bool,
    pub months: Vec<u32>,
}

pub struct Editor {
    pub scope: Scope,
    pub rows: Vec<OptionRow>,
    pub revision: String,
}

impl Editor {
    pub fn load(app: &App, p: Profile) -> Result<Self> {
        let scope = Scope::load(app, p)?;
        let view = data::view(app, p);
        let rows: Vec<_> = view
            .plan
            .rows
            .iter()
            .filter(|r| r.filled == Filled::Nightly)
            .map(|r| OptionRow {
                id: r.id.clone(), name: format!("{} · {}", r.shelf, r.name), teen: r.teen, months: r.home_months.clone()
            })
            .collect();
        let revision = hex::encode(Sha256::digest(serde_json::to_vec(&(p, &scope, &rows))?));
        Ok(Self { scope, rows, revision })
    }

    pub fn save(app: &App, p: Profile, revision: &str, mode: Mode, depth: usize, indices: &[usize]) -> Result<()> {
        let _guard = app.saving.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let editor = Self::load(app, p)?;
        ensure!(revision == editor.revision, "Rækker eller indstillinger har ændret sig. Åbn siden igen.");
        ensure!((1..=100).contains(&depth), "Vælg 1 til 100 titler pr. række.");
        let selected: BTreeSet<_> = indices.iter().filter_map(|&i| editor.rows.get(i)).map(|r| r.id.clone()).collect();
        ensure!(selected.len() == indices.len(), "Ukendt eller gentaget række.");
        ensure!(mode != Mode::Selected || !selected.is_empty(), "Vælg mindst én række.");
        app.db.set_setting(key(p), &Scope { mode, depth, selected })
    }
}

impl Scope {
    fn load(app: &App, p: Profile) -> Result<Self> {
        let value: Self = app.db.setting(key(p))?.unwrap_or_default();
        ensure!((1..=100).contains(&value.depth), "Ugyldigt antal titler pr. række.");
        Ok(value)
    }

    pub(super) fn configure(app: &App, p: Profile, settings: &mut Settings) -> Result<usize> {
        let scope = Self::load(app, p)?;
        let mut home = BTreeSet::new();
        if scope.mode == Mode::Home {
            let profiles: &[_] = if p.children() { &[Profile::Kids, Profile::Teen] } else { &[Profile::Main] };
            for &profile in profiles {
                for id in Front::load(app, profile)?.order {
                    home.extend(settings::made_of(&id).iter().map(|s| s.to_string()));
                    home.insert(id);
                }
            }
        }
        for library in &mut settings.libraries {
            for row in &mut library.rows {
                let id = row.id.trim();
                row.home = !id.is_empty()
                    && row.playback.is_empty()
                    && match scope.mode {
                        Mode::Home => home.contains(id),
                        Mode::Selected => scope.selected.contains(id),
                        Mode::Catalog => true,
                        Mode::Personal => false,
                    };
            }
        }
        Ok(scope.depth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::data::{Item, Snapshot};
    #[test]
    fn selected_rows_respect_month_depth_and_profile_even_after_a_stale_post() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let p = Profile::Kids;
        let path = settings::path(&app, p);
        std::fs::write(&path,r#"{"libraries":[{"id":"s","name":"Børn","type":"movie","rows":[{"id":"a","home":true},{"id":"b","home_months":[12]}]},{"id":"u","name":"Unge","type":"movie","teen":true,"rows":[{"id":"c"}]}]}"#).unwrap();
        let editor = Editor::load(&app, p).unwrap();
        for (depth, idx) in [(0, vec![0]), (101, vec![0]), (10, vec![]), (10, vec![3])] {
            assert!(Editor::save(&app, p, &editor.revision, Mode::Selected, depth, &idx).is_err());
        }
        Editor::save(&app, p, &editor.revision, Mode::Selected, 9, &[1, 2]).unwrap();
        assert!(Editor::save(&app, p, &editor.revision, Mode::Catalog, 10, &[]).is_err());
        assert_eq!(Scope::load(&app, Profile::Main).unwrap(), Scope::default());
        let mut rows = settings::load(&path).unwrap();
        let depth = Scope::configure(&app, p, &mut rows).unwrap();
        let mut snapshot = Snapshot::default();
        for (i, key) in ["a", "b", "c"].iter().enumerate() {
            snapshot.catalogs.insert(key.to_string(), (0..30).map(|n| Item { id: format!("tt{i}{n}"), ..Default::default() }).collect());
        }
        let jobs =
            |month| plan::parts(depth).into_iter().flat_map(|part| plan::front_page(&rows, &snapshot, p, month, &part)).collect::<Vec<_>>();
        let summer = jobs(6);
        assert_eq!(summer.len(), 9);
        assert!(summer.iter().all(|j| !j.danish() && j.target.id.starts_with("tt2")));
        assert_eq!(jobs(12).iter().filter(|j| j.danish()).count(), 9);
        let editor = Editor::load(&app, p).unwrap();
        Editor::save(&app, p, &editor.revision, Mode::Personal, 1, &[]).unwrap();
        Scope::configure(&app, p, &mut rows).unwrap();
        assert!(plan::front_page(&rows, &snapshot, p, 12, &plan::parts(1)[0]).is_empty());
    }
}
