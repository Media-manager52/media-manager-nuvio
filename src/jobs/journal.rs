//! Compact, owner-readable job history. Only enums and numbers are persisted
//! here. Provider errors can contain identifiers and never enter the export.
use crate::app::App;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const KEY: &str = "jobs:journal";
const MAX: usize = 200;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Task {
    Backup,
    Catalog,
    Measure,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ResultCode {
    Running,
    Failed,
    Local,
    Encrypted,
    VerifiedRemote,
    Built { rows: u64, titles: u64, issues: usize },
    Prepared { ready: u64, failed: u64, skipped: u64, pending: u64, no_danish: u64, unknown: u64, stopped: bool },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub task: Task,
    pub started: i64,
    pub ended: Option<i64>,
    pub result: ResultCode,
}

fn summary(task: Task, saved: &Value) -> ResultCode {
    if saved["ok"] != true {
        return ResultCode::Failed;
    }
    let report = &saved["report"];
    let count = |field: &str| report[field].as_u64().unwrap_or_default();
    match task {
        Task::Backup => match report["destination"].as_str() {
            Some("verified_remote") => ResultCode::VerifiedRemote,
            Some("encrypted") => ResultCode::Encrypted,
            _ => ResultCode::Local,
        },
        Task::Catalog => {
            ResultCode::Built { rows: count("rows"), titles: count("titles"), issues: report["problems"].as_array().map_or(0, Vec::len) }
        }
        Task::Measure => ResultCode::Prepared {
            ready: count("measured"),
            failed: count("failed"),
            skipped: count("skipped"),
            pending: count("not_reached"),
            no_danish: count("without_danish"),
            unknown: count("speech_unknown"),
            stopped: report["stopped_because"].as_str().is_some_and(|s| !s.is_empty() && s != "Færdig"),
        },
    }
}

pub fn load(app: &App) -> anyhow::Result<Vec<Entry>> {
    Ok(app.db.setting(KEY)?.unwrap_or_default())
}

// Only jobs::forever writes the journal, in execution order. An interrupted
// entry remains open, so a restart is distinguishable from a clean finish.
pub(super) fn record(app: &App, name: &str, started: i64, saved: Option<&Value>) {
    let task = match name {
        "backup" => Task::Backup,
        "catalog" => Task::Catalog,
        "measure" => Task::Measure,
        _ => return,
    };
    let update = || -> anyhow::Result<()> {
        let mut entries = load(app)?;
        let mut item = Entry { task, started, ended: None, result: ResultCode::Running };
        if let Some(value) = saved {
            item.ended = value["finished_at"].as_i64();
            item.result = summary(task, value);
            if entries.last().is_some_and(|e| e.task == task && e.started == started && e.result == ResultCode::Running) {
                entries.pop();
            }
        }
        entries.push(item);
        entries.drain(..entries.len().saturating_sub(MAX));
        app.db.set_setting(KEY, &entries)
    };
    if let Err(error) = update() {
        tracing::warn!(%error,"job history could not be saved");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn bounded_and_never_stores_free_text() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        for i in 1..=201 {
            record(&app, "measure", i, None);
        }
        record(&app, "measure", 201, Some(&json!({"ok":true,"finished_at":222,"report":{"measured":8,"stopped_because":"secret"}})));
        record(&app, "backup", 223, Some(&json!({"ok":false,"error":"secret","finished_at":224})));
        let entries = load(&app).unwrap();
        assert_eq!(entries.len(), MAX);
        assert!(matches!(entries[MAX - 2].result, ResultCode::Prepared { ready: 8, stopped: true, .. }));
        assert_eq!(entries[MAX - 1].result, ResultCode::Failed);
        assert!(!serde_json::to_string(&entries).unwrap().contains("secret"));
    }
}
