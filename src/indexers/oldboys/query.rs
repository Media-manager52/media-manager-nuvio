//! What to ask OldBoys for. It finds the uploads whose name holds every word,
//! so each extra word can only leave uploads out.
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use regex::Regex;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
use url::Url;

use crate::model::{Kind, Target, Title};

pub const MAX_PAGE: u8 = 4;
/// Each name costs a person a pause when nothing is found.
const MAX_NAMES: usize = 3;
const ORIGIN: &str = "https://oldboys.pw";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    pub category: u8,
    pub page: u8,
}

impl Query {
    pub fn next(&self) -> Query {
        Query { page: self.page + 1, ..self.clone() }
    }

    /// True when every row of `other` is also a row of this query.
    pub fn covers(&self, other: &Query) -> bool {
        let words = |q: &Query| q.text.to_lowercase().split(' ').map(String::from).collect::<Vec<_>>();
        let asked = words(other);
        // `S01` also finds `S01E05`.
        let season = |w: &str| w.len() >= 3 && w.starts_with('s') && w[1..].bytes().all(|b| b.is_ascii_digit());
        self.category == other.category
            && words(self)
                .iter()
                .all(|w| asked.iter().any(|a| a == w || season(w) && a.strip_prefix(w.as_str()).is_some_and(|e| e.starts_with('e'))))
    }

    pub fn address(&self, url: &str) -> Result<Url> {
        let mut address = base(url)?.join("api/nzbs/filter")?;
        address
            .query_pairs_mut()
            .append_pair("name", &self.text)
            .append_pair("categories[]", &self.category.to_string())
            .append_pair("page", &self.page.to_string());
        Ok(address)
    }
}

pub fn base(url: &str) -> Result<Url> {
    let url = if url.is_empty() { ORIGIN } else { url };
    let base = Url::parse(&format!("{}/", url.trim_end_matches('/'))).context("OldBoys address is not valid")?;
    if !matches!(base.scheme(), "http" | "https") {
        bail!("OldBoys address is not valid");
    }
    Ok(base)
}

/// The questions in order. `walk` stops at a match and skips the needless ones.
pub fn plan(target: &Target, title: &Title) -> Vec<Query> {
    let names = names(title);
    let mut plan = Vec::new();
    let mut add = |category: u8, text: String, page: u8| plan.push(Query { text, category, page });
    if target.kind == Kind::Movie {
        for name in &names {
            // Few uploads carry an id, so a name without the year is never
            // taken for the film anyway.
            let text = if title.year > 0 { format!("{name} {}", title.year) } else { name.clone() };
            (1..=MAX_PAGE).for_each(|page| add(1, text.clone(), page));
        }
        return plan;
    }
    let Some(name) = names.first() else { return plan };
    let season = format!("S{:02}", target.season);
    // The bare name first: its page serves every episode, and a short one holds
    // the whole series.
    add(2, name.clone(), 1);
    add(2, format!("{name} {season}"), 1);
    add(2, format!("{name} {season}E{:02}", target.episode), 1);
    names[1..].iter().for_each(|other| add(2, format!("{other} {season}"), 1));
    // Danish yearly programmes are uploaded as S2026E02 or 2026.06.10.
    if let Some(day) = danish_day(title) {
        add(2, format!("{name} {}", &day[..4]), 1);
        add(2, format!("{name} {day}"), 1);
    }
    // Last, for spellings such as `S2.E1`.
    (2..=MAX_PAGE).for_each(|page| add(2, name.clone(), page));
    plan
}

/// `2026 06 10`
fn danish_day(title: &Title) -> Option<String> {
    let aired = chrono::DateTime::parse_from_rfc3339(title.aired_at.as_deref()?).ok()?;
    Some(aired.with_timezone(&chrono_tz::Europe::Copenhagen).format("%Y %m %d").to_string()).filter(|day| day.len() == 10)
}

/// The names in upload spelling. A name in another alphabet finds nothing.
fn names(title: &Title) -> Vec<String> {
    let known = [Some(&title.name), title.original_name.as_ref(), title.english_name.as_ref(), title.danish_name.as_ref()];
    let known: Vec<&str> = known.into_iter().flatten().map(String::as_str).collect();
    let mut names: Vec<String> = Vec::new();
    for name in known.iter().map(|n| spell(n, true)).chain(known.iter().map(|n| spell(n, false))) {
        if !name.is_empty() && name.is_ascii() && name.len() <= 200 && names.iter().all(|n| !n.eq_ignore_ascii_case(&name)) {
            names.push(name);
        }
    }
    names.truncate(MAX_NAMES);
    names
}

/// Upload spelling: `Forræder: Under kutten` is `Forraeder Under kutten`. With
/// `digraphs` ø is oe, as most do; without it is o.
fn spell(title: &str, digraphs: bool) -> String {
    let mut out = String::new();
    for c in title.nfc() {
        let pair = match c {
            '\'' | '’' | '‘' | '`' => "",
            'æ' => "ae",
            'Æ' => "Ae",
            'œ' => "oe",
            'Œ' => "Oe",
            'ß' => "ss",
            'þ' => "th",
            'Þ' => "Th",
            'ø' | 'ö' if digraphs => "oe",
            'Ø' | 'Ö' if digraphs => "Oe",
            'å' if digraphs => "aa",
            'Å' if digraphs => "Aa",
            'ä' if digraphs => "ae",
            'Ä' if digraphs => "Ae",
            'ü' if digraphs => "ue",
            'Ü' if digraphs => "Ue",
            'ø' => "o",
            'Ø' => "O",
            'ł' => "l",
            'Ł' => "L",
            'đ' | 'ð' => "d",
            'Đ' | 'Ð' => "D",
            'ı' => "i",
            _ => {
                out.extend(std::iter::once(c).nfd().filter(|c| !is_combining_mark(*c)).map(|c| if c.is_alphanumeric() { c } else { ' ' }));
                continue;
            }
        };
        out.push_str(pair);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

static SPORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^\s*(?:WWE|AEW|NXT|TNA|ROH|NJPW|UFC|Bellator|PFL)\b|\b(?:WrestleMania|SummerSlam|Royal Rumble|Survivor Series|Elimination Chamber)\b",
    )
    .unwrap()
});

/// The owner uses OldBoys for films and series only.
pub fn sport(target: &Target, title: &Title) -> bool {
    let names = [Some(&title.name), title.original_name.as_ref(), title.english_name.as_ref(), title.danish_name.as_ref()];
    matches!(target.id.split(':').next(), Some("ufc" | "boxing" | "wrestling")) || names.into_iter().flatten().any(|n| SPORT.is_match(n))
}
