//! The on-demand UI process: one widget window with its shadow, plus an inline editor, one
//! flyout panel, a drag preview and tooltips when needed.

mod actions;
mod edit;
mod flyout;
mod gfx;
mod icons;
mod layout;
mod overlay;
pub mod quick_add;
mod shadow;
mod theme;
mod views;
mod widget;

use crate::core::{Result, Status, Task, time};
use crate::platform::{
    desktop::{self, Verdict, Watch},
    ipc::{self, Role, Single},
    shell, test_mode, win,
};
use crate::store::{Draft, Settings, Store, USER, data_dir, settings::Mode};
use actions::{Act, Effect};
use flyout::Flyout;
use gfx::{Gfx, Rect};
use layout::{Button, Layout};
use overlay::Overlay;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use widget::{Drag, Hit};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx};
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, w};

const T_NOTICE: usize = 1;
const T_DEADLINE: usize = 2;
const T_SCROLL: usize = 3;
const T_BACKUP: usize = 4;
const T_FOREGROUND: usize = 5;

const CLOSE_FLYOUT: u32 = WM_APP + 61;
/// Test hook: with TASKDESK_TEST=1 the widget writes its geometry to ui-state.json.
const DUMP_STATE: u32 = WM_APP + 62;

/// Short message shown inside the toolbar.
struct Notice {
    text: String,
    action: Option<(&'static str, Act)>,
}

/// Inline title editor over a task row. The window is created once and reused.
struct Editor {
    hwnd: HWND,
    edit: HWND,
    _font: edit::Font,
    scale: f32,
    size: f32,
    open: Option<Editing>,
}

#[derive(Clone, Debug, PartialEq)]
struct Editing {
    /// `None` for a new task.
    task: Option<(i64, i64)>,
    column: Status,
}

pub struct App {
    hwnd: HWND,
    shadow: HWND,
    store: Store,
    settings: Settings,
    tasks: Vec<Task>,
    gfx: Option<Gfx>,
    layout: Layout,
    shadow_key: Option<(Vec<(Rect, f32)>, u32)>,
    /// What the window shows now, when nothing passing (hover, drag, message) is drawn on it.
    painted: Option<u64>,
    scale: f32,
    origin: POINT,
    visible: bool,
    above: bool,
    scroll: [f32; 3],
    hover: Hit,
    pressed: Hit,
    selected: Option<i64>,
    /// Toolbar button reached with the keyboard.
    focus: Option<Button>,
    drag: Drag,
    ghost: Option<Overlay>,
    tip: Option<Overlay>,
    notice: Option<Notice>,
    editor: Option<Editor>,
    flyout: Option<Flyout>,
    closed_flyout: Option<(flyout::Kind, Instant)>,
    effects: VecDeque<Effect>,
    /// Depth of menus and dialogs, during which losing the focus closes nothing.
    modal: u32,
    /// Set in manual mode, where no monitor is running.
    watch: Option<Watch>,
    /// When a manual start put the board on screen. Focus settles for a moment after that.
    shown_at: Instant,
    /// See `desktop::evaluate`.
    looks: u8,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the application, then whatever it queued. Windows calls back into the window
/// procedures while a handler is running; such nested calls find the state borrowed, return
/// `None` and get default handling. Menus and dialogs run as effects, with nothing borrowed.
fn enter<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    let result = APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f));
    while let Some(effect) = APP.with(|a| a.try_borrow_mut().ok()?.as_mut()?.effects.pop_front()) {
        effect.run();
    }
    result
}

pub fn run(show: bool) -> Result<()> {
    let Some(_single) = Single::acquire(Role::Widget)? else {
        if let Some(hwnd) = ipc::find(Role::Widget)
            && show
        {
            win::post(hwnd, ipc::SHOW, ipc::SHOW_ABOVE, 0);
        }
        return Ok(());
    };
    // SAFETY: one apartment for the life of this thread, needed by the file dialogs.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()? };
    win::enable_dark_menus();

    let store = Store::open(&data_dir(), USER)?;
    let settings = store.settings()?;
    let class = ipc::class(Role::Widget);
    // The shadow comes first and owns the widget, so it always stays below it.
    let shadow = overlay::layered(&format!("{class}.Shadow"), shadow_proc, WS_EX_TRANSPARENT | WS_EX_NOACTIVATE, None)?;
    let hwnd = overlay::layered(&class, widget_proc, WINDOW_EX_STYLE(0), Some(shadow))?;
    let app = App {
        hwnd,
        shadow,
        store,
        settings,
        tasks: Vec::new(),
        gfx: None,
        layout: Layout::new(&layout::Input {
            width: 650.0,
            font: 14.5,
            max_rows: 1,
            available: 1000.0,
            counts: [0; 3],
            scroll: [0.0; 3],
            adding: None,
            collapsed: false,
            focus: false,
        }),
        shadow_key: None,
        painted: None,
        scale: 1.0,
        origin: POINT::default(),
        visible: false,
        above: false,
        scroll: [0.0; 3],
        hover: Hit::None,
        pressed: Hit::None,
        selected: None,
        focus: None,
        drag: Drag::None,
        ghost: None,
        tip: None,
        notice: None,
        editor: None,
        flyout: None,
        closed_flyout: None,
        effects: VecDeque::new(),
        modal: 0,
        watch: None,
        shown_at: Instant::now(),
        looks: desktop::LOOKS,
    };
    APP.with(|a| *a.borrow_mut() = Some(app));
    enter(App::start);

    let mut msg = MSG::default();
    // SAFETY: a standard message pump for this thread.
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // Drop the state before the windows so that their messages find nothing.
    if let Some(app) = APP.with(|a| a.borrow_mut().take()) {
        let (hwnd, shadow, editor) = (app.hwnd, app.shadow, app.editor.as_ref().map(|e| e.hwnd));
        // SAFETY: windows of this thread, each destroyed once.
        unsafe {
            for h in [editor, Some(hwnd), Some(shadow)].into_iter().flatten() {
                let _ = DestroyWindow(h);
            }
        }
        drop(app);
    }
    Ok(())
}

impl App {
    fn start(&mut self) {
        match ipc::find(Role::Monitor) {
            // The monitor answers with SHOW or HIDE, whichever is right by now.
            Some(monitor) => {
                self.prepare();
                win::post(monitor, ipc::UI_READY, 0, 0);
            }
            None => {
                self.follow_mode();
                self.show(true);
                self.shown_at = Instant::now();
            }
        }
    }

    /// Watches the foreground window itself when no monitor does.
    fn follow_mode(&mut self) {
        self.watch = (self.settings.mode == Mode::Manual).then(|| Watch::start(Some(on_foreground)));
    }

    /// Reads data and draws, so that showing the window later is immediate.
    fn prepare(&mut self) {
        self.reload();
        if let Ok(Some(draft)) = self.store.draft() {
            self.restore_draft(&draft);
        }
    }

    fn show(&mut self, above: bool) {
        let above = above || self.settings.mode == Mode::OnTop;
        if !self.visible {
            if let Ok(s) = self.store.settings() {
                self.settings = s;
            }
            self.visible = true;
            self.prepare();
        }
        self.above = above;
        self.restack();
        // SAFETY: windows of this thread; neither call activates them.
        unsafe {
            let _ = ShowWindow(self.shadow, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        if self.editor.as_ref().is_some_and(|e| e.open.is_some()) {
            self.place_editor(false);
        }
        if !self.above && desktop::desktop_covers(self.hwnd) {
            // After Win+D the desktop is raised above ordinary windows.
            self.above = true;
            self.restack();
        }
    }

    /// On the desktop the widget sits below every application window.
    fn restack(&mut self) {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        // SAFETY: windows of this thread.
        unsafe {
            let z = if self.above { HWND_TOPMOST } else { HWND_NOTOPMOST };
            let _ = SetWindowPos(self.hwnd, Some(z), 0, 0, 0, 0, flags);
            if !self.above {
                let _ = SetWindowPos(self.hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, flags);
            }
            let _ = SetWindowPos(self.shadow, Some(z), 0, 0, 0, 0, flags);
            let _ = SetWindowPos(self.shadow, Some(self.hwnd), 0, 0, 0, 0, flags);
            let through = self.settings.mode == Mode::OnTop && self.settings.click_through;
            let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let bit = WS_EX_TRANSPARENT.0 as isize;
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, if through { ex | bit } else { ex & !bit });
        }
    }

    fn hide(&mut self) {
        self.cancel_drag();
        self.hide_tip();
        self.close_flyout(true);
        // SAFETY: windows of this thread.
        unsafe {
            if let Some(e) = &self.editor {
                let _ = ShowWindow(e.hwnd, SW_HIDE);
            }
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = ShowWindow(self.shadow, SW_HIDE);
            for t in [T_DEADLINE, T_NOTICE, T_SCROLL] {
                let _ = KillTimer(Some(self.hwnd), t);
            }
        }
        let passing = self.notice.take().is_some() | (std::mem::take(&mut self.hover) != Hit::None);
        if passing || self.painted.is_none() {
            // Out of sight now: leave a clean picture behind for the next time.
            self.redraw();
        }
        self.visible = false;
        // The process usually ends within seconds. Until then a quick return finds everything ready.
        if self.settings.exit_delay() > 10_000 || self.watch.is_some() {
            self.release();
        }
    }

    /// Lets go of everything that can be rebuilt. Windows keeps the picture of a hidden layered
    /// window, so an unchanged board needs no drawing when it returns.
    fn release(&mut self) {
        self.gfx = None;
        self.ghost = None;
        self.tip = None;
    }

    /// Saves unfinished text and ends the process. If saving fails the process stays, so that
    /// nothing typed is lost.
    fn exit(&mut self) {
        self.cancel_drag();
        self.close_flyout(true);
        let draft = self.editor.as_ref().and_then(|e| {
            let open = e.open.as_ref()?;
            let text = win::window_text(e.edit);
            (!text.trim().is_empty()).then(|| Draft { task_id: open.task.map(|t| t.0), text })
        });
        if self.store.set_draft(draft.as_ref()).is_err() && draft.is_some() {
            return;
        }
        if self.visible {
            self.hide();
        }
        // SAFETY: ends this thread's message loop.
        unsafe { PostQuitMessage(0) };
    }

    fn gfx(&mut self) -> Result<&Gfx> {
        if self.gfx.is_none() {
            self.gfx = Some(Gfx::new()?);
        }
        // The value was set just above.
        self.gfx.as_ref().ok_or_else(|| crate::core::Error::System("Drawing is unavailable.".into()))
    }

    // --- data -------------------------------------------------------------------------------

    /// Reads the tasks again and redraws.
    fn reload(&mut self) {
        match self.store.list(crate::store::Scope::Active) {
            Ok(tasks) => self.tasks = tasks,
            Err(e) => self.fail(&e),
        }
        if self.selected.is_some_and(|id| self.task(id).is_none()) {
            self.selected = None;
        }
        self.arm_deadline();
        self.place();
        self.redraw();
        self.refresh_flyout();
    }

    /// One timer for the next moment the board changes by itself: an archive deadline, or
    /// midnight, when "Today" labels move on.
    fn arm_deadline(&self) {
        if !self.visible {
            return;
        }
        let now = self.store.now();
        let local = time::to_local(now);
        let elapsed = i64::from(local.hour * 3600 + local.minute * 60 + local.second) * 1000;
        let midnight = now + time::DAY - elapsed + 1000;
        let next = self.store.next_archive_at().ok().flatten().unwrap_or(i64::MAX).min(midnight);
        // SAFETY: a window timer without a callback.
        unsafe { SetTimer(Some(self.hwnd), T_DEADLINE, (next - now).clamp(50, time::DAY) as u32, None) };
    }

    fn task(&self, id: i64) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    fn column(&self, s: Status) -> impl Iterator<Item = &Task> {
        self.tasks.iter().filter(move |t| t.status == s)
    }

    /// After a successful local change: tell the other processes and redraw.
    fn changed(&mut self) {
        ipc::notify_data_changed(Some(self.hwnd));
        // SAFETY: a window timer without a callback.
        unsafe { SetTimer(Some(self.hwnd), T_BACKUP, 1500, None) };
        self.reload();
    }

    /// Applies the outcome of a store operation. Returns true when it succeeded.
    fn settle<T>(&mut self, result: Result<T>) -> Option<T> {
        match result {
            Ok(v) => {
                self.changed();
                Some(v)
            }
            Err(crate::core::Error::Conflict { .. }) => {
                self.reload();
                self.say("Changed elsewhere, reloaded", None);
                None
            }
            Err(e) => {
                self.reload();
                self.fail(&e);
                None
            }
        }
    }

    fn fail(&mut self, e: &crate::core::Error) {
        self.effects.push_back(Effect::Message(e.to_string()));
    }

    fn say(&mut self, text: &str, action: Option<(&'static str, Act)>) {
        self.notice = Some(Notice { text: text.to_owned(), action });
        // SAFETY: a window timer without a callback.
        unsafe { SetTimer(Some(self.hwnd), T_NOTICE, 5000, None) };
        self.redraw();
    }

    fn update_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        let old = self.settings.clone();
        let mut new = old.clone();
        change(&mut new);
        if let Err(e) = self.store.save_settings(&old, &new) {
            return self.fail(&e);
        }
        self.settings = self.store.settings().unwrap_or(new);
        self.settings_applied(&old);
        ipc::ask(Role::Monitor, ipc::SETTINGS_CHANGED);
        if old.mode != self.settings.mode {
            self.mode_changed(old.mode);
        }
    }

    fn settings_applied(&mut self, old: &Settings) {
        if old.font_size != self.settings.font_size {
            self.commit_editor();
        }
        if (old.mode, old.click_through) != (self.settings.mode, self.settings.click_through) {
            self.above = self.settings.mode == Mode::OnTop || (self.above && self.settings.mode != Mode::Desktop);
            self.restack();
        }
        self.place();
        self.redraw();
    }

    fn mode_changed(&mut self, old: Mode) {
        // The monitor has already left if the new mode is manual, and must return otherwise.
        if old == Mode::Manual
            && let Err(e) = shell::spawn(&["--role", "monitor"])
        {
            self.fail(&e);
        }
        self.follow_mode();
    }

    // --- placement --------------------------------------------------------------------------

    /// Finds the saved position on the current monitors and keeps the group reachable.
    fn place(&mut self) {
        if !matches!(self.drag, Drag::None | Drag::Pending { .. } | Drag::Task { .. }) {
            return self.relayout();
        }
        let monitors = win::monitors();
        let saved = self.settings.position.clone();
        let monitor = saved
            .as_ref()
            .and_then(|p| monitors.iter().find(|m| m.name == p.monitor).cloned())
            .unwrap_or_else(|| win::monitor_at(POINT { x: 1, y: 1 }));
        let (x, y) = saved.map_or((24.0, 24.0), |p| (p.x, p.y));
        self.scale = monitor.dpi as f32 / 96.0;
        let px = |v: f32| (v * self.scale).round() as i32;
        self.origin = POINT { x: monitor.work.left + px(x), y: monitor.work.top + px(y) };
        self.confine(&monitor.work);
    }

    fn confine(&mut self, work: &RECT) {
        self.relayout_in(work);
        let px = |v: f32| (v * self.scale).ceil() as i32;
        let least = layout::min_height(self.settings.font_size, self.settings.collapsed);
        self.origin.x = layout::keep_inside(self.origin.x, px(self.layout.w), work.left, work.right);
        self.origin.y = layout::keep_inside(self.origin.y, px(least), work.top, work.bottom);
        self.relayout_in(work);
    }

    fn relayout(&mut self) {
        let work = win::monitor_at(self.center()).work;
        self.relayout_in(&work);
    }

    fn center(&self) -> POINT {
        let half = |v: f32| (v * self.scale / 2.0) as i32;
        POINT { x: self.origin.x + half(self.layout.w), y: self.origin.y + half(self.layout.toolbar.h) }
    }

    fn relayout_in(&mut self, work: &RECT) {
        let mut counts = [0; 3];
        for t in &self.tasks {
            counts[t.status.index()] += 1;
        }
        let adding = self.editor.as_ref().and_then(|e| e.open.as_ref()).filter(|o| o.task.is_none()).map(|o| o.column);
        let widest = (work.right - work.left) as f32 / self.scale - 8.0;
        self.layout = Layout::new(&layout::Input {
            width: self.settings.width.min(widest),
            font: self.settings.font_size,
            max_rows: self.settings.max_rows,
            available: (work.bottom - self.origin.y) as f32 / self.scale,
            counts,
            scroll: self.scroll,
            adding,
            collapsed: self.settings.collapsed,
            focus: self.settings.focus,
        });
        for (keep, panel) in self.scroll.iter_mut().zip(&self.layout.panels) {
            *keep = panel.map_or(0.0, |p| p.scroll);
        }
    }

    fn to_screen(&self, r: Rect) -> RECT {
        let px = |v: f32| (v * self.scale).round() as i32;
        RECT {
            left: self.origin.x + px(r.x),
            top: self.origin.y + px(r.y),
            right: self.origin.x + px(r.right()),
            bottom: self.origin.y + px(r.bottom()),
        }
    }

    // --- inline editor ------------------------------------------------------------------------

    fn start_editor(&mut self, open: Editing, text: &str, activate: bool) {
        self.commit_editor();
        self.close_flyout(true);
        self.hide_tip();
        if self.settings.collapsed || (self.settings.focus && open.column != Status::InProgress) {
            self.update_settings(|s| {
                s.collapsed = false;
                s.focus = false;
            });
        }
        let (size, scale) = (self.settings.font_size, self.scale);
        if self.editor.as_ref().is_none_or(|e| e.scale != scale || e.size != size) {
            if let Some(old) = self.editor.take() {
                self.effects.push_back(Effect::Destroy(old.hwnd.0 as isize));
            }
            match Editor::new(self.hwnd, size, scale) {
                Ok(e) => self.editor = Some(e),
                Err(e) => return self.fail(&e),
            }
        }
        let Some(e) = &mut self.editor else { return };
        e.open = Some(open);
        win::set_window_text(e.edit, text);
        edit::follow_direction(e.edit);
        self.relayout();
        self.reveal_editor_row();
        self.redraw();
        self.place_editor(activate);
    }

    fn editor_row(&self) -> Option<(Status, usize)> {
        let open = self.editor.as_ref()?.open.as_ref()?;
        let index = match open.task {
            Some((id, _)) => self.column(open.column).position(|t| t.id == id)?,
            None => self.column(open.column).count(),
        };
        Some((open.column, index))
    }

    fn reveal_editor_row(&mut self) {
        if let Some((s, i)) = self.editor_row() {
            self.scroll[s.index()] = self.layout.scroll_to(s, i);
            self.relayout();
        }
    }

    fn place_editor(&mut self, activate: bool) {
        let Some(row) = self.editor_row().and_then(|(s, i)| self.layout.row(s, i)) else { return };
        let r = self.to_screen(row.inset(7.0, 1.0));
        let Some(e) = &self.editor else { return };
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let pad = (7.0 * self.scale) as i32;
        let line = (self.settings.font_size * 1.36 * self.scale).ceil() as i32;
        let z = if self.above { HWND_TOPMOST } else { HWND_TOP };
        // SAFETY: windows of this thread.
        unsafe {
            let _ = MoveWindow(e.edit, pad, (h - line) / 2, w - 2 * pad, line, true);
            let show = if self.visible { SWP_SHOWWINDOW } else { SET_WINDOW_POS_FLAGS(0) };
            let _ = SetWindowPos(e.hwnd, Some(z), r.left, r.top, w, h, SWP_NOACTIVATE | show);
            if activate {
                let _ = SetForegroundWindow(e.hwnd);
                edit::focus(e.edit, e.open.as_ref().is_some_and(|o| o.task.is_some()));
            }
        }
    }

    /// Saves what is in the editor and closes it. Empty text means "never mind".
    fn commit_editor(&mut self) {
        let Some(e) = &mut self.editor else { return };
        let Some(open) = e.open.take() else { return };
        let text = win::window_text(e.edit);
        // SAFETY: a window of this thread.
        let _ = unsafe { ShowWindow(e.hwnd, SW_HIDE) };
        let _ = self.store.set_draft(None);
        if text.trim().is_empty() {
            self.relayout();
            return self.redraw();
        }
        let result = match open.task {
            None => self.store.add(crate::core::NewTask {
                title: text.clone(),
                status: Some(open.column),
                ..Default::default()
            }),
            Some((id, version)) => match self.store.get(id) {
                Ok(t) if t.title == text.trim() => {
                    self.relayout();
                    return self.redraw();
                }
                _ => {
                    let patch = crate::core::Patch { title: Some(text.clone()), ..Default::default() };
                    self.store.edit(id, &patch, Some(version))
                }
            },
        };
        match result {
            Ok(t) => {
                self.selected = Some(t.id);
                self.changed();
                self.reveal(t.id);
            }
            Err(error) => {
                // Keep the text: reopen the editor on the current state of the task.
                self.settle::<()>(Err(error));
                let task = open.task.and_then(|(id, _)| self.task(id)).map(|t| (t.id, t.version));
                if open.task.is_none() || task.is_some() {
                    self.start_editor(Editing { task, ..open }, &text, true);
                }
            }
        }
    }

    fn cancel_editor(&mut self) {
        if let Some(e) = &mut self.editor
            && e.open.take().is_some()
        {
            // SAFETY: windows of this thread.
            unsafe {
                let _ = ShowWindow(e.hwnd, SW_HIDE);
                let _ = SetForegroundWindow(self.hwnd);
            }
            let _ = self.store.set_draft(None);
            self.relayout();
            self.redraw();
        }
    }

    fn restore_draft(&mut self, draft: &Draft) {
        if self.editor.as_ref().is_some_and(|e| e.open.is_some()) {
            return;
        }
        let open = match draft.task_id {
            None => Editing { task: None, column: Status::Todo },
            Some(id) => match self.task(id) {
                Some(t) => Editing { task: Some((id, t.version)), column: t.status },
                // The task is gone; offer the text as a new one instead of dropping it.
                None => Editing { task: None, column: Status::Todo },
            },
        };
        self.start_editor(open, &draft.text, false);
    }

    /// Selects a task and scrolls it into view.
    fn reveal(&mut self, id: i64) {
        let Some(status) = self.task(id).map(|t| t.status) else { return };
        let Some(index) = self.column(status).position(|t| t.id == id) else { return };
        self.selected = Some(id);
        self.scroll[status.index()] = self.layout.scroll_to(status, index);
        self.relayout();
        self.redraw();
    }

    // --- flyout -----------------------------------------------------------------------------

    fn close_flyout(&mut self, save: bool) {
        if save {
            self.save_details();
        }
        if let Some(f) = self.flyout.take() {
            self.closed_flyout = Some((f.kind(), Instant::now()));
            self.effects.push_back(Effect::Destroy(f.hwnd.0 as isize));
            self.redraw();
        }
    }

    /// Writes positions for automated tests.
    fn dump_state(&self) {
        if !test_mode::active() {
            return;
        }
        let rect = |r: RECT| serde_json::json!([r.left, r.top, r.right, r.bottom]);
        let rows: Vec<_> = Status::ALL
            .into_iter()
            .flat_map(|s| self.column(s).enumerate().map(move |(i, t)| (s, i, t)).collect::<Vec<_>>())
            .filter_map(|(s, i, t)| {
                let row = self.layout.row(s, i)?;
                self.layout.panel(s).filter(|p| p.list.contains(row.cx(), row.cy()))?;
                let parts = self.row_parts(t, row);
                let c = parts.check;
                let link = parts.marks.iter().find(|m| m.0 == icons::Mark::Link).map(|m| {
                    let r = self.to_screen(m.1);
                    [(r.left + r.right) / 2, (r.top + r.bottom) / 2]
                });
                let check = self.to_screen(Rect::new(c.0, c.1, 0.0, 0.0));
                Some(serde_json::json!({
                    "id": t.id, "title": t.title, "status": s.as_str(), "rect": rect(self.to_screen(row)),
                    "check": [check.left, check.top], "link": link,
                }))
            })
            .collect();
        let buttons: serde_json::Map<String, serde_json::Value> =
            self.layout.buttons.iter().map(|(b, r)| (format!("{b:?}"), rect(self.to_screen(*r)))).collect();
        let state = serde_json::json!({
            "pid": std::process::id(), "visible": self.visible, "above": self.above, "scale": self.scale,
            "origin": [self.origin.x, self.origin.y], "size": [self.layout.w, self.layout.h],
            "toolbar": rect(self.to_screen(self.layout.toolbar)),
            "panels": self.layout.panels.iter().map(|p| p.map(|p| rect(self.to_screen(p.rect)))).collect::<Vec<_>>(),
            "rows": rows, "buttons": buttons, "selected": self.selected,
            "editing": self.editor.as_ref().is_some_and(|e| e.open.is_some()),
            "notice": self.notice.as_ref().map(|n| &n.text),
            "flyout": self.flyout.as_ref().map(Flyout::describe),
        });
        let dir = data_dir();
        let part = dir.join("ui-state.partial");
        if std::fs::write(&part, state.to_string()).is_ok() {
            let _ = std::fs::rename(part, dir.join("ui-state.json"));
        }
    }
}

impl Editor {
    fn new(owner: HWND, size: f32, scale: f32) -> Result<Editor> {
        let class = ipc::class(Role::Widget) + ".Editor";
        win::register_class(&class, editor_proc, WNDCLASS_STYLES(0));
        // SAFETY: owned by the widget, so it stays above it.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                &HSTRING::from(class),
                w!("TaskDesk"),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                10,
                10,
                Some(owner),
                None,
                Some(win::instance()),
                None,
            )?
        };
        edit::round_window(hwnd, RECT { left: 0, top: 0, right: 4000, bottom: 4000 }, 0);
        let font = edit::Font::new(size, scale, 600);
        let options = edit::Options { text: "", cue: "New task", multiline: false, limit: 500 };
        let edit = edit::create(hwnd, &font, &options)?;
        // SAFETY: a child of the window above.
        let _ = unsafe { ShowWindow(edit, SW_SHOWNOACTIVATE) };
        Ok(Editor { hwnd, edit, _font: font, scale, size, open: None })
    }
}

/// Fills a window with the field colour.
fn erase(hwnd: HWND, dc: WPARAM) -> LRESULT {
    use windows::Win32::Graphics::Gdi::{FillRect, HBRUSH, HDC};
    let mut r = RECT::default();
    // SAFETY: Windows passes a valid device context with WM_ERASEBKGND.
    unsafe {
        let _ = GetClientRect(hwnd, &mut r);
        FillRect(HDC(dc.0 as *mut _), &r, HBRUSH(edit::colors(dc).0 as *mut _));
    }
    LRESULT(1)
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, event: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    // Decide a moment later, when the change has settled and nothing is borrowed.
    let ms = if event == EVENT_SYSTEM_FOREGROUND { 60 } else { 300 };
    if let Some(hwnd) = ipc::find(Role::Widget) {
        // SAFETY: a window timer without a callback.
        unsafe { SetTimer(Some(hwnd), T_FOREGROUND, ms, None) };
    }
}

unsafe extern "system" fn shadow_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: default handling only.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

unsafe extern "system" fn editor_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};
    match msg {
        WM_ERASEBKGND => return erase(hwnd, w),
        WM_CTLCOLOREDIT => return edit::colors(w),
        WM_COMMAND if win::high(w.0) == EN_CHANGE => edit::follow_direction(HWND(l.0 as *mut _)),
        edit::EDIT_KEY => {
            enter(|a| match w.0 as u16 {
                k if k == VK_RETURN.0 => {
                    a.commit_editor();
                    // Back to the widget, so the keyboard keeps working there.
                    // SAFETY: a window of this thread.
                    if a.editor.as_ref().is_none_or(|e| e.open.is_none()) {
                        let _ = unsafe { SetForegroundWindow(a.hwnd) };
                    }
                }
                k if k == VK_ESCAPE.0 => a.cancel_editor(),
                _ => {}
            });
        }
        // Clicking another part of TaskDesk saves; leaving for another application keeps the text.
        WM_ACTIVATE if win::low(w.0) == WA_INACTIVE && l.0 != 0 => {
            enter(|a| {
                if a.modal == 0 {
                    a.commit_editor();
                }
            });
        }
        // SAFETY: default handling for everything else.
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    LRESULT(0)
}

unsafe extern "system" fn widget_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    use windows::Win32::UI::Controls::{WM_MOUSEHOVER, WM_MOUSELEAVE};
    let at = win::point(l);
    let handled = match msg {
        WM_MOUSEMOVE => enter(|a| a.mouse_move(at)),
        WM_LBUTTONDOWN => enter(|a| a.mouse_down(at)),
        WM_LBUTTONUP => enter(|a| a.mouse_up(at)),
        WM_LBUTTONDBLCLK => enter(|a| a.double_click(at)),
        WM_RBUTTONUP => enter(|a| a.right_click(at)),
        WM_MOUSEWHEEL => enter(|a| a.wheel(at, win::high(w.0) as u16 as i16)),
        WM_MOUSELEAVE => enter(App::mouse_leave),
        WM_MOUSEHOVER => enter(App::show_tip),
        WM_CAPTURECHANGED => enter(App::cancel_drag),
        WM_KEYDOWN => enter(|a| a.key(w.0 as u16)),
        WM_CONTEXTMENU if l.0 == -1 => enter(App::context_key),
        WM_SETCURSOR if win::low(l.0 as usize) == HTCLIENT => match enter(|a| a.cursor()) {
            Some(true) => return LRESULT(1),
            // SAFETY: default handling sets the class cursor.
            _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
        },
        WM_KILLFOCUS => enter(|a| {
            if a.focus.take().is_some() {
                a.redraw();
            }
        }),
        WM_TIMER => {
            if w.0 != T_SCROLL {
                // SAFETY: a timer of this window.
                let _ = unsafe { KillTimer(Some(hwnd), w.0) };
            }
            enter(|a| match w.0 {
                T_NOTICE => {
                    a.notice = None;
                    a.redraw();
                }
                T_DEADLINE => a.reload(),
                T_SCROLL => a.auto_scroll(),
                T_BACKUP => {
                    if let Err(e) = a.store.auto_backup() {
                        a.say(&format!("Backup failed: {e}"), None);
                    }
                }
                T_FOREGROUND if a.watch.is_some() => {
                    let settled = a.shown_at.elapsed() > Duration::from_millis(1500);
                    let verdict = desktop::evaluate(&[std::process::id()], &mut a.looks);
                    if verdict != Verdict::Later {
                        a.looks = desktop::LOOKS;
                    }
                    match verdict {
                        // SAFETY: a window timer without a callback.
                        Verdict::Later => unsafe {
                            SetTimer(Some(hwnd), T_FOREGROUND, 300, None);
                        },
                        Verdict::Hide if settled => a.exit(),
                        Verdict::Show => {
                            a.above = false;
                            a.show(false);
                        }
                        _ => {}
                    }
                }
                _ => {}
            })
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => enter(|a| {
            a.painted = None;
            a.shadow_key = None;
            if a.visible && matches!(a.drag, Drag::None) {
                a.place();
                a.redraw();
            }
        }),
        ipc::SHOW => enter(|a| a.show(w.0 == ipc::SHOW_ABOVE)),
        ipc::HIDE => enter(App::hide),
        ipc::EXIT | WM_CLOSE => enter(App::exit),
        // Sign-out or shutdown: save now, the process may not get another message.
        WM_ENDSESSION if w.0 != 0 => enter(App::exit),
        ipc::TRIM => enter(|a| {
            a.release();
            let _ = a.store.shrink();
        }),
        ipc::DATA_CHANGED => enter(App::data_changed),
        ipc::SETTINGS_CHANGED => enter(|a| {
            if let Ok(new) = a.store.settings() {
                let old = std::mem::replace(&mut a.settings, new);
                a.settings_applied(&old);
                a.refresh_flyout();
            }
        }),
        ipc::OPEN_SETTINGS => enter(|a| {
            if a.settings.collapsed {
                a.update_settings(|s| s.collapsed = false);
            }
            a.open_flyout(flyout::Kind::Settings);
        }),
        CLOSE_FLYOUT => enter(|a| {
            // Another panel may have opened since the message was posted.
            if a.modal == 0 && a.flyout.as_ref().is_some_and(|f| f.hwnd.0 as usize == w.0) {
                a.close_flyout(true);
            }
        }),
        DUMP_STATE => enter(|a| a.dump_state()),
        // SAFETY: default handling for everything else.
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    };
    let _ = handled;
    LRESULT(0)
}
