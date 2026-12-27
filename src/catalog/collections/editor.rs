//! Per-profile pictures, applied only to the folders already visible to the
//! viewer. No configuration change can add a source or change an addon id.
use super::*;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Default, Serialize, Deserialize, PartialEq, Debug, Clone)]
pub struct Pictures {
    pub cover: String,
    pub logo: String,
    pub hero: String,
}

type Overrides = BTreeMap<String, Pictures>;
fn key(profile: Profile) -> &'static str {
    match profile {
        Profile::Main => "tiles:main",
        Profile::Kids => "tiles:kids",
        Profile::Teen => "tiles:teen",
    }
}

fn valid(text: &str) -> bool {
    text.is_empty()
        || (text.len() <= 1000
            && !text.contains(['\n', '\r', '\t', '\\'])
            && url::Url::parse(text).is_ok_and(|url| {
                url.scheme() == "https"
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
            }))
}

impl Pictures {
    fn valid(&self) -> bool {
        valid(&self.cover) && valid(&self.logo) && valid(&self.hero)
    }
    pub fn revision(&self) -> String {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(format!("{}\0{}\0{}", self.cover, self.logo, self.hero)))
    }
}

pub(super) fn folders(rows: &mut Value) -> impl Iterator<Item = &mut Value> {
    rows.as_array_mut().into_iter().flatten().flat_map(|group| group["folders"].as_array_mut().into_iter().flatten())
}

/// Use the configured rows, including those waiting for their first build.
/// No lookups or sports refreshes when the owner opens the editor.
pub fn options(app: &App, profile: Profile) -> Result<Vec<(String, String, Pictures)>> {
    let settings = settings::load(&settings::path(app, profile)).map_err(|_| anyhow::anyhow!("Kataloget kunne ikke læses."))?;
    let live = Live { tmdb: !app.config.keys.tmdb.is_empty(), ..Default::default() };
    let mut groups = build(&settings, &Snapshot::default(), profile, "", &Art::read(app, profile), &live);
    let mut saved = app.db.setting::<Overrides>(key(profile))?.unwrap_or_default();
    Ok(folders(&mut groups)
        .filter_map(|tile| {
            let id = tile["id"].as_str()?;
            Some((id.into(), tile["title"].as_str()?.into(), saved.remove(id).unwrap_or_default()))
        })
        .collect())
}

pub fn save(app: &App, profile: Profile, id: &str, revision: &str, pictures: Pictures) -> Result<()> {
    ensure!(pictures.valid(), "Brug direkte HTTPS-adresser uden login, parametre eller fragment.");
    let _guard = app.saving.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (_, _, current) = options(app, profile)?.into_iter().find(|(tile, ..)| tile == id).context("Feltet findes ikke på profilen.")?;
    ensure!(revision == current.revision(), "Billederne blev ændret imens. Kontrollér de nye adresser.");
    let mut saved = app.db.setting::<Overrides>(key(profile))?.unwrap_or_default();
    if pictures == Pictures::default() {
        saved.remove(id);
    } else {
        saved.insert(id.into(), pictures);
    }
    app.db.set_setting(key(profile), &saved)
}

pub(super) fn apply(app: &App, profile: Profile, groups: &mut Value) {
    let Ok(Some(saved)) = app.db.setting::<Overrides>(key(profile)) else { return };
    for tile in folders(groups) {
        let Some(p) = tile["id"].as_str().and_then(|id| saved.get(id)).filter(|p| p.valid()) else { continue };
        if !p.cover.is_empty() {
            tile["coverImageUrl"] = json!(p.cover);
            tile["hideTitle"] = json!(true);
            if let Some(fields) = tile.as_object_mut() {
                fields.remove("coverEmoji");
            }
        }
        if !p.hero.is_empty() {
            tile["heroBackdropUrl"] = json!(p.hero);
        }
        if !p.logo.is_empty() {
            tile["titleLogoUrl"] = json!(p.logo);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pictures_are_local_to_a_profile_and_never_change_sources() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::test(dir.path(), |_, _| {});
        let p = Profile::Kids;
        std::fs::write(
            settings::path(&app, p),
            r#"{"libraries":[
          {"id":"kids","name":"Børn","type":"movie","rows":[{"id":"a","name":"A"}]},
          {"id":"teen","name":"Unge","type":"movie","teen":true,"rows":[{"id":"b","name":"B"}]}]}"#,
        )
        .unwrap();
        let default = Pictures::default().revision();
        let pic = Pictures { cover: "https://pictures.test/a.jpg".into(), ..Default::default() };
        assert!(save(&app, p, "mm-teen", &default, pic.clone()).is_err());
        save(&app, p, "mm-kids", &default, pic.clone()).unwrap();
        assert!(save(&app, p, "mm-kids", &default, Pictures::default()).is_err());
        let mut group = json!([{"folders":[{"id":"mm-kids","coverEmoji":"a","sources":[1]}]}]);
        apply(&app, Profile::Teen, &mut group);
        assert!(group[0]["folders"][0]["coverImageUrl"].is_null());
        apply(&app, p, &mut group);
        let tile = &group[0]["folders"][0];
        assert_eq!(tile["sources"], json!([1]));
        assert_eq!(tile["coverImageUrl"], pic.cover);
        assert!(tile["coverEmoji"].is_null());
        save(&app, p, "mm-kids", &pic.revision(), Pictures::default()).unwrap();
        assert_eq!(options(&app, p).unwrap()[0].2, Pictures::default());
        for url in ["http://pictures.test/a", "https://user:pass@pictures.test/", "https://pictures.test/?token=hidden", "file:///tmp/x"] {
            assert!(!valid(url));
        }
    }
}
