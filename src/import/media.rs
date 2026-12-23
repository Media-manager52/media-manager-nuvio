//! The old program's two forms of a measurement: `audio` and `subtitles` for
//! an upload prepared for a viewer, `audio_tracks` and so on for a library file.
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

use crate::model::Measured;

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Old {
    file: String,
    duration_seconds: Option<f64>,
    width: u32,
    height: u32,
    video_codec: String,
    /// `pq` or `hlg`.
    dynamic_range: String,
    dv_profile: Option<u8>,
    dv_compatibility: Option<u8>,
    #[serde(alias = "audio_tracks")]
    audio: Option<Vec<Track>>,
    #[serde(alias = "subtitle_tracks")]
    subtitles: Option<Vec<Track>>,
    video_tracks: Option<Vec<Track>>,
    nfo_audio: Vec<String>,
    nfo_subtitles: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Track {
    codec: String,
    language: String,
    title: String,
    channels: u32,
    width: u32,
    height: u32,
    color_transfer: String,
    default: bool,
    forced: Option<bool>,
    /// Commentary or audio description.
    extra: bool,
    comment: bool,
    visual_impaired: bool,
    attached_pic: bool,
    /// A subtitle file beside the video, which the player never gets.
    external: bool,
}

static EXTRA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)comment|kommentar|descri|beskriv|synstolk|syntolk|tolkning|narrat|isolated|music only|score only|m&e|(?:^|[^a-z])(?:ad|dvs)(?:[^a-z]|$)")
        .expect("pattern")
});
static FORCED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)forced|tvungen|tvunget|tvungne|forcé|erzwungen|fremmedsprog|partial|(?:^|[^a-z])(?:foreign|signs|songs)(?:[^a-z]|$)")
        .expect("pattern")
});

impl Old {
    /// The file that was read, on the AltMount mount.
    pub fn file(&self) -> &str {
        &self.file
    }

    /// None when no picture was read: then nothing is known.
    pub fn measured(self) -> Option<Measured> {
        let mut out = Measured { duration_seconds: self.duration_seconds.unwrap_or(0.0), ..Default::default() };
        let tracks = self.video_tracks.unwrap_or_default();
        // A poster in the file is a video track too.
        let poster = |t: &Track| t.attached_pic || matches!(t.codec.as_str(), "png" | "jpeg" | "bmp" | "gif" | "webp");
        let main = tracks.iter().filter(|t| !poster(t)).max_by_key(|t| u64::from(t.width) * u64::from(t.height));
        let (width, height, codec, transfer) = match main {
            Some(video) => (video.width, video.height, &video.codec, video.color_transfer.as_str()),
            None => (self.width, self.height, &self.video_codec, self.dynamic_range.as_str()),
        };
        if width == 0 || height == 0 {
            return None;
        }
        (out.width, out.height) = (width, height);
        out.codec = Some(codec.clone()).filter(|c| !c.is_empty());
        // Compatibility 0 is Dolby Vision without another picture below it, and
        // profile 5 is the number that says so.
        let profile = self.dv_profile.filter(|p| *p > 0);
        out.dolby_vision = profile.map(|p| if self.dv_compatibility == Some(0) { 5 } else { p });
        out.hdr10 = matches!(transfer, "pq" | "smpte2084") && out.dolby_vision != Some(5);
        out.hlg = matches!(transfer, "hlg" | "arib-std-b67");

        // Players pick the default track, so it comes first.
        let mut speech: Vec<Track> = self.audio.unwrap_or_default();
        speech.retain(|t| !(t.extra || t.comment || t.visual_impaired || EXTRA.is_match(&t.title)));
        speech.sort_by_key(|t| !t.default);
        if let Some(main) = speech.first() {
            out.audio_format = Some(main.codec.clone()).filter(|c| !c.is_empty());
            out.audio_channels = main.channels.try_into().ok().filter(|c| *c > 0);
        }
        speech.iter().filter_map(Track::language).for_each(|code| add(&mut out.audio, code));
        let nfo = known(&self.nfo_audio);
        if speech.iter().any(|t| t.language().is_none()) {
            nfo.iter().for_each(|code| add(&mut out.audio, code));
            // The NFO only counts when it names every speech track.
            out.unnamed_audio = nfo.is_empty();
        } else if out.audio == ["en"] && !nfo.is_empty() && !nfo.contains(&"en") {
            // Matroska calls a track without a language English, and the
            // upload's NFO names only others: neither is trusted.
            out.audio.clear();
            out.unnamed_audio = true;
        }

        let mut subtitles = self.subtitles.unwrap_or_default();
        subtitles.retain(|t| !(t.external || t.forced == Some(true) || FORCED.is_match(&t.title)));
        subtitles.iter().filter_map(Track::language).for_each(|code| add(&mut out.subtitles, code));
        if subtitles.iter().any(|t| t.language().is_none()) {
            known(&self.nfo_subtitles).iter().for_each(|code| add(&mut out.subtitles, code));
        }
        Some(out)
    }
}

impl Track {
    /// A title that names another language wins over English, which Matroska
    /// also reports for a track without a language.
    fn language(&self) -> Option<&'static str> {
        let tagged = language(&self.language);
        if tagged.is_some_and(|code| code != "en") {
            return tagged;
        }
        let words = self.title.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).take(4);
        words.filter(|w| w.len() > 3 || w.eq_ignore_ascii_case("dk")).find_map(language).or(tagged)
    }
}

fn add(languages: &mut Vec<String>, code: &str) {
    if !languages.iter().any(|l| l == code) {
        languages.push(code.into());
    }
}

fn known(languages: &[String]) -> Vec<&'static str> {
    languages.iter().filter_map(|l| language(l)).collect()
}

/// ISO 639-1; none for `und` and everything unknown.
fn language(value: &str) -> Option<&'static str> {
    let value = value.trim().to_lowercase();
    let value = value.split(['-', '_']).next().unwrap_or_default();
    LANGUAGES.iter().find(|line| line.split(' ').any(|word| word == value)).and_then(|line| line.split(' ').next())
}

/// Each line: the code to use, then what else means it.
#[rustfmt::skip]
const LANGUAGES: &[&str] = &[
    // `dk` is the country, but uploads do tag Danish tracks with it.
    "da dan danish dansk danske dk", "en eng english engelsk", "sv swe swedish svensk svenska",
    "no nor nob nno nb nn norwegian norsk", "fi fin finnish suomi", "is isl ice icelandic", "de deu ger german deutsch",
    "fr fra fre french français", "es spa spanish español castilian", "it ita italian italiano", "pt por portuguese português",
    "nl nld dut dutch", "pl pol polish polski", "cs ces cze czech", "sk slk slo slovak", "sl slv slovenian", "hr hrv scr croatian",
    "sr srp scc serbian", "bg bul bulgarian", "ro ron rum romanian", "hu hun hungarian", "el ell gre greek", "tr tur turkish",
    "ru rus russian", "uk ukr ukrainian", "et est estonian", "lv lav latvian", "lt lit lithuanian", "ar ara arabic", "he heb hebrew",
    "fa fas per persian", "hi hin hindi", "th tha thai", "vi vie vietnamese", "id ind indonesian", "ms msa may malay", "fil tgl tl filipino",
    "ja jpn japanese", "ko kor korean", "zh zho chi chinese mandarin cantonese", "ca cat catalan", "eu eus baq basque", "gl glg galician",
    "ka kat geo georgian", "sq sqi alb albanian", "mk mkd mac macedonian", "bs bos bosnian", "be bel belarusian", "kk kaz kazakh",
    "mn mon mongolian", "az aze azerbaijani", "bn ben bengali", "ta tam tamil", "te tel telugu", "mr mar marathi", "kn kan kannada",
    "ml mal malayalam", "sw swa swahili", "af afr afrikaans", "cy cym wel welsh", "ga gle irish", "km khm khmer", "my mya bur burmese",
    "si sin sinhala", "ur urd urdu", "pa pan punjabi", "gu guj gujarati", "hy hye arm armenian", "fo fao faroese", "kl kal greenlandic",
];
