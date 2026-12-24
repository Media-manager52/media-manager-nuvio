//! Reads what a Newznab indexer sends: search results, errors, its list of
//! searches (caps) and NZB files. Pure.
use quick_xml::{
    Reader,
    escape::{resolve_predefined_entity, unescape},
    events::{BytesStart, Event},
};

use super::{fetch::holds, query::Modes, upload_id};
use crate::{
    config::Indexer,
    db::now,
    indexers::budget::Stated,
    model::{Release, Resolution},
};

pub enum Feed {
    Releases { releases: Vec<Release>, searches: Option<Stated>, grabs: Option<Stated> },
    Error(u32),
    Unreadable,
}

fn local(start: &BytesStart) -> String {
    String::from_utf8_lossy(start.local_name().as_ref()).to_ascii_lowercase()
}

fn attribute(start: &BytesStart, name: &str) -> Option<String> {
    let found =
        start.html_attributes().with_checks(false).flatten().find(|a| a.key.local_name().as_ref().eq_ignore_ascii_case(name.as_bytes()))?;
    let raw = String::from_utf8_lossy(&found.value).into_owned();
    let value = unescape(&raw).map(|v| v.into_owned()).unwrap_or(raw);
    Some(value.trim().to_string())
}

fn code(start: &BytesStart) -> u32 {
    attribute(start, "code").and_then(|c| c.parse().ok()).unwrap_or(0)
}

/// The code when the whole document is a Newznab error.
pub fn error_code(body: &[u8]) -> Option<u32> {
    let mut reader = Reader::from_reader(body);
    loop {
        match reader.read_event().ok()? {
            Event::Start(start) | Event::Empty(start) => return (local(&start) == "error").then(|| code(&start)),
            Event::Eof => return None,
            _ => {}
        }
    }
}

pub fn feed(body: &[u8], indexer: &Indexer) -> Feed {
    read_feed(&String::from_utf8_lossy(body), indexer).unwrap_or(Feed::Unreadable)
}

fn read_feed(body: &str, indexer: &Indexer) -> Option<Feed> {
    let mut reader = Reader::from_str(body);
    reader.config_mut().expand_empty_elements = true;
    let (mut releases, mut searches, mut grabs) = (vec![], None, None);
    let mut item: Option<Item> = None;
    let mut element = String::new();
    let (mut depth, mut seen_root) = (0, false);
    loop {
        let text = match reader.read_event().ok()? {
            Event::Start(start) => {
                let name = local(&start);
                if !seen_root && name != "rss" && name != "error" {
                    return None;
                }
                seen_root = true;
                depth += 1;
                match (name.as_str(), &mut item) {
                    ("error", None) => return Some(Feed::Error(code(&start))),
                    ("apilimits", None) => {
                        searches = stated(&start, "apicurrent", "apimax");
                        grabs = stated(&start, "grabcurrent", "grabmax");
                    }
                    ("item", _) => item = Some(Item::default()),
                    ("attr", Some(item)) => {
                        if let (Some(name), Some(value)) = (attribute(&start, "name"), attribute(&start, "value")) {
                            item.attribute(&name.to_ascii_lowercase(), &value);
                        }
                    }
                    ("enclosure", Some(item)) => {
                        item.enclosure = attribute(&start, "length").and_then(|n| n.parse().ok()).unwrap_or(0);
                    }
                    _ => {}
                }
                element = name;
                continue;
            }
            Event::End(end) => {
                depth -= 1;
                element.clear();
                if end.local_name().as_ref().eq_ignore_ascii_case(b"item")
                    && let Some(item) = item.take()
                {
                    releases.extend(item.release(indexer));
                }
                continue;
            }
            Event::Eof => break,
            Event::Text(text) => text.decode().ok()?.into_owned(),
            Event::CData(text) => text.decode().ok()?.into_owned(),
            Event::GeneralRef(entity) => match entity.resolve_char_ref() {
                Ok(Some(letter)) => letter.to_string(),
                _ => resolve_predefined_entity(&entity.decode().ok()?).unwrap_or_default().to_string(),
            },
            _ => continue,
        };
        if let Some(item) = &mut item {
            match element.as_str() {
                "title" => item.title += &text,
                "guid" => item.guid += &text,
                "link" => item.link += &text,
                "pubdate" => item.published += &text,
                _ => {}
            }
        }
    }
    // A cut-off answer must not look like few uploads.
    (seen_root && depth == 0).then_some(Feed::Releases { releases, searches, grabs })
}

fn stated(start: &BytesStart, used: &str, max: &str) -> Option<Stated> {
    let number = |name| attribute(start, name)?.parse::<u32>().ok().filter(|n| *n <= 10_000_000);
    let max = number(max).filter(|n| *n > 0)?;
    Some(Stated { at: now(), used: number(used), max })
}

#[derive(Default)]
struct Item {
    title: String,
    guid: String,
    link: String,
    published: String,
    enclosure: u64,
    guids: Vec<String>,
    imdb: Vec<String>,
    tmdb: Vec<u32>,
    tvdb: Vec<u32>,
    posted: Option<i64>,
    facts: Release,
}

impl Item {
    fn attribute(&mut self, name: &str, value: &str) {
        let facts = &mut self.facts;
        // Zeros are what an indexer sends for a title it did not recognise.
        let id = || value.parse::<u32>().ok().filter(|n| *n > 0);
        let part = |letter: char| value.trim_start_matches([letter, letter.to_ascii_lowercase()]).parse::<u16>().ok();
        match name {
            "guid" => self.guids.push(value.into()),
            "size" => facts.size = value.parse().unwrap_or(facts.size),
            "grabs" => facts.grabs = value.parse().ok().or(facts.grabs),
            // 1 is "perhaps" and -1 "not checked"; 2 and 10 are certain.
            "password" => facts.password |= matches!(value, "2" | "10"),
            "imdb" | "imdbid" => {
                let digits = value.trim_start_matches(['t', 'T']);
                if let Some(number) = digits.parse::<u32>().ok().filter(|n| *n > 0) {
                    self.imdb.push(format!("tt{number:07}"));
                }
            }
            "tmdb" | "tmdbid" => self.tmdb.extend(id()),
            "tvdb" | "tvdbid" => self.tvdb.extend(id()),
            "season" => facts.season = part('S').filter(|n| *n <= 999).or(facts.season),
            "episode" => facts.episode = part('E').or(facts.episode),
            "usenetdate" => self.posted = date(value).or(self.posted),
            // Indexers fill `language` from the file's speech tracks.
            "language" | "audiolanguage" | "audiolanguages" | "audio_languages" => add(&mut facts.audio, languages(value)),
            // Speech at some indexers, the codec ("E-AC-3 6") at others.
            "audio" if only_languages(value) => add(&mut facts.audio, languages(value)),
            "audio" | "audiocodec" | "audio_codec" => {
                let (format, channels) = sound(value);
                facts.audio_format = facts.audio_format.take().or(format.map(Into::into));
                facts.audio_channels = facts.audio_channels.or(channels);
            }
            "audiochannels" | "audio_channels" | "channels" => facts.audio_channels = facts.audio_channels.or(channels(value)),
            "resolution" if facts.resolution == Resolution::Unknown => facts.resolution = resolution(value),
            "subs" | "subtitle" | "subtitles" | "subtitlelanguage" | "subtitlelanguages" | "subtitle_language" => {
                add(&mut facts.subtitles, languages(value));
            }
            _ => {}
        }
    }

    fn release(self, indexer: &Indexer) -> Option<Release> {
        let guid = match one(self.guids.into_iter().filter(|g| !g.contains(':') && upload_id(indexer, g).is_some()).collect()) {
            Some(guid) => guid,
            None => self.guid.trim().to_string(),
        };
        let name = self.title.trim().to_string();
        let link = without_key(self.link.trim(), &indexer.api_key);
        // Without a usable id the upload could be shown but never fetched.
        if name.is_empty() || upload_id(indexer, &guid).is_none() || holds(&guid, &indexer.api_key) || holds(&name, &indexer.api_key) {
            return None;
        }
        Some(Release {
            indexer: indexer.name.clone(),
            guid,
            name,
            link,
            size: if self.facts.size > 0 { self.facts.size } else { self.enclosure },
            published: self.posted.or_else(|| date(&self.published)).unwrap_or(0),
            imdb: one(self.imdb),
            tmdb: one(self.tmdb),
            tvdb: one(self.tvdb),
            ..self.facts
        })
    }
}

/// The value all agree on; two different ids are no evidence.
fn one<T: PartialEq>(mut values: Vec<T>) -> Option<T> {
    let last = values.pop()?;
    values.iter().all(|v| *v == last).then_some(last)
}

fn add(known: &mut Vec<String>, found: Vec<String>) {
    for language in found {
        if !known.contains(&language) {
            known.push(language);
        }
    }
}

/// `E-AC-3 6` is the format and the number of channels.
fn sound(value: &str) -> (Option<&'static str>, Option<u8>) {
    let (format, count) = match value.trim().rsplit_once(' ') {
        Some((format, count)) if channels(count).is_some() => (format, channels(count)),
        _ => (value, None),
    };
    let format = match format.to_lowercase().replace(['-', '.', ' ', '_', ':'], "").as_str() {
        "truehd" | "mlpfba" => "TrueHD",
        "dtsx" => "DTS:X",
        "dtshdma" | "dtshdmasteraudio" => "DTS-HD MA",
        "dtshd" => "DTS-HD",
        "dts" => "DTS",
        "eac3" | "ddp" | "dd+" => "EAC3",
        "ac3" => "AC3",
        "flac" => "FLAC",
        "pcm" | "lpcm" => "PCM",
        "aac" | "aaclc" | "heaac" => "AAC",
        "opus" => "Opus",
        "mp3" => "MP3",
        _ => return (None, count),
    };
    (Some(format), count)
}

/// `6`, `6 channels` or `5.1`.
fn channels(value: &str) -> Option<u8> {
    let number = value.trim().trim_end_matches("channels").trim_end();
    let count = number.split('.').map(|part| part.parse::<u8>().ok()).try_fold(0u8, |sum, part| sum.checked_add(part?))?;
    (1..=16).contains(&count).then_some(count)
}

/// `1080p` or `1920x804 2.39:1`. A wide film is cut in height, an old one in width.
fn resolution(value: &str) -> Resolution {
    let value = value.trim().to_lowercase();
    let size = value.split(' ').next().and_then(|size| size.split_once(['x', '×']));
    let size = size.and_then(|(width, height)| Some((width.parse::<u32>().ok()?, height.parse::<u32>().ok()?)));
    match (value.as_str(), size) {
        ("2160p" | "2160" | "4k" | "uhd", _) => Resolution::P2160,
        ("1080p" | "1080", _) => Resolution::P1080,
        ("720p" | "720", _) => Resolution::P720,
        ("576p" | "576" | "480p" | "480", _) => Resolution::Sd,
        (_, Some((3200.., _) | (_, 2000..))) => Resolution::P2160,
        // 1440p: neither of the two beside it.
        (_, Some((2200.., _) | (_, 1300..))) => Resolution::Unknown,
        (_, Some((1700.., _) | (_, 1000..))) => Resolution::P1080,
        (_, Some((1100.., _) | (_, 700..))) => Resolution::P720,
        // Smaller ones stay unknown, as when nobody told: a tiny copy is no better.
        (_, Some((640.., 480 | 576))) => Resolution::Sd,
        _ => Resolution::Unknown,
    }
}

fn date(value: &str) -> Option<i64> {
    let value = value.trim();
    // The weekday is often wrong and never needed.
    let plain = value.split_once(',').map_or(value, |(_, rest)| rest.trim());
    let time = chrono::DateTime::parse_from_rfc2822(plain).map(|d| d.timestamp());
    let day = || Some(chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0)?.and_utc().timestamp());
    time.ok().or_else(day).filter(|t| *t > 0)
}

/// Takes every part that holds the key out of a link, both `?r=KEY` and the
/// `…nzb&i=1&r=KEY` some indexers write in the path.
fn without_key(link: &str, key: &str) -> String {
    let secret = |part: &str| {
        let name = part.split('=').next().unwrap_or_default().to_ascii_lowercase();
        holds(part, key) || matches!(name.as_str(), "apikey" | "api_key" | "token" | "password")
    };
    let (path, query) = link.split_once('?').map_or((link, None), |(path, query)| (path, Some(query)));
    let keep = |text: &str| text.split('&').filter(|part| !secret(part)).collect::<Vec<_>>().join("&");
    let mut clean = keep(path);
    if let Some(query) = query.map(keep).filter(|q| !q.is_empty()) {
        clean = format!("{clean}?{query}");
    }
    if holds(&clean, key) { String::new() } else { clean }
}

/// ISO 639-1 and the other ways indexers write the language.
const LANGUAGES: &[(&str, &[&str])] = &[
    // `dk` is the country, but uploads do use it and no language does.
    ("da", &["dan", "danish", "dansk", "dk"]),
    ("en", &["eng", "english"]),
    ("sv", &["swe", "swedish", "svenska"]),
    ("no", &["nb", "nn", "nor", "nob", "nno", "norwegian", "norsk"]),
    ("fi", &["fin", "finnish"]),
    ("is", &["isl", "ice", "icelandic"]),
    ("de", &["deu", "ger", "german"]),
    ("fr", &["fra", "fre", "french"]),
    ("es", &["spa", "spanish"]),
    ("it", &["ita", "italian"]),
    ("nl", &["nld", "dut", "dutch"]),
    ("pt", &["por", "portuguese"]),
    ("pl", &["pol", "polish"]),
    ("ru", &["rus", "russian"]),
    ("ja", &["jpn", "japanese"]),
    ("ko", &["kor", "korean"]),
    ("zh", &["zho", "chi", "chinese"]),
    ("ar", &["ara", "arabic"]),
    ("tr", &["tur", "turkish"]),
    ("cs", &["ces", "cze", "czech"]),
    ("el", &["ell", "gre", "greek"]),
    ("hu", &["hun", "hungarian"]),
    ("ro", &["ron", "rum", "romanian"]),
    ("uk", &["ukr", "ukrainian"]),
    ("hi", &["hin", "hindi"]),
    ("bg", &["bul", "bulgarian"]),
    ("hr", &["hrv", "croatian"]),
    ("sr", &["srp", "serbian"]),
    ("sk", &["slk", "slo", "slovak"]),
    ("sl", &["slv", "slovenian"]),
    ("et", &["est", "estonian"]),
    ("lv", &["lav", "latvian"]),
    ("lt", &["lit", "lithuanian"]),
    ("he", &["heb", "hebrew"]),
    ("th", &["tha", "thai"]),
    ("vi", &["vie", "vietnamese"]),
    ("id", &["ind", "indonesian"]),
    ("ms", &["msa", "may", "malay"]),
    ("fa", &["fas", "per", "persian"]),
    ("ca", &["cat", "catalan"]),
    ("ta", &["tam", "tamil"]),
    ("te", &["tel", "telugu"]),
];

fn language(word: &str) -> Option<&'static str> {
    let word = word.to_lowercase().replace('_', "-");
    let base = word.split('-').next()?;
    LANGUAGES.iter().find(|(code, names)| *code == base || names.contains(&base)).map(|(code, _)| *code)
}

fn words(value: &str) -> impl Iterator<Item = &str> {
    value.split([',', ';', '/', '|', ' ', '\t']).filter(|w| !w.is_empty())
}

/// "English (United States),German (Germany)" or "bg-BG, Danish".
fn languages(value: &str) -> Vec<String> {
    words(value).filter_map(language).map(String::from).collect()
}

fn only_languages(value: &str) -> bool {
    let region = |word: &str| word.starts_with('(') || word.ends_with(')');
    words(value).any(|w| language(w).is_some()) && words(value).all(|w| language(w).is_some() || region(w))
}

/// The searches an indexer says it has. None when the answer is not caps.
pub fn modes(body: &[u8]) -> Option<Modes> {
    let mut reader = Reader::from_reader(body);
    let mut modes = Modes { movie: vec![], series: vec![] };
    let mut general = false;
    loop {
        match reader.read_event().ok()? {
            Event::Start(start) | Event::Empty(start) => {
                let available = attribute(&start, "available").is_some_and(|a| a.eq_ignore_ascii_case("yes"));
                let params = || {
                    let listed = attribute(&start, "supportedParams").unwrap_or_default().to_lowercase();
                    listed.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
                };
                match local(&start).as_str() {
                    "error" => return None,
                    "search" => general |= available,
                    "movie-search" if available => modes.movie = params(),
                    "tv-search" if available => modes.series = params(),
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    (general || !modes.movie.is_empty() || !modes.series.is_empty()).then_some(modes)
}

#[derive(Debug, PartialEq)]
pub enum Nzb {
    Good,
    /// An NZB, but cut off or without articles.
    Broken,
    Error(u32),
    /// A web page or anything else: the indexer itself has a problem.
    Other,
}

pub fn nzb(body: &[u8]) -> Nzb {
    let mut reader = Reader::from_reader(body);
    let (mut depth, mut seen_root) = (0, false);
    let (mut in_file, mut in_segment, mut has_id) = (false, false, false);
    let mut segments = 0;
    loop {
        match reader.read_event() {
            Err(_) if seen_root => return Nzb::Broken,
            Err(_) => return Nzb::Other,
            Ok(Event::Start(start)) => {
                let name = start.local_name();
                match name.as_ref() {
                    b"error" if !seen_root => return Nzb::Error(code(&start)),
                    b"nzb" if !seen_root => seen_root = true,
                    _ if !seen_root => return Nzb::Other,
                    b"file" => in_file = true,
                    b"segment" => (in_segment, has_id) = (in_file, false),
                    _ => {}
                }
                depth += 1;
            }
            Ok(Event::Empty(start)) if !seen_root => {
                return match start.local_name().as_ref() {
                    b"error" => Nzb::Error(code(&start)),
                    b"nzb" => Nzb::Broken,
                    _ => Nzb::Other,
                };
            }
            Ok(Event::Text(text)) if in_segment => has_id |= !text.trim_ascii().is_empty(),
            Ok(Event::CData(text)) if in_segment => has_id |= !text.trim_ascii().is_empty(),
            Ok(Event::End(end)) => {
                depth -= 1;
                match end.local_name().as_ref() {
                    b"file" => in_file = false,
                    b"segment" => {
                        segments += usize::from(in_segment && has_id);
                        in_segment = false;
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) if !seen_root => return Nzb::Other,
            Ok(Event::Eof) => return if depth == 0 && segments > 0 { Nzb::Good } else { Nzb::Broken },
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
