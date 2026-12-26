//! How often an indexer's explicit Danish speech claim was borne out.
//! Only a tie-breaker for otherwise equivalent nightly choices.
use crate::{
    app::App,
    cards::has_danish,
    db::now,
    model::{Candidate, Measured},
};
use std::collections::{BTreeMap, HashSet};

#[derive(Default)]
pub struct Accuracy {
    pub counts: BTreeMap<String, (u32, u32)>,
}

impl Accuracy {
    pub fn load(app: &App) -> anyhow::Result<Self> {
        // One exact prepared part per measurement. Never use a filename
        // similarity or an inferred season language as evidence.
        let samples = app.db.with(|c| {
            c.prepare(
                "SELECT m.upload,m.media,p.candidate FROM
                    (SELECT upload,part,media,measured_at FROM measured
                     WHERE measured_at>=?1 ORDER BY measured_at DESC,upload,part LIMIT 1000) m
                 JOIN prepared p ON p.upload=m.upload
                 AND m.part=CASE WHEN p.season=0 AND p.episode=0 THEN '' ELSE printf('S%02dE%02d',p.season,p.episode) END
                 ORDER BY m.measured_at DESC,m.upload,m.part",
            )?
            .query_map([now() - 7 * 86400], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()
        })?;
        let mut accuracy = Self::default();
        let mut counted = HashSet::new();
        for (upload, media, candidate) in samples {
            let (Ok(m), Ok(c)) = (serde_json::from_str::<Measured>(&media), serde_json::from_str::<Candidate>(&candidate)) else {
                continue;
            };
            let r = c.release;
            if r.guid.is_empty() || r.upload_key() != upload || !has_danish(&r.audio) {
                continue;
            }
            let found = has_danish(&m.audio);
            if !found && (m.unnamed_audio || m.audio.is_empty()) || !counted.insert(upload) {
                continue;
            }
            let (hits, total) = accuracy.counts.entry(r.indexer).or_default();
            *hits += u32::from(found);
            *total += 1;
        }
        Ok(accuracy)
    }

    pub fn score(&self, c: &Candidate) -> u32 {
        if c.measured.is_none()
            && has_danish(&c.release.audio)
            && let Some(&(hits, n)) = self.counts.get(&c.release.indexer)
            && n >= 5
        {
            // Shrink small samples toward the neutral score.
            return (100 * hits + 500) / (n + 10);
        }
        50
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nightly::choose::tests::choice;
    #[test]
    fn exact_parts_only_and_one_vote_per_upload() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::test(dir.path(), |_, _| {});
        let mut candidate = choice("Series.S01.1080p").candidate;
        candidate.release.audio = vec!["da".into()];
        let upload = candidate.release.upload_key();
        let sample = serde_json::to_string(&candidate).unwrap();
        for (episode, audio, unknown) in [(1, "da", false), (2, "da", false), (3, "en", true), (4, "en", false)] {
            let m = Measured { audio: vec![audio.into()], unnamed_audio: unknown, ..Default::default() };
            app.db
                .with(|db| {
                    let key = format!("{upload}{episode}");
                    let (id, raw) = if episode == 3 {
                        let mut another = candidate.clone();
                        another.release.guid.push('3');
                        (key, serde_json::to_string(&another).unwrap())
                    } else {
                        (upload.clone(), sample.clone())
                    };
                    db.execute("INSERT INTO prepared VALUES(?1,1,?2,'tt1','',?3,'',0,0)", rusqlite::params![id, episode, raw])?;
                    db.execute(
                        "INSERT INTO measured VALUES(?1,?2,'',0,?3,?4)",
                        rusqlite::params![id, format!("S01E{episode:02}"), serde_json::to_string(&m).unwrap(), now() + episode],
                    )?;
                    if episode == 4 {
                        db.execute("DELETE FROM prepared WHERE episode=4", [])?;
                    }
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(Accuracy::load(&app).unwrap().counts["One"], (1, 1));
    }
}
