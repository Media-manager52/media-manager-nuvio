//! Owner uploads share the lifetime of the database. A URL only resolves
//! inside the authenticated profile that owns the picture.
use super::*;
use anyhow::{Context, Result, ensure};
use image::{ImageFormat, ImageReader, Limits};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::io::Cursor;

pub const MAX: usize = 2 * 1024 * 1024;
pub const REQUEST_MAX: usize = MAX + 16 * 1024; // Multipart headers and form fields.
pub const SLOTS: [(&str, &str); 3] = [("cover", "Omslag"), ("hero", "Baggrund"), ("logo", "Logo")];
pub type Saved = HashMap<(String, String), String>;

fn group(profile: Profile) -> &'static str {
    match profile {
        Profile::Main => "main",
        Profile::Kids => "kids",
        Profile::Teen => "teen",
    }
}

pub fn saved(app: &App, profile: Profile) -> Result<Saved> {
    app.db.with(|c| {
        c.prepare("SELECT tile,slot,digest FROM collection_images WHERE profile=?1")?
            .query_map([group(profile)], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?
            .collect()
    })
}

pub fn apply(app: &App, viewer: &Viewer, groups: &mut Value) {
    let Ok(all) = saved(app, viewer.person.profile) else { return };
    if all.is_empty() {
        return;
    }
    for tile in editor::folders(groups) {
        let Some(id) = tile["id"].as_str().map(String::from) else { continue };
        for (slot, field) in [("cover", "coverImageUrl"), ("hero", "heroBackdropUrl"), ("logo", "titleLogoUrl")] {
            if let Some(hash) = all.get(&(id.clone(), slot.into())) {
                tile[field] = json!(format!("{}/tile/{hash}", viewer.base_url));
                if slot == "cover" {
                    tile["hideTitle"] = json!(true);
                    if let Some(fields) = tile.as_object_mut() {
                        fields.remove("coverEmoji");
                    }
                }
            }
        }
    }
}

pub fn answer(app: &App, profile: Profile, hash: &str) -> Response {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let result = app.db.with(|c| {
        c.query_row(
            "SELECT mime,picture FROM collection_images WHERE profile=?1 AND digest=?2 LIMIT 1",
            params![group(profile), hash],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)),
        )
        .optional()
    });
    let Ok(Some((mime, bytes))) = result else { return StatusCode::NOT_FOUND.into_response() };
    let kind = match mime.as_str() {
        "image/png" => "image/png",
        "image/jpeg" => "image/jpeg",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "private, max-age=3600"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], bytes)
        .into_response()
}

fn decode(bytes: &[u8]) -> Result<(&'static str, Vec<u8>)> {
    ensure!(bytes.len() <= MAX, "Billedet er for stort.");
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let (format, mime) = match reader.format() {
        Some(ImageFormat::Png) => (ImageFormat::Png, "image/png"),
        Some(ImageFormat::Jpeg) => (ImageFormat::Jpeg, "image/jpeg"),
        _ => anyhow::bail!("Vælg en PNG- eller JPEG-fil."),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(2560);
    limits.max_image_height = Some(2560);
    limits.max_alloc = Some(64 << 20);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|_| anyhow::anyhow!("Billedet kunne ikke læses. Maks. 2560 × 2560 pixel."))?;
    let mut clean = Cursor::new(Vec::new());
    match format {
        ImageFormat::Jpeg => decoded.to_rgb8().write_to(&mut clean, format)?,
        _ => decoded.to_rgba8().write_to(&mut clean, format)?,
    }
    ensure!(clean.get_ref().len() <= MAX, "Billedet fylder over 2 MiB efter behandling.");
    Ok((mime, clean.into_inner()))
}

pub fn change(app: &App, profile: Profile, tile: &str, slot: &str, previous: &str, file: Option<&[u8]>) -> Result<()> {
    ensure!(SLOTS.iter().any(|(s, _)| *s == slot), "Vælg et billedfelt.");
    let _guard = app.saving.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    ensure!(editor::options(app, profile)?.iter().any(|(id, ..)| id == tile), "Feltet findes ikke på profilen.");
    let key = (tile.to_string(), slot.to_string());
    ensure!(saved(app, profile)?.get(&key).map_or("", String::as_str) == previous, "Billedet er ændret imens. Åbn siden igen.");
    if let Some(raw) = file {
        let (mime, bytes) = decode(raw)?;
        let hash = hex::encode(Sha256::digest(&bytes));
        app.db.with(|c| {
            c.execute(
                "INSERT OR REPLACE INTO collection_images VALUES(?1,?2,?3,?4,?5,?6)",
                params![group(profile), tile, slot, hash, mime, bytes],
            )
        })?;
    } else {
        ensure!(!previous.is_empty(), "Intet billede at fjerne.");
        app.db
            .with(|c| {
                c.execute(
                    "DELETE FROM collection_images WHERE profile=?1 AND tile=?2 AND slot=?3 AND digest=?4",
                    params![group(profile), tile, slot, previous],
                )
            })
            .context("Billedet kunne ikke fjernes.")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_valid_profile_and_current_revision_can_change_an_upload() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let p = Profile::Main;
        std::fs::write(
            settings::path(&app, p),
            r#"{"libraries":[{"id":"movies","type":"movie","name":"Film","rows":[{"id":"a","name":"A"}]}]}"#,
        )
        .unwrap();
        let raw = include_bytes!("../../../assets/logo.png");
        let save = |tile: &str, previous: &str, file: Option<&[u8]>| change(&app, p, tile, "logo", previous, file);
        assert!(save("../bad", "", Some(raw)).is_err());
        assert!(save("mm-movies", "", Some(b"not an image")).is_err());
        save("mm-movies", "", Some(raw)).unwrap();
        let hash = saved(&app, p).unwrap().into_values().next().unwrap();
        assert_eq!(answer(&app, p, &hash).status(), 200);
        assert_eq!(answer(&app, Profile::Teen, &hash).status(), 404);
        assert!(save("mm-movies", "", Some(raw)).is_err());
        assert!(save("mm-movies", "stale", None).is_err());
        save("mm-movies", &hash, None).unwrap();
        assert_eq!(answer(&app, p, &hash).status(), 404);
    }
    #[test]
    fn decoded_images_have_bounds_and_no_trailing_metadata() {
        let mut bytes = Cursor::new(Vec::new());
        image::RgbImage::new(1, 1).write_to(&mut bytes, ImageFormat::Jpeg).unwrap();
        let mut raw = bytes.into_inner();
        raw.extend_from_slice(b"private-metadata");
        let (kind, clean) = decode(&raw).unwrap();
        assert_eq!(kind, "image/jpeg");
        assert!(!clean.ends_with(b"private-metadata"));
        let mut large = Cursor::new(Vec::new());
        image::RgbaImage::new(2561, 1).write_to(&mut large, ImageFormat::Png).unwrap();
        assert!(decode(large.get_ref()).is_err());
        assert!(decode(&vec![0; MAX + 1]).is_err());
    }
}
