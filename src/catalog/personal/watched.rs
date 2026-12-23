//! Rows filled from what people watched and from the files that are ready.
use std::collections::{HashMap, HashSet};

use rusqlite::params;

use super::{Known, card, known_id, may_open};
use crate::{
    altmount,
    app::App,
    catalog::data::Item,
    db, library, measure,
    model::{Candidate, Kind, Profile, Target},
    people,
    playback::history::{self, Watched},
};

/// "Klar til dig" is one small screen of choices.
pub const FOR_YOU_LIMIT: usize = 12;
pub const READY_LIMIT: usize = 100;
const POPULAR_DAYS: i64 = 30;
const POPULAR_LIMIT: usize = 40;
/// A row with fewer titles than this stays away.
const POPULAR_LEAST: usize = 5;

/// "Populært i familien": what the adults, or the children, watched the last 30
/// days, the title most people saw first.
pub fn family_popular(app: &App, profile: Profile, limit: usize) -> Vec<Item> {
    let people = match people::all(app) {
        Ok(people) => people,
        Err(error) => {
            // Without it a child's title could not be told from an adult's.
            tracing::warn!("family row: {error:#}");
            return Vec::new();
        }
    };
    let children = people.iter().filter(|p| p.profile.children()).map(|p| p.id.as_str()).collect();
    let limit = if limit == 0 { POPULAR_LIMIT } else { limit.min(POPULAR_LIMIT) };
    let items: Vec<Item> = popular(&history::recent(app, "", 5000), &children, profile.children(), db::now())
        .into_iter()
        .filter(|(kind, id, _)| may_open(app, profile, *kind, id))
        .filter_map(|(kind, id, known)| card(app, profile, kind, &id, &known))
        .take(limit)
        .collect();
    if items.len() < POPULAR_LEAST { Vec::new() } else { items }
}

fn popular(watched: &[Watched], children: &HashSet<&str>, for_children: bool, now: i64) -> Vec<(Kind, String, Known)> {
    struct Tally<'a> {
        viewers: HashSet<&'a str>,
        last: &'a Watched,
    }
    let mut titles: HashMap<&str, Tally> = HashMap::new();
    for seen in watched {
        let recent = seen.last_at >= now - POPULAR_DAYS * 86400;
        if !recent || !known_id(&seen.title_id) || children.contains(seen.person_id.as_str()) != for_children {
            continue;
        }
        let tally = titles.entry(&seen.title_id).or_insert_with(|| Tally { viewers: HashSet::new(), last: seen });
        tally.viewers.insert(if seen.person_id.is_empty() { &seen.person } else { &seen.person_id });
        if seen.last_at > tally.last.last_at {
            tally.last = seen;
        }
    }
    let mut titles: Vec<Tally> = titles.into_values().collect();
    titles.sort_by(|a, b| {
        (b.viewers.len(), b.last.last_at).cmp(&(a.viewers.len(), a.last.last_at)).then_with(|| a.last.title_id.cmp(&b.last.title_id))
    });
    titles
        .into_iter()
        .map(|Tally { last, .. }| {
            let kind = if Target::parse("series", &last.target).is_some() { Kind::Series } else { Kind::Movie };
            let known = Known { title: last.title.clone(), poster: last.poster.clone().unwrap_or_default(), year: last.year };
            (kind, last.title_id.clone(), known)
        })
        .collect()
}

struct Prepared {
    target: Target,
    known: Known,
    library: bool,
}

/// Titles that start at once, newest file first and the old library last.
/// `for_you` keeps to files that are prepared and measured; for children the
/// measurement must also have found Danish speech.
pub async fn ready(app: &App, profile: Profile, kind: Kind, limit: usize, for_you: bool) -> Vec<Item> {
    let app = app.clone();
    // Looking for files on AltMount's mount can block for a while.
    let work = move || {
        let mut titles = prepared(&app, kind).unwrap_or_else(|error| {
            tracing::warn!("ready row: {error:#}");
            Vec::new()
        });
        if !for_you {
            titles.extend(from_library(&app, kind).unwrap_or_else(|error| {
                tracing::warn!("ready row: {error:#}");
                Vec::new()
            }));
        }
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        for title in titles {
            let id = &title.target.id;
            if items.len() >= limit {
                break;
            }
            if seen.contains(id) {
                continue;
            }
            if !known_id(id) || !may_open(&app, profile, kind, id) {
                // A season has a row for each episode; one look is enough.
                seen.insert(id.clone());
                continue;
            }
            let mut files = if title.library { library::find(&app, &title.target) } else { altmount::ready_for(&app, &title.target) };
            if for_you {
                measure::apply(&app, &title.target, &mut files);
            }
            if !files.iter().any(|file| suits(file, profile, for_you)) {
                continue;
            }
            if let Some(item) = card(&app, profile, kind, id, &title.known) {
                items.push(item);
            }
            seen.insert(id.clone());
        }
        items
    };
    tokio::task::spawn_blocking(work).await.unwrap_or_default()
}

fn suits(file: &Candidate, profile: Profile, for_you: bool) -> bool {
    !for_you || file.measured.as_ref().is_some_and(|m| !profile.children() || m.audio.iter().any(|language| language == "da"))
}

/// What was prepared, newest first; `ready_for` knows what is still good. The
/// limit only bounds the work when many files are gone.
fn prepared(app: &App, kind: Kind) -> anyhow::Result<Vec<Prepared>> {
    app.db.with(|c| {
        let mut query = c.prepare(
            "SELECT p.title_id, p.season, p.episode,
               COALESCE((SELECT title FROM history h WHERE h.title_id=p.title_id ORDER BY last_at DESC LIMIT 1),
                        (SELECT title FROM watchlist w WHERE w.title_id=p.title_id LIMIT 1), '')
             FROM prepared p
             WHERE (p.episode>0)=?1
             GROUP BY p.title_id, p.season, p.episode
             ORDER BY MAX(p.prepared_at) DESC, p.title_id, p.season, p.episode LIMIT 2000",
        )?;
        query
            .query_map(params![kind == Kind::Series], |r| {
                let target = Target { kind, id: r.get(0)?, season: r.get(1)?, episode: r.get(2)? };
                Ok(Prepared { target, known: Known { title: r.get(3)?, ..Default::default() }, library: false })
            })?
            .collect()
    })
}

fn from_library(app: &App, kind: Kind) -> anyhow::Result<Vec<Prepared>> {
    app.db.with(|c| {
        let mut query = c.prepare(
            "SELECT title_id, season, MAX(episode, ?2), title, year FROM library
             WHERE kind=?1 GROUP BY title_id ORDER BY year DESC, title LIMIT 500",
        )?;
        query
            .query_map(params![kind.as_str(), kind == Kind::Series], |r| {
                let target = Target { kind, id: r.get(0)?, season: r.get(1)?, episode: r.get(2)? };
                Ok(Prepared { target, known: Known { title: r.get(3)?, year: r.get(4)?, ..Default::default() }, library: true })
            })?
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Measured;

    const DAY: i64 = 86400;

    #[test]
    fn most_viewers_first_then_the_newest() {
        let now = 1_800_000_000;
        let seen = |title_id: &str, target: &str, person: &str, ago: i64| Watched {
            title_id: title_id.into(),
            target: target.into(),
            title: format!("Titel {title_id}"),
            person_id: person.into(),
            last_at: now - ago,
            ..Default::default()
        };
        let watched = [
            seen("tt0000001", "tt0000001", "far", 4000),
            seen("tt0000001", "tt0000001", "far", 3000),
            seen("tt0000002", "tt0000002:1:2", "far", 2000),
            seen("tt0000002", "tt0000002:1:1", "mor", 2000),
            seen("tt0000003", "tt0000003", "far", 1000),
            seen("tt0000003", "tt0000003", "mor", 1000),
            seen("tt0000004", "tt0000004", "far", 31 * DAY),
            seen("tt0000005", "tt0000005", "barn", 0),
            seen("ufc:2026-11-21", "ufc:2026-11-21", "far", 0),
        ];
        let children = HashSet::from(["barn"]);
        let ids = |for_children| -> Vec<(Kind, String)> {
            popular(&watched, &children, for_children, now).into_iter().map(|(kind, id, _)| (kind, id)).collect()
        };
        let want = [(Kind::Movie, "tt0000003"), (Kind::Series, "tt0000002"), (Kind::Movie, "tt0000001")];
        assert_eq!(ids(false), want.map(|(k, id)| (k, id.to_string())));
        assert_eq!(ids(true), [(Kind::Movie, "tt0000005".to_string())]);
    }

    #[test]
    fn klar_til_dig_needs_a_measurement_and_danish_speech_for_children() {
        let file = |audio: Option<&[&str]>| Candidate {
            measured: audio.map(|a| Measured { audio: a.iter().map(|l| l.to_string()).collect(), ..Default::default() }),
            ..Default::default()
        };
        for (audio, profile, for_you, want) in [
            (None, Profile::Main, true, false),
            (None, Profile::Main, false, true),
            (Some(&["en"][..]), Profile::Main, true, true),
            (Some(&["en"][..]), Profile::Kids, true, false),
            (Some(&["en", "da"][..]), Profile::Teen, true, true),
            (Some(&["en"][..]), Profile::Kids, false, true),
        ] {
            assert_eq!(suits(&file(audio), profile, for_you), want, "{audio:?} {profile:?} {for_you}");
        }
    }

    #[test]
    fn newest_prepared_first_and_the_library_by_year() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        app.db
            .with(|c| {
                c.execute_batch(
                    "INSERT INTO prepared(upload,season,episode,title_id,name,candidate,path,prepared_at) VALUES
                       ('a',0,0,'tt0000001','A','{}','/a',10), ('b',0,0,'tt0000002','B','{}','/b',30),
                       ('c',0,0,'tt0000003','C','{}','/c',20), ('d',0,0,'tt0000004','D','{}','/d',5),
                       ('p',1,1,'tt0000009','P','{}','/p1',40), ('p',1,2,'tt0000009','P','{}','/p2',40);
                     INSERT INTO watchlist VALUES ('x','tt0000002','movie','Gemt',NULL,0,1);
                     INSERT INTO library(id,title_id,kind,season,episode,title,year,name,path) VALUES
                       ('1','tt0000020','series',2,0,'Pakke',2001,'n','/n'), ('2','tt0000021','movie',0,0,'Film',1999,'n','/m')",
                )
            })
            .unwrap();
        let ids = |titles: Vec<Prepared>| titles.iter().map(|t| t.target.stremio_id()).collect::<Vec<_>>().join(" ");
        let movies = prepared(&app, Kind::Movie).unwrap();
        assert_eq!(movies[0].known.title, "Gemt");
        assert_eq!(ids(movies), "tt0000002 tt0000003 tt0000001 tt0000004");
        assert_eq!(ids(prepared(&app, Kind::Series).unwrap()), "tt0000009:1:1 tt0000009:1:2");
        assert_eq!(ids(from_library(&app, Kind::Series).unwrap()), "tt0000020:2:1");
        assert_eq!(ids(from_library(&app, Kind::Movie).unwrap()), "tt0000021");
    }
}
