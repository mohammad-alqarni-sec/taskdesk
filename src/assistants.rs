//! Connects AI assistants to `taskdesk mcp` by adding one entry to their own settings file, only
//! when the user asks for it.
//!
//! These files belong to other programs and may hold secrets. Only the TaskDesk entry changes, the
//! rest stays as it was written, and no copy is kept. A file that cannot be understood is left alone.

use crate::core::{Error, Result};
use serde_json::{Map, Value, json};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item, Table, value};
use windows::Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW};
use windows::core::HSTRING;

const NAME: &str = "taskdesk";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assistant {
    ClaudeCode,
    ClaudeApp,
    Codex,
    Antigravity,
    Copilot,
    Cursor,
    Gemini,
}

/// An assistant found on this computer.
#[derive(Clone, Debug)]
pub struct Found {
    pub assistant: Assistant,
    pub connected: bool,
}

/// The folders of the signed-in user.
struct Folders {
    home: PathBuf,
    roaming: PathBuf,
    local: PathBuf,
    /// Codex and Claude Code can be told to keep their settings elsewhere.
    codex: Option<PathBuf>,
    claude: Option<PathBuf>,
}

impl Folders {
    fn get() -> Option<Folders> {
        let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        Some(Folders {
            home: var("USERPROFILE")?,
            roaming: var("APPDATA")?,
            local: var("LOCALAPPDATA")?,
            codex: var("CODEX_HOME"),
            claude: var("CLAUDE_CONFIG_DIR"),
        })
    }
}

impl Assistant {
    pub const ALL: [Assistant; 7] = [
        Assistant::ClaudeCode,
        Assistant::ClaudeApp,
        Assistant::Codex,
        Assistant::Antigravity,
        Assistant::Copilot,
        Assistant::Cursor,
        Assistant::Gemini,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Assistant::ClaudeCode => "Claude Code",
            Assistant::ClaudeApp => "Claude app",
            Assistant::Codex => "Codex",
            Assistant::Antigravity => "Antigravity",
            Assistant::Copilot => "GitHub Copilot",
            Assistant::Cursor => "Cursor",
            Assistant::Gemini => "Gemini CLI",
        }
    }

    /// The settings file, if the assistant is on this computer. The file itself may not exist yet.
    fn file(self, f: &Folders) -> Option<PathBuf> {
        let within = |dir: PathBuf, name: &str| dir.is_dir().then(|| dir.join(name));
        match self {
            Assistant::ClaudeCode => {
                if let Some(dir) = &f.claude {
                    return within(dir.clone(), ".claude.json");
                }
                let file = f.home.join(".claude.json");
                (file.is_file() || f.home.join(".claude").is_dir()).then_some(file)
            }
            Assistant::ClaudeApp => claude_app(f),
            Assistant::Codex => within(f.codex.clone().unwrap_or_else(|| f.home.join(".codex")), "config.toml"),
            Assistant::Antigravity => {
                let gemini = f.home.join(".gemini");
                let used = ["config", "antigravity", "antigravity-cli"].iter().any(|d| gemini.join(d).is_dir());
                used.then(|| gemini.join("config").join("mcp_config.json"))
            }
            Assistant::Copilot => within(f.home.join(".copilot"), "mcp-config.json"),
            Assistant::Cursor => within(f.home.join(".cursor"), "mcp.json"),
            // Antigravity shares the folder, so only the file tells that the CLI is in use.
            Assistant::Gemini => Some(f.home.join(".gemini").join("settings.json")).filter(|p| p.is_file()),
        }
    }

    fn entry(self, exe: &str) -> Map<String, Value> {
        let mut e = Map::new();
        if matches!(self, Assistant::ClaudeCode | Assistant::Copilot) {
            e.insert("type".into(), json!("stdio"));
        }
        e.insert("command".into(), json!(exe));
        e.insert("args".into(), json!(["mcp"]));
        if self == Assistant::Copilot {
            e.insert("tools".into(), json!(["*"]));
        }
        e
    }

    fn is_connected(self, text: &str, exe: &str) -> bool {
        let same = |command: Option<&str>| command.is_some_and(|c| c.eq_ignore_ascii_case(exe));
        if self == Assistant::Codex {
            let Ok(doc) = text.parse::<DocumentMut>() else { return false };
            let Some(e) = doc.get("mcp_servers").and_then(|s| s.get(NAME)) else { return false };
            let args =
                e.get("args").and_then(Item::as_array).is_some_and(|a| a.iter().any(|x| x.as_str() == Some("mcp")));
            return same(e.get("command").and_then(Item::as_str))
                && args
                && e.get("enabled").and_then(Item::as_bool) != Some(false);
        }
        let Ok(root) = serde_json::from_str::<Value>(text) else { return false };
        let e = &root["mcpServers"][NAME];
        same(e["command"].as_str()) && e["args"] == json!(["mcp"]) && e["disabled"] != json!(true)
    }

    /// The settings text with TaskDesk added or removed.
    fn changed(self, text: &str, exe: &str, on: bool) -> Result<String> {
        match (self, on) {
            (Assistant::Codex, _) => toml_change(text, exe, on),
            (_, true) => json_connect(text, self.entry(exe)),
            (_, false) => json_disconnect(text),
        }
        .ok_or_else(|| {
            Error::invalid(format!(
                "The settings file of {} could not be understood, so it was not changed. Use “Copy setup” and add TaskDesk there yourself.",
                self.title()
            ))
        })
    }
}

/// The Claude app has kept its settings in three places, depending on its version and installer.
fn claude_app(f: &Folders) -> Option<PathBuf> {
    const FILE: &str = "claude_desktop_config.json";
    let inside = |dir: &Path, rest: &str| -> Vec<PathBuf> {
        let entries = fs::read_dir(dir).into_iter().flatten().flatten();
        entries
            .filter(|e| e.file_name().to_string_lossy().to_ascii_lowercase().starts_with("claude_"))
            .map(|e| e.path().join(rest))
            .collect()
    };
    let mut dirs = inside(&f.local.join("Claude-Data"), "");
    dirs.extend(inside(&f.local.join("Packages"), "LocalCache\\Roaming\\Claude"));
    dirs.push(f.roaming.join("Claude"));
    let modified = |p: &PathBuf| fs::metadata(p).and_then(|m| m.modified()).ok();
    let files = dirs.iter().map(|d| d.join(FILE));
    let newest = files.filter(|p| p.is_file()).max_by_key(modified);
    newest.or_else(|| dirs.into_iter().find(|d| d.is_dir()).map(|d| d.join(FILE)))
}

fn exe() -> Result<String> {
    Ok(std::env::current_exe()?.display().to_string())
}

/// The assistants on this computer and whether each one starts this copy of TaskDesk.
pub fn list() -> Vec<Found> {
    let (Some(folders), Ok(exe)) = (Folders::get(), exe()) else { return Vec::new() };
    let found = Assistant::ALL.into_iter().filter_map(|a| Some((a, a.file(&folders)?)));
    found
        .map(|(assistant, file)| {
            let text = fs::read_to_string(file).unwrap_or_default();
            Found { assistant, connected: assistant.is_connected(without_bom(&text), &exe) }
        })
        .collect()
}

pub fn set(assistant: Assistant, on: bool) -> Result<()> {
    let missing = || Error::NotFound(format!("{} was not found on this computer.", assistant.title()));
    let file = Folders::get().and_then(|f| assistant.file(&f)).ok_or_else(missing)?;
    let exe = exe()?;
    edit(&file, |text| assistant.changed(text, &exe, on))
}

/// The entry most other assistants accept, for pasting into their settings.
pub fn setup_text() -> Result<String> {
    let v = json!({ "mcpServers": { NAME: { "command": exe()?, "args": ["mcp"] } } });
    serde_json::to_string_pretty(&v).map_err(|e| Error::invalid(e.to_string()))
}

fn without_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// Replaces a file in one step. If its program saves it at the same moment, the change is made
/// again on the new content instead of overwriting it.
fn edit(file: &Path, change: impl Fn(&str) -> Result<String>) -> Result<()> {
    // Follow a link to the real file, or replacing it would break the link.
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let read = || match fs::read(&file) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::from(e)),
    };
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".taskdesk-{}.tmp", std::process::id()));
    let temp = file.with_file_name(name);
    for _ in 0..5 {
        let old = read()?;
        let bytes = old.as_deref().unwrap_or_default();
        let text = std::str::from_utf8(bytes).map_err(|_| Error::invalid("The settings file is not UTF-8 text."))?;
        let body = without_bom(text);
        let new = change(body)?;
        if new == body {
            return Ok(());
        }
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let bom = &text[..text.len() - body.len()];
        let written = fs::File::create(&temp).and_then(|mut f| {
            f.write_all(bom.as_bytes())?;
            f.write_all(new.as_bytes())?;
            f.sync_all()
        });
        let replaced = written.map_err(Error::from).and_then(|()| {
            if read()? != old {
                return Ok(false);
            }
            if old.is_none() {
                fs::rename(&temp, &file)?;
            } else {
                // Keeps the permissions of the original file.
                let (to, from) = (HSTRING::from(file.as_path()), HSTRING::from(temp.as_path()));
                // SAFETY: both paths are null-terminated and outlive the call.
                unsafe { ReplaceFileW(&to, &from, None, REPLACE_FILE_FLAGS(0), None, None) }?;
            }
            Ok(true)
        });
        if !matches!(replaced, Ok(true)) {
            let _ = fs::remove_file(&temp);
        }
        if replaced? {
            return Ok(());
        }
    }
    Err(Error::System("The assistant keeps saving its settings. Close it and try again.".into()))
}

// JSON is edited in place, because writing the whole file again would change its layout.

struct Member {
    key: String,
    start: usize,
    value: (usize, usize),
}

fn skip_space(b: &[u8], mut i: usize) -> usize {
    while b.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

fn string_end(b: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    loop {
        match b.get(i)? {
            b'"' => return Some(i + 1),
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
}

fn value_end(b: &[u8], start: usize) -> Option<usize> {
    let (mut i, mut depth) = (start, 0usize);
    loop {
        match b.get(i)? {
            b'"' => i = string_end(b, i)?,
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth -= 1;
                i += 1;
            }
            _ => {
                i += 1;
                let ended = |c: &u8| c.is_ascii_whitespace() || matches!(c, b',' | b'}' | b']');
                if depth == 0 && b.get(i).is_none_or(ended) {
                    return Some(i);
                }
                continue;
            }
        }
        if depth == 0 {
            return Some(i);
        }
    }
}

/// The members of the object that starts at `start`. The text is known to be valid JSON.
fn members(text: &str, start: usize) -> Option<Vec<Member>> {
    let b = text.as_bytes();
    if b.get(start) != Some(&b'{') {
        return None;
    }
    let mut all = Vec::new();
    let mut i = skip_space(b, start + 1);
    while *b.get(i)? != b'}' {
        let end = string_end(b, i)?;
        let from = skip_space(b, skip_space(b, end) + 1);
        let to = value_end(b, from)?;
        all.push(Member { key: serde_json::from_str(&text[i..end]).ok()?, start: i, value: (from, to) });
        i = skip_space(b, to);
        if b.get(i) == Some(&b',') {
            i = skip_space(b, i + 1);
        }
    }
    Some(all)
}

/// Pretty text whose lines after the first start with `lead`, or one line if the file has no lines.
fn layout(v: &Value, lead: &str) -> String {
    if lead.contains('\n') { format!("{v:#}").replace('\n', lead) } else { v.to_string() }
}

/// Adds a member to the end of the object at `start`. `outer` is the space before the object's own line.
fn insert(text: &str, start: usize, outer: &str, key: &str, v: &Value) -> Option<String> {
    let all = members(text, start)?;
    let mut out = text.to_owned();
    if let (Some(first), Some(last)) = (all.first(), all.last()) {
        let lead = &text[start + 1..first.start];
        out.insert_str(last.value.1, &format!(",{lead}\"{key}\": {}", layout(v, lead)));
    } else {
        let end = value_end(text.as_bytes(), start)?;
        let lead = format!("{outer}  ");
        out.replace_range(start..end, &format!("{{{lead}\"{key}\": {}{outer}}}", layout(v, &lead)));
    }
    Some(out)
}

fn json_connect(text: &str, entry: Map<String, Value>) -> Option<String> {
    let text = if text.trim().is_empty() { "{}\n" } else { text };
    let mut expected: Value = serde_json::from_str(text).ok()?;
    let line = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let root = skip_space(text.as_bytes(), 0);
    let top = members(text, root)?;
    let servers = top.iter().rfind(|m| m.key == "mcpServers");
    let old = servers.map(|m| members(text, m.value.0)).map_or(Some(None), |m| m.map(Some))?;
    let old = old.unwrap_or_default().into_iter().rfind(|m| m.key == NAME);

    // Settings the user added to an earlier entry, such as approvals, are kept.
    let mut merged = match &expected["mcpServers"][NAME] {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    merged.remove("disabled");
    merged.extend(entry);
    let entry = Value::Object(merged);
    let new = match (servers, old) {
        (_, Some(m)) => {
            let before = text[..m.start].trim_end().len();
            let mut out = text.to_owned();
            out.replace_range(m.value.0..m.value.1, &layout(&entry, &text[before..m.start]));
            out
        }
        (Some(m), None) => {
            let before = text[..m.start].trim_end().len();
            insert(text, m.value.0, &text[before..m.start], NAME, &entry)?
        }
        (None, None) => insert(text, root, line, "mcpServers", &json!({ NAME: &entry }))?,
    };
    expected.as_object_mut()?.entry("mcpServers").or_insert_with(|| json!({}))[NAME] = entry;
    (serde_json::from_str::<Value>(&new).ok()? == expected).then_some(new)
}

fn json_disconnect(text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return Some(text.to_owned());
    }
    let mut expected: Value = serde_json::from_str(text).ok()?;
    let top = members(text, skip_space(text.as_bytes(), 0))?;
    let Some(servers) = top.iter().rfind(|m| m.key == "mcpServers") else { return Some(text.to_owned()) };
    let all = members(text, servers.value.0)?;
    let Some(i) = all.iter().rposition(|m| m.key == NAME) else { return Some(text.to_owned()) };
    let cut = match (i.checked_sub(1).map(|p| &all[p]), all.get(i + 1)) {
        (_, Some(next)) => all[i].start..next.start,
        (Some(previous), None) => previous.value.1..all[i].value.1,
        (None, None) => servers.value.0 + 1..servers.value.1 - 1,
    };
    let mut new = text.to_owned();
    new.replace_range(cut, "");
    expected["mcpServers"].as_object_mut()?.shift_remove(NAME);
    (serde_json::from_str::<Value>(&new).ok()? == expected).then_some(new)
}

fn toml_change(text: &str, exe: &str, on: bool) -> Option<String> {
    let mut doc = text.parse::<DocumentMut>().ok()?;
    if !on {
        let Some(servers) = doc.get_mut("mcp_servers") else { return Some(text.to_owned()) };
        servers.as_table_like_mut()?.remove(NAME)?;
        return Some(doc.to_string());
    }
    let servers = doc.entry("mcp_servers").or_insert_with(|| {
        let mut t = Table::new();
        t.set_implicit(true);
        Item::Table(t)
    });
    let entry = servers.as_table_mut()?.entry(NAME).or_insert_with(|| Item::Table(Table::new()));
    let entry = entry.as_table_like_mut()?;
    entry.insert("command", value(exe));
    entry.insert("args", value(toml_edit::Array::from_iter(["mcp"])));
    entry.remove("enabled");
    let new = doc.to_string();
    new.parse::<DocumentMut>().ok()?;
    Some(new)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Program Files\عربي\taskdesk.exe";

    fn round_trip(a: Assistant, text: &str) -> String {
        let on = a.changed(text, EXE, true).unwrap();
        assert!(a.is_connected(&on, EXE), "{on}");
        assert!(!a.is_connected(&on, r"C:\other\taskdesk.exe"));
        assert_eq!(a.changed(&on, EXE, true).unwrap(), on, "connecting twice changes nothing");
        let off = a.changed(&on, EXE, false).unwrap();
        assert!(!a.is_connected(&off, EXE));
        assert_eq!(a.changed(&off, EXE, false).unwrap_or(off.clone()), off);
        off
    }

    #[test]
    fn json_keeps_everything_else_as_written() {
        let text = "{\r\n\t\"cost\": 1.10e-7,  \"odd \\\" } key\": [ 1,2 , {\"a\":\"]\"} ],\r\n\t\"mcpServers\": {\r\n\t\t\"other\": { \"command\": \"x\", \"env\": {\"KEY\": \"s{e}cret\"} }\r\n\t},\r\n\t\"z\": null\r\n}\r\n";
        assert_eq!(round_trip(Assistant::ClaudeCode, text), text);
        let on = Assistant::ClaudeCode.changed(text, EXE, true).unwrap();
        let added = on.find("\"taskdesk\"").unwrap();
        assert!(
            on.starts_with(&text[..text.find("} }\r\n\t},").unwrap() + 3])
                && on.ends_with("\r\n\t},\r\n\t\"z\": null\r\n}\r\n")
        );
        assert!(on[..added].ends_with(",\r\n\t\t"));
    }

    #[test]
    fn json_starts_from_nothing_and_from_one_line() {
        for text in ["", "{}", "{ }", "{\"a\":1}", "{\"mcpServers\":{}}", "{\"mcpServers\":{\"a\":{}},\"b\":2}\n"] {
            for a in [Assistant::Cursor, Assistant::Copilot, Assistant::Antigravity] {
                let off: Value = serde_json::from_str(&round_trip(a, text)).unwrap();
                let mut start: Value = serde_json::from_str(if text.is_empty() { "{}" } else { text }).unwrap();
                start.as_object_mut().unwrap().entry("mcpServers").or_insert(json!({}));
                assert_eq!(off, start, "{text}");
            }
        }
        let text = Assistant::Cursor.changed("", r"C:\t.exe", true).unwrap();
        assert_eq!(
            text,
            "{\n  \"mcpServers\": {\n    \"taskdesk\": {\n      \"command\": \"C:\\\\t.exe\",\n      \"args\": [\n        \"mcp\"\n      ]\n    }\n  }\n}\n"
        );
    }

    #[test]
    fn json_updates_an_old_entry_and_keeps_its_extras() {
        let text = r#"{"mcpServers": {"b": 1, "taskdesk": {"command": "old.exe", "disabled": true, "alwaysAllow": ["list_tasks"]}, "c": 2}}"#;
        let on: Value = serde_json::from_str(&Assistant::Antigravity.changed(text, EXE, true).unwrap()).unwrap();
        assert_eq!(
            on,
            json!({"mcpServers": {"b": 1, "taskdesk": {"command": EXE, "alwaysAllow": ["list_tasks"], "args": ["mcp"]}, "c": 2}})
        );
        assert_eq!(round_trip(Assistant::Antigravity, text), r#"{"mcpServers": {"b": 1, "c": 2}}"#);
    }

    #[test]
    fn files_that_are_not_understood_are_refused() {
        for text in ["[1]", "{ // comment\n}", "{\"a\":1,}", "{\"mcpServers\": []}", "{\"mcpServers\": null}", "{"] {
            assert!(Assistant::Cursor.changed(text, EXE, true).is_err(), "{text}");
        }
        for text in ["a = ", "mcp_servers = 3", "mcp_servers = {}\n[x]"] {
            assert!(Assistant::Codex.changed(text, EXE, true).is_err(), "{text}");
        }
    }

    #[test]
    fn toml_keeps_everything_else_as_written() {
        let text = "# mine\nmodel = \"m\"   # why\n\n[mcp_servers.docs]\ncommand = \"npx\"\nargs = [ 'a' ]\n[mcp_servers.docs.env]\nKEY = \"v\"\n\n[projects.'c:\\work']\ntrust_level = \"trusted\"\n";
        assert_eq!(round_trip(Assistant::Codex, text), text);
        let on = Assistant::Codex.changed(text, EXE, true).unwrap();
        assert!(text.lines().all(|l| on.lines().any(|x| x == l)), "{on}");
        assert_eq!(on.lines().filter(|l| l.trim() == "[mcp_servers.taskdesk]").count(), 1);
        assert_eq!(round_trip(Assistant::Codex, "").trim(), "");
        let off = "[mcp_servers.taskdesk]\ncommand = 'old'\nenabled = false\n\n[mcp_servers.taskdesk.tools.undo]\napproval_mode = \"approve\"\n";
        let on = Assistant::Codex.changed(off, EXE, true).unwrap();
        assert!(Assistant::Codex.is_connected(&on, EXE) && on.contains("approval_mode") && !on.contains("enabled"));
    }

    #[test]
    fn a_file_saved_meanwhile_is_not_overwritten() {
        let dir = crate::store::testing::temp_dir();
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");
        fs::write(&file, "\u{feff}{\"a\":1}").unwrap();
        let first = std::cell::Cell::new(true);
        edit(&file, |t| {
            if first.replace(false) {
                fs::write(&file, "\u{feff}{\"a\":2}").unwrap();
            }
            Assistant::Cursor.changed(t, EXE, true)
        })
        .unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("\u{feff}{\"a\":2,") && Assistant::Cursor.is_connected(without_bom(&text), EXE));
        assert!(edit(&file, |_| Err(Error::invalid("no"))).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "no temporary file is left");
        fs::remove_dir_all(&dir).unwrap();
    }
}
