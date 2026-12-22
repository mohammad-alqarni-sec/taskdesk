//! Drawing the toolbar and panels, and handling the mouse and keyboard on them.

use super::actions::Act;
use super::flyout::Kind;
use super::gfx::{Align, Painter, Rect, Style};
use super::icons::{self, Icon, Mark};
use super::layout::{self, Button};
use super::overlay::Overlay;
use super::theme::{self, *};
use super::{App, Editing, T_SCROLL};
use crate::core::{Priority, Status, Task, time};
use crate::platform::win;
use crate::store::settings::Position;
use std::hash::{Hash, Hasher};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Hit {
    #[default]
    None,
    Button(Button),
    Toolbar,
    /// Right edge of the toolbar, which resizes the group.
    Edge,
    Notice,
    Header(Status),
    Row(i64),
    Check(i64),
    Link(i64),
    Panel(Status),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Drag {
    None,
    /// Pressed, but not moved past the system drag threshold yet.
    Pending {
        from: POINT,
        what: Hit,
    },
    Task {
        id: i64,
        version: i64,
        grip: POINT,
        target: Option<(Status, usize)>,
        at: POINT,
    },
    Group {
        grip: POINT,
    },
    Resize {
        grip: i32,
        width: f32,
    },
}

/// Where the pieces of one row go. Mirrored for right-to-left tasks.
pub struct RowParts {
    pub check: (f32, f32),
    pub marks: Vec<(Mark, Rect)>,
    pub due: Option<(String, Rect)>,
    pub text: Rect,
}

const CHECK_R: f32 = 8.0;
const CHECK_INSET: f32 = 21.0;

fn scale_point(p: POINT, scale: f32) -> (f32, f32) {
    (p.x as f32 / scale, p.y as f32 / scale)
}

fn cursor() -> POINT {
    let mut p = POINT::default();
    // SAFETY: `p` is live for the call.
    let _ = unsafe { GetCursorPos(&mut p) };
    p
}

impl App {
    pub fn row_parts(&self, t: &Task, row: Rect) -> RowParts {
        // The same places for every language: text at the left, circle at the right.
        let mut end = row.right() - CHECK_INSET - CHECK_R - 8.0;
        let mut marks = Vec::new();
        let mut take = |w: f32| {
            end -= w;
            Rect::new(end, row.y, w, row.h)
        };
        if !t.links.is_empty() {
            marks.push((Mark::Link, take(16.0).inset(1.0, 0.0)));
        }
        if t.pinned {
            marks.push((Mark::Pin, take(14.0).inset(1.0, 0.0)));
        }
        if t.priority == Priority::High {
            marks.push((Mark::High, take(10.0)));
        }
        let due = t.due_at.filter(|_| t.status != Status::Finish).map(|d| {
            let label = time::short_day(d, self.store.now());
            let w = label.chars().count() as f32 * self.settings.font_size * 0.4 + 6.0;
            (label, take(w))
        });
        let text = Rect::new(row.x + layout::PAD, row.y, (end - 4.0 - row.x - layout::PAD).max(20.0), row.h);
        let check = Rect::new(row.right() - CHECK_INSET, row.cy(), 0.0, 0.0);
        RowParts { check: (check.x, check.y), marks, due, text }
    }

    pub fn redraw(&mut self) {
        if self.visible
            && let Err(e) = self.paint()
        {
            // A drawing failure must not take the data down; try again from scratch next time.
            self.release();
            self.painted = None;
            self.shadow_key = None;
            self.fail(&e);
        }
    }

    /// Identifies the picture `draw` makes, or `None` while something passing is part of it.
    fn picture(&self) -> Option<u64> {
        let still = self.hover == Hit::None
            && self.pressed == Hit::None
            && self.focus.is_none()
            && self.drag == Drag::None
            && self.notice.is_none()
            && self.flyout.is_none();
        still.then(|| {
            let mut h = std::hash::DefaultHasher::new();
            let day = time::short_day(self.store.now(), 0);
            let state = (&self.tasks, &self.settings, &self.layout, self.selected, self.scale, self.origin, day);
            format!("{state:?}").hash(&mut h);
            h.finish()
        })
    }

    fn paint(&mut self) -> crate::core::Result<()> {
        let picture = self.picture();
        if picture.is_some() && picture == self.painted {
            return Ok(());
        }
        self.painted = None;
        self.gfx()?;
        let Some(gfx) = self.gfx.take() else { return Ok(()) };
        let px = |v: f32| (v * self.scale).ceil() as i32;
        let result = (|| -> crate::core::Result<_> {
            let l = &self.layout;
            let content = gfx.render(px(l.w), px(l.h), self.scale, |p| self.draw(p))?;
            content.present(self.hwnd, self.origin, 255)?;
            drop(content);
            let shapes: Vec<(Rect, f32)> = l.surfaces().collect();
            let key = (shapes, self.scale.to_bits());
            if self.shadow_key.as_ref() != Some(&key) {
                let s = super::shadow::render(&key.0, l.w, l.h, self.scale)?;
                s.present(self.shadow, self.shadow_origin(), 255)?;
                return Ok(Some(key));
            }
            self.move_windows();
            Ok(None)
        })();
        self.gfx = Some(gfx);
        if let Some(key) = result? {
            self.shadow_key = Some(key);
        }
        self.painted = picture;
        Ok(())
    }

    fn shadow_origin(&self) -> POINT {
        let m = (super::shadow::MARGIN * self.scale).round() as i32;
        POINT { x: self.origin.x - m, y: self.origin.y - m }
    }

    fn draw(&self, p: &Painter) {
        let l = &self.layout;
        let opacity = self.settings.opacity as f32 / 100.0;
        p.round_rect(l.toolbar, layout::TOOLBAR_RADIUS, TOOLBAR.alpha(opacity));
        if self.settings.collapsed {
            self.draw_counters(p);
        }
        match &self.notice {
            Some(_) if !self.settings.collapsed => self.draw_notice(p),
            _ => p.round_rect(l.handle, l.handle.h / 2.0, HANDLE),
        }
        for (b, r) in &l.buttons {
            self.draw_button(p, *b, *r);
        }
        for s in Status::ALL {
            self.draw_panel(p, s, opacity);
        }
    }

    fn draw_counters(&self, p: &Painter) {
        let mut x = 22.0;
        for s in Status::ALL {
            let y = layout::TOOLBAR_H / 2.0;
            p.circle(x, y, 5.5, theme::status(s));
            let n = self.column(s).count().to_string();
            p.text(
                &n,
                Style::new(self.settings.font_size, 600),
                Rect::new(x + 11.0, 0.0, 34.0, layout::TOOLBAR_H),
                TEXT,
            );
            x += 52.0;
        }
    }

    fn notice_rect(&self) -> Rect {
        let l = &self.layout;
        let left = l.buttons.iter().find(|b| b.0 == Button::Add).map_or(0.0, |b| b.1.right()) + 10.0;
        let right = l.buttons.iter().find(|b| b.0 == Button::Search).map_or(l.w, |b| b.1.x) - 10.0;
        Rect::new(left, 7.0, right - left, 30.0)
    }

    fn draw_notice(&self, p: &Painter) {
        let Some(n) = &self.notice else { return };
        let r = self.notice_rect();
        let style = Style::new(12.5, 400).align(Align::Center);
        match &n.action {
            Some((label, _)) => {
                let bold = Style::new(12.5, 600).align(Align::Right);
                let w = p.gfx.measure(label, bold, 200.0).0 + 6.0;
                p.text(&n.text, style, Rect { w: r.w - w, ..r }, TEXT_LOW);
                p.text(label, bold, Rect::new(r.right() - w, r.y, w, r.h), TEXT);
            }
            None => p.text(&n.text, style, r, TEXT_LOW),
        }
    }

    fn draw_button(&self, p: &Painter, b: Button, r: Rect) {
        let hit = Hit::Button(b);
        let open = self.flyout.as_ref().is_some_and(|f| Some(f.kind()) == kind_of(b));
        let fill = if self.pressed == hit {
            BUTTON_PRESSED
        } else if self.hover == hit || open {
            BUTTON_HOVER
        } else {
            BUTTON
        };
        let radius = if b == Button::Add { r.h / 2.0 } else { 9.0 };
        p.round_rect(r, radius, fill);
        if self.focus == Some(b) {
            p.round_outline(r.inset(0.75, 0.75), radius, 1.5, FOCUS);
        }
        match b {
            Button::Add => {
                icons::draw(p, Icon::Plus, Rect::new(r.x + 9.0, r.y + 3.0, 24.0, 24.0), 1.0);
                let text = Rect::new(r.x + 41.0, r.y, r.w - 43.0, r.h);
                p.text("Add task", Style::new(self.settings.font_size, 600), text, TEXT);
            }
            Button::Search => icons::draw(p, Icon::Search, r, 1.0),
            Button::Calendar => icons::draw(p, Icon::Calendar, r, 1.0),
            Button::Bell => {
                icons::draw(p, Icon::Bell, r, 1.0);
                if self.overdue() > 0 {
                    p.circle(r.right() - 8.0, r.y + 8.0, 4.6, fill);
                    p.circle(r.right() - 8.0, r.y + 8.0, 3.2, TEXT);
                }
            }
            Button::Settings => icons::draw(p, Icon::Sliders, r, 1.0),
            Button::Collapse if self.settings.collapsed => icons::draw(p, Icon::ChevronUp, r, 1.0),
            Button::Collapse => icons::draw(p, Icon::ChevronDown, r, 1.0),
        }
    }

    /// Tasks past their due date or reminder.
    pub fn overdue(&self) -> usize {
        let now = self.store.now();
        let past = |t: &Option<i64>| t.is_some_and(|t| t < now);
        self.tasks.iter().filter(|t| t.status != Status::Finish && (past(&t.due_at) || past(&t.reminder_at))).count()
    }

    fn draw_panel(&self, p: &Painter, s: Status, opacity: f32) {
        let Some(panel) = self.layout.panel(s) else { return };
        let r = panel.rect;
        let target = match &self.drag {
            Drag::Task { target: Some((c, i)), .. } if *c == s => Some(*i),
            _ => None,
        };
        let fill = if target.is_some() { PANEL_TARGET } else { PANEL };
        p.round_rect(r, layout::PANEL_RADIUS, fill.alpha(opacity));
        let font = self.settings.font_size;

        // Header: status dot, title and count. Always left to right.
        let head = Style::new(font + 0.5, 600);
        p.circle(r.x + 25.5, r.y + 20.5, 5.6, theme::status(s));
        let title = Rect::new(r.x + 45.0, r.y + 6.0, r.w - 60.0, 29.0);
        p.text(s.title(), head, title, TEXT);
        let w = p.gfx.measure(s.title(), head, 400.0).0;
        let count = self.column(s).count().to_string();
        p.text(&count, Style::new(font + 0.5, 600), Rect { x: title.x + w + 14.0, w: 50.0, ..title }, TEXT_MUTED);

        let _clip = p.clip(panel.list);
        if panel.rows == 0 && target.is_none() {
            let row = Rect::new(r.x + layout::PAD, panel.list.y, r.w - 2.0 * layout::PAD, self.layout.row_h);
            p.text(empty_text(s), Style::new(font - 1.5, 400), row, TEXT_MUTED);
        }
        for (i, t) in self.column(s).enumerate() {
            let Some(row) = self.layout.row(s, i) else { continue };
            if row.bottom() > panel.list.y && row.y < panel.list.bottom() {
                self.draw_row(p, t, row);
            }
        }
        if let Some(i) = target {
            let y = panel.list.y + i as f32 * self.layout.row_h - panel.scroll;
            let y = y.clamp(panel.list.y + 1.0, panel.list.bottom() - 1.0);
            p.stroke(&[(r.x + layout::PAD, y), (r.right() - layout::PAD, y)], 2.0, FOCUS);
        }
        if panel.max_scroll > 0.0 {
            let share = panel.list.h / (panel.list.h + panel.max_scroll);
            let h = (panel.list.h * share).max(16.0);
            let y = panel.list.y + (panel.list.h - h) * panel.scroll / panel.max_scroll;
            p.round_rect(Rect::new(r.right() - 5.5, y, 3.0, h), 1.5, HANDLE);
        }
    }

    fn draw_row(&self, p: &Painter, t: &Task, row: Rect) {
        let dragged = matches!(&self.drag, Drag::Task { id, .. } if *id == t.id);
        let hovered = matches!(self.hover, Hit::Row(id) | Hit::Check(id) | Hit::Link(id) if id == t.id);
        if self.selected == Some(t.id) && !dragged {
            p.round_rect(row.inset(7.0, 1.0), 7.0, ROW_SELECTED);
        } else if hovered && !dragged {
            p.round_rect(row.inset(7.0, 1.0), 7.0, ROW_HOVER);
        }
        self.draw_row_content(p, t, row, if dragged { 0.35 } else { 1.0 });
    }

    fn draw_row_content(&self, p: &Painter, t: &Task, row: Rect, fade: f32) {
        let done = t.status == Status::Finish;
        let parts = self.row_parts(t, row);
        let color = if done {
            TEXT_DONE
        } else if t.priority == Priority::Low {
            TEXT_LOW
        } else {
            TEXT
        };
        let weight = if t.priority == Priority::Low { 400 } else { 600 };
        let style = Style::new(self.settings.font_size, weight);
        p.text(&t.title, style, parts.text, color.alpha(fade));
        if let Some((label, r)) = &parts.due {
            let late = t.due_at.is_some_and(|d| d < self.store.now());
            let style = Style::new(self.settings.font_size * 0.76, if late { 700 } else { 400 }).align(Align::Center);
            p.text(label, style, *r, if late { TEXT } else { TEXT_MUTED }.alpha(fade));
        }
        for (m, r) in &parts.marks {
            let hot = *m == Mark::Link && self.hover == Hit::Link(t.id);
            icons::mark(p, *m, *r, if hot || *m == Mark::High { TEXT } else { theme::RING }.alpha(fade));
        }
        let hot = self.hover == Hit::Check(t.id);
        if fade == 1.0 {
            icons::check(p, parts.check.0, parts.check.1, CHECK_R, done, hot);
        }
    }

    // --- hit testing ------------------------------------------------------------------------

    fn hit(&self, at: POINT) -> Hit {
        let (x, y) = scale_point(at, self.scale);
        let l = &self.layout;
        if l.toolbar.contains(x, y) {
            if let Some((b, _)) = l.buttons.iter().find(|(_, r)| r.contains(x, y)) {
                return Hit::Button(*b);
            }
            if !self.settings.collapsed && x > l.toolbar.w - 7.0 {
                return Hit::Edge;
            }
            let action = self.notice.as_ref().is_some_and(|n| n.action.is_some());
            if action && !self.settings.collapsed && self.notice_rect().contains(x, y) {
                return Hit::Notice;
            }
            return Hit::Toolbar;
        }
        if let Some((s, i)) = l.row_at(x, y) {
            let (Some(t), Some(row)) = (self.column(s).nth(i), l.row(s, i)) else { return Hit::Panel(s) };
            let parts = self.row_parts(t, row);
            if (x - parts.check.0).abs() <= 14.0 {
                return Hit::Check(t.id);
            }
            if parts.marks.iter().any(|(m, r)| *m == Mark::Link && r.inset(-2.0, 0.0).contains(x, y)) {
                return Hit::Link(t.id);
            }
            return Hit::Row(t.id);
        }
        for s in Status::ALL {
            if l.header(s).is_some_and(|r| r.contains(x, y)) {
                return Hit::Header(s);
            }
            if l.panel(s).is_some_and(|p| p.rect.contains(x, y)) {
                return Hit::Panel(s);
            }
        }
        Hit::None
    }

    pub fn cursor(&self) -> bool {
        let id = match (&self.drag, self.hover) {
            (Drag::Resize { .. }, _) | (Drag::None, Hit::Edge) if !self.settings.locked => IDC_SIZEWE,
            (Drag::Group { .. }, _) => IDC_SIZEALL,
            (Drag::Task { target: None, .. }, _) => IDC_NO,
            _ => return false,
        };
        // SAFETY: system cursors are shared and never freed.
        unsafe {
            SetCursor(LoadCursorW(None, id).ok());
        }
        true
    }

    // --- mouse ------------------------------------------------------------------------------

    pub fn mouse_move(&mut self, at: POINT) {
        let screen = POINT { x: at.x + self.origin.x, y: at.y + self.origin.y };
        match self.drag.clone() {
            Drag::None => {
                let hit = self.hit(at);
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_HOVER,
                    hwndTrack: self.hwnd,
                    dwHoverTime: 500,
                };
                // SAFETY: requests one leave and one hover message for this window.
                let _ = unsafe { TrackMouseEvent(&mut track) };
                if hit != self.hover {
                    self.hover = hit;
                    self.hide_tip();
                    self.redraw();
                }
            }
            Drag::Pending { from, what } => {
                // SAFETY: no preconditions.
                let (dx, dy) = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
                if (at.x - from.x).abs() > dx || (at.y - from.y).abs() > dy {
                    self.begin_drag(from, what);
                    self.mouse_move(at);
                }
            }
            Drag::Task { grip, .. } => {
                self.drag_over(at);
                if let Some(g) = &self.ghost {
                    g.move_to(POINT { x: screen.x - grip.x, y: screen.y - grip.y });
                }
            }
            Drag::Group { grip } => self.move_group(screen, grip),
            Drag::Resize { grip, width } => {
                let w = width + (screen.x - grip) as f32 / self.scale;
                self.settings.width = w.clamp(crate::store::Settings::WIDTH.0, crate::store::Settings::WIDTH.1).round();
                self.relayout();
                self.redraw();
            }
        }
    }

    pub fn mouse_down(&mut self, at: POINT) {
        self.commit_editor();
        self.hide_tip();
        let hit = self.hit(at);
        self.pressed = hit;
        self.hover = hit;
        self.focus = None;
        match hit {
            Hit::Row(id) | Hit::Check(id) | Hit::Link(id) => self.selected = Some(id),
            _ => self.selected = None,
        }
        if matches!(hit, Hit::Row(_) | Hit::Toolbar | Hit::Edge | Hit::Header(_)) {
            self.drag = Drag::Pending { from: at, what: hit };
        }
        // Capture keeps the drag alive across gaps, panels and monitors.
        // SAFETY: a window of this thread.
        unsafe { SetCapture(self.hwnd) };
        self.redraw();
    }

    pub fn mouse_up(&mut self, at: POINT) {
        // The button's own position decides, not the last movement seen before it.
        if !matches!(self.drag, Drag::None | Drag::Pending { .. }) {
            self.mouse_move(at);
        }
        let pressed = std::mem::take(&mut self.pressed);
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        // SAFETY: the resulting WM_CAPTURECHANGED finds the state borrowed and is ignored.
        let _ = unsafe { ReleaseCapture() };
        match drag {
            Drag::Task { id, version, target, .. } => self.drop_task(id, version, target),
            Drag::Group { .. } => self.drop_group(),
            Drag::Resize { .. } => {
                let width = self.settings.width;
                self.settings.width = 0.0; // force the new value to be written
                self.update_settings(|s| s.width = width);
            }
            Drag::None | Drag::Pending { .. } => {
                self.hover = self.hit(at);
                if self.hover == pressed {
                    match pressed {
                        Hit::Button(b) => self.press(b),
                        Hit::Check(id) => self.perform(Act::Toggle(id)),
                        Hit::Link(id) => self.perform(Act::OpenLinks(id)),
                        Hit::Notice => {
                            if let Some((_, act)) = self.notice.take().and_then(|n| n.action) {
                                self.perform(act);
                            }
                        }
                        _ => {}
                    }
                }
                self.redraw();
            }
        }
    }

    pub fn double_click(&mut self, at: POINT) {
        match self.hit(at) {
            Hit::Row(id) => self.perform(Act::EditTitle(id)),
            Hit::Panel(s) if s != Status::Finish => self.perform(Act::Add(s)),
            // A fast second click on a control is still a click.
            _ => self.mouse_down(at),
        }
    }

    pub fn right_click(&mut self, at: POINT) {
        self.commit_editor();
        let screen = POINT { x: at.x + self.origin.x, y: at.y + self.origin.y };
        match self.hit(at) {
            Hit::Row(id) | Hit::Check(id) | Hit::Link(id) => {
                self.selected = Some(id);
                self.redraw();
                self.task_menu(id, screen);
            }
            Hit::None => {}
            _ => self.board_menu(screen),
        }
    }

    pub fn mouse_leave(&mut self) {
        if matches!(self.drag, Drag::None) && self.hover != Hit::None {
            self.hover = Hit::None;
            self.hide_tip();
            self.redraw();
        }
    }

    pub fn wheel(&mut self, screen: POINT, delta: i16) {
        let at = POINT { x: screen.x - self.origin.x, y: screen.y - self.origin.y };
        let (x, y) = scale_point(at, self.scale);
        let over = Status::ALL.into_iter().find(|s| self.layout.panel(*s).is_some_and(|p| p.rect.contains(x, y)));
        if let Some(s) = over {
            self.scroll_by(s, -f32::from(delta) / 120.0 * 2.0 * self.layout.row_h);
        }
    }

    fn scroll_by(&mut self, s: Status, by: f32) -> bool {
        let before = self.scroll[s.index()];
        self.scroll[s.index()] = before + by;
        self.relayout();
        let moved = self.scroll[s.index()] != before;
        if moved {
            self.hide_tip();
            self.redraw();
            self.place_editor(false);
        }
        moved
    }

    // --- dragging ---------------------------------------------------------------------------

    fn begin_drag(&mut self, from: POINT, what: Hit) {
        self.hide_tip();
        match what {
            Hit::Row(id) => {
                let found = self.task(id).cloned().and_then(|t| {
                    let i = self.column(t.status).position(|x| x.id == id)?;
                    Some((self.layout.row(t.status, i)?, t))
                });
                let Some((row, task)) = found else { return };
                let screen = self.to_screen(row);
                let grip = POINT { x: from.x + self.origin.x - screen.left, y: from.y + self.origin.y - screen.top };
                self.drag = Drag::Task { id, version: task.version, grip, target: None, at: from };
                self.close_flyout(true);
                if self.ghost.is_none() {
                    self.ghost = Overlay::new().ok();
                }
                let _ = self.gfx();
                if let (Some(ghost), Some(gfx)) = (&self.ghost, &self.gfx) {
                    let shape = Rect::new(0.0, 0.0, row.w, row.h + 4.0);
                    ghost.show(
                        gfx,
                        POINT { x: screen.left, y: screen.top },
                        (shape.w, shape.h),
                        self.scale,
                        235,
                        |p| {
                            p.round_rect(shape, 9.0, BUTTON_HOVER);
                            self.draw_row_content(p, &task, Rect::new(0.0, 2.0, row.w, row.h), 1.0);
                        },
                    );
                }
                // Scrolls near the edges of a list; stops with the drag.
                // SAFETY: a window timer without a callback.
                unsafe { SetTimer(Some(self.hwnd), T_SCROLL, 40, None) };
            }
            _ if self.settings.locked => {
                self.drag = Drag::None;
                self.say("Position is locked", Some(("Unlock", Act::Unlock)));
            }
            Hit::Edge => {
                self.close_flyout(true);
                self.drag = Drag::Resize { grip: from.x + self.origin.x, width: self.layout.w };
            }
            _ => {
                self.close_flyout(true);
                self.drag = Drag::Group { grip: from };
            }
        }
        self.cursor();
    }

    fn drag_over(&mut self, now: POINT) {
        let (x, y) = scale_point(now, self.scale);
        let over = self.layout.drop_at(x, y);
        if let Drag::Task { target, at, .. } = &mut self.drag {
            *at = now;
            if *target != over {
                *target = over;
                self.cursor();
                self.redraw();
            }
        }
    }

    pub fn auto_scroll(&mut self) {
        let Drag::Task { at, .. } = self.drag else {
            // SAFETY: a timer of this window.
            let _ = unsafe { KillTimer(Some(self.hwnd), T_SCROLL) };
            return;
        };
        let (x, y) = scale_point(at, self.scale);
        let edge = 18.0;
        for s in Status::ALL {
            let Some(p) = self.layout.panel(s).filter(|p| p.max_scroll > 0.0) else { continue };
            if x < p.rect.x || x >= p.rect.right() {
                continue;
            }
            let by = if y > p.rect.y && y < p.list.y + edge {
                -5.0
            } else if y > p.list.bottom() - edge && y < p.rect.bottom() + edge {
                5.0
            } else {
                continue;
            };
            if self.scroll_by(s, by) {
                self.drag_over(at);
            }
        }
    }

    fn drop_task(&mut self, id: i64, version: i64, target: Option<(Status, usize)>) {
        self.ghost = None;
        // SAFETY: a timer of this window.
        let _ = unsafe { KillTimer(Some(self.hwnd), T_SCROLL) };
        // Outside every column: the task simply stays where it was.
        let Some((to, index)) = target else { return self.redraw() };
        let Some(from) = self.task(id).map(|t| t.status) else { return self.redraw() };
        let old = self.column(from).position(|t| t.id == id);
        // The indicator counts the dragged task itself; the store does not.
        let index = if from == to && old.is_some_and(|o| o < index) { index - 1 } else { index };
        if from == to && old == Some(index) {
            return self.redraw();
        }
        let result = self.store.move_to(id, to, Some(index), Some(version));
        if self.settle(result).is_some() {
            self.selected = Some(id);
            self.redraw();
        }
    }

    pub fn cancel_drag(&mut self) {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        self.pressed = Hit::None;
        self.ghost = None;
        if drag == Drag::None {
            return;
        }
        // SAFETY: releases this window's capture and timer.
        unsafe {
            let _ = KillTimer(Some(self.hwnd), T_SCROLL);
            if GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
        }
        // The saved width and position were not touched yet.
        if let Drag::Resize { width, .. } = drag {
            self.settings.width = width;
        }
        self.place();
        self.redraw();
        self.move_windows();
    }

    fn move_group(&mut self, at: POINT, grip: POINT) {
        let m = win::monitor_at(at);
        let to = POINT { x: at.x - grip.x, y: at.y - grip.y };
        let (w, h) = ((self.layout.w * self.scale) as i32, (self.layout.h * self.scale) as i32);
        self.origin = to;
        if self.settings.snap {
            let (margin, reach) = ((24.0 * self.scale) as i32, (9.0 * self.scale) as i32);
            self.origin.x = layout::snap(to.x, w, m.work.left, m.work.right, margin, reach);
            self.origin.y = layout::snap(to.y, h, m.work.top, m.work.bottom, margin, reach);
        }
        self.move_windows();
    }

    fn move_windows(&self) {
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        let s = self.shadow_origin();
        // SAFETY: windows of this thread.
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, self.origin.x, self.origin.y, 0, 0, flags);
            let _ = SetWindowPos(self.shadow, None, s.x, s.y, 0, 0, flags);
        }
    }

    fn drop_group(&mut self) {
        let m = win::monitor_at(self.center());
        self.scale = m.dpi as f32 / 96.0;
        self.confine(&m.work);
        let position = Position {
            monitor: m.name,
            x: (self.origin.x - m.work.left) as f32 / self.scale,
            y: (self.origin.y - m.work.top) as f32 / self.scale,
        };
        self.update_settings(|s| s.position = Some(position));
    }

    // --- tooltips ---------------------------------------------------------------------------

    fn tip_text(&self) -> Option<String> {
        Some(match self.hover {
            Hit::Button(b) => match b {
                Button::Add => "Add task (Enter)".into(),
                Button::Search => "Search (Ctrl+F)".into(),
                Button::Calendar => "Calendar".into(),
                Button::Bell => "Reminders".into(),
                Button::Settings => "Settings".into(),
                Button::Collapse if self.settings.collapsed => "Expand".into(),
                Button::Collapse => "Collapse".into(),
            },
            Hit::Check(id) if self.task(id)?.status == Status::Finish => "Reopen".into(),
            Hit::Check(_) => "Mark as finished".into(),
            Hit::Link(id) => self.task(id)?.links.iter().map(|l| l.label.as_str()).collect::<Vec<_>>().join("\n"),
            Hit::Edge => "Drag to resize".into(),
            Hit::Row(id) => {
                let t = self.task(id)?;
                let i = self.column(t.status).position(|x| x.id == id)?;
                let room = self.row_parts(t, self.layout.row(t.status, i)?).text.w;
                let style = Style::new(self.settings.font_size, 600);
                let cut = self.gfx.as_ref()?.measure(&t.title, style, 10_000.0).0 > room;
                let mut lines = Vec::new();
                if cut {
                    lines.push(t.title.clone());
                }
                if let Some(d) = t.due_at.filter(|_| t.status != Status::Finish) {
                    lines.push(format!("Due {}", time::friendly(d, self.store.now())));
                }
                if lines.is_empty() {
                    return None;
                }
                lines.join("\n")
            }
            _ => return None,
        })
    }

    pub fn show_tip(&mut self) {
        if self.drag != Drag::None || self.modal > 0 {
            return;
        }
        let Some(text) = self.tip_text() else { return };
        if self.tip.is_none() {
            self.tip = Overlay::new().ok();
        }
        let (Some(tip), Some(gfx)) = (&self.tip, &self.gfx) else { return };
        let style = Style::new(12.5, 400).wrap();
        let (w, h) = gfx.measure(&text, style, 300.0);
        let size = (w.ceil() + 20.0, h.ceil() + 12.0);
        let c = cursor();
        let work = win::monitor_at(c).work;
        let px = |v: f32| (v * self.scale) as i32;
        let at = POINT {
            x: layout::keep_inside(c.x, px(size.0), work.left, work.right),
            y: if c.y + px(24.0 + size.1) > work.bottom { c.y - px(size.1 + 8.0) } else { c.y + px(22.0) },
        };
        tip.show(gfx, at, size, self.scale, 255, |p| {
            let r = Rect::new(0.0, 0.0, size.0, size.1);
            p.round_rect(r, 7.0, BUTTON_HOVER);
            p.text(&text, style, r.inset(10.0, 6.0), TEXT);
        });
    }

    pub fn hide_tip(&mut self) {
        self.tip = None;
    }

    // --- buttons and keyboard -----------------------------------------------------------------

    pub fn press(&mut self, b: Button) {
        match b {
            Button::Add => self.perform(Act::Add(Status::Todo)),
            Button::Collapse => {
                self.close_flyout(true);
                self.update_settings(|s| s.collapsed = !s.collapsed);
            }
            _ => {
                if let Some(kind) = kind_of(b) {
                    self.toggle_flyout(kind);
                }
            }
        }
    }

    /// The task before or after the selection, staying in its column.
    fn neighbour(&self, step: isize) -> Option<i64> {
        let visible = |s: &Status| self.layout.panel(*s).is_some();
        let Some(t) = self.selected.and_then(|id| self.task(id)) else {
            return Status::ALL.into_iter().filter(visible).find_map(|s| self.column(s).next().map(|t| t.id));
        };
        let i = self.column(t.status).position(|x| x.id == t.id)? as isize + step;
        self.column(t.status).nth(usize::try_from(i).ok()?).map(|t| t.id)
    }

    fn beside(&self, step: isize) -> Option<i64> {
        let t = self.task(self.selected?)?;
        let row = self.column(t.status).position(|x| x.id == t.id)?;
        let mut c = t.status.index() as isize + step;
        while let Some(s) = usize::try_from(c).ok().and_then(|c| Status::ALL.get(c)) {
            let n = self.column(*s).count();
            if n > 0 && self.layout.panel(*s).is_some() {
                return self.column(*s).nth(row.min(n - 1)).map(|t| t.id);
            }
            c += step;
        }
        None
    }

    pub fn key(&mut self, key: u16) {
        let key = VIRTUAL_KEY(key);
        let ctrl = win::key_down(VK_CONTROL);
        if key == VK_ESCAPE {
            if self.drag != Drag::None {
                return self.cancel_drag();
            }
            self.selected = None;
            self.focus = None;
            self.notice = None;
            return self.redraw();
        }
        if self.drag != Drag::None {
            return;
        }
        self.hide_tip();
        let selected = self.selected;
        match (key, ctrl) {
            (VK_Z, true) => self.perform(Act::Undo),
            (VK_F, true) => self.toggle_flyout(Kind::Search),
            (VK_N, true) => self.perform(Act::Add(Status::Todo)),
            (VK_TAB, _) => self.next_button(win::key_down(VK_SHIFT)),
            (VK_RETURN | VK_SPACE, _) if self.focus.is_some() => {
                if let Some(b) = self.focus {
                    self.press(b);
                }
            }
            (VK_RETURN, _) => self.perform(Act::Add(Status::Todo)),
            (VK_UP | VK_DOWN, true) => {
                if let Some(id) = selected {
                    self.perform(Act::Shift(id, if key == VK_UP { -1 } else { 1 }));
                }
            }
            (VK_LEFT | VK_RIGHT, true) => {
                if let Some(t) = selected.and_then(|id| self.task(id)) {
                    let to = t.status.index() as isize + if key == VK_LEFT { -1 } else { 1 };
                    if let Some(s) = usize::try_from(to).ok().and_then(|i| Status::ALL.get(i)) {
                        let id = t.id;
                        self.perform(Act::Move(id, *s));
                    }
                }
            }
            (VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT, false) => {
                self.focus = None;
                let next = match key {
                    VK_UP => self.neighbour(-1),
                    VK_DOWN => self.neighbour(1),
                    VK_LEFT => self.beside(-1),
                    _ => self.beside(1),
                };
                if let Some(id) = next {
                    self.reveal(id);
                }
            }
            _ => {
                let Some(id) = selected else { return };
                match key {
                    VK_F2 => self.perform(Act::EditTitle(id)),
                    VK_SPACE => self.perform(Act::Toggle(id)),
                    VK_DELETE => self.perform(Act::Delete(id)),
                    VK_F4 => self.perform(Act::Details(id)),
                    _ => {}
                }
            }
        }
    }

    fn next_button(&mut self, back: bool) {
        let mut order: Vec<Button> = self.layout.buttons.iter().map(|b| b.0).collect();
        order.sort_by_key(|b| Button::ALL.iter().position(|x| x == b));
        let n = order.len();
        let i = self.focus.and_then(|f| order.iter().position(|b| *b == f));
        let next = match (i, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        self.focus = Some(order[next]);
        self.selected = None;
        self.redraw();
    }

    /// The menu key opens the menu beside the selected task.
    pub fn context_key(&mut self) {
        let at = self.selected.and_then(|id| {
            let t = self.task(id)?;
            let i = self.column(t.status).position(|x| x.id == id)?;
            Some((id, self.to_screen(self.layout.row(t.status, i)?)))
        });
        match at {
            Some((id, r)) => self.task_menu(id, POINT { x: r.left + 40, y: r.bottom }),
            None => {
                let r = self.to_screen(self.layout.toolbar);
                self.board_menu(POINT { x: r.left + 40, y: r.bottom });
            }
        }
    }

    /// Another process changed the tasks.
    pub fn data_changed(&mut self) {
        let dragging = match &self.drag {
            Drag::Task { id, version, .. } => Some((*id, *version)),
            _ => None,
        };
        if !self.visible {
            return;
        }
        self.reload();
        if let Some((id, version)) = dragging
            && self.task(id).is_none_or(|t| t.version != version)
        {
            self.cancel_drag();
            self.say("Changed elsewhere, reloaded", None);
        }
    }

    pub fn start_title_edit(&mut self, id: i64) {
        if let Some(t) = self.task(id).cloned() {
            self.reveal(id);
            self.start_editor(Editing { task: Some((id, t.version)), column: t.status }, &t.title, true);
        }
    }

    /// Screen rectangle of a toolbar button, for anchoring panels.
    pub fn button_rect(&self, b: Button) -> RECT {
        let r = self.layout.buttons.iter().find(|x| x.0 == b).map_or(self.layout.toolbar, |x| x.1);
        self.to_screen(r)
    }
}

pub fn kind_of(b: Button) -> Option<Kind> {
    match b {
        Button::Search => Some(Kind::Search),
        Button::Calendar => Some(Kind::Calendar),
        Button::Bell => Some(Kind::Reminders),
        Button::Settings => Some(Kind::Settings),
        Button::Add | Button::Collapse => None,
    }
}

fn empty_text(s: Status) -> &'static str {
    match s {
        Status::Todo => "No tasks yet",
        Status::InProgress => "Nothing in progress",
        Status::Finish => "Nothing finished yet",
    }
}
