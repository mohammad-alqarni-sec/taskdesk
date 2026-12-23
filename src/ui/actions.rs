//! Everything the user can ask for, whether from a menu, a key, a flyout or the board, and the
//! modal work (menus, dialogs) that must run while the application state is not borrowed.

use super::flyout::{Kind, View};
use super::{App, Editing, enter};
use crate::assistants::{self, Assistant};
use crate::core::{Error, Link, LinkKind, NewTask, Patch, Priority, Status, links, time};
use crate::platform::{ipc, shell, win};
use crate::store::{Settings, backup, data_dir, settings::Mode, transfer};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    Autostart,
    Locked,
    Snap,
    Focus,
    LowMemory,
    Reminders,
    ClickThrough,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Knob {
    Width,
    Opacity,
    Font,
    Rows,
    Delay,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    // Tasks
    Add(Status),
    EditTitle(i64),
    Details(i64),
    Move(i64, Status),
    Shift(i64, i32),
    Toggle(i64),
    Pin(i64),
    Priority(i64, Priority),
    Attach(i64, LinkKind),
    OpenLinks(i64),
    OpenLink(i64, i64),
    Relink(i64, i64),
    RemoveLink(i64, i64),
    Archive(i64),
    Restore(i64),
    Delete(i64),
    AskPurge(Vec<i64>),
    Purge(Vec<i64>),
    Undo,
    Reveal(i64),
    // Flyouts
    CloseFlyout,
    Filter(u8),
    Month(i32),
    ThisMonth,
    Day(i32, u32, u32),
    AddOnDay,
    Snooze(i64),
    ClearReminder(i64),
    // Details form
    FormPriority(Priority),
    FormPin,
    FormDue(Option<i64>),
    FormRemind(Option<i64>),
    FormAddUrl,
    FormSave,
    // Settings
    Mode(Mode),
    Flag(Flag),
    Step(Knob, i32),
    RecordHotkey,
    ResetPosition,
    Unlock,
    Connect(Assistant, bool),
    ConnectAll,
    CopySetup,
    BackupNow,
    ShowBackups,
    AskRestoreBackup(PathBuf),
    RestoreBackup(PathBuf),
    Export,
    Import,
    ApplyImport(PathBuf, transfer::OnConflict),
    OpenDataFolder,
    ExitAll,
}

pub enum Item {
    Entry { label: String, act: Act, checked: bool, enabled: bool },
    Sub(String, Vec<Item>),
    Line,
}

fn item(label: &str, act: Act) -> Item {
    Item::Entry { label: label.to_owned(), act, checked: false, enabled: true }
}

fn check(label: &str, act: Act, checked: bool) -> Item {
    Item::Entry { label: label.to_owned(), act, checked, enabled: true }
}

/// Work that runs its own message loop, or destroys a window that may be on the call stack.
pub enum Effect {
    Menu(Vec<Item>, POINT),
    Message(String),
    /// Yes performs the action.
    Confirm(String, Act),
    PickLink(i64, LinkKind),
    PickNewTarget(i64, i64),
    OpenLink(i64, Link),
    ExportDialog,
    ImportDialog,
    Destroy(isize),
}

/// Counts a modal section so that focus changes inside it do not close anything.
fn modal<R>(f: impl FnOnce(HWND) -> R) -> Option<R> {
    let owner = enter(|a| {
        a.modal += 1;
        a.hide_tip();
        a.flyout.as_ref().map_or(a.hwnd, |f| f.hwnd)
    })?;
    let result = f(owner);
    enter(|a| a.modal -= 1);
    Some(result)
}

fn fail(e: &Error) {
    let text = e.to_string();
    modal(|owner| shell::message(Some(owner), &text, MB_OK | MB_ICONWARNING));
}

impl Effect {
    pub fn run(self) {
        match self {
            Effect::Menu(items, at) => {
                if let Some(Some(act)) = modal(|owner| show_menu(owner, &items, at)) {
                    enter(|a| a.perform(act));
                }
            }
            Effect::Message(text) => {
                modal(|owner| shell::message(Some(owner), &text, MB_OK | MB_ICONWARNING));
            }
            Effect::Confirm(text, act) => {
                let answer = modal(|o| shell::message(Some(o), &text, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2));
                if answer == Some(IDYES) {
                    enter(|a| a.perform(act));
                }
            }
            Effect::PickLink(id, kind) => {
                let (what, title) = match kind {
                    LinkKind::Folder => (shell::Pick::Folder, "Attach a folder"),
                    _ => (shell::Pick::File, "Attach a file"),
                };
                match modal(|o| shell::pick(o, what, title)) {
                    Some(Ok(Some(path))) => {
                        enter(|a| a.attach(id, kind, &path.to_string_lossy()));
                    }
                    Some(Err(e)) => fail(&e),
                    _ => {}
                }
            }
            Effect::PickNewTarget(id, link) => {
                let kind = enter(|a| a.store.get(id).ok()?.links.into_iter().find(|l| l.id == link).map(|l| l.kind));
                let what =
                    if kind.flatten() == Some(LinkKind::Folder) { shell::Pick::Folder } else { shell::Pick::File };
                match modal(|o| shell::pick(o, what, "Choose the new location")) {
                    Some(Ok(Some(path))) => {
                        enter(|a| {
                            let r = a.store.relink(id, link, &path.to_string_lossy());
                            a.settle(r);
                        });
                    }
                    Some(Err(e)) => fail(&e),
                    _ => {}
                }
            }
            Effect::OpenLink(id, link) => match modal(|o| shell::open_link(o, &link)) {
                Some(Err(Error::NotFound(text))) => {
                    let text = format!("{text}\n\nChoose its new location?");
                    let answer = modal(|o| shell::message(Some(o), &text, MB_YESNO | MB_ICONWARNING));
                    if answer == Some(IDYES) {
                        Effect::PickNewTarget(id, link.id).run();
                    }
                }
                Some(Err(e)) => fail(&e),
                _ => {}
            },
            Effect::ExportDialog => {
                let today = time::editable(time::now_ms());
                let name = format!("taskdesk-{}.json", today.split(' ').next().unwrap_or_default());
                match modal(|o| shell::pick(o, shell::Pick::SaveJson(&name), "Export tasks")) {
                    Some(Ok(Some(path))) => {
                        enter(|a| a.export_to(&path));
                    }
                    Some(Err(e)) => fail(&e),
                    _ => {}
                }
            }
            Effect::ImportDialog => match modal(|o| shell::pick(o, shell::Pick::OpenJson, "Import tasks")) {
                Some(Ok(Some(path))) => preview_import(path),
                Some(Err(e)) => fail(&e),
                _ => {}
            },
            Effect::Destroy(hwnd) => {
                // SAFETY: a window of this thread that no longer has an owner in the state.
                let _ = unsafe { DestroyWindow(HWND(hwnd as *mut _)) };
            }
        }
    }
}

fn read_export(path: &Path) -> crate::core::Result<transfer::Export> {
    transfer::parse(&std::fs::read_to_string(path)?)
}

/// Shows what an import would change and asks how to treat conflicts.
fn preview_import(path: PathBuf) {
    use transfer::OnConflict::{Overwrite, Skip};
    let preview = enter(|a| read_export(&path).and_then(|e| a.store.import(&e, Overwrite, false)));
    let r = match preview {
        Some(Ok(r)) => r,
        Some(Err(e)) => return fail(&e),
        None => return,
    };
    let head = format!(
        "New tasks: {}\nAlready here and identical: {}\nDifferent from yours: {}",
        r.new, r.unchanged, r.conflicts
    );
    let choice = if r.conflicts > 0 {
        let names = r.conflict_titles.iter().take(5).map(|t| format!("  • {t}")).collect::<Vec<_>>().join("\n");
        let text = format!(
            "{head}\n\n{names}\n\nReplace your versions of these tasks?\n\nYes: replace them\nNo: keep yours and add only new tasks\n\nA backup is saved first."
        );
        modal(|o| shell::message(Some(o), &text, MB_YESNOCANCEL | MB_ICONQUESTION | MB_DEFBUTTON2))
    } else if r.new == 0 {
        modal(|o| {
            shell::message(Some(o), &format!("{head}\n\nThere is nothing to import."), MB_OK | MB_ICONINFORMATION)
        });
        return;
    } else {
        modal(|o| shell::message(Some(o), &format!("{head}\n\nImport the new tasks?"), MB_OKCANCEL | MB_ICONQUESTION))
    };
    let mode = match choice {
        Some(IDYES) => Overwrite,
        Some(IDNO | IDOK) => Skip,
        _ => return,
    };
    enter(|a| a.perform(Act::ApplyImport(path, mode)));
}

fn build_menu(items: &[Item], acts: &mut Vec<Act>) -> windows::core::Result<HMENU> {
    // SAFETY: a submenu is owned by its parent, and the root is destroyed by `show_menu`.
    unsafe {
        let menu = CreatePopupMenu()?;
        for i in items {
            match i {
                Item::Line => AppendMenuW(menu, MF_SEPARATOR, 0, None)?,
                Item::Sub(label, items) => {
                    let sub = build_menu(items, acts)?;
                    AppendMenuW(menu, MF_POPUP, sub.0 as usize, &HSTRING::from(label))?;
                }
                Item::Entry { label, act, checked, enabled } => {
                    acts.push(act.clone());
                    let mut flags = MF_STRING;
                    if *checked {
                        flags |= MF_CHECKED;
                    }
                    if !enabled {
                        flags |= MF_GRAYED;
                    }
                    AppendMenuW(menu, flags, acts.len(), &HSTRING::from(label))?;
                }
            }
        }
        Ok(menu)
    }
}

fn show_menu(owner: HWND, items: &[Item], at: POINT) -> Option<Act> {
    let mut acts = Vec::new();
    let menu = build_menu(items, &mut acts).ok()?;
    // SAFETY: the menu is destroyed after use; the owner belongs to this thread.
    let id = unsafe {
        let _ = SetForegroundWindow(owner);
        let id = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON).0, at.x, at.y, owner, None);
        let _ = DestroyMenu(menu);
        id.0
    };
    usize::try_from(id - 1).ok().and_then(|i| acts.get(i).cloned())
}

/// Text for a menu entry: `&` would otherwise underline the next letter.
fn menu_text(text: &str) -> String {
    let short: String = text.chars().take(40).collect();
    let dots = if short.len() < text.len() { "…" } else { "" };
    format!("{}{dots}", short.replace('&', "&&"))
}

impl App {
    pub fn task_menu(&mut self, id: i64, at: POINT) {
        let Some(t) = self.task(id).cloned() else { return };
        let mut items = Vec::new();
        for l in t.links.iter().take(8) {
            items.push(item(&format!("Open {}", menu_text(&l.label)), Act::OpenLink(id, l.id)));
        }
        if !items.is_empty() {
            items.push(Item::Line);
        }
        items.push(item("Edit title\tF2", Act::EditTitle(id)));
        items.push(item("Details\tF4", Act::Details(id)));
        items.push(Item::Line);
        let moves = Status::ALL.into_iter().map(|s| Item::Entry {
            label: s.title().into(),
            act: Act::Move(id, s),
            checked: s == t.status,
            enabled: s != t.status,
        });
        items.push(Item::Sub("Move to".into(), moves.collect()));
        items.push(item("Move up\tCtrl+Up", Act::Shift(id, -1)));
        items.push(item("Move down\tCtrl+Down", Act::Shift(id, 1)));
        items.push(Item::Line);
        items.push(check("Pinned", Act::Pin(id), t.pinned));
        let levels = Priority::ALL.into_iter().rev().map(|p| check(p.title(), Act::Priority(id, p), p == t.priority));
        items.push(Item::Sub("Priority".into(), levels.collect()));
        items.push(Item::Sub(
            "Attach".into(),
            vec![
                item("File…", Act::Attach(id, LinkKind::File)),
                item("Folder…", Act::Attach(id, LinkKind::Folder)),
                item("Web link…", Act::Attach(id, LinkKind::Url)),
            ],
        ));
        items.push(Item::Line);
        items.push(item("Archive", Act::Archive(id)));
        items.push(item("Delete\tDel", Act::Delete(id)));
        self.effects.push_back(Effect::Menu(items, at));
    }

    pub fn board_menu(&mut self, at: POINT) {
        let s = &self.settings;
        let items = vec![
            item("Add task\tEnter", Act::Add(Status::Todo)),
            item("Undo\tCtrl+Z", Act::Undo),
            Item::Line,
            check("Focus on In Progress", Act::Flag(Flag::Focus), s.focus),
            check("Lock position", Act::Flag(Flag::Locked), s.locked),
            check(
                "Always on top",
                Act::Mode(if s.mode == Mode::OnTop { Mode::Desktop } else { Mode::OnTop }),
                s.mode == Mode::OnTop,
            ),
            Item::Line,
            item("Exit TaskDesk", Act::ExitAll),
        ];
        self.effects.push_back(Effect::Menu(items, at));
    }

    fn version(&self, id: i64) -> Option<i64> {
        self.task(id).map(|t| t.version)
    }

    pub fn attach(&mut self, id: i64, kind: LinkKind, target: &str) {
        let r = self.store.add_link(id, kind, "", target, None);
        match r {
            // The wording for a duplicate link is more useful than "changed elsewhere".
            Err(e @ Error::Conflict { .. }) => self.fail(&e),
            r => drop(self.settle(r)),
        }
    }

    fn edit(&mut self, id: i64, patch: &Patch) {
        let v = self.version(id);
        let r = self.store.edit(id, patch, v);
        self.settle(r);
    }

    fn export_to(&mut self, path: &Path) {
        let written = self.store.export().and_then(|e| {
            let count = e.tasks.len();
            let text = serde_json::to_string_pretty(&e).map_err(|e| Error::invalid(e.to_string()))?;
            std::fs::write(path, text)?;
            Ok(count)
        });
        match written {
            Ok(n) => self.say(&format!("Exported {n} tasks"), None),
            Err(e) => self.fail(&e),
        }
    }

    pub fn perform(&mut self, act: Act) {
        match act {
            Act::Add(s) => self.start_editor(Editing { task: None, column: s }, "", true),
            Act::EditTitle(id) => self.start_title_edit(id),
            Act::Details(id) => self.open_details(id),
            Act::Move(id, to) => {
                let index = (to == Status::Finish).then_some(0);
                let v = self.version(id);
                let r = self.store.move_to(id, to, index, v);
                if self.settle(r).is_some() {
                    self.reveal(id);
                }
            }
            Act::Shift(id, step) => {
                let Some(status) = self.task(id).map(|t| t.status) else { return };
                let Some(i) = self.column(status).position(|t| t.id == id) else { return };
                let to = i as i64 + i64::from(step);
                if to >= 0 && (to as usize) < self.column(status).count() {
                    let r = self.store.move_to(id, status, Some(to as usize), None);
                    if self.settle(r).is_some() {
                        self.reveal(id);
                    }
                }
            }
            Act::Toggle(id) => {
                let Some(t) = self.task(id) else { return };
                let (done, v) = (t.status == Status::Finish, Some(t.version));
                let r = if done { self.store.reopen(id, v) } else { self.store.finish(id, v) };
                self.settle(r);
            }
            Act::Pin(id) => {
                let Some(pinned) = self.task(id).map(|t| !t.pinned) else { return };
                self.edit(id, &Patch { pinned: Some(pinned), ..Default::default() });
            }
            Act::Priority(id, p) => self.edit(id, &Patch { priority: Some(p), ..Default::default() }),
            Act::Attach(id, LinkKind::Url) => {
                self.open_details(id);
                self.focus_field(super::flyout::Field::Url);
            }
            Act::Attach(id, kind) => {
                self.save_details();
                self.effects.push_back(Effect::PickLink(id, kind));
            }
            Act::OpenLinks(id) => {
                let Some(t) = self.task(id).cloned() else { return };
                match t.links.as_slice() {
                    [] => {}
                    [one] => self.effects.push_back(Effect::OpenLink(id, one.clone())),
                    many => {
                        let items = many.iter().map(|l| item(&menu_text(&l.label), Act::OpenLink(id, l.id))).collect();
                        let mut at = POINT::default();
                        // SAFETY: `at` is live for the call.
                        let _ = unsafe { GetCursorPos(&mut at) };
                        self.effects.push_back(Effect::Menu(items, at));
                    }
                }
            }
            Act::OpenLink(id, link) => {
                let found = self.store.get(id).map(|t| t.links.into_iter().find(|l| l.id == link));
                if let Ok(Some(l)) = found {
                    self.effects.push_back(Effect::OpenLink(id, l));
                }
            }
            Act::Relink(id, link) => {
                self.save_details();
                self.effects.push_back(Effect::PickNewTarget(id, link));
            }
            Act::RemoveLink(id, link) => {
                self.save_details();
                let r = self.store.remove_link(id, link, None);
                self.settle(r);
            }
            Act::Archive(id) => {
                let v = self.version(id);
                let r = self.store.archive(id, v);
                if self.settle(r).is_some() {
                    self.say("Task archived", Some(("Undo", Act::Undo)));
                }
            }
            Act::Restore(id) => {
                let r = self.store.restore(id, None, None);
                if let Some(t) = self.settle(r)
                    && t.is_active()
                {
                    self.say(&format!("Restored to {}", t.status.title()), None);
                }
            }
            Act::Delete(id) => {
                let v = self.version(id);
                let r = self.store.delete(id, v);
                if self.settle(r).is_some() {
                    self.say("Moved to trash", Some(("Undo", Act::Undo)));
                }
            }
            Act::AskPurge(ids) => {
                let text = match ids.as_slice() {
                    [] => return,
                    [id] => {
                        let title = self.store.get(*id).map(|t| t.title).unwrap_or_default();
                        format!(
                            "Delete “{title}” permanently?\n\nIts notes, links and history are deleted too. This cannot be undone."
                        )
                    }
                    many => format!(
                        "Delete all {} tasks in the trash permanently?\n\nTheir notes, links and history are deleted too. This cannot be undone.",
                        many.len()
                    ),
                };
                self.effects.push_back(Effect::Confirm(text, Act::Purge(ids)));
            }
            Act::Purge(ids) => {
                let r = self.store.purge(&ids);
                self.settle(r);
            }
            Act::Undo => match self.store.undo() {
                Ok(u) => {
                    self.changed();
                    self.notice = None;
                    self.reveal(u.task.id);
                    self.say(&format!("Undid: {}", undo_name(&u.action)), None);
                }
                Err(Error::NotFound(text)) => self.say(&text, None),
                Err(e) => self.fail(&e),
            },
            Act::Reveal(id) => {
                self.close_flyout(true);
                self.reveal(id);
            }
            Act::Unlock => self.update_settings(|s| s.locked = false),
            Act::CloseFlyout => {
                self.close_flyout(true);
                // SAFETY: a window of this thread.
                let _ = unsafe { SetForegroundWindow(self.hwnd) };
            }
            Act::Snooze(id) => {
                let at = Some(Some(self.store.now() + time::HOUR));
                self.edit(id, &Patch { reminder_at: at, ..Default::default() });
            }
            Act::ClearReminder(id) => self.edit(id, &Patch { reminder_at: Some(None), ..Default::default() }),
            Act::AddOnDay => self.add_on_day(),
            Act::Filter(_)
            | Act::Month(_)
            | Act::ThisMonth
            | Act::Day(..)
            | Act::FormPriority(_)
            | Act::FormPin
            | Act::FormDue(_)
            | Act::FormRemind(_)
            | Act::FormAddUrl
            | Act::FormSave
            | Act::RecordHotkey
            | Act::ShowBackups => self.perform_in_flyout(act),
            Act::Mode(m) => self.update_settings(|s| {
                s.mode = m;
                s.click_through &= m == Mode::OnTop;
            }),
            Act::Flag(f) => self.flip(f),
            Act::Step(k, by) => self.step(k, by),
            Act::ResetPosition => self.update_settings(|s| {
                s.position = None;
                s.width = Settings::default().width;
            }),
            Act::Connect(a, on) => self.connect(&[a], on),
            Act::ConnectAll => {
                let missing = assistants::list().into_iter().filter(|f| !f.connected);
                self.connect(&missing.map(|f| f.assistant).collect::<Vec<_>>(), true);
            }
            Act::CopySetup => match assistants::setup_text().and_then(|t| win::copy_text(self.hwnd, &t)) {
                Ok(()) => self.say("Setup copied", None),
                Err(e) => self.fail(&e),
            },
            Act::BackupNow => match self.store.backup(backup::Kind::Manual) {
                Ok(_) => self.say("Backup saved", None),
                Err(e) => self.fail(&e),
            },
            Act::AskRestoreBackup(path) => {
                let when = backup::list(&data_dir()).ok().and_then(|l| l.into_iter().find(|i| i.path == path));
                let when = when.map(|i| time::friendly(i.at, self.store.now())).unwrap_or_default();
                let text = format!(
                    "Replace all tasks and settings with the backup from {when}?\n\nThe current state is saved as a backup first."
                );
                self.effects.push_back(Effect::Confirm(text, Act::RestoreBackup(path)));
            }
            Act::RestoreBackup(path) => {
                let r = self.store.restore_backup(&path);
                if self.settle(r).is_some() {
                    let old = self.settings.clone();
                    self.settings = self.store.settings().unwrap_or_default();
                    self.settings_applied(&old);
                    ipc::ask(ipc::Role::Monitor, ipc::SETTINGS_CHANGED);
                    self.say("Backup restored", None);
                }
            }
            Act::Export => self.effects.push_back(Effect::ExportDialog),
            Act::Import => self.effects.push_back(Effect::ImportDialog),
            Act::ApplyImport(path, mode) => {
                let r = read_export(&path).and_then(|e| self.store.import(&e, mode, true));
                if let Some(r) = self.settle(r) {
                    self.say(&format!("Imported {} tasks", r.new + r.overwritten), None);
                }
            }
            Act::OpenDataFolder => {
                if let Err(e) = shell::open_folder(&data_dir()) {
                    self.fail(&e);
                }
            }
            Act::ExitAll => match ipc::find(ipc::Role::Monitor) {
                Some(m) => {
                    win::post(m, ipc::EXIT, 0, 0);
                }
                None => self.exit(),
            },
        }
    }

    fn connect(&mut self, which: &[Assistant], on: bool) {
        let mut failed = None;
        for a in which {
            if let Err(e) = assistants::set(*a, on) {
                failed = failed.or(Some(e));
            }
        }
        if let Some(super::flyout::Flyout { view: View::Settings { assistants, .. }, .. }) = &mut self.flyout {
            *assistants = assistants::list();
        }
        self.refresh_flyout();
        match (failed, which) {
            (Some(e), _) => self.fail(&e),
            (None, [one]) if on => self.say(&format!("{} connected", one.title()), None),
            (None, [one]) => self.say(&format!("{} disconnected", one.title()), None),
            (None, _) => self.say("Assistants connected", None),
        }
    }

    fn flip(&mut self, f: Flag) {
        if f == Flag::Autostart {
            if let Err(e) = shell::set_autostart(!shell::autostart()) {
                self.fail(&e);
            }
            return self.refresh_flyout();
        }
        self.update_settings(|s| {
            let v = match f {
                Flag::Locked => &mut s.locked,
                Flag::Snap => &mut s.snap,
                Flag::Focus => &mut s.focus,
                Flag::LowMemory => &mut s.low_memory,
                Flag::Reminders => &mut s.reminders,
                Flag::ClickThrough => &mut s.click_through,
                Flag::Autostart => return,
            };
            *v = !*v;
        });
        self.refresh_flyout();
    }

    fn step(&mut self, k: Knob, by: i32) {
        self.update_settings(|s| match k {
            Knob::Width => s.width = ((s.width / 10.0).round() + by as f32) * 10.0,
            Knob::Opacity => s.opacity = (s.opacity as i32 + by * 5).max(0) as u32,
            Knob::Font => s.font_size += by as f32 * 0.5,
            Knob::Rows => s.max_rows = (s.max_rows as i32 + by).max(0) as u32,
            Knob::Delay => s.hidden_timeout_ms = (s.hidden_timeout_ms as i32 + by * 1000).clamp(1000, 60_000) as u32,
        });
        self.refresh_flyout();
    }

    fn add_on_day(&mut self) {
        let Some(day) = self.flyout.as_ref().and_then(|f| match &f.view {
            View::Calendar { day, .. } => Some(*day),
            _ => None,
        }) else {
            return;
        };
        let title = self.field_text(super::flyout::Field::DayTask);
        if title.trim().is_empty() {
            return self.focus_field(super::flyout::Field::DayTask);
        }
        let due = time::parse(&format!("{:04}-{:02}-{:02}", day.0, day.1, day.2)).ok();
        let r = self.store.add(NewTask { title, due_at: due, ..Default::default() });
        if self.settle(r).is_some() {
            self.set_field(super::flyout::Field::DayTask, "");
        }
    }

    pub fn toggle_flyout(&mut self, kind: Kind) {
        // Clicking the button of an open panel closes it: losing the focus already did.
        let just_closed = self.closed_flyout.take().is_some_and(|(k, at)| k == kind && at.elapsed().as_millis() < 300);
        if self.flyout.as_ref().is_some_and(|f| f.kind() == kind) {
            self.close_flyout(true);
        } else if !just_closed {
            self.open_flyout(kind);
        }
    }

    /// Validates a web address typed in the details form.
    pub fn typed_url(text: &str) -> crate::core::Result<String> {
        let text = text.trim();
        let full = if text.contains("://") { text.to_owned() } else { format!("https://{text}") };
        links::validate(LinkKind::Url, &full)
    }
}

fn undo_name(action: &str) -> &str {
    match action {
        "create" => "add",
        "link" | "unlink" => "link change",
        other => other,
    }
}
