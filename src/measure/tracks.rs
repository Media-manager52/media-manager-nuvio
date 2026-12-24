//! What ffprobe's answer and the upload's own NFO say about the tracks. Pure,
//! except for finding the NFO.
use std::{io::Read, path::Path, sync::LazyLock};

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::Deserialize;

use super::Unplayable;
use crate::model::Measured;

pub const ENTRIES: &str = "format=duration:stream=index,codec_type,codec_name,codec_tag_string,width,height,channels,color_transfer:\
stream_tags=language,title:stream_disposition=default,forced,comment,visual_impaired,attached_pic:\
stream_side_data=dv_profile,dv_bl_signal_compatibility_id";

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    format: Format,
    streams: Vec<Stream>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Format {
    duration: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Stream {
    index: u32,
    codec_type: String,
    codec_name: String,
    codec_tag_string: String,
    width: u32,
    height: u32,
    channels: u8,
    color_transfer: String,
    tags: Tags,
    disposition: Disposition,
    side_data_list: Vec<SideData>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Tags {
    language: String,
    title: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Disposition {
    default: u8,
    forced: u8,
    comment: u8,
    visual_impaired: u8,
    attached_pic: u8,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SideData {
    dv_profile: Option<u8>,
    dv_bl_signal_compatibility_id: Option<u8>,
}

static EXTRA_AUDIO: LazyLock<Regex> = LazyLock::new(|| {
    // "Director's Cut" names an edition, so "director" alone says nothing.
    Regex::new(
        r"(?i)comment|kommentar|descri|beskriv|synstolk|syntolk|tolkning|narrat|isolated|music only|score only|m&e|(?:^|[^a-z])(?:ad|dvs)(?:[^a-z]|$)",
    )
    .expect("pattern")
});
static FORCED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)forced|tvungen|tvunget|tvungne|forcé|erzwungen|fremmedsprog|partial|(?:^|[^a-z])(?:foreign|signs|songs)(?:[^a-z]|$)")
        .expect("pattern")
});
static HEADING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(general|video|audio|text|menu|chapters?)(?:\s*#\s*\d+)?$").expect("pattern"));

#[derive(Debug, Default)]
pub struct Tracks {
    pub measured: Measured,
    pub video_index: u32,
    /// A track of the programme that does not say its language.
    unnamed_subtitles: bool,
}

pub fn parse(body: &[u8]) -> Result<Tracks> {
    let answer: Answer = serde_json::from_slice(body).context("ffprobe's answer is not readable")?;
    if answer.streams.iter().any(|s| s.codec_type == "video" && s.codec_name.is_empty() && s.codec_tag_string == "encv") {
        return Err(Unplayable("the video is encrypted").into());
    }
    let of = |kind: &'static str| answer.streams.iter().filter(move |s| s.codec_type == kind);
    // A poster in the file is a video track too, often larger than the film.
    // Motion JPEG can be real video unless it is marked as a picture.
    let poster = |s: &Stream| s.disposition.attached_pic == 1 || matches!(s.codec_name.as_str(), "png" | "jpeg" | "bmp" | "gif" | "webp");
    let picture = of("video").filter(|s| !poster(s)).max_by_key(|s| (u64::from(s.width) * u64::from(s.height), std::cmp::Reverse(s.index)));
    let Some(video) = picture else { return Err(Unplayable("the file holds no video").into()) };
    if video.width == 0 || video.height == 0 || of("video").chain(of("audio")).any(|s| s.codec_name.is_empty()) {
        bail!("ffprobe could not identify a track");
    }

    let mut out = Tracks { video_index: video.index, ..Default::default() };
    let measured = &mut out.measured;
    (measured.width, measured.height) = (video.width, video.height);
    measured.codec = Some(video.codec_name.clone());
    measured.duration_seconds = answer.format.duration.trim().parse().ok().filter(|d| (0.0..=7.0 * 86400.0).contains(d)).unwrap_or(0.0);
    measured.dolby_vision = dolby_vision(video);
    // Without a base layer an ordinary TV shows the picture in purple and
    // green, whatever the colour tag claims.
    measured.hdr10 = video.color_transfer == "smpte2084" && measured.dolby_vision != Some(5);
    measured.hlg = video.color_transfer == "arib-std-b67";

    // Players pick the default track, so it comes first.
    let mut speech: Vec<&Stream> = of("audio")
        .filter(|s| s.disposition.comment != 1 && s.disposition.visual_impaired != 1 && !EXTRA_AUDIO.is_match(&s.tags.title))
        .collect();
    speech.sort_by_key(|s| s.disposition.default != 1);
    if let Some(main) = speech.first() {
        measured.audio_format = Some(main.codec_name.clone());
        measured.audio_channels = Some(main.channels).filter(|c| *c > 0);
    }
    for track in speech {
        match track_language(&track.tags) {
            Some(code) => add(&mut measured.audio, code),
            None => measured.unnamed_audio = true,
        }
    }
    // Forced subtitles only translate signs and foreign lines. A track ffprobe
    // cannot identify can never be shown.
    for track in of("subtitle").filter(|s| !s.codec_name.is_empty() && s.disposition.forced != 1 && !FORCED.is_match(&s.tags.title)) {
        match track_language(&track.tags) {
            Some(code) => add(&mut measured.subtitles, code),
            None => out.unnamed_subtitles = true,
        }
    }
    Ok(out)
}

fn dolby_vision(video: &Stream) -> Option<u8> {
    let (record, profile) = video.side_data_list.iter().find_map(|s| Some((s, s.dv_profile.filter(|p| (1..32).contains(p))?)))?;
    // Base layer 0 means no HDR10, HLG or SDR picture underneath. Profile 5 is
    // the usual one of that kind; the others are told as 5, because that is
    // what the number is used for.
    Some(if record.dv_bl_signal_compatibility_id == Some(0) { 5 } else { profile })
}

fn add(list: &mut Vec<String>, code: &str) {
    if !list.iter().any(|c| c == code) {
        list.push(code.into());
    }
}

/// The tag when it names a real language, else the first language in the
/// title. A title also wins over `eng`: Matroska calls a track without a
/// language English, so a Danish dub can say `eng` and "Dansk".
fn track_language(tags: &Tags) -> Option<&'static str> {
    let tagged = language(&tags.language);
    if tagged.is_some_and(|code| code != "en") {
        return tagged;
    }
    let words = tags.title.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).take(4);
    // Short words in a title are more often something else than a code.
    words.filter(|w| w.len() > 3 || w.eq_ignore_ascii_case("dk")).find_map(language).or(tagged)
}

impl Tracks {
    /// Is there a track the upload's own NFO can name or contradict?
    pub fn nfo_helps(&self) -> bool {
        self.measured.unnamed_audio || self.unnamed_subtitles || self.measured.audio == ["en"]
    }

    pub fn use_nfo(&mut self, text: &str) {
        let (audio, subtitles) = (nfo_languages(text, "audio"), nfo_languages(text, "text"));
        if self.measured.unnamed_audio {
            audio.iter().for_each(|code| add(&mut self.measured.audio, code));
            // A list is only given when the NFO names every speech track.
            self.measured.unnamed_audio = audio.is_empty();
        } else if self.measured.audio == ["en"] && !audio.is_empty() && !audio.contains(&"en") {
            // Matroska's default English against an NFO that names only other
            // languages: neither is trusted.
            self.measured.audio.clear();
            self.measured.unnamed_audio = true;
        }
        // An NFO cannot add subtitles to a file without an unnamed track.
        if self.unnamed_subtitles {
            subtitles.iter().for_each(|code| add(&mut self.measured.subtitles, code));
        }
    }
}

/// The languages of a MediaInfo report's `Audio` or `Text` sections; none
/// unless every such section names one.
fn nfo_languages(text: &str, wanted: &str) -> Vec<&'static str> {
    let mut sections: Vec<Option<&'static str>> = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        // Release groups draw frames around their text.
        let line = line.trim_matches(|c: char| !c.is_alphanumeric() && c != '(' && c != ')');
        if let Some(heading) = HEADING.captures(line) {
            inside = heading[1].eq_ignore_ascii_case(wanted);
            if inside {
                sections.push(None);
            }
        } else if let (true, Some((key, value))) = (inside, line.split_once(':'))
            && key.trim().eq_ignore_ascii_case("language")
            && let Some(section) = sections.last_mut()
        {
            *section = language(value.split('(').next().unwrap_or_default());
        }
    }
    sections.into_iter().collect::<Option<_>>().unwrap_or_default()
}

/// The video's own NFO, else the only one in the upload's folder. A season
/// pack with one NFO per episode gives none for an episode without its own.
pub fn nfo_beside(video: &Path, own_folder: bool) -> Option<String> {
    const LIMIT: u64 = 256 << 10;
    let names = std::fs::read_dir(video.parent()?).ok()?.take(400).flatten().map(|e| e.path());
    let nfos: Vec<_> = names.filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("nfo"))).collect();
    let own = nfos.iter().find(|p| p.file_stem() == video.file_stem());
    let file = own.or(nfos.first().filter(|_| own_folder && nfos.len() == 1))?;
    if !std::fs::symlink_metadata(file).ok()?.is_file() {
        return None;
    }
    let mut body = Vec::new();
    std::fs::File::open(file).ok()?.take(LIMIT + 1).read_to_end(&mut body).ok()?;
    (body.len() as u64 <= LIMIT).then(|| String::from_utf8_lossy(&body).into_owned())
}

/// ISO 639-1 for a code or a name in English, Danish or the language itself.
/// `und` and everything unknown give `None`.
pub(super) fn language(value: &str) -> Option<&'static str> {
    let value = value.trim().to_lowercase();
    let value = value.split(['-', '_']).next().unwrap_or_default(); // da-DK
    LANGUAGES.iter().find(|line| line.split(' ').any(|word| word == value)).and_then(|line| line.split(' ').next())
}

/// Each line: the code to use, then what else means it.
#[rustfmt::skip]
const LANGUAGES: &[&str] = &[
    // `dk` is the country, but uploads do tag Danish tracks with it.
    "da dan danish dansk danske dk", "en eng english engelsk", "sv swe swedish svensk svenska",
    "no nor nob nno nb nn norwegian norsk bokmål bokmal nynorsk", "fi fin finnish finsk suomi",
    "is isl ice icelandic islandsk", "de deu ger german deutsch tysk", "fr fra fre french fransk français",
    "es spa spanish spansk español castilian", "it ita italian italiensk italiano", "pt por portuguese portugisisk português",
    "nl nld dut dutch flemish hollandsk", "pl pol polish polsk polski", "cs ces cze czech", "sk slk slo slovak",
    "sl slv slovenian slovene", "hr hrv croatian", "sr srp serbian", "bg bul bulgarian", "ro ron rum romanian",
    "hu hun hungarian", "el ell gre greek", "tr tur turkish", "ru rus russian", "uk ukr ukrainian", "et est estonian",
    "lv lav latvian", "lt lit lithuanian", "ar ara arabic", "he heb hebrew", "fa fas per persian", "hi hin hindi",
    "th tha thai", "vi vie vietnamese", "id ind indonesian", "ms msa may malay", "fil filipino tagalog tl",
    "ja jpn japanese japansk", "ko kor korean koreansk", "zh zho chi chinese mandarin cantonese kinesisk", "ca cat catalan",
    "eu eus baq basque", "gl glg galician", "az aze azerbaijani", "ka kat geo georgian", "hy hye arm armenian", "sq sqi alb albanian",
    "mk mkd mac macedonian", "bs bos bosnian", "be bel belarusian", "kk kaz kazakh", "uz uzb uzbek", "mn mon mongolian",
    "bn ben bengali bangla", "ta tam tamil", "te tel telugu", "ur urd urdu", "pa pan punjabi", "mr mar marathi", "kn kan kannada",
    "ml mal malayalam", "gu guj gujarati", "sw swa swahili", "af afr afrikaans", "cy cym wel welsh", "ga gle irish",
    "km khm khmer", "lo lao", "my mya bur burmese", "ne nep nepali", "si sin sinhala", "ku kur kurdish", "ps pus pashto",
    "am amh amharic", "zu zul zulu", "so som somali", "fo fao faroese færøsk", "kl kal greenlandic grønlandsk",
];
