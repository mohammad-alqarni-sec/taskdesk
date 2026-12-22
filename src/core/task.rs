//! Task model and the rules that apply when its fields change.

use crate::core::{Error, Result, time::serde_iso};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Todo,
    InProgress,
    Finish,
}

impl Status {
    /// Column order on screen, left to right. It never changes.
    pub const ALL: [Status; 3] = [Status::Todo, Status::InProgress, Status::Finish];

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Todo => "todo",
            Status::InProgress => "in-progress",
            Status::Finish => "finish",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Status::Todo => "To Do",
            Status::InProgress => "In Progress",
            Status::Finish => "Finish",
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn parse(text: &str) -> Result<Status> {
        match text.to_ascii_lowercase().replace([' ', '_'], "-").as_str() {
            "todo" | "to-do" => Ok(Status::Todo),
            "in-progress" | "inprogress" | "doing" | "progress" => Ok(Status::InProgress),
            "finish" | "finished" | "done" => Ok(Status::Finish),
            _ => Err(Error::invalid(format!("Unknown status “{text}”. Use todo, in-progress or finish."))),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
}

impl Priority {
    pub const ALL: [Priority; 3] = [Priority::Low, Priority::Normal, Priority::High];

    pub fn as_str(self) -> &'static str {
        match self {
            Priority::Low => "low",
            Priority::Normal => "normal",
            Priority::High => "high",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Priority::Low => "Low",
            Priority::Normal => "Normal",
            Priority::High => "High",
        }
    }

    pub fn parse(text: &str) -> Result<Priority> {
        match text.to_ascii_lowercase().as_str() {
            "low" => Ok(Priority::Low),
            "normal" | "medium" => Ok(Priority::Normal),
            "high" => Ok(Priority::High),
            _ => Err(Error::invalid(format!("Unknown priority “{text}”. Use low, normal or high."))),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinkKind {
    File,
    Folder,
    Url,
}

impl LinkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LinkKind::File => "file",
            LinkKind::Folder => "folder",
            LinkKind::Url => "url",
        }
    }

    pub fn parse(text: &str) -> Result<LinkKind> {
        match text {
            "file" => Ok(LinkKind::File),
            "folder" => Ok(LinkKind::Folder),
            "url" => Ok(LinkKind::Url),
            _ => Err(Error::invalid(format!("Unknown link kind “{text}”. Use file, folder or url."))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    #[serde(default)]
    pub id: i64,
    pub kind: LinkKind,
    pub label: String,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    /// Short stable number used by people and assistants. Never reused.
    pub id: i64,
    /// Globally unique identity used to match tasks across exports.
    pub uid: String,
    pub title: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub project: String,
    pub status: Status,
    #[serde(default)]
    pub position: i64,
    #[serde(default)]
    pub priority: Priority,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default, with = "serde_iso::option")]
    pub due_at: Option<i64>,
    #[serde(default, with = "serde_iso::option")]
    pub reminder_at: Option<i64>,
    /// Set once the reminder has been shown.
    #[serde(default, with = "serde_iso::option")]
    pub reminded_at: Option<i64>,
    #[serde(with = "serde_iso")]
    pub created_at: i64,
    /// First time the task entered In Progress.
    #[serde(default, with = "serde_iso::option")]
    pub started_at: Option<i64>,
    /// Latest completion. Cleared when the task is reopened.
    #[serde(default, with = "serde_iso::option")]
    pub completed_at: Option<i64>,
    #[serde(default, with = "serde_iso::option")]
    pub archived_at: Option<i64>,
    #[serde(default, with = "serde_iso::option")]
    pub deleted_at: Option<i64>,
    #[serde(with = "serde_iso")]
    pub updated_at: i64,
    #[serde(default)]
    pub source: String,
    /// Increases with every change; used to detect concurrent edits.
    #[serde(default)]
    pub version: i64,
    #[serde(default)]
    pub links: Vec<Link>,
}

impl Task {
    pub fn is_active(&self) -> bool {
        self.archived_at.is_none() && self.deleted_at.is_none()
    }

    /// Applies a status change and its timestamps. Earlier completions stay in the history.
    pub fn set_status(&mut self, to: Status, now: i64) {
        if self.status == to {
            return;
        }
        if self.status == Status::Finish {
            self.completed_at = None;
        }
        match to {
            Status::InProgress => {
                self.started_at.get_or_insert(now);
            }
            Status::Finish => self.completed_at = Some(now),
            Status::Todo => {}
        }
        self.status = to;
    }

    pub fn set_reminder(&mut self, at: Option<i64>) {
        if self.reminder_at != at {
            self.reminder_at = at;
            self.reminded_at = None;
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct NewTask {
    pub title: String,
    pub notes: String,
    pub project: String,
    pub status: Option<Status>,
    pub priority: Priority,
    pub pinned: bool,
    pub due_at: Option<i64>,
    pub reminder_at: Option<i64>,
}

/// Fields to change; `None` leaves a field alone. The nested option clears dates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Patch {
    pub title: Option<String>,
    pub notes: Option<String>,
    pub project: Option<String>,
    pub priority: Option<Priority>,
    pub pinned: Option<bool>,
    pub due_at: Option<Option<i64>>,
    pub reminder_at: Option<Option<i64>>,
}

impl Patch {
    pub fn is_empty(&self) -> bool {
        *self == Patch::default()
    }
}

/// One entry of a task's history.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_status: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_status: Option<Status>,
    pub actor: String,
    #[serde(with = "serde_iso")]
    pub timestamp: i64,
}

pub fn clean_title(title: &str) -> Result<String> {
    let title = title.split(['\r', '\n', '\t']).map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        return Err(Error::invalid("The task needs a title."));
    }
    limit("title", &title, 500)?;
    Ok(title)
}

pub fn limit(field: &str, text: &str, max: usize) -> Result<()> {
    if text.contains('\0') {
        return Err(Error::invalid(format!("The {field} contains unsupported characters.")));
    }
    if text.chars().count() > max {
        return Err(Error::invalid(format!("The {field} is longer than {max} characters.")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_single_line() {
        assert_eq!(clean_title("  Buy \r\n milk ").unwrap(), "Buy milk");
        assert!(clean_title(" \n ").is_err());
        assert!(clean_title(&"x".repeat(501)).is_err());
    }

    #[test]
    fn status_names_are_forgiving() {
        assert_eq!(Status::parse("In Progress").unwrap(), Status::InProgress);
        assert_eq!(Status::parse("done").unwrap(), Status::Finish);
        assert!(Status::parse("later").is_err());
    }
}
