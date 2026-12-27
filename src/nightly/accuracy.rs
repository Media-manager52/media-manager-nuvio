//! Danish speech evidence from measured uploads with language markers.
//! Only a tie-breaker for otherwise equivalent nightly choices.
use crate::{
    app::App,
    cards::has_danish,
    db::now,
    model::{Candidate, Measured, Resolution},
};
use std::collections::{BTreeMap, HashMap, HashSet};

type Counts = (u32, u32);

#[derive(Hash, PartialEq, Eq)]
enum Feature {
    Group(String),
    Format(String, Resolution),
}

#[derive(Hash, PartialEq, Eq)]
enum Marker {
    Indexer,
    Danish,
    NordicAudio,
    Nordic,
}

fn features(c: &Candidate, series: bool) -> impl Iterator<Item = (bool, Marker, Feature)> + '_ {
    let f = &c.facts;
    let group = f.group.as_ref().map(|g| Feature::Group(g.trim().to_ascii_lowercase()));
    let format = f.source.as_ref().map(|s| Feature::Format(s.clone(), f.resolution));
    [group, format].into_iter().flatten().filter_map(move |feature| {
        let marker = if has_danish(&c.release.audio) {
            Marker::Indexer
        } else if has_danish(&f.audio) {
            Marker::Danish
        } else if f.nordic_audio {
            Marker::NordicAudio
        } else if f.nordic {
            Marker::Nordic
        } else {
            return None;
        };
        Some((series, marker, feature))
    })
}

fn record((hits, total): &mut Counts, found: bool) {
    *hits += u32::from(found);
    *total += 1;
}

#[derive(Default)]
pub struct Accuracy {
    pub counts: BTreeMap<String, Counts>,
    pub groups: BTreeMap<String, Counts>,
    patterns: HashMap<(bool, Marker, Feature), Counts>,
}

impl Accuracy {
    pub fn load(app: &App) -> anyhow::Result<Self> {
        // One exact prepared part per measurement. Never use a filename
        // similarity or an inferred season language as evidence.
        let samples = app.db.with(|c| {
            c.prepare(
                "SELECT m.upload,m.media,p.candidate,(p.season<>0 OR p.episode<>0) FROM
                    (SELECT upload,part,media,measured_at FROM measured
                     WHERE measured_at>=?1 ORDER BY measured_at DESC,upload,part LIMIT 1000) m
                 JOIN prepared p ON p.upload=m.upload
                 AND m.part=CASE WHEN p.season=0 AND p.episode=0 THEN '' ELSE printf('S%02dE%02d',p.season,p.episode) END
                 ORDER BY m.measured_at DESC,m.upload,m.part",
            )?
            .query_map([now() - 7 * 86400], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, bool>(3)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })?;
        let mut accuracy = Self::default();
        let mut counted = HashSet::new();
        for (upload, media, candidate, series) in samples {
            let (Ok(m), Ok(c)) = (serde_json::from_str::<Measured>(&media), serde_json::from_str::<Candidate>(&candidate)) else {
                continue;
            };
            let r = &c.release;
            if r.guid.is_empty() || r.upload_key() != upload {
                continue;
            }
            let found = has_danish(&m.audio);
            if !found && (m.unnamed_audio || m.audio.is_empty()) || !counted.insert(upload) {
                continue;
            }
            accuracy.observe(&c, series, found);
        }
        Ok(accuracy)
    }

    fn observe(&mut self, c: &Candidate, series: bool, found: bool) {
        if let Some(group) = c.facts.group.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            record(self.groups.entry(group.to_ascii_lowercase()).or_default(), found);
        }
        if has_danish(&c.release.audio) {
            record(self.counts.entry(c.release.indexer.clone()).or_default(), found);
        }
        for feature in features(c, series) {
            record(self.patterns.entry(feature).or_default(), found);
        }
    }

    pub fn score(&self, c: &Candidate, series: bool) -> u32 {
        if c.measured.is_some() {
            return 50;
        }
        let indexer = self.counts.get(&c.release.indexer).filter(|_| has_danish(&c.release.audio));
        // Related features can describe the same upload. Average their
        // smoothed scores instead of adding their sample sizes.
        let mut sum = 0u32;
        let mut count = 0;
        for &(hits, n) in features(c, series).filter_map(|f| self.patterns.get(&f)).chain(indexer) {
            if n >= 5 {
                sum += (100 * hits + 500) / (n + 10);
                count += 1;
            }
        }
        sum.checked_div(count).unwrap_or(50)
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

    #[test]
    fn nordic_ties_use_matching_evidence_only() {
        let mut a = Accuracy::default();
        let mut choices = [choice("F.2019.NORDiC.ENG.1080p.WEB-DL-FIRST"), choice("F.2019.NORDiC.ENG.1080p.WEB-DL-SECOND")];
        for i in 0..5 {
            for (j, item) in choices.iter().enumerate() {
                let mut sample = item.candidate.clone();
                sample.release.guid = format!("{i}-{j}");
                a.observe(&sample, false, j == 1);
            }
            if i < 4 {
                assert_eq!(a.score(&choices[1].candidate, false), 50);
            }
        }
        let none = HashSet::new();
        let best = |items: &[crate::streams::Choice]| {
            crate::nightly::choose::pick_with(items, true, &none, &none, false, &a).unwrap().candidate.release.guid.clone()
        };
        assert_eq!(best(&choices), choices[1].candidate.release.guid);
        assert!(a.counts.is_empty());
        assert_eq!(a.groups["second"], (5, 5));
        assert_eq!(a.groups["first"], (0, 5));
        assert_eq!(a.score(&choices[1].candidate, true), 50);
        assert_eq!(a.score(&choice("F.2019.1080p.WEB-DL-SECOND").candidate, false), 50);
        choices[0].candidate.ready = Some("/ready".into());
        assert_eq!(best(&choices), choices[0].candidate.release.guid);
    }
}
