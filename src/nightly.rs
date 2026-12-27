//! Prepares and measures titles before anybody asks for them: at night the
//! titles people probably open next, and while somebody watches the next one.
pub mod accuracy;
mod ahead;
mod choose;
mod plan;
pub mod readiness;
mod renew;
pub mod scope;

use std::{
    collections::{BTreeMap, HashSet},
    sync::atomic::AtomicI64,
    time::Duration,
};

use anyhow::{Result, anyhow};
use chrono::{Datelike, Utc};
use chrono_tz::Europe::Copenhagen;
use tokio::time::{sleep, timeout};

pub use ahead::{list_opened, next_episode, play_pressed, well_into};
pub use renew::{searches_forever, somebody_browses};

use crate::{
    altmount,
    app::App,
    catalog::{data, personal, settings},
    db::now,
    indexers::budget,
    library, measure, meta,
    model::{Measured, Person, Profile, Target, Viewer},
    playback::{live, play},
    sports,
    streams::{self, Choice},
};
use plan::{Job, Note};

/// Uploads tried for one title in one night.
const MAX_TRIES: usize = 2;
/// Uploads without a sign of Danish speech tried in one night. About a quarter
/// turn out to have it (measured in production, December 2026).
const MAX_GUESSES: u32 = 40;
const MAX_SILENT: u32 = 5;
const NOTES: &str = "nightly:notes";
const SEARCH_WAIT: Duration = Duration::from_secs(120);
const PREPARE_WAIT: Duration = Duration::from_secs(300);
const MEASURE_WAIT: Duration = Duration::from_secs(180);
const QUIET_CHECK: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct State {
    running: tokio::sync::Mutex<()>,
    ahead: ahead::Ahead,
    /// When a person last asked for anything, Unix seconds.
    browsed_at: AtomicI64,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Report {
    pub finished_at: i64,
    /// Titles that got a ready upload tonight, measured and right for whom it is for.
    pub measured: u32,
    /// Children's titles where the measured uploads have no Danish speech.
    pub without_danish: u32,
    /// Children's titles where a measured upload does not say all its languages.
    pub speech_unknown: u32,
    pub failed: u32,
    /// Ready already, or waiting after earlier nights.
    pub skipped: u32,
    /// Titles the night had no time for.
    pub not_reached: u32,
    pub stopped_because: String,
}

enum Outcome {
    Ready,
    Measured,
    WithoutDanish,
    SpeechUnknown,
    Failed(String),
    /// Nothing is wrong with the title; it is tried again the next night.
    Later(&'static str),
    Silent(&'static str),
}

pub async fn run(app: &App) -> Result<Report> {
    let _only_one = app.nightly.running.try_lock().map_err(|_| anyhow!("Natkørslen er allerede i gang"))?;
    let mut report = Report::default();
    if let Err(error) = sports::nightly(app).await {
        tracing::warn!("sports lists: {error:#}");
    }
    report.stopped_because = match timeout(Duration::from_secs(30), altmount::status(app)).await {
        Ok(Ok(_)) => night(app, plan::end_time(Utc::now()), &mut report).await?,
        _ => "AltMount svarer ikke".into(),
    };
    report.finished_at = now();
    Ok(report)
}

/// Goes through the titles and says in Danish why it stopped.
async fn night(app: &App, end: i64, report: &mut Report) -> Result<String> {
    let (jobs, problem) = titles(app).await;
    let mut notes: BTreeMap<String, Note> = app.db.setting(NOTES)?.unwrap_or_default();
    let mut batch = readiness::Batch::planned(&jobs);
    plan::forget_old(&mut notes, now());
    let accuracy = accuracy::Accuracy::load(app).unwrap_or_default();
    let (mut guesses, mut silent) = (0, 0);
    for (done, job) in jobs.iter().enumerate() {
        let key = job.key();
        let Some(available) = ready(app, &job.target, job.danish()).await else {
            report.not_reached = (jobs.len() - done) as u32;
            app.db.set_setting(NOTES, &notes)?;
            batch.finish(app);
            return Ok("AltMount-mappen svarer ikke".into());
        };
        if available {
            batch.entries[done].record(&Outcome::Ready);
            notes.remove(&key);
            report.skipped += 1;
            continue;
        }
        if notes.get(&key).is_some_and(|n| n.until > now()) {
            batch.entries[done].detail = "Sat på pause".into();
            report.skipped += 1;
            continue;
        }
        let stop = if now() >= end {
            Some("Natten var slut".to_string())
        } else if silent >= MAX_SILENT {
            Some(format!("{MAX_SILENT} titler i træk fik intet svar"))
        } else if let Some(reason) = plan::budget_used(&app.config.indexers, &budget::usage(app)) {
            Some(reason)
        } else if !quiet(app, end).await {
            Some("Nogen så noget, til natten var slut".into())
        } else {
            None
        };
        if let Some(reason) = stop {
            report.not_reached = (jobs.len() - done) as u32;
            app.db.set_setting(NOTES, &notes)?;
            batch.finish(app);
            return Ok(reason);
        }
        let mut note = notes.remove(&key).unwrap_or_default();
        let outcome = one(app, job, &mut note, end, &mut guesses, &accuracy).await;
        batch.entries[done].record(&outcome);
        silent = if matches!(outcome, Outcome::Silent(_)) { silent + 1 } else { 0 };
        let (result, reason) = match &outcome {
            Outcome::Ready => (&mut report.skipped, "already ready".to_string()),
            Outcome::Measured => (&mut report.measured, "measured".into()),
            Outcome::WithoutDanish => {
                note.failed("Ingen målt dansk tale", now(), job.longest_pause_days());
                (&mut report.without_danish, "no Danish speech measured".into())
            }
            Outcome::SpeechUnknown => {
                note.failed("Lydsprogene er ikke oplyst i filen", now(), job.longest_pause_days());
                (&mut report.speech_unknown, "speech unknown".into())
            }
            Outcome::Failed(reason) => {
                note.failed(reason, now(), job.longest_pause_days());
                (&mut report.failed, reason.clone())
            }
            Outcome::Later(reason) => (&mut report.skipped, reason.to_string()),
            Outcome::Silent(reason) => (&mut report.failed, reason.to_string()),
        };
        *result += 1;
        if matches!(outcome, Outcome::Ready | Outcome::Measured) {
            note = Note::default();
        }
        tracing::info!(title = %job.target.stremio_id(), result = reason, "nightly");
        if note.worth_keeping(now()) {
            notes.insert(key, note);
        }
        app.db.set_setting(NOTES, &notes)?;
    }
    app.db.set_setting(NOTES, &notes)?;
    batch.finish(app);
    Ok(problem.unwrap_or_else(|| "Færdig".into()))
}

/// Tonight's titles in order, and what could not be read.
async fn titles(app: &App) -> (Vec<Job>, Option<String>) {
    let tonight = personal::likely_tonight(app).await.into_iter().map(|target| {
        // A title children may open is prepared for them.
        let children = data::lookup(app, Profile::Kids, target.kind, &target.id).is_some();
        Job { profile: if children { Profile::Kids } else { Profile::Main }, target, tonight: true }
    });
    let mut jobs: Vec<Job> = tonight.collect();
    let month = Utc::now().with_timezone(&Copenhagen).month();
    let (rows, mut problem) = catalogs(app);
    let mut plans = Vec::new();
    for (profile, mut settings) in rows {
        match scope::Scope::configure(app, profile, &mut settings) {
            Ok(depth) => plans.push((profile, settings, data::current(app, profile), plan::parts(depth))),
            Err(error) => {
                tracing::warn!(%error,"nightly row selection");
                problem = Some("Et valg af katalogrækker kunne ikke læses og blev sprunget over".into());
            }
        }
    }
    for i in 0..2 {
        for (profile, settings, snapshot, parts) in &plans {
            jobs.extend(plan::front_page(settings, snapshot, *profile, month, &parts[i]));
        }
    }
    (plan::each_once(jobs), problem)
}

/// The rows of both catalogs, and what could not be read. Children first.
fn catalogs(app: &App) -> (Vec<(Profile, settings::Settings)>, Option<String>) {
    let (mut catalogs, mut problem) = (Vec::new(), None);
    for profile in [Profile::Kids, Profile::Main] {
        match settings::load(&settings::path(app, profile)) {
            Ok(rows) => catalogs.push((profile, rows)),
            Err(error) => {
                tracing::warn!(%error, "nightly: catalog settings");
                let whose = if profile.children() { "børnenes" } else { "de voksnes" };
                problem = Some(format!("Færdig, men {whose} katalogindstillinger kunne ikke læses"));
            }
        }
    }
    (catalogs, problem)
}

/// Is a good file ready already? Asks no indexer.
/// A slow mount is not evidence that we need another upload.
async fn ready(app: &App, target: &Target, danish: bool) -> Option<bool> {
    let wanted = target.clone();
    let files = altmount::aside(app, move |app| {
        let mut files = library::find(app, &wanted);
        files.extend(altmount::ready_for(app, &wanted));
        measure::apply(app, &wanted, &mut files);
        files
    })
    .await?;
    if files.is_empty() {
        return Some(false);
    }
    // Tells a 3D copy from a film that is called 3D, and a dub from the original.
    let title = meta::title(app, target).await.unwrap_or_default();
    Some(files.iter().any(|c| choose::covers(target, &title, c, danish)))
}

/// Waits while somebody watches, and a moment after, so the change to the next
/// episode is not disturbed. False when the night ended first.
async fn quiet(app: &App, end: i64) -> bool {
    let mut busy = false;
    while now() < end {
        let watching = live::anybody_watching(app);
        if !watching && !busy {
            return true;
        }
        busy = watching;
        sleep(QUIET_CHECK).await;
    }
    false
}

async fn one(app: &App, job: &Job, note: &mut Note, end: i64, guesses: &mut u32, accuracy: &accuracy::Accuracy) -> Outcome {
    let viewer = Viewer { person: Person { profile: job.profile, ..Default::default() }, ..Default::default() };
    let choices = match timeout(SEARCH_WAIT, streams::ranked(app, &viewer, &job.target, true)).await {
        Ok(Ok(choices)) => choices,
        Ok(Err(_)) => return Outcome::Silent("search failed"),
        Err(_) => return Outcome::Silent("search took too long"),
    };
    let danish = job.danish();
    if choices.iter().any(|c| choose::covers(&c.target, &c.title, &c.candidate, danish)) {
        return Outcome::Ready;
    }
    let mut skip = note.skipped_uploads(now());
    let (mut without_danish, mut unknown, mut guessed, mut failure) = (false, false, false, None);
    for _ in 0..MAX_TRIES {
        let usage = budget::usage(app);
        let held = plan::held_back(&app.config.indexers, &usage, now());
        let may_guess = !guessed && *guesses < MAX_GUESSES;
        let Some(choice) = choose::pick_with(&choices, danish, &skip, &held, may_guess, accuracy) else {
            if !without_danish && !unknown && failure.is_none() {
                if choose::pick(&choices, danish, &skip, &HashSet::new(), may_guess).is_some() {
                    return Outcome::Later("the good uploads are at indexers saved for people");
                }
                if usage.iter().any(|u| u.cooling_down_until.is_some_and(|at| at > now())) {
                    return Outcome::Later("an indexer is pausing");
                }
            }
            break;
        };
        if !quiet(app, end).await {
            return Outcome::Later("the night ended");
        }
        if danish && choose::is_guess(choice) {
            guessed = true;
            *guesses += 1;
        }
        let upload = choice.candidate.release.upload_key();
        skip.insert(upload.clone());
        match prepare_and_measure(app, choice, true).await {
            Ok(found) if choose::covers_now(choice, &found, danish) => return Outcome::Measured,
            Ok(found) if choose::speech_unknown(&found) && danish => unknown = true,
            Ok(found) if !choose::shows_everywhere(&found) => failure = Some("Kræver et tv med Dolby Vision"),
            Ok(_) if danish => without_danish = true,
            Ok(_) => failure = Some("Kun tale på et fremmed sprog"),
            Err(Trouble::Silent) => return Outcome::Silent("no answer while preparing"),
            // Ready now, so measuring it another night costs no download.
            Err(Trouble::NotMeasured) => return Outcome::Failed("Klargjort, men kunne ikke måles".into()),
            Err(Trouble::Upload { reason, days }) => {
                note.skip_upload(upload, now(), days);
                failure = Some(reason);
            }
        }
    }
    match failure {
        _ if unknown => Outcome::SpeechUnknown,
        _ if without_danish => Outcome::WithoutDanish,
        Some(reason) => Outcome::Failed(reason.into()),
        None => Outcome::Failed(if choices.is_empty() { "Ingen udgaver fundet" } else { "Ingen egnet udgave" }.into()),
    }
}

enum Trouble {
    /// AltMount or the indexer does not answer; nothing is known about the upload.
    Silent,
    /// Prepared, but measuring failed for a reason that says nothing about the upload.
    NotMeasured,
    /// This upload is not tried again by itself for `days`. A person still can.
    Upload { reason: &'static str, days: i64 },
}

async fn prepare_and_measure(app: &App, choice: &Choice, background: bool) -> Result<Measured, Trouble> {
    use altmount::Failure;
    let (target, candidate) = (&choice.target, &choice.candidate);
    let prepared = match timeout(PREPARE_WAIT, altmount::prepare(app, target, candidate, background)).await {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(Failure::Unavailable | Failure::NotDelivered)) => return Err(Trouble::Silent),
        Ok(Err(Failure::Dead)) => return Err(Trouble::Upload { reason: "Udgaven er væk", days: 7 }),
        Ok(Err(Failure::EpisodeMissing)) => return Err(Trouble::Upload { reason: "Afsnittet er ikke i udgaven", days: 7 }),
        Ok(Err(Failure::Failed)) => return Err(Trouble::Upload { reason: "Klargøringen fejlede", days: 2 }),
        Err(_) => return Err(Trouble::Upload { reason: "Klargøringen tog for lang tid", days: 2 }),
    };
    match timeout(MEASURE_WAIT, measure::measure(app, target, candidate, &prepared.path)).await {
        Ok(Ok(measured)) => Ok(measured),
        Ok(Err(error)) if error.downcast_ref::<measure::Unplayable>().is_some() => {
            play::note_unplayable(app, choice);
            Err(Trouble::Upload { reason: "Filen kan ikke afspilles", days: 7 })
        }
        _ => Err(Trouble::NotMeasured),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_card_found_to_hold_no_video_gives_way_when_it_is_pressed() {
        if std::process::Command::new("ffprobe").arg("-version").output().is_err() {
            eprintln!("ffprobe is not here; not tested");
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let file = folder.path().join("mount/nuvio/F/film.mkv");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "not a video").unwrap();
        let mut bad = choose::tests::choice("F.1080p-A");
        bad.candidate.ready = Some("/nuvio/F/film.mkv".into());
        assert!(!play::unplayable(&app, &bad));
        assert!(matches!(prepare_and_measure(&app, &bad, true).await, Err(Trouble::Upload { days: 7, .. })));
        assert!(play::unplayable(&app, &bad));
    }
}
