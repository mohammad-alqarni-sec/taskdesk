//! The resident process: tray icon, global shortcut, reminders, and the decision to run, show,
//! hide or end the UI process. It waits for Windows notifications and never polls. Drawing
//! libraries are not loaded here.

use crate::core::{Result, time};
use crate::platform::{
    desktop::{self, Verdict, Watch},
    hotkey::Hotkey,
    ipc::{self, Role, Single},
    shell, test_mode, win,
};
use crate::store::{Settings, Store, USER, data_dir, settings::Mode};
use std::cell::RefCell;
use std::os::windows::io::IntoRawHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Memory::{
    CreateMemoryResourceNotification, HighMemoryResourceNotification, LowMemoryResourceNotification,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, w};

const TRAY: u32 = WM_APP + 100;
/// `NIN_SELECT | NINF_KEY`, missing from the generated bindings.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
const HOTKEY_ID: i32 = 1;

const T_EXIT_UI: usize = 1;
const T_EVALUATE: usize = 2;
const T_REMINDER: usize = 3;
const T_PRESSURE: usize = 4;

/// A hidden UI above this private size exits without waiting for the timeout.
const UI_BUDGET: usize = 60 << 20;
/// The monitor reports itself once if it ever grows past this.
const OWN_BUDGET: usize = 24 << 20;
/// A longer reminder delay is re-armed on the way, within SetTimer's range.
const MAX_TIMER: i64 = 12 * time::HOUR;

struct Ui {
    process: HANDLE,
    pid: u32,
    /// Told to exit; a new one starts only after this one is gone.
    leaving: bool,
    /// It has loaded its data and can appear at once.
    ready: bool,
}

struct Monitor {
    hwnd: HWND,
    settings: Settings,
    ui: Option<Ui>,
    /// The widget should be on screen.
    wanted: bool,
    /// Shown on request above an application, until the user moves on.
    forced: Option<Instant>,
    /// Session locked or computer sleeping.
    away: bool,
    low_memory: HANDLE,
    high_memory: HANDLE,
    pressure: bool,
    /// Opened by the user although memory is short: stays until it is hidden.
    insisted: bool,
    /// See `desktop::evaluate`.
    looks: u8,
    hotkey_ok: bool,
    crashes: Vec<Instant>,
    taskbar_created: u32,
    reported_size: bool,
}

thread_local! {
    static STATE: RefCell<Option<Monitor>> = const { RefCell::new(None) };
}

/// Runs `f` unless the state is already in use further up the stack.
fn with<R>(f: impl FnOnce(&mut Monitor) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Runs until the user exits. `show` requests the widget even if an application is active.
pub fn run(show: bool) -> Result<()> {
    let Some(_single) = Single::acquire(Role::Monitor)? else {
        if let Some(hwnd) = ipc::find(Role::Monitor)
            && show
        {
            win::post(hwnd, ipc::SHOW, 0, 0);
        }
        return Ok(());
    };
    win::enable_dark_menus();
    let class = ipc::class(Role::Monitor);
    win::register_class(&class, wndproc, WNDCLASS_STYLES(0));
    // SAFETY: standard window creation. An ordinary hidden top-level window is used because
    // message-only windows do not receive TaskbarCreated, power or session broadcasts.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            &HSTRING::from(class),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(win::instance()),
            None,
        )?
    };
    let settings = Store::open(&data_dir(), USER).and_then(|s| s.settings()).unwrap_or_default();
    // SAFETY: handles are closed when the loop ends.
    let monitor = unsafe {
        Monitor {
            hwnd,
            settings,
            ui: None,
            wanted: false,
            forced: None,
            away: false,
            low_memory: match test_mode::memory_event("Low") {
                Some(event) => event,
                None => CreateMemoryResourceNotification(LowMemoryResourceNotification)?,
            },
            high_memory: match test_mode::memory_event("High") {
                Some(event) => event,
                None => CreateMemoryResourceNotification(HighMemoryResourceNotification)?,
            },
            pressure: false,
            insisted: false,
            looks: desktop::LOOKS,
            hotkey_ok: false,
            crashes: Vec::new(),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            reported_size: false,
        }
    };
    STATE.with(|s| *s.borrow_mut() = Some(monitor));
    let watch = Watch::start(Some(on_foreground));
    with(|m| m.start(show));
    let result = message_loop();
    drop(watch);
    // The state must be released before the window goes, because destruction sends messages.
    if let Some(m) = STATE.with(|s| s.borrow_mut().take()) {
        m.shut_down();
    }
    result
}

fn message_loop() -> Result<()> {
    loop {
        let Some((handles, has_ui)) = with(|m| {
            let memory = if m.pressure { m.high_memory } else { m.low_memory };
            let ui = m.ui.as_ref().map(|u| u.process);
            (std::iter::once(memory).chain(ui).collect::<Vec<_>>(), ui.is_some())
        }) else {
            return Ok(());
        };
        // SAFETY: every handle is owned by the state and stays open during the wait.
        let event = unsafe { MsgWaitForMultipleObjectsEx(Some(&handles), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        match event.0.wrapping_sub(WAIT_OBJECT_0.0) {
            0 => {
                with(Monitor::memory_changed);
            }
            1 if has_ui => {
                with(Monitor::ui_ended);
            }
            n if n as usize == handles.len() => {
                let mut msg = MSG::default();
                // SAFETY: a standard message pump for this thread.
                unsafe {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        if msg.message == WM_QUIT {
                            return Ok(());
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }
            _ => return Err(windows::core::Error::from_thread().into()),
        }
    }
}

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, event: u32, _: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object != OBJID_WINDOW.0 {
        return;
    }
    let done = with(|m| {
        m.looks = desktop::LOOKS;
        m.evaluate();
    })
    .is_some();
    // Look once more when the work in progress is done, or when a window has finished minimising or
    // returning: it may keep the foreground, and then nothing else is reported.
    let again = if !done { 50 } else { 300 };
    if (!done || event != EVENT_SYSTEM_FOREGROUND)
        && let Some(hwnd) = ipc::find(Role::Monitor)
    {
        set_timer(hwnd, T_EVALUATE, again);
    }
}

fn set_timer(hwnd: HWND, id: usize, ms: u32) {
    // SAFETY: a window timer without a callback.
    unsafe { SetTimer(Some(hwnd), id, ms, None) };
}

fn kill_timer(hwnd: HWND, id: usize) {
    // SAFETY: killing a timer that is not set only returns an error.
    let _ = unsafe { KillTimer(Some(hwnd), id) };
}

/// Private bytes of a process.
pub fn private_bytes(process: HANDLE) -> usize {
    let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of_val(&c) as u32;
    // SAFETY: the extended structure begins with the basic one and `size` announces its length.
    match unsafe { GetProcessMemoryInfo(process, (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(), size) } {
        Ok(()) => c.PrivateUsage,
        Err(_) => 0,
    }
}

impl Monitor {
    fn start(&mut self, show: bool) {
        // SAFETY: the window belongs to this thread.
        let _ = unsafe { WTSRegisterSessionNotification(self.hwnd, NOTIFY_FOR_THIS_SESSION) };
        self.add_tray();
        self.register_hotkey();
        self.schedule_reminder();
        self.adopt_ui();
        if show {
            self.show_on_request()
        } else {
            self.evaluate()
        }
        // A desktop that is still loading at sign-in may report no foreground window yet.
        set_timer(self.hwnd, T_EVALUATE, 1500);
        if !self.hotkey_ok {
            self.notify(
                "Quick add shortcut unavailable",
                &format!("{} is used by another application. Choose another one in Settings.", self.settings.hotkey),
            );
        }
    }

    fn shut_down(mut self) {
        if let Some(ui) = self.ui.take() {
            if let Some(hwnd) = ipc::find(Role::Widget)
                && self.settings.mode != Mode::Manual
            {
                win::post(hwnd, ipc::EXIT, 0, 0);
                // SAFETY: the handle is owned here. The UI saves its draft first.
                unsafe { WaitForSingleObject(ui.process, 3000) };
            }
            // SAFETY: owned handle.
            let _ = unsafe { CloseHandle(ui.process) };
        }
        // SAFETY: undoes what `start` and `run` set up.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.tray_data());
            let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ID);
            let _ = WTSUnRegisterSessionNotification(self.hwnd);
            let _ = CloseHandle(self.low_memory);
            let _ = CloseHandle(self.high_memory);
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn own(&self) -> Vec<u32> {
        std::iter::once(std::process::id()).chain(self.ui.as_ref().map(|u| u.pid)).collect()
    }

    // --- visibility -------------------------------------------------------------------------

    fn evaluate(&mut self) {
        if self.away {
            return;
        }
        if self.settings.mode == Mode::OnTop {
            return self.show();
        }
        match desktop::evaluate(&self.own(), &mut self.looks) {
            Verdict::Show => {
                if self.forced.take().is_some() && self.wanted {
                    self.post_show();
                }
                self.show();
            }
            // Opening the widget from Start or Explorer hands the focus back to that window. The
            // grace period starts when the widget is on screen, however long that takes.
            Verdict::Hide
                if self.forced.is_some_and(|at| at.elapsed() < Duration::from_millis(1500))
                    || (self.forced.is_some() && self.ui.as_ref().is_some_and(|ui| !ui.ready)) => {}
            Verdict::Hide => {
                self.forced = None;
                self.hide();
            }
            Verdict::Keep => {}
            Verdict::Later => set_timer(self.hwnd, T_EVALUATE, 300),
        }
    }

    fn show_on_request(&mut self) {
        self.insisted = self.pressure || self.is_low();
        self.forced = Some(Instant::now());
        self.wanted = false;
        self.show();
    }

    fn show(&mut self) {
        if self.wanted && self.ui.is_some() {
            return;
        }
        self.wanted = true;
        kill_timer(self.hwnd, T_EXIT_UI);
        self.ensure_ui();
        self.post_show();
    }

    fn post_show(&self) {
        let above = self.forced.is_some() || self.settings.mode == Mode::OnTop;
        if let Some(hwnd) = ipc::find(Role::Widget) {
            win::post(hwnd, ipc::SHOW, if above { ipc::SHOW_ABOVE } else { ipc::SHOW_ON_DESKTOP }, 0);
        }
    }

    fn hide(&mut self) {
        // Moving between applications neither restarts nor extends the timeout.
        if !self.wanted {
            return;
        }
        self.wanted = false;
        self.insisted = false;
        if let Some(hwnd) = ipc::find(Role::Widget) {
            win::post(hwnd, ipc::HIDE, 0, 0);
        }
        self.start_exit_timer();
    }

    fn start_exit_timer(&mut self) {
        let Some(ui) = &self.ui else { return };
        let delay = self.settings.exit_delay();
        if delay == 0 || self.pressure || private_bytes(ui.process) > UI_BUDGET {
            self.end_ui();
        } else {
            set_timer(self.hwnd, T_EXIT_UI, delay);
        }
    }

    // --- UI process -------------------------------------------------------------------------

    fn ensure_ui(&mut self) {
        // While memory is short the widget waits; `memory_changed` brings it back.
        if self.ui.is_some() || (self.pressure && !self.insisted) || self.away || !self.wanted {
            return;
        }
        let now = Instant::now();
        self.crashes.retain(|t| now - *t < Duration::from_secs(60));
        if self.crashes.len() >= 3 {
            return;
        }
        match shell::spawn(&["--role", "ui"]) {
            Ok(child) => {
                let pid = child.id();
                self.ui = Some(Ui { process: HANDLE(child.into_raw_handle()), pid, leaving: false, ready: false });
            }
            Err(e) => self.notify("TaskDesk could not open its window", &e.to_string()),
        }
    }

    /// Takes over a UI process that was started without a monitor.
    fn adopt_ui(&mut self) {
        let Some(hwnd) = ipc::find(Role::Widget) else { return };
        let mut pid = 0;
        // SAFETY: `pid` is live; the handle is owned by the state.
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                self.ui = Some(Ui { process, pid, leaving: false, ready: true });
            }
        }
    }

    fn end_ui(&mut self) {
        kill_timer(self.hwnd, T_EXIT_UI);
        test_mode::note(&format!(
            "monitor ends the UI: wanted {} pressure {} away {}",
            self.wanted, self.pressure, self.away
        ));
        if let (Some(ui), Some(hwnd)) = (&mut self.ui, ipc::find(Role::Widget)) {
            ui.leaving = win::post(hwnd, ipc::EXIT, 0, 0);
        }
    }

    fn ui_ended(&mut self) {
        let Some(ui) = self.ui.take() else { return };
        let mut code = 0;
        // SAFETY: owned handle, closed once.
        unsafe {
            let _ = GetExitCodeProcess(ui.process, &mut code);
            let _ = CloseHandle(ui.process);
        }
        kill_timer(self.hwnd, T_EXIT_UI);
        test_mode::note(&format!("the UI ended with code {code}"));
        if code != 0 && !ui.leaving {
            self.crashes.push(Instant::now());
            if self.crashes.len() == 3 {
                self.notify("TaskDesk stopped unexpectedly", "Your tasks are safe. Choose Show TaskDesk to try again.");
            }
        }
        if self.wanted {
            self.ensure_ui();
        }
        self.check_own_size();
    }

    fn check_own_size(&mut self) {
        // SAFETY: the pseudo handle needs no closing.
        if !self.reported_size && private_bytes(unsafe { GetCurrentProcess() }) > OWN_BUDGET {
            self.reported_size = true;
            self.notify(
                "TaskDesk uses more memory than expected",
                "Exit and start it again from its icon if this persists.",
            );
        }
    }

    // --- memory, session and power ------------------------------------------------------------

    fn is_low(&self) -> bool {
        // SAFETY: an owned handle, which is signalled for as long as memory is short.
        unsafe { WaitForSingleObject(self.low_memory, 0) == WAIT_OBJECT_0 }
    }

    fn memory_changed(&mut self) {
        if !self.pressure {
            self.pressure = true;
            if self.wanted {
                if let Some(hwnd) = ipc::find(Role::Widget) {
                    win::post(hwnd, ipc::TRIM, 0, 0);
                }
            } else {
                self.end_ui();
            }
            // One look after ten seconds: did releasing caches help?
            set_timer(self.hwnd, T_PRESSURE, 10_000);
        } else {
            self.pressure_over();
        }
    }

    fn pressure_over(&mut self) {
        self.pressure = false;
        self.insisted = false;
        kill_timer(self.hwnd, T_PRESSURE);
        self.ensure_ui();
    }

    /// Runs only while memory is short: "high memory" may never be signalled on a small machine.
    fn recheck_pressure(&mut self) {
        if !self.pressure || !self.is_low() {
            return self.pressure_over();
        }
        if !self.insisted {
            self.end_ui();
        }
        set_timer(self.hwnd, T_PRESSURE, 30_000);
    }

    fn leave(&mut self) {
        self.away = true;
        self.wanted = false;
        self.insisted = false;
        self.forced = None;
        self.end_ui();
    }

    fn come_back(&mut self) {
        self.away = false;
        self.schedule_reminder();
        set_timer(self.hwnd, T_EVALUATE, 400);
    }

    // --- tray, shortcut, reminders ------------------------------------------------------------

    fn tray_data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.hwnd, uID: 1, ..Default::default() }
    }

    fn add_tray(&self) {
        let mut data = self.tray_data();
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = TRAY;
        data.hIcon = shell::small_icon();
        copy_text(&mut data.szTip, "TaskDesk");
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: `data` is fully initialised. A second add after an Explorer restart is expected.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &data);
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
    }

    fn notify(&self, title: &str, text: &str) {
        let mut data = self.tray_data();
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_USER | NIIF_RESPECT_QUIET_TIME;
        copy_text(&mut data.szInfoTitle, title);
        copy_text(&mut data.szInfo, text);
        // SAFETY: `data` is fully initialised.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    fn register_hotkey(&mut self) {
        // SAFETY: the window belongs to this thread.
        unsafe {
            let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ID);
            self.hotkey_ok = Hotkey::parse(&self.settings.hotkey).is_some_and(|h| {
                RegisterHotKey(Some(self.hwnd), HOTKEY_ID, h.modifiers | MOD_NOREPEAT, u32::from(h.key)).is_ok()
            });
        }
    }

    fn schedule_reminder(&self) {
        kill_timer(self.hwnd, T_REMINDER);
        if !self.settings.reminders {
            return;
        }
        let next = Store::open(&data_dir(), USER).and_then(|s| s.next_reminder_at());
        if let Ok(Some(at)) = next {
            set_timer(self.hwnd, T_REMINDER, (at - time::now_ms()).clamp(10, MAX_TIMER) as u32);
        }
    }

    fn remind(&mut self) {
        let due = Store::open(&data_dir(), USER).and_then(|mut s| s.take_due_reminders()).unwrap_or_default();
        match due.as_slice() {
            [] => {}
            [one] => self.notify("Reminder", &one.title),
            many => {
                let titles: Vec<&str> = many.iter().map(|t| t.title.as_str()).collect();
                self.notify(&format!("{} reminders", many.len()), &titles.join("\n"));
            }
        }
        if !due.is_empty()
            && let Some(hwnd) = ipc::find(Role::Widget)
        {
            win::post(hwnd, ipc::DATA_CHANGED, 0, 0);
        }
        self.schedule_reminder();
    }

    fn quick_add(&self) {
        if let Some(hwnd) = ipc::find(Role::QuickAdd) {
            // SAFETY: the shortcut or menu gave this process the right to set the foreground.
            let _ = unsafe { SetForegroundWindow(hwnd) };
            return;
        }
        match shell::spawn(&["--role", "quick-add"]) {
            // SAFETY: passes that right on to the new process.
            Ok(child) => drop(unsafe { AllowSetForegroundWindow(child.id()) }),
            Err(e) => self.notify("Quick add could not open", &e.to_string()),
        }
    }

    fn settings_changed(&mut self) {
        let Ok(new) = Store::open(&data_dir(), USER).and_then(|s| s.settings()) else { return };
        let old = std::mem::replace(&mut self.settings, new);
        if old.hotkey != self.settings.hotkey || !self.hotkey_ok {
            self.register_hotkey();
        }
        if old.reminders != self.settings.reminders {
            self.schedule_reminder();
        }
        if self.settings.mode == Mode::Manual {
            // The UI carries on alone; nothing may stay resident in this mode.
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
        } else if old.mode != self.settings.mode {
            if self.wanted {
                self.post_show();
            }
            self.evaluate();
        }
    }

    fn update_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        let mut new = self.settings.clone();
        change(&mut new);
        let saved = Store::open(&data_dir(), USER).and_then(|mut s| s.save_settings(&self.settings, &new));
        if let Err(e) = saved {
            return self.notify("The setting was not saved", &e.to_string());
        }
        self.settings_changed();
        if let Some(hwnd) = ipc::find(Role::Widget) {
            win::post(hwnd, ipc::SETTINGS_CHANGED, 0, 0);
        }
    }
}

/// Copies as much as fits, on a character boundary, leaving the terminator.
fn copy_text(to: &mut [u16], text: &str) {
    let mut n = 0;
    for c in text.chars() {
        if n + c.len_utf16() >= to.len() {
            break;
        }
        n += c.encode_utf16(&mut to[n..]).len();
    }
}

const M_SHOW: u32 = 1;
const M_ADD: u32 = 2;
const M_ON_TOP: u32 = 3;
const M_CLICK_THROUGH: u32 = 4;
const M_SETTINGS: u32 = 5;
const M_EXIT: u32 = 6;

/// Runs outside the state borrow because the menu has its own message loop.
fn tray_menu(at: POINT) {
    let Some((hwnd, settings)) = with(|m| (m.hwnd, m.settings.clone())) else { return };
    let on_top = settings.mode == Mode::OnTop;
    let check = |on: bool| if on { MF_CHECKED } else { MENU_ITEM_FLAGS(0) };
    // SAFETY: the menu is created, shown and destroyed here.
    let command = unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let add = |flags, id: u32, text: &str| {
            let _ = AppendMenuW(menu, MF_STRING | flags, id as usize, &HSTRING::from(text));
        };
        add(MENU_ITEM_FLAGS(0), M_SHOW, "Show TaskDesk");
        add(MENU_ITEM_FLAGS(0), M_ADD, &format!("Quick add\t{}", settings.hotkey));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        add(check(on_top), M_ON_TOP, "Always on top");
        if on_top {
            add(check(settings.click_through), M_CLICK_THROUGH, "Click-through");
        }
        add(MENU_ITEM_FLAGS(0), M_SETTINGS, "Settings");
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        add(MENU_ITEM_FLAGS(0), M_EXIT, "Exit TaskDesk");
        let _ = SetMenuDefaultItem(menu, M_SHOW, 0);
        // Required for the menu to close when the user clicks elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let command =
            TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON).0, at.x, at.y, hwnd, None);
        let _ = DestroyMenu(menu);
        command.0 as u32
    };
    with(|m| match command {
        M_SHOW => m.show_on_request(),
        M_ADD => m.quick_add(),
        M_ON_TOP => m.update_settings(|s| {
            s.mode = if on_top { Mode::Desktop } else { Mode::OnTop };
            s.click_through = false;
        }),
        M_CLICK_THROUGH => m.update_settings(|s| s.click_through = !s.click_through),
        M_SETTINGS => {
            m.show_on_request();
            win::post(m.hwnd, ipc::OPEN_SETTINGS, 0, 0);
        }
        // SAFETY: ends this thread's message loop.
        M_EXIT => unsafe { PostQuitMessage(0) },
        _ => {}
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let zero = LRESULT(0);
    match msg {
        TRAY => {
            match win::low(l.0 as usize) {
                WM_CONTEXTMENU => tray_menu(win::point(LPARAM(w.0 as isize))),
                NIN_SELECT | NIN_KEYSELECT | NIN_BALLOONUSERCLICK => {
                    with(Monitor::show_on_request);
                }
                _ => {}
            }
            return zero;
        }
        WM_HOTKEY => with(|m| m.quick_add()),
        WM_TIMER => {
            kill_timer(hwnd, w.0);
            with(|m| match w.0 {
                T_EXIT_UI if !m.wanted => m.end_ui(),
                T_EVALUATE => m.evaluate(),
                T_REMINDER => m.remind(),
                T_PRESSURE => m.recheck_pressure(),
                _ => {}
            })
        }
        // A short delay merges bursts of changes from an assistant.
        ipc::DATA_CHANGED => with(|m| {
            if m.settings.reminders {
                set_timer(m.hwnd, T_REMINDER, 300)
            }
        }),
        ipc::SETTINGS_CHANGED => {
            let ok = with(|m| {
                m.settings_changed();
                m.hotkey_ok
            });
            return LRESULT(isize::from(ok.unwrap_or(false)));
        }
        ipc::QUERY_HOTKEY => return LRESULT(isize::from(with(|m| m.hotkey_ok).unwrap_or(false))),
        ipc::SHOW => with(Monitor::show_on_request),
        ipc::UI_READY => with(|m| {
            if m.ui.is_none() {
                m.adopt_ui();
            }
            if let Some(ui) = &mut m.ui {
                ui.ready = true;
            }
            if m.wanted {
                m.forced = m.forced.map(|_| Instant::now());
                m.post_show()
            } else {
                m.start_exit_timer()
            }
        }),
        ipc::OPEN_SETTINGS => {
            // The window may still be starting; ask again shortly.
            match ipc::find(Role::Widget) {
                Some(ui) => {
                    win::post(ui, ipc::OPEN_SETTINGS, 0, 0);
                }
                None if w.0 < 40 => {
                    std::thread::sleep(Duration::from_millis(25));
                    win::post(hwnd, ipc::OPEN_SETTINGS, w.0 + 1, 0);
                }
                None => {}
            }
            return zero;
        }
        // SAFETY: ends this thread's message loop.
        ipc::EXIT => unsafe {
            PostQuitMessage(0);
            Some(())
        },
        WM_WTSSESSION_CHANGE => with(|m| match w.0 as u32 {
            WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => m.leave(),
            WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => m.come_back(),
            _ => {}
        }),
        WM_POWERBROADCAST => {
            with(|m| match w.0 as u32 {
                PBT_APMSUSPEND => m.leave(),
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => m.come_back(),
                _ => {}
            });
            return LRESULT(1);
        }
        WM_TIMECHANGE => with(|m| m.schedule_reminder()),
        _ if with(|m| m.taskbar_created == msg) == Some(true) => with(|m| {
            m.add_tray();
            set_timer(m.hwnd, T_EVALUATE, 1000);
        }),
        // SAFETY: default handling for everything else.
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    };
    zero
}
