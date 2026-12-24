//! Reads what OldBoys sends. Nothing it leaves out is guessed.
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use quick_xml::events::Event;
use regex::Regex;
use serde_json::Value;

use crate::{config::Indexer, model::Release};

/// Rows on a full page; a shorter page is the last one.
pub const PAGE_SIZE: usize = 25;

#[derive(Clone, Debug, Default)]
pub struct Page {
    pub rows: Vec<Release>,
    /// Counted before rows are left out: there may be another page.
    pub full: bool,
}

pub fn valid_id(id: &str) -> bool {
    (1..=19).contains(&id.len()) && !id.starts_with('0') && id.bytes().all(|b| b.is_ascii_digit())
}

/// Danish or Nordic by a whole word of the name. DK counts as a language tag
/// (`ENG.DK`), not as a release group (`-DK`). MultiSubs promises no Danish.
pub fn danish(name: &str) -> bool {
    static WORDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)(?:^|[^a-z0-9])(?:danish|nordic|nortekst|norvid|dansub|dansk|dksubs|dan-sub)(?:$|[^a-z0-9])|(?:^|[._ ])dk(?:[._ -]|$)",
        )
        .unwrap()
    });
    WORDS.is_match(name)
}

/// OldBoys sends numbers both as numbers and as text.
fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.trim().into(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

pub fn read(body: &[u8], indexer: &Indexer, category: u8) -> Result<Page> {
    let root: Value = serde_json::from_slice(body).ok().context("OldBoys answer is not JSON")?;
    let data = root["data"].as_array().context("OldBoys answer has no list")?;
    let mut rows: Vec<Release> = Vec::new();
    for row in data {
        let (guid, fields) = (text(&row["id"]), &row["attributes"]);
        let name = text(&fields["name"]).replace("&amp;", "&");
        let secret = [&indexer.api_key, &indexer.password].into_iter().any(|key| !key.is_empty() && name.contains(key.as_str()));
        if !valid_id(&guid)
            || name.is_empty()
            || name.len() > 1024
            || secret
            || text(&fields["category_id"]) != category.to_string()
            || !danish(&name)
            || rows.iter().any(|r| r.guid == guid)
        {
            continue;
        }
        // An id of zeros is a title OldBoys does not know.
        let id = |field: &str| text(&fields[field]).parse::<u32>().ok().filter(|n| *n > 0);
        let imdb = text(&fields["imdb_id"]).to_lowercase();
        rows.push(Release {
            indexer: indexer.name.clone(),
            guid,
            name,
            size: text(&fields["size"]).parse().unwrap_or(0),
            published: published(&text(&fields["created_at"])),
            imdb: imdb.trim_start_matches("tt").parse::<u32>().ok().filter(|n| *n > 0).map(|n| format!("tt{n:07}")),
            tmdb: id("tmdb_id"),
            tvdb: id("tvdb_id"),
            ..Default::default()
        });
    }
    Ok(Page { rows, full: data.len() >= PAGE_SIZE })
}

fn published(text: &str) -> i64 {
    let zoned = chrono::DateTime::parse_from_rfc3339(text).map(|t| t.timestamp());
    let plain = || chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").map(|t| t.and_utc().timestamp());
    zoned.or_else(|_| plain()).unwrap_or(0)
}

/// A whole NZB: closed, and every file has articles. A login page or a cut-off
/// download is refused here, not when the film should start.
pub fn check_nzb(body: &[u8]) -> Result<()> {
    let mut reader = quick_xml::Reader::from_reader(body);
    reader.config_mut().expand_empty_elements = true;
    let (mut depth, mut roots, mut files) = (0u32, 0u32, 0u32);
    let mut articles: Option<u32> = None;
    let mut article: Option<bool> = None;
    loop {
        match reader.read_event().ok().context("OldBoys sent a damaged NZB")? {
            Event::Start(tag) => {
                let name = tag.local_name();
                let is = |want: &[u8]| name.as_ref().eq_ignore_ascii_case(want);
                if depth == 0 {
                    roots += 1;
                    if roots > 1 || !is(b"nzb") {
                        bail!("OldBoys sent something else than an NZB");
                    }
                } else if is(b"file") {
                    articles = Some(0);
                } else if is(b"segment") {
                    article = Some(false);
                }
                depth += 1;
            }
            Event::Text(text) if article.is_some() && !text.trim_ascii().is_empty() => article = Some(true),
            Event::End(tag) => {
                depth = depth.saturating_sub(1);
                let name = tag.local_name();
                if name.as_ref().eq_ignore_ascii_case(b"segment") {
                    match (article.take(), articles.as_mut()) {
                        (Some(true), Some(count)) => *count += 1,
                        _ => bail!("OldBoys sent an NZB with an empty article"),
                    }
                } else if name.as_ref().eq_ignore_ascii_case(b"file") {
                    if articles.take().unwrap_or(0) == 0 {
                        bail!("OldBoys sent an NZB with an empty file");
                    }
                    files += 1;
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if depth != 0 || files == 0 {
        bail!("OldBoys sent an incomplete NZB");
    }
    Ok(())
}
