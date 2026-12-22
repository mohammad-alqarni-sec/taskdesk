# TaskDesk command line

The same `taskdesk.exe` is the widget and the command line. Commands work while the widget is
closed; an open widget refreshes as soon as a change is saved. Nothing is sent over a network.

```powershell
taskdesk add "Organize files" --source codex --json
taskdesk list --json
taskdesk link 12 --path "C:\Users\Public\Documents"
taskdesk move 12 in-progress
taskdesk finish 12
taskdesk archive --list
taskdesk summary --week --json
```

## Tasks

| Command | Effect |
| --- | --- |
| `add <title>` | Adds a task. Options: `--notes`, `--project`, `--status`, `--priority low\|normal\|high`, `--pin`, `--due`, `--reminder`, `--path`, `--url`, `--allow-duplicate` |
| `list` | Active tasks in display order. Options: `--status`, `--project`, `--archived`, `--trash`, `--all` (active and archived) |
| `search <words>` | Active and archived tasks containing every word in the title, notes, project or links. Arabic letter variants match each other |
| `get <id>` | One task with notes and links |
| `edit <id> [title]` | Changes only the given fields: `--title`, `--notes`, `--project`, `--priority`, `--pin`, `--unpin`, `--due DATE\|none`, `--reminder DATE\|none` |
| `move <id> <status>` | `todo`, `in-progress` or `finish`. `--index N` chooses the place; 0 is the top |
| `reorder <id> <index>` | New place inside the same column |
| `start <id>` | Same as `move <id> in-progress` |
| `finish <id>` / `reopen <id>` | Completes a task / returns it to the column it came from |
| `link <id>` | `--path` (file or folder) or `--url`, optional `--label`. Nothing is opened. Network (UNC) paths are refused |
| `unlink <id> <link-id>` | Removes a link, not the file |
| `archive <id>` / `archive --list` | Archives a task / lists the archive |
| `restore <id>` | Brings a task back from the archive or trash. `--to todo\|in-progress` |
| `delete <id>` | Moves a task to the trash |
| `history <id>` | What happened to a task and who did it |
| `undo` | Reverts the latest change made by the same source within the last 24 hours |
| `summary` | `--week` (default), `--month` or `--days N` |

Tasks can be deleted permanently only in the window (Search, Trash). `purge` always answers with
exit code 5.

## Data and application

| Command | Effect |
| --- | --- |
| `export [--output FILE]` | All tasks, history and settings as JSON. An existing file is never replaced |
| `import <file>` | `--on-conflict skip` (default), `overwrite` or `newest`; `--dry-run` only reports. A safety backup is made first |
| `apply <file\|->` | Runs a JSON array of operations in order and stops at the first failure |
| `backup` / `backup --list` | Makes / lists local backups |
| `open` / `exit` | Shows TaskDesk / ends every TaskDesk process |
| `mcp` | Model Context Protocol over standard input and output, see [AI integration](AI-INTEGRATION.md) |
| `version`, `help` | |

A batch uses the operation names of the MCP tools:

```json
[
  { "op": "add_task", "title": "شراء البقالة", "project": "المنزل" },
  { "op": "move_task", "id": 12, "status": "in-progress" }
]
```

Each operation is saved on its own. Operations completed before a failure stay saved, and the reply
lists every result.

## Options for every command

| Option | Meaning |
| --- | --- |
| `--json` | One JSON object on standard output, also for errors |
| `--ascii` | JSON with other characters escaped, for consoles without UTF-8. Implies `--json` |
| `--source NAME` | Stored in the task and its history, for example `claude-code`. `user` and `system` are refused |
| `--if-version N` | Refuses the change when the task is no longer at version N |
| `--` | Everything after it is text, even if it starts with `--` |

Dates are `YYYY-MM-DD` or `"YYYY-MM-DD HH:MM"` in local time, or ISO 8601 with a zone. JSON output
uses UTC.

## Replies

```json
{"task":{"id":12,"title":"Organize files","status":"todo","version":3,"…":"…"},"ok":true}
{"ok":false,"error":{"code":"conflict","message":"…","id":12,"version":4}}
```

| Exit code | `error.code` | Meaning |
| --- | --- | --- |
| 0 | | Done |
| 1 | `system` | Windows refused something |
| 2 | `usage` | Wrong command or option |
| 3 | `not_found` | No such task, link or backup |
| 4 | `conflict` | The version changed, or an unfinished task already has this title |
| 5 | `confirmation_required` | Only the user may do this, in the window |
| 6 | `invalid` | A value was refused |
| 7 | `storage`, `io` | The database or a file could not be read or written |

## Arabic text in PowerShell

Arguments are Unicode in every shell. TaskDesk writes UTF-8. Windows PowerShell 5.1 decodes captured
output with the console code page, so set it once per session or use `--ascii`:

```powershell
[Console]::OutputEncoding = [Text.UTF8Encoding]::new()
taskdesk list --json | ConvertFrom-Json
```

## Environment

`TASKDESK_DATA_DIR` selects another data folder. A different folder is a separate installation with
its own widget, which is useful for tests. The default is `%LOCALAPPDATA%\TaskDesk`.
