//! Files from the old library that AltMount still serves.
use rusqlite::params;

use crate::{
    app::App,
    measure,
    model::{Candidate, Measured, NameFacts, Release, Target},
    names,
};

/// The files that hold this film or episode, the largest first. Their upload
/// is `library|<id>`: a measurement of one is kept like any other.
pub fn find(app: &App, target: &Target) -> Vec<Candidate> {
    find_with(app, target, names::parse)
}

fn find_with(app: &App, target: &Target, parse: impl Fn(&str) -> NameFacts) -> Vec<Candidate> {
    let rows = app.db.with(|c| {
        // `last_episode` is 0 for a file with one episode.
        let mut query = c.prepare_cached(
            "SELECT id, name, path, size, measured FROM library
             WHERE title_id=?1 AND kind=?2 AND season=?3 AND ?4 BETWEEN episode AND max(episode, last_episode) ORDER BY size DESC, id",
        )?;
        let rows = query.query_map(params![target.id, target.kind.as_str(), target.season, target.episode], |r| {
            let (name, size, measured): (String, i64, Option<String>) = (r.get(1)?, r.get(3)?, r.get(4)?);
            Ok(Candidate {
                id: uuid::Uuid::new_v4().to_string(),
                facts: parse(&name),
                release: Release {
                    indexer: "library".into(),
                    guid: r.get(0)?,
                    name,
                    size: size.try_into().unwrap_or(0),
                    ..Default::default()
                },
                measured: measured.and_then(|m| serde_json::from_str::<Measured>(&m).ok()),
                ready: Some(r.get(2)?),
                sources: 0,
                library: true,
            })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
    });
    let mut found = rows.unwrap_or_else(|error| {
        tracing::warn!(%error, "the library could not be read");
        Vec::new()
    });
    measure::apply(app, target, &mut found);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Kind;

    fn episode(id: &str, season: u16, episode: u16) -> Target {
        Target { kind: Kind::Series, id: id.into(), season, episode }
    }

    #[test]
    fn finds_the_files_of_one_film_or_episode() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        app.db
            .with(|c| {
                c.execute_batch(
                    r#"INSERT INTO library(id,title_id,kind,season,episode,last_episode,title,name,path,size,measured) VALUES
                    ('a','tt1','movie',0,0,0,'Film','Film.2020.1080p','/movies/a.mkv',10,'{"audio":["da"],"width":1920}'),
                    ('b','tt1','movie',0,0,0,'Film','Film.2020.2160p','/movies/b.mkv',40,'not json'),
                    ('c','tt2','series',1,1,0,'Serie','Serie.S01E01','/tv/c.mkv',5,NULL),
                    ('d','tt2','series',1,2,4,'Serie','Serie.S01E02-E04','/tv/d.mkv',5,NULL),
                    ('e','tt2','series',2,3,0,'Serie','Serie.S02E03','/tv/e.mkv',5,NULL);"#,
                )
            })
            .unwrap();
        let parse = |name: &str| NameFacts { title: name.to_lowercase(), ..Default::default() };
        let guids = |t: &Target| find_with(&app, t, parse).into_iter().map(|c| c.release.guid).collect::<Vec<_>>();

        let film = Target { kind: Kind::Movie, id: "tt1".into(), season: 0, episode: 0 };
        let found = find_with(&app, &film, parse);
        assert_eq!(guids(&film), ["b", "a"]);
        assert!(found[0].measured.is_none(), "an unreadable measurement is unknown");
        let file = &found[1];
        assert_eq!(file.measured.as_ref().unwrap().audio, ["da"]);
        assert_eq!((file.ready.as_deref(), file.library, file.release.size), (Some("/movies/a.mkv"), true, 10));
        assert_eq!((file.facts.title.as_str(), measure::upload_key(&file.release).as_str()), ("film.2020.1080p", "library|a"));
        assert_eq!(uuid::Uuid::parse_str(&file.id).unwrap().get_version_num(), 4);
        assert_ne!(find_with(&app, &film, parse)[1].id, file.id);

        for (target, want) in [
            (episode("tt2", 1, 1), vec!["c"]),
            (episode("tt2", 1, 2), vec!["d"]),
            (episode("tt2", 1, 4), vec!["d"]),
            (episode("tt2", 1, 5), vec![]),
            (episode("tt2", 2, 3), vec!["e"]),
            (episode("tt1", 0, 0), vec![]),
            (episode("tt9", 1, 1), vec![]),
        ] {
            assert_eq!(guids(&target), want, "{target:?}");
        }
    }
}
