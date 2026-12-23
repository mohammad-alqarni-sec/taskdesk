<div align="center">

<img src="assets/taskdesk-icon.png" width="128" alt="TaskDesk icon">

# TaskDesk

A light task board that lives on your Windows desktop.

<img src="docs/images/lang-en-on.svg" height="34" alt="English (current)"><a href="README.ar.md"><img src="docs/images/lang-ar-off.svg" height="34" alt="العربية"></a>

[![Build](https://github.com/mohammad-alqarni-sec/taskdesk/actions/workflows/build.yml/badge.svg)](https://github.com/mohammad-alqarni-sec/taskdesk/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/mohammad-alqarni-sec/taskdesk?color=2F81F7)](https://github.com/mohammad-alqarni-sec/taskdesk/releases/latest)
![Windows 11](https://img.shields.io/badge/Windows-11-0078D4)
[![License: MIT](https://img.shields.io/badge/License-MIT-78B47C)](LICENSE)

</div>

![The TaskDesk board with To Do, In Progress and Finish columns](docs/images/board.png)

TaskDesk shows your tasks when you see the desktop and gets out of the way when you open an app. It is one native program of about 3 MB, written in Rust. Your tasks stay on your computer: no account, no cloud, no telemetry.

## Install

1. Download `TaskDesk-0.2.0-win-x64.zip` from the [latest release](https://github.com/mohammad-alqarni-sec/taskdesk/releases/latest) and extract it.
2. Open PowerShell in that folder and run:

```powershell
powershell -ExecutionPolicy Bypass -File .\Install-TaskDesk.ps1 -AddToPath
```

It installs for your user only and needs no administrator rights. You can also run `taskdesk.exe` directly without installing.

> [!NOTE]
> The program is not signed yet, so Windows SmartScreen may warn you the first time. You can compare the file with `SHA256SUMS.txt` in the release.

## What it does

- **Three columns.** Drag tasks between To Do, In Progress and Finish, or use the keyboard.
- **Quick add from anywhere** with `Ctrl+Alt+T`.
- **Due dates, reminders and a calendar**, with Windows notifications.
- **Links** to a file, a folder or a web page on any task.
- **Search** across tasks, the archive and the trash.
- **Arabic and English tasks.** The interface is in English, and Arabic text reads in its correct order.
- **Undo and automatic backups**, with a copy kept for each of the last seven days that had changes.
- **AI assistants in one click.** Settings connects Claude Code, the Claude app, Codex, Antigravity, GitHub Copilot, Cursor and Gemini CLI. Others can use the copied setup.
- **Command line and MCP** for scripts and any other assistant.

![Dragging a task to another column](docs/images/drag.png)

<table>
<tr>
<td width="50%"><img src="docs/images/calendar.png" alt="Calendar panel"></td>
<td width="50%"><img src="docs/images/details.png" alt="Task details panel"></td>
</tr>
<tr>
<td><img src="docs/images/search.png" alt="Search panel"></td>
<td><img src="docs/images/settings.png" alt="Settings panel"></td>
</tr>
</table>

## When it shows

| Mode | Behaviour |
| --- | --- |
| Desktop only (default) | Appears with the desktop and hides when you open an app |
| On top | Stays above other windows. Clicks can pass through it |
| Manual | Closes completely when you leave the desktop |

It also collapses to a small bar with counters.

<img src="docs/images/collapsed.png" width="560" alt="TaskDesk collapsed to a small bar">

## Light on memory

| Measured on Windows 11 | Result |
| --- | --- |
| Private memory while visible | 9.3 MiB |
| Private memory while hidden | 1.6 MiB |
| CPU while idle | 0.0 % |
| Program size | 2.9 MiB |

By default the window process ends five seconds after it hides, and a small monitor brings it back. That return took about 1.4 seconds on a busy computer. A longer timeout in Settings keeps it instant.

## Command line and AI assistants

```powershell
taskdesk add "Organize files" --due 2027-01-15
taskdesk list --json
taskdesk finish 12
taskdesk summary --week
```

To connect an assistant, open Settings and turn on its switch under AI assistants, then restart it. It starts `taskdesk mcp`, a local MCP server, when it needs it. Assistants cannot delete a task permanently or change tasks in your name.

## Privacy

Everything is stored in `%LOCALAPPDATA%\TaskDesk`. TaskDesk opens no network connection. If you connect a cloud assistant, that assistant sends the tasks it reads to its own provider.

## Good to know

- Tested on Windows 11 with one screen. Several screens were tested by simulation only, and Windows 10 has not been tested.
- There is no sync between computers. Use export and import to move your tasks.

## Documentation

| Guide | Contents |
| --- | --- |
| [User guide](docs/USER-GUIDE.md) | Screen, shortcuts, backups and removal |
| [Command line](docs/CLI.md) | Every command, option and exit code |
| [AI integration](docs/AI-INTEGRATION.md) | Setup for assistants |
| [Architecture](docs/ARCHITECTURE.md) | How it is built |

## Build from source

You need stable Rust with the MSVC tools and the Windows SDK.

```powershell
cargo build --release
```

```powershell
cargo test
```

## License

[MIT](LICENSE). Bundled components are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
