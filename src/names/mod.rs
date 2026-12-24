//! Reads a release name. Pure: no network, no database.
//!
//! The name is split into words once; the season, the quality and the
//! languages are then read from those words.
mod episodes;
mod languages;
mod quality;
#[cfg(test)]
mod tests;
mod title;

use std::sync::LazyLock;

use chrono::{Datelike, NaiveDate};
use regex::Regex;

use crate::model::NameFacts;
pub use title::title_key;

/// Years above this are part of a title (`Blade Runner 2049`).
const LAST_YEAR: u16 = 2040;

/// One word of a name. `text` is lower case.
struct Word<'a> {
    text: &'a str,
    raw: &'a str,
    start: usize,
    /// A dash stands before it.
    dash: bool,
}

/// Reads what a release name claims.
///
/// - At most one of `season_pack`, `complete_series`, `partial_season` and
///   `extras` is set. `S01E01-E10` lists its episodes and is no `season_pack`,
///   because the name does not say how long the season is. `S01-S05` gives five
///   seasons and `complete_series`.
/// - A date (`2026.11.21`) gives `air_date` and no `year`.
/// - MULTi and the German ML ("and more") give `multi` in `audio`. DUAL and the
///   German DL ("and the original language") give `dual`.
/// - `DANiSH` alone is Danish speech, `DANiSH.SUBS` and `DKsubs` subtitles.
/// - `source` is `Disc` for an untouched disc image, which no player opens.
pub fn parse(name: &str) -> NameFacts {
    let name = title::unescape(name.trim());
    let (name, extension) = without_extension(&name);
    let name = REPOST.replace(name, "");
    let (name, inner_extension) = without_extension(&name);
    let lower = name.to_ascii_lowercase();
    let mut words = split(name, &lower);
    let mut facts = NameFacts::default();

    let scope = episodes::find(&lower);
    let mut date = air_date(&lower);
    let index_at = |words: &[Word], at: usize| words.iter().position(|w| w.start >= at).unwrap_or(words.len());
    let first_quality = (1..words.len()).find(|&i| quality::starts_tags(&words, i));
    let mut end = first_quality.unwrap_or(words.len());
    if let Some(scope) = &scope {
        end = end.min(index_at(&words, scope.start));
    }
    if let Some((_, at)) = &date {
        end = end.min(index_at(&words, *at));
    }

    // `Film.2025.2160p.BluRay.2025-06-29` and `Film (1995) - 2023-12-22`: the
    // day of the upload, not of a broadcast.
    if let Some((day, at)) = &date
        && scope.is_none()
        && let Some((Some(year), _)) = year(&words, end)
        && (year != day.year() as u16 || first_quality.is_some_and(|q| words[q].start < *at))
    {
        date = None;
    }

    // The year is the last one before the season and the quality.
    let mut dated_or_season = scope.is_some() || date.is_some();
    match year(&words, end) {
        Some((year, at)) => (facts.year, end) = (year, at),
        None if !dated_or_season => {
            facts.year = (end + 1..words.len()).find_map(|i| year_of(&words[i]));
            end = (1..end).find(|&i| quality::starts_tags_without_year(&words, i)).unwrap_or(end);
        }
        None => {}
    }
    // `Film.2010.x264-S4`: a group, not a season.
    // The final "-S04E05" in a filename is an episode, even after the quality.
    // Keep accepting group names such as "-S4" when there is no episode.
    let group = group(name, &words, end)
        .filter(|_| !scope.as_ref().is_some_and(|s| !s.episodes.is_empty() && words.last().is_some_and(|w| w.start == s.start)));
    if let Some(scope) = scope {
        if group.is_some() && words.last().is_some_and(|w| w.start <= scope.start) && end + 2 < words.len() {
            dated_or_season = date.is_some();
        } else {
            facts.seasons = scope.seasons;
            facts.episodes = scope.episodes;
            facts.season_pack = scope.season_pack;
            facts.complete_series = scope.complete_series;
            facts.partial_season = scope.partial_season;
            facts.extras = scope.extras;
        }
    } else if facts.year.is_some()
        && words.get(end + 1).is_some_and(|w| matches!(w.text, "extras" | "bonus" | "featurette" | "featurettes"))
    {
        facts.extras = true;
    }
    facts.air_date = date.map(|(date, _)| date.format("%Y-%m-%d").to_string());
    if group.is_some() {
        let group = words.pop();
        // Uploads by NorTekst and NorViD carry Nordic subtitles.
        facts.nordic = group.is_some_and(|w| matches!(w.text, "nortekst" | "norvid"));
    }
    facts.group = group;

    let tags = languages::Tags::find(&words, end, dated_or_season, facts.year.is_none() && !dated_or_season);
    languages::read(&words, &tags, &mut facts);
    let video_file = [extension, inner_extension].iter().any(|e| matches!(*e, "mkv" | "mp4" | "avi" | "m4v"));
    quality::read(&words, end, dated_or_season, !facts.seasons.is_empty(), video_file, &mut facts);

    let title_end = words.get(tags.title_end).map_or(name.len(), |w| w.start);
    facts.title = title_key(without_leading_group(&name[..title_end]));
    facts
}

/// The name in the form used to recognise the same upload at two indexers:
/// they differ in dots, spaces, case and a file extension.
pub fn same_upload_key(name: &str) -> String {
    let name = title::unescape(name.trim());
    let (name, _) = without_extension(&name);
    let key: String = name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
    // Never the same empty key for two unreadable names.
    if key.is_empty() { name.to_string() } else { key }
}

/// Added by whoever posted the upload again; it hides the real group.
static REPOST: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(?:-\[n-z-b\]|-xpost|-obfuscated|-postbot|-asrequested|-scrambled)+$").unwrap());

fn without_extension(name: &str) -> (&str, &'static str) {
    let Some((rest, ending)) = name.rsplit_once('.') else { return (name, "") };
    for extension in ["mkv", "mp4", "avi", "m4v", "nzb"] {
        if ending.eq_ignore_ascii_case(extension) {
            return (rest, extension);
        }
    }
    // `.TS` is also a film recorded in a cinema: `Film.2024.TS`.
    let after_year = rest.len() >= 4 && rest.is_char_boundary(rest.len() - 4) && rest[rest.len() - 4..].bytes().all(|b| b.is_ascii_digit());
    if ending == "ts" && !after_year { (rest, "ts") } else { (name, "") }
}

/// `[Moxie] Black Rock Shooter`: the group stands first. `[REC] 2` is a film.
fn without_leading_group(title: &str) -> &str {
    let rest = title.strip_prefix('[').and_then(|t| t.split_once("] ")).map_or("", |(_, rest)| rest);
    if rest.chars().any(char::is_alphabetic) { rest } else { title }
}

/// `1080pWEBRip`, `SWESUB1080p`: somebody forgot the dot. `m1080p` and
/// `1080i50` are whole words.
static GLUED_LINES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:|.*[^m]|.+m)((?:2160|1080|720|576|540|480)[pi])(?:\D|10bit|$)").unwrap());

fn split<'a>(raw: &'a str, lower: &'a str) -> Vec<Word<'a>> {
    let separator = |c: char| c.is_whitespace() || "._-()[]{},;:/|\"".contains(c);
    let mut words = Vec::with_capacity(24);
    let (mut start, mut dash) = (None, false);
    for (at, c) in lower.char_indices().chain([(lower.len(), ' ')]) {
        match (separator(c), start) {
            (false, None) => start = Some(at),
            (true, Some(from)) => {
                let mut cut = |from: usize, to: usize| {
                    if from < to {
                        words.push(Word { text: &lower[from..to], raw: &raw[from..to], start: from, dash });
                        dash = false;
                    }
                };
                match GLUED_LINES.captures(&lower[from..at]).and_then(|c| c.get(1)) {
                    Some(lines) => {
                        cut(from, from + lines.start());
                        cut(from + lines.start(), from + lines.end());
                        cut(from + lines.end(), at);
                    }
                    None => cut(from, at),
                }
                (start, dash) = (None, c == '-');
            }
            (true, None) => dash |= c == '-',
            (false, Some(_)) => {}
        }
    }
    words
}

fn year_of(word: &Word) -> Option<u16> {
    let year = word.text.parse().ok().filter(|_| word.text.len() == 4)?;
    (1888..=LAST_YEAR).contains(&year).then_some(year)
}

/// The release year among the words before `end`, and its place. A box set's
/// span (`1995-2019`) has a place but no year: it is not one film.
fn year(words: &[Word], end: usize) -> Option<(Option<u16>, usize)> {
    let mut found = (1..end).rev().filter_map(|i| Some((year_of(&words[i])?, i)));
    let (mut year, mut at) = found.next()?;
    for (earlier, i) in found {
        if i + 1 == at {
            if words[at].dash {
                // `(1995-1996)`: in cinemas and on disc.
                return Some(((earlier..=earlier + 1).contains(&year).then_some(earlier), i));
            }
            break; // `Blade.Runner.2049.2017`, `2012.2009`
        }
        // `1995.Directors.Cut.2007`: the second is the edition's.
        if words[i + 1..at].iter().all(languages::is_tag) {
            (year, at) = (earlier, i);
        }
    }
    Some((Some(year), at))
}

/// The one date a broadcast is named by, and where it stands.
fn air_date(lower: &str) -> Option<(NaiveDate, usize)> {
    static YEAR_FIRST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|[^0-9a-z])((?:19|20)\d{2})[._ -](\d{2})[._ -](\d{2})(?:[^0-9a-z]|$)").unwrap());
    static DAY_FIRST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|[^0-9a-z])(\d{2})[._ -](\d{2})[._ -]((?:19|20)\d{2})(?:[^0-9a-z]|$)").unwrap());
    let number = |c: &regex::Captures, i: usize| c[i].parse::<u32>().unwrap_or(0);
    let mut dates = YEAR_FIRST
        .captures_iter(lower)
        .filter_map(|c| Some((NaiveDate::from_ymd_opt(number(&c, 1) as i32, number(&c, 2), number(&c, 3))?, c.get(1)?.start())));
    if let Some(first) = dates.next() {
        return dates.all(|other| other.0 == first.0).then_some(first);
    }
    DAY_FIRST.captures(lower).and_then(|c| {
        let (year, a, b) = (number(&c, 3) as i32, number(&c, 1), number(&c, 2));
        // The American order only when the Danish one is impossible.
        let date = NaiveDate::from_ymd_opt(year, b, a).or_else(|| NaiveDate::from_ymd_opt(year, a, b))?;
        Some((date, c.get(1)?.start()))
    })
}

/// The group that made the upload: the last word, after a dash.
fn group(name: &str, words: &[Word], end: usize) -> Option<String> {
    let last = words.last()?;
    let ends_name = last.start + last.raw.len() == name.len();
    if !ends_name || !last.dash || words.len() < 2 || words.len() - 1 <= end {
        return None;
    }
    let valid =
        last.text.len() <= 24 && last.text.bytes().all(|b| b.is_ascii_alphanumeric()) && last.text.bytes().any(|b| b.is_ascii_alphabetic());
    let tag = quality::starts_tags(words, words.len() - 1)
        || languages::ends_name(last)
        || last.text.strip_prefix("hdma").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
        || quality::is_pair(words[words.len() - 2].text, last.text)
        || matches!(
            last.text,
            "dl" | "hd" | "ma" | "x" | "web" | "dvd" | "cam" | "hdr" | "hdr10" | "dv" | "sdr" | "atmos" | "multi" | "proper" | "repack"
        );
    (valid && !tag).then(|| last.text.to_string())
}
