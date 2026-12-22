//! Command line. Works with the UI closed; an open window refreshes after each change.

mod mcp;
mod ops;

use crate::core::{Error, Result, time};
use crate::platform::ipc::{self, Role};
use crate::platform::{shell, win};
use crate::store::{Store, backup, data_dir, transfer};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::Path;

const HELP: &str = "\
TaskDesk command line

Usage: taskdesk <command> [options]

Tasks
  add <title>             --notes T --project P --status S --priority low|normal|high --pin
                          --due DATE --reminder DATE --path FILE --url URL --allow-duplicate
  list                    --status S --project P --archived | --trash | --all
  search <words>          --archived | --trash | --all
  get <id>
  edit <id> [title]       --title T --notes T --project P --priority L --pin | --unpin
                          --due DATE|none --reminder DATE|none
  move <id> <status>      --index N   (todo, in-progress, finish)
  reorder <id> <index>    0 is the top of the column
  start <id> | finish <id> | reopen <id>
  link <id>               --path FILE | --url URL   [--label T]
  unlink <id> <link-id>
  archive <id> | archive --list
  restore <id>            --to todo|in-progress
  delete <id>             moves to the trash; only the window can delete permanently
  history <id>
  undo                    reverts this source's latest change
  summary                 --week | --month | --days N

Data
  export                  --output FILE   (otherwise standard output)
  import <file>           --on-conflict skip|overwrite|newest --dry-run
  apply <file|->          runs a JSON array of {\"op\": ..., ...} and stops at the first error
  backup | backup --list

Application
  open | exit | mcp | version | help

Options for every command
  --json                  machine-readable output
  --ascii                 JSON with non-ASCII text escaped, for consoles without UTF-8
  --source NAME           recorded in the history, for example claude-code or codex
  --if-version N          fail if the task changed since version N

Dates: YYYY-MM-DD or \"YYYY-MM-DD HH:MM\" in local time, or ISO 8601 with a zone.
Exit codes: 0 ok, 1 system, 2 usage, 3 not found, 4 conflict, 5 confirmation required,
6 invalid input, 7 storage.";

struct Args {
    words: VecDeque<String>,
    options: Vec<(String, Option<String>)>,
}

/// Options that take no value.
const SWITCHES: &[&str] = &[
    "json",
    "ascii",
    "pin",
    "unpin",
    "allow-duplicate",
    "archived",
    "trash",
    "all",
    "list",
    "week",
    "month",
    "dry-run",
    "help",
    "version",
];

enum Failure {
    Usage(String),
    Task(Error),
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Failure::Task(e)
    }
}

type Outcome<T> = std::result::Result<T, Failure>;

fn usage<T>(text: impl Into<String>) -> Outcome<T> {
    Err(Failure::Usage(text.into()))
}

impl Args {
    fn parse(raw: Vec<OsString>) -> Outcome<Args> {
        let mut args = Args { words: VecDeque::new(), options: Vec::new() };
        let mut raw = raw
            .into_iter()
            .map(|a| a.into_string().map_err(|_| Failure::Usage("An argument is not valid Unicode.".into())));
        let mut only_words = false;
        while let Some(a) = raw.next() {
            let a = a?;
            if a == "--" && !only_words {
                only_words = true;
            } else if let Some(name) = a.strip_prefix("--").filter(|_| !only_words) {
                let (name, value) = match name.split_once('=') {
                    Some((n, v)) => (n.to_owned(), Some(v.to_owned())),
                    None if SWITCHES.contains(&name) => (name.to_owned(), None),
                    None => match raw.next() {
                        Some(v) => (name.to_owned(), Some(v?)),
                        None => return usage(format!("--{name} needs a value.")),
                    },
                };
                args.options.push((name, value));
            } else {
                args.words.push_back(a);
            }
        }
        Ok(args)
    }

    fn flag(&mut self, name: &str) -> bool {
        let n = self.options.len();
        self.options.retain(|o| o.0 != name);
        self.options.len() != n
    }

    fn option(&mut self, name: &str) -> Option<String> {
        let i = self.options.iter().position(|o| o.0 == name)?;
        self.options.remove(i).1
    }

    fn word(&mut self, what: &str) -> Outcome<String> {
        self.words.pop_front().map_or_else(|| usage(format!("Missing {what}.")), Ok)
    }

    fn id(&mut self) -> Outcome<i64> {
        let w = self.word("the task id")?;
        w.trim_start_matches('#').parse().map_or_else(|_| usage(format!("“{w}” is not a task id.")), Ok)
    }

    fn number(&mut self, name: &str) -> Outcome<Option<i64>> {
        match self.option(name) {
            None => Ok(None),
            Some(v) => v.parse().map_or_else(|_| usage(format!("--{name} needs a number.")), |n| Ok(Some(n))),
        }
    }

    /// Moves an option into the arguments of an operation under `key`.
    fn take(&mut self, option: &str, key: &str, into: &mut Map<String, Value>) {
        if let Some(v) = self.option(option) {
            into.insert(key.into(), json!(v));
        }
    }

    fn scope(&mut self, into: &mut Map<String, Value>) {
        for name in ["archived", "trash", "all"] {
            if self.flag(name) {
                into.insert("scope".into(), json!(name));
            }
        }
    }

    fn finish(&self) -> Outcome<()> {
        if let Some((name, _)) = self.options.first() {
            return usage(format!("Unknown option --{name}."));
        }
        if let Some(w) = self.words.front() {
            return usage(format!("Unexpected “{w}”. Put titles with spaces between quotation marks."));
        }
        Ok(())
    }
}

struct Output {
    json: bool,
    ascii: bool,
}

impl Output {
    fn line(&self, text: &str) {
        // A closed pipe is not an error worth reporting.
        let _ = writeln!(std::io::stdout().lock(), "{text}");
    }

    fn value(&self, v: &Value) {
        let text = v.to_string();
        self.line(&if self.ascii { escape(&text) } else { text });
    }
}

/// Escapes non-ASCII characters of a JSON document as UTF-16 `\uXXXX` sequences.
fn escape(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

pub fn run(raw: Vec<OsString>) -> i32 {
    let ascii = raw.iter().any(|a| a == "--ascii");
    let out = Output { json: ascii || raw.iter().any(|a| a == "--json"), ascii };
    let result = Args::parse(raw).and_then(|mut a| {
        a.flag("json");
        a.flag("ascii");
        execute(a, &out)
    });
    let (code, name, text, extra) = match result {
        Ok(code) => return code,
        Err(Failure::Usage(t)) => (2, "usage", t, None),
        Err(Failure::Task(e)) => {
            let extra = match &e {
                Error::Conflict { id, version, .. } => Some((*id, *version)),
                _ => None,
            };
            (e.exit_code(), e.code(), e.to_string(), extra)
        }
    };
    if out.json {
        let mut error = json!({ "code": name, "message": text });
        if let Some((id, version)) = extra {
            error["id"] = json!(id);
            error["version"] = json!(version);
        }
        out.value(&json!({ "ok": false, "error": error }));
    } else {
        eprintln!("{text}");
        if code == 2 {
            eprintln!("Run “taskdesk help” for the commands.");
        }
    }
    code
}

fn execute(mut a: Args, out: &Output) -> Outcome<i32> {
    let command = if a.flag("help") {
        "help".into()
    } else if a.flag("version") {
        "version".into()
    } else {
        a.word("a command")?
    };
    let source = match a.option("source") {
        Some(s) => Some(ops::actor(&s)?),
        None => None,
    };
    let version = a.number("if-version")?;
    match command.as_str() {
        "help" | "-h" => {
            out.line(HELP);
            return Ok(0);
        }
        "version" | "-V" => {
            let v = env!("CARGO_PKG_VERSION");
            report(out, json!({ "version": v }), &format!("TaskDesk {v}"));
            return Ok(0);
        }
        "open" => {
            a.finish()?;
            match ipc::find(Role::Monitor) {
                Some(m) => {
                    win::post(m, ipc::SHOW, 0, 0);
                }
                None => drop(shell::spawn(&[])?),
            }
            report(out, json!({}), "TaskDesk is opening.");
            return Ok(0);
        }
        "exit" => {
            a.finish()?;
            for role in [Role::Monitor, Role::Widget] {
                if let Some(h) = ipc::find(role) {
                    win::post(h, ipc::EXIT, 0, 0);
                }
            }
            report(out, json!({}), "TaskDesk was asked to exit.");
            return Ok(0);
        }
        _ => {}
    }
    let mut store = Store::open(&data_dir(), source.as_deref().unwrap_or("cli"))?;
    match command.as_str() {
        "mcp" => {
            a.finish()?;
            mcp::serve(&mut store, source.is_none())?;
            Ok(0)
        }
        "export" => {
            let file = a.option("output");
            a.finish()?;
            let export = store.export()?;
            let text = serde_json::to_string_pretty(&export).map_err(|e| Error::invalid(e.to_string()))?;
            match file {
                None => out.line(&if out.ascii { escape(&text) } else { text }),
                Some(f) => {
                    write_new(Path::new(&f), &text)?;
                    let n = export.tasks.len();
                    report(out, json!({ "path": f, "tasks": n }), &format!("Exported {n} tasks to {f}"));
                }
            }
            Ok(0)
        }
        "import" => {
            let file = a.word("the file to import")?;
            let mode = transfer::OnConflict::parse(a.option("on-conflict").as_deref().unwrap_or("skip"))?;
            let preview = a.flag("dry-run");
            a.finish()?;
            let r = store.import(&transfer::parse(&read_input(&file)?)?, mode, !preview)?;
            if !preview {
                after_change(&store);
            }
            let text = format!(
                "{}: {} new, {} unchanged, {} conflicting, {} overwritten",
                if preview { "Would import" } else { "Imported" },
                r.new,
                r.unchanged,
                r.conflicts,
                r.overwritten
            );
            report(out, json!({ "dry_run": preview, "report": r }), &text);
            Ok(0)
        }
        "backup" => {
            let list = a.flag("list");
            a.finish()?;
            if !list {
                let path = store.backup(backup::Kind::Manual)?;
                report(out, json!({ "path": path }), &format!("Saved {}", path.display()));
                return Ok(0);
            }
            let all = backup::list(&data_dir())?;
            if out.json {
                let rows: Vec<Value> = all
                    .iter()
                    .map(|b| json!({ "path": b.path, "kind": b.kind.title(), "at": time::iso(b.at) }))
                    .collect();
                out.value(&json!({ "ok": true, "backups": rows }));
            } else {
                for b in all {
                    out.line(&format!("{}  {:<26} {}", time::editable(b.at), b.kind.title(), b.path.display()));
                }
            }
            Ok(0)
        }
        "apply" => {
            let file = a.word("a file, or - for standard input")?;
            a.finish()?;
            apply(&mut store, &read_input(&file)?, out)
        }
        name => {
            let (op, mut args) = operation(name, &mut a)?;
            a.finish()?;
            if let Some(v) = version {
                args.insert("expected_version".into(), json!(v));
            }
            let value = ops::call(&mut store, op, &Value::Object(args))?;
            if ops::changes_data(op) {
                after_change(&store);
            }
            print(out, op, value);
            Ok(0)
        }
    }
}

fn after_change(store: &Store) {
    ipc::notify_data_changed(None);
    // The change itself is saved; a failed backup is only a warning.
    if let Err(e) = store.auto_backup() {
        eprintln!("Warning: the automatic backup failed: {e}");
    }
}

/// Refuses to replace an existing file.
fn write_new(path: &Path, text: &str) -> Result<()> {
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            Error::invalid(format!("{} already exists.", path.display()))
        } else {
            e.into()
        }
    })?;
    f.write_all(text.as_bytes())?;
    Ok(())
}

fn read_input(file: &str) -> Result<String> {
    let mut bytes = Vec::new();
    if file == "-" {
        std::io::stdin().lock().read_to_end(&mut bytes)?;
    } else {
        bytes = std::fs::read(file)?;
    }
    let text = String::from_utf8(bytes).map_err(|_| Error::invalid("The input is not UTF-8 text."))?;
    Ok(text.trim_start_matches('\u{feff}').to_owned())
}

/// Translates a command into an operation and its arguments.
fn operation(command: &str, a: &mut Args) -> Outcome<(&'static str, Map<String, Value>)> {
    let mut m = Map::new();
    let op = match command {
        "add" => {
            m.insert("title".into(), json!(a.word("the title")?));
            for (option, key) in [
                ("notes", "notes"),
                ("project", "project"),
                ("status", "status"),
                ("priority", "priority"),
                ("due", "due_at"),
                ("reminder", "reminder_at"),
                ("path", "path"),
                ("url", "url"),
            ] {
                a.take(option, key, &mut m);
            }
            m.insert("pinned".into(), json!(a.flag("pin")));
            m.insert("allow_duplicate".into(), json!(a.flag("allow-duplicate")));
            "add_task"
        }
        "list" => {
            a.scope(&mut m);
            a.take("status", "status", &mut m);
            a.take("project", "project", &mut m);
            "list_tasks"
        }
        "search" => {
            let words: Vec<String> = a.words.drain(..).collect();
            m.insert("query".into(), json!(words.join(" ")));
            m.insert("scope".into(), json!("all"));
            a.scope(&mut m);
            "list_tasks"
        }
        "archive" if a.flag("list") => {
            m.insert("scope".into(), json!("archived"));
            "list_tasks"
        }
        "summary" => {
            let days = match (a.flag("week"), a.flag("month"), a.number("days")?) {
                (false, true, None) => 30,
                (_, false, None) => 7,
                (false, false, Some(n)) => n,
                _ => return usage("Choose one of --week, --month and --days."),
            };
            m.insert("days".into(), json!(days));
            "summary"
        }
        "undo" => "undo",
        _ => return on_task(command, a),
    };
    Ok((op, m))
}

/// Commands whose first word is a task id.
fn on_task(command: &str, a: &mut Args) -> Outcome<(&'static str, Map<String, Value>)> {
    let op = match command {
        "get" | "show" => "get_task",
        "edit" => "edit_task",
        "move" | "reorder" | "start" => "move_task",
        "finish" => "finish_task",
        "reopen" => "reopen_task",
        "link" => "link_task",
        "unlink" => "unlink_task",
        "archive" => "archive_task",
        "restore" => "restore_task",
        "delete" => "delete_task",
        "history" => "task_history",
        "purge" => "purge_task",
        other => return usage(format!("Unknown command “{other}”.")),
    };
    let mut m = Map::new();
    m.insert("id".into(), json!(a.id()?));
    match command {
        "edit" => {
            if let Some(t) = a.words.pop_front() {
                m.insert("title".into(), json!(t));
            }
            for (option, key) in [
                ("title", "title"),
                ("notes", "notes"),
                ("project", "project"),
                ("priority", "priority"),
                ("due", "due_at"),
                ("reminder", "reminder_at"),
            ] {
                a.take(option, key, &mut m);
            }
            for (flag, on) in [("pin", true), ("unpin", false)] {
                if a.flag(flag) {
                    m.insert("pinned".into(), json!(on));
                }
            }
        }
        "move" => {
            m.insert("status".into(), json!(a.word("the status")?));
            if let Some(i) = a.number("index")? {
                m.insert("index".into(), json!(i));
            }
        }
        "reorder" => {
            let w = a.word("the new index")?;
            let Ok(i) = w.parse::<u32>() else { return usage(format!("“{w}” is not an index.")) };
            m.insert("index".into(), json!(i));
        }
        "start" => {
            m.insert("status".into(), json!("in-progress"));
        }
        "link" => {
            for name in ["path", "url", "label"] {
                a.take(name, name, &mut m);
            }
        }
        "unlink" => {
            let w = a.word("the link id")?;
            let Ok(i) = w.parse::<i64>() else { return usage(format!("“{w}” is not a link id.")) };
            m.insert("link_id".into(), json!(i));
        }
        "restore" => a.take("to", "status", &mut m),
        _ => {}
    }
    Ok((op, m))
}

/// Runs operations in order. Each is saved on its own; the first failure stops the batch.
fn apply(store: &mut Store, text: &str, out: &Output) -> Outcome<i32> {
    let list: Vec<Map<String, Value>> =
        serde_json::from_str(text).map_err(|e| Error::invalid(format!("Expected a JSON array of operations: {e}")))?;
    let mut results = Vec::new();
    let mut code = 0;
    for mut item in list {
        let op = item.remove("op").and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
        match ops::call(store, &op, &Value::Object(item)) {
            Ok(mut v) => {
                v["ok"] = json!(true);
                results.push(v);
            }
            Err(e) => {
                results.push(json!({ "ok": false, "error": { "code": e.code(), "message": e.to_string() } }));
                code = e.exit_code();
                break;
            }
        }
    }
    after_change(store);
    out.value(&json!({ "ok": code == 0, "results": results }));
    Ok(code)
}

fn report(out: &Output, mut value: Value, text: &str) {
    if out.json {
        value["ok"] = json!(true);
        out.value(&value);
    } else {
        out.line(text);
    }
}

/// A stored UTC time as local text.
fn local(v: &Value) -> Option<String> {
    v.as_str().and_then(|s| time::parse(s).ok()).map(time::editable)
}

fn describe(t: &Value) -> String {
    let text = |k: &str| t[k].as_str().unwrap_or_default();
    let place = if t["deleted_at"].is_string() {
        "trash"
    } else if t["archived_at"].is_string() {
        "archived"
    } else {
        text("status")
    };
    let mut line = format!("{:>5}  {place:<11}  {}", t["id"].to_string(), text("title"));
    if text("priority") != "normal" {
        line.push_str(&format!("  [{}]", text("priority")));
    }
    if t["pinned"] == json!(true) {
        line.push_str("  [pinned]");
    }
    if !text("project").is_empty() {
        line.push_str(&format!("  ({})", text("project")));
    }
    if let Some(d) = local(&t["due_at"]) {
        line.push_str(&format!("  due {d}"));
    }
    line
}

fn print(out: &Output, op: &str, mut value: Value) {
    if out.json {
        value["ok"] = json!(true);
        return out.value(&value);
    }
    let list = |key: &str| value[key].as_array().cloned().unwrap_or_default();
    match op {
        "list_tasks" => {
            for t in list("tasks") {
                out.line(&describe(&t));
            }
            if value["count"] == 0 {
                out.line("No tasks.");
            }
        }
        "task_history" => {
            for e in list("events") {
                let text = |k: &str| e[k].as_str().unwrap_or_default();
                let at = local(&e["timestamp"]).unwrap_or_default();
                out.line(&format!("{at}  {:<8} {:<11}  {}", text("action"), text("to_status"), text("actor")));
            }
        }
        "summary" => {
            out.line(&format!(
                "Created {}, finished {}, reopened {}, archived {}\nNow: {} to do, {} in progress, {} in Finish, {} overdue",
                value["created"], value["completed"], value["reopened"], value["archived"], value["todo"],
                value["in_progress"], value["finish"], value["overdue"]
            ));
            for (head, key) in [("Finished", "completed_tasks"), ("In progress", "in_progress_tasks")] {
                let tasks = list(key);
                if !tasks.is_empty() {
                    out.line(&format!("\n{head}"));
                    tasks.iter().for_each(|t| out.line(&describe(t)));
                }
            }
        }
        _ => {
            if let Some(action) = value["undone"].as_str() {
                out.line(&format!("Undid: {action}"));
            }
            let t = &value["task"];
            out.line(&describe(t));
            if op == "get_task" {
                for l in t["links"].as_array().into_iter().flatten() {
                    out.line(&format!("       link {}: {}", l["id"], l["target"].as_str().unwrap_or_default()));
                }
                if let Some(n) = t["notes"].as_str().filter(|n| !n.is_empty()) {
                    out.line(&format!("\n{n}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Outcome<Args> {
        Args::parse(list.iter().map(OsString::from).collect())
    }

    #[test]
    fn options_words_and_double_dash() {
        let mut a = args(&["add", "شراء البقالة", "--due=2027-01-01", "--pin", "--project", "Home"]).ok().unwrap();
        assert_eq!(a.words, ["add", "شراء البقالة"]);
        assert_eq!(a.option("due").as_deref(), Some("2027-01-01"));
        assert!(a.flag("pin") && !a.flag("pin"));
        assert!(a.finish().is_err(), "leftovers are reported");
        let b = args(&["add", "--", "--strange title"]).ok().unwrap();
        assert_eq!(b.words, ["add", "--strange title"]);
        assert!(args(&["add", "x", "--due"]).is_err());
    }

    #[test]
    fn ascii_output_is_equivalent_json() {
        let v = json!({ "t": "مهمة 🎉 \"x\"" });
        let text = escape(&v.to_string());
        assert!(text.is_ascii());
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), v);
    }
}
