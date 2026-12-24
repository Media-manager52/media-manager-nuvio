//! Which uploads to leave out, and one choice per upload. Pure, except for
//! reading the `avoid` table.
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use anyhow::Result;
use regex::Regex;

use crate::{
    app::App,
    model::{Candidate, NameFacts, Release, Resolution, Target, Title},
    names,
};

/// One indexer's listing of the asked title.
#[derive(Clone, Debug, Default)]
pub struct Upload {
    pub release: Release,
    pub facts: NameFacts,
    /// Equal for the same upload at another indexer.
    pub key: String,
}

fn has_danish(languages: &[String]) -> bool {
    languages.iter().any(|l| l == "da")
}

impl Upload {
    /// The indexer or the name says there is Danish speech or subtitles.
    /// NORDiC alone is only probable, so it does not end the wait for better.
    pub fn danish(&self) -> bool {
        let (r, f) = (&self.release, &self.facts);
        f.nordic_audio || [&r.audio, &r.subtitles, &f.audio, &f.subtitles].into_iter().any(|l| has_danish(l))
    }
}

/// The rows of `avoid` that count for one title now.
#[derive(Default)]
pub struct Avoid {
    uploads: HashSet<String>,
    /// A ban on a release name covers it at every indexer.
    names: HashSet<String>,
}

impl Avoid {
    pub fn load(app: &App, target: &Target, title: &Title) -> Result<Avoid> {
        Self::read(app, target, title, names::same_upload_key)
    }

    pub fn read(app: &App, target: &Target, title: &Title, name_key: impl Fn(&str) -> String) -> Result<Avoid> {
        let imdb = title.imdb.as_deref().unwrap_or(&target.id);
        let tmdb = title.tmdb.map_or_else(|| target.id.clone(), |id| format!("tmdb:{id}"));
        let rows: Vec<(String, String)> = app.db.with(|c| {
            c.prepare_cached("SELECT upload, name FROM avoid WHERE until>?1 AND title_id IN ('',?2,?3,?4)")?
                .query_map((crate::db::now(), &target.id, imdb, &tmdb), |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })?;
        let mut avoid = Avoid::default();
        for (upload, name) in rows {
            // Without an indexer in it, the row bans the name.
            if upload.contains('|') {
                avoid.uploads.insert(upload);
            } else {
                avoid.names.insert(name_key(&name));
            }
        }
        avoid.names.remove("");
        Ok(avoid)
    }

    pub fn covers(&self, upload: &Upload) -> bool {
        self.names.contains(&upload.key) || (!self.uploads.is_empty() && self.uploads.contains(&upload.release.upload_key()))
    }
}

/// One candidate per upload, the likeliest first. `resting`: this indexer sends
/// nothing right now, so another indexer's copy is better.
pub fn merge(uploads: Vec<Upload>, resting: impl Fn(&str) -> bool) -> Vec<Candidate> {
    let mut order: Vec<Vec<Upload>> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    for upload in uploads {
        // A name without a single letter or digit is like no other.
        let key = if upload.key.is_empty() { upload.release.upload_key() } else { upload.key.clone() };
        let place = *places.entry(key).or_insert(order.len());
        if place == order.len() {
            order.push(Vec::new());
        }
        order[place].push(upload);
    }
    let mut candidates: Vec<Candidate> = order.into_iter().filter_map(|copies| one(copies, &resting)).collect();
    candidates.sort_by_cached_key(|c| (Reverse(likely(c)), c.release.name.clone()));
    candidates.truncate(super::MOST);
    candidates
}

fn one(copies: Vec<Upload>, resting: &impl Fn(&str) -> bool) -> Option<Candidate> {
    // The first of the best. Copies differ in size only by what the indexer
    // counts along, so the smallest is the least padded.
    let best = copies.iter().min_by_key(|u| {
        let r = &u.release;
        (resting(&r.indexer), !has_danish(&r.subtitles), !has_danish(&r.audio), r.size == 0, r.size)
    })?;
    let mut candidate = Candidate {
        id: uuid::Uuid::new_v4().to_string(),
        release: best.release.clone(),
        facts: best.facts.clone(),
        sources: copies.iter().map(|u| u.release.indexer.as_str()).collect::<HashSet<_>>().len() as u32,
        ..Default::default()
    };
    let release = &mut candidate.release;
    for Upload { release: copy, .. } in &copies {
        add(&mut release.audio, &copy.audio);
        add(&mut release.subtitles, &copy.subtitles);
        if release.resolution == Resolution::Unknown {
            release.resolution = copy.resolution;
        }
        release.audio_format = release.audio_format.take().or_else(|| copy.audio_format.clone());
        release.audio_channels = release.audio_channels.or(copy.audio_channels);
    }
    // When they disagree the name counts: indexers mix up uploads.
    let facts = &mut candidate.facts;
    if facts.resolution == Resolution::Unknown {
        facts.resolution = release.resolution;
    }
    facts.audio_format = facts.audio_format.take().or_else(|| release.audio_format.clone());
    Some(candidate)
}

fn add(languages: &mut Vec<String>, more: &[String]) {
    for language in more {
        if !languages.contains(language) {
            languages.push(language.clone());
        }
    }
}

/// Decides only what a very long list loses: Danish that the indexer reports,
/// then Danish in the name, then the sharper picture.
fn likely(c: &Candidate) -> (bool, bool, Resolution) {
    let (r, f) = (&c.release, &c.facts);
    let named = f.nordic_audio || has_danish(&f.audio) || has_danish(&f.subtitles);
    (has_danish(&r.audio) || has_danish(&r.subtitles), named, f.resolution)
}

/// A word of a release name, between anything that is not a letter or digit.
fn word(pattern: &str) -> Regex {
    Regex::new(&format!("(?i)(?:^|[^a-z0-9])(?:{pattern})(?:[^a-z0-9]|$)")).expect("fixed pattern")
}

/// An untouched Blu-ray or DVD: a folder of streams or an ISO, never one file
/// that plays. Encodes and remuxes made from a disc are not.
pub fn full_disc(release: &Release) -> bool {
    let name = release.name.as_str();
    static CERTAIN: LazyLock<Regex> =
        LazyLock::new(|| word(r"bdmv|video_ts|bd25|bd50|bd66|bd100|dvd5|dvd9|iso|complete[ ._-]+(?:uhd[ ._-]+)?blu-?ray"));
    static ENCODED: LazyLock<Regex> =
        LazyLock::new(|| word(r"x26[45]|h[ .]?26[45]|remux[a-z0-9]*|(?:[a-z]*[a-su-z])?rip|encode|av1|mkv|mp4|xvid|divx"));
    // Discs are written "Blu-ray", encodes "BluRay".
    static LIKELY: LazyLock<Regex> = LazyLock::new(|| word(r"untouched|blu-ray"));
    static DVD: LazyLock<Regex> = LazyLock::new(|| word("dvdr|dvd-r"));
    static BLURAY: LazyLock<Regex> = LazyLock::new(|| word("blu-?ray"));
    // HEVC alone is common in encodes; on a UHD disc it is the disc's own.
    static DISC_VIDEO: LazyLock<Regex> = LazyLock::new(|| word(r"avc|mpeg-?2|mvc|uhd[^a-z0-9](?:.*[^a-z0-9])?hevc"));
    // A Blu-ray holds several episodes and fills at least 17 GB, so one episode
    // in less is a file: `Better.Call.Saul.S02E09.BluRay.1080p.DTS.AVC-PiR8`.
    static EPISODE: LazyLock<Regex> = LazyLock::new(|| word(r"s\d{1,2}[ ._-]?e\d{1,3}"));
    if CERTAIN.is_match(name) {
        return true;
    }
    if ENCODED.is_match(&name.replace('_', ".")) {
        return false;
    }
    let one_file = || (1..15_000_000_000).contains(&release.size) && EPISODE.is_match(name);
    DVD.is_match(name) || (LIKELY.is_match(name) || BLURAY.is_match(name) && DISC_VIDEO.is_match(name)) && !one_file()
}

/// Wrestling, UFC or boxing, which OldBoys must never be asked for.
pub fn is_sport(target: &Target, title: &Title) -> bool {
    static SPORT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)^\s*(?:WWE|AEW|NXT|TNA|ROH|NJPW|UFC|Bellator|PFL)\b|\b(?:WrestleMania|SummerSlam|Royal Rumble|Survivor Series|Elimination Chamber)\b",
        )
        .expect("fixed pattern")
    });
    target.is_event()
        || [Some(&title.name), title.original_name.as_ref(), title.english_name.as_ref(), title.danish_name.as_ref()]
            .into_iter()
            .flatten()
            .any(|name| SPORT.is_match(name))
}
