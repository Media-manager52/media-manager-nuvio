//! Prepares and measures one upload while the person reads the list, so
//! pressing play joins work in progress and the next look knows the languages.
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use tokio::sync::Semaphore;

use super::{Choice, rules};
use crate::{
    altmount,
    app::App,
    measure,
    model::{Target, Viewer},
};

const PAUSE: Duration = Duration::from_secs(30 * 60);
const LIMIT: Duration = Duration::from_secs(180);
static SLOTS: Semaphore = Semaphore::const_new(2);

/// When a title was last prepared, for adults and children apart.
#[derive(Default)]
pub struct State(Mutex<HashMap<(bool, Target), Instant>>);

impl State {
    pub fn claim(&self, children: bool, target: &Target, now: Instant) -> bool {
        let mut last = self.0.lock().unwrap_or_else(|e| e.into_inner());
        last.retain(|_, at| now.saturating_duration_since(*at) < PAUSE);
        let key = (children, target.clone());
        if last.contains_key(&key) {
            return false;
        }
        last.insert(key, now);
        true
    }
}

pub fn prepare(app: &App, viewer: &Viewer, target: &Target, choices: &[Choice]) {
    let children = viewer.person.profile.children();
    let Some(choice) = rules::worth_preparing(children, choices) else { return };
    // Busy: skip it rather than work through old lists later.
    let Ok(slot) = SLOTS.try_acquire() else { return };
    if !app.streams.ahead.claim(children, target, Instant::now()) {
        return;
    }
    let (app, choice) = (app.clone(), choice.clone());
    tokio::spawn(async move {
        let _slot = slot;
        let work = async {
            match altmount::prepare(&app, &choice.target, &choice.candidate, true).await {
                Ok(file) => {
                    if let Err(error) = measure::measure(&app, &choice.target, &choice.candidate, &file.path).await {
                        tracing::info!(release = %choice.candidate.release.name, "not measured: {error:#}");
                    }
                }
                Err(failure) => tracing::info!(release = %choice.candidate.release.name, ?failure, "not prepared in advance"),
            }
        };
        if tokio::time::timeout(LIMIT, work).await.is_err() {
            tracing::info!(release = %choice.candidate.release.name, "preparing in advance took too long");
        }
    });
}
