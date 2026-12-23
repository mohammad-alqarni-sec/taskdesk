# Architecture

One native executable, no runtime dependencies beyond Windows itself. SQLite is compiled in.

## Processes

| Role | Started by | Lives | Loads |
| --- | --- | --- | --- |
| Monitor | the user or Windows sign-in | until Exit | user32, shell, SQLite for short reads |
| UI | the monitor, when the desktop shows | until hidden for 5 s (configurable), low memory, lock or sleep | Direct2D, DirectWrite |
| Quick add | the global shortcut | until Enter, Esc or a click elsewhere | one EDIT control |
| CLI / MCP | the caller | one command / one client session | SQLite |

In manual mode the UI runs without a monitor and exits when the desktop is left.

Processes find each other by window class (`TaskDesk.Monitor`, `TaskDesk.Widget`, `TaskDesk.QuickAdd`)
and a named mutex per role and session. They exchange plain window messages that carry no task data.
After a message the receiver reads the database, which is the only source of truth. There is no
socket, pipe, service or shared memory.

```text
 desktop / tray / Ctrl+Alt+T            taskdesk add …   taskdesk mcp
            |                                   \            /
        Monitor --- start, show, hide, exit      \          /   DATA_CHANGED
            |                                     v        v
            +------------> UI <-------------- %LOCALAPPDATA%\TaskDesk\taskdesk.db
```

## Modules

| Path | Responsibility |
| --- | --- |
| `src/core` | Tasks, status rules, link validation, text direction, time. No Windows windows, no storage |
| `src/store` | SQLite: schema and migrations, task operations, undo, settings, backup, export and import |
| `src/assistants.rs` | Adds or removes the TaskDesk entry in the settings files of AI assistants, in place and only on request |
| `src/platform` | Win32 wrappers: desktop detection, IPC, shortcut parsing, shell dialogs, monitors |
| `src/monitor.rs` | Resident process |
| `src/ui` | Widget: `layout` (pure geometry), `widget` (drawing and mouse), `flyout` and `views` (panels), `actions` (what each command does), `gfx`, `shadow`, `icons`, `edit` |
| `src/cli` | `ops` (operations with JSON arguments), command line, MCP |

The UI, the CLI and MCP call the same `Store` methods, so a rule exists once.

## Waiting instead of polling

The monitor sleeps in `MsgWaitForMultipleObjects` and wakes for:

- `SetWinEventHook` foreground and minimise events, to decide whether the desktop is what the user sees;
- window messages: tray, shortcut, session lock, suspend, display change, `TaskbarCreated`;
- the low-memory and high-memory notification handles, and the UI process handle;
- one timer each for the UI timeout and the next reminder, only while there is something to wait for.

An application can hold the foreground while its window is minimised, or a moment before it appears.
The monitor therefore looks again shortly after such an event, a few times at most, with a timer
that then stops.

When memory is short, a hidden UI ends at once. A visible one first releases its caches and ends if
the shortage lasts ten seconds. It returns when Windows reports free memory. A board the user opens
during the shortage stays until it is hidden.

The names and contents of other applications are not read or stored. Only window classes and
rectangles are examined, to tell the desktop from an application.

## Drawing

The widget is one layered window that covers the toolbar and three panels. Direct2D draws into a
memory bitmap that exists only while drawing, and `UpdateLayeredWindow` hands it to Windows. Pixels
with zero alpha let clicks through to the desktop. Shadows are in a second window behind it that
never takes a click. Nothing is redrawn unless something changed.
Windows keeps the picture of a hidden window, so an unchanged board returns without drawing.

`UpdateLayeredWindow` is used rather than DirectComposition because it needs no GPU device in the
process, which is the largest avoidable part of the memory budget.

Every task is aligned to the left with its circle at the right. Only the reading order follows the
task: its first strong character decides, and DirectWrite applies the Unicode bidirectional
algorithm. The stored text is never rearranged.

## Test seams

`src/platform/test_mode.rs` acts only when `TASKDESK_TEST` is set, and only for that data folder. It
replaces the memory notifications with named events, reads screens from `test-screens.json`, and
logs why processes ended to `test-log.txt`. Everything after those inputs is the normal program.

## Data

Folder `%LOCALAPPDATA%\TaskDesk`: `taskdesk.db` (with `-wal` and `-shm` while in use), `backups\`,
and `last-crash.txt` if a window process ever failed.

| Table | Notes |
| --- | --- |
| `tasks` | Ids are never reused. `version` rises with each change. `archived_at` and `deleted_at` are independent of `status` |
| `links` | File, folder or web address |
| `events` | Append-only history. Holds the previous state needed for undo |
| `settings` | One row per setting |

- Each operation is one `IMMEDIATE` transaction, so two writers queue up instead of overwriting.
- A caller may pass the version it read. A mismatch is a conflict, and nothing is written.
- Archiving is due exactly 168 hours after `completed_at`. It is applied when tasks are read, on
  resume, and by one timer for the nearest due time while the widget is visible.
- `PRAGMA user_version` holds the schema version. Migrations run in one transaction. A database from
  a newer TaskDesk is refused rather than changed.
- An automatic backup is made at most once a day after a change with the SQLite backup API, and
  checked before older ones are removed. Seven are kept, separately for automatic, manual and safety
  backups. Restoring or importing makes a safety backup first.

## Safety

- Links accept `http`, `https` and local paths. Programs and scripts can be linked but are only shown
  in their folder, never started. Links open only after a click.
- Settings files of assistants belong to other programs. Only the TaskDesk entry is edited, the result is
  compared with the original before it replaces the file, and a file that cannot be parsed is refused.
- An imported file is fully validated before the first write.
- Assistants cannot delete permanently, and cannot sign their changes as the user.
- No administrator rights, network access, telemetry or automatic updates.
- `unsafe` is limited to Win32, COM and GDI calls. Each block states why it is sound.
