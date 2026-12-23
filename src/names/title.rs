//! Titles in a form where every spelling a release uses is the same.
use std::borrow::Cow;

use unicode_normalization::{UnicodeNormalization, char::decompose_canonical, char::is_combining_mark};

/// A title for comparing: no accents, case or punctuation, `S.W.A.T.` as
/// `swat`, and `&`, "og" and "and" alike. Uploads write ø as `oe` or `o`, å as
/// `aa` or `a`, so those pairs are folded too; the result is not for reading.
///
/// Articles stay: "The Bear" and "Bear" are two titles.
pub fn title_key(title: &str) -> String {
    let title = unescape(title);
    let mut text = String::with_capacity(title.len() + 8);
    for c in title.nfc().flat_map(char::to_lowercase) {
        match c {
            'a'..='z' | '0'..='9' => text.push(c),
            // Uploads drop them: "Dont Look Up".
            '\'' | '’' | '‘' | '`' | '´' | 'ʼ' => {}
            '&' => text.push_str(" and "),
            _ if c.is_ascii() => text.push(' '),
            'æ' | 'ǽ' => text.push_str("ae"),
            'ø' | 'ǿ' => text.push('o'),
            'œ' => text.push_str("oe"),
            'ß' => text.push_str("ss"),
            'þ' => text.push_str("th"),
            'ð' | 'đ' => text.push('d'),
            'ł' => text.push('l'),
            'ı' => text.push('i'),
            _ if is_combining_mark(c) => {
                // In other scripts the mark is part of the letter.
                if !text.ends_with(|last: char| last.is_ascii()) {
                    text.push(c);
                }
            }
            _ if c.is_alphanumeric() => {
                let mut base = None;
                decompose_canonical(c, |part| base = base.or(Some(part)));
                text.push(base.filter(char::is_ascii_alphanumeric).unwrap_or(c));
            }
            _ => text.push(' '),
        }
    }

    let mut key = String::with_capacity(text.len());
    let mut after_initial = false;
    for word in text.split_whitespace() {
        let word = if matches!(word, "og" | "och" | "und") { "and" } else { word };
        let initial = word.len() == 1 && word.as_bytes()[0].is_ascii_alphabetic();
        if !key.is_empty() && !(initial && after_initial) {
            key.push(' ');
        }
        after_initial = initial;
        if initial {
            key.push_str(word);
            continue;
        }
        let mut last = ' ';
        for c in word.chars() {
            if !matches!((last, c), ('a', 'e' | 'a') | ('o' | 'u', 'e')) {
                key.push(c);
                last = c;
            }
        }
    }
    key
}

/// Some indexers escape a name once or twice (`Law &amp;amp; Order`).
pub fn unescape(text: &str) -> Cow<'_, str> {
    let mut text = Cow::Borrowed(text);
    for _ in 0..3 {
        if !(text.contains('&') && text.contains(';')) {
            break;
        }
        let mut next = text.replace("&amp;", "&");
        for (entity, c) in [("&quot;", "\""), ("&apos;", "'"), ("&#39;", "'"), ("&#039;", "'"), ("&lt;", "<"), ("&gt;", ">")] {
            if next.contains(entity) {
                next = next.replace(entity, c);
            }
        }
        text = Cow::Owned(next);
    }
    text
}
