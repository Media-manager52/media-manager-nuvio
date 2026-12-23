//! The drawn tiles, the built catalogs and their settings. What the new
//! program already has is never replaced: it may be newer.
use std::{fs, io::ErrorKind, path::Path};

use anyhow::{Context, Result};

const FILES: [(&str, &str); 5] = [
    ("catalogs.json", "Kataloget for voksne: indstillinger"),
    ("catalogs-kids.json", "Kataloget for Børn: indstillinger"),
    ("catalog-snapshot.json", "Kataloget for voksne: titler"),
    ("catalog-snapshot-kids.json", "Kataloget for Børn: titler"),
    ("availability.json", "Datoer for nye film"),
];

/// Copies from the export to the data folder; gives lines for the summary.
pub fn put(from: &Path, to: &Path) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    // Each folder has its own art.json, so they are moved each by itself.
    for (folder, name) in [("art", "voksne"), ("art/kids", "Børn")] {
        lines.push(match pictures(&from.join(folder), &to.join(folder))? {
            Pictures::Moved(count) => format!("Billeder til fliserne ({name}): {count}"),
            Pictures::Kept => format!("Billeder til fliserne ({name}): var her i forvejen og er ikke ændret"),
            Pictures::Missing => format!("Billeder til fliserne ({name}): mangler. Fliserne er uden billeder, til de er tegnet."),
        });
    }
    for (file, name) in FILES {
        let (old, new) = (from.join(file), to.join(file));
        let what = if !old.is_file() {
            "ikke med i eksporten"
        } else if !new.exists() {
            copy(&old, &new)?;
            "flyttet"
        } else if fs::read(&old)? == fs::read(&new)? {
            "flyttet i forvejen"
        } else {
            "findes her med andet indhold og er ikke ændret. Slet den her, og kør igen, hvis den gamle skal bruges"
        };
        lines.push(format!("{name} ({file}): {what}"));
    }
    Ok(lines)
}

enum Pictures {
    Moved(usize),
    Kept,
    Missing,
}

fn pictures(from: &Path, to: &Path) -> Result<Pictures> {
    let entries = match fs::read_dir(from) {
        Ok(entries) => entries.collect::<std::io::Result<Vec<_>>>()?,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Pictures::Missing),
        Err(e) => return Err(e.into()),
    };
    let is_picture = |p: &Path| p.extension().is_some_and(|e| e == "jpg" || e == "png");
    let pictures: Vec<_> = entries.into_iter().map(|e| e.path()).filter(|p| p.is_file() && is_picture(p)).collect();
    if pictures.is_empty() {
        return Ok(Pictures::Missing);
    }
    if to.join("art.json").exists() {
        return Ok(Pictures::Kept);
    }
    fs::create_dir_all(to)?;
    for picture in &pictures {
        copy(picture, &to.join(picture.file_name().context("picture name")?))?;
    }
    // Last, because it says that the folder is complete.
    if from.join("art.json").is_file() {
        copy(&from.join("art.json"), &to.join("art.json"))?;
    }
    Ok(Pictures::Moved(pictures.len()))
}

/// A half copy never gets the real name.
fn copy(from: &Path, to: &Path) -> Result<()> {
    let part = to.with_extension("part");
    fs::copy(from, &part).and_then(|_| fs::rename(&part, to)).with_context(|| format!("copy {}", to.display()))
}
