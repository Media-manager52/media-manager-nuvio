//! What may stand in for what, and what is worth waiting for or measuring. Pure.
//! It reads a candidate the way `cards` does.
use std::{cmp::Reverse, sync::LazyLock, time::Duration};

use regex::Regex;

use super::Choice;
use crate::{
    cards,
    model::{Candidate, Measured, Resolution, Viewer},
};

fn has(languages: &[String], code: &str) -> bool {
    languages.iter().any(|l| l == code)
}

fn measured_danish(c: &Candidate) -> bool {
    c.measured.as_ref().is_some_and(|m| has(&m.audio, "da"))
}

/// A measurement that found nothing does not say Danish is missing.
fn tracks(c: &Candidate) -> Option<&Measured> {
    c.measured.as_ref().filter(|m| m.width > 0 || m.unnamed_audio || !m.audio.is_empty() || !m.subtitles.is_empty())
}

/// The file decides when it was measured, then the indexer, then the name.
fn danish_speech(c: &Candidate) -> bool {
    let reported = &c.release.audio;
    match tracks(c) {
        // A track that does not say its language: the indexer's word counts.
        Some(m) if m.unnamed_audio || m.audio.is_empty() => has(&m.audio, "da") || has(reported, "da"),
        Some(m) => has(&m.audio, "da"),
        None => has(if reported.is_empty() { &c.facts.audio } else { reported }, "da"),
    }
}

/// How sure Danish subtitles are: 4 read or reported, 3 a tag in the name,
/// 2 unknown, 1 the name and the indexer disagree, 0 looked for but not there.
fn danish_subtitles(c: &Candidate) -> u8 {
    let reported = &c.release.subtitles;
    match tracks(c) {
        Some(m) => 4 * u8::from(has(&m.subtitles, "da")),
        None if has(reported, "da") => 4,
        None if has(&c.facts.subtitles, "da") => {
            if reported.is_empty() {
                3
            } else {
                1
            }
        }
        None if c.facts.nordic || c.facts.nordic_audio => 3,
        None => {
            if reported.is_empty() {
                2
            } else {
                0
            }
        }
    }
}

/// Profile 5 has no other picture: other TVs show it purple and green.
fn needs_dolby_vision(c: &Candidate) -> bool {
    c.measured.as_ref().is_some_and(|m| m.dolby_vision == Some(5))
}

/// A cinema recording never counts for what it claims.
fn picture(c: &Candidate) -> Resolution {
    if c.facts.cam {
        return Resolution::Unknown;
    }
    match &c.measured {
        // Widescreen films are cut in height, old ones in width.
        Some(m) if m.width > 2600 || m.height > 1400 => Resolution::P2160,
        Some(m) if m.width > 1300 || m.height > 800 => Resolution::P1080,
        Some(m) if m.width > 1100 || m.height > 600 => Resolution::P720,
        Some(m) if m.width > 0 => Resolution::Sd,
        _ => c.facts.resolution,
    }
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
    // Dolby Vision has its own rule here: whose TV it is is not known.
    let mut anybody = Viewer::default();
    anybody.person.dolby_vision = Some(true);
    let last_resort = |c: &Choice| cards::last_resort(&anybody, &c.target, &c.title, &c.candidate);
    let limit = picture(a);
    let fits = matches!(limit, Resolution::Unknown | Resolution::P2160) || picture(b) != Resolution::Unknown && picture(b) <= limit;
    chosen.target == other.target
        && a.id != b.id
        && fits
        && (!danish_speech(a) || danish_speech(b))
        && danish_subtitles(b) >= danish_subtitles(a)
        && (needs_dolby_vision(a) || !needs_dolby_vision(b))
        && (last_resort(chosen) || !last_resort(other))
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
pub fn worth_preparing<'a>(viewer: &Viewer, choices: &'a [Choice]) -> Option<&'a Choice> {
    let children = viewer.person.profile.children();
    let good = |c: &Choice| !c.candidate.facts.cam && !cards::last_resort(viewer, &c.target, &c.title, &c.candidate);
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
