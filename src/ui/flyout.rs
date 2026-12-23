//! The panel that opens from the toolbar: search, calendar, reminders, settings, task details.
//! Controls are drawn each frame by `views`; text fields are native EDIT children.

use super::actions::Act;
use super::edit;
use super::gfx::{Painter, Rect, Surface};
use super::layout::{self, Button};
use super::theme::PANEL;
use super::views::{self, Ui};
use super::{App, CLOSE_FLYOUT, enter};
use crate::assistants;
use crate::core::{Error, Event, Patch, Priority, Result, Task, time};
use crate::platform::{
    hotkey::Hotkey,
    ipc::{self, Role},
    shell, win,
};
use crate::store::{Scope, backup, data_dir};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, BitBlt, EndPaint, InvalidateRect, PAINTSTRUCT, SRCCOPY};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, w};

pub const HEADER_H: f32 = 46.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Search,
    Calendar,
    Reminders,
    Settings,
    Details,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Search,
    DayTask,
    Title,
    Notes,
    Project,
    Due,
    Remind,
    Url,
}

pub struct Form {
    /// The task as it was when the form opened. Edits are the differences from it.
    pub base: Task,
    pub links: Vec<crate::core::Link>,
    pub priority: Priority,
    pub pinned: bool,
    pub history: Vec<Event>,
    pub error: Option<String>,
}

pub enum View {
    Search {
        filter: u8,
        results: Vec<Task>,
    },
    Calendar {
        year: i32,
        month: u32,
        day: (i32, u32, u32),
    },
    Reminders,
    Settings {
        recording: bool,
        hotkey_ok: bool,
        autostart: bool,
        assistants: Vec<assistants::Found>,
        backups: Option<Vec<backup::Info>>,
    },
    Details(Box<Form>),
}

/// Something the Tab key can reach.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    Field(Field),
    Act(Act),
}

pub struct Flyout {
    pub hwnd: HWND,
    pub view: View,
    /// Control, place, and whether it is shown.
    fields: Vec<(Field, HWND, (Rect, bool))>,
    _font: edit::Font,
    pub hits: Vec<(Rect, Act)>,
    stops: Vec<Stop>,
    pub hover: Option<Act>,
    pub pressed: Option<Act>,
    pub focus: Option<Act>,
    scroll: f32,
    content_h: f32,
    size: (f32, f32),
    scale: f32,
}

impl Flyout {
    pub fn kind(&self) -> Kind {
        match self.view {
            View::Search { .. } => Kind::Search,
            View::Calendar { .. } => Kind::Calendar,
            View::Reminders => Kind::Reminders,
            View::Settings { .. } => Kind::Settings,
            View::Details(_) => Kind::Details,
        }
    }

    fn field(&self, f: Field) -> Option<HWND> {
        self.fields.iter().find(|x| x.0 == f).map(|x| x.1)
    }

    fn field_of(&self, hwnd: HWND) -> Option<Field> {
        self.fields.iter().find(|x| x.1 == hwnd).map(|x| x.0)
    }

    pub fn focused_field(&self) -> Option<Field> {
        // SAFETY: reads this thread's focus.
        self.field_of(unsafe { GetFocus() })
    }

    pub fn describe(&self) -> serde_json::Value {
        let r = win::window_rect(self.hwnd);
        let px = |r: &Rect| {
            let p = |v: f32| (v * self.scale).round() as i32;
            serde_json::json!([p(r.x), p(r.y), p(r.right()), p(r.bottom())])
        };
        serde_json::json!({
            "kind": format!("{:?}", self.kind()), "hwnd": self.hwnd.0 as isize,
            "rect": [r.left, r.top, r.right, r.bottom], "content": self.content_h, "scroll": self.scroll,
            "hits": self.hits.iter().map(|(r, a)| serde_json::json!({"act": format!("{a:?}"), "rect": px(r)})).collect::<Vec<_>>(),
            "fields": self.fields.iter().map(|(f, h, (_, shown))| serde_json::json!({
                "field": format!("{f:?}"), "hwnd": h.0 as isize, "shown": shown, "text": win::window_text(*h)
            })).collect::<Vec<_>>(),
        })
    }
}

fn width_of(kind: Kind) -> f32 {
    match kind {
        Kind::Calendar => 312.0,
        Kind::Details => 372.0,
        _ => 348.0,
    }
}

impl App {
    pub fn open_flyout(&mut self, kind: Kind) {
        let now = time::to_local(self.store.now());
        let view = match kind {
            Kind::Search => View::Search { filter: 0, results: Vec::new() },
            Kind::Calendar => View::Calendar { year: now.year, month: now.month, day: (now.year, now.month, now.day) },
            Kind::Reminders => View::Reminders,
            Kind::Settings => View::Settings {
                recording: false,
                hotkey_ok: ipc::ask(Role::Monitor, ipc::QUERY_HOTKEY) == Some(1),
                autostart: shell::autostart(),
                assistants: assistants::list(),
                backups: None,
            },
            Kind::Details => return,
        };
        self.show_flyout(view);
    }

    pub fn open_details(&mut self, id: i64) {
        let loaded = self.store.get(id).and_then(|t| Ok((self.store.history(id)?, t)));
        match loaded {
            Ok((history, t)) => self.show_flyout(View::Details(Box::new(Form {
                links: t.links.clone(),
                priority: t.priority,
                pinned: t.pinned,
                history,
                error: None,
                base: t,
            }))),
            Err(e) => self.fail(&e),
        }
    }

    fn show_flyout(&mut self, view: View) {
        self.commit_editor();
        self.close_flyout(true);
        self.closed_flyout = None;
        self.hide_tip();
        let class = ipc::class(Role::Widget) + ".Flyout";
        win::register_class(&class, flyout_proc, CS_DROPSHADOW);
        // SAFETY: owned by the widget, so it stays above it and closes with it.
        let made = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                &HSTRING::from(class),
                w!("TaskDesk"),
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                10,
                10,
                Some(self.hwnd),
                None,
                Some(win::instance()),
                None,
            )
        };
        let hwnd = match made {
            Ok(h) => h,
            Err(e) => return self.fail(&e.into()),
        };
        self.flyout = Some(Flyout {
            hwnd,
            view,
            fields: Vec::new(),
            _font: edit::Font::new(13.5, self.scale, 400),
            hits: Vec::new(),
            stops: Vec::new(),
            hover: None,
            pressed: None,
            focus: None,
            scroll: 0.0,
            content_h: 0.0,
            size: (0.0, 0.0),
            scale: self.scale,
        });
        self.refresh_flyout();
        let z = if self.above { HWND_TOPMOST } else { HWND_TOP };
        // SAFETY: a window of this thread, shown in answer to a user action.
        unsafe {
            let _ = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
        }
        // Panels that start with typing are ready for it at once.
        for f in [Field::Search, Field::Title] {
            if self.flyout.as_ref().is_some_and(|x| x.field(f).is_some()) {
                self.focus_field(f);
            }
        }
        self.redraw();
    }

    /// Re-reads what the panel shows, then lays it out and repaints it.
    pub fn refresh_flyout(&mut self) {
        let Some(mut f) = self.flyout.take() else { return };
        let mut gone = false;
        match &mut f.view {
            View::Search { filter, results } => {
                let query =
                    f.fields.iter().find(|x| x.0 == Field::Search).map(|x| win::window_text(x.1)).unwrap_or_default();
                let scope = [Scope::Kept, Scope::Active, Scope::Archived, Scope::Trash][usize::from(*filter).min(3)];
                *results = self.store.search(scope, &query).unwrap_or_default();
            }
            View::Settings { autostart, .. } => *autostart = shell::autostart(),
            View::Details(form) => match (self.store.get(form.base.id), self.store.history(form.base.id)) {
                (Ok(t), Ok(h)) => {
                    form.links = t.links;
                    form.history = h;
                }
                _ => gone = true,
            },
            View::Calendar { .. } | View::Reminders => {}
        }
        self.flyout = Some(f);
        if gone {
            return self.close_flyout(false);
        }
        self.layout_flyout();
    }

    fn layout_flyout(&mut self) {
        // The first pass measures; a second runs only when the height changed.
        for _ in 0..2 {
            if let Err(e) = self.flyout_frame() {
                return self.fail(&e);
            }
            let anchor = self.flyout.as_ref().map(|f| match f.kind() {
                Kind::Search => Button::Search,
                Kind::Calendar => Button::Calendar,
                Kind::Reminders => Button::Bell,
                Kind::Settings | Kind::Details => Button::Settings,
            });
            let Some(anchor) = anchor.map(|b| self.button_rect(b)) else { return };
            let bar = self.to_screen(self.layout.toolbar);
            let work = win::monitor_at(self.center()).work;
            let scale = self.scale;
            let Some(f) = &mut self.flyout else { return };
            let px = |v: f32| (v * scale).round() as i32;
            // Long panels scroll below the toolbar, and cover it only on a very low screen.
            let under = (work.bottom - bar.bottom) as f32 / scale - 16.0;
            let above = (bar.top - work.top) as f32 / scale - 16.0;
            let whole = ((work.bottom - work.top) as f32 / scale - 16.0).max(200.0);
            let room = if under.max(above) >= 360.0 { under.max(above) } else { whole };
            let (w, h) = (width_of(f.kind()), f.content_h.min(room));
            let same = f.size == (w, h);
            f.size = (w, h);
            f.scroll = f.scroll.clamp(0.0, f.content_h - h);
            let below = bar.bottom + px(8.0);
            let y = if below + px(h) <= work.bottom - px(4.0) || bar.top - px(h + 8.0) < work.top {
                layout::keep_inside(below, px(h), work.top + px(8.0), work.bottom - px(8.0))
            } else {
                bar.top - px(h + 8.0)
            };
            let x = layout::keep_inside(anchor.right - px(w), px(w), work.left + px(8.0), work.right - px(8.0));
            // SAFETY: a window of this thread.
            let _ = unsafe { SetWindowPos(f.hwnd, None, x, y, px(w), px(h), SWP_NOZORDER | SWP_NOACTIVATE) };
            if same {
                break;
            }
            edit::round_window(f.hwnd, RECT { left: 0, top: 0, right: px(w), bottom: px(h) }, px(12.0));
        }
        if let Some(f) = &self.flyout {
            // SAFETY: a window of this thread.
            let _ = unsafe { InvalidateRect(Some(f.hwnd), None, false) };
        }
    }

    /// Draws the panel and records where its controls are.
    fn flyout_frame(&mut self) -> Result<Surface> {
        self.gfx()?;
        let (Some(gfx), Some(mut f)) = (self.gfx.take(), self.flyout.take()) else {
            return Err(Error::System("The panel is closed.".into()));
        };
        let w = width_of(f.kind());
        let h = f.size.1.max(HEADER_H);
        let px = |v: f32| (v * self.scale).round() as i32;
        let (mut hits, mut stops, mut fields, mut content_h) = (Vec::new(), Vec::new(), Vec::new(), 0.0);
        let drawn = gfx.render(px(w), px(h), self.scale, |p: &Painter| {
            p.round_rect(Rect::new(0.0, 0.0, w, h), 0.0, PANEL);
            let mut ui = Ui::new(p, w, h, f.scroll, &f);
            views::draw(&mut ui, self, &f.view);
            content_h = ui.finish();
            hits = ui.hits;
            stops = ui.stops;
            fields = ui.fields;
        });
        f.hits = hits;
        f.stops = stops;
        f.content_h = content_h;
        self.gfx = Some(gfx);
        let scale = self.scale;
        for (field, r) in fields {
            if f.field(field).is_none() {
                let (text, cue, limit) = field_setup(field, &f.view);
                let options = edit::Options { text: &text, cue, multiline: field == Field::Notes, limit };
                let made = edit::create(f.hwnd, &f._font, &options);
                match made {
                    Ok(e) => f.fields.push((field, e, (Rect::default(), false))),
                    Err(e) => {
                        self.flyout = Some(f);
                        return Err(e);
                    }
                }
            }
            let Some(entry) = f.fields.iter_mut().find(|x| x.0 == field) else { continue };
            // Fields that scroll under the header or out of the panel are hidden.
            let show = r.y >= HEADER_H && r.bottom() <= h + 1.0;
            if entry.2 != (r, show) {
                entry.2 = (r, show);
                let p = |v: f32| (v * scale).round() as i32;
                // SAFETY: a child window of this thread.
                unsafe {
                    let _ = MoveWindow(entry.1, p(r.x), p(r.y), p(r.w), p(r.h), true);
                    let _ = ShowWindow(entry.1, if show { SW_SHOWNA } else { SW_HIDE });
                }
            }
        }
        self.flyout = Some(f);
        drawn
    }

    fn paint_flyout(&mut self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        // SAFETY: a matched BeginPaint/EndPaint pair for a window of this thread.
        unsafe {
            let dc = BeginPaint(hwnd, &mut ps);
            if let Ok(s) = self.flyout_frame() {
                let _ = BitBlt(dc, 0, 0, s.w, s.h, Some(s.dc), 0, 0, SRCCOPY);
            }
            let _ = EndPaint(hwnd, &ps);
        }
    }

    // --- fields -----------------------------------------------------------------------------

    pub fn field_text(&self, field: Field) -> String {
        self.flyout.as_ref().and_then(|f| f.field(field)).map(win::window_text).unwrap_or_default()
    }

    pub fn set_field(&mut self, field: Field, text: &str) {
        if let Some(e) = self.flyout.as_ref().and_then(|f| f.field(field)) {
            win::set_window_text(e, text);
            edit::follow_direction(e);
        }
    }

    pub fn focus_field(&mut self, field: Field) {
        if let Some(f) = &mut self.flyout
            && let Some(e) = f.field(field)
        {
            f.focus = None;
            edit::focus(e, field != Field::Notes);
        }
    }

    fn next_stop(&mut self, back: bool) {
        let Some(f) = &mut self.flyout else { return };
        let now = match (&f.focus, f.focused_field()) {
            (Some(a), _) => Some(Stop::Act(a.clone())),
            (None, Some(x)) => Some(Stop::Field(x)),
            _ => None,
        };
        let n = f.stops.len();
        if n == 0 {
            return;
        }
        let i = now.and_then(|s| f.stops.iter().position(|x| *x == s));
        let next = match (i, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        match f.stops[next].clone() {
            Stop::Field(x) => self.focus_field(x),
            Stop::Act(a) => {
                // Bring a control outside the visible part into view.
                if let Some((r, _)) = f.hits.iter().find(|h| h.1 == a) {
                    if r.y < HEADER_H {
                        f.scroll += r.y - HEADER_H - 8.0;
                    } else if r.bottom() > f.size.1 {
                        f.scroll += r.bottom() - f.size.1 + 12.0;
                    }
                    f.scroll = f.scroll.clamp(0.0, (f.content_h - f.size.1).max(0.0));
                }
                f.focus = Some(a);
                // SAFETY: a window of this thread.
                let _ = unsafe { SetFocus(Some(f.hwnd)) };
            }
        }
        self.layout_flyout();
    }

    // --- actions that belong to a panel ---------------------------------------------------------

    pub fn perform_in_flyout(&mut self, act: Act) {
        let now = self.store.now();
        let today = time::to_local(now);
        let mut text = None;
        let Some(f) = &mut self.flyout else { return };
        match (act, &mut f.view) {
            (Act::Filter(n), View::Search { filter, .. }) => {
                *filter = n;
                f.scroll = 0.0;
                return self.refresh_flyout();
            }
            (Act::Month(by), View::Calendar { year, month, .. }) => {
                let m = *year * 12 + *month as i32 - 1 + by;
                (*year, *month) = (m.div_euclid(12).clamp(1971, 9998), m.rem_euclid(12) as u32 + 1);
            }
            (Act::ThisMonth, View::Calendar { year, month, day }) => {
                (*year, *month) = (today.year, today.month);
                *day = (today.year, today.month, today.day);
            }
            (Act::Day(y, m, d), View::Calendar { year, month, day }) => {
                (*year, *month) = (y, m);
                *day = (y, m, d);
            }
            (Act::FormPriority(p), View::Details(form)) => form.priority = p,
            (Act::FormPin, View::Details(form)) => form.pinned = !form.pinned,
            (Act::FormDue(at), View::Details(_)) => text = Some((Field::Due, at)),
            (Act::FormRemind(at), View::Details(_)) => text = Some((Field::Remind, at)),
            (Act::RecordHotkey, View::Settings { recording, .. }) => {
                *recording = !*recording;
                // SAFETY: a window of this thread.
                let _ = unsafe { SetFocus(Some(f.hwnd)) };
            }
            (Act::ShowBackups, View::Settings { backups, .. }) => {
                *backups = if backups.is_some() { None } else { Some(backup::list(&data_dir()).unwrap_or_default()) };
            }
            (Act::FormAddUrl, View::Details(form)) => {
                let id = form.base.id;
                match App::typed_url(&self.field_text(Field::Url)) {
                    Ok(url) => {
                        self.attach(id, crate::core::LinkKind::Url, &url);
                        self.set_field(Field::Url, "");
                    }
                    Err(e) => self.form_error(e.to_string()),
                }
                return self.refresh_flyout();
            }
            (Act::FormSave, View::Details(_)) => {
                if let Err(e) = self.form_patch(true) {
                    self.form_error(e.to_string());
                    return self.layout_flyout();
                }
                return self.perform(Act::CloseFlyout);
            }
            _ => return,
        }
        if let Some((field, at)) = text {
            self.set_field(field, &at.map(time::editable).unwrap_or_default());
        }
        self.layout_flyout();
    }

    fn form_error(&mut self, text: String) {
        if let Some(Flyout { view: View::Details(form), .. }) = &mut self.flyout {
            form.error = Some(text);
        }
    }

    /// The differences between the form and the task it was opened on. With `strict` false an
    /// unreadable date is left out instead of blocking the rest.
    fn form_patch(&self, strict: bool) -> Result<Option<(Patch, bool)>> {
        let Some(View::Details(form)) = self.flyout.as_ref().map(|f| &f.view) else { return Ok(None) };
        let base = &form.base;
        let mut skipped = false;
        let mut date = |field, old: Option<i64>| -> Result<Option<Option<i64>>> {
            let text = self.field_text(field);
            if text.trim() == old.map(time::editable).unwrap_or_default() {
                return Ok(None);
            }
            if text.trim().is_empty() {
                return Ok(Some(None));
            }
            match time::parse(&text) {
                Ok(at) => Ok(Some(Some(at))),
                Err(e) if strict => Err(e),
                Err(_) => {
                    skipped = true;
                    Ok(None)
                }
            }
        };
        let (due_at, reminder_at) = (date(Field::Due, base.due_at)?, date(Field::Remind, base.reminder_at)?);
        let changed = |text: String, old: &str| (text.trim() != old).then_some(text);
        let title = changed(self.field_text(Field::Title), &base.title);
        if strict && title.as_ref().is_some_and(|t| t.trim().is_empty()) {
            return Err(Error::invalid("The task needs a title."));
        }
        let patch = Patch {
            title: title.filter(|t| !t.trim().is_empty()),
            notes: changed(self.field_text(Field::Notes).replace("\r\n", "\n"), &base.notes),
            project: changed(self.field_text(Field::Project), &base.project),
            priority: (form.priority != base.priority).then_some(form.priority),
            pinned: (form.pinned != base.pinned).then_some(form.pinned),
            due_at,
            reminder_at,
        };
        Ok(Some((patch, skipped)))
    }

    /// Saves the details form. Only edited fields are written, so changes made elsewhere to
    /// other fields survive. When both sides edited the same field the user's text is kept and
    /// the other version remains one Undo away.
    pub fn save_details(&mut self) {
        let Ok(Some((patch, skipped))) = self.form_patch(false) else { return };
        let Some(View::Details(form)) = self.flyout.as_ref().map(|f| &f.view) else { return };
        let base = form.base.clone();
        let mut overlap = false;
        if !patch.is_empty() {
            if let Ok(t) = self.store.get(base.id) {
                overlap = patch.title.is_some() && t.title != base.title
                    || patch.notes.is_some() && t.notes != base.notes
                    || patch.project.is_some() && t.project != base.project
                    || patch.due_at.is_some() && t.due_at != base.due_at
                    || patch.reminder_at.is_some() && t.reminder_at != base.reminder_at;
            }
            // Taken out while saving, because a successful save refreshes the open panel.
            let open = self.flyout.take();
            let saved = self.store.edit(base.id, &patch, None);
            let saved = self.settle(saved);
            self.flyout = open;
            if let (Some(t), Some(Flyout { view: View::Details(form), .. })) = (saved, &mut self.flyout) {
                form.links = t.links.clone();
                form.base = t;
            }
        }
        if overlap {
            self.say("Also changed elsewhere; yours kept", Some(("Undo", Act::Undo)));
        } else if skipped {
            self.say("A date was not understood", None);
        }
    }

    // --- input ------------------------------------------------------------------------------

    fn flyout_hit(&self, at: POINT) -> Option<Act> {
        let f = self.flyout.as_ref()?;
        let (x, y) = (at.x as f32 / f.scale, at.y as f32 / f.scale);
        // Later controls are drawn above earlier ones.
        f.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, a)| a.clone())
    }

    fn flyout_hover(&mut self, act: Option<Act>) {
        if let Some(f) = &mut self.flyout
            && f.hover != act
        {
            f.hover = act;
            // SAFETY: a window of this thread.
            let _ = unsafe { InvalidateRect(Some(f.hwnd), None, false) };
        }
    }

    fn flyout_wheel(&mut self, delta: i16) {
        if let Some(f) = &mut self.flyout {
            let max = (f.content_h - f.size.1).max(0.0);
            let to = (f.scroll - f32::from(delta) / 120.0 * 56.0).clamp(0.0, max);
            if to != f.scroll {
                f.scroll = to;
                self.layout_flyout();
            }
        }
    }

    fn flyout_enter(&mut self, field: Option<Field>) {
        match field {
            Some(Field::Search) => {
                let first = match self.flyout.as_ref().map(|f| &f.view) {
                    Some(View::Search { results, .. }) => results.first().map(|t| (t.id, t.is_active())),
                    _ => None,
                };
                if let Some((id, active)) = first {
                    self.perform(if active { Act::Reveal(id) } else { Act::Details(id) });
                }
            }
            Some(Field::DayTask) => self.perform(Act::AddOnDay),
            Some(Field::Url) => self.perform(Act::FormAddUrl),
            Some(_) => self.perform(Act::FormSave),
            None => {
                if let Some(a) = self.flyout.as_ref().and_then(|f| f.focus.clone()) {
                    self.perform(a);
                }
            }
        }
    }

    fn flyout_cancel(&mut self) {
        self.close_flyout(false);
        // SAFETY: a window of this thread.
        let _ = unsafe { SetForegroundWindow(self.hwnd) };
    }

    /// Records the next key combination as the global shortcut. Returns true when it was used.
    fn record_key(&mut self, key: u16) -> bool {
        let Some(Flyout { view: View::Settings { recording, .. }, .. }) = &mut self.flyout else { return false };
        if !*recording {
            return false;
        }
        let code = VIRTUAL_KEY(key);
        if matches!(code, VK_CONTROL | VK_MENU | VK_SHIFT | VK_LWIN | VK_RWIN) {
            return true;
        }
        *recording = false;
        if code == VK_ESCAPE {
            self.layout_flyout();
            return true;
        }
        let mut modifiers = HOT_KEY_MODIFIERS(0);
        for (vk, m) in [
            (VK_CONTROL, MOD_CONTROL),
            (VK_MENU, MOD_ALT),
            (VK_SHIFT, MOD_SHIFT),
            (VK_LWIN, MOD_WIN),
            (VK_RWIN, MOD_WIN),
        ] {
            if win::key_down(vk) {
                modifiers |= m;
            }
        }
        match Hotkey::new(modifiers, key) {
            None => self.fail(&Error::invalid("Use Ctrl, Alt or Win together with a letter, digit or function key.")),
            Some(new) => {
                let old = self.settings.hotkey.clone();
                self.update_settings(|s| s.hotkey = new.to_string());
                let monitor = ipc::find(Role::Monitor).is_some();
                if monitor && ipc::ask(Role::Monitor, ipc::QUERY_HOTKEY) != Some(1) {
                    self.update_settings(|s| s.hotkey = old);
                    self.fail(&Error::invalid(format!(
                        "{new} is already used by another application. Choose a different shortcut."
                    )));
                }
            }
        }
        let ok = ipc::ask(Role::Monitor, ipc::QUERY_HOTKEY) == Some(1);
        if let Some(Flyout { view: View::Settings { hotkey_ok, .. }, .. }) = &mut self.flyout {
            *hotkey_ok = ok;
        }
        self.layout_flyout();
        true
    }
}

/// Starting text, placeholder and length limit of a field.
fn field_setup(field: Field, view: &View) -> (String, &'static str, usize) {
    let base = match view {
        View::Details(f) => Some(&f.base),
        _ => None,
    };
    let text = |f: fn(&Task) -> String| base.map(f).unwrap_or_default();
    match field {
        Field::Search => (String::new(), "Search titles, notes, projects and links", 200),
        Field::DayTask => (String::new(), "New task for this day", 500),
        Field::Title => (text(|t| t.title.clone()), "Title", 500),
        Field::Notes => (text(|t| t.notes.clone()), "Notes", 20_000),
        Field::Project => (text(|t| t.project.clone()), "None", 100),
        Field::Due => (text(|t| t.due_at.map(time::editable).unwrap_or_default()), "YYYY-MM-DD HH:MM", 25),
        Field::Remind => (text(|t| t.reminder_at.map(time::editable).unwrap_or_default()), "YYYY-MM-DD HH:MM", 25),
        Field::Url => (String::new(), "https://", 2000),
    }
}

unsafe extern "system" fn flyout_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    use windows::Win32::UI::Controls::WM_MOUSELEAVE;
    let at = win::point(l);
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_CTLCOLOREDIT => return edit::colors(w),
        WM_PAINT => {
            if enter(|a| a.paint_flyout(hwnd)).is_none() {
                // SAFETY: validates the window; the state's owner repaints when it is done.
                return unsafe { DefWindowProcW(hwnd, msg, w, l) };
            }
        }
        WM_MOUSEMOVE => {
            enter(|a| {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: requests one leave message for this window.
                let _ = unsafe { TrackMouseEvent(&mut track) };
                let act = a.flyout_hit(at);
                a.flyout_hover(act);
            });
        }
        WM_MOUSELEAVE => {
            enter(|a| a.flyout_hover(None));
        }
        WM_LBUTTONDOWN => {
            enter(|a| {
                let act = a.flyout_hit(at);
                if let Some(f) = &mut a.flyout {
                    f.pressed = act;
                    f.focus = None;
                    // SAFETY: a window of this thread.
                    unsafe {
                        let _ = SetFocus(Some(hwnd));
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            });
        }
        WM_LBUTTONUP => {
            enter(|a| {
                let act = a.flyout_hit(at);
                let pressed = a.flyout.as_mut().and_then(|f| f.pressed.take());
                if let Some(act) = act.filter(|act| Some(act) == pressed.as_ref()) {
                    a.perform(act);
                }
                if let Some(f) = &a.flyout {
                    // SAFETY: a window of this thread.
                    let _ = unsafe { InvalidateRect(Some(f.hwnd), None, false) };
                }
            });
        }
        WM_MOUSEWHEEL => {
            enter(|a| a.flyout_wheel(win::high(w.0) as u16 as i16));
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let used = enter(|a| {
                if a.record_key(w.0 as u16) {
                    return true;
                }
                match VIRTUAL_KEY(w.0 as u16) {
                    VK_ESCAPE => a.flyout_cancel(),
                    VK_TAB => a.next_stop(win::key_down(VK_SHIFT)),
                    VK_RETURN | VK_SPACE => a.flyout_enter(None),
                    VK_DOWN | VK_NEXT => a.flyout_wheel(-120),
                    VK_UP | VK_PRIOR => a.flyout_wheel(120),
                    _ => return false,
                }
                true
            });
            if used != Some(true) {
                // SAFETY: default handling, which includes Alt+F4.
                return unsafe { DefWindowProcW(hwnd, msg, w, l) };
            }
        }
        edit::EDIT_KEY => {
            enter(|a| match VIRTUAL_KEY(w.0 as u16) {
                VK_ESCAPE => a.flyout_cancel(),
                VK_TAB => a.next_stop(win::key_down(VK_SHIFT)),
                _ => {
                    let field = a.flyout.as_ref().and_then(|f| f.field_of(HWND(l.0 as *mut _)));
                    a.flyout_enter(field);
                }
            });
        }
        WM_COMMAND => {
            let edit = HWND(l.0 as *mut _);
            match win::high(w.0) {
                EN_CHANGE => {
                    edit::follow_direction(edit);
                    enter(|a| {
                        if a.flyout.as_ref().and_then(|f| f.field_of(edit)) == Some(Field::Search) {
                            if let Some(f) = &mut a.flyout {
                                f.scroll = 0.0;
                            }
                            a.refresh_flyout();
                        }
                    });
                }
                EN_SETFOCUS | EN_KILLFOCUS => {
                    // SAFETY: a window of this thread.
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                _ => {}
            }
        }
        WM_ACTIVATE if win::low(w.0) == WA_INACTIVE => {
            // Posted: the window must not disappear while Windows is still switching.
            if let Some(widget) = ipc::find(Role::Widget) {
                win::post(widget, CLOSE_FLYOUT, hwnd.0 as usize, 0);
            }
        }
        // Alt+F4 closes the panel, not the application.
        WM_CLOSE => {
            enter(|a| a.close_flyout(true));
        }
        // SAFETY: default handling for everything else.
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    LRESULT(0)
}
