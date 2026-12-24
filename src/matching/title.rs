//! Comparing titles with release names, word by word.
//!
//! Not `names::title_key`: a title needs several spellings here (Hjørring is
//! uploaded as Hjoerring and Hjorring), and the rules look at the words after it.
use std::sync::LazyLock;

use chrono::NaiveDate;
use regex::Regex;
use unicode_normalization::UnicodeNormalization;

/// Lower-case words without accents. `digraphs` writes ø as oe and å as aa, as
/// many uploads do. A leading "the" is dropped: uploads leave it out or add it.
fn words(text: &str, digraphs: bool) -> Vec<String> {
    let mut folded = String::with_capacity(text.len());
    for letter in text.to_lowercase().nfc() {
        match letter {
            '\'' | '’' | '‘' | '`' | 'ʻ' | 'ʼ' => {}
            'ø' | 'ö' if digraphs => folded.push_str("oe"),
            'ä' if digraphs => folded.push_str("ae"),
            'å' if digraphs => folded.push_str("aa"),
            'ü' if digraphs => folded.push_str("ue"),
            'æ' => folded.push_str("ae"),
            'œ' => folded.push_str("oe"),
            'ß' => folded.push_str("ss"),
            'þ' => folded.push_str("th"),
            'ø' => folded.push('o'),
            'ł' => folded.push('l'),
            'đ' | 'ð' => folded.push('d'),
            'ı' => folded.push('i'),
            _ => folded.push(letter),
        }
    }
    // Only the accents of European letters: marks in Japanese are part of the letter.
    let folded: String = folded.nfd().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).nfc().collect();
    let mut words: Vec<String> = folded.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(Into::into).collect();
    if words.len() > 1 && words[0] == "the" {
        words.remove(0);
    }
    words
}

/// Some indexers escape names once or twice (`Law &amp;amp; Order`).
pub fn release_words(name: &str) -> Vec<String> {
    words(&name.replace("&amp;", "&").replace("&amp;", "&").replace("&#39;", "'").replace("&apos;", "'"), false)
}

/// The ways an upload may write a title: ø as o or oe, `&` left out or as
/// "and"/"og", S.W.A.T. as SWAT M*A*S*H as MASH and
/// 3-D as 3D.
pub fn spellings(title: &str) -> Vec<Vec<String>> {
    static INITIALS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:\pL[.*]){2,}(?:\pL\b)?").unwrap());
    let joined = INITIALS.replace_all(title, |found: &regex::Captures| found[0].replace(['.', '*'], "") + " ").replace("3-D", "3D");
    let mut all = Vec::new();
    for text in [title, &joined] {
        for and in ["&", " and ", " og "] {
            for digraphs in [true, false] {
                let spelling = words(&text.replace('&', and), digraphs);
                if !spelling.is_empty() && !all.contains(&spelling) {
                    all.push(spelling);
                }
            }
        }
    }
    all
}

/// Whether the name begins with "The", and whether one word is all the rest.
pub fn article(name: &str) -> (bool, bool) {
    let the = name.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty()).is_some_and(|w| w.eq_ignore_ascii_case("the"));
    (the, words(name, false).len() < 2)
}

/// A quick look at the first letter, before every spelling is compared.
pub fn begins_like(release: &[String], name: &str) -> bool {
    let first = |words: &[String]| words.first().and_then(|w| w.chars().next());
    first(release).is_some() && first(release) == first(&words(name, false))
}

/// May this other name be enough without an id? One word never is:
/// "Pinocchio" from 2022 is both Disney's and "Guillermo del Toro's Pinocchio".
/// A series has seldom a year in its uploads, so there no part of its own name
/// is either: "Darkness: Those Who Kill" is not "Those Who Kill".
pub fn telling(name: &str, own: &[&str], film: bool) -> bool {
    let name = words(name, false);
    name.len() > 1 && (film || !own.iter().any(|own| words(own, false).windows(name.len()).any(|part| part == name)))
}

/// How many words of the release the longest matching name takes; 0 when it
/// does not begin with any of them. With `year` (0: none) the title's own year may stand last:
/// "WWE SummerSlam 2026: Sunday" is uploaded as WWE.SummerSlam.Sunday.2026.
pub fn longest_prefix(release: &[String], names: &[&str], year: u16) -> usize {
    let year = year.to_string();
    let mut longest = 0;
    for mut spelling in names.iter().flat_map(|name| spellings(name)) {
        if release.starts_with(&spelling) {
            longest = longest.max(spelling.len());
        }
        let at: Vec<usize> = (1..spelling.len()).filter(|i| year != "0" && spelling[*i] == year).collect();
        if let [at] = at[..] {
            let moved = spelling.remove(at);
            spelling.push(moved);
            if release.starts_with(&spelling) {
                longest = longest.max(spelling.len());
            }
        }
    }
    longest
}

pub fn is_year(word: &str) -> bool {
    word.len() == 4 && (word.starts_with("19") || word.starts_with("20")) && word.bytes().all(|b| b.is_ascii_digit())
}

/// Every `2026 11 27` in a name, with the place of its year.
pub fn dates(words: &[String]) -> Vec<(usize, NaiveDate)> {
    let date = |w: &[String]| {
        let whole = is_year(&w[0]) && w[1].len() == 2 && w[2].len() == 2;
        whole.then(|| NaiveDate::from_ymd_opt(w[0].parse().ok()?, w[1].parse().ok()?, w[2].parse().ok()?)).flatten()
    };
    words.windows(3).enumerate().filter_map(|(i, w)| Some((i, date(w)?))).collect()
}
