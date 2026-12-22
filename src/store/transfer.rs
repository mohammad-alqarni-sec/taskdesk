//! JSON export and import. Imports are validated in full and applied in one transaction.

use super::{
    Store,
    backup::Kind,
    tasks::{Entry, Scope, load, log, read_events, save, touch},
};
use crate::core::{
    Error, Event, Result, Status, Task, links,
    task::{clean_title, limit},
    time,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const FORMAT: &str = "taskdesk-export";
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
pub struct Export {
    pub format: String,
    pub version: u32,
    #[serde(with = "time::serde_iso")]
    pub exported_at: i64,
    pub tasks: Vec<ExportTask>,
}

#[derive(Serialize, Deserialize)]
pub struct ExportTask {
    #[serde(flatten)]
    pub task: Task,
    #[serde(default)]
    pub events: Vec<Event>,
}

/// What to do with a task that exists here with different content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnConflict {
    Skip,
    Overwrite,
    /// Overwrite only when the imported copy was changed more recently.
    Newest,
}

impl OnConflict {
    pub fn parse(text: &str) -> Result<OnConflict> {
        match text {
            "skip" => Ok(OnConflict::Skip),
            "overwrite" => Ok(OnConflict::Overwrite),
            "newest" => Ok(OnConflict::Newest),
            _ => Err(Error::invalid("Use skip, overwrite or newest.")),
        }
    }
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Report {
    pub new: usize,
    pub unchanged: usize,
    pub conflicts: usize,
    pub overwritten: usize,
    pub conflict_titles: Vec<String>,
}

/// Identity and concurrency fields do not count as differences.
fn same_content(a: &Task, b: &Task) -> bool {
    let normal = |t: &Task| {
        let mut t = t.clone();
        t.id = 0;
        t.version = 0;
        t.position = 0;
        t.updated_at = 0;
        t.reminded_at = None;
        t.links.iter_mut().for_each(|l| l.id = 0);
        t
    };
    normal(a) == normal(b)
}

pub fn parse(text: &str) -> Result<Export> {
    let text = text.trim_start_matches('\u{feff}');
    let mut export: Export =
        serde_json::from_str(text).map_err(|e| Error::invalid(format!("This is not a TaskDesk export: {e}")))?;
    if export.format != FORMAT {
        return Err(Error::invalid("This is not a TaskDesk export."));
    }
    if export.version != VERSION {
        return Err(Error::invalid(format!("Export version {} is not supported.", export.version)));
    }
    let mut seen = HashSet::new();
    for item in &mut export.tasks {
        let t = &mut item.task;
        t.title = clean_title(&t.title)?;
        limit("notes", &t.notes, 20_000)?;
        limit("project", &t.project, 100)?;
        limit("source", &t.source, 60)?;
        if t.uid.len() != 32 || !t.uid.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
            return Err(Error::invalid(format!("“{}” has an invalid uid.", t.title)));
        }
        if !seen.insert(t.uid.clone()) {
            return Err(Error::invalid(format!("“{}” appears twice in the file.", t.title)));
        }
        if (t.status == Status::Finish) != t.completed_at.is_some() {
            return Err(Error::invalid(format!("“{}” has a status that does not match its completion time.", t.title)));
        }
        for l in &mut t.links {
            l.target = links::validate(l.kind, &l.target)?;
            limit("link label", &l.label, 200)?;
        }
        for e in &item.events {
            limit("history entry", &format!("{}{}", e.action, e.actor), 200)?;
        }
    }
    Ok(export)
}

impl Store {
    pub fn export(&mut self) -> Result<Export> {
        self.archive_due()?;
        let tasks = self
            .read(Scope::All)?
            .into_iter()
            .map(|task| Ok(ExportTask { events: read_events(&self.conn, task.id)?, task }))
            .collect::<Result<_>>()?;
        Ok(Export { format: FORMAT.into(), version: VERSION, exported_at: self.now(), tasks })
    }

    /// With `apply` false, only reports what would happen.
    pub fn import(&mut self, export: &Export, on_conflict: OnConflict, apply: bool) -> Result<Report> {
        if apply {
            self.backup(Kind::Safety)?;
        }
        let (now, actor) = (self.now(), self.actor.clone());
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut report = Report::default();
        for item in &export.tasks {
            let local: Option<i64> =
                tx.query_row("SELECT id FROM tasks WHERE uid = ?1", [&item.task.uid], |r| r.get(0)).optional()?;
            let mut task = item.task.clone();
            task.links.iter_mut().for_each(|l| l.id = 0);
            let Some(id) = local else {
                report.new += 1;
                if !apply {
                    continue;
                }
                let taken: bool =
                    tx.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE id = ?1)", [task.id], |r| r.get(0))?;
                let id = (!taken && task.id > 0).then_some(task.id);
                tx.execute(
                    "INSERT INTO tasks(id, uid, title, status, completed_at, created_at, updated_at)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                    params![id, task.uid, task.title, task.status.as_str(), task.completed_at, task.created_at],
                )?;
                task.id = tx.last_insert_rowid();
                task.version = task.version.max(1);
                save(&tx, &task)?;
                for e in &item.events {
                    log(
                        &tx,
                        task.id,
                        &Entry {
                            action: &e.action,
                            from: e.from_status,
                            to: e.to_status,
                            actor: &e.actor,
                            at: e.timestamp,
                            before: None,
                            version_after: None,
                        },
                    )?;
                }
                continue;
            };
            let current = load(&tx, id)?;
            if same_content(&current, &task) {
                report.unchanged += 1;
                continue;
            }
            report.conflicts += 1;
            if report.conflict_titles.len() < 20 {
                report.conflict_titles.push(current.title.clone());
            }
            let replace = match on_conflict {
                OnConflict::Skip => false,
                OnConflict::Overwrite => true,
                OnConflict::Newest => task.updated_at > current.updated_at,
            };
            if !replace {
                continue;
            }
            report.overwritten += 1;
            if apply {
                task.id = id;
                task.version = current.version + 1;
                task.updated_at = now;
                save(&tx, &task)?;
                log(
                    &tx,
                    id,
                    &Entry {
                        action: "import",
                        from: Some(current.status),
                        to: Some(task.status),
                        actor: &actor,
                        at: now,
                        before: Some(&current),
                        version_after: Some(task.version),
                    },
                )?;
            }
        }
        if apply {
            touch(&tx)?;
            tx.commit()?;
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{LinkKind, NewTask, Patch};
    use crate::store::testing::Fixture;

    fn sample() -> Fixture {
        let mut f = Fixture::new();
        let a = f.store.add(NewTask { title: "شراء البقالة".into(), notes: "x".into(), ..Default::default() }).unwrap();
        f.store.add_link(a.id, LinkKind::Url, "", "https://example.com", None).unwrap();
        f.store.finish(a.id, None).unwrap();
        f.store.add(NewTask { title: "b".into(), ..Default::default() }).unwrap();
        f
    }

    #[test]
    fn round_trip_into_an_empty_store() {
        let mut from = sample();
        let text = serde_json::to_string(&from.store.export().unwrap()).unwrap();
        let mut to = Fixture::new();
        let report = to.store.import(&parse(&text).unwrap(), OnConflict::Skip, true).unwrap();
        assert_eq!((report.new, report.conflicts), (2, 0));
        for (a, b) in from.store.list(Scope::All).unwrap().iter().zip(to.store.list(Scope::All).unwrap()) {
            assert!(same_content(a, &b));
            assert_eq!(a.id, b.id);
        }
        assert_eq!(to.store.history(1).unwrap().len(), from.store.history(1).unwrap().len());
        let again = to.store.import(&parse(&text).unwrap(), OnConflict::Overwrite, true).unwrap();
        assert_eq!((again.new, again.unchanged, again.conflicts), (0, 2, 0));
    }

    #[test]
    fn preview_changes_nothing_and_conflicts_follow_the_choice() {
        let mut f = sample();
        let export = f.store.export().unwrap();
        f.advance(1000);
        f.store.edit(2, &Patch { title: Some("local".into()), ..Default::default() }, None).unwrap();
        let preview = f.store.import(&export, OnConflict::Overwrite, false).unwrap();
        assert_eq!((preview.unchanged, preview.conflicts, preview.overwritten), (1, 1, 1));
        assert_eq!(f.store.get(2).unwrap().title, "local");
        f.store.import(&export, OnConflict::Skip, true).unwrap();
        assert_eq!(f.store.get(2).unwrap().title, "local");
        f.store.import(&export, OnConflict::Newest, true).unwrap();
        assert_eq!(f.store.get(2).unwrap().title, "local", "the local copy is newer");
        f.store.import(&export, OnConflict::Overwrite, true).unwrap();
        assert_eq!(f.store.get(2).unwrap().title, "b");
    }

    #[test]
    fn damaged_files_are_refused() {
        let mut f = sample();
        let good = serde_json::to_string(&f.store.export().unwrap()).unwrap();
        for bad in [
            &good[..good.len() / 2],
            "",
            "[]",
            "{\"format\":\"other\",\"version\":1,\"exported_at\":\"2026-01-01\",\"tasks\":[]}",
            &good.replace("\"version\":1,\"exported_at\"", "\"version\":9,\"exported_at\""),
            &good.replace("https://example.com", "javascript:alert(1)"),
            &good.replacen("\"finish\"", "\"todo\"", 1),
        ] {
            assert!(parse(bad).is_err());
        }
        assert_eq!(f.store.list(Scope::Active).unwrap().len(), 2);
    }
}
