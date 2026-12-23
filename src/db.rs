//! One SQLite file. Queries are short, so they run under one lock right where
//! they are needed. Never hold the lock across an `.await`.
use std::path::Path;
use std::sync::Mutex;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

pub struct Db(Mutex<Connection>);

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        Self::prepare(Connection::open(path)?)
    }

    pub fn memory() -> Db {
        Self::prepare(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn prepare(c: Connection) -> Result<Db> {
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000; PRAGMA foreign_keys=ON;")?;
        c.execute_batch(include_str!("schema.sql"))?;
        Ok(Db(Mutex::new(c)))
    }

    pub fn with<T>(&self, f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>) -> Result<T> {
        // A panic in another query cannot leave SQLite half changed: an open
        // transaction rolls back when it is dropped.
        let mut c = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Ok(f(&mut c)?)
    }

    pub fn setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let text: Option<String> = self.with(|c| c.query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get(0)).optional())?;
        Ok(text.map(|t| serde_json::from_str(&t)).transpose()?)
    }

    pub fn set_setting<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let text = serde_json::to_string(value)?;
        self.with(|c| c.execute("INSERT INTO settings VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [key, &text]))?;
        Ok(())
    }

    pub fn cached(&self, key: &str) -> Result<Option<Vec<u8>>> {
        self.with(|c| c.query_row("SELECT value FROM cache WHERE key=?1 AND expires_at>?2", params![key, now()], |r| r.get(0)).optional())
    }

    pub fn cache(&self, key: &str, value: &[u8], seconds: i64) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO cache VALUES(?1,?2,?3) ON CONFLICT(key) DO UPDATE SET value=excluded.value, expires_at=excluded.expires_at",
                params![key, value, now() + seconds],
            )
        })?;
        Ok(())
    }
}
