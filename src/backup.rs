//! A checked copy of everything that cannot be made again, every night, and
//! the way back.
//!
//! A backup is one ordinary SQLite file: a copy of the database with one extra
//! table that holds the settings files. It is not encrypted: it stays on the
//! server beside the same data in plain form, so a key next to it would only be
//! one more thing to lose. Its mode is 600, because it holds the keys.
mod export;
mod remote;
mod verify;
pub use verify::verify;

use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, NaiveDateTime, Utc};
use rusqlite::{Connection, ErrorCode, OpenFlags, backup::Backup, params};

use crate::app::App;

const KEEP: usize = 7;
const DATABASE: &str = "mm.sqlite";
const CONFIG: &str = "config.toml";
const CATALOGS: [&str; 2] = ["catalogs.json", "catalogs-kids.json"];
const STAMP: &str = "%Y%m%dT%H%M%SZ";

/// The settings file. A backup must hold the one the program started with.
pub fn config_path() -> PathBuf {
    std::env::var_os("MM_CONFIG").unwrap_or_else(|| "/data/config.toml".into()).into()
}

#[derive(serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Destination {
    Local,
    Encrypted,
    VerifiedRemote,
}

pub async fn run(app: &App) -> Result<(PathBuf, Destination)> {
    let data = app.config.data_dir.clone();
    let file = tokio::task::spawn_blocking(move || make(&data, &config_path(), Utc::now())).await??;
    let destination = export::configured(&file).await.context("Den lokale sikkerhedskopi er gemt. Ekstra kopi mislykkedes")?;
    Ok((file, destination))
}

/// Newest first: name, bytes, Unix seconds.
pub fn list(app: &App) -> Vec<(String, u64, i64)> {
    list_in(&app.config.data_dir.join("backups"))
}

fn list_in(folder: &Path) -> Vec<(String, u64, i64)> {
    let mut found: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let stamp = name.strip_prefix("mm-")?.strip_suffix(".backup")?;
            let made = NaiveDateTime::parse_from_str(stamp, STAMP).ok()?.and_utc().timestamp();
            let info = entry.metadata().ok().filter(|info| info.is_file())?;
            Some((name, info.len(), made))
        })
        .collect();
    found.sort_by_key(|(_, _, made)| std::cmp::Reverse(*made));
    found
}

fn make(data: &Path, config: &Path, now: DateTime<Utc>) -> Result<PathBuf> {
    let folder = data.join("backups");
    private_folder(&folder)?;
    // Also holds off `mm backup` typed while the nightly one runs. The system
    // lets go of it when the program ends, however it ends.
    let lock = File::create(folder.join(".lock")).context("Backupmappen kan ikke skrives")?;
    if lock.try_lock().is_err() {
        bail!("En anden backup er i gang. Prøv igen om lidt");
    }
    let temporary = folder.join(".ny-backup");
    let outcome = copy(data, config, &temporary).and_then(|()| {
        let file = folder.join(format!("mm-{}.backup", now.format(STAMP)));
        fs::rename(&temporary, &file).context("Backuppen kunne ikke gemmes")?;
        File::open(&folder)?.sync_all()?;
        Ok(file)
    });
    if outcome.is_err() {
        remove_database(&temporary);
    }
    let file = outcome?;
    // Only checked copies ever get this name. The new one stays even when a
    // wrong clock makes it look like the oldest.
    let old = list_in(&folder).into_iter().map(|(name, ..)| folder.join(name)).filter(|path| *path != file);
    for path in old.skip(KEEP - 1) {
        if let Err(error) = fs::remove_file(&path) {
            tracing::warn!(%error, file = %path.display(), "old backup not removed");
        }
    }
    Ok(file)
}

fn copy(data: &Path, config: &Path, to: &Path) -> Result<()> {
    let mut files = vec![("data_dir", data.to_str().context("data_dir har et ugyldigt navn")?.as_bytes().to_vec())];
    files.push((CONFIG, fs::read(config).with_context(|| format!("{} kan ikke læses", config.display()))?));
    for name in CATALOGS {
        match fs::read(data.join(name)) {
            Ok(content) => files.push((name, content)),
            Err(error) if error.kind() == ErrorKind::NotFound => tracing::warn!(file = name, "not in the backup: the file does not exist"),
            Err(error) => return Err(error).context(format!("{name} kan ikke læses")),
        }
    }

    remove_database(to);
    private_file(to)?;
    let counts = (|| {
        // Its own connection: the program keeps reading and writing meanwhile,
        // and the open transaction makes the copy and the counts one moment.
        let source = Connection::open_with_flags(data.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        source.busy_timeout(std::time::Duration::from_secs(5))?;
        source.execute_batch("BEGIN")?;
        let counts = count(&source)?;
        let mut target = Connection::open(to)?;
        Backup::new(&source, &mut target)?.run_to_completion(i32::MAX, std::time::Duration::from_millis(100), None)?;
        target.pragma_update(None, "journal_mode", "DELETE")?;
        // They are found again by themselves and would be most of the file.
        // The replacements for uploads that did not work are kept.
        target.execute_batch("DROP TABLE IF EXISTS searches; DELETE FROM cache WHERE key NOT LIKE 'play:%'; VACUUM")?;
        target.execute_batch("CREATE TABLE backup_files (name TEXT PRIMARY KEY, content BLOB NOT NULL) STRICT")?;
        for (name, content) in &files {
            target.execute("INSERT INTO backup_files VALUES(?1,?2)", params![name, content])?;
        }
        Ok(counts)
    })()
    .map_err(|error| explain(error, "Databasen kunne ikke kopieres"))?;
    File::open(to)?.sync_all().context("Backuppen kunne ikke skrives til disken")?;

    let saved = check(to)?;
    ensure!(saved.counts == counts, "Backuppen mangler personer eller film fra biblioteket og er kasseret");
    ensure!(saved.files.len() == files.len(), "Backuppen mangler en af indstillingsfilerne og er kasseret");
    ensure!(
        files.iter().all(|(name, content)| saved.file(name) == Some(content)),
        "Indstillingerne i backuppen er forkerte. Den er kasseret"
    );
    Ok(())
}

struct Saved {
    /// People and library files.
    counts: [i64; 2],
    files: Vec<(String, Vec<u8>)>,
}

impl Saved {
    fn file(&self, name: &str) -> Option<&Vec<u8>> {
        self.files.iter().find(|(n, _)| n == name).map(|(_, content)| content)
    }
}

/// Opens a finished backup and reads all of it.
fn check(file: &Path) -> Result<Saved> {
    let read = || {
        let c = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let health: String = c.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
        let files = c
            .prepare("SELECT name, content FROM backup_files")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok((health, Saved { counts: count(&c)?, files }))
    };
    let (health, saved) = read().map_err(|error| explain(error, "Filen er ikke en brugbar backup fra Media Manager"))?;
    ensure!(health == "ok", "Backuppen er beskadiget: {health}");
    Ok(saved)
}

fn count(c: &Connection) -> rusqlite::Result<[i64; 2]> {
    c.query_row("SELECT (SELECT count(*) FROM people), (SELECT count(*) FROM library)", [], |r| Ok([r.get(0)?, r.get(1)?]))
}

/// `mm restore <file>`: puts the database and the settings files back. The
/// program must be stopped. What was there is kept in a folder of its own.
/// Needs no working `config.toml`, so it also works on a new server.
pub fn restore(file: &Path, config: &Path) -> Result<String> {
    ensure!(file.is_file(), "Backuppen {} findes ikke", file.display());
    let saved = check(file)?;
    let data = saved.file("data_dir").and_then(|d| String::from_utf8(d.clone()).ok()).context("Backuppen mangler sin datamappe")?;
    let data = Path::new(&data);
    ensure!(data.is_dir(), "Mappen {} findes ikke. Opret den, og prøv igen", data.display());
    let database = data.join(DATABASE);
    ensure_stopped(&database)?;

    // Everything that can fail for lack of space or rights comes first.
    let new_database = data.join(".gendan.sqlite");
    remove_database(&new_database);
    let mut settings = vec![(config.to_path_buf(), saved.file(CONFIG).context("Backuppen mangler config.toml")?)];
    settings.extend(CATALOGS.iter().filter_map(|name| Some((data.join(name), saved.file(name)?))));
    let prepared = prepare(file, &new_database).and_then(|()| {
        for (path, content) in &settings {
            let mut new = private_file(&beside(path))?;
            new.write_all(content).and_then(|()| new.sync_all()).with_context(|| format!("{} kan ikke skrives", path.display()))?;
        }
        keep_current(data, &settings)
    });
    let kept = match prepared {
        Ok(kept) => kept,
        Err(error) => {
            remove_database(&new_database);
            settings.iter().for_each(|(path, _)| drop(fs::remove_file(beside(path))));
            return Err(error.context("Intet er ændret"));
        }
    };

    let swap = || -> std::io::Result<()> {
        // An old -wal beside the new database would be read into it.
        for name in [DATABASE, "mm.sqlite-wal", "mm.sqlite-shm"] {
            move_if_there(&data.join(name), &kept.join(name))?;
        }
        fs::rename(&new_database, &database)?;
        for (path, _) in &settings {
            fs::rename(beside(path), path)?;
        }
        File::open(data)?.sync_all()
    };
    swap().with_context(|| format!("Gendannelsen stoppede halvvejs. Kør den igen. De gamle filer ligger i {}", kept.display()))?;
    let [people, library] = saved.counts;
    Ok(format!(
        "Gendannet: {people} personer og {library} filer i biblioteket. Det, der var før, ligger i {}. Start programmet nu.",
        kept.display()
    ))
}

/// SQLite only leaves WAL mode when nobody else has the file open.
fn ensure_stopped(database: &Path) -> Result<()> {
    if !database.exists() {
        return Ok(());
    }
    let alone = Connection::open(database).and_then(|c| {
        c.busy_timeout(std::time::Duration::ZERO)?;
        c.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get::<_, String>(0))
    });
    match alone.as_ref().map_err(|error| error.sqlite_error_code()) {
        Err(Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)) => bail!("Media Manager kører stadig. Stop programmet først"),
        // A damaged database is the very reason to restore.
        _ => Ok(()),
    }
}

/// The database as it was, without the settings files that travelled in it.
fn prepare(backup: &Path, to: &Path) -> Result<()> {
    let mut target = private_file(to)?;
    let mut source = File::open(backup).context("Backuppen kan ikke læses")?;
    std::io::copy(&mut source, &mut target).context("Databasen kunne ikke skrives. Er disken fuld?")?;
    let clean = || Connection::open(to)?.execute_batch("DROP TABLE backup_files; VACUUM");
    clean().map_err(|error| explain(error, "Databasen kunne ikke gøres klar"))?;
    target.sync_all()?;
    Ok(())
}

fn keep_current(data: &Path, settings: &[(PathBuf, &Vec<u8>)]) -> Result<PathBuf> {
    let folder = data.join(format!("foer-gendannelse-{}", Utc::now().format("%Y%m%dT%H%M%S%3fZ")));
    private_folder(&folder)?;
    for (path, _) in settings.iter().filter(|(path, _)| path.exists()) {
        let copy = folder.join(path.file_name().context("ugyldigt filnavn")?);
        fs::copy(path, &copy).with_context(|| format!("{} kunne ikke gemmes først", path.display()))?;
    }
    Ok(folder)
}

fn beside(path: &Path) -> PathBuf {
    path.with_extension("gendan")
}

fn move_if_there(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        outcome => outcome,
    }
}

fn private_folder(folder: &Path) -> Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(folder).with_context(|| format!("Mappen {} kan ikke oprettes", folder.display()))
}

fn private_file(path: &Path) -> Result<File> {
    let text = || format!("{} kan ikke skrives", path.display());
    let file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path).with_context(text)?;
    // The mode above only counts for a file that was not there.
    file.set_permissions(fs::Permissions::from_mode(0o600)).with_context(text)?;
    Ok(file)
}

fn remove_database(path: &Path) {
    for end in ["", "-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(end);
        let _ = fs::remove_file(name);
    }
}

fn explain(error: rusqlite::Error, what: &'static str) -> anyhow::Error {
    let full = error.sqlite_error_code() == Some(ErrorCode::DiskFull);
    let error = anyhow::Error::new(error);
    if full { error.context("Disken er fuld").context(what) } else { error.context(what) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Config, db::Db};

    fn install(folder: &Path, person: &str) -> (Db, PathBuf) {
        let db = Db::open(&folder.join(DATABASE)).unwrap();
        db.with(|c| c.execute("INSERT INTO people(id,name,profile,token,created_at) VALUES(?1,?1,'main',?1,1)", [person])).unwrap();
        db.with(|c| c.execute("INSERT INTO library(id,title_id,kind,title,name,path) VALUES('1','tt1','movie','T','N','/p')", [])).unwrap();
        for name in CATALOGS {
            fs::write(folder.join(name), format!("{person} {name}")).unwrap();
        }
        let config = folder.join(CONFIG);
        fs::write(&config, format!("# {person}")).unwrap();
        (db, config)
    }

    fn at(second: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_790_000_000 + second, 0).unwrap()
    }

    fn people(folder: &Path) -> Vec<String> {
        let db = Db::open(&folder.join(DATABASE)).unwrap();
        db.with(|c| c.prepare("SELECT name FROM people ORDER BY name")?.query_map([], |r| r.get(0))?.collect()).unwrap()
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn a_backup_comes_back_whole() {
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path();
        let (db, config) = install(data, "Anna");
        let file = make(data, &config, at(0)).unwrap();
        assert_eq!((mode(&file), mode(&data.join("backups"))), (0o600, 0o700));
        let [(name, size, made)] = &list_in(&data.join("backups"))[..] else { panic!() };
        assert_eq!((data.join("backups").join(name), *made), (file.clone(), at(0).timestamp()));
        assert!(*size > 0);

        // Changes after the backup, then the program running, then stopped.
        db.with(|c| c.execute("UPDATE people SET name='Bo'", [])).unwrap();
        fs::write(&config, "broken").unwrap();
        fs::remove_file(data.join(CATALOGS[1])).unwrap();
        let error = restore(&file, &config).unwrap_err().to_string();
        assert!(error.contains("Stop programmet først"), "{error}");
        assert_eq!(fs::read_to_string(&config).unwrap(), "broken");
        drop(db);

        let answer = restore(&file, &config).unwrap();
        assert!(answer.contains("1 personer og 1 filer"), "{answer}");
        assert_eq!(people(data), ["Anna"]);
        assert_eq!(fs::read_to_string(&config).unwrap(), "# Anna");
        assert_eq!(fs::read_to_string(data.join(CATALOGS[1])).unwrap(), "Anna catalogs-kids.json");
        assert_eq!((mode(&config), mode(&data.join(DATABASE))), (0o600, 0o600));
        // The keys do not stay behind in the database.
        let restored = Db::open(&data.join(DATABASE)).unwrap();
        assert!(restored.with(|c| c.query_row("SELECT 1 FROM backup_files", [], |_| Ok(()))).is_err());
        assert!(!fs::read(data.join(DATABASE)).unwrap().windows(6).any(|w| w == b"# Anna"));

        let kept = fs::read_dir(data).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with("foer-")).unwrap().path();
        assert_eq!(people(&kept), ["Bo"]);
        assert_eq!(fs::read_to_string(kept.join(CONFIG)).unwrap(), "broken");
        assert!(!data.join(".gendan.sqlite").exists());
    }

    #[test]
    fn leaves_out_what_is_fetched_again() {
        let folder = tempfile::tempdir().unwrap();
        let (db, config) = install(folder.path(), "Anna");
        db.cache("tmdb /tv/1", b"text", 1000).unwrap();
        db.cache("play:7", b"another upload", 1000).unwrap();
        let file = make(folder.path(), &config, at(0)).unwrap();
        let saved = Connection::open(file).unwrap();
        let keys: Vec<String> = saved.prepare("SELECT key FROM cache").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        assert_eq!(keys, ["play:7"]);
    }

    #[test]
    fn restores_over_a_damaged_or_missing_database() {
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path();
        let (db, config) = install(data, "Anna");
        let file = make(data, &config, at(0)).unwrap();
        drop(db);
        fs::write(data.join(DATABASE), "not a database at all").unwrap();
        fs::write(data.join("mm.sqlite-wal"), "old").unwrap();
        restore(&file, &config).unwrap();
        assert_eq!(people(data), ["Anna"]);

        fs::remove_file(data.join(DATABASE)).unwrap();
        fs::remove_file(&config).unwrap();
        restore(&file, &config).unwrap();
        assert_eq!(people(data), ["Anna"]);
        assert!(config.exists());
    }

    #[test]
    fn copies_while_the_program_writes() {
        let folder = tempfile::tempdir().unwrap();
        let (db, config) = install(folder.path(), "Anna");
        db.with(|c| {
            let open = c.transaction()?;
            open.execute("DELETE FROM people", [])?;
            // Not finished yet, so not in the copy.
            let file = make(folder.path(), &config, at(0)).unwrap();
            assert_eq!(check(&file).unwrap().counts, [1, 1]);
            open.commit()
        })
        .unwrap();
    }

    #[test]
    fn keeps_the_seven_newest() {
        let folder = tempfile::tempdir().unwrap();
        let (_db, config) = install(folder.path(), "Anna");
        let backups = folder.path().join("backups");
        for second in 1..=9 {
            make(folder.path(), &config, at(second)).unwrap();
        }
        fs::write(backups.join("notes.txt"), "mine").unwrap();
        let seconds = || list_in(&backups).iter().map(|b| b.2 - at(0).timestamp()).collect::<Vec<_>>();
        assert_eq!(seconds(), [9, 8, 7, 6, 5, 4, 3]);
        // The clock was wrong: the copy just made must survive.
        make(folder.path(), &config, at(0)).unwrap();
        assert_eq!(seconds(), [9, 8, 7, 6, 5, 4, 0]);
        assert!(backups.join("notes.txt").exists());
    }

    #[test]
    fn a_failed_backup_leaves_the_old_ones_alone() {
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path();
        let (db, config) = install(data, "Anna");
        let backups = data.join("backups");
        let good = make(data, &config, at(0)).unwrap();

        let error = make(data, &data.join("gone.toml"), at(1)).unwrap_err();
        assert!(format!("{error:#}").contains("gone.toml kan ikke læses"), "{error:#}");

        let lock = File::create(backups.join(".lock")).unwrap();
        lock.lock().unwrap();
        assert!(make(data, &config, at(2)).unwrap_err().to_string().contains("er i gang"));
        drop(lock);

        drop(db);
        // Damage in the middle of the file: only the check can see it.
        let c = Connection::open(data.join(DATABASE)).unwrap();
        c.execute_batch("PRAGMA journal_mode=DELETE").unwrap();
        let page: i64 =
            c.query_row("SELECT rootpage FROM sqlite_schema WHERE name='people_id' OR name='library_title'", [], |r| r.get(0)).unwrap();
        drop(c);
        let mut bytes = fs::read(data.join(DATABASE)).unwrap();
        let start = (page as usize - 1) * 4096;
        bytes[start..start + 4096].fill(0x55);
        fs::write(data.join(DATABASE), bytes).unwrap();
        assert!(make(data, &config, at(3)).is_err());

        assert_eq!(list_in(&backups).len(), 1);
        assert!(!backups.join(".ny-backup").exists());
        assert!(check(&good).is_ok());
    }

    #[test]
    fn refuses_a_file_that_is_no_backup() {
        let folder = tempfile::tempdir().unwrap();
        let data = folder.path();
        let (db, config) = install(data, "Anna");
        let good = make(data, &config, at(0)).unwrap();
        drop(db);
        let other = data.join("other");
        let half = fs::read(&good).unwrap();
        for content in [&b"text"[..], &half[..half.len() / 2], b""] {
            fs::write(&other, content).unwrap();
            assert!(restore(&other, &config).is_err());
        }
        assert!(restore(&data.join("missing"), &config).unwrap_err().to_string().contains("findes ikke"));
        assert!(restore(&data.join(DATABASE), &config).is_err());
        assert_eq!(people(data), ["Anna"]);
    }

    #[test]
    fn the_example_settings_work_once_a_password_is_set() {
        let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("config.example.toml");
        assert!(Config::load(&example).is_err(), "nobody may start with the example password");
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(CONFIG);
        let text = fs::read_to_string(example).unwrap();
        fs::write(&path, text.replacen("admin_password = \"\"", &format!("admin_password = \"{}\"", "x".repeat(32)), 1)).unwrap();
        let config = Config::load(&path).unwrap();
        assert!(config.indexers.is_empty());
    }
}
