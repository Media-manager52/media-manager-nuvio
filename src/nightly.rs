//! Prepares and measures titles before anybody asks for them: at night the
//! titles people probably open next, and while somebody watches the next one.
mod ahead;
mod choose;
mod plan;

use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};

use anyhow::{Result, anyhow};
use chrono::{Datelike, Utc};
use chrono_tz::Europe::Copenhagen;
use tokio::time::{sleep, timeout};

pub use ahead::{list_opened, next_episode, well_into};

use crate::{
    altmount,
    app::App,
    catalog::{data, personal, settings},
    db::now,
    indexers::budget,
    library, measure,
    model::{Candidate, Kind, Measured, Person, Profile, Target, Viewer},
    playback::live,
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
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Report {
    pub finished_at: i64,
    /// Titles that got a ready upload tonight, measured and right for whom it is for.
    pub measured: u32,
    /// Children's titles where the measured upload has no Danish speech, or does not say.
    pub without_danish: u32,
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
    Failed(String),
    /// Nothing is wrong with the title; it is tried again the next night.
    Later(&'static str),
    Silent(&'static str),
}

pub async fn run(app: &App) -> Result<Report> {
    let _only_one = app.nightly.running.try_lock().map_err(|_| anyhow!("Natkørslen er allerede i gang"))?;
    let mut report = Report::default();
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
    let mut notes: BTreeMap<String, Note> = app.db.setting(NOTES).unwrap_or_default().unwrap_or_default();
    plan::forget_old(&mut notes, now());
    let (mut guesses, mut silent) = (0, 0);
    for (done, job) in jobs.iter().enumerate() {
        let key = job.key();
        if ready(app, &job.target, job.danish()) {
            notes.remove(&key);
            report.skipped += 1;
            continue;
        }
        if notes.get(&key).is_some_and(|n| n.until > now()) {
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
            return Ok(reason);
        }
        let mut note = notes.remove(&key).unwrap_or_default();
        let outcome = one(app, job, &mut note, end, &mut guesses).await;
        silent = if matches!(outcome, Outcome::Silent(_)) { silent + 1 } else { 0 };
        let (result, reason) = match outcome {
            Outcome::Ready => (&mut report.skipped, "already ready".to_string()),
            Outcome::Measured => (&mut report.measured, "measured".into()),
            Outcome::WithoutDanish => {
                note.failed("Ingen målt dansk tale", now(), job.longest_pause_days());
                (&mut report.without_danish, "no Danish speech measured".into())
            }
            Outcome::Failed(reason) => {
                note.failed(&reason, now(), job.longest_pause_days());
                (&mut report.failed, reason)
            }
            Outcome::Later(reason) => (&mut report.skipped, reason.into()),
            Outcome::Silent(reason) => (&mut report.failed, reason.into()),
        };
        *result += 1;
        tracing::info!(title = %job.target.stremio_id(), result = reason, "nightly");
        if note.worth_keeping(now()) {
            notes.insert(key, note);
        }
        app.db.set_setting(NOTES, &notes)?;
    }
    app.db.set_setting(NOTES, &notes)?;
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
    let mut problem = None;
    for profile in [Profile::Kids, Profile::Main] {
        match settings::load(&settings::path(app, profile)) {
            Ok(rows) => jobs.extend(plan::front_page(&rows, &data::current(app, profile), profile, month)),
            Err(error) => {
                tracing::warn!(%error, "nightly: catalog settings");
                let whose = if profile.children() { "børnenes" } else { "de voksnes" };
                problem = Some(format!("Færdig, men {whose} katalogindstillinger kunne ikke læses"));
            }
        }
    }
    (plan::each_once(jobs), problem)
}

/// Is a good file ready already? Asks no indexer.
fn ready(app: &App, target: &Target, danish: bool) -> bool {
    let mut files: Vec<Candidate> = library::find(app, target);
    files.extend(altmount::ready_for(app, target));
    measure::apply(app, target, &mut files);
    files.iter().any(|c| choose::covers(c, danish))
}

/// Waits while somebody watches, and a moment after, so the change to the next
/// episode is not disturbed. False when the night ended first.
async fn quiet(app: &App, end: i64) -> bool {
    let mut busy = false;
    while now() < end {
        let watching = !live::now_playing(app).is_empty();
        if !watching && !busy {
            return true;
        }
        busy = watching;
        sleep(QUIET_CHECK).await;
    }
    false
}

async fn one(app: &App, job: &Job, note: &mut Note, end: i64, guesses: &mut u32) -> Outcome {
    let viewer = Viewer { person: Person { profile: job.profile, ..Default::default() }, ..Default::default() };
    let choices = match timeout(SEARCH_WAIT, streams::ranked(app, &viewer, &job.target, true)).await {
        Ok(Ok(choices)) => choices,
        Ok(Err(_)) => return Outcome::Silent("search failed"),
        Err(_) => return Outcome::Silent("search took too long"),
    };
    let danish = job.danish();
    if choices.iter().any(|c| choose::covers(&c.candidate, danish)) {
        return Outcome::Ready;
    }
    let mut skip = note.skipped_uploads(now());
    let (mut without_danish, mut guessed, mut failure) = (false, false, None);
    for _ in 0..MAX_TRIES {
        let usage = budget::usage(app);
        let held = plan::held_back(&app.config.indexers, &usage, now());
        let may_guess = !guessed && *guesses < MAX_GUESSES;
        let Some(choice) = choose::pick(&choices, danish, &skip, &held, may_guess) else {
            if !without_danish && failure.is_none() {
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
        let upload = choose::upload_key(&choice.candidate);
        skip.insert(upload.clone());
        match prepare_and_measure(app, choice, true).await {
            Ok(found) if choose::good(&found, danish) => return Outcome::Measured,
            Ok(found) if choose::shows_everywhere(&found) => without_danish = true,
            Ok(_) => failure = Some("Kræver et tv med Dolby Vision"),
            Err(Trouble::Silent) => return Outcome::Silent("no answer while preparing"),
            Err(Trouble::Upload { reason, days }) => {
                note.skip_upload(upload, now(), days);
                failure = Some(reason);
            }
        }
    }
    match failure {
        _ if without_danish => Outcome::WithoutDanish,
        Some(reason) => Outcome::Failed(reason.into()),
        None => Outcome::Failed(if choices.is_empty() { "Ingen udgaver fundet" } else { "Ingen egnet udgave" }.into()),
    }
}

enum Trouble {
    /// AltMount or the indexer does not answer; nothing is known about the upload.
    Silent,
    /// This upload is not tried again by itself for `days`. A person still can.
    Upload { reason: &'static str, days: i64 },
}

async fn prepare_and_measure(app: &App, choice: &Choice, background: bool) -> Result<Measured, Trouble> {
    use altmount::Failure;
    let (target, candidate) = (&choice.target, &choice.candidate);
    let prepared = match timeout(PREPARE_WAIT, altmount::prepare(app, target, candidate, background)).await {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(Failure::Unavailable)) => return Err(Trouble::Silent),
        Ok(Err(Failure::Dead)) => return Err(Trouble::Upload { reason: "Udgaven er væk", days: 7 }),
        Ok(Err(Failure::EpisodeMissing)) => return Err(Trouble::Upload { reason: "Afsnittet er ikke i udgaven", days: 7 }),
        Ok(Err(Failure::Failed)) => return Err(Trouble::Upload { reason: "Klargøringen fejlede", days: 2 }),
        Err(_) => return Err(Trouble::Upload { reason: "Klargøringen tog for lang tid", days: 2 }),
    };
    match timeout(MEASURE_WAIT, measure::measure(app, target, candidate, &prepared.path)).await {
        Ok(Ok(measured)) => Ok(measured),
        _ => Err(Trouble::Upload { reason: "Klargjort, men kunne ikke måles", days: 2 }),
    }
}
