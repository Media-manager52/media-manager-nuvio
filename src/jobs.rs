//! The daily jobs, one after another so they never fight over the server.
use chrono::{NaiveTime, Utc};
use chrono_tz::Europe::Copenhagen;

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

async fn run(app: &App, name: &str) -> anyhow::Result<serde_json::Value> {
    Ok(match name {
        "backup" => serde_json::json!(backup::run(app).await?.file_name().map(|n| n.to_string_lossy().into_owned())),
        "catalog" => serde_json::to_value(catalog::build::run(app).await?)?,
        _ => serde_json::to_value(nightly::run(app).await?)?,
    })
}

pub async fn forever(app: App) {
    loop {
        let config = &app.config;
        for (name, time) in [("backup", &config.backup_time), ("catalog", &config.catalog_time), ("measure", &config.measure_time)] {
            let key = format!("job:{name}");
            let saved = app.db.setting::<serde_json::Value>(&key).ok().flatten().unwrap_or_default();
            // The owner pressed "Kør nu"; starting the job clears the mark.
            let asked = saved["asked"] == true;
            let last = saved["started_at"].as_i64();
            // A new install waits for its first night instead of starting at once.
            let last = last.unwrap_or_else(|| {
                let now = crate::db::now();
                let _ = app.db.set_setting(&key, &serde_json::json!({ "started_at": now }));
                now
            });
            if !asked && !due(time, last, Utc::now()) {
                continue;
            }
            let started_at = crate::db::now();
            // Saved first, so a job that ends the program is not repeated at once.
            let _ = app.db.set_setting(&key, &serde_json::json!({ "started_at": started_at, "running": true }));
            let (worker, job) = (app.clone(), name.to_string());
            let outcome = match tokio::spawn(async move { run(&worker, &job).await }).await {
                Ok(Ok(report)) => serde_json::json!({ "ok": true, "report": report }),
                Ok(Err(error)) => serde_json::json!({ "ok": false, "error": format!("{error:#}") }),
                Err(_) => serde_json::json!({ "ok": false, "error": "the job stopped unexpectedly" }),
            };
            tracing::info!(job = name, ok = %outcome["ok"], "job finished");
            let mut saved = outcome;
            saved["started_at"] = started_at.into();
            saved["finished_at"] = crate::db::now().into();
            let _ = app.db.set_setting(&key, &saved);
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
}
