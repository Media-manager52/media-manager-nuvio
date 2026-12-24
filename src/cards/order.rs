//! Which choice comes first, and which are shown at all.
use std::{cmp::Reverse, collections::HashMap};

use super::{
    Facts, MAX_CARDS, Ranking, Speech, Subtitles,
    facts::{Unwanted, WATCHABLE},
    text::{self, Role},
};
use crate::model::{Candidate, Kind, Target, Title, Viewer};

struct Row {
    facts: Facts,
    copy: Candidate,
    role: Role,
    /// Its place before the list was cut to what a TV shows.
    place: usize,
}

pub fn rank(viewer: &Viewer, target: &Target, title: &Title, candidates: Vec<Candidate>) -> Ranking {
    let kids = viewer.person.profile.children();
    let mut rows: Vec<Row> = candidates
        .into_iter()
        .map(|copy| Row { facts: Facts::read(viewer, target, title, &copy), copy, role: Role::Plain, place: 0 })
        .collect();
    // A TV without Dolby Vision shows these in purple and green.
    let wrong_colours = |r: &Row| r.facts.unwanted == Unwanted::DolbyVisionOnly;
    if viewer.person.dolby_vision == Some(false) && !rows.iter().all(wrong_colours) {
        rows.retain(|r| !wrong_colours(r));
    }
    let by_key = |r: &Row| Reverse(key(&r.facts, &r.copy, target, kids));
    rows.sort_by_cached_key(by_key);
    let (mut rows, same) = merge(rows);
    // The copy that was kept can say less than the one that gave it its place.
    rows.sort_by_cached_key(by_key);
    let roles = roles(&rows.iter().map(|r| (&r.facts, &r.copy)).collect::<Vec<_>>(), target, kids);
    for (row, role) in rows.iter_mut().zip(roles) {
        row.role = role;
    }
    if !kids {
        rows.sort_by_key(|r| match r.role {
            Role::Ready if leads(&r.facts, &r.copy, target) > 0 && r.facts.unwanted == Unwanted::No => 0,
            // The best copy is not held back by others that are also here.
            Role::Recommended if r.facts.starts_at_once(&r.copy) => 1,
            Role::Ready if r.facts.unwanted == Unwanted::No => 2,
            Role::Recommended => 3,
            Role::Smaller => 4,
            _ => 5,
        });
    }
    if has_preference(viewer) {
        rows.sort_by_cached_key(|r| Reverse(preference(r, viewer)));
    }
    for (place, row) in rows.iter_mut().enumerate() {
        row.place = place;
    }
    let (mut shown, mut rest) = trim(rows, target, kids);
    keep_hd(&mut shown, kids);
    rest.extend(shown.split_off(shown.len().min(MAX_CARDS)));
    rest.sort_by_key(|r| r.place);
    let copies = |rows: Vec<Row>| rows.into_iter().map(|r| r.copy);
    Ranking { shown: copies(shown).collect(), rest: same.into_iter().chain(copies(rest)).collect() }
}

/// The whole order in one key; the first difference decides, bigger is first.
fn key(f: &Facts, c: &Candidate, target: &Target, kids: bool) -> [i64; 21] {
    let child = |value: i64| if kids { value } else { 0 };
    let series = |value: i64| if target.kind == Kind::Series { value } else { 0 };
    let subtitles = f.subtitles as i64;
    [
        // A child gets Danish speech first, read in this very file before the rest.
        child(spoken(f, kids)),
        -(f.unwanted as i64),
        // What is already here: the season pack in use, then the library.
        leads(f, c, target),
        child((f.speech == Speech::Measured) as i64),
        c.ready.is_some() as i64,
        !f.several_seasons as i64,
        -(f.fight_part as i64),
        // A name that is silent about a foreign film is hardly ever Danish, so it
        // must not come before English with Danish text.
        child(f.speech.max(Speech::Unknown) as i64),
        series(f.danish() as i64),
        series(hoped(f)),
        // One grab covers the season and makes the next episode start at once,
        // but never at the cost of Danish.
        series(f.good_pack as i64),
        series(!f.several_episodes as i64),
        f.picture.rank as i64,
        f.danish() as i64,
        (f.subtitles != Subtitles::No) as i64,
        f.source as i64,
        match f.range {
            "Dolby Vision" => 3,
            "HDR10+" => 2,
            "" => 0,
            _ => 1,
        },
        f.sound_rank as i64,
        c.release.size as i64,
        c.measured.is_some() as i64,
        subtitles,
    ]
}

/// How sure Danish subtitles are, before the picture counts. An indexer that
/// lists others is no reason to choose a worse picture nobody knows about.
fn hoped(f: &Facts) -> i64 {
    f.subtitles.max(Subtitles::Unknown) as i64
}

/// Danish speech as a card shows it: 2 with the tick children's cards have,
/// 1 without, 0 none.
fn spoken(f: &Facts, kids: bool) -> i64 {
    match f.speech {
        Speech::Measured if kids && !f.inherited => 2,
        Speech::Measured | Speech::Claimed => 1,
        _ => 0,
    }
}

/// One card per file: the same file is posted under several names, and only
/// the overhead of the upload differs. The copy that is here or was read is
/// kept, else the one with the best Danish. Returns the copies left out.
fn merge(entries: Vec<Row>) -> (Vec<Row>, Vec<Candidate>) {
    let (mut kept, mut same): (Vec<Row>, Vec<Candidate>) = Default::default();
    let known = |Row { copy: c, .. }: &Row| (c.library, c.ready.is_some(), c.measured.is_some());
    for mut entry in entries {
        match kept.iter_mut().find(|k| same_file(k, &entry)) {
            None => kept.push(entry),
            Some(old) => {
                if known(&entry) > known(old) {
                    std::mem::swap(old, &mut entry);
                }
                same.push(entry.copy);
            }
        }
    }
    (kept, same)
}

fn same_file(Row { facts: fa, copy: a, .. }: &Row, Row { facts: fb, copy: b, .. }: &Row) -> bool {
    if a.facts.season_pack != b.facts.season_pack || fa.several_seasons != fb.several_seasons || fa.several_episodes != fb.several_episodes
    {
        return false;
    }
    if a.ready.is_some() && a.ready == b.ready {
        return true;
    }
    let (x, y) = (a.release.size, b.release.size);
    let same_size = x > 0 && y > 0 && x.abs_diff(y) as f64 <= 0.001 * x.max(y) as f64;
    // "Film.GERMAN" and "Film.ENGLISH" of one size are two files.
    let languages = |c: &Candidate| {
        let mut named = c.facts.audio.clone();
        named.sort();
        named
    };
    let (la, lb) = (languages(a), languages(b));
    same_size
        && fa.picture == fb.picture
        && fa.fight_part == fb.fight_part
        && fa.unwanted == fb.unwanted
        && (la.is_empty() || lb.is_empty() || la == lb)
}

/// 2 a prepared season pack, 1 a library file, 0 everything else.
fn leads(f: &Facts, c: &Candidate, target: &Target) -> i64 {
    let pack = (c.facts.season_pack || f.several_seasons) && !f.several_episodes;
    match () {
        _ if c.library => 1,
        _ if target.kind == Kind::Series && c.ready.is_some() && pack && f.unwanted == Unwanted::No => 2,
        _ => 0,
    }
}

/// The best of what the search found: Danish first, but never for a poor
/// picture; then a season pack; then resolution. For a child the list's own
/// order already is that.
fn best(list: &[(&Facts, &Candidate)], target: &Target, kids: bool) -> Option<usize> {
    let worth = |f: &Facts| {
        let series = target.kind == Kind::Series;
        [
            -(f.unwanted as i64),
            (!f.several_seasons && f.fight_part == 0) as i64,
            (f.picture.rank >= WATCHABLE) as i64,
            f.danish() as i64,
            if series { hoped(f) } else { 0 },
            (series && f.good_pack) as i64,
            f.picture.rank as i64,
        ]
    };
    let mut found = list.iter().enumerate().filter(|(_, (f, c))| leads(f, c, target) == 0);
    if kids { found.next() } else { found.min_by_key(|(_, (f, _))| Reverse(worth(f))) }.map(|(i, _)| i)
}

/// What each card of a list is for.
pub fn roles(list: &[(&Facts, &Candidate)], target: &Target, kids: bool) -> Vec<Role> {
    let best = best(list, target, kids);
    let mut ready = 0;
    let mut roles: Vec<Role> = list
        .iter()
        .enumerate()
        .map(|(i, (f, c))| match () {
            _ if leads(f, c, target) > 0 => Role::Ready,
            _ if Some(i) == best => Role::Recommended,
            _ if f.starts_at_once(c) && (kids || ready < 2) => {
                ready += 1;
                Role::Ready
            }
            _ => Role::Plain,
        })
        .collect();
    if let Some(light) = best.filter(|_| !kids).and_then(|best| smaller(list, &roles, best, target)) {
        roles[light] = Role::Smaller;
    }
    roles
}

/// The smallest good 1080p copy that is clearly lighter than the best one,
/// with the same Danish; beside a 4K copy one without Danish will do.
fn smaller(list: &[(&Facts, &Candidate)], roles: &[Role], best: usize, target: &Target) -> Option<usize> {
    let (top, copy) = list[best];
    let is_4k = top.picture.rank >= 6;
    // The size of a season says nothing about one episode.
    let pack = |f: &Facts, c: &Candidate| c.facts.season_pack || f.several_seasons || f.several_episodes;
    if copy.release.size == 0 || pack(top, copy) || !is_4k && list.len() < 4 {
        return None;
    }
    let floor = if target.kind == Kind::Series { 400 << 20 } else { 2 << 30 };
    let light = |f: &Facts, c: &Candidate| {
        c.release.size >= floor
            && c.release.size as f64 <= 0.6 * copy.release.size as f64
            && f.picture.rank == 4
            && f.source >= 3
            && f.unwanted == Unwanted::No
            && f.fight_part == 0
            && !pack(f, c)
    };
    list.iter()
        .enumerate()
        .filter(|(i, (f, c))| roles[*i] == Role::Plain && light(f, c) && (is_4k || f.danish() >= top.danish()))
        .max_by_key(|(_, (f, c))| (f.danish(), Reverse(c.release.size)))
        .map(|(i, _)| i)
}

fn has_preference(viewer: &Viewer) -> bool {
    matches!(viewer.person.device.as_str(), "4k" | "hd" | "mobile")
        || matches!(viewer.person.language.as_str(), "danish_audio" | "danish_subtitles")
}

/// The person's own language and TV come before the common order.
fn preference(Row { facts: f, copy: c, .. }: &Row, viewer: &Viewer) -> [i64; 6] {
    let kids = viewer.person.profile.children();
    let speech = spoken(f, kids);
    let language = match viewer.person.language.as_str() {
        "danish_audio" => speech,
        "danish_subtitles" if f.subtitles == Subtitles::Yes => 2,
        "danish_subtitles" if matches!(f.subtitles, Subtitles::Tagged | Subtitles::Conflicting) && speech == 0 => 1,
        _ => 0,
    };
    let hd = matches!(f.picture.rank, 3 | 4);
    let one_file = !(c.facts.season_pack || f.several_seasons || f.several_episodes) && c.release.size > 0;
    let device = viewer.person.device.as_str();
    let [picture, light, hdr, sound] = match device {
        _ if f.unwanted != Unwanted::No || f.cam || f.fight_part > 0 => [-1, i64::MIN, 0, 0],
        "4k" => [f.picture.rank as i64, 0, matches!(f.range, "Dolby Vision" | "HDR" | "HDR10+") as i64, f.sound.contains("Atmos") as i64],
        // Formats every TV and phone plays by itself.
        "hd" | "mobile" if hd => [
            2 + (device == "hd" && f.picture.rank == 4) as i64,
            if device == "mobile" && one_file { -(c.release.size as i64) } else { i64::MIN },
            0,
            (f.sound.contains("AAC")
                || f.sound.contains("Dolby Digital") && !f.sound.contains("Digital+")
                || f.sound.to_lowercase().contains("stereo")) as i64,
        ],
        "hd" | "mobile" => [matches!(f.picture.rank, 1 | 2) as i64, i64::MIN, 0, 0],
        _ => [0; 4],
    };
    [language, if kids { speech } else { 0 }, picture, light, hdr, sound]
}

/// One of those that would look the same on the screen, and a few of each
/// resolution. The first card of each part of a fight night stays.
fn trim(rows: Vec<Row>, target: &Target, kids: bool) -> (Vec<Row>, Vec<Row>) {
    let mut looks: HashMap<String, usize> = HashMap::new();
    let mut tiers = [0; 7];
    let mut parts = [false; 3];
    rows.into_iter().partition(|Row { facts, copy, role, .. }| {
        let first_part = !std::mem::replace(&mut parts[facts.fight_part as usize], true);
        let mut without_size = copy.clone();
        without_size.release.size = 0;
        let look = text::name(facts, *role, kids) + "|" + &text::body(target, &without_size, facts, *role, kids);
        let look = looks.entry(look).or_default();
        let tier = &mut tiers[facts.picture.rank as usize];
        let cap = if matches!(facts.picture.rank, 4 | 6) { 4 } else { 2 };
        let keep = *role != Role::Plain || first_part || *look == 0 && *tier < cap;
        if keep && *role == Role::Plain {
            *look += 1;
            *tier += 1;
        }
        keep
    })
}

/// When 4K fills the few places, the best HD copy moves up to second place, so
/// that a TV which cannot play the first card has another. Danish speech is
/// never pushed out for it, and a copy of unknown quality does not count.
fn keep_hd(list: &mut [Row], kids: bool) {
    let hd = |r: &Row| matches!(r.facts.picture.label, "1080p" | "1080i" | "720p");
    let higher = |r: &Row| matches!(r.facts.picture.label, "2160p" | "1440p");
    let seen = &list[..list.len().min(MAX_CARDS)];
    if list.len() < 2 || !seen.iter().any(higher) || seen.iter().any(hd) && !higher(&list[0]) {
        return;
    }
    let speech = |r: &Row| spoken(&r.facts, kids);
    let small = |r: &Row| r.role == Role::Smaller;
    let good = |r: &Row| hd(r) && r.facts.fight_part == 0 && r.facts.unwanted == Unwanted::No && !r.facts.cam;
    let worth = |r: &Row| (speech(r), r.facts.subtitles == Subtitles::Yes, r.facts.picture.label == "1080p", !small(r));
    let candidates = list.iter().enumerate().skip(1).filter(|(_, r)| good(r));
    let Some((from, _)) = candidates.min_by_key(|(_, r)| Reverse(worth(r))) else { return };
    let last = MAX_CARDS - 1;
    if from > last && speech(&list[last]) > speech(&list[from]) {
        return;
    }
    let to = (1..from).find(|at| speech(&list[*at]) <= speech(&list[from])).unwrap_or(from);
    list[to..=from].rotate_right(1);
    if to != 1 || list.len() <= last || small(&list[to]) {
        return;
    }
    // The light copy takes the last place, unless a better one is there.
    if let Some(light) = (2..list.len()).find(|i| small(&list[*i]))
        && light != last
        && speech(&list[last]) == speech(&list[light])
        && list[last].copy.ready.is_none()
    {
        list.swap(light, last);
    }
}
