//! Task operations. Each one is a single IMMEDIATE transaction that updates the task, its
//! order and its history together, or changes nothing.

use super::{Store, USER};
use crate::core::{
    Error, Event, Link, LinkKind, NewTask, Patch, Priority, Result, Status, Task, bidi, links,
    task::{clean_title, limit},
    time::{ARCHIVE_AFTER, DAY},
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::Serialize;
use std::collections::HashMap;

const COLUMNS: &str = "id, uid, title, notes, project, status, position, priority, pinned, due_at, reminder_at, \
     reminded_at, created_at, started_at, completed_at, archived_at, deleted_at, updated_at, source, version";
const ACTIVE: &str = "archived_at IS NULL AND deleted_at IS NULL";

/// Which tasks to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Active,
    Archived,
    Trash,
    /// Active and archived, not deleted.
    Kept,
    /// Everything, for export.
    All,
}

/// Version the caller last saw; `None` accepts whatever is current.
pub type Expect = Option<i64>;

pub struct Undone {
    pub action: String,
    pub task: Task,
}

#[derive(Serialize)]
pub struct Summary {
    pub from: String,
    pub to: String,
    pub created: i64,
    pub completed: i64,
    pub reopened: i64,
    pub archived: i64,
    pub todo: usize,
    pub in_progress: usize,
    pub finish: usize,
    pub overdue: usize,
    /// Number of tasks completed in the period, by project ("" = none).
    pub completed_by_project: Vec<(String, usize)>,
    pub completed_tasks: Vec<Task>,
    pub in_progress_tasks: Vec<Task>,
}

fn text_enum<T>(row: &Row, i: usize, parse: impl Fn(&str) -> Result<T>) -> rusqlite::Result<T> {
    let text: String = row.get(i)?;
    parse(&text).map_err(|e| rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e)))
}

fn read_task(row: &Row) -> rusqlite::Result<Task> {
    Ok(Task {
        id: row.get(0)?,
        uid: row.get(1)?,
        title: row.get(2)?,
        notes: row.get(3)?,
        project: row.get(4)?,
        status: text_enum(row, 5, Status::parse)?,
        position: row.get(6)?,
        priority: text_enum(row, 7, Priority::parse)?,
        pinned: row.get(8)?,
        due_at: row.get(9)?,
        reminder_at: row.get(10)?,
        reminded_at: row.get(11)?,
        created_at: row.get(12)?,
        started_at: row.get(13)?,
        completed_at: row.get(14)?,
        archived_at: row.get(15)?,
        deleted_at: row.get(16)?,
        updated_at: row.get(17)?,
        source: row.get(18)?,
        version: row.get(19)?,
        links: Vec::new(),
    })
}

fn read_link(row: &Row) -> rusqlite::Result<Link> {
    Ok(Link { id: row.get(0)?, kind: text_enum(row, 1, LinkKind::parse)?, label: row.get(2)?, target: row.get(3)? })
}

pub(super) fn load(conn: &Connection, id: i64) -> Result<Task> {
    let mut task = conn
        .prepare_cached(&format!("SELECT {COLUMNS} FROM tasks WHERE id = ?1"))?
        .query_row([id], read_task)
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("There is no task {id}.")))?;
    task.links = conn
        .prepare_cached("SELECT id, kind, label, target FROM links WHERE task_id = ?1 ORDER BY id")?
        .query_map([id], read_link)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(task)
}

/// Writes every column of an existing task, and its links.
pub(super) fn save(conn: &Connection, t: &Task) -> Result<()> {
    conn.prepare_cached(
        "UPDATE tasks SET title=?2, notes=?3, project=?4, status=?5, position=?6, priority=?7, pinned=?8, due_at=?9,
         reminder_at=?10, reminded_at=?11, created_at=?12, started_at=?13, completed_at=?14, archived_at=?15,
         deleted_at=?16, updated_at=?17, source=?18, version=?19 WHERE id=?1",
    )?
    .execute(params![
        t.id,
        t.title,
        t.notes,
        t.project,
        t.status.as_str(),
        t.position,
        t.priority.as_str(),
        t.pinned,
        t.due_at,
        t.reminder_at,
        t.reminded_at,
        t.created_at,
        t.started_at,
        t.completed_at,
        t.archived_at,
        t.deleted_at,
        t.updated_at,
        t.source,
        t.version
    ])?;
    let keep: Vec<i64> = t.links.iter().map(|l| l.id).filter(|id| *id != 0).collect();
    let existing: Vec<i64> = conn
        .prepare_cached("SELECT id FROM links WHERE task_id = ?1")?
        .query_map([t.id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in existing.iter().filter(|id| !keep.contains(id)) {
        conn.execute("DELETE FROM links WHERE id = ?1", [id])?;
    }
    for l in &t.links {
        if existing.contains(&l.id) {
            conn.execute(
                "UPDATE links SET kind=?2, label=?3, target=?4 WHERE id=?1",
                params![l.id, l.kind.as_str(), l.label, l.target],
            )?;
        } else {
            // Undo restores a removed link under its old id; new links get the next one.
            conn.execute(
                "INSERT INTO links(id, task_id, kind, label, target) VALUES(NULLIF(?1, 0), ?2, ?3, ?4, ?5)",
                params![l.id, t.id, l.kind.as_str(), l.label, l.target],
            )?;
        }
    }
    Ok(())
}

pub(super) struct Entry<'a> {
    pub action: &'a str,
    pub from: Option<Status>,
    pub to: Option<Status>,
    pub actor: &'a str,
    pub at: i64,
    pub before: Option<&'a Task>,
    pub version_after: Option<i64>,
}

pub(super) fn log(conn: &Connection, task_id: i64, e: &Entry) -> Result<()> {
    let before = e.before.map(|t| serde_json::to_string(t).unwrap_or_default());
    conn.prepare_cached(
        "INSERT INTO events(task_id, action, from_status, to_status, actor, timestamp, before, version_after)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?
    .execute(params![
        task_id,
        e.action,
        e.from.map(Status::as_str),
        e.to.map(Status::as_str),
        e.actor,
        e.at,
        before,
        e.version_after
    ])?;
    Ok(())
}

/// Counts changes so the daily backup can be skipped when nothing happened.
pub(super) fn touch(conn: &Connection) -> Result<()> {
    conn.execute(
        "INSERT INTO meta(key, value) VALUES('changes', '1')
         ON CONFLICT(key) DO UPDATE SET value = CAST(value AS INTEGER) + 1",
        [],
    )?;
    Ok(())
}

fn board_ids(conn: &Connection, status: Status) -> Result<Vec<i64>> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT id FROM tasks WHERE status = ?1 AND {ACTIVE} ORDER BY pinned DESC, position, id"
        ))?
        .query_map([status.as_str()], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Puts a saved task at `index` of its column and renumbers the column.
fn place(conn: &Connection, id: i64, status: Status, index: usize) -> Result<()> {
    let mut ids = board_ids(conn, status)?;
    ids.retain(|i| *i != id);
    ids.insert(index.min(ids.len()), id);
    let mut update = conn.prepare_cached("UPDATE tasks SET position = ?2 WHERE id = ?1 AND position <> ?2")?;
    for (position, id) in ids.iter().enumerate() {
        update.execute(params![id, position as i64])?;
    }
    Ok(())
}

fn check_version(task: &Task, expected: Expect) -> Result<()> {
    match expected {
        Some(v) if v != task.version => Err(Error::Conflict {
            message: format!("Task {} was changed by someone else. Reload it and try again.", task.id),
            id: task.id,
            version: task.version,
        }),
        _ => Ok(()),
    }
}

fn require_active(task: &Task) -> Result<()> {
    if task.deleted_at.is_some() {
        return Err(Error::invalid(format!("Task {} is in the trash. Restore it first.", task.id)));
    }
    if task.archived_at.is_some() {
        return Err(Error::invalid(format!("Task {} is archived. Restore it first.", task.id)));
    }
    Ok(())
}

/// Where a changed task goes in its column.
enum Slot {
    Keep,
    At(usize),
    End,
}

impl Store {
    fn write(&mut self) -> Result<Transaction<'_>> {
        Ok(self.conn.transaction_with_behavior(TransactionBehavior::Immediate)?)
    }

    /// Load, check, change, save, order and log one task in one transaction.
    fn change(
        &mut self,
        id: i64,
        action: &str,
        expected: Expect,
        f: impl FnOnce(&Transaction, &mut Task, i64) -> Result<Slot>,
    ) -> Result<Task> {
        let (now, actor) = (self.now(), self.actor.clone());
        let tx = self.write()?;
        let before = load(&tx, id)?;
        check_version(&before, expected)?;
        let mut task = before.clone();
        let slot = f(&tx, &mut task, now)?;
        task.version += 1;
        task.updated_at = now;
        save(&tx, &task)?;
        match slot {
            Slot::Keep => {}
            Slot::At(i) => place(&tx, id, task.status, i)?,
            Slot::End => place(&tx, id, task.status, usize::MAX)?,
        }
        log(
            &tx,
            id,
            &Entry {
                action,
                from: Some(before.status),
                to: Some(task.status),
                actor: &actor,
                at: now,
                before: Some(&before),
                version_after: Some(task.version),
            },
        )?;
        touch(&tx)?;
        let task = load(&tx, id)?;
        tx.commit()?;
        Ok(task)
    }

    pub fn get(&self, id: i64) -> Result<Task> {
        load(&self.conn, id)
    }

    /// Tasks in display order: column, pinned first, then position. Archived and trashed
    /// lists are newest first. Overdue completions are archived before reading.
    pub fn list(&mut self, scope: Scope) -> Result<Vec<Task>> {
        self.archive_due()?;
        self.read(scope)
    }

    pub(super) fn read(&self, scope: Scope) -> Result<Vec<Task>> {
        let (filter, order) = match scope {
            Scope::Active => (
                ACTIVE,
                "CASE status WHEN 'todo' THEN 0 WHEN 'in-progress' THEN 1 ELSE 2 END, pinned DESC, position, id",
            ),
            Scope::Archived => ("archived_at IS NOT NULL AND deleted_at IS NULL", "archived_at DESC, id DESC"),
            Scope::Trash => ("deleted_at IS NOT NULL", "deleted_at DESC, id DESC"),
            Scope::Kept => ("deleted_at IS NULL", "archived_at IS NOT NULL, archived_at DESC, position, id"),
            Scope::All => ("1", "id"),
        };
        let mut tasks: Vec<Task> = self
            .conn
            .prepare_cached(&format!("SELECT {COLUMNS} FROM tasks WHERE {filter} ORDER BY {order}"))?
            .query_map([], read_task)?
            .collect::<rusqlite::Result<_>>()?;
        let mut by_task: HashMap<i64, Vec<Link>> = HashMap::new();
        let mut stmt = self.conn.prepare_cached("SELECT id, kind, label, target, task_id FROM links ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(4)?, read_link(r)?)))?;
        for row in rows {
            let (task_id, link) = row?;
            by_task.entry(task_id).or_default().push(link);
        }
        for t in &mut tasks {
            t.links = by_task.remove(&t.id).unwrap_or_default();
        }
        Ok(tasks)
    }

    /// Every word must appear in the title, notes, project or links.
    pub fn search(&mut self, scope: Scope, query: &str) -> Result<Vec<Task>> {
        let words: Vec<String> = bidi::search_key(query).split_whitespace().map(str::to_owned).collect();
        let mut tasks = self.list(scope)?;
        tasks.retain(|t| {
            let mut hay = bidi::search_key(&format!("{}\n{}\n{}", t.title, t.notes, t.project));
            for l in &t.links {
                hay.push('\n');
                hay.push_str(&bidi::search_key(&format!("{} {}", l.label, l.target)));
            }
            words.iter().all(|w| hay.contains(w.as_str()))
        });
        Ok(tasks)
    }

    pub fn add(&mut self, new: NewTask) -> Result<Task> {
        let title = clean_title(&new.title)?;
        limit("notes", &new.notes, 20_000)?;
        limit("project", &new.project, 100)?;
        let (now, actor) = (self.now(), self.actor.clone());
        let status = new.status.unwrap_or(Status::Todo);
        let started = (status == Status::InProgress).then_some(now);
        let completed = (status == Status::Finish).then_some(now);
        let tx = self.write()?;
        tx.execute(
            "INSERT INTO tasks(uid, title, notes, project, status, priority, pinned, due_at, reminder_at, created_at,
             started_at, completed_at, updated_at, source) VALUES(lower(hex(randomblob(16))), ?1, ?2, ?3, ?4, ?5, ?6,
             ?7, ?8, ?9, ?10, ?11, ?9, ?12)",
            params![
                title,
                new.notes.trim(),
                new.project.trim(),
                status.as_str(),
                new.priority.as_str(),
                new.pinned,
                new.due_at,
                new.reminder_at,
                now,
                started,
                completed,
                actor
            ],
        )?;
        let id = tx.last_insert_rowid();
        place(&tx, id, status, usize::MAX)?;
        log(
            &tx,
            id,
            &Entry {
                action: "create",
                from: None,
                to: Some(status),
                actor: &actor,
                at: now,
                before: None,
                version_after: Some(1),
            },
        )?;
        touch(&tx)?;
        let task = load(&tx, id)?;
        tx.commit()?;
        Ok(task)
    }

    /// An active task with the same title, so an assistant's retry does not duplicate it.
    pub fn find_duplicate(&self, title: &str) -> Result<Option<Task>> {
        let title = clean_title(title)?;
        Ok(self.read(Scope::Active)?.into_iter().find(|t| t.status != Status::Finish && t.title == title))
    }

    pub fn edit(&mut self, id: i64, patch: &Patch, expected: Expect) -> Result<Task> {
        if patch.is_empty() {
            return Err(Error::invalid("Nothing to change."));
        }
        let title = patch.title.as_deref().map(clean_title).transpose()?;
        if let Some(n) = &patch.notes {
            limit("notes", n, 20_000)?;
        }
        if let Some(p) = &patch.project {
            limit("project", p, 100)?;
        }
        self.change(id, "edit", expected, |tx, t, _| {
            if t.deleted_at.is_some() {
                require_active(t)?;
            }
            if let Some(title) = title {
                t.title = title;
            }
            if let Some(n) = &patch.notes {
                t.notes = n.trim().to_owned();
            }
            if let Some(p) = &patch.project {
                t.project = p.trim().to_owned();
            }
            if let Some(p) = patch.priority {
                t.priority = p;
            }
            if let Some(due) = patch.due_at {
                t.due_at = due;
            }
            if let Some(r) = patch.reminder_at {
                t.set_reminder(r);
            }
            match patch.pinned {
                Some(pinned) if pinned != t.pinned => {
                    t.pinned = pinned;
                    if !t.is_active() {
                        return Ok(Slot::Keep);
                    }
                    let others = tx.query_row(
                        &format!("SELECT count(*) FROM tasks WHERE status = ?1 AND pinned AND id <> ?2 AND {ACTIVE}"),
                        params![t.status.as_str(), t.id],
                        |r| r.get::<_, i64>(0),
                    )?;
                    Ok(Slot::At(if pinned { 0 } else { others as usize }))
                }
                _ => Ok(Slot::Keep),
            }
        })
    }

    /// Moves a task to a column, or within it. `index` counts the column's other tasks.
    pub fn move_to(&mut self, id: i64, to: Status, index: Option<usize>, expected: Expect) -> Result<Task> {
        let current = self.get(id)?;
        let action = match (current.status, to) {
            (a, b) if a == b => "reorder",
            (_, Status::Finish) => "finish",
            (Status::Finish, _) => "reopen",
            _ => "move",
        };
        // Pin the action to the version it was derived from.
        let expected = expected.or(Some(current.version));
        self.change(id, action, expected, |_, t, now| {
            require_active(t)?;
            t.set_status(to, now);
            Ok(index.map_or(Slot::End, Slot::At))
        })
    }

    /// Completes a task (newest first in Finish).
    pub fn finish(&mut self, id: i64, expected: Expect) -> Result<Task> {
        if self.get(id)?.status == Status::Finish {
            return self.get(id).and_then(|t| check_version(&t, expected).map(|()| t));
        }
        self.move_to(id, Status::Finish, Some(0), expected)
    }

    /// Returns a completed task to the column it was finished from.
    pub fn reopen(&mut self, id: i64, expected: Expect) -> Result<Task> {
        let from: Option<String> = self
            .conn
            .query_row(
                "SELECT from_status FROM events WHERE task_id = ?1 AND action = 'finish' ORDER BY id DESC LIMIT 1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let to = from.and_then(|s| Status::parse(&s).ok()).filter(|s| *s != Status::Finish).unwrap_or(Status::Todo);
        self.move_to(id, to, Some(0), expected)
    }

    pub fn archive(&mut self, id: i64, expected: Expect) -> Result<Task> {
        self.change(id, "archive", expected, |_, t, now| {
            require_active(t)?;
            t.archived_at = Some(now);
            Ok(Slot::Keep)
        })
    }

    /// Brings a task back from the archive or the trash. Archived tasks return to To Do or
    /// In Progress, because an old completion would be archived again at once.
    pub fn restore(&mut self, id: i64, to: Option<Status>, expected: Expect) -> Result<Task> {
        if to == Some(Status::Finish) {
            return Err(Error::invalid("Restore a task to To Do or In Progress."));
        }
        self.change(id, "restore", expected, |_, t, now| {
            if t.is_active() {
                return Err(Error::invalid(format!("Task {} is not archived or deleted.", t.id)));
            }
            // Deleting an archived task and restoring it puts it back in the archive.
            if t.deleted_at.take().is_some() && t.archived_at.is_some() && to.is_none() {
                return Ok(Slot::Keep);
            }
            let was_archived = t.archived_at.take().is_some();
            let fresh = t.completed_at.is_some_and(|c| c + ARCHIVE_AFTER > now);
            let to = to.unwrap_or(match t.status {
                Status::Finish if was_archived || !fresh => Status::Todo,
                s => s,
            });
            t.set_status(to, now);
            Ok(Slot::End)
        })
    }

    /// Moves a task to the trash. It stays there until the user empties it.
    pub fn delete(&mut self, id: i64, expected: Expect) -> Result<Task> {
        self.change(id, "delete", expected, |_, t, now| {
            if t.deleted_at.is_some() {
                return Err(Error::invalid(format!("Task {} is already in the trash.", t.id)));
            }
            t.deleted_at = Some(now);
            Ok(Slot::Keep)
        })
    }

    /// Permanently removes trashed tasks. Only the UI calls this, after a confirmation.
    pub fn purge(&mut self, ids: &[i64]) -> Result<usize> {
        if self.actor != USER {
            return Err(Error::NeedsConfirmation("Only the TaskDesk window can delete tasks permanently.".into()));
        }
        let tx = self.write()?;
        let mut removed = 0;
        for id in ids {
            removed += tx.execute("DELETE FROM tasks WHERE id = ?1 AND deleted_at IS NOT NULL", [id])?;
        }
        touch(&tx)?;
        tx.commit()?;
        Ok(removed)
    }

    pub fn add_link(&mut self, id: i64, kind: LinkKind, label: &str, target: &str, expected: Expect) -> Result<Task> {
        let target = links::validate(kind, target)?;
        let label = if label.trim().is_empty() { links::default_label(kind, &target) } else { label.trim().to_owned() };
        limit("link label", &label, 200)?;
        self.change(id, "link", expected, |_, t, _| {
            if t.links.iter().any(|l| l.target == target) {
                return Err(Error::Conflict {
                    message: format!("Task {} already has this link.", t.id),
                    id: t.id,
                    version: t.version,
                });
            }
            if t.links.len() >= 20 {
                return Err(Error::invalid("A task can have at most 20 links."));
            }
            t.links.push(Link { id: 0, kind, label, target });
            Ok(Slot::Keep)
        })
    }

    /// Points a link at a new location after its file moved.
    pub fn relink(&mut self, id: i64, link_id: i64, target: &str) -> Result<Task> {
        self.change(id, "link", None, |_, t, _| {
            let link = t.links.iter_mut().find(|l| l.id == link_id);
            let link = link.ok_or_else(|| Error::NotFound(format!("There is no link {link_id}.")))?;
            let target = links::validate(link.kind, target)?;
            if link.label == links::default_label(link.kind, &link.target) {
                link.label = links::default_label(link.kind, &target);
            }
            link.target = target;
            Ok(Slot::Keep)
        })
    }

    pub fn remove_link(&mut self, id: i64, link_id: i64, expected: Expect) -> Result<Task> {
        self.change(id, "unlink", expected, |_, t, _| {
            let n = t.links.len();
            t.links.retain(|l| l.id != link_id);
            if t.links.len() == n {
                return Err(Error::NotFound(format!("Task {} has no link {link_id}.", t.id)));
            }
            Ok(Slot::Keep)
        })
    }

    /// Reverts this actor's latest change that is still intact. A task that was changed again
    /// by someone else is left alone.
    pub fn undo(&mut self) -> Result<Undone> {
        let (now, actor) = (self.now(), self.actor.clone());
        let tx = self.write()?;
        let found = tx
            .query_row(
                "SELECT e.id, e.task_id, e.action, e.before, e.version_after FROM events e JOIN tasks t ON t.id = e.task_id
                 WHERE e.actor = ?1 AND NOT e.undone AND e.version_after = t.version AND e.timestamp > ?2
                 ORDER BY e.id DESC LIMIT 1",
                params![actor, now - DAY],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((event, id, action, before, version)) = found else {
            return Err(Error::NotFound("There is nothing to undo.".into()));
        };
        let current = load(&tx, id)?;
        let mut task = match &before {
            Some(json) => serde_json::from_str::<Task>(json)
                .map_err(|e| Error::invalid(format!("The undo record is unreadable: {e}")))?,
            // Undoing a creation moves the task to the trash, so nothing is lost.
            None => Task { deleted_at: Some(now), ..current.clone() },
        };
        let (index, restored_version) = (task.position.max(0) as usize, task.version);
        task.version = version + 1;
        task.updated_at = now;
        save(&tx, &task)?;
        if task.is_active() {
            place(&tx, id, task.status, index)?;
        }
        tx.execute("UPDATE events SET undone = 1 WHERE id = ?1", [event])?;
        // The task again has the content of `restored_version`, so the change that produced it
        // can be undone next.
        tx.execute(
            "UPDATE events SET version_after = ?3 WHERE task_id = ?1 AND version_after = ?2 AND NOT undone",
            params![id, restored_version, task.version],
        )?;
        log(
            &tx,
            id,
            &Entry {
                action: "undo",
                from: Some(current.status),
                to: Some(task.status),
                actor: &actor,
                at: now,
                before: None,
                version_after: None,
            },
        )?;
        touch(&tx)?;
        let task = load(&tx, id)?;
        tx.commit()?;
        Ok(Undone { action, task })
    }

    /// Archives tasks completed at least 168 hours ago. Returns how many moved.
    pub fn archive_due(&mut self) -> Result<usize> {
        let now = self.now();
        let sql = format!("SELECT id FROM tasks WHERE status = 'finish' AND {ACTIVE} AND completed_at <= ?1");
        let due = |c: &Connection| -> Result<Vec<i64>> {
            Ok(c.prepare_cached(&sql)?
                .query_map([now - ARCHIVE_AFTER], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        };
        // Take the write lock only when there is something to do.
        if due(&self.conn)?.is_empty() {
            return Ok(0);
        }
        let tx = self.write()?;
        let ids = due(&tx)?;
        for id in &ids {
            let mut t = load(&tx, *id)?;
            t.archived_at = Some(now);
            t.updated_at = now;
            t.version += 1;
            save(&tx, &t)?;
            log(
                &tx,
                *id,
                &Entry {
                    action: "archive",
                    from: Some(t.status),
                    to: Some(t.status),
                    actor: "system",
                    at: now,
                    before: None,
                    version_after: None,
                },
            )?;
        }
        touch(&tx)?;
        tx.commit()?;
        Ok(ids.len())
    }

    /// When the next completed task becomes due for the archive.
    pub fn next_archive_at(&self) -> Result<Option<i64>> {
        let first: Option<i64> = self.conn.query_row(
            &format!("SELECT min(completed_at) FROM tasks WHERE status = 'finish' AND {ACTIVE}"),
            [],
            |r| r.get(0),
        )?;
        Ok(first.map(|t| t + ARCHIVE_AFTER))
    }

    const PENDING_REMINDER: &str = "reminder_at IS NOT NULL AND reminded_at IS NULL AND status <> 'finish' AND archived_at IS NULL AND deleted_at IS NULL";

    pub fn next_reminder_at(&self) -> Result<Option<i64>> {
        Ok(self.conn.query_row(
            &format!("SELECT min(reminder_at) FROM tasks WHERE {}", Self::PENDING_REMINDER),
            [],
            |r| r.get(0),
        )?)
    }

    /// Claims the reminders that are due, so each is shown once even with several processes.
    pub fn take_due_reminders(&mut self) -> Result<Vec<Task>> {
        let now = self.now();
        let tx = self.write()?;
        let ids: Vec<i64> = tx
            .prepare_cached(&format!(
                "SELECT id FROM tasks WHERE {} AND reminder_at <= ?1 ORDER BY reminder_at",
                Self::PENDING_REMINDER
            ))?
            .query_map([now], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut tasks = Vec::new();
        for id in ids {
            // Not a content change: the version stays, so open editors do not conflict.
            tx.execute("UPDATE tasks SET reminded_at = ?2 WHERE id = ?1", params![id, now])?;
            tasks.push(load(&tx, id)?);
        }
        tx.commit()?;
        Ok(tasks)
    }

    pub fn history(&self, id: i64) -> Result<Vec<Event>> {
        load(&self.conn, id)?;
        read_events(&self.conn, id)
    }

    /// Activity over the last `days` days.
    pub fn summary(&mut self, days: i64) -> Result<Summary> {
        self.archive_due()?;
        let to = self.now();
        let from = to - days * DAY;
        let count = |sql: &str| -> Result<i64> { Ok(self.conn.query_row(sql, params![from, to], |r| r.get(0))?) };
        let created = count("SELECT count(*) FROM tasks WHERE created_at BETWEEN ?1 AND ?2 AND deleted_at IS NULL")?;
        let reopened = count(
            "SELECT count(DISTINCT e.task_id) FROM events e JOIN tasks t ON t.id = e.task_id
             WHERE e.action = 'reopen' AND NOT e.undone AND e.timestamp BETWEEN ?1 AND ?2 AND t.deleted_at IS NULL",
        )?;
        let archived = count("SELECT count(*) FROM tasks WHERE archived_at BETWEEN ?1 AND ?2 AND deleted_at IS NULL")?;
        let kept = self.read(Scope::Kept)?;
        let mut done: Vec<Task> =
            kept.iter().filter(|t| t.completed_at.is_some_and(|c| (from..=to).contains(&c))).cloned().collect();
        done.sort_by_key(|t| std::cmp::Reverse(t.completed_at));
        let mut by_project: Vec<(String, usize)> = Vec::new();
        for t in &done {
            match by_project.iter_mut().find(|(p, _)| *p == t.project) {
                Some((_, n)) => *n += 1,
                None => by_project.push((t.project.clone(), 1)),
            }
        }
        by_project.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let active: Vec<&Task> = kept.iter().filter(|t| t.is_active()).collect();
        let n = |s: Status| active.iter().filter(|t| t.status == s).count();
        Ok(Summary {
            from: crate::core::time::iso(from),
            to: crate::core::time::iso(to),
            created,
            completed: done.len() as i64,
            reopened,
            archived,
            todo: n(Status::Todo),
            in_progress: n(Status::InProgress),
            finish: n(Status::Finish),
            overdue: active.iter().filter(|t| t.status != Status::Finish && t.due_at.is_some_and(|d| d < to)).count(),
            completed_by_project: by_project,
            completed_tasks: done,
            in_progress_tasks: active.iter().filter(|t| t.status == Status::InProgress).map(|t| (*t).clone()).collect(),
        })
    }
}

pub(super) fn read_events(conn: &Connection, id: i64) -> Result<Vec<Event>> {
    let status = |r: &Row, i: usize| -> rusqlite::Result<Option<Status>> {
        Ok(r.get::<_, Option<String>>(i)?.and_then(|s| Status::parse(&s).ok()))
    };
    Ok(conn
        .prepare_cached(
            "SELECT action, from_status, to_status, actor, timestamp FROM events WHERE task_id = ?1 ORDER BY id",
        )?
        .query_map([id], |r| {
            Ok(Event {
                action: r.get(0)?,
                from_status: status(r, 1)?,
                to_status: status(r, 2)?,
                actor: r.get(3)?,
                timestamp: r.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::time::HOUR;
    use crate::store::testing::Fixture;

    fn add(s: &mut Store, title: &str) -> Task {
        s.add(NewTask { title: title.into(), ..Default::default() }).unwrap()
    }

    fn titles(s: &mut Store, status: Status) -> Vec<String> {
        s.list(Scope::Active).unwrap().into_iter().filter(|t| t.status == status).map(|t| t.title).collect()
    }

    fn full(s: &mut Store) -> Task {
        let t = s
            .add(NewTask {
                title: "ترتيب الملفات".into(),
                notes: "ملاحظة".into(),
                project: "Home".into(),
                priority: Priority::High,
                due_at: Some(1_799_000_000_000),
                ..Default::default()
            })
            .unwrap();
        s.add_link(t.id, LinkKind::Folder, "", "C:\\Users\\Public\\Documents", None).unwrap()
    }

    #[test]
    fn all_six_transitions_keep_everything() {
        let mut f = Fixture::new();
        let original = full(&mut f.store);
        use Status::*;
        for (from, to) in [
            (Todo, InProgress),
            (InProgress, Finish),
            (Finish, Todo),
            (Todo, Finish),
            (Finish, InProgress),
            (InProgress, Todo),
        ] {
            f.advance(HOUR);
            assert_eq!(f.store.get(original.id).unwrap().status, from);
            let t = f.store.move_to(original.id, to, None, None).unwrap();
            assert_eq!(t.status, to);
            assert_eq!(
                (&t.uid, &t.title, &t.notes, &t.project, t.priority, t.due_at, t.created_at, &t.links),
                (
                    &original.uid,
                    &original.title,
                    &original.notes,
                    &original.project,
                    original.priority,
                    original.due_at,
                    original.created_at,
                    &original.links
                )
            );
            assert_eq!(t.completed_at.is_some(), to == Finish);
        }
        assert_eq!(f.store.list(Scope::All).unwrap().len(), 1);
        let finishes = f.store.history(original.id).unwrap().iter().filter(|e| e.action == "finish").count();
        assert_eq!(finishes, 2, "earlier completions stay in the history");
    }

    #[test]
    fn started_at_is_the_first_start() {
        let mut f = Fixture::new();
        let id = add(&mut f.store, "a").id;
        let first = f.store.move_to(id, Status::InProgress, None, None).unwrap().started_at;
        f.advance(HOUR);
        f.store.move_to(id, Status::Todo, None, None).unwrap();
        f.advance(HOUR);
        assert_eq!(f.store.move_to(id, Status::InProgress, None, None).unwrap().started_at, first);
    }

    #[test]
    fn archives_at_exactly_168_hours() {
        let mut f = Fixture::new();
        let id = add(&mut f.store, "a").id;
        f.store.finish(id, None).unwrap();
        f.advance(ARCHIVE_AFTER - 1);
        assert_eq!(f.store.list(Scope::Active).unwrap().len(), 1);
        assert_eq!(f.store.next_archive_at().unwrap(), Some(f.store.now() + 1));
        f.advance(1);
        assert_eq!(f.store.list(Scope::Active).unwrap().len(), 0);
        let t = &f.store.list(Scope::Archived).unwrap()[0];
        assert!(t.completed_at.is_some());
        assert_eq!(f.store.history(id).unwrap().last().unwrap().actor, "system");
    }

    #[test]
    fn reopening_cancels_the_old_deadline() {
        let mut f = Fixture::new();
        let id = add(&mut f.store, "a").id;
        f.store.move_to(id, Status::InProgress, None, None).unwrap();
        f.store.finish(id, None).unwrap();
        f.advance(6 * DAY);
        assert_eq!(f.store.reopen(id, None).unwrap().status, Status::InProgress);
        f.advance(2 * DAY);
        assert_eq!(f.store.list(Scope::Active).unwrap().len(), 1);
        f.store.finish(id, None).unwrap();
        f.advance(6 * DAY);
        assert_eq!(f.store.list(Scope::Active).unwrap().len(), 1, "a new seven-day period started");
        f.advance(DAY);
        assert_eq!(f.store.list(Scope::Active).unwrap().len(), 0);
    }

    #[test]
    fn restore_from_archive_is_not_archived_again() {
        let mut f = Fixture::new();
        let id = add(&mut f.store, "a").id;
        f.store.finish(id, None).unwrap();
        f.advance(8 * DAY);
        assert_eq!(f.store.list(Scope::Archived).unwrap().len(), 1);
        assert!(f.store.restore(id, Some(Status::Finish), None).is_err());
        let t = f.store.restore(id, None, None).unwrap();
        assert_eq!((t.status, t.completed_at), (Status::Todo, None));
        assert_eq!(f.store.list(Scope::Active).unwrap().len(), 1);
    }

    #[test]
    fn ordering_and_pinning() {
        let mut f = Fixture::new();
        let s = &mut f.store;
        let ids: Vec<i64> = ["a", "b", "c", "d"].iter().map(|t| add(s, t).id).collect();
        s.move_to(ids[3], Status::Todo, Some(1), None).unwrap();
        assert_eq!(titles(s, Status::Todo), ["a", "d", "b", "c"]);
        s.move_to(ids[0], Status::Todo, Some(99), None).unwrap();
        assert_eq!(titles(s, Status::Todo), ["d", "b", "c", "a"]);
        s.edit(ids[2], &Patch { pinned: Some(true), ..Default::default() }, None).unwrap();
        assert_eq!(titles(s, Status::Todo), ["c", "d", "b", "a"]);
        s.edit(ids[2], &Patch { pinned: Some(false), ..Default::default() }, None).unwrap();
        assert_eq!(titles(s, Status::Todo), ["c", "d", "b", "a"]);
        s.move_to(ids[1], Status::InProgress, Some(0), None).unwrap();
        assert_eq!(titles(s, Status::Todo), ["c", "d", "a"]);
        assert_eq!(titles(s, Status::InProgress), ["b"]);
    }

    #[test]
    fn undo_walks_back_through_changes() {
        let mut f = Fixture::new();
        let s = &mut f.store;
        for t in ["x", "y"] {
            add(s, t);
        }
        let id = add(s, "a").id;
        s.edit(id, &Patch { title: Some("b".into()), ..Default::default() }, None).unwrap();
        s.move_to(id, Status::Todo, Some(0), None).unwrap();
        s.finish(id, None).unwrap();
        s.delete(id, None).unwrap();
        assert_eq!(s.undo().unwrap().action, "delete");
        assert_eq!(s.get(id).unwrap().status, Status::Finish);
        assert_eq!(s.undo().unwrap().action, "finish");
        let t = s.get(id).unwrap();
        assert_eq!((t.status, t.completed_at), (Status::Todo, None));
        assert_eq!(titles(s, Status::Todo), ["b", "x", "y"]);
        assert_eq!(s.undo().unwrap().action, "reorder");
        assert_eq!(titles(s, Status::Todo), ["x", "y", "b"]);
        assert_eq!(s.undo().unwrap().task.title, "a");
        let created = s.undo().unwrap();
        assert_eq!(created.action, "create");
        assert!(created.task.deleted_at.is_some());
    }

    #[test]
    fn undo_restores_links() {
        let mut f = Fixture::new();
        let t = full(&mut f.store);
        f.store.remove_link(t.id, t.links[0].id, None).unwrap();
        assert_eq!(f.store.undo().unwrap().task.links, t.links);
    }

    #[test]
    fn undo_never_overwrites_someone_elses_change() {
        let mut f = Fixture::new();
        let id = add(&mut f.store, "a").id;
        f.store.edit(id, &Patch { title: Some("mine".into()), ..Default::default() }, None).unwrap();
        let mut ai = f.other("codex");
        ai.edit(id, &Patch { title: Some("theirs".into()), ..Default::default() }, None).unwrap();
        assert!(matches!(f.store.undo(), Err(Error::NotFound(_))));
        assert_eq!(f.store.get(id).unwrap().title, "theirs");
    }

    #[test]
    fn stale_edits_conflict() {
        let mut f = Fixture::new();
        let t = add(&mut f.store, "a");
        let mut ai = f.other("claude-code");
        ai.move_to(t.id, Status::InProgress, None, Some(t.version)).unwrap();
        let r = f.store.move_to(t.id, Status::Finish, None, Some(t.version));
        assert!(matches!(r, Err(Error::Conflict { version: 2, .. })));
        assert_eq!(f.store.get(t.id).unwrap().status, Status::InProgress);
    }

    #[test]
    fn failed_write_rolls_back_everything() {
        let mut f = Fixture::new();
        let t = full(&mut f.store);
        f.store
            .conn
            .execute_batch("CREATE TRIGGER fail BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT, 'disk full'); END")
            .unwrap();
        assert!(f.store.finish(t.id, None).is_err());
        assert_eq!(f.store.get(t.id).unwrap(), t);
    }

    #[test]
    fn only_the_user_purges_and_only_from_the_trash() {
        let mut f = Fixture::new();
        let id = add(&mut f.store, "a").id;
        assert_eq!(f.store.purge(&[id]).unwrap(), 0);
        f.store.delete(id, None).unwrap();
        assert!(matches!(f.other("mcp").purge(&[id]), Err(Error::NeedsConfirmation(_))));
        assert_eq!(f.store.purge(&[id]).unwrap(), 1);
        assert_ne!(add(&mut f.store, "b").id, id, "ids are never reused");
    }

    #[test]
    fn reminders_are_claimed_once() {
        let mut f = Fixture::new();
        let at = f.store.now() + HOUR;
        let t = f.store.add(NewTask { title: "a".into(), reminder_at: Some(at), ..Default::default() }).unwrap();
        assert_eq!(f.store.next_reminder_at().unwrap(), Some(at));
        assert!(f.store.take_due_reminders().unwrap().is_empty());
        f.advance(HOUR);
        assert_eq!(f.store.take_due_reminders().unwrap().len(), 1);
        assert!(f.other("x").take_due_reminders().unwrap().is_empty());
        let again = Patch { reminder_at: Some(Some(at + HOUR)), ..Default::default() };
        f.store.edit(t.id, &again, Some(t.version)).unwrap();
        assert_eq!(f.store.next_reminder_at().unwrap(), Some(at + HOUR));
    }

    #[test]
    fn search_covers_arabic_notes_and_links() {
        let mut f = Fixture::new();
        full(&mut f.store);
        add(&mut f.store, "Buy groceries");
        for (q, n) in [("ملاحظه", 1), ("DOCUMENTS", 1), ("groceries buy", 1), ("home", 1), ("nothing", 0), ("", 2)]
        {
            assert_eq!(f.store.search(Scope::Kept, q).unwrap().len(), n, "{q}");
        }
    }

    #[test]
    fn summary_counts_the_period() {
        let mut f = Fixture::new();
        let s = &mut f.store;
        let a = add(s, "a").id;
        s.finish(a, None).unwrap();
        s.add(NewTask { title: "late".into(), due_at: Some(s.now() - 1), ..Default::default() }).unwrap();
        let sum = s.summary(7).unwrap();
        assert_eq!((sum.created, sum.completed, sum.todo, sum.finish, sum.overdue), (2, 1, 1, 1, 1));
        f.advance(20 * DAY);
        assert_eq!(f.store.summary(7).unwrap().completed, 0);
        let month = f.store.summary(30).unwrap();
        assert_eq!((month.completed, month.archived), (1, 1));
    }

    #[test]
    fn concurrent_writers_do_not_lose_tasks() {
        let f = Fixture::new();
        let threads: Vec<_> = (0..4)
            .map(|n| {
                let dir = f.dir.clone();
                std::thread::spawn(move || {
                    let mut s = Store::open(&dir, "cli").unwrap();
                    for i in 0..15 {
                        s.add(NewTask { title: format!("{n}-{i}"), ..Default::default() }).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let mut other = f.other("x");
        let tasks = other.list(Scope::Active).unwrap();
        assert_eq!(tasks.len(), 60);
        let positions: Vec<i64> = tasks.iter().map(|t| t.position).collect();
        assert_eq!(positions, (0..60).collect::<Vec<i64>>());
    }
}
