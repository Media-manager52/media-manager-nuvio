//! Which upload to prepare. Pure.
use std::{cmp::Reverse, collections::HashSet, sync::LazyLock};

use regex::Regex;

use crate::{
    cards,
    model::{Candidate, Measured, Resolution, Target, Title, Viewer},
    streams::Choice,
};

fn danish(languages: &[String]) -> bool {
    languages.iter().any(|l| l == "da")
}

/// Dolby Vision profile 5 is purple and green on a TV without Dolby Vision.
pub fn shows_everywhere(measured: &Measured) -> bool {
    measured.dolby_vision != Some(5)
}

fn good(measured: &Measured, need_danish: bool) -> bool {
    shows_everywhere(measured) && (!need_danish || danish(&measured.audio))
}

/// Can the file have Danish speech that nobody can read out of it?
pub fn speech_unknown(measured: &Measured) -> bool {
    !danish(&measured.audio) && (measured.unnamed_audio || measured.audio.is_empty())
}

/// Can this file start at once and is it right for the viewer? A child needs
/// measured Danish speech; a claim in a name is not enough.
pub fn covers(target: &Target, title: &Title, c: &Candidate, need_danish: bool) -> bool {
    c.ready.is_some()
        && !c.facts.cam
        && !last_resort(target, title, c)
        && match &c.measured {
            Some(measured) => good(measured, need_danish),
            None => c.library && !need_danish,
        }
}

/// `covers` for an upload that was just prepared.
pub fn covers_now(choice: &Choice, measured: &Measured, need_danish: bool) -> bool {
    let c = Candidate { measured: Some(measured.clone()), ready: Some(String::new()), ..choice.candidate.clone() };
    covers(&choice.target, &choice.title, &c, need_danish)
}

/// A 3D copy, a foreign dub or Dolby Vision that not every TV shows.
fn last_resort(target: &Target, title: &Title, c: &Candidate) -> bool {
    cards::last_resort(&Viewer::default(), target, title, c)
}

/// AltMount would have to register every season.
pub fn whole_series(c: &Candidate) -> bool {
    c.facts.complete_series || c.facts.seasons.len() > 1
}

/// One download covers the season.
pub fn good_pack(c: &Candidate) -> bool {
    let f = &c.facts;
    f.season_pack && !whole_series(c) && !f.partial_season && !f.extras && resolution(c) >= Resolution::P720
}

/// Measured when it is known, else what the name says.
pub fn resolution(c: &Candidate) -> Resolution {
    match c.measured.as_ref().map(|m| (m.width, m.height)) {
        Some((w, h)) if w > 2600 || h > 1500 => Resolution::P2160,
        Some((w, h)) if w > 1500 || h > 800 => Resolution::P1080,
        Some((w, h)) if w > 1100 || h > 650 => Resolution::P720,
        Some((w, h)) if w > 0 && h > 0 => Resolution::Sd,
        _ => c.facts.resolution,
    }
}

/// treasure-maps judges accounts by what they fetch, so nothing is fetched
/// there only to be measured.
fn only_for_people(indexer: &str) -> bool {
    indexer.to_lowercase().contains("treasure")
}

/// Words that can only be about the speech. A plain DANiSH often means only subtitles.
static DANISH_DUB: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z0-9])(?:dk|dan|danish|dansk|danske)[^a-z0-9]?(?:dub|dubbed|audio|tale|lyd|stemmer)(?:[^a-z0-9]|$)")
        .expect("pattern")
});

/// How strongly the upload promises Danish speech; 0 is no sign of it.
fn promise(choice: &Choice) -> u8 {
    let (f, r) = (&choice.candidate.facts, &choice.candidate.release);
    if choice.candidate.measured.is_some() {
        4
    } else if danish(&r.audio) || DANISH_DUB.is_match(&r.name) || choice.title.original_language.as_deref() == Some("da") {
        3
    } else if f.nordic_audio {
        2
    } else {
        u8::from(danish(&f.audio) || danish(&f.subtitles))
    }
}

pub fn is_guess(choice: &Choice) -> bool {
    promise(choice) == 0
}

/// Among uploads without a sign of Danish speech: the kinds that most often had
/// it anyway. 2160p and Dolby Vision almost never do.
fn guess_order(c: &Candidate) -> Option<u8> {
    let name = c.release.name.to_lowercase();
    if c.facts.dolby_vision || !matches!(resolution(c), Resolution::P720 | Resolution::P1080) {
        return None;
    }
    Some(match c.facts.source.as_deref() {
        _ if name.contains("retail") || name.contains("dksub") => 0,
        Some("BluRay" | "Remux") => 1,
        Some(s) if s.starts_with("WEB") => 2,
        _ => 3,
    })
}

/// Children's screens gain nothing from 2160p, and 1080p is quicker to start.
fn resolution_order(c: &Candidate) -> u8 {
    let order = match resolution(c) {
        Resolution::P1080 => 0,
        Resolution::P720 => 2,
        Resolution::P2160 => 4,
        _ => 6,
    };
    order + c.facts.dolby_vision as u8
}

/// The upload to prepare and measure now. `held`: indexers whose last downloads
/// today are for people. A ready file nobody measured costs no download.
pub fn pick<'a>(
    choices: &'a [Choice],
    need_danish: bool,
    skip: &HashSet<String>,
    held: &HashSet<String>,
    may_guess: bool,
) -> Option<&'a Choice> {
    pick_with(choices, need_danish, skip, held, may_guess, &Default::default())
}

pub fn pick_with<'a>(
    choices: &'a [Choice],
    need_danish: bool,
    skip: &HashSet<String>,
    held: &HashSet<String>,
    may_guess: bool,
    accuracy: &super::accuracy::Accuracy,
) -> Option<&'a Choice> {
    let usable = choices.iter().filter(|choice| {
        let c = &choice.candidate;
        let nothing_to_learn = c.measured.as_ref().is_some_and(|m| c.ready.is_some() || !good(m, need_danish));
        !(c.library
            || c.release.password
            || c.facts.cam
            || last_resort(&choice.target, &choice.title, c)
            || whole_series(c)
            || nothing_to_learn
            || only_for_people(&c.release.indexer)
            || skip.contains(&c.release.upload_key())
            || c.ready.is_none() && held.contains(&c.release.indexer))
    });
    if !need_danish {
        // The order the person would see, best first; min_by_key keeps the first.
        return usable.min_by_key(|choice| choice.candidate.ready.is_none());
    }
    usable
        .filter_map(|choice| {
            let (c, promise) = (&choice.candidate, promise(choice));
            let guess = if promise > 0 { 0 } else { guess_order(c).filter(|_| may_guess)? };
            Some((
                (
                    Reverse(promise),
                    c.ready.is_none(),
                    !good_pack(c),
                    guess,
                    resolution_order(c),
                    Reverse(accuracy.score(c, choice.target.kind == crate::model::Kind::Series)),
                ),
                choice,
            ))
        })
        .min_by_key(|(order, _)| *order)
        .map(|(_, choice)| choice)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::{model::Release, names};

    pub fn choice(name: &str) -> Choice {
        let release = Release { name: name.into(), guid: name.into(), indexer: "One".into(), ..Default::default() };
        Choice {
            target: Target::parse("movie", "tt1").unwrap(),
            title: Title { original_language: Some("en".into()), ..Default::default() },
            candidate: Candidate { release, facts: names::parse(name), ..Default::default() },
            list_id: String::new(),
            rank: 0,
        }
    }

    pub fn measured(mut choice: Choice, audio: &[&str], ready: bool) -> Choice {
        choice.candidate.measured = Some(Measured { audio: audio.iter().map(|s| s.to_string()).collect(), ..Default::default() });
        choice.candidate.ready = ready.then(|| "/film.mkv".into());
        choice
    }

    #[test]
    fn measured_accuracy_breaks_only_equal_claims() {
        let mut choices = [choice("F.1080p-A"), choice("F.1080p-B")];
        for c in &mut choices {
            c.candidate.release.audio = vec!["da".into()];
        }
        choices[1].candidate.release.indexer = "Two".into();
        let mut accuracy = super::super::accuracy::Accuracy::default();
        accuracy.counts.insert("Two".into(), (9, 10));
        let none = HashSet::new();
        let best = |choices: &[Choice]| pick_with(choices, true, &none, &none, false, &accuracy).unwrap().candidate.release.indexer.clone();
        assert_eq!(best(&choices), "Two");
        choices[0].candidate.ready = Some("/local".into());
        assert_eq!(best(&choices), "One");
    }

    fn picked(choices: &[Choice], need_danish: bool, may_guess: bool) -> &str {
        let none = HashSet::new();
        pick(choices, need_danish, &none, &none, may_guess).map_or("", |c| &c.candidate.release.name)
    }

    #[test]
    fn children_get_the_upload_that_promises_danish_speech() {
        for (want, names) in [
            // 1080p first among equal promises; DANiSH alone comes after NORDiC.ENG.
            (
                "F.2019.NORDiC.ENG.1080p.WEB-DL-B",
                &["F.2019.1080p.WEB-DL-C", "F.2019.NORDiC.ENG.2160p.WEB-DL-A", "F.2019.NORDiC.ENG.1080p.WEB-DL-B", "F.2019.DANiSH.1080p-D"]
                    [..],
            ),
            ("F.2019.Dansk.Tale.720p-A", &["F.2019.NORDiC.ENG.1080p-B", "F.2019.DANiSH.1080p-D", "F.2019.Dansk.Tale.720p-A"]),
            ("F.2019.DANiSH.720p-D", &["F.2019.NORDiC.1080p-B", "F.2019.DANiSH.720p-D"]),
            ("F.2019.DKDUB.2160p-A", &["F.2019.NORDiC.ENG.1080p-B", "F.2019.DKDUB.2160p-A"]),
            // A season pack covers the season, so it goes before a sharper episode.
            ("S.S01.NORDiC.ENG.720p-P", &["S.S01E01.NORDiC.ENG.1080p-E", "S.S01.NORDiC.ENG.720p-P"]),
            ("S.S01E01.NORDiC.ENG.1080p-E", &["S.S01.NORDiC.ENG-P", "S.S01E01.NORDiC.ENG.1080p-E"]),
            ("F.DKDUB.1080p.WEB-DL-N", &["F.DKDUB.1080p.DV.WEB-DL-D", "F.DKDUB.1080p.WEB-DL-N"]),
            ("", &["F.DKDUB.1080p.HDCAM-A", "F.DKDUB.1080p.HSBS-A", "S.S01-S05.DKDUB.1080p-A", "S.Complete.Series.DKDUB.1080p-A"]),
            // No sign of Danish: retail, Blu-ray, web; never 2160p or Dolby Vision.
            ("F.2019.1080p.Retail.WEB-DL-R", &["F.2019.1080p.BluRay-B", "F.2019.1080p.Retail.WEB-DL-R"]),
            ("F.2019.720p.BluRay-B", &["F.2019.1080p.WEB-DL-W", "F.2019.720p.BluRay-B"]),
            ("F.2019.720p.HDTV-H", &["F.2019.720p.HDTV-H", "F.2019.2160p.BluRay-U"]),
            ("", &["F.2019.2160p.WEB-DL-U", "F.2019.1080p.DV.WEB-DL-D", "F.2019.HDTV-D"]),
        ] {
            let choices: Vec<Choice> = names.iter().map(|n| choice(n)).collect();
            assert_eq!(picked(&choices, true, true), want, "{names:?}");
        }
        let plain = [choice("F.2019.1080p.WEB-DL-C")];
        assert_eq!(picked(&plain, true, false), "", "guesses are limited");
        assert!(is_guess(&plain[0]));
    }

    #[test]
    fn a_danish_film_needs_no_danish_name() {
        let mut film = choice("F.2019.2160p.WEB-DL-U");
        film.title.original_language = Some("da".into());
        assert_eq!(picked(&[film], true, false), "F.2019.2160p.WEB-DL-U");
        let mut listed = choice("F.2019.1080p.WEB-DL-L");
        listed.candidate.release.audio = vec!["da".into()];
        assert_eq!(picked(&[listed], true, false), "F.2019.1080p.WEB-DL-L");
    }

    #[test]
    fn a_measurement_beats_every_name() {
        let hint = || choice("F.DKDUB.1080p-H");
        // Measured Danish that left the server is prepared again first.
        assert_eq!(picked(&[hint(), measured(choice("F.1080p-M"), &["en", "da"], false)], true, true), "F.1080p-M");
        assert_eq!(picked(&[measured(choice("F.DKDUB.1080p-X"), &["en"], false), hint()], true, true), "F.DKDUB.1080p-H");
        assert_eq!(picked(&[measured(choice("F.DKDUB.1080p-X"), &[], true)], true, true), "", "unknown speech is not measured twice");
        let mut ready = choice("F.DKDUB.720p-R");
        ready.candidate.ready = Some("/r.mkv".into());
        assert_eq!(picked(&[hint(), ready], true, true), "F.DKDUB.720p-R", "a ready file costs no download");
    }

    #[test]
    fn adults_get_the_top_of_their_own_list() {
        for (want, names) in [
            ("F.2160p.WEB-DL-A", &["F.2160p.WEB-DL-A", "F.DKDUB.1080p-B"][..]),
            ("F.1080p-B", &["F.1080p.HDCAM-A", "F.1080p-B"]),
            ("F.1080p-B", &["F.GERMAN.2160p-A", "F.1080p-B"]),
            ("F.MULTi.2160p-A", &["F.MULTi.2160p-A", "F.1080p-B"]),
            ("F.2019.GERMAN.DL.2160p-A", &["F.2019.GERMAN.DL.2160p-A", "F.1080p-B"]),
            ("F.2019.DUAL.2160p-A", &["F.2019.DUAL.2160p-A", "F.1080p-B"]),
            ("", &["F.2019.GERMAN.1080p-A", "F.2019.1080p.HSBS-A"]),
            ("", &[]),
        ] {
            let choices: Vec<Choice> = names.iter().map(|n| choice(n)).collect();
            assert_eq!(picked(&choices, false, false), want, "{names:?}");
        }
    }

    #[test]
    fn limits_and_earlier_failures_are_respected() {
        let set = |s: &str| HashSet::from([s.to_string()]);
        let mut choices = [choice("F.DKDUB.1080p-A"), choice("F.DKDUB.720p-B")];
        choices[1].candidate.release.indexer = "Two".into();
        let name = |skip: HashSet<String>, held: HashSet<String>, choices: &[Choice]| {
            pick(choices, true, &skip, &held, true).map(|c| c.candidate.release.name.clone()).unwrap_or_default()
        };
        assert_eq!(name(set("One|F.DKDUB.1080p-A"), HashSet::new(), &choices), "F.DKDUB.720p-B");
        assert_eq!(name(HashSet::new(), set("One"), &choices), "F.DKDUB.720p-B");
        choices[0].candidate.ready = Some("/a.mkv".into());
        assert_eq!(name(HashSet::new(), set("One"), &choices), "F.DKDUB.1080p-A", "ready needs no download");
        choices[0].candidate.ready = None;
        choices[0].candidate.release.indexer = "treasure-maps {DK}".into();
        assert_eq!(name(HashSet::new(), HashSet::new(), &choices), "F.DKDUB.720p-B");
    }

    #[test]
    fn what_counts_as_ready() {
        let covers = |c: &Choice, danish| super::covers(&c.target, &c.title, &c.candidate, danish);
        assert!(covers(&measured(choice("F"), &["en", "da"], true), true));
        assert!(!covers(&measured(choice("F"), &["en"], true), true));
        assert!(covers(&measured(choice("F"), &["en"], true), false));
        assert!(!covers(&measured(choice("F"), &["da"], false), true), "the file is gone");
        let mut unmeasured = choice("F.DKDUB");
        unmeasured.candidate.ready = Some("/f.mkv".into());
        assert!(!covers(&unmeasured, true) && !covers(&unmeasured, false));
        unmeasured.candidate.library = true;
        assert!(!covers(&unmeasured, true) && covers(&unmeasured, false));
        assert!(!covers(&measured(choice("F"), &["de"], true), false), "only German speech");
        let mut film = measured(choice("Spy.Kids.3D.Game.Over.2003.1080p-A"), &["en"], true);
        assert!(!covers(&film, false));
        film.title.name = "Spy Kids 3-D: Game Over".into();
        assert!(covers(&film, false), "3D is part of the title");
        let read = film.candidate.measured.take().unwrap();
        assert_eq!(picked(std::slice::from_ref(&film), false, false), film.candidate.release.name);
        assert!(covers_now(&film, &read, false) && !covers_now(&film, &read, true));
        let mut unnamed = measured(choice("F"), &["en"], true).candidate.measured.unwrap();
        assert!(!speech_unknown(&unnamed));
        unnamed.unnamed_audio = true;
        assert!(speech_unknown(&unnamed) && !good(&unnamed, true) && good(&unnamed, false), "unknown is not Danish");
        unnamed.audio.push("da".into());
        assert!(!speech_unknown(&unnamed) && good(&unnamed, true));
        let mut purple = measured(choice("F"), &["da"], true);
        purple.candidate.measured.as_mut().unwrap().dolby_vision = Some(5);
        assert!(!covers(&purple, true) && !covers(&purple, false));
    }
}
