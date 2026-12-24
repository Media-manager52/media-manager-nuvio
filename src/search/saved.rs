//! Search answers kept on disk, so a title somebody has searched for, or the
//! night went through, opens at once. The list is then renewed behind the back
//! of the person. Losing them costs only a slower list.
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
};

use anyhow::Result;
use chrono::{DateTime, Datelike, Utc};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use rusqlite::{OptionalExtension, params};

use super::merge::Upload;
use crate::{
    app::App,
    db::now,
    model::{Kind, Release, Resolution, Target, Title},
    names,
};

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// Indexers remembered for the same upload, so that one that has used its day is
/// replaced by another.
const COPIES: usize = 3;
/// Different uploads remembered in each picture quality, Danish ones first.
const MOST: usize = 80;
/// A damaged row must not fill the memory.
const MOST_BYTES: u64 = 8 << 20;

/// How long an answer may be shown before the title is searched for again.
/// New titles get better uploads every day, old ones almost never.
pub fn good_for(target: &Target, title: &Title, now: i64) -> i64 {
    if let Some(aired) = title.aired_at.as_deref().and_then(|at| DateTime::parse_from_rfc3339(at).ok()) {
        return match now - aired.timestamp() {
            age if age < 3 * DAY => 2 * HOUR,
            age if age < 30 * DAY => 36 * HOUR,
            _ => 21 * DAY,
        };
    }
    let this_year = DateTime::<Utc>::from_timestamp(now, 0).map_or(0, |at| at.year());
    match this_year - i32::from(title.year) {
        // An episode or event nobody knows the day of can be from today.
        _ if title.year == 0 || target.is_event() || target.kind == Kind::Series => 2 * HOUR,
        ..=0 => 3 * DAY,
        1 => 7 * DAY,
        _ => 21 * DAY,
    }
}

/// `whole`: every indexer answered. Else it is kept for a day at most, and
/// never instead of a whole one: one broken indexer must not make every list
/// slow, nor take the uploads of a good answer away.
pub fn write(app: &App, target: &Target, title: &Title, uploads: &[Upload], whole: bool) -> Result<()> {
    let mut best: Vec<&Upload> = uploads.iter().collect();
    best.sort_by_key(|u| !u.danish());
    let mut copies = HashMap::<&str, Vec<&str>>::new();
    let mut different = HashMap::<Resolution, usize>::new();
    best.retain(|u| {
        let indexers = copies.entry(if u.key.is_empty() { &u.release.guid } else { &u.key }).or_default();
        if indexers.is_empty() {
            let resolution = if u.facts.resolution == Resolution::Unknown { u.release.resolution } else { u.facts.resolution };
            let others = different.entry(resolution).or_default();
            if *others == MOST {
                return false;
            }
            *others += 1;
        }
        let new = indexers.len() < COPIES && !indexers.contains(&u.release.indexer.as_str());
        if new {
            indexers.push(&u.release.indexer);
        }
        new
    });
    if best.is_empty() {
        return Ok(());
    }
    let kept: Vec<&Release> = best.iter().map(|u| &u.release).collect();
    let mut packed = GzEncoder::new(Vec::new(), Compression::default());
    packed.write_all(&serde_json::to_vec(&(title, kept))?)?;
    let mut good_for = good_for(target, title, now()).min(if whole { i64::MAX } else { DAY });
    if best.iter().all(|u| u.facts.cam) {
        // The film itself can come any day.
        good_for = good_for.min(12 * HOUR);
    }
    let row = params![target.stremio_id(), target.kind.as_str(), now(), now() + good_for, whole, packed.finish()?];
    app.db.with(|c| {
        c.execute("DELETE FROM searches WHERE until<?1", [now()])?;
        let sql = "INSERT INTO searches VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(id, kind) DO UPDATE \
                   SET at=excluded.at, until=excluded.until, whole=excluded.whole, answer=excluded.answer WHERE excluded.whole>=whole";
        c.execute(sql, row)
    })?;
    Ok(())
}

pub struct Answer {
    pub title: Title,
    /// Read again by today's rules for names.
    pub uploads: Vec<Upload>,
    pub whole: bool,
}

pub fn read(app: &App, target: &Target) -> Option<Answer> {
    let (packed, whole): (Vec<u8>, bool) = app
        .db
        .with(|c| {
            let sql = "SELECT answer, whole FROM searches WHERE id=?1 AND kind=?2 AND until>?3";
            c.query_row(sql, params![target.stremio_id(), target.kind.as_str(), now()], |r| Ok((r.get(0)?, r.get(1)?))).optional()
        })
        .ok()??;
    let mut json = Vec::new();
    GzDecoder::new(packed.as_slice()).take(MOST_BYTES).read_to_end(&mut json).ok()?;
    let (title, releases): (Title, Vec<Release>) = serde_json::from_slice(&json).ok()?;
    let upload = |release: Release| Upload { key: names::same_upload_key(&release.name), facts: names::parse(&release.name), release };
    Some(Answer { title, uploads: releases.into_iter().map(upload).collect(), whole })
}

/// A partial answer is worth another try after this long.
const PARTIAL: i64 = 6 * HOUR;

/// The titles (kind and id) not worth asking for again yet: more than half of
/// the time is left.
pub fn fresh(app: &App) -> HashSet<(String, String)> {
    let sql = "SELECT kind, id FROM searches WHERE until>?1 AND (at+until)/2>?1 AND (whole OR at>?1-?2)";
    let rows = app.db.with(|c| c.prepare(sql)?.query_map([now(), PARTIAL], |r| Ok((r.get(0)?, r.get(1)?)))?.collect());
    rows.unwrap_or_default()
}

/// Titles whose list opens at once.
pub fn count(app: &App) -> u32 {
    app.db.with(|c| c.query_row("SELECT count(*) FROM searches WHERE until>?1", [now()], |r| r.get(0))).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(year: u16) -> Title {
        Title { name: "Film".into(), year, ..Default::default() }
    }

    fn upload(indexer: &str, name: &str) -> Upload {
        let release = Release { indexer: indexer.into(), guid: format!("{indexer}-{name}"), name: name.into(), ..Default::default() };
        Upload { key: names::same_upload_key(name), facts: names::parse(name), release }
    }

    #[test]
    fn new_titles_are_searched_for_sooner() {
        let now = "2026-12-24T12:00:00Z".parse::<DateTime<Utc>>().unwrap().timestamp();
        let good_for = |id: &str, year: u16, aired: &str| {
            let kind = if id.matches(':').count() == 2 { "series" } else { "movie" };
            let title = Title { aired_at: (!aired.is_empty()).then(|| aired.into()), ..film(year) };
            good_for(&Target::parse(kind, id).unwrap(), &title, now) / HOUR
        };
        for (id, year, aired, hours) in [
            ("tt1", 2026, "", 3 * 24),
            ("tt1", 2027, "", 3 * 24),
            ("tt1", 2025, "", 7 * 24),
            ("tt1", 1999, "", 21 * 24),
            ("tt1", 0, "", 2),
            ("ufc:2026-12-20", 2026, "", 2),
            ("tt1:1:1", 1999, "", 2),
            ("tt1:1:1", 1999, "1999-01-01T00:00:00Z", 21 * 24),
            ("tt1:1:1", 1999, "2026-12-10T00:00:00Z", 36),
            ("tt1:1:1", 1999, "2026-12-23T00:00:00Z", 2),
            ("tt1:1:1", 1999, "2026-12-31T00:00:00Z", 2),
        ] {
            assert_eq!(good_for(id, year, aired), hours, "{id} {year} {aired}");
        }
    }

    #[test]
    fn an_answer_comes_back_as_it_was() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let target = Target::parse("movie", "tt1").unwrap();
        let is_fresh = || fresh(&app).contains(&("movie".into(), "tt1".into()));
        assert!(read(&app, &target).is_none() && !is_fresh());
        write(&app, &target, &film(1999), &[], true).unwrap();
        assert!(read(&app, &target).is_none(), "nothing found is not kept");
        let mut uploads: Vec<Upload> = ["A", "B", "C", "D"].iter().map(|i| upload(i, "Film.1999.NORDiC.ENG.1080p-X")).collect();
        uploads.insert(1, uploads[0].clone());
        uploads.push(upload("D", "Film.1999.2160p-Y"));
        write(&app, &target, &film(1999), &uploads, true).unwrap();
        let Answer { title, uploads: back, whole } = read(&app, &target).unwrap();
        assert!(whole);
        assert_eq!((title, back.len()), (film(1999), 4), "three copies of the first");
        assert_eq!((&back[3].release, &back[3].facts, &back[3].key), (&uploads[5].release, &uploads[5].facts, &uploads[5].key));
        let many: Vec<Upload> = (0..200)
            .map(|n| upload("A", &format!("Film.1999.1080p-{n}")))
            .chain([upload("A", "Film.1999.DANiSH.1080p-Z"), upload("A", "Film.1999.720p-Z")])
            .collect();
        let other = Target::parse("movie", "tt2").unwrap();
        write(&app, &other, &film(1999), &many, false).unwrap();
        let best = read(&app, &other).unwrap().uploads;
        assert!(best.len() == MOST + 1 && best[0].danish() && best[MOST].facts.resolution == Resolution::P720);
        assert!(back[0].danish() && is_fresh());
        write(&app, &target, &film(1999), &many, false).unwrap();
        assert_eq!(read(&app, &target).unwrap().uploads.len(), 4, "half an answer does not replace a whole one");
        write(&app, &other, &film(1999), &uploads, false).unwrap();
        assert_eq!(read(&app, &other).unwrap().uploads.len(), 4, "but it replaces another half");
        let later = |by: i64| app.db.with(|c| c.execute("UPDATE searches SET at=at-?1, until=until-?1", [by])).unwrap();
        later(11 * DAY);
        assert!(read(&app, &target).is_some() && !is_fresh());
        later(11 * DAY);
        assert!(read(&app, &target).is_none());
    }
}
