//! Which choice comes first, and which are shown at all.
use std::{cmp::Reverse, collections::HashMap};

use super::{
    Facts, MAX_CARDS, Ranking, Speech, Subtitles,
    facts::{Unwanted, WATCHABLE},
    text::{self, Role},
};
use crate::model::{Candidate, Kind, Target, Title, Viewer};

type Entry = (Facts, Candidate);

pub fn rank(viewer: &Viewer, target: &Target, title: &Title, candidates: Vec<Candidate>) -> Ranking {
    let kids = viewer.person.profile.children();
    let mut entries: Vec<Entry> = candidates.into_iter().map(|c| (Facts::read(viewer, target, title, &c), c)).collect();
    // A TV without Dolby Vision shows these in purple and green.
    let wrong_colours = |e: &Entry| e.0.unwanted == Unwanted::DolbyVisionOnly;
    if viewer.person.dolby_vision == Some(false) && !entries.iter().all(wrong_colours) {
        entries.retain(|e| !wrong_colours(e));
    }
    entries.sort_by_cached_key(|e| Reverse(key(e, target, kids)));
    let (mut entries, same) = merge(entries);
    // The copy that was kept can say less than the one that gave it its place.
    entries.sort_by_cached_key(|e| Reverse(key(e, target, kids)));
    if !kids {
        promote(&mut entries, target);
    }
    let roles = roles(&entries.iter().map(|(f, c)| (f, c)).collect::<Vec<_>>(), viewer, target);
    let mut entries: Vec<(Entry, Role)> = entries.into_iter().zip(roles).collect();
    if has_preference(viewer) {
        entries.sort_by_cached_key(|(e, _)| Reverse(preference(e, viewer)));
    }
    let mut ranking = trim(entries, target, kids);
    ranking.rest.splice(0..0, same);
    ranking
}

/// The whole order in one key; the first difference decides, bigger is first.
fn key((f, c): &Entry, target: &Target, kids: bool) -> [i64; 19] {
    let series = target.kind == Kind::Series;
    let ready = c.ready.is_some();
    let not_without_danish = f.subtitles != Subtitles::No || f.speech >= Speech::Claimed;
    [
        // A child gets Danish speech first, measured before claimed.
        if kids { danish_speech(f) } else { 0 },
        -(f.unwanted as i64),
        // What is already here: the library, and the season pack in use.
        (c.library || series && ready && f.good_pack) as i64,
        !f.several_seasons as i64,
        -(f.fight_part as i64),
        if kids { f.speech as i64 } else { 0 },
        (f.picture.rank >= WATCHABLE) as i64,
        f.danish() as i64,
        // One grab covers the season and makes the next episode start at once,
        // but never at the cost of Danish.
        (series && not_without_danish) as i64,
        (series && f.good_pack) as i64,
        !(series && f.several_episodes) as i64,
        f.picture.rank as i64,
        not_without_danish as i64,
        f.source as i64,
        match f.range {
            "Dolby Vision" => 3,
            "HDR10+" => 2,
            "" => 0,
            _ => 1,
        },
        f.sound_rank as i64,
        ready as i64,
        c.measured.is_some() as i64,
        c.release.size as i64,
    ]
}

fn danish_speech(f: &Facts) -> i64 {
    match f.speech {
        Speech::Measured => 2,
        Speech::Claimed => 1,
        _ => 0,
    }
}

/// One card per file: the same file is posted under several names, and only
/// the overhead of the upload differs. The copy that is here or was read is
/// kept, else the one with the best Danish. Returns the copies left out.
fn merge(entries: Vec<Entry>) -> (Vec<Entry>, Vec<Candidate>) {
    let (mut kept, mut same): (Vec<Entry>, Vec<Candidate>) = Default::default();
    let known = |(_, c): &Entry| (c.library, c.ready.is_some(), c.measured.is_some());
    for mut entry in entries {
        match kept.iter_mut().find(|k| same_file(k, &entry)) {
            None => kept.push(entry),
            Some(old) => {
                if known(&entry) > known(old) {
                    std::mem::swap(old, &mut entry);
                }
                same.push(entry.1);
            }
        }
    }
    (kept, same)
}

fn same_file((fa, a): &Entry, (fb, b): &Entry) -> bool {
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

fn leads(f: &Facts, c: &Candidate, target: &Target) -> bool {
    c.library || target.kind == Kind::Series && c.ready.is_some() && f.good_pack
}

/// Right after the recommended copy: up to two that start at once and the
/// lighter copy, so that they are never below the fold.
fn promote(entries: &mut Vec<Entry>, target: &Target) {
    let views: Vec<(&Facts, &Candidate)> = entries.iter().map(|(f, c)| (f, c)).collect();
    let Some(pick) = views.iter().position(|(f, c)| !leads(f, c, target)) else { return };
    let ready = |i: &usize| views[*i].1.ready.is_some() && views[*i].0.unwanted == Unwanted::No;
    let mut up: Vec<usize> = (pick + 1..views.len()).filter(ready).take(2).collect();
    up.extend(smaller(&views, pick, target));
    for (offset, from) in up.iter().enumerate() {
        // Those already moved came from above or below; count what shifted.
        let from = from + up[..offset].iter().filter(|other| **other > *from).count();
        let entry = entries.remove(from);
        entries.insert(pick + 1 + offset, entry);
    }
}

/// The smallest good 1080p copy that is clearly lighter than the recommended
/// one, with the same Danish; beside a 4K copy one without Danish will do.
fn smaller(list: &[(&Facts, &Candidate)], pick: usize, target: &Target) -> Option<usize> {
    let (best, copy) = list[pick];
    let is_4k = best.picture.rank >= 6;
    // The size of a season says nothing about one episode.
    let pack = |f: &Facts, c: &Candidate| c.facts.season_pack || f.several_seasons || f.several_episodes;
    if copy.release.size == 0 || pack(best, copy) || !is_4k && list.len() < 4 {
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
            && c.ready.is_none()
            && !c.library
    };
    list.iter()
        .enumerate()
        .filter(|(i, (f, c))| *i != pick && light(f, c) && (is_4k || f.danish() >= best.danish()))
        .max_by_key(|(_, (f, c))| (f.danish(), Reverse(c.release.size)))
        .map(|(i, _)| i)
}

/// What each card of a ranked list is for.
pub fn roles(list: &[(&Facts, &Candidate)], viewer: &Viewer, target: &Target) -> Vec<Role> {
    let pick = list.iter().position(|(f, c)| !leads(f, c, target));
    let light = pick.filter(|_| !viewer.person.profile.children()).and_then(|p| smaller(list, p, target));
    list.iter()
        .enumerate()
        .map(|(i, (f, c))| match i {
            // With a wish of their own the very first card is marked instead.
            _ if Some(i) == pick && !has_preference(viewer) => Role::Recommended,
            _ if f.starts_at_once(c) => Role::Ready,
            _ if Some(i) == light => Role::Smaller,
            _ => Role::Plain,
        })
        .collect()
}

pub fn has_preference(viewer: &Viewer) -> bool {
    matches!(viewer.person.device.as_str(), "4k" | "hd" | "mobile")
        || matches!(viewer.person.language.as_str(), "danish_audio" | "danish_subtitles")
}

/// The person's own language and TV come before the common order.
fn preference((f, c): &Entry, viewer: &Viewer) -> [i64; 6] {
    let language = match viewer.person.language.as_str() {
        "danish_audio" => danish_speech(f),
        "danish_subtitles" if f.subtitles == Subtitles::Yes => 2,
        "danish_subtitles" if matches!(f.subtitles, Subtitles::Tagged | Subtitles::Conflicting) && danish_speech(f) == 0 => 1,
        _ => 0,
    };
    let kids = if viewer.person.profile.children() { danish_speech(f) } else { 0 };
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
    [language, kids, picture, light, hdr, sound]
}

/// A short list: a few of each resolution, and one of those that would look
/// the same on the screen. The first card of each part of a fight night stays.
fn trim(entries: Vec<(Entry, Role)>, target: &Target, kids: bool) -> Ranking {
    let mut out = Ranking::default();
    let mut looks: HashMap<String, usize> = HashMap::new();
    let mut tiers = [0; 7];
    let mut parts = [false; 3];
    for ((facts, candidate), role) in entries {
        let first_part = !std::mem::replace(&mut parts[facts.fight_part as usize], true);
        let mut unsized_copy = candidate.clone();
        unsized_copy.release.size = 0;
        let look = text::name(&facts, role, kids) + "|" + &text::body(target, &unsized_copy, &facts, role, kids);
        let look = looks.entry(look).or_default();
        let tier = &mut tiers[facts.picture.rank as usize];
        let cap = if matches!(facts.picture.rank, 4 | 6) { 4 } else { 2 };
        let room = role != Role::Plain || *look == 0 && *tier < cap;
        if first_part || out.shown.len() < MAX_CARDS && room {
            *look += 1;
            *tier += (role == Role::Plain) as usize;
            out.shown.push(candidate);
        } else {
            out.rest.push(candidate);
        }
    }
    out
}
