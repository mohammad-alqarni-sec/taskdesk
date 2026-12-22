//! Versioned schema. Each migration runs in one transaction and the version is stored in
//! `PRAGMA user_version`. An existing database is backed up before it is changed.

use crate::core::{Error, Result};
use rusqlite::{Connection, TransactionBehavior};
use std::path::Path;

/// Append only: never edit a released migration.
const MIGRATIONS: &[&str] = &[
    // 1: initial schema
    "CREATE TABLE tasks (
        id          INTEGER PRIMARY KEY AUTOINCREMENT,
        uid         TEXT NOT NULL UNIQUE,
        title       TEXT NOT NULL,
        notes       TEXT NOT NULL DEFAULT '',
        project     TEXT NOT NULL DEFAULT '',
        status      TEXT NOT NULL CHECK (status IN ('todo', 'in-progress', 'finish')),
        position    INTEGER NOT NULL DEFAULT 0,
        priority    TEXT NOT NULL DEFAULT 'normal' CHECK (priority IN ('low', 'normal', 'high')),
        pinned      INTEGER NOT NULL DEFAULT 0,
        due_at      INTEGER,
        reminder_at INTEGER,
        reminded_at INTEGER,
        created_at  INTEGER NOT NULL,
        started_at  INTEGER,
        completed_at INTEGER,
        archived_at INTEGER,
        deleted_at  INTEGER,
        updated_at  INTEGER NOT NULL,
        source      TEXT NOT NULL DEFAULT 'user',
        version     INTEGER NOT NULL DEFAULT 1,
        CHECK ((status = 'finish') = (completed_at IS NOT NULL))
    );
    CREATE INDEX tasks_board ON tasks(status, pinned DESC, position) WHERE archived_at IS NULL AND deleted_at IS NULL;
    CREATE INDEX tasks_reminder ON tasks(reminder_at) WHERE reminder_at IS NOT NULL AND reminded_at IS NULL;
    CREATE TABLE links (
        id       INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id  INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        kind     TEXT NOT NULL CHECK (kind IN ('file', 'folder', 'url')),
        label    TEXT NOT NULL,
        target   TEXT NOT NULL
    );
    CREATE INDEX links_task ON links(task_id);
    CREATE TABLE events (
        id          INTEGER PRIMARY KEY AUTOINCREMENT,
        task_id     INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
        action      TEXT NOT NULL,
        from_status TEXT,
        to_status   TEXT,
        actor       TEXT NOT NULL,
        timestamp   INTEGER NOT NULL,
        before      TEXT,             -- JSON snapshot used by undo
        version_after INTEGER,        -- undo is valid only while the task still has this version
        undone      INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX events_task ON events(task_id, id);
    CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;",
];

pub const VERSION: i64 = MIGRATIONS.len() as i64;

pub fn user_version(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

pub fn migrate(conn: &mut Connection, dir: &Path, now: i64) -> Result<()> {
    migrate_with(conn, dir, now, MIGRATIONS)
}

fn migrate_with(conn: &mut Connection, dir: &Path, now: i64, migrations: &[&str]) -> Result<()> {
    let target = migrations.len() as i64;
    let version = user_version(conn)?;
    if version == target {
        return Ok(());
    }
    if version > target {
        return Err(Error::invalid(
            "The task database was created by a newer version of TaskDesk. Update TaskDesk to open it.",
        ));
    }
    if version > 0 {
        super::backup::write(conn, dir, super::backup::Kind::Safety, now)?;
    }
    // IMMEDIATE serialises two processes that start at once; re-read the version under the lock.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for sql in &migrations[(version.clamp(0, target)) as usize..] {
        tx.execute_batch(sql)?;
    }
    tx.pragma_update(None, "user_version", target)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::NewTask;
    use crate::store::{backup, testing::Fixture};

    #[test]
    fn upgrade_keeps_data_and_backs_up_first() {
        let mut f = Fixture::new();
        f.store.add(NewTask { title: "مهمة".into(), ..Default::default() }).unwrap();
        let mut next = MIGRATIONS.to_vec();
        next.push("ALTER TABLE tasks ADD COLUMN colour TEXT");
        let now = f.store.now();
        migrate_with(&mut f.store.conn, &f.dir, now, &next).unwrap();
        assert_eq!(user_version(&f.store.conn).unwrap(), VERSION + 1);
        let title: String = f.store.conn.query_row("SELECT title FROM tasks", [], |r| r.get(0)).unwrap();
        assert_eq!(title, "مهمة");
        assert_eq!(backup::list(&f.dir).unwrap().len(), 1);
    }

    #[test]
    fn failed_migration_changes_nothing() {
        let mut f = Fixture::new();
        let mut next = MIGRATIONS.to_vec();
        next.push("CREATE TABLE extra (x); INSERT INTO missing VALUES (1)");
        let now = f.store.now();
        assert!(migrate_with(&mut f.store.conn, &f.dir, now, &next).is_err());
        assert_eq!(user_version(&f.store.conn).unwrap(), VERSION);
        assert!(f.store.conn.prepare("SELECT * FROM extra").is_err());
    }

    #[test]
    fn newer_database_is_refused() {
        let mut f = Fixture::new();
        f.store.conn.pragma_update(None, "user_version", VERSION + 5).unwrap();
        assert!(migrate(&mut f.store.conn, &f.dir, 0).is_err());
    }
}
