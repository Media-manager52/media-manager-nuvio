//! Which languages a name states, for speech and for subtitles.
//!
//! The hard part is that languages are also ordinary words: "The Danish Girl",
//! and in an episode "S01E05.The.German.Doctor". So a language only counts
//! where the technical part of the name is.
use std::{collections::HashSet, ops::Range, sync::LazyLock};

use super::{Word, quality, year_of};
use crate::model::NameFacts;

/// Words of the technical part, besides the languages and what `is_tag` adds.
static TAGS: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    "multi dual audio dl ml dubbed dub synced subbed sub subs subtitle subtitles subtitled undertekst undertekster
    nordic nordisk norvid nortekst dk nl
    uncut unrated extended directors director cut dc theatrical remastered restored anniversary edition uncensored
    internal repack proper real rerip read nfo readnfo preair complete custom retail hybrid limited line md ld fs ws
    2160 1080 720 uhd 4k 3d hsbs sbs imax sdr dv dovi hlg atmos hd ma ma5 plus
    web webdl webrip hdtv pdtv dsr bluray blu ray bdrip brrip bd remux dvdrip dvd vhs dvb mp3 mp4 hevc avc xvid divx av1 h
    amzn amz nf now dsnp hmax max hulu atvp pcok pmtp sksho skst itunes it cr
    anime doku untouched final ad hc webhd amazonhd netflixhd netflixuhd itunesuhd disneyhd
    en de fr es tr pl ru ita"
        .split_whitespace()
        .collect()
});

pub fn is_tag(word: &Word) -> bool {
    let text = word.text;
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    TAGS.contains(text)
        || text.len() <= 2 && digits(text)
        || text.strip_prefix(['h', 'x']).unwrap_or(text).strip_prefix("26").is_some_and(|n| matches!(n, "4" | "5" | "6"))
        || quality::lines(text).is_some()
        || quality::is_source_or_codec(text)
        || matches!(word.raw, "NO" | "SE" | "SV" | "FI")
        || year_of(word).is_some()
        || ["ac3", "eac3", "dts", "dd", "aac", "truehd", "flac", "opus", "hdr"].iter().any(|codec| text.starts_with(codec))
        || ["sub", "subs", "dub", "dubs", "dubbed"].iter().any(|end| text.ends_with(end))
        || text.strip_suffix("bit").or_else(|| text.strip_suffix("bits")).is_some_and(digits)
        || text.len() == 2 && text.strip_prefix('v').is_some_and(digits)
        || language(word).is_some()
        || glued(text).is_some()
}

fn language(word: &Word) -> Option<&'static str> {
    // Short forms that are also names and words: only in capitals.
    match word.raw {
        "DK" | "Dk" | "DAN" => return Some("da"),
        "NOR" => return Some("no"),
        "FIN" => return Some("fi"),
        _ => {}
    }
    Some(match word.text {
        "danish" | "dansk" => "da",
        "english" | "eng" | "engelsk" => "en",
        "swedish" | "swe" | "svensk" => "sv",
        "norwegian" | "norsk" => "no",
        "finnish" | "suomi" => "fi",
        "icelandic" => "is",
        "german" | "deutsch" | "ger" | "deu" => "de",
        "french" | "fre" | "fra" | "truefrench" | "vf" | "vf2" | "vff" | "vfq" | "vfi" => "fr",
        "spanish" | "spa" | "castellano" | "latino" => "es",
        "italian" | "ita" => "it",
        "portuguese" | "por" | "dublado" => "pt",
        "dutch" | "nld" | "flemish" => "nl",
        "polish" | "pol" | "lektor" => "pl",
        "czech" | "cze" => "cs",
        "slovak" => "sk",
        "hungarian" | "hun" => "hu",
        "romanian" => "ro",
        "bulgarian" => "bg",
        "greek" => "el",
        "turkish" | "tur" => "tr",
        "russian" | "rus" => "ru",
        "ukrainian" | "ukr" => "uk",
        "hebrew" => "he",
        "arabic" => "ar",
        "hindi" => "hi",
        "tamil" => "ta",
        "telugu" => "te",
        "thai" | "tha" => "th",
        "vietnamese" => "vi",
        "japanese" | "jpn" => "ja",
        "korean" | "kor" => "ko",
        "chinese" | "mandarin" | "cantonese" => "zh",
        _ => return None,
    })
}

/// `GP-TV-Eng` and `H.264-DANiSH` end in a language; DK and NLD are groups.
pub fn ends_name(word: &Word) -> bool {
    language(word).is_some() && !matches!(word.text, "dk" | "nld")
}

/// `1080p.NOR.Blu-ray`: the country the disc was sold in, not its speech.
/// `ITA.ENG.BluRay` does list the speech.
fn is_disc_region(words: &[Word], i: usize) -> bool {
    let disc = |i: usize| words.get(i).is_some_and(|w| w.text == "bluray" || w.text == "blu");
    words[i].raw.len() == 3
        && words[i].text != "eng"
        && !(i > 0 && language(&words[i - 1]).is_some())
        && words[i].raw.bytes().all(|b| b.is_ascii_uppercase())
        && (disc(i + 1) || disc(i + 2) && words[i + 1].text == "uhd")
}

/// `DK.ENsubs` and `DANiSH.SWEDiSH.SUBS` are subtitles, both of them, while
/// `DANiSH.SWESUB` and `DANiSH.ENG.SUBS` are Danish programmes for others.
fn begins_subtitle_list(words: &[Word], i: usize) -> bool {
    let is_short = matches!(words[i].raw, "DK" | "Dk");
    let others = words[i + 1..].iter().take_while(|w| language(w).is_some() || matches!(w.raw, "NO" | "SE" | "SV" | "FI" | "EN")).count();
    let Some(end) = words.get(i + 1 + others) else { return false };
    let nordic_next = matches!(language(&words[i + 1]), Some("sv" | "no" | "fi"));
    language(&words[i]) == Some("da")
        && (is_short && (end.text.ends_with("subs") || end.text.ends_with("sub")) || nordic_next && is_subtitle_word(end.text))
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Speech,
    Subtitles,
}

/// One word that says both the language and what it is about.
fn glued(text: &str) -> Option<(What, &'static str)> {
    use What::*;
    Some(match text {
        "dkdub" | "dandub" | "dkdubbed" | "dkaudio" | "dktale" => (Speech, "da"),
        "swedub" => (Speech, "sv"),
        "pldub" => (Speech, "pl"),
        "hebdub" => (Speech, "he"),
        "dksub" | "dksubs" | "dansub" | "dansubs" | "danskesub" | "danskesubs" => (Subtitles, "da"),
        "engsub" | "engsubs" | "esub" | "esubs" => (Subtitles, "en"),
        "swesub" | "swesubs" => (Subtitles, "sv"),
        "norsub" | "norsubs" => (Subtitles, "no"),
        "finsub" | "finsubs" => (Subtitles, "fi"),
        "nlsub" | "nlsubs" => (Subtitles, "nl"),
        "vostfr" | "vost" | "subfrench" => (Subtitles, "fr"),
        "multisub" | "multisubs" | "msub" | "msubs" => (Subtitles, "multi"),
        _ => return None,
    })
}

/// "dk tale", "danske undertekster": only together do the words mean anything.
fn danish_pair(words: &[Word], i: usize) -> Option<What> {
    if !matches!(words[i].text, "dk" | "da" | "dan" | "danske" | "dansk") {
        return None;
    }
    match words.get(i + 1)?.text {
        "audio" | "dub" | "dubbed" | "tale" | "lyd" | "stemmer" => Some(What::Speech),
        text if is_subtitle_word(text) => Some(What::Subtitles),
        _ => None,
    }
}

fn is_subtitle_word(text: &str) -> bool {
    matches!(text, "sub" | "subs" | "subbed" | "subtitle" | "subtitles" | "subtitled" | "undertekst" | "undertekster")
}

fn is_nordic(text: &str) -> bool {
    matches!(text, "nordic" | "nordisk" | "nortekst" | "norvid")
}

/// Where in the name languages count.
pub struct Tags {
    /// `Bambi.DANiSH.1942`: the title ends before the language.
    pub title_end: usize,
    runs: Vec<Range<usize>>,
}

impl Tags {
    /// `end` is the year, season or quality that ends the title. `episodic`: a
    /// title of its own may follow it. `quality_end`: it is the quality.
    pub fn find(words: &[Word], end: usize, episodic: bool, quality_end: bool) -> Tags {
        let mut tags = Tags { title_end: end, runs: vec![] };
        // "Film Nordic (2021)": nothing but tags between the language and the end.
        let lower_title = words[..end].iter().any(|w| w.raw.bytes().any(|b| b.is_ascii_lowercase()));
        let scene_case =
            |raw: &str| raw.bytes().skip(1).any(|b| b.is_ascii_uppercase()) && (lower_title || raw.bytes().any(|b| b.is_ascii_lowercase()));
        let article_only = |i: usize| i == 1 && matches!(words[0].text, "the" | "a" | "an");
        for i in (1..end).rev().take_while(|&i| is_tag(&words[i])) {
            let word = &words[i];
            let certain = is_nordic(word.text) || word.text == "dansk" || scene_case(word.raw) || quality_end && !article_only(i);
            let multi = word.raw == "MULTi";
            if certain && (is_nordic(word.text) || multi || language(word).is_some() || glued(word.text).is_some()) {
                tags.title_end = i;
            }
        }
        if tags.title_end < end {
            tags.runs.push(tags.title_end..end);
        }

        let from = |test: &dyn Fn(&Word) -> bool| (end..words.len()).find(|&i| test(&words[i]));
        let technical = match episodic {
            false => end,
            // An SD name goes from the episode's title to its source or codec.
            true => from(&|w| quality::lines(w.text).is_some())
                .or_else(|| from(&|w| quality::is_source_or_codec(w.text)))
                .unwrap_or(words.len()),
        };
        let mut i = end;
        while i < technical {
            let word = &words[i];
            let states =
                is_nordic(word.text) || language(word).is_some() || is_subtitle_word(word.text) || matches!(word.text, "multi" | "dual");
            let pair = danish_pair(words, i).is_some();
            // Nobody writes a title as "DANiSH".
            let scene_spelling = matches!(word.raw, "DANiSH" | "NORDiC");
            if !pair && glued(word.text).is_none() && !scene_spelling && !(states && words.get(i + 1).is_none_or(is_tag)) {
                i += 1;
                continue;
            }
            let start = i;
            i += 1 + pair as usize;
            while i < technical && is_tag(&words[i]) {
                i += 1;
            }
            tags.runs.push(start..i);
        }
        tags.runs.push(technical..words.len());
        tags
    }
}

pub fn read(words: &[Word], tags: &Tags, facts: &mut NameFacts) {
    let mut add = |what: What, code: &str| {
        let list = if what == What::Speech { &mut facts.audio } else { &mut facts.subtitles };
        if !list.iter().any(|c| c == code) {
            list.push(code.into());
        }
    };
    let text = |i: usize| words.get(i).map_or("", |w| w.text);
    let mut speech_named = false;
    for run in &tags.runs {
        // "SUB.ITA.ENG" lists its languages after the word; "ENG.SUBS.ITA"
        // already had one before it.
        let (mut subtitle_list, mut named_before) = (false, false);
        let mut i = run.start;
        while i < run.end {
            let word = &words[i];
            let mut named = true;
            if let Some(what) = danish_pair(words, i) {
                add(what, "da");
                subtitle_list = false;
                speech_named |= what == What::Speech;
                i += 1;
            } else if let Some((what, code)) = glued(word.text) {
                add(what, code);
                speech_named |= what == What::Speech;
            } else if is_disc_region(words, i) {
                named = false;
            } else if let Some(code) = language(word) {
                subtitle_list |= begins_subtitle_list(words, i);
                let subtitles = subtitle_list || is_subtitle_word(text(i + 1));
                add(if subtitles { What::Subtitles } else { What::Speech }, code);
                speech_named |= !subtitles;
            } else if is_subtitle_word(word.text) {
                subtitle_list = !named_before;
                named = false;
            } else {
                subtitle_list = false;
                match word.text {
                    "multi" if is_subtitle_word(text(i + 1)) => add(What::Subtitles, "multi"),
                    "multi" => add(What::Speech, "multi"),
                    "dual" => add(What::Speech, "dual"),
                    // The DL of WEB-DL says nothing about languages.
                    "dl" if speech_named && text(i - 1) != "web" => add(What::Speech, "dual"),
                    "ml" if speech_named && text(i - 1) != "web" => add(What::Speech, "multi"),
                    "nordic" if beside_english(words, i) => facts.nordic_audio = true,
                    nordic if is_nordic(nordic) => facts.nordic = true,
                    _ => named = false,
                }
            }
            named_before = named;
            i += 1;
        }
    }
    facts.nordic &= !facts.nordic_audio;
}

/// NORDiC.ENG promises Nordic speech; `NORDiC.ENG.SUBS` does not.
fn beside_english(words: &[Word], i: usize) -> bool {
    let english = |i: usize| words.get(i).is_some_and(|w| language(w) == Some("en"));
    english(i.wrapping_sub(1)) || english(i + 1) && !words.get(i + 2).is_some_and(|w| is_subtitle_word(w.text))
}
