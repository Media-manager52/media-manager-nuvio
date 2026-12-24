//! Is this upload the asked film or episode? Pure.
//!
//! The name must begin with one of the title's names, and something must prove
//! it is that title and not a namesake: an id from the indexer, the year, or
//! for Danish series the exact name with a Danish tag. When unsure: no.
mod sports;
#[cfg(test)]
mod tests;
mod title;

use std::sync::LazyLock;

use chrono::{DateTime, Datelike, NaiveDate};
use regex::Regex;

use crate::model::{Kind, NameFacts, Release, Target, Title};

/// True only when the upload is, or contains, exactly the asked target.
pub fn matches(target: &Target, title: &Title, release: &Release, facts: &NameFacts) -> bool {
    let danish = facts.audio.iter().chain(&facts.subtitles).any(|language| language == "da");
    is_target(target, title, release, facts, danish)
}

/// OldBoys gives no ids and is all Danish and Nordic, so there a series may
/// also be known by its exact name and NORDiC.
pub fn matches_oldboys(target: &Target, title: &Title, release: &Release, facts: &NameFacts) -> bool {
    is_target(target, title, release, facts, true)
}

/// `danish`: the exact name is enough to know a series by.
fn is_target(target: &Target, title: &Title, release: &Release, facts: &NameFacts, danish: bool) -> bool {
    let id = same_id(target, title, release);
    if id == Some(false) {
        return false;
    }
    let names: Vec<&str> = [Some(&title.name), title.original_name.as_ref(), title.english_name.as_ref(), title.danish_name.as_ref()]
        .into_iter()
        .flatten()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .collect();
    let words = title::release_words(&release.name);
    if let Some(answer) = sports::matches(target, title, &names, &words, facts) {
        return answer;
    }
    // "Runner" and "The Runner" are two films of 2026; with more words nobody
    // makes that difference.
    let the = title::article(&release.name).0;
    let same_article = |name: &&str| id.is_some() || !matches!(title::article(name), (has, true) if has != the);
    let mut names: Vec<&str> = names.into_iter().filter(same_article).collect();
    let known_as = |names: &[&str], danish: bool| match target.kind {
        Kind::Movie => film(title, names, &release.name, &words, facts, id.is_some(), danish && facts.audio.iter().any(|a| a == "da")),
        Kind::Series => {
            let matched = title::longest_prefix(&words, names, 0);
            matched > 0
                && (id.is_some() || names_series(title, names, &words, matched, danish))
                && episode(target, title, &words, release, facts)
        }
    };
    if known_as(&names, danish) {
        return true;
    }
    // What it is called elsewhere may be the name of something else here.
    let film = target.kind == Kind::Movie;
    let telling = |name: &&str| title::begins_like(&words, name) && (id.is_some() || title::telling(name, &names, film));
    let others: Vec<&str> = title.other_names.iter().map(String::as_str).filter(telling).collect();
    names.extend(&others);
    !others.is_empty() && known_as(&names, danish && !film)
}

/// None when the indexer gave no id we can compare. One wrong id is enough to
/// refuse; 0 is how indexers write "unknown".
fn same_id(target: &Target, title: &Title, release: &Release) -> Option<bool> {
    // Indexers pad IMDb numbers to different widths, with and without `tt`.
    let imdb = |id: &str| id.trim().trim_start_matches("tt").parse::<u32>().ok();
    let own_tmdb = target.id.strip_prefix("tmdb:").and_then(|id| id.parse().ok());
    let pairs = [
        (title.imdb.as_deref().and_then(imdb).or_else(|| imdb(&target.id)), release.imdb.as_deref().and_then(imdb)),
        (title.tmdb.or(own_tmdb), release.tmdb),
        (title.tvdb, release.tvdb),
    ];
    let mut same = None;
    for (ours, theirs) in pairs {
        match (ours.filter(|n| *n > 0), theirs.filter(|n| *n > 0)) {
            (Some(ours), Some(theirs)) if ours == theirs => same = Some(true),
            (Some(_), Some(_)) => return Some(false),
            _ => {}
        }
    }
    same
}

fn film(title: &Title, names: &[&str], raw: &str, words: &[String], facts: &NameFacts, same_id: bool, danish: bool) -> bool {
    // A series can share the film's name and year.
    if !facts.seasons.is_empty() || !facts.episodes.is_empty() || facts.extras {
        return false;
    }
    let matched = title::longest_prefix(words, names, title.year);
    if matched == 0 {
        return false;
    }
    let rest = &words[matched..];
    // Ids can be mislabelled, so another year right after the title refuses a
    // remake even then. One year apart is a festival or cinema difference.
    let year = rest.first().filter(|w| w.len() == 4).and_then(|w| w.parse::<u16>().ok()).filter(|y| (1888..2200).contains(y));
    if title.year > 0 && year.is_some_and(|y| y.abs_diff(title.year) > 1) {
        return false;
    }
    // Nothing says which file in a box set is the asked film.
    !box_set(raw, rest) && (same_id || carries_year(title.year, names, words, matched, danish))
}

/// Words that may stand between a film's title and its year. Any other word
/// makes it another film: `Logan.Lucky.2017` is not `Logan`.
const NEUTRAL: &str = " aka the movie film a edition version cut \
    extended uncut unrated uncensored director directors dc theatrical roadshow final ultimate special limited \
    remastered remaster restored remuxed anniversary criterion collection collectors collector colorized imax open matte \
    internal repack proper real rerip complete retail hybrid custom 3d 4k uhd hdr hdr10 dv \
    bluray blu ray bdrip brrip bdremux remux web dl webdl webrip dvdrip dvd hdtv x264 x265 h264 h265 h 264 265 hevc avc xvid \
    multi dual ml dubbed dub subbed subs sub audio nl en eng english danish dansk nordic nordisk dkdub dandub dansub dksubs dk dan \
    swedish norwegian finnish icelandic german french truefrench vostfr italian ita spanish castellano latino portuguese nortekst norvid \
    dutch nederlands flemish polish czech hungarian russian japanese korean hindi chinese ";

fn listed(list: &str, word: &str) -> bool {
    list.contains(&format!(" {word} "))
}

/// The name is the title followed by its year, with nothing between them that
/// makes it another film.
fn carries_year(year: u16, names: &[&str], words: &[String], matched: usize, danish: bool) -> bool {
    static PICTURE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{3,4}[pi]$").unwrap());
    static ORDINAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{1,3}(?:st|nd|rd|th)$").unwrap());
    let year = year.to_string();
    if year == "0" || !words.contains(&year) {
        return false;
    }
    if words[..matched].contains(&year) {
        return true; // `WWE Crown Jewel 2026`: the title holds its own year.
    }
    let rest = &words[matched..];
    let mut i = 0;
    while i < rest.len() {
        let word = rest[i].as_str();
        if word == year || word == "aka" {
            return true;
        }
        if PICTURE.is_match(word) {
            return rest[i..].contains(&year); // Only tags follow the resolution.
        }
        let next = rest.get(i + 1).map_or("", String::as_str);
        if matches!(word, "part" | "pt" | "chapter") && matches!(next, "one" | "1" | "i") {
            i += 1;
        } else if !(listed(NEUTRAL, word) || ORDINAL.is_match(word) || i == 0 && matches!(word, "1" | "i")) {
            // `Druk.Another.Round.2020` carries two of the film's names.
            let again = title::longest_prefix(&rest[i..], names, 0);
            if again == 0 {
                // `Barken.Margrethe.af.Danmark.1934.DANiSH`: a Danish upload may
                // add the subtitle. One word alone is too little to go by.
                return matched > 1 && danish;
            }
            i += again - 1;
        }
        i += 1;
    }
    false
}

/// Several films in one upload: `Toy.Story.Trilogy`, `Toy.Story.1995-2019`.
/// `Criterion.Collection` is one film.
fn box_set(raw: &str, rest: &[String]) -> bool {
    static SET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:(?:di|duo|tri|quadri|quadro|quadra|tetra|penta|hexa|hepta|octa|antho)log(?:y|ie|ia|ies)|boxset)$").unwrap()
    });
    static YEARS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"((?:19|20)\d{2})[ ._)\]]*(?:-|–|to)[ ._(\[]*((?:19|20)\d{2})(?:$|[^0-9p\-]|-\D)").unwrap());
    static DATE_TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[ ._\-]\d{2}[ ._\-]\d{2}(?:[^0-9]|$)").unwrap());
    const LEAD: &str = " complete movie movies film films cut cuts remastered ultimate saga the 4k uhd bluray danish dansk nordic ";
    let number = |w: &str| w.len() <= 2 && w.bytes().all(|b| b.is_ascii_digit());
    for (i, word) in rest.iter().enumerate() {
        if title::is_year(word) {
            if let Some(span) = YEARS.captures(raw)
                && span[1] == **word
                && !DATE_TAIL.is_match(&raw[span.get(2).map_or(0, |m| m.end())..])
            {
                // `(2016-2017)` is one film: its cinema and its disc year.
                return span[2].parse::<u16>().unwrap_or(0) > word.parse::<u16>().unwrap_or(0) + 1;
            }
            let after = &rest[i + 1..];
            let first = if after.first().is_some_and(|w| title::is_year(w)) { after.get(1) } else { after.first() };
            return first.is_some_and(|w| SET.is_match(w) || w == "collection");
        }
        let box_word = word == "box" && rest.get(i + 1).is_some_and(|w| w == "set");
        let collection = word == "collection" && (i == 0 || listed(LEAD, &rest[i - 1]) || number(&rest[i - 1]));
        if SET.is_match(word) || box_word || collection {
            return true;
        }
    }
    false
}

fn episode(target: &Target, title: &Title, words: &[String], release: &Release, facts: &NameFacts) -> bool {
    if facts.extras {
        return false;
    }
    if let Some(answer) = by_calendar(target, title, words, facts) {
        return answer;
    }
    let indexer_season = release.season.filter(|n| *n > 0);
    let indexer_episode = release.episode.filter(|n| *n > 0);
    // The one number an indexer gives a double episode or several seasons is
    // arbitrary; otherwise it must agree with the name.
    let season_agrees = facts.seasons.len() > 1 || indexer_season.is_none_or(|n| n == target.season);
    let episode_agrees = facts.episodes.len() > 1 || indexer_episode.is_none_or(|n| n == target.episode);
    if !season_agrees || !episode_agrees {
        return false;
    }
    match (facts.seasons.as_slice(), facts.episodes.as_slice()) {
        ([], []) => indexer_season.is_some() && indexer_episode.is_some(),
        ([], _) => false,
        (seasons, []) => seasons.contains(&target.season) && (facts.season_pack || facts.complete_series) && !facts.partial_season,
        ([season], episodes) => *season == target.season && episodes.contains(&target.episode),
        // `S01.Specials.S00E01E02`: which season the numbers belong to is a guess.
        _ => false,
    }
}

/// Without an id a series is known by its first year, or by its exact name
/// with a Danish tag; a Danish series also by `DK`. Any other word before the
/// season is a spin-off or a namesake.
fn names_series(title: &Title, names: &[&str], words: &[String], matched: usize, danish: bool) -> bool {
    static SCOPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:s\d{1,4}(?:e\d{1,4})*|\d{1,2}x\d{2,3}|season|saeson)$").unwrap());
    let rest = &words[matched..];
    let dates = title::dates(rest);
    let Some(scope) = (0..rest.len()).find(|i| SCOPE.is_match(&rest[*i]) || dates.iter().any(|(at, _)| at == i)) else {
        return false;
    };
    let year = title.year.to_string();
    let known = |w: &String| title.year > 0 && *w == year || listed(" complete us uk au nz ca dk bbc aka ", w);
    let from_denmark = title.original_language.as_deref() == Some("da") && scope == 1 && listed(" dk danmark denmark ", &rest[0]);
    // `Warrior.AKA.Kriger.2018.S01` carries two of its names.
    let only_known = || {
        let mut between = &rest[..scope];
        while let Some(word) = between.first() {
            let skip = if known(word) { 1 } else { title::longest_prefix(between, names, 0) };
            if skip == 0 {
                return false;
            }
            between = &between[skip..];
        }
        true
    };
    // The year may be in the name we know it by: "Borgen (2010)".
    scope == 0 && danish || from_denmark || title.year > 0 && words.contains(&year) && only_known()
}

/// Danish programmes are also uploaded by date (`2026.06.10`) or by year and
/// number (`S2026E02`). None when the name's or the indexer's ordinary numbers
/// must decide.
fn by_calendar(target: &Target, title: &Title, words: &[String], facts: &NameFacts) -> Option<bool> {
    static YEARLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^s((?:19|20)\d{2})e(\d{1,3})$").unwrap());
    static MORE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^e?\d{1,3}$").unwrap());
    if facts.seasons.iter().any(|season| *season < 1900) {
        return None;
    }
    let dates = title::dates(words);
    let yearly: Vec<_> = words.iter().enumerate().filter_map(|(i, w)| Some((i, YEARLY.captures(w)?))).collect();
    // `S2026E01-E02` and `2026.06.10.E01`: more than one thing is named.
    let alone = |next: usize| words.get(next).is_none_or(|w| !MORE.is_match(w));
    match (yearly.as_slice(), dates.as_slice()) {
        ([], []) => None,
        ([], [(at, date)]) => air_day(title).map(|day| day == *date && alone(at + 3)),
        ([], _) => None,
        ([(at, found)], []) => {
            let (year, number) = (found[1].parse::<i32>().ok()?, found[2].parse::<u16>().ok()?);
            // The number counts within the year. It is the asked season's own
            // number only when the show has had exactly one season every year.
            let one_a_year = title.year > 0 && target.season > 0 && i32::from(title.year) + i32::from(target.season) - 1 == year;
            Some(one_a_year && number == target.episode && alone(at + 1) && air_day(title).is_some_and(|day| day.year() == year))
        }
        _ => Some(false),
    }
}

/// The day uploads name the episode by, when it is certain. The air time of an
/// American evening show is two dates, and the wrong one is the neighbouring
/// episode; a day without a time arrives as midnight UTC.
fn air_day(title: &Title) -> Option<NaiveDate> {
    let aired = DateTime::parse_from_rfc3339(title.aired_at.as_deref()?.trim()).ok()?;
    let danish = aired.with_timezone(&chrono_tz::Europe::Copenhagen).date_naive();
    let american = aired.with_timezone(&chrono_tz::America::New_York).date_naive();
    (title.original_language.as_deref() == Some("da") || danish == american).then_some(danish)
}
