//! SQLite persistence. Every front end (UI, CLI, MCP) goes through `Store`, so validation,
//! ordering, history and archiving behave the same everywhere.

pub mod backup;
mod schema;
pub mod settings;
mod tasks;
pub mod transfer;

pub use settings::Settings;
pub use tasks::Scope;

use crate::core::{Result, time};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DB_FILE: &str = "taskdesk.db";
/// Actor name for changes made by the person at the desktop.
pub const USER: &str = "user";

type Clock = Box<dyn Fn() -> i64>;

pub struct Store {
    pub(crate) conn: Connection,
    pub(crate) dir: PathBuf,
    /// Recorded in history and as the source of new tasks: `user`, `cli`, `claude-code`, …
    pub(crate) actor: String,
    clock: Clock,
}

/// `%LOCALAPPDATA%\TaskDesk`, or `TASKDESK_DATA_DIR` for tests and portable use.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("TASKDESK_DATA_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
    base.join("TaskDesk")
}

impl Store {
    pub fn open(dir: &Path, actor: &str) -> Result<Store> {
        Store::open_with_clock(dir, actor, Box::new(time::now_ms))
    }

    pub fn open_with_clock(dir: &Path, actor: &str, clock: Clock) -> Result<Store> {
        std::fs::create_dir_all(dir)?;
        let mut conn = Connection::open(dir.join(DB_FILE))?;
        configure(&conn)?;
        schema::migrate(&mut conn, dir, clock())?;
        Ok(Store { conn, dir: dir.to_owned(), actor: actor.to_owned(), clock })
    }

    pub fn now(&self) -> i64 {
        (self.clock)()
    }

    pub fn set_actor(&mut self, actor: &str) {
        self.actor = actor.to_owned();
    }

    /// Frees cached pages when memory is short.
    pub fn shrink(&self) -> Result<()> {
        Ok(self.conn.execute_batch("PRAGMA shrink_memory")?)
    }

    pub(crate) fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub(crate) fn meta_i64(&self, key: &str) -> Result<Option<i64>> {
        Ok(self.meta(key)?.and_then(|v| v.parse().ok()))
    }

    pub(crate) fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Unsaved editor text kept across a UI shutdown.
    pub fn draft(&self) -> Result<Option<Draft>> {
        Ok(self.meta("draft")?.and_then(|t| serde_json::from_str(&t).ok()))
    }

    pub fn set_draft(&self, draft: Option<&Draft>) -> Result<()> {
        match draft {
            Some(d) => self.set_meta("draft", &serde_json::to_string(d).unwrap_or_default()),
            None => {
                self.conn.execute("DELETE FROM meta WHERE key = 'draft'", [])?;
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Draft {
    /// `None` while adding a new task.
    pub task_id: Option<i64>,
    pub text: String,
}

fn configure(conn: &Connection) -> Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    // WAL lets the UI read while an assistant writes. FULL keeps every commit across power loss.
    conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    conn.execute_batch(
        "PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON; PRAGMA cache_size = -512; PRAGMA temp_store = MEMORY;",
    )?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A store in its own temporary directory with a clock the test controls.
    pub struct Fixture {
        pub store: Store,
        pub clock: Rc<Cell<i64>>,
        pub dir: PathBuf,
    }

    pub fn temp_dir() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        // Next to the test binary: a checkout may carry a low integrity label, and programs
        // started from such a folder cannot write to %TEMP%.
        let exe = std::env::current_exe().unwrap();
        exe.with_file_name(format!("test-data-{}-{n}", std::process::id()))
    }

    impl Fixture {
        pub fn new() -> Fixture {
            let dir = temp_dir();
            let clock = Rc::new(Cell::new(1_798_000_000_000));
            let c = clock.clone();
            let store = Store::open_with_clock(&dir, USER, Box::new(move || c.get())).unwrap();
            Fixture { store, clock, dir }
        }

        /// A second connection, as another process would have.
        pub fn other(&self, actor: &str) -> Store {
            let c = self.clock.clone();
            Store::open_with_clock(&self.dir, actor, Box::new(move || c.get())).unwrap()
        }

        pub fn advance(&self, ms: i64) {
            self.clock.set(self.clock.get() + ms);
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // The connection must close before Windows lets the directory go.
            self.store.conn = Connection::open_in_memory().unwrap();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}
