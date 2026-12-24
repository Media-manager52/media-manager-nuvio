//! Which seasons and episodes a name says the upload holds.
use std::sync::LazyLock;

use regex::Regex;

#[derive(Default)]
pub struct Scope {
    /// Where the season begins in the name; the title ends there.
    pub start: usize,
    pub seasons: Vec<u16>,
    pub episodes: Vec<u16>,
    pub season_pack: bool,
    pub complete_series: bool,
    pub partial_season: bool,
    pub extras: bool,
}

macro_rules! pattern {
    ($name:ident, $text:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($text).unwrap());
    };
}

// All of them read the lower-case name. A Danish broadcaster numbers by year:
// S2026E01.
pattern!(EPISODE, r"(?:^|[^a-z0-9])(s(\d{1,3}|(?:19|20)\d{2})[ ._-]{0,3}e(\d{1,4}))");
// One more episode: glued (E02), after a dot or space (.E02), or joined by a
// dash or plus (-E02, + E02, -S01E02).
pattern!(NEXT, r"^([ ._]*[-+][ ._]*|[ ._]?)(?:s(\d{1,4})[ ._]?)?e(\d{1,4})");
pattern!(BARE_END, r"^-(\d{1,3})");
// "24 S01E01-12-00.A.M" is a clock time.
pattern!(CLOCK, r"^[-.:]\d{2}(?:[^0-9]|$)");
// A number that begins an episode's title: "S04E04-30.Days.Without".
pattern!(
    COUNTED,
    r"^[ ._]+(?:seconds?|minutes?|hours?|days?|nights?|weeks?|months?|years?|miles?|steps?|things?|ways|reasons|angry)(?:[ ._-]|$)"
);
pattern!(CROSS, r"(?:^|[^a-z0-9])((\d{1,2})x(\d{2,3})(?:-(?:\d{1,2}x)?(\d{2,3}))?)(?:$|[^a-z0-9])");
pattern!(SEASON, r"(?:^|[^a-z0-9])(s(\d{1,3}|(?:19|20)\d{2}))(?:$|[^a-z0-9])");
// S01-S05, S01-05, S01.to.S05, S01.S02.S03.
pattern!(SEASONS, r"(?:^|[^a-z0-9])(s\d{1,3}(?:-\d{1,3}|(?:[ ._&+,-]+(?:(?:to|and|og)[ ._]+)?s\d{1,3})+))(?:$|[^a-z0-9])");
pattern!(NAMED, r"(?:^|[^a-z0-9])((seasons?|sæson(?:er)?|saeson(?:er)?|staffel|saison)[ ._-]*(\d{1,2}))(?:$|[^a-z0-9])");
pattern!(
    NAMED_END,
    r"^(?:-|[ ._]*(?:&|\+|,|to[ ._]|and[ ._]|og[ ._]|til[ ._]|-[ ._]*s(?:ea|ae|æ)son)[ ._-]*(?:s(?:ea|ae|æ)son[ ._-]*)?)(\d{1,2})(?:$|[^a-z0-9])"
);
pattern!(NAMED_SPACED_END, r"^[ ._]*-[ ._]*(\d{1,2})(?:$|[^a-z0-9])");
// "S03.2015.E09" too.
pattern!(NAMED_EPISODE, r"^[ ._-]+(?:(?:19|20)\d{2}[ ._-]+)?(?:episode|ep|e|afsnit|folge)[ ._]*(\d{1,4})(?:$|[^a-z0-9])");
// An episode further on: "Staffel_24_Meister_Reisen_Folge_38" is no season.
pattern!(LATER_EPISODE, r"[^a-z0-9](?:episode|ep|e|afsnit|folge)[ ._]*\d{1,3}(?:$|[^a-z0-9])");
// Anime: "S3 - 05".
pattern!(SPACED_EPISODE, r"^[ ._]+-[ ._]+(\d{1,3})(?:v\d)?(?:$|[^a-z0-9])");
pattern!(
    COMPLETE_SEASON,
    r"(?:^|[^a-z0-9])((?:the[ ._-]+)?complete[ ._-]+(first|second|third|fourth|fifth|sixth|seventh|eighth|ninth|tenth|\d{1,2}(?:st|nd|rd|th))[ ._-]+season)(?:$|[^a-z0-9])"
);
pattern!(COMPLETE_SERIES, r"(?:^|[^a-z0-9])((?:the[ ._-]+)?(?:complete[ ._-]+series|(?:komplet|hele)[ ._-]+serien?))(?:$|[^a-z0-9])");
pattern!(EXTRAS, r"^[ ._-]+(?:extras?|bonus|featurettes?|special[ ._-]features)(?:$|[^a-z0-9])");
pattern!(PART, r"^[ ._-]+(?:part|pt|vol|volume|del|dis[ck])[ ._-]?(?:\d{1,2}|i{1,3}|one|two|three|four)(?:$|[^a-z0-9])");

/// A range this long or shorter: S17E01-100.Years is one episode.
const MAX_BARE_SPAN: u16 = 26;

fn number(text: &str) -> u16 {
    text.parse().unwrap_or(0)
}

/// Reads the first season or episode in a lower-case name.
pub fn find(name: &str) -> Option<Scope> {
    if let Some(found) = EPISODE.captures(name) {
        let whole = found.get(1)?;
        let episodes = span(number(&found[2]), &found[3], &name[whole.end()..]);
        return Some(Scope { start: whole.start(), seasons: vec![number(&found[2])], episodes, ..Default::default() });
    }
    if let Some(found) = SEASONS.captures(name)
        && let Some(seasons) = season_list(&found[1])
    {
        let first = SEASON.captures(name).and_then(|c| c.get(1)).map_or(usize::MAX, |m| m.start());
        return Some(Scope { start: found.get(1)?.start().min(first), seasons, complete_series: true, ..Default::default() });
    }
    // "DD5.1x264" is no episode.
    if let Some(found) = CROSS.captures_iter(name).find(|c| !matches!(&c[3], "264" | "265" | "266")) {
        let first = number(&found[3]);
        let last = found.get(4).map_or(first, |m| number(m.as_str()));
        let episodes = if last > first { (first..=last).collect() } else { vec![first] };
        return Some(Scope { start: found.get(1)?.start(), seasons: vec![number(&found[2])], episodes, ..Default::default() });
    }
    if let Some(found) = SEASON.captures(name) {
        let whole = found.get(1)?;
        let rest = &name[whole.end()..];
        // "S03-02" counts down, so the second number is no season.
        let episode = SPACED_EPISODE.captures(rest).or_else(|| NAMED_EPISODE.captures(rest)).or_else(|| NAMED_SPACED_END.captures(rest));
        return Some(one_season(whole.start(), number(&found[2]), episode.map(|c| number(&c[1])), rest));
    }
    if let Some(found) = COMPLETE_SEASON.captures(name) {
        let names = ["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"];
        let season = match names.iter().position(|n| *n == &found[2]) {
            Some(at) => at as u16 + 1,
            None => number(found[2].trim_end_matches(char::is_alphabetic)),
        };
        let whole = found.get(1)?;
        return Some(one_season(whole.start(), season, None, &name[whole.end()..]));
    }
    // "Open Season 3" is a film.
    if let Some(found) =
        NAMED.captures_iter(name).find(|c| !name[..c.get(1).unwrap().start()].trim_end_matches([' ', '.', '_', '-']).ends_with("open"))
    {
        let whole = found.get(1)?;
        let (first, rest) = (number(&found[3]), &name[whole.end()..]);
        let plural = matches!(&found[2], "seasons" | "sæsoner" | "saesoner");
        let end = NAMED_END.captures(rest).or_else(|| plural.then(|| NAMED_SPACED_END.captures(rest)).flatten());
        if let Some(last) = end.map(|c| number(&c[1])).filter(|last| *last > first) {
            return Some(Scope { start: whole.start(), seasons: (first..=last).collect(), complete_series: true, ..Default::default() });
        }
        let episode = NAMED_EPISODE.captures(rest).or_else(|| SPACED_EPISODE.captures(rest)).map(|c| number(&c[1]));
        return Some(one_season(whole.start(), first, episode, rest));
    }
    let found = COMPLETE_SERIES.captures(name)?;
    Some(Scope { start: found.get(1)?.start(), complete_series: true, ..Default::default() })
}

fn one_season(start: usize, season: u16, episode: Option<u16>, rest: &str) -> Scope {
    let mut scope = Scope { start, seasons: vec![season], episodes: episode.into_iter().collect(), ..Default::default() };
    if scope.episodes.is_empty() {
        scope.extras = EXTRAS.is_match(rest);
        scope.partial_season = !scope.extras && (PART.is_match(rest) || LATER_EPISODE.is_match(rest));
        scope.season_pack = !scope.extras && !scope.partial_season;
    }
    scope
}

/// The seasons of "s01-s05" or "s01.s02.s03". None when they do not count
/// upwards or are more than any series has.
fn season_list(text: &str) -> Option<Vec<u16>> {
    let mut seasons: Vec<u16> = vec![];
    let mut range = false;
    for part in text.split_inclusive(|c: char| !c.is_ascii_digit()) {
        let digits = part.trim_end_matches(|c: char| !c.is_ascii_digit());
        if !digits.is_empty() {
            let season = number(digits);
            match seasons.last() {
                Some(&last) if season <= last || season > 100 || season - last > 50 => return None,
                Some(&last) if range => seasons.extend(last + 1..=season),
                _ => seasons.push(season),
            }
            range = false;
        }
        range |= part.ends_with(['-', 't']); // "-" or "to"
    }
    (seasons.len() > 1).then_some(seasons)
}

/// The episodes from the first number and what follows it: E01E02, E17-E18,
/// E01-13. A number that belongs to the episode's title is left out.
fn span(season: u16, first_text: &str, after: &str) -> Vec<u16> {
    let first = number(first_text);
    let single = vec![first];
    let mut listed = vec![first];
    let (mut last, mut rest) = (first, after);
    while let Some(next) = NEXT.captures(rest) {
        let (joint, episode) = (&next[1], number(&next[3]));
        // Cartoon halves may be out of order (S03E25E23), a range only counts
        // upwards, and "s05e20.e603" is a production number.
        if listed.contains(&episode)
            || !joint.is_empty() && episode < last
            || next.get(2).is_some_and(|s| number(s.as_str()) != season)
            || matches!(joint, " " | "." | "_") && episode != last + 1
        {
            break;
        }
        if joint.contains('-') && episode > last + 1 {
            listed.extend(last + 1..=episode)
        } else {
            listed.push(episode)
        }
        last = last.max(episode);
        rest = &rest[next[0].len()..];
    }
    if listed.len() == 1 {
        let Some(bare) = BARE_END.captures(rest) else { return single };
        let end = number(&bare[1]);
        // "S03E04-037" carries the running number of an anime.
        if first_text.len() > 1 && bare[1].len() != first_text.len() || end <= first || end - first > MAX_BARE_SPAN {
            return single;
        }
        rest = &rest[bare[0].len()..];
        if end > first + 1 && COUNTED.is_match(rest) {
            return single;
        }
        listed = (first..=end).collect();
        last = end;
        // S01E01-02-03 names every episode.
        while let Some(more) = BARE_END.captures(rest).filter(|c| number(&c[1]) == last + 1) {
            last += 1;
            listed.push(last);
            rest = &rest[more[0].len()..];
        }
        if CLOCK.is_match(rest) {
            return single;
        }
    }
    if rest.starts_with(char::is_alphanumeric) {
        return single;
    }
    listed.sort_unstable();
    listed
}
