use anyhow::{Result, ensure};
use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

#[derive(Deserialize)]
pub struct Nzb {
    #[serde(rename = "head", default, deserialize_with = "password")]
    pub password: Option<String>,
    #[serde(rename = "file")]
    pub files: Vec<File>,
}
#[derive(Deserialize)]
pub struct File {
    #[serde(rename = "@subject")]
    pub subject: String,
    pub segments: Segments,
}
#[derive(Deserialize)]
pub struct Segments {
    #[serde(rename = "segment")]
    pub list: Vec<Segment>,
}
#[derive(Deserialize)]
pub struct Segment {
    #[serde(rename = "@number")]
    pub number: usize,
    #[serde(rename = "@bytes")]
    pub bytes: u64,
    #[serde(rename = "$text")]
    pub id: String,
}
impl File {
    pub fn name(&self) -> &str {
        let quoted = self.subject.split_once('"').and_then(|(_, s)| s.split_once('"'));
        let name = quoted.map_or(self.subject.trim(), |(s, _)| s.trim());
        static SUFFIX: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)(?:\s+yenc|\s*\([0-9]+/[0-9]+\)|\s*\[[0-9]+/[0-9]+\])+$").unwrap());
        let name = SUFFIX.find(name).map_or(name, |m| name[..m.start()].trim_end());
        if quoted.is_some() {
            return name;
        }
        static PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[[0-9]+/[0-9]+\]\s*-?\s*").unwrap());
        let name = PREFIX.find(name).map_or(name, |m| &name[m.end()..]);
        // Keep spaces in complete filenames. Fall back to a token when the
        // post includes additional text such as a byte count.
        if !name.contains(char::is_whitespace) || kind(name) != "other" {
            return name;
        }
        name.split_whitespace().find(|token| kind(token) != "other").unwrap_or(name)
    }
    pub fn kind(&self) -> &'static str {
        kind(self.name())
    }
}
fn kind(name: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    if n.ends_with(".par2") {
        "par2"
    } else if video(&n) {
        "video"
    } else if volume(&n).is_some() {
        "rar"
    } else if n.ends_with(".7z") || n.contains(".7z.") {
        "7z"
    } else {
        "other"
    }
}
pub fn video(n: &str) -> bool {
    matches!(n.to_ascii_lowercase().rsplit_once('.').map(|x| x.1), Some("mkv" | "mp4" | "avi" | "m4v" | "mov" | "ts" | "m2ts" | "webm"))
}
pub fn volume(n: &str) -> Option<(String, usize)> {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(.+?)(?:\.part([0-9]+)\.rar|\.rar|\.r([0-9]{2,3}))$").unwrap());
    let c = RE.captures(n)?;
    let index = if let Some(p) = c.get(2) {
        p.as_str().parse().ok()?
    } else if let Some(p) = c.get(3) {
        1 + p.as_str().parse::<usize>().ok()?
    } else {
        0
    };
    Some((c[1].to_ascii_lowercase(), index))
}
pub fn parse(xml: &str) -> Result<Nzb> {
    let mut nzb: Nzb = quick_xml::de::from_str(xml)?;
    for f in &mut nzb.files {
        let list = &mut f.segments.list;
        list.sort_by_key(|s| s.number);
        ensure!(!list.is_empty() && list.iter().enumerate().all(|(i, s)| s.number == i + 1), "missing or duplicate NZB segment");
    }
    Ok(nzb)
}

fn password<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    struct Head {
        #[serde(default)]
        meta: Vec<Meta>,
    }
    #[derive(Deserialize)]
    struct Meta {
        #[serde(rename = "@type", default)]
        kind: String,
        #[serde(rename = "$text", default)]
        value: String,
    }
    Ok(Head::deserialize(de)?.meta.into_iter().find(|m| m.kind.eq_ignore_ascii_case("password") && !m.value.is_empty()).map(|m| m.value))
}
