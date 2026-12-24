//! The words on a card. The owner's Nuvio badge rules (`badges.json`) look for
//! these exact words, so a change here loses a badge on the TV: "▶ Førstevalg",
//! "⚡ Klar", "Starter med det samme", "I dit bibliotek",
//! "Dansk tale", "Danske undertekster" (capital D only when reported or
//! measured), "Atmos", "Dolby Vision", "Blu-ray i fuld kvalitet", "Mindre fil"
//! and the season-pack words.
use serde_json::{Value, json};

use super::{Facts, Speech, Subtitles, facts::Unwanted};
use crate::model::{Candidate, Target};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Plain,
    /// The best of what the search found.
    Recommended,
    /// Starts at once, and says so in its name.
    Ready,
    /// A lighter 1080p copy for a slow connection.
    Smaller,
}

/// The bold line, e.g. "⚡ Klar · 4K Dolby Vision".
pub fn name(facts: &Facts, role: Role, kids: bool) -> String {
    let mut picture = join(" ", [facts.picture.shown(), facts.range]);
    if picture.is_empty() && role == Role::Plain {
        picture = "Ukendt kvalitet".into();
    }
    let speech = match facts.speech {
        _ if !kids => "",
        // The tick is for this very file, not another episode of its pack.
        Speech::Measured if !facts.inherited => "🇩🇰 Dansk tale ✓",
        Speech::Measured | Speech::Claimed => "🇩🇰 Dansk tale",
        _ => "",
    };
    let part = ["", "🥊 Prelims", "🥊 Early Prelims"][facts.fight_part as usize];
    let (before, after) = match role {
        Role::Plain | Role::Recommended => ("", ""),
        Role::Ready => ("⚡ Klar", ""),
        Role::Smaller => ("", "Mindre fil"),
    };
    join(" · ", [part, before, speech, &picture, after])
}

/// Two lines: what you hear and read, then sound, source, pack and size.
pub fn body(target: &Target, c: &Candidate, facts: &Facts, role: Role, kids: bool) -> String {
    let lead = match role {
        _ if c.library => "I dit bibliotek",
        Role::Ready => "", // the name says it
        _ if c.ready.is_some() => "Starter med det samme",
        _ => "",
    };
    let danish = facts.speech >= Speech::Claimed;
    let speech = match facts.speech_text.as_str() {
        _ if kids && danish => String::new(), // the name says it
        // Children and parents should never have to guess.
        "" if kids => "Ukendt sprog".into(),
        text if facts.unwanted == Unwanted::ForeignDub => format!("Kun {}", text.to_lowercase()),
        text => text.into(),
    };
    let subtitles = match facts.subtitles {
        Subtitles::Yes => "Danske undertekster",
        // DANiSH in a dubbed copy's name is about the speech.
        _ if danish => "",
        Subtitles::Tagged => "Sandsynligvis danske undertekster",
        Subtitles::Conflicting => "Måske danske undertekster",
        // A lighter copy can have less Danish than the one it stands beside.
        _ if role == Role::Smaller => "Dansk tekst ikke bekræftet",
        _ => "",
    };
    let (three_d, dolby_vision) = match facts.unwanted {
        Unwanted::ThreeD => ("3D-udgave, kræver 3D-tv", ""),
        Unwanted::DolbyVisionOnly => ("", "Kræver Dolby Vision-tv"),
        _ => ("", ""),
    };
    let source = match facts.source {
        _ if facts.cam => "Filmet i biografen",
        6 => "Blu-ray i fuld kvalitet",
        5 => "Blu-ray",
        4 => "Streamingtjeneste",
        3 => "Optaget fra streaming",
        2 => "Optaget fra tv",
        _ => "",
    };
    let inherited = if facts.inherited { "Sprog fra sæsonpakken" } else { "" };
    let first = join(" · ", [lead, three_d, &speech, subtitles, dolby_vision]);
    let second = join(" · ", [&facts.sound, source, &pack(target, c, facts), inherited, &size(c.release.size)]);
    join("\n", [first.as_str(), &second])
}

fn pack(target: &Target, c: &Candidate, facts: &Facts) -> String {
    match () {
        _ if c.library => "".into(),
        _ if c.facts.seasons.len() > 1 => "Flere sæsoner i én pakke".into(),
        _ if facts.several_seasons => "Hele serien i én pakke".into(),
        _ if facts.several_episodes => "Flere afsnit i én pakke".into(),
        _ if c.facts.partial_season => "En del af sæsonen i én pakke".into(),
        _ if !c.facts.season_pack => "".into(),
        _ if c.ready.is_some() && target.season > 0 => format!("Hele sæson {} i én pakke", target.season),
        _ => "Hele sæsonen i én pakke".into(),
    }
}

/// "850 MB", "4,2 GB", "14 GB"; nothing below 1 MB.
pub fn size(bytes: u64) -> String {
    let mb = (bytes as f64 / (1u64 << 20) as f64).round();
    let gb = bytes as f64 / (1u64 << 30) as f64;
    if bytes < 1 << 20 {
        String::new()
    } else if mb < 1024.0 {
        format!("{mb} MB")
    } else if (gb * 10.0).round() < 100.0 {
        format!("{gb:.1} GB").replace('.', ",")
    } else {
        format!("{} GB", gb.round())
    }
}

pub fn hints(c: &Candidate, facts: &Facts) -> Value {
    let name = &c.release.name;
    let lower = name.to_lowercase();
    let is_file = [".mkv", ".mp4", ".m4v", ".avi", ".ts", ".m2ts", ".mov", ".wmv"].iter().any(|e| lower.ends_with(e));
    // A group named TS ends a release name; it is a file only in the library.
    let filename = if is_file && c.library { name.clone() } else { format!("{name}.mkv") };
    // Only what a browser can play by itself skips Stremio's own server.
    let web_ready = c.library
        && lower.ends_with(".mp4")
        && c.measured.as_ref().is_some_and(|m| {
            m.codec.as_deref() == Some("h264") && matches!(m.audio_format.as_deref().map(str::to_lowercase).as_deref(), Some("aac" | "mp3"))
        });
    let mut hints = json!({"notWebReady": !web_ready, "filename": filename});
    if c.release.size > 0 {
        hints["videoSize"] = json!(c.release.size);
    }
    // Nuvio picks the next episode from the same group.
    if !facts.picture.label.is_empty() {
        hints["bingeGroup"] = json!(format!("media-manager-{}", facts.picture.label));
    }
    hints
}

pub fn join<'a>(separator: &str, parts: impl IntoIterator<Item = &'a str>) -> String {
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(separator)
}
