//! What one choice is, from the measured file first, then the indexer, then
//! the name.
use std::sync::LazyLock;

use regex::Regex;

use crate::model::{Candidate, Kind, Measured, Resolution, Target, Title, Viewer};

/// How sure Danish speech is, worst first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Speech {
    Other,
    Unknown,
    /// NORDiC.ENG, or a Danish title that says nothing.
    Maybe,
    Claimed,
    Measured,
}

/// How sure Danish subtitles are, worst first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Subtitles {
    /// The file or the indexer lists subtitles, and Danish is not among them.
    No,
    /// The name says Danish, the indexer lists others.
    Conflicting,
    Unknown,
    /// Only the name says so.
    Tagged,
    /// Measured, or listed by the indexer.
    Yes,
}

/// Copies that come last, worst last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Unwanted {
    No,
    DolbyVisionOnly,
    ForeignDub,
    ThreeD,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picture {
    /// `2160p`, `1080i`, … or empty.
    pub label: &'static str,
    /// 6 is 4K, 4 is 1080p, 3 is 720p, 0 is unknown.
    pub rank: u8,
}

impl Picture {
    pub fn shown(self) -> &'static str {
        if self.label == "2160p" { "4K" } else { self.label }
    }
}

#[derive(Clone, Debug)]
pub struct Facts {
    pub speech: Speech,
    /// The spoken languages in Danish words, e.g. "Engelsk og tysk tale".
    pub speech_text: String,
    pub subtitles: Subtitles,
    pub unwanted: Unwanted,
    /// The language was read in another episode of the same season pack.
    pub inherited: bool,
    pub picture: Picture,
    pub cam: bool,
    /// `Dolby Vision`, `HDR10+`, `HDR`, `HLG` or empty.
    pub range: &'static str,
    /// 6 Blu-ray remux, 5 Blu-ray, 4 WEB-DL, 3 WEBRip, 2 TV, 1 DVD, 0 unknown.
    pub source: u8,
    /// `Dolby Atmos 7.1`.
    pub sound: String,
    pub sound_rank: u8,
    /// 0 the main card of a fight night, 1 prelims, 2 early prelims.
    pub fight_part: u8,
    /// More than one season in one upload.
    pub several_seasons: bool,
    pub several_episodes: bool,
    /// A whole season worth choosing before a single episode.
    pub good_pack: bool,
}

macro_rules! pattern {
    ($name:ident, $text:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($text).expect("pattern"));
    };
}
// Unlike a bare DANiSH these words cannot be about subtitles, so they count
// even when the indexer lists other languages.
pattern!(
    DANISH_DUB,
    r"(?i)(?:^|[.\s_(\[-])(dkdub|dandub|dk[.\s_-]?dub(?:bed)?|danish[.\s_-]?dub(?:bed)?|dansk[.\s_-]?tale|dk[.\s_-]?tale|danske[.\s_-]stemmer)(?:[.\s_)\]-]|$)"
);
// The tags of a name come after its year, resolution or season.
pattern!(TAGS, r"(?i)(?:^|[.\s_(\[-])(?:(?:19|20)[0-9]{2}|[0-9]{3,4}[pi]|S[0-9]{1,3}(?:E[0-9]{1,4})?)(?:[.\s_)\]-]|$)");
pattern!(SQUEEZED_3D, r"(?i)(?:^|[.\s_(\[-])(?:(?:H|HALF|F|FULL)[.\s_-]?SBS|(?:H|HALF|FULL)[.\s_-]?(?:OU|TAB))(?:[.\s_)\]-]|$)");
pattern!(ATMOS, r"(?i)(?:^|[.\s_-])atmos(?:[.\s_-]|$)");
// 7.1 / 5.1, without reading "2015.1080p" as 5.1.
pattern!(CHANNELS, r"(?:^|[^0-9])([57])[. ]1(?:[^0-9]|$)");
pattern!(FIGHT, r"(?i)^(?:UFC|Bellator|PFL|ONE|BKFC|KSW|Cage[. _-]Warriors)[. _-]");
pattern!(EARLY_PRELIMS, r"(?i)(?:^|[. _-])early[. _-]?prelim");
pattern!(PRELIMS, r"(?i)(?:^|[. _-])prelim(?:s|inary|inaries)?(?:[. _-]|$)");

/// 720p and better: Danish text does not lift a worse picture above these.
pub const WATCHABLE: u8 = 3;

impl Facts {
    pub fn read(viewer: &Viewer, target: &Target, title: &Title, c: &Candidate) -> Facts {
        let named = &c.facts;
        let tracks = tracks(c);
        let speech = speech(title, c);
        let subtitles = subtitles(c);
        let picture = picture(c);
        let source = if named.cam { 0 } else { source_rank(named.source.as_deref().unwrap_or("")) };
        let (sound, sound_rank) = sound(c);
        let name = &c.release.name;
        let fight_part = match name {
            n if !FIGHT.is_match(n) => 0,
            n if EARLY_PRELIMS.is_match(n) => 2,
            n if PRELIMS.is_match(n) => 1,
            _ => 0,
        };
        let several_seasons = named.complete_series || named.seasons.len() > 1;
        let several_episodes = named.episodes.len() > 1;
        let only_dolby_vision = c.measured.as_ref().is_some_and(|m| m.dolby_vision == Some(5));
        let unwanted = if stereo_picture(title, c) {
            Unwanted::ThreeD
        } else if foreign_dub(title, c, speech, subtitles) {
            Unwanted::ForeignDub
        } else if only_dolby_vision && viewer.person.dolby_vision != Some(true) {
            Unwanted::DolbyVisionOnly
        } else {
            Unwanted::No
        };
        Facts {
            speech,
            speech_text: speech_text(c, speech),
            subtitles,
            unwanted,
            // Only the languages are known: they were read in another episode.
            inherited: tracks.is_some_and(|m| m.width == 0) && !c.library && target.kind == Kind::Series,
            picture,
            cam: named.cam,
            range: range(c),
            source,
            sound,
            sound_rank,
            fight_part,
            several_seasons,
            several_episodes,
            good_pack: named.season_pack
                && !(several_seasons || several_episodes || named.partial_season || named.extras)
                && unwanted == Unwanted::No
                && picture.rank >= WATCHABLE,
        }
    }

    /// 2 Danish speech or subtitles, 1 the name hints at it, 0 nothing known.
    pub fn danish(&self) -> u8 {
        match self.subtitles {
            _ if self.speech >= Speech::Claimed => 2,
            Subtitles::Yes => 2,
            Subtitles::Tagged => 1,
            _ => 0,
        }
    }

    pub fn starts_at_once(&self, c: &Candidate) -> bool {
        c.library || c.ready.is_some() && self.unwanted == Unwanted::No
    }
}

/// The measurement when it says something about languages. One that is empty
/// does not say the file lacks Danish.
fn tracks(c: &Candidate) -> Option<&Measured> {
    c.measured.as_ref().filter(|m| m.width > 0 || m.unnamed_audio || !m.audio.is_empty() || !m.subtitles.is_empty())
}

pub(crate) fn has_danish(languages: &[String]) -> bool {
    languages.iter().any(|l| language(l) == "dansk")
}

pub fn speech(title: &Title, c: &Candidate) -> Speech {
    let (reported, named) = (&c.release.audio, &c.facts.audio);
    if let Some(m) = tracks(c) {
        return match m.unnamed_audio || m.audio.iter().all(|l| language(l).is_empty()) {
            _ if has_danish(&m.audio) => Speech::Measured,
            false => Speech::Other,
            // A track does not say its language: then the indexer's own word
            // still counts, but a name tag does not.
            true if has_danish(reported) => Speech::Claimed,
            true => Speech::Unknown,
        };
    }
    let danish = if reported.is_empty() { has_danish(named) } else { has_danish(reported) };
    if danish || DANISH_DUB.is_match(&c.release.name) {
        Speech::Claimed
    } else if c.facts.nordic_audio {
        Speech::Maybe
    } else if reported.iter().chain(named).any(|l| !language(l).is_empty()) {
        Speech::Other
    } else if title.original_language.as_deref().is_some_and(|l| language(l) == "dansk") {
        Speech::Maybe
    } else {
        Speech::Unknown
    }
}

fn subtitles(c: &Candidate) -> Subtitles {
    if let Some(m) = tracks(c) {
        return if has_danish(&m.subtitles) { Subtitles::Yes } else { Subtitles::No };
    }
    let reported = &c.release.subtitles;
    if has_danish(reported) {
        Subtitles::Yes
    } else if has_danish(&c.facts.subtitles) {
        if reported.is_empty() { Subtitles::Tagged } else { Subtitles::Conflicting }
    } else if c.facts.nordic || c.facts.nordic_audio {
        Subtitles::Tagged
    } else if reported.is_empty() {
        Subtitles::Unknown
    } else {
        Subtitles::No
    }
}

/// What the name promises besides the languages it names.
#[derive(Default)]
struct More {
    several: bool,
    dual: bool,
    /// German "DL": the named language plus the original one.
    original: bool,
}

fn more(c: &Candidate) -> More {
    let name = &c.release.name;
    let tags = TAGS.find(name).map_or(name.as_str(), |m| &name[m.start()..]).to_lowercase();
    let words: Vec<&str> = tags.split(|ch: char| ".()[]_- ".contains(ch)).filter(|w| !w.is_empty()).collect();
    let named = c.facts.audio.iter().any(|l| !language(l).is_empty());
    // The "DL" of "WEB-DL" says nothing about languages.
    let after_language = |word: &str| named && words.windows(2).any(|w| w[1] == word && w[0] != "web");
    More {
        several: c.facts.audio.iter().any(|l| l == "multi") || after_language("ml"),
        dual: words.contains(&"dual"),
        original: after_language("dl"),
    }
}

/// The only speech stated is neither Danish, English nor the title's own.
fn foreign_dub(title: &Title, c: &Candidate, speech: Speech, subtitles: Subtitles) -> bool {
    let own = language(title.original_language.as_deref().unwrap_or(""));
    if own.is_empty() || speech != Speech::Other || subtitles >= Subtitles::Tagged {
        return false;
    }
    let foreign = |l: &String| !matches!(language(l), "" | "dansk" | "engelsk") && language(l) != own;
    if let Some(m) = tracks(c) {
        return m.audio.iter().all(foreign);
    }
    let more = more(c);
    !(more.several || more.dual || more.original) && c.release.audio.iter().chain(&c.facts.audio).all(foreign)
}

/// A 3D copy of a film that is not itself named "3D".
fn stereo_picture(title: &Title, c: &Candidate) -> bool {
    let names = [Some(&title.name), title.original_name.as_ref(), title.english_name.as_ref()];
    let called_3d = names.into_iter().flatten().any(|n| n.to_lowercase().replace('-', "").contains("3d"));
    c.facts.three_d && (!called_3d || SQUEEZED_3D.is_match(&c.release.name))
}

fn speech_text(c: &Candidate, speech: Speech) -> String {
    if speech >= Speech::Claimed {
        return "Dansk tale".into();
    }
    let measured = tracks(c);
    if measured.is_none() && c.facts.nordic_audio && c.release.audio.is_empty() {
        return "Engelsk og måske dansk tale".into();
    }
    let (stated, more) = match measured {
        Some(m) if !m.audio.is_empty() => (&m.audio, More::default()),
        // The file was read: the name's languages no longer count.
        Some(_) => (&c.release.audio, More::default()),
        None if c.release.audio.is_empty() => (&c.facts.audio, more(c)),
        None => (&c.release.audio, more(c)),
    };
    let mut names: Vec<&str> = Vec::new();
    for name in stated.iter().map(|l| language(l)) {
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    let first = names.first().map(|n| capital(n)).unwrap_or_default();
    let text = match names.len() {
        0 if more.several => "Flere sprog".into(),
        0 if more.dual => "To sprog".into(),
        0 => String::new(),
        1 if more.several => format!("{first} tale (+ flere sprog)"),
        1 if more.original => format!("{first} tale + originalsprog"),
        1 => format!("{first} tale"),
        2 => format!("{first} og {} tale", names[1]),
        n => format!("{first} tale (+{} sprog)", n - 1),
    };
    // One more track, which does not say what it speaks.
    if matches!(names.len(), 1 | 2) && measured.is_some_and(|m| m.unnamed_audio) { text + " (+ ukendt sprog)" } else { text }
}

fn capital(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The measurement when the picture was read (old library files lack it).
fn seen(c: &Candidate) -> Option<&Measured> {
    c.measured.as_ref().filter(|m| m.width > 0)
}

pub fn picture(c: &Candidate) -> Picture {
    let name = c.release.name.to_lowercase();
    let has = |tag: &str| name.contains(tag);
    let label = if let Some(m) = seen(c) {
        // By width as well: a 3840x1600 widescreen film is 4K.
        match (m.width, m.height) {
            (3200.., _) | (_, 2000..) => "2160p",
            (2200.., _) | (_, 1300..) => "1440p",
            (1700.., _) | (_, 1000..) => "1080p",
            (1100.., _) | (_, 700..) => "720p",
            (700.., _) | (_, 540..) => "576p",
            _ => "480p",
        }
    } else {
        match c.facts.resolution {
            Resolution::P2160 => "2160p",
            _ if has("1440p") => "1440p",
            // Danish TV recordings.
            _ if has("1080i") && !has("1080p") => "1080i",
            Resolution::P1080 => "1080p",
            Resolution::P720 => "720p",
            _ if has("576p") => "576p",
            _ if has("480p") => "480p",
            Resolution::Sd => "SD",
            Resolution::Unknown => "",
        }
    };
    let rank = match label {
        // A cinema recording never outranks a real copy, whatever it claims.
        _ if c.facts.cam => 0,
        "2160p" => 6,
        "1440p" => 5,
        "1080p" => 4,
        "1080i" | "720p" => 3,
        "576p" => 2,
        "480p" | "SD" => 1,
        _ => 0,
    };
    Picture { label, rank }
}

/// Dolby Vision nearly always carries HDR10 too, so only the best is named.
fn range(c: &Candidate) -> &'static str {
    let (dv, plus, hdr, hlg) = match seen(c) {
        // HDR10+ is easily missed when measuring, so there the name still counts.
        Some(m) => (m.dolby_vision.is_some(), m.hdr10_plus || m.hdr10 && c.facts.hdr10_plus, m.hdr10, m.hlg),
        None => (c.facts.dolby_vision, c.facts.hdr10_plus, c.facts.hdr10, c.facts.hlg),
    };
    match () {
        _ if dv => "Dolby Vision",
        _ if plus => "HDR10+",
        _ if hdr => "HDR",
        _ if hlg => "HLG",
        _ => "",
    }
}

fn source_rank(source: &str) -> u8 {
    let source = source.to_lowercase().replace(['-', ' ', '.', '_'], "");
    let is = |words: &[&str]| words.iter().any(|w| source.contains(w));
    match () {
        _ if is(&["remux"]) => 6,
        _ if is(&["bluray", "bdrip", "brrip"]) => 5,
        _ if is(&["webrip", "hdrip"]) => 3,
        _ if is(&["web"]) => 4,
        _ if is(&["hdtv", "pdtv", "dsr"]) => 2,
        _ if is(&["dvd"]) => 1,
        _ => 0,
    }
}

/// The main track in plain words, and how good it is.
fn sound(c: &Candidate) -> (String, u8) {
    let name = c.release.name.to_lowercase();
    let measured = c.measured.as_ref();
    let plain = |format: Option<&str>| format.unwrap_or("").to_lowercase().replace(['-', '.', '_', ' '], "");
    let (read, named) = (plain(measured.and_then(|m| m.audio_format.as_deref())), plain(c.facts.audio_format.as_deref()));
    // The file's codec is only "dts", "eac3" or "truehd"; which kind of DTS, and
    // whether it carries Atmos, is for the name to say.
    let same_family = read.is_empty() || read == "dts" && named.starts_with("dts");
    let may_be_atmos = ["", "eac3", "truehd"].contains(&read.as_str());
    let format = if same_family { &named } else { &read };
    let is = |words: &[&str]| words.iter().any(|w| format.contains(w));
    let (codec, rank) = match () {
        _ if is(&["truehd"]) => ("Dolby TrueHD", 7),
        _ if is(&["dts:x", "dtsx"]) => ("DTS:X", 8),
        _ if is(&["dtshdma"]) => ("DTS-HD", 7),
        _ if is(&["dtshd"]) => ("DTS-HD", 6),
        _ if is(&["eac3", "ddp", "dd+", "digital+", "digitalplus"]) => ("Dolby Digital+", 4),
        _ if is(&["dts"]) => ("DTS", 5),
        _ if is(&["ac3", "dd", "dolbydigital"]) => ("Dolby Digital", 3),
        _ if is(&["flac"]) => ("FLAC", 6),
        _ if is(&["pcm"]) => ("PCM", 5),
        _ if is(&["aac"]) => ("AAC", 2),
        _ if is(&["opus"]) => ("Opus", 2),
        _ if is(&["mp3"]) => ("MP3", 0),
        _ => ("", 0),
    };
    let (codec, rank) = match is(&["atmos"]) || may_be_atmos && (named.contains("atmos") || ATMOS.is_match(&name)) {
        true => ("Dolby Atmos", if rank == 7 { 8 } else { rank.max(6) }),
        false => (codec, rank),
    };
    let layout = |channels: Option<u8>| match channels {
        Some(1) => "1.0",
        Some(2) => "2.0",
        Some(6) => "5.1",
        Some(8) => "7.1",
        _ => "",
    };
    let channels = match measured.and_then(|m| m.audio_channels) {
        Some(read) => layout(Some(read)),
        None if name.contains("7.1.4") => "7.1.4",
        None => {
            let layouts: Vec<&str> = CHANNELS.captures_iter(&name).filter_map(|m| m.get(1)).map(|m| m.as_str()).collect();
            // The indexer may count another track than the one the name is about.
            let told = plain(c.release.audio_format.as_deref());
            let same_track = told.is_empty() || named == "atmos" || told.get(..3) == named.get(..3);
            match () {
                _ if layouts.contains(&"7") => "7.1",
                _ if layouts.contains(&"5") => "5.1",
                _ if same_track => layout(c.release.audio_channels),
                _ => "",
            }
        }
    };
    let text = match (codec, channels) {
        ("", "2.0") => "Stereo".into(),
        (codec, "2.0") => format!("{codec} stereo"),
        ("", "") => String::new(),
        ("", channels) => format!("{channels} lyd"),
        (codec, channels) => format!("{codec} {channels}").trim_end().into(),
    };
    let more = match channels {
        "7.1.4" => 3,
        "7.1" => 2,
        "5.1" => 1,
        _ => 0,
    };
    (text, rank + more)
}

/// The Danish name of a language code; empty when it is no known language.
fn language(code: &str) -> &'static str {
    let code = code.trim().to_lowercase();
    match code.split(['-', '_']).next().unwrap_or("") {
        "da" | "dan" => "dansk",
        "en" | "eng" => "engelsk",
        "sv" | "swe" => "svensk",
        "no" | "nb" | "nn" | "nor" | "nob" | "nno" => "norsk",
        "fi" | "fin" => "finsk",
        "is" | "ice" | "isl" => "islandsk",
        "de" | "ger" | "deu" => "tysk",
        "fr" | "fre" | "fra" => "fransk",
        "es" | "spa" => "spansk",
        "it" | "ita" => "italiensk",
        "nl" | "dut" | "nld" => "hollandsk",
        "pt" | "por" => "portugisisk",
        "pl" | "pol" => "polsk",
        "cs" | "cze" | "ces" => "tjekkisk",
        "sk" | "slo" | "slk" => "slovakisk",
        "hu" | "hun" => "ungarsk",
        "ro" | "rum" | "ron" => "rumænsk",
        "bg" | "bul" => "bulgarsk",
        "el" | "gre" | "ell" => "græsk",
        "tr" | "tur" => "tyrkisk",
        "ru" | "rus" => "russisk",
        "uk" | "ukr" => "ukrainsk",
        "hr" | "hrv" => "kroatisk",
        "sr" | "srp" => "serbisk",
        "sl" | "slv" => "slovensk",
        "bs" | "bos" => "bosnisk",
        "mk" | "mac" | "mkd" => "makedonsk",
        "sq" | "alb" | "sqi" => "albansk",
        "et" | "est" | "ekk" => "estisk",
        "lv" | "lav" | "lvs" => "lettisk",
        "lt" | "lit" => "litauisk",
        "ca" | "cat" => "catalansk",
        "he" | "heb" => "hebraisk",
        "ar" | "ara" => "arabisk",
        "fa" | "per" | "fas" => "persisk",
        "hi" | "hin" => "hindi",
        "bn" | "ben" => "bengali",
        "ta" | "tam" => "tamilsk",
        "te" | "tel" => "telugu",
        "ja" | "jpn" => "japansk",
        "ko" | "kor" => "koreansk",
        "zh" | "cn" | "chi" | "zho" | "cmn" | "yue" => "kinesisk",
        "th" | "tha" => "thai",
        "vi" | "vie" => "vietnamesisk",
        "id" | "ind" => "indonesisk",
        "ms" | "may" | "msa" => "malajisk",
        "af" | "afr" => "afrikaans",
        _ => "",
    }
}
