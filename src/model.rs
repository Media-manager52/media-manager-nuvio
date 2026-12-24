//! The types every part shares. Keep this file small: a type used by one
//! module belongs in that module.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Movie,
    Series,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Movie => "movie",
            Kind::Series => "series",
        }
    }
}

/// One thing to play: a film, a sports event, or one episode.
/// `id` is `tt123`, `tmdb:123`, `ufc:2026-11-21`, `boxing:…` or `wwe:…`, `nxt:…`, `aew:…`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Target {
    pub kind: Kind,
    pub id: String,
    /// 0 for films.
    pub season: u16,
    pub episode: u16,
}

const EVENTS: [&str; 5] = ["ufc", "boxing", "wwe", "nxt", "aew"];

impl Target {
    /// Reads the id of a Stremio request (`tt1:2:3`, with or without `.json`).
    pub fn parse(kind: &str, id: &str) -> Option<Target> {
        let id = id.strip_suffix(".json").unwrap_or(id);
        let digits = |s: &str, max: usize| !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit());
        let parts: Vec<&str> = id.split(':').collect();
        if EVENTS.contains(&parts[0]) && parts.len() >= 2 {
            return (kind == "movie").then(|| Target { kind: Kind::Movie, id: id.into(), season: 0, episode: 0 });
        }
        let used = if parts[0] == "tmdb" { 2 } else { 1 };
        let known = match parts[0] {
            "tmdb" => parts.get(1).is_some_and(|n| digits(n, 10)),
            imdb => imdb.strip_prefix("tt").is_some_and(|n| digits(n, 10)),
        };
        if !known {
            return None;
        }
        let key = parts[..used].join(":");
        match (kind, &parts[used..]) {
            ("movie", []) => Some(Target { kind: Kind::Movie, id: key, season: 0, episode: 0 }),
            ("series", [s, e]) if digits(s, 3) && digits(e, 4) => {
                let episode = e.parse().ok().filter(|n| *n > 0)?;
                Some(Target { kind: Kind::Series, id: key, season: s.parse().ok()?, episode })
            }
            _ => None,
        }
    }

    /// A sports event, named by its day (`ufc:2026-11-21`).
    pub fn is_event(&self) -> bool {
        self.id.split_once(':').is_some_and(|(first, _)| EVENTS.contains(&first))
    }

    pub fn stremio_id(&self) -> String {
        match self.kind {
            Kind::Movie => self.id.clone(),
            Kind::Series => format!("{}:{}:{}", self.id, self.season, self.episode),
        }
    }
}

/// What is known about a title before searching for it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Title {
    pub imdb: Option<String>,
    pub tmdb: Option<u32>,
    pub tvdb: Option<u32>,
    /// The name indexers are asked for first; the other names are also valid.
    pub name: String,
    pub original_name: Option<String>,
    pub english_name: Option<String>,
    pub danish_name: Option<String>,
    /// What TMDB says it is called elsewhere. Only for knowing uploads by, and
    /// only the search does that, so it is not saved with every choice.
    #[serde(skip_serializing)]
    pub other_names: Vec<String>,
    pub year: u16,
    /// ISO 639-1, e.g. `da`.
    pub original_language: Option<String>,
    pub runtime_minutes: Option<u32>,
    pub episode_name: Option<String>,
    /// RFC 3339. Wrestling is uploaded by this date, not by episode number.
    pub aired_at: Option<String>,
    pub poster: Option<String>,
}

/// One upload as an indexer listed it. Never send `link` to a client or a log:
/// it can hold the indexer key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Release {
    pub indexer: String,
    pub guid: String,
    pub name: String,
    pub link: String,
    pub size: u64,
    /// Unix seconds; 0 when unknown.
    pub published: i64,
    pub grabs: Option<u32>,
    pub password: bool,
    /// Languages the indexer itself reported (ISO 639-1), not read from the name.
    pub audio: Vec<String>,
    pub subtitles: Vec<String>,
    /// What the indexer read from the file; the format is written as in `NameFacts`.
    pub resolution: Resolution,
    pub audio_format: Option<String>,
    pub audio_channels: Option<u8>,
    pub imdb: Option<String>,
    pub tmdb: Option<u32>,
    pub tvdb: Option<u32>,
    pub season: Option<u16>,
    pub episode: Option<u16>,
}

impl Release {
    /// The one name for this exact upload in the tables `prepared`, `measured` and `avoid`.
    pub fn upload_key(&self) -> String {
        format!("{}|{}", self.indexer, self.guid)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Resolution {
    #[default]
    Unknown,
    Sd,
    P720,
    P1080,
    P2160,
}

/// What a release name says. Everything here is a claim, not a measurement.
/// The search fills in the picture and the sound from the indexer when the name is silent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NameFacts {
    /// The part before year, season or quality, cleaned for comparing.
    pub title: String,
    pub year: Option<u16>,
    /// Empty for a film. `S01E01E02` gives episodes [1, 2]; a whole season
    /// gives seasons [1] and no episodes.
    pub seasons: Vec<u16>,
    pub episodes: Vec<u16>,
    /// `2026-11-21` for uploads named by air date.
    pub air_date: Option<String>,
    pub season_pack: bool,
    pub complete_series: bool,
    /// Part 1 / Vol. 2 of a season.
    pub partial_season: bool,
    pub extras: bool,
    pub resolution: Resolution,
    /// `Remux`, `BluRay`, `WEB-DL`, `WEBRip`, `HDTV`, `DVD`, `CAM`, …
    pub source: Option<String>,
    pub codec: Option<String>,
    pub hdr10: bool,
    pub hdr10_plus: bool,
    pub dolby_vision: bool,
    pub hlg: bool,
    pub three_d: bool,
    pub cam: bool,
    /// Speech and subtitles the name states (ISO 639-1; `multi` for MULTi).
    pub audio: Vec<String>,
    pub subtitles: Vec<String>,
    /// NORDiC.ENG: Nordic speech and subtitles besides English.
    pub nordic_audio: bool,
    /// NORDiC alone: probably Nordic subtitles.
    pub nordic: bool,
    pub audio_format: Option<String>,
    pub group: Option<String>,
}

/// What ffprobe read from the prepared file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Measured {
    pub audio: Vec<String>,
    /// A speech track does not say its language, so `audio` may not be all.
    pub unnamed_audio: bool,
    pub subtitles: Vec<String>,
    pub audio_format: Option<String>,
    pub audio_channels: Option<u8>,
    pub codec: Option<String>,
    pub width: u32,
    pub height: u32,
    pub hdr10: bool,
    pub hdr10_plus: bool,
    pub hlg: bool,
    /// Dolby Vision profile, e.g. 5 (no HDR10 fallback) or 8.
    pub dolby_vision: Option<u8>,
    pub duration_seconds: f64,
}

/// One playable choice while it goes from search to card.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Candidate {
    /// Random and unguessable; the id in the play address.
    pub id: String,
    pub release: Release,
    pub facts: NameFacts,
    pub measured: Option<Measured>,
    /// Path below the AltMount mount when it can start at once.
    pub ready: Option<String>,
    /// The same upload seen at this many indexers.
    pub sources: u32,
    /// A file from the old library (no indexer behind it).
    pub library: bool,
}

/// Which catalog a person sees. Unge sees Børn plus the teen section.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    #[default]
    Main,
    Teen,
    Kids,
}

impl Profile {
    pub fn children(self) -> bool {
        self != Profile::Main
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub profile: Profile,
    pub token: String,
    /// Does this person's TV show Dolby Vision? None: not known.
    pub dolby_vision: Option<bool>,
    pub device: String,
    /// `danish_audio`, `danish_subtitles` or empty.
    pub language: String,
    /// 0: no limit of their own.
    pub max_streams: u32,
    /// Unix seconds; a guest address stops working then.
    pub expires_at: Option<i64>,
    pub created_at: i64,
}

/// Who asks, and the address their links must use.
#[derive(Clone, Debug, Default)]
pub struct Viewer {
    pub person: Person,
    /// `https://host/<token>` without a trailing slash (`…/uden-unge` when used).
    pub base_url: String,
    /// The client address, for telling two homes apart.
    pub address: String,
}

/// One Stremio stream card.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub name: String,
    pub title: String,
    pub url: String,
    #[serde(rename = "behaviorHints")]
    pub hints: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_ids() {
        for (kind, id, want) in [
            ("movie", "tt0133093.json", Some(("tt0133093", 0, 0))),
            ("series", "tt0944947:1:2", Some(("tt0944947", 1, 2))),
            ("series", "tmdb:55:1:2.json", Some(("tmdb:55", 1, 2))),
            ("movie", "tmdb:55", Some(("tmdb:55", 0, 0))),
            ("movie", "ufc:2026-11-21", Some(("ufc:2026-11-21", 0, 0))),
            ("series", "ufc:2026-11-21", None),
            ("series", "tt0944947:1:0", None),
            ("series", "tt0944947", None),
            ("movie", "../etc", None),
        ] {
            let got = Target::parse(kind, id);
            assert_eq!(got.as_ref().map(|t| (t.id.as_str(), t.season, t.episode)), want, "{kind} {id}");
        }
    }
}
