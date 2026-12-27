//! Local account of the last nightly batch. Opening the page never builds
//! tomorrow's queue (which could contact metadata providers).
use super::{Job, NOTES, Note, Outcome};
use crate::{app::App, db::now, model::Target};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const LAST: &str = "nightly:last-batch";

#[derive(Serialize, Deserialize, Default)]
pub struct Batch {
    pub finished: i64,
    pub entries: Vec<Entry>,
}

#[derive(Serialize, Deserialize)]
pub struct Entry {
    pub key: String,
    pub target: Target,
    pub personal: bool,
    pub danish: bool,
    pub ready: bool,
    pub detail: String,
}

impl Batch {
    pub(super) fn planned(jobs: &[Job]) -> Self {
        let entries = jobs
            .iter()
            .map(|job| Entry {
                key: job.key(),
                target: job.target.clone(),
                personal: job.tonight,
                danish: job.danish(),
                ready: false,
                detail: "Ikke nået".into(),
            })
            .collect();
        Self { finished: 0, entries }
    }

    pub(super) fn finish(mut self, app: &App) {
        self.finished = now();
        if let Err(error) = app.db.set_setting(LAST, &self) {
            tracing::warn!(%error,"could not save nightly overview");
        }
    }

    pub fn load(app: &App) -> Result<Self> {
        Ok(app.db.setting(LAST)?.unwrap_or_default())
    }
}

impl Entry {
    pub(super) fn record(&mut self, outcome: &Outcome) {
        self.ready = matches!(outcome, Outcome::Measured | Outcome::Ready);
        self.detail = match outcome {
            Outcome::Measured => "Målt og klar",
            Outcome::Ready => "Allerede klar",
            Outcome::WithoutDanish => "Ingen målt dansk tale",
            Outcome::SpeechUnknown => "Ukendt lydsprog",
            Outcome::Failed(reason) => reason,
            Outcome::Silent(_) => "Intet svar under opslag eller klargøring",
            Outcome::Later("an indexer is pausing") => "En indexer holder pause",
            Outcome::Later("the night ended") => "Tiden udløb",
            Outcome::Later(_) => "Kvoten er reserveret til seerne",
        }
        .into();
    }
}

pub fn pauses(app: &App) -> Result<BTreeMap<String, i64>> {
    let notes: BTreeMap<String, Note> = app.db.setting(NOTES)?.unwrap_or_default();
    let at = now();
    Ok(notes.into_iter().filter(|(_, n)| n.until > at).map(|(key, n)| (key, n.until)).collect())
}

/// Only release the title timer. Per-upload exclusions, failed nights, and
/// indexer budgets survive. Do not start a job or change queue priorities.
pub fn retry(app: &App, key: &str, until: i64) -> Result<()> {
    let _guard = app.nightly.running.try_lock().context("Natkørslen er i gang. Prøv igen senere.")?;
    let mut notes: BTreeMap<String, Note> = app.db.setting(NOTES)?.unwrap_or_default();
    let note = notes.get_mut(key).filter(|n| n.until == until && until > now()).context("Pausen er ændret eller udløbet.")?;
    ensure!(Batch::load(app)?.entries.iter().any(|e| e.key == key && !e.ready), "Titlen er ikke længere på listen.");
    note.until = now();
    app.db.set_setting(NOTES, &notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Profile;
    #[test]
    fn retry_is_scoped_and_cannot_race_a_run() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::test(dir.path(), |_, _| {});
        let job = Job { target: Target::parse("series", "tt1:1:2").unwrap(), profile: Profile::Kids, tonight: true };
        let key = job.key();
        let mut note = Note::default();
        note.failed("Ingen egnet udgave", now(), 2);
        note.skip_upload("one|id".into(), now(), 2);
        let until = note.until;
        app.db.set_setting(NOTES, &BTreeMap::from([(key.clone(), note)])).unwrap();
        assert!(retry(&app, &key, until).is_err());
        let mut batch = Batch::planned(&[job]);
        batch.entries[0].record(&Outcome::WithoutDanish);
        batch.finish(&app);
        let guard = app.nightly.running.try_lock().unwrap();
        assert!(retry(&app, &key, until).is_err());
        drop(guard);
        assert!(retry(&app, &key, until + 1).is_err());
        retry(&app, &key, until).unwrap();
        assert!(retry(&app, &key, until).is_err());
        let notes: BTreeMap<String, Note> = app.db.setting(NOTES).unwrap().unwrap();
        assert!(notes[&key].skipped_uploads(now()).contains("one|id"));
        assert!(pauses(&app).unwrap().is_empty());
    }
}
