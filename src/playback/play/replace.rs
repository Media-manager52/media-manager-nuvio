//! Which upload may take the place of one that cannot play. Pure.
use std::sync::LazyLock;

use regex::Regex;

use crate::{
    model::{Candidate, Resolution, Title},
    streams::Choice,
};

#[derive(Default)]
pub struct Plan {
    /// Can start at once and cost nothing; the smallest first.
    pub ready: Vec<Choice>,
    /// The one other upload worth fetching.
    pub next: Option<Choice>,
}

fn danish(codes: &[String]) -> bool {
    codes.iter().any(|c| c == "da")
}

/// 2: Danish speech, 1: the name says Nordic speech (NORDiC.ENG), 0: neither.
fn danish_speech(c: &Candidate) -> u8 {
    // The file's own tracks decide; a name never overrules them.
    if let Some(measured) = c.measured.as_ref().filter(|m| !m.audio.is_empty()) {
        return if danish(&measured.audio) { 2 } else { 0 };
    }
    match () {
        _ if danish(&c.release.audio) || danish(&c.facts.audio) => 2,
        _ if c.facts.nordic_audio => 1,
        _ => 0,
    }
}

/// 3: measured or reported by the indexer, 2: the name says so, 1: unknown,
/// 0: known to have none.
fn danish_subtitles(c: &Candidate) -> u8 {
    let measured = c.measured.as_ref().map(|m| &m.subtitles);
    match () {
        _ if measured.is_some_and(|s| danish(s)) => 3,
        _ if measured.is_some() => 0,
        _ if danish(&c.release.subtitles) => 3,
        _ if danish(&c.facts.subtitles) || c.facts.nordic || c.facts.nordic_audio => 2,
        _ if !c.release.subtitles.is_empty() => 0,
        _ => 1,
    }
}

/// Copies that are only right when the person chose one: 1 a dub in a foreign
/// language, 2 a 3D picture, 3 filmed in a cinema.
fn last_resort(c: &Candidate, title: &Title) -> u8 {
    if c.facts.cam {
        return 3;
    }
    if c.facts.three_d {
        return 2;
    }
    let measured = c.measured.as_ref().filter(|m| !m.audio.is_empty()).map(|m| &m.audio);
    let own = title.original_language.as_deref().unwrap_or_default();
    if own.is_empty() || danish_speech(c) > 0 {
        return 0;
    }
    let spoken: Vec<&String> = match measured {
        Some(audio) => audio.iter().collect(),
        None => c.release.audio.iter().chain(&c.facts.audio).collect(),
    };
    let fine = spoken.iter().any(|code| *code == own || matches!(code.as_str(), "en" | "multi" | "und"));
    u8::from(!spoken.is_empty() && !fine)
}

fn needs_dolby_vision(c: &Candidate) -> bool {
    c.measured.as_ref().is_some_and(|m| m.dolby_vision == Some(5))
}

fn resolution(c: &Candidate) -> Resolution {
    // The width decides: cinema formats have less height.
    match c.measured.as_ref().map(|m| (m.width, m.height)) {
        Some((w, h)) if w >= 3200 || h >= 2000 => Resolution::P2160,
        Some((w, h)) if w >= 1800 || h >= 1000 => Resolution::P1080,
        Some((w, h)) if w >= 1200 || h >= 700 => Resolution::P720,
        Some((w, _)) if w > 0 => Resolution::Sd,
        _ => c.facts.resolution,
    }
}

/// An HD choice is also a ceiling (a slow line); 4K accepts everything.
fn fits(selected: Resolution, other: Resolution) -> bool {
    matches!(selected, Resolution::Unknown | Resolution::P2160) || other != Resolution::Unknown && other <= selected
}

/// A fight night is uploaded in parts: main card, prelims and early prelims.
fn fight_part(name: &str) -> u8 {
    static ORGANISER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^(?:UFC|Bellator|PFL|ONE|BKFC|KSW|Cage[. _-]Warriors)[. _-]").unwrap());
    static EARLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:^|[. _-])early[. _-]?prelim").unwrap());
    static PRELIMS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?:^|[. _-])prelim(?:s|inary|inaries)?(?:[. _-]|$)").unwrap());
    match () {
        _ if !ORGANISER.is_match(name) => 0,
        _ if EARLY.is_match(name) => 2,
        _ if PRELIMS.is_match(name) => 1,
        _ => 0,
    }
}

/// Never another episode or title, and never less than what was chosen in
/// Danish speech, Danish subtitles or a picture the TV can show.
fn may_replace(selected: &Choice, other: &Choice) -> bool {
    let (a, b) = (&selected.candidate, &other.candidate);
    other.id != selected.id
        && other.target == selected.target
        && other.title.year == selected.title.year
        && danish_speech(b) >= danish_speech(a)
        && danish_subtitles(b) >= danish_subtitles(a)
        && (needs_dolby_vision(a) || !needs_dolby_vision(b))
        && last_resort(b, &selected.title) <= last_resort(a, &selected.title)
        && fits(resolution(a), resolution(b))
        && fight_part(&a.release.name) == fight_part(&b.release.name)
}

fn plain(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

pub fn plan(selected: &Choice, mut others: Vec<Choice>) -> Plan {
    others.retain(|other| may_replace(selected, other));
    let name = plain(&selected.candidate.release.name);
    let same = |other: &&Choice| {
        plain(&other.candidate.release.name) == name && other.candidate.release.indexer != selected.candidate.release.indexer
    };
    // First the same upload from another indexer, then the next card. Never a
    // card above the chosen one: it may have been skipped on purpose.
    let next = others.iter().filter(same).min_by_key(|other| other.rank).or_else(|| {
        others
            .iter()
            .filter(|other| other.rank > selected.rank && other.list_id == selected.list_id)
            .filter(|other| plain(&other.candidate.release.name) != name)
            .filter(|other| !other.candidate.facts.complete_series && other.candidate.facts.seasons.len() < 2)
            .min_by_key(|other| other.rank)
    });
    let next = next.cloned();
    others.retain(|other| other.candidate.ready.is_some());
    others.sort_by_key(|other| match other.candidate.release.size {
        0 => u64::MAX,
        size => size,
    });
    others.truncate(8);
    Plan { ready: others, next }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, Measured, Target};

    fn choice(id: &str, rank: u32, indexer: &str, name: &str) -> Choice {
        let mut candidate = Candidate { id: id.into(), ..Default::default() };
        candidate.release.indexer = indexer.into();
        candidate.release.name = name.into();
        Choice {
            id: id.into(),
            target: Target { kind: Kind::Series, id: "tt7631058".into(), season: 1, episode: 4 },
            title: Title { year: 2022, original_language: Some("en".into()), ..Default::default() },
            candidate,
            list_id: "list".into(),
            rank,
        }
    }

    fn codes(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_replacement_is_never_less_than_the_choice() {
        type Change = fn(&mut Choice);
        let danish: Change = |c| c.candidate.release.audio = codes(&["da"]);
        let nothing: Change = |_| {};
        let hd: Change = |c| c.candidate.facts.resolution = Resolution::P1080;
        for (what, selected, other, want) in [
            ("the same", nothing, nothing, true),
            ("other episode", nothing, (|c| c.target.episode = 5) as Change, false),
            ("other season", nothing, |c| c.target.season = 2, false),
            ("other title", nothing, |c| c.target.id = "tt1".into(), false),
            ("other year", nothing, |c| c.title.year = 2023, false),
            ("unknown year", nothing, |c| c.title.year = 0, false),
            ("loses Danish speech", danish, nothing, false),
            ("keeps Danish speech", danish, danish, true),
            ("measured without Danish", danish, |c| {
                c.candidate.release.audio = codes(&["da"]);
                c.candidate.measured = Some(Measured { audio: codes(&["en"]), ..Default::default() });
            }, false),
            ("Nordic speech is only a hint", danish, |c| c.candidate.facts.nordic_audio = true, false),
            ("loses Danish subtitles", |c| c.candidate.release.subtitles = codes(&["da"]), |c| c.candidate.facts.nordic = true, false),
            ("known to lack subtitles", nothing, |c| c.candidate.release.subtitles = codes(&["en"]), false),
            ("foreign dub", nothing, |c| c.candidate.facts.audio = codes(&["de"]), false),
            ("German and English", nothing, |c| c.candidate.facts.audio = codes(&["de", "en"]), true),
            ("3D", nothing, |c| c.candidate.facts.three_d = true, false),
            ("cinema", nothing, |c| c.candidate.facts.cam = true, false),
            ("Dolby Vision only", nothing, |c| {
                c.candidate.measured = Some(Measured { dolby_vision: Some(5), subtitles: codes(&["da"]), ..Default::default() });
            }, false),
            ("4K for HD", hd, |c| c.candidate.facts.resolution = Resolution::P2160, false),
            ("unknown for HD", hd, nothing, false),
            ("720p for HD", hd, |c| c.candidate.facts.resolution = Resolution::P720, true),
            ("wide 1080p for HD", hd, |c| {
                c.candidate.measured = Some(Measured { width: 1920, height: 800, subtitles: codes(&["da"]), ..Default::default() });
            }, true),
            ("HD for 4K", |c| c.candidate.facts.resolution = Resolution::P2160, hd, true),
        ] {
            let (mut a, mut b) = (choice("a", 1, "A", "Rings.S01.1080p"), choice("b", 2, "B", "Rings.S01.1080p"));
            selected(&mut a);
            other(&mut b);
            assert_eq!(plan(&a, vec![b]).next.is_some(), want, "{what}");
        }
    }

    #[test]
    fn the_same_upload_first_then_the_next_card() {
        let selected = choice("a", 2, "A", "Rings.S01.1080p-X");
        let next = |others: Vec<Choice>| plan(&selected, others).next.map(|c| c.id);
        let above = choice("above", 1, "B", "Rings.S01.2160p-Y");
        let third = choice("third", 3, "B", "Rings.S01.1080p-Y");
        let copy = choice("copy", 9, "C", "rings s01 1080p x");
        assert_eq!(next(vec![above.clone(), third.clone(), copy]), Some("copy".into()));
        assert_eq!(next(vec![above.clone(), third.clone()]), Some("third".into()));
        assert_eq!(next(vec![above.clone()]), None);
        let mut elsewhere = third.clone();
        elsewhere.list_id = "older".into();
        assert_eq!(next(vec![elsewhere]), None);
        let mut everything = third;
        everything.candidate.facts.seasons = vec![1, 2, 3];
        assert_eq!(next(vec![everything]), None);
        assert_eq!(next(vec![choice("same place", 4, "A", "Rings.S01.1080p.X")]), None);
    }

    #[test]
    fn ready_ones_smallest_first_and_another_part_never() {
        let selected = choice("a", 1, "A", "UFC.300.Main.Card.1080p");
        let ready = |id: &str, size, name: &str| {
            let mut c = choice(id, 5, "B", name);
            (c.candidate.ready, c.candidate.release.size) = (Some("/x.mkv".into()), size);
            c
        };
        let plan = plan(
            &selected,
            vec![
                ready("unknown", 0, "UFC.300.720p"),
                ready("large", 9, "UFC.300.2160p"),
                ready("small", 4, "UFC.300.1080p"),
                ready("prelims", 1, "UFC.300.Prelims.1080p"),
                ready("early", 1, "UFC.300.Early.Prelims.1080p"),
                choice("cold", 2, "B", "UFC.300.WEB"),
            ],
        );
        assert_eq!(plan.ready.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["small", "large", "unknown"]);
        assert_eq!(plan.next.unwrap().id, "cold");
    }
}
