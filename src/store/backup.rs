//! Consistent copies through SQLite's online backup API, verified before older ones rotate.

use super::{DB_FILE, Store, configure, schema};
use crate::core::{Error, Result, time};
use rusqlite::{Connection, OpenFlags, backup::Backup};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Successful backups kept for each kind.
const KEEP: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// At most one a day, when something changed.
    Auto,
    /// Requested by the user.
    Manual,
    /// Taken before a restore, import or upgrade.
    Safety,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Auto => "auto",
            Kind::Manual => "manual",
            Kind::Safety => "safety",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Kind::Auto => "Automatic",
            Kind::Manual => "Manual",
            Kind::Safety => "Before a restore or import",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Info {
    pub path: PathBuf,
    pub kind: Kind,
    /// UTC time from the file name.
    pub at: i64,
}

fn folder(dir: &Path) -> PathBuf {
    dir.join("backups")
}

/// `taskdesk-auto-20261222-150405123.db`
fn parse_name(path: &Path) -> Option<Info> {
    let name = path.file_name()?.to_str()?.strip_prefix("taskdesk-")?.strip_suffix(".db")?;
    let mut parts = name.split('-');
    let (kind, date, clock) = (parts.next()?, parts.next()?, parts.next()?);
    let kind = [Kind::Auto, Kind::Manual, Kind::Safety].into_iter().find(|k| k.as_str() == kind)?;
    if date.len() != 8 || clock.len() != 9 || !date.is_ascii() || !clock.is_ascii() || parts.next().is_some() {
        return None;
    }
    let text = format!(
        "{}-{}-{}T{}:{}:{}.{}Z",
        &date[..4],
        &date[4..6],
        &date[6..],
        &clock[..2],
        &clock[2..4],
        &clock[4..6],
        &clock[6..]
    );
    Some(Info { path: path.to_owned(), kind, at: time::parse(&text).ok()? })
}

/// Newest first.
pub fn list(dir: &Path) -> Result<Vec<Info>> {
    let entries = match std::fs::read_dir(folder(dir)) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut found: Vec<Info> = entries.filter_map(|e| parse_name(&e.ok()?.path())).collect();
    found.sort_by_key(|i| std::cmp::Reverse(i.at));
    Ok(found)
}

fn check(conn: &Connection) -> Result<()> {
    let verdict: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if verdict != "ok" {
        return Err(Error::invalid(format!("The database copy is damaged: {verdict}")));
    }
    Ok(())
}

pub(super) fn write(conn: &Connection, dir: &Path, kind: Kind, now: i64) -> Result<PathBuf> {
    let folder = folder(dir);
    std::fs::create_dir_all(&folder)?;
    // A free name: two backups in the same millisecond must not replace each other.
    let path = (now..)
        .map(|at| {
            let stamp: String = time::iso(at).chars().filter(char::is_ascii_digit).collect();
            folder.join(format!("taskdesk-{}-{}-{}.db", kind.as_str(), &stamp[..8], &stamp[8..]))
        })
        .find(|p| !p.exists())
        .unwrap_or_default();
    let partial = path.with_extension("partial");
    let _ = std::fs::remove_file(&partial);
    let result = (|| -> Result<()> {
        let mut copy = Connection::open(&partial)?;
        Backup::new(conn, &mut copy)?.run_to_completion(256, Duration::from_millis(20), None)?;
        // A single self-contained file, without a write-ahead log beside it.
        copy.query_row("PRAGMA journal_mode = DELETE", [], |_| Ok(()))?;
        check(&copy)
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    std::fs::rename(&partial, &path)?;
    // Rotate only after the new copy is verified and in place.
    for old in list(dir)?.into_iter().filter(|i| i.kind == kind).skip(KEEP) {
        std::fs::remove_file(old.path)?;
    }
    Ok(path)
}

/// Opens a backup read-only and confirms that this version can use it.
fn open_verified(path: &Path) -> Result<Connection> {
    if !path.is_file() {
        return Err(Error::NotFound("The backup file does not exist.".into()));
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    check(&conn)?;
    let version = schema::user_version(&conn)?;
    if version == 0 || version > schema::VERSION {
        return Err(Error::invalid("This file is not a backup that this version of TaskDesk can restore."));
    }
    conn.prepare("SELECT uid, title, completed_at FROM tasks LIMIT 1")
        .map_err(|_| Error::invalid("This file is not a TaskDesk backup."))?;
    Ok(conn)
}

impl Store {
    pub fn backup(&self, kind: Kind) -> Result<PathBuf> {
        write(&self.conn, &self.dir, kind, self.now())
    }

    /// Called after changes: at most one automatic backup a day, and none without changes.
    pub fn auto_backup(&self) -> Result<Option<PathBuf>> {
        let changes = self.meta_i64("changes")?.unwrap_or(0);
        let last = self.meta_i64("backup_at")?.unwrap_or(0);
        if changes == self.meta_i64("backup_changes")?.unwrap_or(0) || (0..time::DAY).contains(&(self.now() - last)) {
            return Ok(None);
        }
        let path = self.backup(Kind::Auto)?;
        self.set_meta("backup_at", &self.now().to_string())?;
        self.set_meta("backup_changes", &changes.to_string())?;
        Ok(Some(path))
    }

    /// Replaces all data with a verified backup, after saving the current state.
    pub fn restore_backup(&mut self, path: &Path) -> Result<()> {
        let source = open_verified(path)?;
        self.backup(Kind::Safety)?;
        Backup::new(&source, &mut self.conn)?.run_to_completion(256, Duration::from_millis(20), None)?;
        configure(&self.conn)?;
        let now = self.now();
        schema::migrate(&mut self.conn, &self.dir, now)
    }
}

/// Recovers from a database that no longer opens: the damaged files are kept aside and the
/// newest healthy backup takes their place. Returns the backup used.
pub fn recover(dir: &Path) -> Result<Info> {
    let healthy = list(dir)?.into_iter().find(|i| open_verified(&i.path).is_ok());
    let Some(info) = healthy else {
        return Err(Error::NotFound("There is no healthy backup to restore.".into()));
    };
    let stamp = time::now_ms();
    for suffix in ["", "-wal", "-shm"] {
        let from = dir.join(format!("{DB_FILE}{suffix}"));
        if from.exists() {
            std::fs::rename(&from, dir.join(format!("damaged-{stamp}.db{suffix}")))?;
        }
    }
    std::fs::copy(&info.path, dir.join(DB_FILE))?;
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::NewTask;
    use crate::store::{Scope, USER, testing::Fixture};

    fn add(s: &mut Store, title: &str) -> i64 {
        s.add(NewTask { title: title.into(), ..Default::default() }).unwrap().id
    }

    #[test]
    fn daily_and_only_after_changes() {
        let mut f = Fixture::new();
        assert!(f.store.auto_backup().unwrap().is_none(), "nothing changed yet");
        add(&mut f.store, "a");
        assert!(f.store.auto_backup().unwrap().is_some());
        add(&mut f.store, "b");
        assert!(f.store.auto_backup().unwrap().is_none(), "one a day");
        f.advance(time::DAY);
        assert!(f.store.auto_backup().unwrap().is_some());
        f.advance(time::DAY);
        assert!(f.store.auto_backup().unwrap().is_none(), "no changes since");
    }

    #[test]
    fn keeps_the_latest_seven() {
        let mut f = Fixture::new();
        for i in 0..10 {
            add(&mut f.store, &i.to_string());
            f.store.auto_backup().unwrap().unwrap();
            f.advance(time::DAY);
        }
        let all = list(&f.dir).unwrap();
        assert_eq!(all.len(), 7);
        assert_eq!(all[0].at, f.store.now() - time::DAY);
    }

    #[test]
    fn restore_brings_back_old_data_and_keeps_a_way_back() {
        let mut f = Fixture::new();
        add(&mut f.store, "keep");
        let copy = f.store.backup(Kind::Manual).unwrap();
        add(&mut f.store, "later");
        f.store.restore_backup(&copy).unwrap();
        let titles: Vec<_> = f.store.list(Scope::Active).unwrap().into_iter().map(|t| t.title).collect();
        assert_eq!(titles, ["keep"]);
        let safety = list(&f.dir).unwrap().into_iter().find(|i| i.kind == Kind::Safety).unwrap();
        f.store.restore_backup(&safety.path).unwrap();
        assert_eq!(f.store.list(Scope::Active).unwrap().len(), 2);
    }

    #[test]
    fn damaged_backup_is_refused() {
        let mut f = Fixture::new();
        add(&mut f.store, "a");
        let copy = f.store.backup(Kind::Manual).unwrap();
        std::fs::write(&copy, b"not a database at all, just some text").unwrap();
        assert!(f.store.restore_backup(&copy).is_err());
        assert_eq!(f.store.list(Scope::Active).unwrap().len(), 1);
    }

    #[test]
    fn recovers_a_damaged_database() {
        let mut f = Fixture::new();
        add(&mut f.store, "a");
        f.store.backup(Kind::Manual).unwrap();
        f.store.conn = Connection::open_in_memory().unwrap();
        for s in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(f.dir.join(format!("{DB_FILE}{s}")));
        }
        std::fs::write(f.dir.join(DB_FILE), vec![7u8; 9000]).unwrap();
        assert!(Store::open(&f.dir, USER).is_err());
        recover(&f.dir).unwrap();
        assert_eq!(Store::open(&f.dir, USER).unwrap().list(Scope::Active).unwrap().len(), 1);
        let kept = std::fs::read_dir(&f.dir).unwrap().flatten();
        assert!(kept.into_iter().any(|e| e.file_name().to_string_lossy().starts_with("damaged-")));
    }
}
