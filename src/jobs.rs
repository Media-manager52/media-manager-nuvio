//! The daily jobs, one after another so they never fight over the server.
pub mod journal;
use chrono::{NaiveTime, Utc};
use chrono_tz::Europe::Copenhagen;
use serde_json::{Value, json};

use crate::{app::App, backup, catalog, nightly};

/// True when `time` (`HH:MM`, Danish) has passed today and the job has not run since.
fn due(time: &str, last: i64, now: chrono::DateTime<Utc>) -> bool {
    let Ok(time) = NaiveTime::parse_from_str(time, "%H:%M") else { return false };
    let here = now.with_timezone(&Copenhagen);
    // A time that does not exist on the night the clock changes: the next hour.
    let at = here.date_naive().and_time(time);
    let at = at
        .and_local_timezone(Copenhagen)
        .earliest()
        .or_else(|| (at + chrono::Duration::hours(1)).and_local_timezone(Copenhagen).earliest());
    at.is_some_and(|at| at <= here && last < at.timestamp())
}

/// When the job should run now: notes that it starts. An error means that this
/// could not be read or saved; then it would run again every half minute.
fn start(app: &App, key: &str, time: &str, now: chrono::DateTime<Utc>) -> anyhow::Result<Option<i64>> {
    let saved = app.db.setting::<Value>(key)?.unwrap_or_default();
    let started_at = now.timestamp();
    // Starting the job clears the mark. Without any titles nobody can use
    // Nuvio, so that is tried again every hour.
    let asked = saved["asked"] == true
        || key == "job:catalog" && saved["started_at"].as_i64().is_some_and(|at| started_at - at >= 3600) && catalog::build::missing(app);
    match saved["started_at"].as_i64() {
        Some(last) if !asked && !due(time, last, now) => return Ok(None),
        // A new install waits for its first night instead of starting at once.
        None if !asked => {
            app.db.set_setting(key, &json!({ "started_at": started_at }))?;
            return Ok(None);
        }
        _ => {}
    }
    // Saved first, so a job that ends the program is not repeated at once.
    app.db.set_setting(key, &json!({ "started_at": started_at, "running": true }))?;
    Ok(Some(started_at))
}

async fn run(app: &App, name: &str) -> anyhow::Result<Value> {
    Ok(match name {
        "backup" => json!({"destination":backup::run(app).await?.1}),
        "catalog" => serde_json::to_value(catalog::build::run(app).await?)?,
        _ => serde_json::to_value(nightly::run(app).await?)?,
    })
}

/// Starts the job at the next round instead of tonight.
pub fn ask(app: &App, name: &str) -> anyhow::Result<()> {
    let key = format!("job:{name}");
    let mut saved = app.db.setting::<Value>(&key)?.filter(Value::is_object).unwrap_or_else(|| json!({}));
    saved["asked"] = true.into();
    app.db.set_setting(&key, &saved)
}

pub async fn forever(newest: App) {
    match catalog::build::wanted(&newest) {
        Ok(true) => _ = ask(&newest, "catalog"),
        Ok(false) => {}
        Err(error) => tracing::error!("catalog settings: {error:#}"),
    }
    loop {
        let app = newest.current();
        let config = &app.config;
        for (name, time) in [("backup", &config.backup_time), ("catalog", &config.catalog_time), ("measure", &config.measure_time)] {
            let key = format!("job:{name}");
            let started_at = match start(&app, &key, time, Utc::now()) {
                Ok(Some(at)) => at,
                Ok(None) => continue,
                Err(error) => {
                    tracing::error!(job = name, "the job waits, its start could not be saved: {error:#}");
                    continue;
                }
            };
            journal::record(&app, name, started_at, None);
            let (worker, job) = (app.clone(), name.to_string());
            let outcome = match tokio::spawn(async move { run(&worker, &job).await }).await {
                Ok(Ok(report)) => json!({ "ok": true, "report": report }),
                Ok(Err(error)) => json!({ "ok": false, "error": format!("{error:#}") }),
                Err(_) => json!({ "ok": false, "error": "the job stopped unexpectedly" }),
            };
            tracing::info!(job = name, ok = %outcome["ok"], "job finished");
            let mut saved = outcome;
            // Asked for again meanwhile, perhaps with a new key.
            if app.db.setting::<Value>(&key).ok().flatten().is_some_and(|now| now["asked"] == true) {
                saved["asked"] = true.into();
            }
            saved["started_at"] = started_at.into();
            saved["finished_at"] = crate::db::now().into();
            journal::record(&app, name, started_at, Some(&saved));
            if let Err(error) = app.db.set_setting(&key, &saved) {
                tracing::error!(job = name, "the result could not be saved: {error:#}");
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_once_a_day_in_danish_time() {
        let at = |s: &str| s.parse::<chrono::DateTime<Utc>>().unwrap();
        let last = at("2026-12-22T03:00:00Z").timestamp();
        assert!(!due("03:45", last, at("2026-12-23T02:44:00Z")));
        assert!(due("03:45", last, at("2026-12-23T02:45:00Z")));
        assert!(!due("03:45", at("2026-12-23T02:45:10Z").timestamp(), at("2026-12-23T09:00:00Z")));
        assert!(!due("", last, at("2026-12-23T09:00:00Z")));
        // 02:30 does not exist on 28 March 2027.
        assert!(due("02:30", at("2027-03-27T03:00:00Z").timestamp(), at("2027-03-28T01:31:00Z")));
    }

    #[test]
    fn a_full_disk_does_not_repeat_a_job_all_night() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let at = |s: &str| s.parse::<chrono::DateTime<Utc>>().unwrap();
        let writable = |on: bool| app.db.with(|c| c.execute_batch(&format!("PRAGMA query_only={}", !on))).unwrap();
        let start = |now: &str| matches!(start(&app, "job:x", "03:45", at(now)), Ok(Some(_)));
        assert!(!start("2026-12-22T09:00:00Z"), "a new install waits");
        writable(false);
        assert!(!start("2026-12-23T03:00:00Z"));
        writable(true);
        assert!(start("2026-12-23T03:01:00Z") && !start("2026-12-23T03:02:00Z"));
        app.db.set_setting("job:x", &serde_json::json!({ "started_at": at("2026-12-23T03:01:00Z").timestamp(), "asked": true })).unwrap();
        assert!(start("2026-12-23T03:03:00Z") && !start("2026-12-23T03:04:00Z"));
    }

    #[test]
    fn a_new_install_does_not_wait_for_the_night() {
        let folder = tempfile::tempdir().unwrap();
        let new = |key: &str| App::test(folder.path(), |c, _| c.keys.tmdb = key.into());
        assert!(!catalog::build::wanted(&new("")).unwrap(), "nothing can be built without a key");
        let app = new("k");
        assert!(catalog::build::wanted(&app).unwrap());
        let _ = app.db.set_setting("job:catalog", &json!({ "started_at": 5 }));
        ask(&app, "catalog").unwrap();
        assert_eq!(app.db.setting::<Value>("job:catalog").unwrap().unwrap(), json!({ "started_at": 5, "asked": true }));
        for name in ["catalog-snapshot.json", "catalog-snapshot-kids.json"] {
            std::fs::write(folder.path().join(name), r#"{"catalogs":{"a":[{"id":"tt1","type":"movie","name":"A"}]}}"#).unwrap();
        }
        assert!(catalog::build::wanted(&new("k")).unwrap(), "an upgrade has no streaming services yet");
        std::fs::write(folder.path().join("services.json"), "{}").unwrap();
        assert!(!catalog::build::wanted(&new("k")).unwrap());
    }
}
