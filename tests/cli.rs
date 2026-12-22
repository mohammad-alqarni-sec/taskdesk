//! Runs the real executable against a private data directory.

use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

struct Bench(PathBuf);

impl Bench {
    fn new(name: &str) -> Bench {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Bench(dir)
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_taskdesk"));
        c.args(args).env("TASKDESK_DATA_DIR", &self.0);
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// Runs with --json and returns the exit code and the parsed reply.
    fn json(&self, args: &[&str]) -> (i32, Value) {
        let out = self.run(&[args, &["--json"]].concat());
        let text = String::from_utf8(out.stdout).unwrap();
        (out.status.code().unwrap(), serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}")))
    }

    fn pipe(&self, args: &[&str], input: &str) -> Output {
        let mut child =
            self.command(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn full_task_life_with_arabic_text() {
    let b = Bench::new("life");
    let (code, v) = b.json(&["add", "شراء البقالة", "--source", "codex", "--project", "المنزل"]);
    assert_eq!((code, &v["task"]["title"], &v["task"]["source"]), (0, &json!("شراء البقالة"), &json!("codex")));
    assert_eq!(b.json(&["start", "1"]).1["task"]["status"], "in-progress");
    assert_eq!(b.json(&["finish", "1"]).1["task"]["status"], "finish");
    assert_eq!(b.json(&["move", "1", "in-progress"]).1["task"]["completed_at"], Value::Null);
    assert_eq!(b.json(&["move", "1", "todo"]).1["task"]["id"], 1);
    assert_eq!(b.json(&["edit", "1", "شراء البقالة والفاكهة"]).1["task"]["title"], "شراء البقالة والفاكهة");
    assert_eq!(b.json(&["search", "الفاكهه"]).1["count"], 1);
    assert_eq!(b.json(&["archive", "1"]).0, 0);
    assert_eq!(b.json(&["archive", "--list"]).1["count"], 1);
    assert_eq!(b.json(&["restore", "1"]).1["task"]["status"], "todo");
    assert_eq!(b.json(&["summary", "--week"]).1["created"], 1);
    assert_eq!(b.json(&["summary", "--month"]).1["todo"], 1);
    assert_eq!(b.json(&["delete", "1"]).0, 0);
    assert_eq!(b.json(&["undo"]).1["undone"], "delete");
    assert!(b.json(&["history", "1"]).1["events"].as_array().unwrap().len() >= 9);
}

#[test]
fn exit_codes_are_stable() {
    let b = Bench::new("codes");
    assert_eq!(b.json(&["frobnicate"]).0, 2);
    assert_eq!(b.json(&["add"]).0, 2);
    assert_eq!(b.json(&["add", "x", "--colour", "red"]).0, 2);
    assert_eq!(b.json(&["get", "99"]).0, 3);
    assert_eq!(b.json(&["add", "x"]).0, 0);
    let (code, v) = b.json(&["add", "x"]);
    assert_eq!((code, &v["error"]["code"], &v["error"]["id"]), (4, &json!("conflict"), &json!(1)));
    assert_eq!(b.json(&["edit", "1", "y", "--if-version", "7"]).0, 4);
    assert_eq!(b.json(&["purge", "1"]).0, 5);
    assert_eq!(b.json(&["move", "1", "later"]).0, 6);
    assert_eq!(b.json(&["add", "z", "--source", "user"]).0, 6);
    let human = b.run(&["get", "99"]);
    assert!(human.stdout.is_empty() && !human.stderr.is_empty());
}

#[test]
fn links_are_stored_but_never_opened() {
    let b = Bench::new("links");
    b.json(&["add", "x"]);
    let folder = b.0.join("ملفات العمل");
    std::fs::create_dir_all(&folder).unwrap();
    let (_, v) = b.json(&["link", "1", "--path", folder.to_str().unwrap()]);
    assert_eq!(v["task"]["links"][0]["kind"], "folder");
    assert_eq!(b.json(&["link", "1", "--path", "C:\\missing\\file.html"]).0, 0);
    assert_eq!(b.json(&["link", "1", "--url", "javascript:alert(1)"]).0, 6);
}

#[test]
fn export_import_and_batches() {
    let a = Bench::new("export");
    a.json(&["add", "مهمة 🎉", "--url", "https://example.com"]);
    a.json(&["add", "two"]);
    let file = a.0.join("out.json");
    let path = file.to_str().unwrap();
    assert_eq!(a.json(&["export", "--output", path]).1["tasks"], 2);
    assert_eq!(a.json(&["export", "--output", path]).0, 6, "never overwrites a file");
    let b = Bench::new("import");
    assert_eq!(b.json(&["import", path, "--dry-run"]).1["report"]["new"], 2);
    assert_eq!(b.json(&["list"]).1["count"], 0);
    assert_eq!(b.json(&["import", path]).0, 0);
    let (_, listed) = b.json(&["list"]);
    assert!(listed["tasks"].as_array().unwrap().iter().any(|t| t["title"] == "مهمة 🎉"));
    assert!(b.run(&["list", "--ascii"]).stdout.is_ascii());

    let ops = r#"[{"op":"add_task","title":"ثلاثة"},{"op":"finish_task","id":3},{"op":"get_task","id":77},{"op":"add_task","title":"no"}]"#;
    let out = b.pipe(&["apply", "-"], &format!("\u{feff}{ops}"));
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((out.status.code(), v["results"].as_array().unwrap().len()), (Some(3), 3));
    assert_eq!(b.json(&["list", "--status", "finish"]).1["count"], 1);
}

#[test]
fn mcp_session_ends_with_its_input() {
    let b = Bench::new("mcp");
    let input = [
        json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-11-25",
            "capabilities": {}, "clientInfo": {"name": "claude-code", "version": "1"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "add_task", "arguments": {"title": "من المساعد"}}}),
    ];
    let text: String = input.iter().map(|v| format!("{v}\n")).collect();
    let out = b.pipe(&["mcp"], &text);
    assert!(out.status.success());
    let lines: Vec<Value> =
        String::from_utf8(out.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1]["result"]["structuredContent"]["task"]["source"], "claude-code");
    assert_eq!(b.json(&["list"]).1["tasks"][0]["title"], "من المساعد");
}

#[test]
fn parallel_commands_do_not_lose_changes() {
    let b = Bench::new("parallel");
    b.json(&["list"]);
    let children: Vec<_> =
        (0..6).map(|i| b.command(&["add", &format!("t{i}")]).stdout(Stdio::null()).spawn().unwrap()).collect();
    for mut c in children {
        assert!(c.wait().unwrap().success());
    }
    assert_eq!(b.json(&["list"]).1["count"], 6);
}
