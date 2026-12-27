//! The facts behind "is everything well", and what they mean.
use std::{path::Path, time::Duration};

use serde_json::Value;
use tokio::time::timeout;

use super::pages::{clock, gigabytes, when};
use crate::{altmount, app::App, backup, indexers::budget};

const HOUR: i64 = 3600;
const GB: u64 = 1_000_000_000;

/// Name in the settings, name on the page, and what it does.
pub const JOBS: [(&str, &str, &str); 3] = [
    ("backup", "Sikkerhedskopi", "Gemmer en kopi af databasen og indstillingerne."),
    ("catalog", "Katalog", "Henter nye film og serier til rækkerne i Nuvio."),
    ("measure", "Klargøring", "Gør film og afsnit klar på forhånd, så de starter hurtigt."),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Good,
    /// Worth knowing; nothing to do.
    Note,
    Bad,
}

#[derive(Debug, PartialEq)]
pub struct Check {
    pub level: Level,
    pub label: &'static str,
    pub text: String,
}

pub struct Job {
    pub name: &'static str,
    pub what: &'static str,
    pub check: Check,
    /// Waits for `jobs.rs` to start it.
    pub asked: bool,
    pub running: bool,
    /// More to read: the technical error, or rows that kept yesterday's titles.
    pub details: Vec<String>,
}

pub struct Indexer {
    pub name: String,
    pub disabled: bool,
    pub searches: (u32, u32),
    pub grabs: (u32, u32),
    pub cooling_until: Option<i64>,
}

pub struct Facts {
    pub checks: Vec<Check>,
    pub jobs: Vec<Job>,
    pub backups: Vec<(String, u64, i64)>,
}

pub async fn gather(app: &App, started: i64) -> Facts {
    let config = &app.config;
    let (answer, mount, disk) =
        tokio::join!(timeout(Duration::from_secs(5), altmount::status(app)), mount_open(&config.altmount.mount), disk(&config.data_dir));
    let version = match answer {
        Ok(Ok(version)) => Some(version),
        Ok(Err(error)) => {
            tracing::warn!("AltMount does not answer: {error:#}");
            None
        }
        Err(_) => None,
    };
    let database = ["mm.sqlite", "mm.sqlite-wal"].map(|name| std::fs::metadata(config.data_dir.join(name)).map_or(0, |info| info.len()));
    let database = database.iter().sum();
    let now = crate::db::now();
    let backups = backup::list(app);
    let times = [&config.backup_time, &config.catalog_time, &config.measure_time];
    let jobs = JOBS.iter().zip(times).map(|(job, time)| {
        let saved = app.db.setting(&format!("job:{}", job.0)).ok().flatten().unwrap_or_default();
        read_job(*job, time, &saved, started, now)
    });
    let checks = vec![
        altmount_check(version.as_deref()),
        mount_check(mount),
        indexer_check(&indexers(app), now),
        disk_check(disk, database),
        backup_check(backups.first().map(|b| b.2), &config.backup_time, now),
        lists_check(crate::search::saved_answers(app)),
    ];
    Facts { checks, jobs: jobs.collect(), backups }
}

pub fn indexers(app: &App) -> Vec<Indexer> {
    let used = budget::usage(app);
    let one = |config: &crate::config::Indexer| {
        let used = used.iter().find(|u| u.indexer == config.name).cloned().unwrap_or_default();
        Indexer {
            name: config.name.clone(),
            disabled: config.disabled,
            searches: (used.searches_today, config.searches_per_day),
            grabs: (used.grabs_today, config.grabs_per_day),
            cooling_until: used.cooling_down_until,
        }
    };
    app.config.indexers.iter().map(one).collect()
}

/// A mount that hangs must not hang the page or a later shutdown, so it is
/// read on a thread nobody waits for.
async fn mount_open(mount: &Path) -> bool {
    let (mount, (tell, told)) = (mount.to_owned(), tokio::sync::oneshot::channel());
    std::thread::spawn(move || tell.send(altmount::files::mount_works(&mount)));
    matches!(timeout(Duration::from_secs(3), told).await, Ok(Ok(true)))
}

/// Free and total bytes.
async fn disk(folder: &Path) -> Option<(u64, u64)> {
    let ask = tokio::process::Command::new("df").arg("-kP").arg("--").arg(folder).kill_on_drop(true).output();
    let answer = timeout(Duration::from_secs(3), ask).await.ok()?.ok()?;
    read_df(&String::from_utf8_lossy(&answer.stdout))
}

pub fn read_df(text: &str) -> Option<(u64, u64)> {
    let words: Vec<&str> = text.lines().nth(1)?.split_whitespace().collect();
    // A disk name can hold spaces; the first three numbers are total, used, free.
    let numbers = words.windows(3).find_map(|w| Some([w[0].parse::<u64>().ok()?, w[1].parse().ok()?, w[2].parse().ok()?]))?;
    Some((numbers[2].saturating_mul(1024), numbers[0].saturating_mul(1024)))
}

fn altmount_check(version: Option<&str>) -> Check {
    let (level, text) = match version {
        Some(version) => (Level::Good, format!("Svarer. Version {version}.")),
        None => (Level::Bad, "Svarer ikke. Intet nyt kan starte, før AltMount kører igen. Prøv at genstarte AltMount.".into()),
    };
    Check { level, label: "AltMount", text }
}

fn mount_check(open: bool) -> Check {
    let (level, text) = match open {
        true => (Level::Good, "Kan læses."),
        false => (
            Level::Bad,
            "AltMounts mappe er ikke tilsluttet eller kan ikke læses. Så kan ingen film afspilles. Genstart AltMount og derefter Media Manager.",
        ),
    };
    Check { level, label: "AltMounts filer", text: text.into() }
}

/// Films are streamed, so little is kept: the NZB files (`altmount/nzbs.rs`
/// stops at 1 GB), the seven backups and the one being made. A night cannot be
/// done without room for one more copy of the database and what it writes.
pub fn disk_check(disk: Option<(u64, u64)>, database: u64) -> Check {
    let (comfortable, least) = (GB + 8 * database, GB / 2 + 2 * database);
    let (level, text) = match disk {
        None => (Level::Note, "Pladsen kan ikke måles.".into()),
        Some((free, total)) => {
            let text = format!("Der er {} fri ud af {}.", gigabytes(free), gigabytes(total));
            match free {
                _ if free < least => {
                    (Level::Bad, format!("Næsten fuld. {text} Slet noget andet på serveren, før sikkerhedskopier og afspilning går i stå."))
                }
                _ if free < comfortable => {
                    (Level::Note, format!("{text} Det er lidt: Media Manager kan komme til at bruge {}.", gigabytes(comfortable)))
                }
                _ => (Level::Good, format!("{text} Det er rigeligt.")),
            }
        }
    };
    Check { level, label: "Diskplads", text }
}

pub fn backup_check(newest: Option<i64>, time: &str, now: i64) -> Check {
    let (level, text) = match newest {
        Some(at) if time.is_empty() => (Level::Note, format!("Fra {}. Der tages ikke nye, for det er slået fra.", when(at, now))),
        Some(at) if now - at > 36 * HOUR => (Level::Bad, format!("Fra {}. Der skulle være taget en siden.", when(at, now))),
        Some(at) => (Level::Good, format!("Fra {}.", when(at, now))),
        None if time.is_empty() => (Level::Bad, "Slået fra, og der er ingen kopi.".into()),
        None => (Level::Note, format!("Ingen endnu. Tages hver nat kl. {}.", time.replace(':', "."))),
    };
    Check { level, label: "Nyeste sikkerhedskopi", text }
}

/// How many titles have a search answer ready.
fn lists_check(ready: u32) -> Check {
    let (level, text) = match ready {
        0 => (Level::Note, "Ingen endnu. De bliver fundet lidt efter lidt, når kataloget er bygget.".into()),
        n => (Level::Good, format!("{n} titler er slået op på forhånd, så deres lister åbner med det samme.")),
    };
    Check { level, label: "Lister klar på forhånd", text }
}

impl Indexer {
    pub fn used_up(&self) -> bool {
        self.searches.1 > 0 && self.searches.0 >= self.searches.1
    }

    pub fn check(&self, now: i64) -> (Level, String) {
        let full = |(used, limit): (u32, u32)| limit > 0 && used >= limit;
        match self.cooling_until.filter(|t| *t > now) {
            _ if self.disabled => (Level::Note, "Slået fra".into()),
            Some(until) => (Level::Note, format!("Holder pause til {}", when(until, now))),
            None if self.used_up() => (Level::Note, "Dagens søgninger er brugt".into()),
            None if full(self.grabs) => (Level::Note, "Dagens hentninger er brugt".into()),
            None => (Level::Good, "Klar".into()),
        }
    }
}

pub fn indexer_check(all: &[Indexer], now: i64) -> Check {
    let on: Vec<&Indexer> = all.iter().filter(|i| !i.disabled).collect();
    let resting: Vec<String> =
        on.iter().filter(|i| i.check(now).0 != Level::Good).map(|i| format!("{}: {}.", i.name, i.check(now).1.to_lowercase())).collect();
    let can_search = on.iter().filter(|i| !i.used_up() && i.cooling_until.is_none_or(|t| t <= now)).count();
    let (level, text) = match (on.len(), can_search) {
        (0, _) => (Level::Bad, "Der er ingen indexere, så intet nyt kan findes.".into()),
        (_, 0) => (Level::Bad, format!("Ingen kan søge lige nu, så kun det, der allerede er klar, kan afspilles. {}", resting.join(" "))),
        (n, _) if resting.is_empty() => (Level::Good, format!("Alle {n} er klar.")),
        (n, ready) => (Level::Note, format!("{ready} af {n} kan søge. {}", resting.join(" "))),
    };
    Check { level, label: "Indexere", text }
}

/// Reads what `jobs.rs` saved. `started` is when this program started.
pub fn read_job(job: (&'static str, &'static str, &'static str), time: &str, saved: &Value, started: i64, now: i64) -> Job {
    let (name, label, what) = job;
    let began = saved["started_at"].as_i64().unwrap_or(0);
    let ended = when(saved["finished_at"].as_i64().unwrap_or(began), now);
    let running = saved["running"] == true && began + 2 >= started;
    let mut details = Vec::new();
    let (level, text) = if running {
        (Level::Good, format!("I gang siden kl. {}.", clock(began)))
    } else if saved["running"] == true {
        (Level::Bad, format!("Blev afbrudt af en genstart {}.", when(began, now)))
    } else if saved["ok"] == false {
        details.extend(saved["error"].as_str().map(String::from));
        (Level::Bad, format!("Mislykkedes {ended}."))
    } else if time.is_empty() {
        (Level::Note, "Slået fra.".into())
    } else if saved["ok"] != true {
        (Level::Note, format!("Har ikke kørt endnu. Kører hver nat kl. {}.", time.replace(':', ".")))
    } else if now - began > 30 * HOUR {
        (Level::Bad, format!("Har ikke kørt siden {ended}."))
    } else {
        let report = &saved["report"];
        let count = |field: &str| report[field].as_u64().unwrap_or(0);
        let (level, text) = match name {
            "catalog" => {
                details.extend(report["problems"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(String::from));
                let kept = if details.is_empty() { "" } else { " Noget gik ikke helt efter planen." };
                (
                    if details.is_empty() { Level::Good } else { Level::Note },
                    format!("{} rækker med {} titler.{kept}", count("rows"), count("titles")),
                )
            }
            "measure" => {
                details.extend(report["stopped_because"].as_str().filter(|s| !s.is_empty()).map(String::from));
                let (ready, failed) = (count("measured"), count("failed"));
                let level = if ready == 0 && failed > 0 { Level::Note } else { Level::Good };
                (level, format!("{ready} gjort klar, {failed} mislykkedes, {} sprunget over.", count("skipped")))
            }
            "backup" => (
                Level::Good,
                match report["destination"].as_str() {
                    Some("verified_remote") => "Gemt lokalt. Krypteret fjernkopi læst tilbage og bekræftet.",
                    Some("encrypted") => "Gemt lokalt og eksporteret med kryptering.",
                    Some("local") => "Gemt lokalt uden kryptering.",
                    _ => "Gemt.",
                }
                .into(),
            ),
            _ => (Level::Good, "Gemt.".into()),
        };
        (level, format!("Færdig {ended}. {text}"))
    };
    Job { name, what, check: Check { level, label, text }, asked: saved["asked"] == true && !running, running, details }
}
