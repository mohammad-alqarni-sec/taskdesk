//! Task operations with JSON arguments and results. The command line, batch files and MCP all
//! end up here, so an assistant sees the same behaviour through each of them.

use crate::core::{Error, LinkKind, NewTask, Patch, Priority, Result, Status, Task, links, time};
use crate::store::{Scope, Store};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::path::Path;

fn parse<T: DeserializeOwned>(args: &Value) -> Result<T> {
    serde_json::from_value(args.clone()).map_err(|e| Error::invalid(format!("Invalid arguments: {e}")))
}

/// Distinguishes a missing field from an explicit null, which clears a date.
fn nullable<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

fn date(text: Option<Option<String>>) -> Result<Option<Option<i64>>> {
    match text {
        None => Ok(None),
        Some(None) => Ok(Some(None)),
        Some(Some(t)) if t.eq_ignore_ascii_case("none") => Ok(Some(None)),
        Some(Some(t)) => time::parse(&t).map(|ms| Some(Some(ms))),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Id {
    id: i64,
    expected_version: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Add {
    title: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    project: String,
    status: Option<String>,
    priority: Option<String>,
    #[serde(default)]
    pinned: bool,
    due_at: Option<String>,
    reminder_at: Option<String>,
    #[serde(default)]
    allow_duplicate: bool,
    path: Option<String>,
    url: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    id: i64,
    title: Option<String>,
    notes: Option<String>,
    project: Option<String>,
    priority: Option<String>,
    pinned: Option<bool>,
    #[serde(default, deserialize_with = "nullable")]
    due_at: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable")]
    reminder_at: Option<Option<String>>,
    expected_version: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    id: i64,
    status: Option<String>,
    index: Option<usize>,
    expected_version: Option<i64>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct List {
    status: Option<String>,
    project: Option<String>,
    scope: Option<String>,
    query: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AddLink {
    id: i64,
    path: Option<String>,
    url: Option<String>,
    #[serde(default)]
    label: String,
    expected_version: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unlink {
    id: i64,
    link_id: i64,
    expected_version: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Days {
    days: Option<i64>,
}

fn link_target(path: Option<String>, url: Option<String>) -> Result<Option<(LinkKind, String)>> {
    match (path, url) {
        (Some(_), Some(_)) => Err(Error::invalid("Give either a path or a url, not both.")),
        (Some(p), None) => {
            // A folder is recognised when it exists; anything else is kept as a file.
            let kind = if Path::new(p.trim()).is_dir() { LinkKind::Folder } else { LinkKind::File };
            Ok(Some((kind, links::validate(kind, &p)?)))
        }
        (None, Some(u)) => Ok(Some((LinkKind::Url, links::validate(LinkKind::Url, &u)?))),
        (None, None) => Ok(None),
    }
}

fn task(t: Task) -> Value {
    json!({ "task": t })
}

pub fn changes_data(name: &str) -> bool {
    !matches!(name, "list_tasks" | "get_task" | "task_history" | "summary")
}

pub fn call(store: &mut Store, name: &str, args: &Value) -> Result<Value> {
    Ok(match name {
        "add_task" => {
            let a: Add = parse(args)?;
            if !a.allow_duplicate
                && let Some(t) = store.find_duplicate(&a.title)?
            {
                return Err(Error::Conflict {
                    message: format!("Task {} already has this title. Use it, or allow a duplicate explicitly.", t.id),
                    id: t.id,
                    version: t.version,
                });
            }
            // Checked before the task exists, so a bad link does not leave half a request behind.
            let link = link_target(a.path, a.url)?;
            let one = |t: Option<String>| Ok::<_, Error>(date(t.map(Some))?.flatten());
            let mut t = store.add(NewTask {
                title: a.title,
                notes: a.notes,
                project: a.project,
                status: a.status.as_deref().map(Status::parse).transpose()?,
                priority: a.priority.as_deref().map(Priority::parse).transpose()?.unwrap_or_default(),
                pinned: a.pinned,
                due_at: one(a.due_at)?,
                reminder_at: one(a.reminder_at)?,
            })?;
            if let Some((kind, target)) = link {
                t = store.add_link(t.id, kind, "", &target, None)?;
            }
            task(t)
        }
        "edit_task" => {
            let a: Edit = parse(args)?;
            let patch = Patch {
                title: a.title,
                notes: a.notes,
                project: a.project,
                priority: a.priority.as_deref().map(Priority::parse).transpose()?,
                pinned: a.pinned,
                due_at: date(a.due_at)?,
                reminder_at: date(a.reminder_at)?,
            };
            task(store.edit(a.id, &patch, a.expected_version)?)
        }
        "move_task" => {
            let a: Move = parse(args)?;
            let current = store.get(a.id)?;
            let to = match &a.status {
                Some(s) => Status::parse(s)?,
                None if a.index.is_some() => current.status,
                None => return Err(Error::invalid("Give a status, an index, or both.")),
            };
            // Moving a task to the column it is already in must not change its order by accident.
            if current.status == to && a.index.is_none() && current.is_active() {
                if a.expected_version.is_some_and(|v| v != current.version) {
                    return Err(Error::Conflict {
                        message: format!("Task {} was changed by someone else.", a.id),
                        id: a.id,
                        version: current.version,
                    });
                }
                return Ok(task(current));
            }
            let index = a.index.or((to == Status::Finish).then_some(0));
            task(store.move_to(a.id, to, index, a.expected_version)?)
        }
        "finish_task" => {
            let a: Id = parse(args)?;
            task(store.finish(a.id, a.expected_version)?)
        }
        "reopen_task" => {
            let a: Id = parse(args)?;
            if store.get(a.id)?.status != Status::Finish {
                return Err(Error::invalid(format!("Task {} is not finished.", a.id)));
            }
            task(store.reopen(a.id, a.expected_version)?)
        }
        "list_tasks" => {
            let a: List = parse(args)?;
            let scope = match a.scope.as_deref().unwrap_or("active") {
                "active" => Scope::Active,
                "archived" => Scope::Archived,
                "trash" => Scope::Trash,
                "all" => Scope::Kept,
                other => {
                    return Err(Error::invalid(format!(
                        "Unknown scope “{other}”. Use active, archived, trash or all."
                    )));
                }
            };
            let status = a.status.as_deref().map(Status::parse).transpose()?;
            let mut tasks = store.search(scope, a.query.as_deref().unwrap_or_default())?;
            tasks.retain(|t| {
                status.is_none_or(|s| t.status == s)
                    && a.project.as_deref().is_none_or(|p| t.project.to_lowercase() == p.trim().to_lowercase())
            });
            json!({ "count": tasks.len(), "tasks": tasks })
        }
        "get_task" => {
            let a: Id = parse(args)?;
            task(store.get(a.id)?)
        }
        "task_history" => {
            let a: Id = parse(args)?;
            json!({ "id": a.id, "events": store.history(a.id)? })
        }
        "link_task" => {
            let a: AddLink = parse(args)?;
            let (kind, target) = link_target(a.path, a.url)?.ok_or_else(|| Error::invalid("Give a path or a url."))?;
            task(store.add_link(a.id, kind, &a.label, &target, a.expected_version)?)
        }
        "unlink_task" => {
            let a: Unlink = parse(args)?;
            task(store.remove_link(a.id, a.link_id, a.expected_version)?)
        }
        "archive_task" => {
            let a: Id = parse(args)?;
            task(store.archive(a.id, a.expected_version)?)
        }
        "restore_task" => {
            let a: Move = parse(args)?;
            task(store.restore(a.id, a.status.as_deref().map(Status::parse).transpose()?, a.expected_version)?)
        }
        "delete_task" => {
            let a: Id = parse(args)?;
            task(store.delete(a.id, a.expected_version)?)
        }
        "undo" => {
            let u = store.undo()?;
            json!({ "undone": u.action, "task": u.task })
        }
        "summary" => {
            let a: Days = parse(args)?;
            let days = a.days.unwrap_or(7);
            if !(1..=3660).contains(&days) {
                return Err(Error::invalid("The number of days must be between 1 and 3660."));
            }
            serde_json::to_value(store.summary(days)?).map_err(|e| Error::invalid(e.to_string()))?
        }
        "purge_task" => {
            return Err(Error::NeedsConfirmation(
                "Tasks can be deleted permanently only by the user, from Search > Trash in the TaskDesk window. \
                 delete_task moves a task to the trash instead."
                    .into(),
            ));
        }
        _ => return Err(Error::invalid(format!("Unknown operation “{name}”."))),
    })
}

/// Names recorded in history. `user` and `system` are reserved, so an assistant cannot pass its
/// changes off as the user's.
pub fn actor(name: &str) -> Result<String> {
    let clean: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' })
        .take(40)
        .collect();
    let clean = clean.trim_matches('-').to_owned();
    if clean.is_empty() || clean == "user" || clean == "system" {
        return Err(Error::invalid(format!("“{name}” cannot be used as a source name.")));
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::Fixture;

    #[test]
    fn duplicates_are_refused_unless_allowed() {
        let f = Fixture::new();
        let mut s = f.other("codex");
        let id = call(&mut s, "add_task", &json!({"title": "Buy milk"})).unwrap()["task"]["id"].clone();
        match call(&mut s, "add_task", &json!({"title": " Buy milk "})) {
            Err(Error::Conflict { id: found, .. }) => assert_eq!(json!(found), id),
            _ => panic!("expected a conflict"),
        }
        assert!(call(&mut s, "add_task", &json!({"title": "Buy milk", "allow_duplicate": true})).is_ok());
    }

    #[test]
    fn null_clears_a_date_and_absence_keeps_it() {
        let f = Fixture::new();
        let mut s = f.other("codex");
        call(&mut s, "add_task", &json!({"title": "a", "due_at": "2027-01-05"})).unwrap();
        let t = call(&mut s, "edit_task", &json!({"id": 1, "notes": "n"})).unwrap();
        assert!(t["task"]["due_at"].is_string());
        let t = call(&mut s, "edit_task", &json!({"id": 1, "due_at": null})).unwrap();
        assert!(t["task"]["due_at"].is_null());
    }

    #[test]
    fn bad_input_changes_nothing() {
        let f = Fixture::new();
        let mut s = f.other("codex");
        for (op, args) in [
            ("add_task", json!({"title": "a", "url": "javascript:x"})),
            ("add_task", json!({"title": "a", "colour": "red"})),
            ("add_task", json!({"titel": "a"})),
            ("add_task", json!({"title": "a", "status": "later"})),
            ("move_task", json!({"id": 1})),
            ("purge_task", json!({"id": 1})),
            ("nothing", json!({})),
        ] {
            assert!(call(&mut s, op, &args).is_err(), "{op} {args}");
        }
        assert_eq!(call(&mut s, "list_tasks", &json!({"scope": "all"})).unwrap()["count"], 0);
    }

    #[test]
    fn repeating_a_move_keeps_the_order() {
        let f = Fixture::new();
        let mut s = f.other("codex");
        for t in ["a", "b"] {
            call(&mut s, "add_task", &json!({"title": t})).unwrap();
        }
        let before = call(&mut s, "get_task", &json!({"id": 1})).unwrap();
        let after = call(&mut s, "move_task", &json!({"id": 1, "status": "todo"})).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn source_names() {
        assert_eq!(actor("Claude Code").unwrap(), "claude-code");
        for bad in ["user", "System", "", "--", "عربي"] {
            assert!(actor(bad).is_err(), "{bad}");
        }
    }
}
