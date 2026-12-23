//! What may stand in for what, and what is worth waiting for or measuring. Pure.
use std::{cmp::Reverse, sync::LazyLock, time::Duration};

use regex::Regex;

use super::Choice;
use crate::model::{Candidate, Resolution};

fn has(languages: &[String], code: &str) -> bool {
    languages.iter().any(|l| l == code)
}

fn measured_danish(c: &Candidate) -> bool {
    c.measured.as_ref().is_some_and(|m| has(&m.audio, "da"))
}

/// The file decides when it was measured; otherwise the indexer and the name.
fn danish_speech(c: &Candidate) -> bool {
    match &c.measured {
        Some(m) if !m.audio.is_empty() && !m.unnamed_audio => has(&m.audio, "da"),
        Some(m) => has(&m.audio, "da") || has(&c.release.audio, "da"),
        None => has(&c.release.audio, "da") || has(&c.facts.audio, "da"),
    }
}

/// How sure Danish subtitles are: 3 read or reported, 2 a tag in the name,
/// 1 unknown, 0 somebody looked and did not find them.
fn danish_subtitles(c: &Candidate) -> u8 {
    match &c.measured {
        Some(m) => 3 * u8::from(has(&m.subtitles, "da")),
        None if has(&c.release.subtitles, "da") => 3,
        None if has(&c.facts.subtitles, "da") || c.facts.nordic || c.facts.nordic_audio => 2,
        None => u8::from(c.release.subtitles.is_empty()),
    }
}

/// Profile 5 has no other picture: other TVs show it purple and green.
fn needs_dolby_vision(c: &Candidate) -> bool {
    c.measured.as_ref().is_some_and(|m| m.dolby_vision == Some(5))
}

fn picture(c: &Candidate) -> Resolution {
    match &c.measured {
        // Widescreen films are cut in height, old ones in width.
        Some(m) if m.width > 2600 || m.height > 1400 => Resolution::P2160,
        Some(m) if m.width > 1300 || m.height > 800 => Resolution::P1080,
        Some(m) if m.width > 1100 || m.height > 600 => Resolution::P720,
        Some(m) if m.width > 0 => Resolution::Sd,
        _ => c.facts.resolution,
    }
}

/// 2: 3D, which a normal TV shows as two pictures. 1: only a foreign dub.
fn last_resort(c: &Candidate, original_language: Option<&str>) -> u8 {
    if c.facts.three_d {
        return 2;
    }
    let Some(own) = original_language.filter(|l| !l.is_empty()) else { return 0 };
    if danish_speech(c) || danish_subtitles(c) >= 2 || c.measured.is_none() && c.facts.nordic_audio {
        return 0;
    }
    let spoken: Vec<&String> = match &c.measured {
        Some(m) if m.unnamed_audio => return 0,
        Some(m) => m.audio.iter().collect(),
        None => c.release.audio.iter().chain(&c.facts.audio).collect(),
    };
    let norwegian = |l: &str| if matches!(l, "nb" | "nn") { "no".to_string() } else { l.to_string() };
    let foreign = |l: &&String| l.len() == 2 && *l != "en" && norwegian(l) != norwegian(own);
    u8::from(!spoken.is_empty() && spoken.iter().all(foreign))
}

fn several_seasons(c: &Candidate) -> bool {
    c.facts.complete_series || c.facts.seasons.len() > 1
}

/// The parts of a fight night are separate uploads: the main card, the
/// prelims and the early prelims.
fn fight_part(name: &str) -> u8 {
    static FIGHT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(?:UFC|Bellator|PFL|ONE|BKFC|KSW|Cage[. _-]Warriors)[. _-]").unwrap());
    static EARLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|[. _-])early[. _-]?prelim").unwrap());
    static PRELIMS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|[. _-])prelim(?:s|inary|inaries)?(?:[. _-]|$)").unwrap());
    match name {
        name if !FIGHT.is_match(name) => 0,
        name if EARLY.is_match(name) => 2,
        name => u8::from(PRELIMS.is_match(name)),
    }
}

/// May `other` play by itself when `chosen` cannot? Only the same film or
/// episode, and never with less Danish, a foreign dub, a picture the TV may
/// not show or a heavier one than the person picked. Those they can still
/// choose themselves.
pub fn may_replace(chosen: &Choice, other: &Choice) -> bool {
    let (a, b) = (&chosen.candidate, &other.candidate);
    let original = chosen.title.original_language.as_deref();
    let limit = picture(a);
    let fits = matches!(limit, Resolution::Unknown | Resolution::P2160) || picture(b) != Resolution::Unknown && picture(b) <= limit;
    chosen.target == other.target
        && a.id != b.id
        && fits
        && (!danish_speech(a) || danish_speech(b))
        && danish_subtitles(b) >= danish_subtitles(a)
        && (needs_dolby_vision(a) || !needs_dolby_vision(b))
        && last_resort(b, original) <= last_resort(a, original)
        && fight_part(&a.release.name) == fight_part(&b.release.name)
        && !several_seasons(b)
}

/// The files to answer with before the search is done, and how long to let the
/// search try first. None: wait for the search. A child waits unless Danish
/// speech is certain.
pub fn early_answer(children: bool, local: &[Candidate]) -> Option<(Vec<Candidate>, Duration)> {
    let ready: Vec<Candidate> = local.iter().filter(|c| !children || measured_danish(c)).cloned().collect();
    if ready.is_empty() {
        return None;
    }
    let hd = ready.iter().any(|c| matches!(picture(c), Resolution::P720 | Resolution::P1080));
    let higher = ready.iter().any(|c| picture(c) == Resolution::P2160);
    // With only 4K ready, a lighter copy from the search is worth a moment.
    let delay = match (hd, higher) {
        (true, true) => 0,
        (false, true) => 1200,
        _ => 300,
    };
    Some((ready, Duration::from_millis(delay)))
}

/// The one upload worth preparing and measuring while the person reads the
/// list. None when something good can start already.
pub fn worth_preparing(children: bool, choices: &[Choice]) -> Option<&Choice> {
    let good = |c: &Choice| {
        !needs_dolby_vision(&c.candidate) && last_resort(&c.candidate, c.title.original_language.as_deref()) == 0 && !c.candidate.facts.cam
    };
    let covered = |c: &Choice| {
        let file = &c.candidate;
        if children { file.ready.is_some() && measured_danish(file) } else { file.library || file.ready.is_some() && good(c) }
    };
    if choices.iter().any(covered) {
        return None;
    }
    let wanted = |c: &&Choice| {
        let file = &c.candidate;
        good(c)
            && file.ready.is_none()
            && !file.library
            && !file.release.password
            // Treasure-maps takes such grabs for abuse and changes the key.
            && !file.release.indexer.to_lowercase().contains("treasure")
            && !several_seasons(file)
            && fight_part(&file.release.name) < 2
            // Measured but gone: only worth it again when it was right.
            && (file.measured.is_none() || !children || measured_danish(file))
    };
    choices.iter().filter(wanted).min_by_key(|c| {
        let file = &c.candidate;
        let pack = file.facts.season_pack && !file.facts.partial_season;
        // A season pack covers the whole season with one file.
        Reverse((file.measured.is_some(), file.facts.nordic_audio, pack))
    })
}
