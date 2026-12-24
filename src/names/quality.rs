//! Picture, sound and source.
use super::{Word, languages::is_tag};
use crate::model::{NameFacts, Resolution};

/// The words from `i` on, "" past the end.
fn at<'a>(words: &[Word<'a>], i: usize) -> [&'a str; 3] {
    [i, i + 1, i + 2].map(|i| words.get(i).map_or("", |w| w.text))
}

/// `2160p`, `1080i50` and `1920x1080`: the lines, and whether they are interlaced.
pub fn lines(text: &str) -> Option<(u16, bool)> {
    // "m1080p", a small encode.
    let text = text.strip_prefix('m').unwrap_or(text);
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let (number, rest) = text.split_at(digits);
    if !(3..=4).contains(&digits) {
        return None;
    }
    let kind = rest.chars().next()?;
    let after = &rest[kind.len_utf8()..];
    let number_of = |digits: std::ops::RangeInclusive<usize>| digits.contains(&after.len()) && after.bytes().all(|b| b.is_ascii_digit());
    match kind {
        'p' | 'i' if number_of(0..=3) => Some((number.parse().ok()?, kind == 'i')),
        'x' if number_of(3..=4) => Some((after.parse().ok()?, false)),
        _ => None,
    }
}

pub fn is_source_or_codec(text: &str) -> bool {
    video_codec([text, "", ""]).is_some() || names_source(text) || matches!(text, "2160" | "1080" | "4k" | "uhd" | "web" | "pdtv" | "dsr")
}

/// Also glued to its neighbours: `HDTVMux`, `10biWEBRip`, `UHDBluRay`.
fn names_source(text: &str) -> bool {
    ["bluray", "remux", "bdrip", "brrip", "webrip", "webdl", "hdtv", "dvdrip", "dvbrip"].iter().any(|source| text.contains(source))
        && text != "uhdtv"
        || matches!(text, "webmux" | "dlmux" | "bdmux" | "dvdmux")
}

/// Words no title has: the title ends before them at the latest.
pub fn starts_tags(words: &[Word], i: usize) -> bool {
    let [word, next, _] = at(words, i);
    lines(word).is_some()
        || names_source(word)
        || word == "10bit"
        || matches!((word, next), ("blu", "ray") | ("web", "dl" | "rip"))
        || word != "avc" && video_codec([word, next, ""]).is_some()
        || is_cinema(word, next)
}

/// Words that could be part of a title, but not in a name without a year.
pub fn starts_tags_without_year(words: &[Word], i: usize) -> bool {
    let [word, next, _] = at(words, i);
    let cinema = matches!(word, "cam" | "ts" | "scr" | "screener") && lines(next).is_none();
    let tag = cinema
        || matches!(
            word,
            "4k" | "uhd" | "web" | "dvd" | "bd25" | "bd50" | "repack" | "proper" | "amzn" | "dsnp" | "hmax" | "atvp" | "dvdr"
        );
    let sound = ["dts", "truehd", "ddp", "eac3", "ac3", "aac", "flac"].iter().any(|codec| word.starts_with(codec));
    (tag || sound || word.starts_with("hdr")) && words.get(i + 1).is_none_or(is_tag)
        || word == "complete" && matches!(next, "bluray" | "uhd")
}

/// A tag with a dash in it: the "DL" of WEB-DL is no group.
pub fn is_pair(word: &str, next: &str) -> bool {
    matches!((word, next), ("web", "dl") | ("blu", "ray") | ("web" | "br" | "dvd" | "bd" | "hd", "rip") | ("h" | "x", "264" | "265"))
        || is_cinema(word, next) && !is_cinema(word, "")
}

fn video_codec([word, next, _]: [&str; 3]) -> Option<&'static str> {
    let text = if matches!(word, "h" | "x") { next } else { word.strip_prefix(['h', 'x']).unwrap_or("") };
    Some(match (word, next) {
        _ if text.starts_with("265") => "HEVC",
        _ if text.starts_with("264") => "AVC",
        ("hevc", _) => "HEVC",
        ("avc", _) => "AVC",
        ("av1", _) => "AV1",
        ("xvid" | "divx", _) => "XviD",
        ("mpeg2", _) | ("mpeg", "2") => "MPEG2",
        ("vc1", _) | ("vc", "1") => "VC1",
        _ => return None,
    })
}

/// A film recorded in a cinema or leaked before release.
fn is_cinema(word: &str, next: &str) -> bool {
    let copies = ["cam", "camrip", "ts", "tsrip", "tc"];
    let screener = |text: &str| matches!(text, "scr" | "screener");
    matches!(word, "camrip" | "tsrip" | "telesync" | "telecine" | "predvd" | "predvdrip" | "pdvd" | "pdvdrip")
        || word.strip_prefix("hd").or_else(|| word.strip_prefix("hq")).is_some_and(|rest| copies.contains(&rest))
        || matches!(word, "hd" | "hq") && copies.contains(&next)
        || ["dvd", "bd", "web", "hd"]
            .iter()
            .any(|medium| word.strip_prefix(medium).is_some_and(screener) || word == *medium && next == "scr")
        || matches!((word, next), ("ts", "ld" | "md" | "line") | ("tele", "sync"))
}

pub fn read(words: &[Word], end: usize, episodic: bool, has_seasons: bool, video_file: bool, facts: &mut NameFacts) {
    let after = || (end.max(1)..words.len()).map(|i| (i, at(words, i)));
    facts.resolution = resolution(words, end);
    facts.codec = after().find_map(|(_, found)| video_codec(found)).map(Into::into);
    for (_, [word, next, _]) in after() {
        // "DV+HDR10" is one word, and so is "DVHDR".
        for part in word.split('+') {
            let hdr = part.strip_prefix("dv").unwrap_or(part);
            facts.hdr10 |= hdr.starts_with("hdr") && !hdr.starts_with("hdri") && !hdr.starts_with("hdre");
            facts.dolby_vision |= matches!(part, "dv" | "dovi" | "dolbyvision") || hdr.len() < part.len() && hdr.starts_with("hdr");
            facts.hlg |= part == "hlg";
        }
        facts.dolby_vision |= (word, next) == ("dolby", "vision");
        facts.hdr10_plus |= word.ends_with("hdr10+")
            || word.ends_with("hdr10p")
            || word.ends_with("hdr10plus")
            || matches!((word, next), ("hdr10" | "hdr", "plus"));
    }
    facts.audio_format = audio_format(words, end.max(1)).map(Into::into);
    facts.three_d = three_d(words, end, episodic);
    // Episodes are not shown in cinemas: "S03E04.Cam.and.Mitchell".
    facts.cam = !has_seasons && cinema_copy(words, end);
    facts.source = if facts.cam {
        Some("CAM".into())
    } else if untouched_disc(words, end, video_file) {
        Some("Disc".into())
    } else {
        source(words, end).map(Into::into)
    };
}

fn resolution(words: &[Word], end: usize) -> Resolution {
    let stated = words.iter().skip(1).find_map(|w| lines(w.text));
    // Cropped sizes such as 1920x800 are rare; the width is not looked at.
    match stated {
        Some((1500.., _)) => return Resolution::P2160,
        Some((900.., false)) => return Resolution::P1080,
        // 1080i is TV: half the lines at a time, below 1080p.
        Some((700.., _)) => return Resolution::P720,
        Some(_) => return Resolution::Sd,
        None => {}
    }
    // "1080p.UHD.BluRay" is made from a UHD disc, so these come last.
    let alias = words.iter().enumerate().skip(1).find_map(|(i, w)| match w.text {
        "4k" | "4klight" | "uhd" | "uhdbd" => Some(Resolution::P2160),
        "2160" if i > end => Some(Resolution::P2160),
        "1080" if i > end => Some(Resolution::P1080),
        "720" if i > end => Some(Resolution::P720),
        _ => None,
    });
    alias.unwrap_or_default()
}

/// The best source named, because a remux is often also called BluRay.
fn source(words: &[Word], end: usize) -> Option<&'static str> {
    let labels = ["Remux", "BluRay", "WEB-DL", "WEBRip", "HDTV", "DVD", "WEB-DL"];
    let rank = |i: usize| {
        let [word, next, _] = at(words, i);
        // An episode may be called "Web of Lies".
        let tag_follows = words.get(i + 1).is_none_or(is_tag);
        Some(match word {
            _ if word.contains("remux") => 0,
            _ if ["bluray", "bdrip", "brrip"].iter().any(|disc| word.contains(disc)) => 1,
            "uhdbd" | "bdmux" => 1,
            "blu" if next.starts_with("ray") => 1,
            "br" if next == "rip" => 1,
            "bd" if tag_follows => 1,
            _ if word.contains("webdl") => 2,
            "webmux" | "dlmux" | "webhd" | "amazonhd" | "netflixhd" | "netflixuhd" | "ituneshd" | "itunesuhd" | "disneyhd" => 2,
            // Also WEB-DLRip and WEB-DLMux.
            "web" if next.starts_with("dl") => 2,
            _ if word.contains("webrip") || word.starts_with("hdrip") => 3,
            "webhdrip" => 3,
            "web" | "hd" if next == "rip" => 3,
            _ if word.contains("hdtv") || word.contains("dvbrip") => 4,
            "pdtv" | "dsr" | "dtv" | "sdtv" | "tvrip" | "satrip" => 4,
            "dvd" if tag_follows => 5,
            _ if word.contains("dvdrip") => 5,
            "dvdmux" | "dvdr" | "dvd5" | "dvd9" => 5,
            "web" if tag_follows || words[i].raw == "WEB" => 6,
            _ => return None,
        })
    };
    (end.max(1)..words.len()).filter_map(rank).min().map(|best: usize| labels[best])
}

/// A Blu-ray or DVD as it came: a folder of streams or an image, never one
/// file a player can open.
fn untouched_disc(words: &[Word], end: usize, video_file: bool) -> bool {
    let mut bluray = false;
    let (mut encoded, mut disc, mut disc_codec, mut uhd) = (video_file, false, false, false);
    for i in 1..words.len() {
        let found @ [word, next, third] = at(words, i);
        let is_bluray = |a: &str, b: &str| a == "bluray" || (a, b) == ("blu", "ray");
        if matches!(word, "bdmv" | "video_ts" | "bd25" | "bd50" | "bd66" | "bd100" | "dvd5" | "dvd9" | "iso")
            || (word, next) == ("video", "ts")
            || word == "complete" && (is_bluray(next, third) || next == "uhd" && is_bluray(third, at(words, i + 3)[0]))
        {
            return true;
        }
        if i < end {
            continue;
        }
        encoded |= matches!(word, "encode" | "av1" | "xvid" | "divx" | "mkv" | "mp4")
            || word.starts_with("remux")
            || word.ends_with("rip")
            || !matches!(word, "avc" | "hevc") && matches!(video_codec(found), Some("AVC" | "HEVC"));
        // Discs are called "Blu-ray", encodes "BluRay".
        disc |= matches!(word, "untouched" | "dvdr") || matches!((word, next), ("blu", "ray") | ("dvd", "r")) && words[i + 1].dash;
        bluray |= is_bluray(word, next);
        // Encodes are often named "BluRay.HEVC", so HEVC is only a disc's in UHD.
        uhd |= word == "uhd";
        disc_codec |= matches!(word, "avc" | "mpeg2" | "mvc") || (word, next) == ("mpeg", "2") || uhd && word == "hevc";
    }
    !encoded && (disc || bluray && disc_codec)
}

fn cinema_copy(words: &[Word], end: usize) -> bool {
    let retail = || {
        (1..words.len()).any(|i| {
            matches!(at(words, i), ["bluray" | "bdrip" | "brrip" | "dvdrip" | "hdtv", ..] | ["blu", "ray", _])
                || words[i].text.contains("web")
                || words[i].text.contains("remux")
        })
    };
    (1..words.len()).any(|i| {
        let [word, next, _] = at(words, i);
        // The short words are only tags after the title: "Cam.2018" is a film.
        // TC is also a theatrical cut, and TS the file format.
        is_cinema(word, next)
            || i >= end
                && !matches!(words[i - 1].text, "video" | "mpeg")
                && (matches!(word, "cam" | "ts" | "scr" | "screener") || word == "tc" && !retail())
    })
}

/// Also true for a film named "… 3D": only its title tells the difference.
fn three_d(words: &[Word], end: usize, episodic: bool) -> bool {
    (1..words.len()).any(|i| {
        let [word, next, _] = at(words, i);
        match word {
            // Auro-3D is sound.
            "3d" => words[i - 1].text != "auro" && (!episodic || i > end && words.get(i + 1).is_none_or(is_tag)),
            "hsbs" | "halfsbs" | "fsbs" | "fullsbs" | "hou" | "halfou" | "fullou" | "htab" | "halftab" | "fulltab" => true,
            // SBS alone is a broadcaster.
            "h" | "half" | "f" | "full" => next == "sbs" || word != "f" && matches!(next, "ou" | "tab"),
            _ => false,
        }
    })
}

/// The best format named: a name may list the main track and a smaller one.
fn audio_format(words: &[Word], from: usize) -> Option<&'static str> {
    let labels =
        ["TrueHD Atmos", "DTS:X", "TrueHD", "DTS-HD MA", "DTS-HD", "FLAC", "PCM", "EAC3 Atmos", "EAC3", "DTS", "AC3", "Opus", "AAC", "MP3"];
    // MA, MA5 (from "MA5.1"), but not "Mandarin".
    let ma = |text: &str| text.strip_prefix("ma").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
    // Glued to the word before it: `BluRayDts-HDMa5.1`. HDTS is a cinema copy.
    let is_dts = |text: &str| text.ends_with("dts") && !is_cinema(text, "");
    let mut atmos = false;
    let mut best = labels.len();
    for i in from..words.len() {
        let found @ [word, next, third] = at(words, i);
        let starts = |list: &[&str]| list.iter().any(|t| word.starts_with(t));
        atmos |= word.contains("atmos") || word.starts_with("ddpa");
        let rank = match found {
            _ if word.contains("truehd") || word == "true" && next.starts_with("hd") => 2,
            _ if starts(&["dtsx"]) || (word, next) == ("dts", "x") => 1,
            _ if starts(&["dtshdma", "dtsma"]) => 3,
            ["dtshd", ..] if ma(next) => 3,
            [dts, ..] if is_dts(dts) && (next.starts_with("hdma") || ma(next) || next == "hd" && ma(third)) => 3,
            _ if starts(&["dtshd"]) || is_dts(word) && next.starts_with("hd") && !next.starts_with("hdtv") => 4,
            _ if starts(&["flac"]) => 5,
            _ if starts(&["pcm", "lpcm"]) => 6,
            _ if starts(&["eac3", "ddp", "dd+"]) || matches!(found, ["e", "ac3", _] | ["e", "ac", "3"] | ["dolby", "digital", "plus"]) => 8,
            _ if starts(&["dts"]) || is_dts(word) => 9,
            ["ac", "3", _] | ["dolby", "digital", _] => 10,
            _ if starts(&["ac3"]) || word.strip_prefix("dd").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())) => 10,
            _ if starts(&["opus"]) => 11,
            _ if starts(&["aac"]) || matches!(word, "heaac" | "qaac" | "faac") => 12,
            ["mp3", ..] => 13,
            _ => continue,
        };
        best = best.min(rank);
    }
    match best {
        2 if atmos => Some(labels[0]),
        8 if atmos => Some(labels[7]),
        3.. if atmos => Some("Atmos"),
        _ => labels.get(best).copied(),
    }
}
