//! What each flyout shows. A small immediate-mode layer: drawing a control also records its
//! rectangle and action, so there is no second copy of the layout for hit testing.

use super::App;
use super::actions::{Act, Flag, Knob};
use super::flyout::{Field, Flyout, Form, HEADER_H, Stop, View};
use super::gfx::{Align, Painter, Rect, Style};
use super::icons::{self, Icon};
use super::theme::*;
use crate::core::{LinkKind, Priority, Status, Task, time};
use crate::store::{Settings, settings::Mode};

const PAD: f32 = 16.0;

pub struct Ui<'a> {
    p: &'a Painter<'a>,
    w: f32,
    h: f32,
    y: f32,
    scroll: f32,
    title: String,
    pub hits: Vec<(Rect, Act)>,
    pub stops: Vec<Stop>,
    pub fields: Vec<(Field, Rect)>,
    hover: Option<Act>,
    pressed: Option<Act>,
    focus: Option<Act>,
    focused_field: Option<Field>,
}

struct Look {
    fill: Color,
    focus: bool,
}

const BODY: Style = Style::new(13.0, 400);
const STRONG: Style = Style::new(13.0, 600);
const SMALL: Style = Style::new(11.5, 400);

impl<'a> Ui<'a> {
    pub fn new(p: &'a Painter<'a>, w: f32, h: f32, scroll: f32, f: &Flyout) -> Ui<'a> {
        Ui {
            p,
            w,
            h,
            y: HEADER_H - scroll,
            scroll,
            title: String::new(),
            hits: Vec::new(),
            stops: Vec::new(),
            fields: Vec::new(),
            hover: f.hover.clone(),
            pressed: f.pressed.clone(),
            focus: f.focus.clone(),
            focused_field: f.focused_field(),
        }
    }

    /// Draws the fixed header over the scrolled content and returns the full height.
    pub fn finish(&mut self) -> f32 {
        let content = self.y + self.scroll + 14.0;
        self.hits.retain(|(r, _)| r.bottom() > HEADER_H);
        self.p.round_rect(Rect::new(0.0, 0.0, self.w, HEADER_H), 0.0, PANEL);
        let title = std::mem::take(&mut self.title);
        self.p.text(&title, Style::new(15.0, 600), Rect::new(PAD, 4.0, self.w - 70.0, HEADER_H - 6.0), TEXT);
        self.icon_button(Rect::new(self.w - 42.0, 9.0, 28.0, 28.0), Icon::Close, Act::CloseFlyout);
        if content > self.h + 1.0 {
            let track = self.h - HEADER_H - 8.0;
            let bar = (track * self.h / content).max(24.0);
            let y = HEADER_H + (track - bar) * self.scroll / (content - self.h);
            self.p.round_rect(Rect::new(self.w - 6.0, y, 3.0, bar), 1.5, HANDLE);
        }
        content
    }

    fn inner(&self, h: f32) -> Rect {
        Rect::new(PAD, self.y, self.w - 2.0 * PAD, h)
    }

    /// Registers a control and returns how to draw it.
    fn control(&mut self, r: Rect, act: Act) -> Look {
        let on = |a: &Option<Act>| a.as_ref() == Some(&act);
        let fill = if on(&self.pressed) {
            BUTTON_PRESSED
        } else if on(&self.hover) {
            BUTTON_HOVER
        } else {
            BUTTON
        };
        let focus = on(&self.focus);
        self.stops.push(Stop::Act(act.clone()));
        self.hits.push((r, act));
        Look { fill, focus }
    }

    fn outline(&self, r: Rect, radius: f32, focus: bool) {
        if focus {
            self.p.round_outline(r.inset(0.75, 0.75), radius, 1.5, FOCUS);
        }
    }

    fn button(&mut self, r: Rect, label: &str, act: Act) {
        let look = self.control(r, act);
        self.p.round_rect(r, 7.0, look.fill);
        self.outline(r, 7.0, look.focus);
        self.p.text(label, Style::new(12.5, 600).align(Align::Center), r.inset(6.0, 0.0), TEXT);
    }

    fn icon_button(&mut self, r: Rect, icon: Icon, act: Act) {
        let look = self.control(r, act);
        self.p.round_rect(r, 7.0, look.fill);
        self.outline(r, 7.0, look.focus);
        icons::draw(self.p, icon, r, 1.0);
    }

    /// Buttons that share the row equally.
    fn button_row(&mut self, items: Vec<(&str, Act)>) {
        let r = self.inner(28.0);
        let gap = 6.0;
        let w = (r.w - gap * (items.len() - 1) as f32) / items.len() as f32;
        for (i, (label, act)) in items.into_iter().enumerate() {
            self.button(Rect::new(r.x + i as f32 * (w + gap), r.y, w, r.h), label, act);
        }
        self.y += 34.0;
    }

    /// One choice out of several.
    fn segments(&mut self, items: Vec<(&str, bool, Act)>) {
        let r = self.inner(30.0);
        self.p.round_rect(r, 8.0, BUTTON);
        let w = (r.w - 4.0) / items.len() as f32;
        for (i, (label, on, act)) in items.into_iter().enumerate() {
            let c = Rect::new(r.x + 2.0 + i as f32 * w, r.y + 2.0, w, r.h - 4.0);
            let look = self.control(c, act);
            if on {
                self.p.round_rect(c, 6.5, HANDLE);
            } else if look.fill != BUTTON {
                self.p.round_rect(c, 6.5, look.fill);
            }
            self.outline(c, 6.5, look.focus);
            let style = Style::new(12.5, 600).align(Align::Center);
            self.p.text(label, style, c, if on { TEXT } else { TEXT_LOW });
        }
        self.y += 38.0;
    }

    fn section(&mut self, text: &str) {
        self.y += 8.0;
        let r = self.inner(24.0);
        self.p.text(text, Style::new(12.0, 600), r, TEXT_MUTED);
        self.y += 26.0;
    }

    fn note(&mut self, text: &str) {
        let w = self.w - 2.0 * PAD;
        let style = Style::new(12.0, 400).wrap();
        let h = self.p.gfx.measure(text, style, w).1.ceil();
        let r = self.inner(h);
        self.p.text(text, style, r, TEXT_MUTED);
        self.y += h + 8.0;
    }

    fn toggle(&mut self, label: &str, on: bool, act: Act) {
        let r = self.inner(32.0);
        let look = self.control(r, act);
        self.outline(Rect { x: r.x - 6.0, w: r.w + 12.0, ..r }, 7.0, look.focus);
        self.p.text(label, BODY, Rect { w: r.w - 48.0, ..r }, TEXT);
        let s = Rect::new(r.right() - 38.0, r.cy() - 10.0, 38.0, 20.0);
        let track = match (on, look.fill == BUTTON) {
            (true, _) => TEXT,
            (false, true) => BUTTON,
            (false, false) => look.fill,
        };
        self.p.round_rect(s, 10.0, track);
        let (x, knob) = if on { (s.right() - 10.0, PANEL) } else { (s.x + 10.0, RING) };
        self.p.circle(x, s.cy(), 6.5, knob);
        self.y += 34.0;
    }

    fn stepper(&mut self, label: &str, value: &str, knob: Knob) {
        let r = self.inner(32.0);
        self.p.text(label, BODY, Rect { w: r.w - 130.0, ..r }, TEXT);
        self.icon_button(Rect::new(r.right() - 122.0, r.y + 2.0, 28.0, 28.0), Icon::Minus, Act::Step(knob, -1));
        let v = Rect::new(r.right() - 92.0, r.y, 62.0, r.h);
        self.p.text(value, STRONG.align(Align::Center), v, TEXT);
        self.icon_button(Rect::new(r.right() - 28.0, r.y + 2.0, 28.0, 28.0), Icon::Plus, Act::Step(knob, 1));
        self.y += 34.0;
    }

    fn field_in(&mut self, field: Field, r: Rect) {
        self.p.round_rect(r, 7.0, BUTTON);
        self.outline(r, 7.0, self.focused_field == Some(field));
        self.stops.push(Stop::Field(field));
        let line = 19.0;
        let inner =
            if r.h > 40.0 { r.inset(9.0, 7.0) } else { Rect::new(r.x + 9.0, r.cy() - line / 2.0, r.w - 18.0, line) };
        self.fields.push((field, inner));
    }

    fn field(&mut self, field: Field, h: f32) {
        let r = self.inner(h);
        self.field_in(field, r);
        self.y += h + 8.0;
    }

    fn labelled(&mut self, label: &str, field: Field) {
        let r = self.inner(30.0);
        self.p.text(label, BODY, Rect { w: 76.0, ..r }, TEXT_LOW);
        self.field_in(field, Rect::new(r.x + 80.0, r.y, r.w - 80.0, r.h));
        self.y += 36.0;
    }

    /// A clickable task with a second line and up to two buttons at the right.
    fn task(&mut self, t: &Task, meta: &str, act: Act, buttons: Vec<(&str, Act)>) {
        let r = self.inner(44.0);
        let mut right = r.right();
        let widths: Vec<f32> =
            buttons.iter().map(|(l, _)| self.p.gfx.measure(l, Style::new(12.5, 600), 200.0).0.ceil() + 18.0).collect();
        let look = self.control(Rect { x: r.x - 6.0, w: r.w + 12.0, ..r }, act);
        if look.fill != BUTTON || look.focus {
            self.p.round_rect(Rect { x: r.x - 6.0, w: r.w + 12.0, ..r }, 7.0, ROW_HOVER);
        }
        self.outline(Rect { x: r.x - 6.0, w: r.w + 12.0, ..r }, 7.0, look.focus);
        for ((label, act), w) in buttons.into_iter().zip(widths).rev() {
            right -= w;
            self.button(Rect::new(right, r.y + 8.0, w, 28.0), label, act);
            right -= 6.0;
        }
        let text = Rect::new(r.x, r.y + 3.0, right - r.x - 4.0, 21.0);
        self.p.text(&t.title, STRONG, text, TEXT);
        self.p.text(meta, SMALL, Rect { y: r.y + 22.0, h: 17.0, ..text }, TEXT_MUTED);
        self.y += 46.0;
    }
}

pub fn draw(ui: &mut Ui, app: &App, view: &View) {
    let now = app.store.now();
    match view {
        View::Search { filter, results } => search(ui, *filter, results, now),
        View::Calendar { year, month, day } => calendar(ui, &app.tasks, *year, *month, *day, now),
        View::Reminders => reminders(ui, &app.tasks, app.settings.reminders, app.settings.mode, now),
        View::Settings { .. } => settings(ui, &app.settings, view, now),
        View::Details(form) => details(ui, form, now),
    }
}

fn meta(t: &Task, now: i64) -> String {
    let place = if t.deleted_at.is_some() {
        "In trash".to_owned()
    } else if let Some(at) = t.archived_at {
        format!("Archived {}", time::short_day(at, now))
    } else {
        t.status.title().to_owned()
    };
    let mut parts = vec![place];
    if !t.project.is_empty() {
        parts.push(t.project.clone());
    }
    match (t.due_at, t.completed_at) {
        (_, Some(done)) => parts.push(format!("Finished {}", time::short_day(done, now))),
        (Some(due), None) => parts.push(format!("Due {}", time::friendly(due, now))),
        _ => {}
    }
    parts.join("  ·  ")
}

fn search(ui: &mut Ui, filter: u8, results: &[Task], now: i64) {
    ui.title = "Search".into();
    ui.field(Field::Search, 34.0);
    let names = ["All", "Active", "Archive", "Trash"];
    ui.segments(names.iter().enumerate().map(|(i, n)| (*n, filter == i as u8, Act::Filter(i as u8))).collect());
    if results.is_empty() {
        ui.note(match filter {
            2 => "Nothing in the archive. Finished tasks move here after seven days.",
            3 => "The trash is empty.",
            _ => "No matching tasks.",
        });
    }
    const MOST: usize = 60;
    for t in results.iter().take(MOST) {
        let (act, buttons) = if t.deleted_at.is_some() {
            (Act::Details(t.id), vec![("Restore", Act::Restore(t.id)), ("Delete", Act::AskPurge(vec![t.id]))])
        } else if t.archived_at.is_some() {
            (Act::Details(t.id), vec![("Restore", Act::Restore(t.id))])
        } else {
            (Act::Reveal(t.id), vec![("Details", Act::Details(t.id))])
        };
        ui.task(t, &meta(t, now), act, buttons);
    }
    if results.len() > MOST {
        ui.note(&format!("{} more. Type more words to narrow the search.", results.len() - MOST));
    }
    if filter == 3 && !results.is_empty() {
        ui.y += 6.0;
        ui.button_row(vec![("Empty trash", Act::AskPurge(results.iter().map(|t| t.id).collect()))]);
    }
}

fn day_of(ms: i64) -> (i32, u32, u32) {
    let c = time::to_local(ms);
    (c.year, c.month, c.day)
}

fn calendar(ui: &mut Ui, tasks: &[Task], year: i32, month: u32, day: (i32, u32, u32), now: i64) {
    ui.title = "Calendar".into();
    let r = ui.inner(30.0);
    let name = format!("{} {year}", time::MONTHS[month as usize - 1]);
    ui.p.text(&name, Style::new(14.0, 600), Rect { w: r.w - 130.0, ..r }, TEXT);
    ui.button(Rect::new(r.right() - 128.0, r.y, 62.0, 28.0), "Today", Act::ThisMonth);
    ui.icon_button(Rect::new(r.right() - 60.0, r.y, 28.0, 28.0), Icon::ChevronLeft, Act::Month(-1));
    ui.icon_button(Rect::new(r.right() - 28.0, r.y, 28.0, 28.0), Icon::ChevronRight, Act::Month(1));
    ui.y += 38.0;

    let cell = r.w / 7.0;
    for (i, n) in ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"].iter().enumerate() {
        let c = Rect::new(r.x + i as f32 * cell, ui.y, cell, 20.0);
        ui.p.text(n, SMALL.align(Align::Center), c, TEXT_MUTED);
    }
    ui.y += 22.0;

    let open = |t: &&Task| t.status != Status::Finish;
    let marked: Vec<(i32, u32, u32)> =
        tasks.iter().filter(open).flat_map(|t| [t.due_at, t.reminder_at]).flatten().map(day_of).collect();
    let today = day_of(now);
    let first = time::weekday(year, month, 1) as usize;
    let days = time::days_in_month(year, month);
    for d in 1..=days {
        let i = first + d as usize - 1;
        let c = Rect::new(r.x + (i % 7) as f32 * cell, ui.y + (i / 7) as f32 * 34.0, cell, 34.0);
        let date = (year, month, d);
        let look = ui.control(c, Act::Day(year, month, d));
        let disc = Rect::new(c.cx() - 15.0, c.y + 2.0, 30.0, 30.0);
        if date == day {
            ui.p.round_rect(disc, 9.0, TEXT);
        } else if look.fill != BUTTON {
            ui.p.round_rect(disc, 9.0, look.fill);
        } else if date == today {
            ui.p.round_rect(disc, 9.0, HANDLE);
        }
        ui.outline(disc, 9.0, look.focus);
        let color = if date == day { CHECK } else { TEXT };
        let weight = if date == today || date == day { 600 } else { 400 };
        let number = Rect { h: 24.0, ..disc };
        ui.p.text(&d.to_string(), Style::new(12.5, weight).align(Align::Center), number, color);
        if marked.contains(&date) {
            ui.p.circle(disc.cx(), disc.bottom() - 5.5, 2.0, if date == day { CHECK } else { TEXT_LOW });
        }
    }
    ui.y += (first + days as usize).div_ceil(7) as f32 * 34.0 + 4.0;

    let (y, m, d) = day;
    ui.section(&format!("{d} {} {y}", time::MONTHS[m as usize - 1]));
    let on_day = |at: Option<i64>| at.map(day_of) == Some(day);
    for t in tasks.iter().filter(open).filter(|t| on_day(t.due_at) || on_day(t.reminder_at)) {
        let what = match (on_day(t.due_at), t.reminder_at.filter(|_| on_day(t.reminder_at))) {
            (true, None) => format!("{}  ·  Due", t.status.title()),
            (false, Some(at)) => format!("{}  ·  Reminder {}", t.status.title(), clock(at)),
            _ => format!("{}  ·  Due, reminder {}", t.status.title(), clock(t.reminder_at.unwrap_or(now))),
        };
        ui.task(t, &what, Act::Reveal(t.id), vec![("Details", Act::Details(t.id))]);
    }
    ui.y += 2.0;
    let r = ui.inner(32.0);
    ui.field_in(Field::DayTask, Rect { w: r.w - 38.0, ..r });
    ui.icon_button(Rect::new(r.right() - 32.0, r.y, 32.0, 32.0), Icon::Plus, Act::AddOnDay);
    ui.y += 38.0;
}

fn clock(ms: i64) -> String {
    let c = time::to_local(ms);
    format!("{:02}:{:02}", c.hour, c.minute)
}

fn reminders(ui: &mut Ui, tasks: &[Task], enabled: bool, mode: Mode, now: i64) {
    ui.title = "Reminders".into();
    // Each task appears once, at its earliest pending moment.
    let mut items: Vec<(i64, &Task)> = tasks
        .iter()
        .filter(|t| t.status != Status::Finish)
        .filter_map(|t| Some((t.due_at.into_iter().chain(t.reminder_at).min()?, t)))
        .collect();
    items.sort_by_key(|i| i.0);
    let (late, next): (Vec<_>, Vec<_>) = items.into_iter().partition(|i| i.0 < now);
    let line = |t: &Task| {
        let mut parts = Vec::new();
        if let Some(r) = t.reminder_at {
            parts.push(format!("Reminder {}", time::friendly(r, now)));
        }
        if let Some(d) = t.due_at {
            parts.push(format!("Due {}", time::friendly(d, now)));
        }
        parts.join("  ·  ")
    };
    if late.is_empty() && next.is_empty() {
        ui.note("Nothing scheduled. Open a task's details to set a due date or a reminder.");
    }
    if !late.is_empty() {
        ui.section("Overdue");
        for (_, t) in &late {
            let mut buttons = vec![("Done", Act::Toggle(t.id))];
            if t.reminder_at.is_some() {
                buttons.insert(0, ("+1 hour", Act::Snooze(t.id)));
            }
            ui.task(t, &line(t), Act::Reveal(t.id), buttons);
        }
    }
    if !next.is_empty() {
        ui.section("Coming up");
        for (_, t) in next.iter().take(20) {
            let buttons = if t.reminder_at.is_some() { vec![("Clear", Act::ClearReminder(t.id))] } else { vec![] };
            ui.task(t, &line(t), Act::Reveal(t.id), buttons);
        }
    }
    ui.y += 6.0;
    ui.toggle("Show Windows notifications", enabled, Act::Flag(Flag::Reminders));
    if mode == Mode::Manual {
        ui.note(
            "In manual mode nothing runs in the background, so notifications appear only while another mode is active.",
        );
    }
}

fn settings(ui: &mut Ui, s: &Settings, view: &View, now: i64) {
    let View::Settings { recording, hotkey_ok, autostart, assistants, backups } = view else { return };
    ui.title = "Settings".into();
    ui.section("Visibility");
    ui.segments(vec![
        ("Desktop only", s.mode == Mode::Desktop, Act::Mode(Mode::Desktop)),
        ("On top", s.mode == Mode::OnTop, Act::Mode(Mode::OnTop)),
        ("Manual", s.mode == Mode::Manual, Act::Mode(Mode::Manual)),
    ]);
    ui.note(match s.mode {
        Mode::Desktop => "Appears with the desktop and hides when you switch to an application.",
        Mode::OnTop => "Stays above other windows until you choose another mode.",
        Mode::Manual => "Closes completely when you leave the desktop. Open TaskDesk again to bring it back.",
    });
    if s.mode == Mode::OnTop {
        ui.toggle("Let clicks pass through", s.click_through, Act::Flag(Flag::ClickThrough));
        if s.click_through {
            ui.note("Turn this off from the TaskDesk icon in the notification area.");
        }
    }
    ui.toggle("Start with Windows", *autostart, Act::Flag(Flag::Autostart));
    ui.toggle("Focus on In Progress", s.focus, Act::Flag(Flag::Focus));

    ui.section("AI assistants");
    if assistants.iter().any(|a| !a.connected) {
        ui.button_row(vec![("Connect all", Act::ConnectAll)]);
    }
    for a in assistants {
        ui.toggle(a.assistant.title(), a.connected, Act::Connect(a.assistant, !a.connected));
    }
    ui.button_row(vec![("Copy setup for another assistant", Act::CopySetup)]);
    ui.note("A connected assistant can read, add and change your tasks, and sends what it reads to its provider. Restart it after connecting.");

    ui.section("Position and size");
    ui.toggle("Lock position", s.locked, Act::Flag(Flag::Locked));
    ui.toggle("Snap to screen edges", s.snap, Act::Flag(Flag::Snap));
    ui.stepper("Width", &format!("{:.0}", s.width), Knob::Width);
    ui.button_row(vec![("Reset position and width", Act::ResetPosition)]);

    ui.section("Appearance");
    ui.stepper("Background opacity", &format!("{}%", s.opacity), Knob::Opacity);
    ui.stepper("Font size", &format!("{:.1}", s.font_size), Knob::Font);
    ui.stepper("Visible rows", &s.max_rows.to_string(), Knob::Rows);

    ui.section("Memory");
    ui.toggle("Lowest memory: close when hidden", s.low_memory, Act::Flag(Flag::LowMemory));
    if !s.low_memory {
        ui.stepper("Close after hiding", &format!("{} s", s.hidden_timeout_ms / 1000), Knob::Delay);
    }

    ui.section("Reminders and shortcut");
    ui.toggle("Show Windows notifications", s.reminders, Act::Flag(Flag::Reminders));
    let r = ui.inner(32.0);
    ui.p.text("Quick add", BODY, Rect { w: 120.0, ..r }, TEXT);
    let label = if *recording { "Press the keys…" } else { &s.hotkey };
    ui.button(Rect::new(r.right() - 150.0, r.y + 2.0, 150.0, 28.0), label, Act::RecordHotkey);
    ui.y += 36.0;
    if !*hotkey_ok && s.mode != Mode::Manual {
        ui.note("This shortcut is not active because another application uses it.");
    }

    ui.section("Data");
    ui.button_row(vec![("Back up now", Act::BackupNow), ("Restore…", Act::ShowBackups)]);
    if let Some(list) = backups {
        if list.is_empty() {
            ui.note("There are no backups yet.");
        }
        for b in list.iter().take(12) {
            let r = ui.inner(40.0);
            let text = Rect { w: r.w - 84.0, h: 20.0, ..r };
            ui.p.text(&time::friendly(b.at, now), STRONG, text, TEXT);
            ui.p.text(b.kind.title(), SMALL, Rect { y: r.y + 18.0, h: 17.0, ..text }, TEXT_MUTED);
            let act = Act::AskRestoreBackup(b.path.clone());
            ui.button(Rect::new(r.right() - 76.0, r.y + 6.0, 76.0, 28.0), "Restore", act);
            ui.y += 42.0;
        }
        ui.y += 4.0;
    }
    ui.button_row(vec![("Export…", Act::Export), ("Import…", Act::Import)]);
    ui.button_row(vec![("Open data folder", Act::OpenDataFolder), ("Exit TaskDesk", Act::ExitAll)]);
    ui.note(&format!("TaskDesk {}. Everything stays on this computer.", env!("CARGO_PKG_VERSION")));
}

fn details(ui: &mut Ui, form: &Form, now: i64) {
    let t = &form.base;
    ui.title = format!("Task {}", t.id);
    if let Some(e) = &form.error {
        ui.note(e);
    }
    ui.field(Field::Title, 34.0);
    ui.field(Field::Notes, 84.0);
    let levels = Priority::ALL.into_iter().map(|p| (p.title(), form.priority == p, Act::FormPriority(p)));
    let r = ui.inner(30.0);
    ui.p.text("Priority", BODY, Rect { w: 76.0, ..r }, TEXT_LOW);
    // The segments take the space beside the label.
    let (w, old) = ((r.w - 84.0) / 3.0, ui.y);
    ui.p.round_rect(Rect::new(r.x + 80.0, r.y, r.w - 80.0, r.h), 8.0, BUTTON);
    for (i, (label, on, act)) in levels.enumerate() {
        let c = Rect::new(r.x + 82.0 + i as f32 * w, r.y + 2.0, w, r.h - 4.0);
        let look = ui.control(c, act);
        if on || look.fill != BUTTON {
            ui.p.round_rect(c, 6.5, if on { HANDLE } else { look.fill });
        }
        ui.outline(c, 6.5, look.focus);
        ui.p.text(label, Style::new(12.5, 600).align(Align::Center), c, if on { TEXT } else { TEXT_LOW });
    }
    ui.y = old + 36.0;
    ui.labelled("Project", Field::Project);

    let c = time::to_local(now);
    let day = |n: i64, hour: u32, minute: u32| {
        let base = time::to_local(now + n * time::DAY);
        Some(time::from_local(time::Civil { hour, minute, ..time::Civil::date(base.year, base.month, base.day) }))
    };
    ui.labelled("Due", Field::Due);
    ui.button_row(vec![
        ("Today", Act::FormDue(day(0, 23, 59))),
        ("Tomorrow", Act::FormDue(day(1, 23, 59))),
        ("Next week", Act::FormDue(day(7, 23, 59))),
        ("None", Act::FormDue(None)),
    ]);
    ui.labelled("Reminder", Field::Remind);
    // Rounded to the minute so that the action stays equal between frames.
    let hour = now - now.rem_euclid(time::MINUTE) + time::HOUR;
    let evening = if c.hour < 18 { day(0, 18, 0) } else { day(1, 18, 0) };
    ui.button_row(vec![
        ("In 1 hour", Act::FormRemind(Some(hour))),
        ("Evening", Act::FormRemind(evening)),
        ("Morning", Act::FormRemind(day(1, 9, 0))),
        ("None", Act::FormRemind(None)),
    ]);
    ui.toggle("Pinned to the top", form.pinned, Act::FormPin);

    ui.section("Links");
    for l in &form.links {
        let r = ui.inner(30.0);
        let open = Rect { w: r.w - 146.0, ..r };
        let look = ui.control(open, Act::OpenLink(t.id, l.id));
        ui.p.round_rect(open, 7.0, if look.fill == BUTTON { PANEL } else { look.fill });
        ui.outline(open, 7.0, look.focus);
        ui.p.text(&l.label, STRONG, open.inset(4.0, 0.0), TEXT);
        if l.kind != LinkKind::Url {
            ui.button(Rect::new(r.right() - 140.0, r.y + 1.0, 66.0, 28.0), "Relink", Act::Relink(t.id, l.id));
        }
        ui.button(Rect::new(r.right() - 70.0, r.y + 1.0, 70.0, 28.0), "Remove", Act::RemoveLink(t.id, l.id));
        ui.y += 32.0;
    }
    ui.y += 2.0;
    let r = ui.inner(30.0);
    ui.field_in(Field::Url, Rect { w: r.w - 76.0, ..r });
    ui.button(Rect::new(r.right() - 70.0, r.y + 1.0, 70.0, 28.0), "Add link", Act::FormAddUrl);
    ui.y += 36.0;
    ui.button_row(vec![
        ("Attach file…", Act::Attach(t.id, LinkKind::File)),
        ("Attach folder…", Act::Attach(t.id, LinkKind::Folder)),
    ]);
    ui.y += 6.0;
    ui.button_row(vec![("Save", Act::FormSave)]);

    ui.section("History");
    for e in form.history.iter().rev().take(12) {
        let what = match (e.action.as_str(), e.to_status) {
            ("move" | "reopen" | "finish" | "restore", Some(to)) => format!("{} to {}", past(&e.action), to.title()),
            (a, _) => past(a).to_owned(),
        };
        let r = ui.inner(20.0);
        ui.p.text(&format!("{what} by {}", e.actor), SMALL, Rect { w: r.w - 100.0, ..r }, TEXT_LOW);
        let when = Rect { x: r.right() - 110.0, w: 110.0, ..r };
        let at = format!("{} {}", time::short_day(e.timestamp, now), clock(e.timestamp));
        ui.p.text(&at, SMALL.align(Align::Right), when, TEXT_MUTED);
        ui.y += 20.0;
    }
}

fn past(action: &str) -> &str {
    match action {
        "create" => "Added",
        "edit" => "Edited",
        "move" | "finish" => "Moved",
        "reopen" => "Reopened",
        "reorder" => "Reordered",
        "archive" => "Archived",
        "restore" => "Restored",
        "delete" => "Deleted",
        "link" => "Link added or changed",
        "unlink" => "Link removed",
        "undo" => "Change undone",
        "import" => "Replaced by import",
        other => other,
    }
}
