//! Where an old library file belongs. Pure.
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

use super::media;
use crate::model::Kind;

/// One current file, as `tools/export-old.sh` writes it.
#[derive(Deserialize)]
pub struct Old {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub year: Option<i64>,
    pub title_id: Option<String>,
    /// `default`, `season:01` or `season:01:episode:02`.
    pub variant: String,
    /// The name the old program gave the file from its exact episode.
    pub published: String,
    pub path: String,
    /// The upload the file came from.
    pub upload: Option<String>,
    pub size: Option<i64>,
    pub media: Option<media::Old>,
}

#[derive(Debug, PartialEq)]
pub struct File {
    pub title_id: String,
    pub season: u16,
    pub first: u16,
    /// 0 for a file with one episode.
    pub last: u16,
    pub name: String,
    pub path: String,
}

static PUBLISHED: LazyLock<Regex> = LazyLock::new(|| {
    // The year before it: a title can hold an episode number itself.
    Regex::new(r" \([0-9]{4}\) - S([0-9]{2,3})E([0-9]{2,4})(?:-E([0-9]{2,4}))?(?: - |\.| \[)").expect("pattern")
});
static VARIANT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^season:([0-9]{2,3})(?::episode:([0-9]{2,4}))?$").expect("pattern"));
static SEASON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|[^a-z0-9])(S([0-9]{1,4}))(?:$|[^a-z0-9])").expect("pattern"));
static MORE_SEASONS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[. _]*(?:-|to|\+|&)?[. _]*S?[0-9]{1,2}(?:$|[^a-z0-9])").expect("pattern"));
static EPISODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[^a-z0-9])S([0-9]{1,4})E([0-9]{1,4})(?:$|[^0-9])").expect("pattern"));

/// `Err` says in Danish why the file cannot be moved.
pub fn file(old: &Old) -> Result<File, &'static str> {
    let title_id = old.title_id.clone().filter(|id| !id.is_empty()).ok_or("filer i biblioteket uden IMDb- eller TMDB-nummer")?;
    let path = path(&old.path).ok_or("filer i biblioteket med en ugyldig placering")?;
    let published = base(&old.published);
    let upload = old.upload.as_deref().filter(|name| !name.trim().is_empty());
    let (season, first, last) = match old.kind {
        Kind::Movie => (0, 0, 0),
        Kind::Series => episodes(&old.variant, published).ok_or("afsnit i biblioteket uden et kendt afsnitsnummer")?,
    };
    // The upload's own name says what the file does not: NORDiC, Dolby Vision,
    // the source and the group.
    let one_file = old.kind == Kind::Movie || old.variant.contains(":episode:");
    let name = match one_file {
        // Also when it counts by air date or another season number.
        true => upload.map(str::to_string),
        false => upload.and_then(|name| episode_name(name, season, first, last)).or_else(|| {
            let own = stem(base(&old.path));
            names_episode(own, season, first).then(|| own.to_string())
        }),
    };
    Ok(File { title_id, season, first, last, name: name.unwrap_or_else(|| stem(published).to_string()), path })
}

/// Below the mount and starting with `/`; none when it could leave it.
pub fn path(old: &str) -> Option<String> {
    let path = old.trim_start_matches('/');
    let safe = !path.is_empty() && path.split('/').all(|part| !matches!(part, "" | "." | "..")) && !path.contains(char::is_control);
    safe.then(|| format!("/{path}"))
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn episodes(variant: &str, published: &str) -> Option<(u16, u16, u16)> {
    let number = |c: &regex::Captures, i: usize| c.get(i).and_then(|m| m.as_str().parse::<u16>().ok());
    let wanted = VARIANT.captures(variant)?;
    let (season, one) = (number(&wanted, 1)?, number(&wanted, 2));
    let named = PUBLISHED.captures(published).and_then(|c| {
        let (named_season, first) = (number(&c, 1)?, number(&c, 2)?);
        let last = number(&c, 3).unwrap_or(first);
        let fits = named_season == season && first > 0 && first <= last && one.is_none_or(|e| (first..=last).contains(&e));
        fits.then_some((season, first, if last > first { last } else { 0 }))
    });
    named.or_else(|| one.filter(|e| *e > 0).map(|e| (season, e, 0)))
}

/// `Show.S01.NORDiC` is `Show.S01E03.NORDiC` for its third episode.
fn episode_name(upload: &str, season: u16, first: u16, last: u16) -> Option<String> {
    if names_episode(upload, season, first) {
        return Some(upload.into());
    }
    let token = SEASON.captures(upload)?;
    let place = token.get(1)?;
    let rest = &upload[place.end()..];
    if MORE_SEASONS.is_match(rest) || SEASON.is_match(rest) {
        return None; // A pack of several seasons.
    }
    // Danish television often counts its seasons by year: S2021.
    if !token[2].parse().is_ok_and(|n: u16| n == season || (1900..2100).contains(&n)) {
        return None;
    }
    let until = if last > first { format!("-E{last:02}") } else { String::new() };
    Some(format!("{}S{season:02}E{first:02}{until}{rest}", &upload[..place.start()]))
}

fn names_episode(name: &str, season: u16, episode: u16) -> bool {
    EPISODE.captures(name).is_some_and(|c| c[1].parse() == Ok(season) && c[2].parse() == Ok(episode))
}

/// `S01E02` as a measurement names its file.
pub fn episode_of_part(part: &str) -> Option<(u16, u16)> {
    let (season, episode) = part.strip_prefix('S')?.split_once('E')?;
    Some((season.parse().ok()?, episode.parse().ok().filter(|e| *e > 0)?))
}
