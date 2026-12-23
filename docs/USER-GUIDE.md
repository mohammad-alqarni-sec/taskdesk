# TaskDesk user guide

<img src="images/lang-en-on.svg" height="34" alt="English (current)"><a href="USER-GUIDE.ar.md"><img src="images/lang-ar-off.svg" height="34" alt="العربية"></a>

## Install

1. Extract the package to any folder.
2. Open PowerShell in that folder and run this command. It needs no administrator rights.

```powershell
powershell -ExecutionPolicy Bypass -File .\Install-TaskDesk.ps1 -AddToPath
```

The installer adds TaskDesk to the Start menu. `-AddToPath` lets terminals and assistants use the `taskdesk` command. You can also run `taskdesk.exe` directly without installing.

## The screen

| Part | What it does |
| --- | --- |
| Add task | Adds a task to To Do |
| Handle in the middle | Moves the whole board. Any empty part of the bar works too |
| Search | Searches tasks, the archive and the trash |
| Calendar | Shows the tasks of each day and adds a task to a day |
| Reminders | Shows what is overdue and what is coming up |
| Settings | All options and backups |
| Collapse | Folds the board into a bar with counters |

## Tasks

- **Add** with the button, with Enter, or by double-clicking an empty part of a column.
- **Edit** with a double-click or F2. Open all details with F4 or the right-click menu.
- **Move** by dragging to another column. Drag inside a column to change the order. Esc cancels the drag.
- **Finish** by clicking the circle. A second click returns the task to its previous column.
- **Delete** moves the task to the trash and shows an Undo button. To restore it later, open Search, then Trash.
- **Archiving** happens automatically seven full days after a task was last finished. Reopening the task cancels it.

## Shortcuts

| Shortcut | Action |
| --- | --- |
| Ctrl+Alt+T | Quick add from any app. You can change it in Settings |
| Enter | Add a task, or save the open field |
| Esc | Cancel |
| Arrow keys | Move between tasks |
| Ctrl+Left, Ctrl+Right | Move the task to the next column |
| Ctrl+Up, Ctrl+Down | Change its order |
| Space | Finish or reopen the task |
| F2 | Edit the title |
| F4 | Details |
| Delete | Move to the trash |
| Ctrl+Z | Undo |
| Ctrl+F | Search |
| Tab | Move between the buttons of the bar |

These keys work after you click the board. Quick add works everywhere.

## When the board shows

- **Desktop only** is the default. The board appears with the desktop and hides when you open an app. Five seconds later its window process ends to free memory, and a small monitor brings it back.
- **On top** keeps it above other programs. Clicks can pass through it. Turn that off from the TaskDesk icon near the clock.
- **Manual** closes TaskDesk completely when you leave the desktop. Open it from the Start menu. The global shortcut and notifications do not work in this mode.

The icon near the clock can show the board, open Settings and exit completely.

## Links

Link a file, a folder or a web address from the task menu. A link icon appears, and the link opens only when you click it. A linked program or script is never started. TaskDesk shows it in File Explorer instead. If a file was moved, use Relink in the details.

## AI assistants

In Settings, under AI assistants, one switch connects each assistant found on your computer. Restart the assistant afterwards. Details are in [AI integration](AI-INTEGRATION.md).

## Your data

Everything is on your computer in this folder. Nothing is sent to the internet.

`%LOCALAPPDATA%\TaskDesk`

- One automatic backup a day when something changed. The last seven are kept.
- Manual backup and restore are in Settings, under Data. A safety backup is made before every restore or import.
- If the database is damaged, TaskDesk offers the latest good backup at start and keeps the damaged file.

## Remove

```powershell
powershell -ExecutionPolicy Bypass -File .\Install-TaskDesk.ps1 -Uninstall
```

Your tasks stay in their folder. Delete it yourself if you no longer need them.
