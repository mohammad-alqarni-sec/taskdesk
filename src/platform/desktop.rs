//! Decides whether the desktop is active. Only window classes are inspected; the names of the
//! applications the user opens are never read, stored or logged.

use super::{test_mode, win};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent, WINEVENTPROC};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Foreground {
    Desktop,
    /// One of TaskDesk's own windows, menus or dialogs.
    Own,
    /// Taskbar, Start, Alt+Tab and similar: says nothing about where the user is going.
    Shell,
    App,
}

/// What to do with the widget after a foreground change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Show,
    Hide,
    Keep,
    /// An application has the foreground, but its window is not on screen yet. Look again shortly.
    Later,
}

/// How often to look again before the desktop counts as what the user sees.
pub const LOOKS: u8 = 3;

const SHELL_CLASSES: &[&str] = &[
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "XamlExplorerHostIslandWindow",
    "MultitaskingViewFrame",
    "ForegroundStaging",
    "TaskSwitcherWnd",
    "TaskSwitcherOverlayWnd",
    "TaskListThumbnailWnd",
    // Start, Search, notifications and the touch keyboard. Store apps use ApplicationFrameWindow.
    "Windows.UI.Core.CoreWindow",
    "Shell_InputSwitchTopLevelWindow",
    "Shell_InputSwitchDismissOverlay",
    "ControlCenterWindow",
    "WindowsDashboard",
    "Xaml_WindowedPopupClass",
    "EdgeUiInputTopWndClass",
    "SysShadow",
    "tooltips_class32",
    "#32768",
];

fn process_of(hwnd: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: `pid` is live for the call.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

fn is_desktop_window(hwnd: HWND, class: &str) -> bool {
    // Other programs also create WorkerW windows, so compare the owner with the shell's.
    // SAFETY: GetShellWindow has no preconditions.
    matches!(class, "Progman" | "WorkerW") && process_of(hwnd) == process_of(unsafe { GetShellWindow() })
}

pub fn classify(hwnd: HWND, own: &[u32]) -> Foreground {
    if hwnd.is_invalid() {
        return Foreground::Shell;
    }
    let class = win::class_name(hwnd);
    if class.starts_with("TaskDesk.") || own.contains(&process_of(hwnd)) {
        return Foreground::Own;
    }
    if is_desktop_window(hwnd, &class) {
        return Foreground::Desktop;
    }
    if SHELL_CLASSES.contains(&class.as_str()) { Foreground::Shell } else { Foreground::App }
}

/// True when some application window is on screen.
fn any_app_window(own: &[u32]) -> bool {
    struct Search<'a> {
        own: &'a [u32],
        found: bool,
    }
    unsafe extern "system" fn each(hwnd: HWND, l: LPARAM) -> BOOL {
        // SAFETY: `l` is the Search below, alive for the synchronous enumeration.
        let search = unsafe { &mut *(l.0 as *mut Search) };
        search.found = is_app_window(hwnd, search.own);
        (!search.found).into()
    }
    let mut search = Search { own, found: false };
    // SAFETY: see `each`. Stopping early is reported as an error and ignored.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut search as isize)) };
    search.found
}

fn is_app_window(hwnd: HWND, own: &[u32]) -> bool {
    // SAFETY: read-only queries; a window that vanishes meanwhile makes them fail.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let hidden_kind = ex & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0) != 0;
        if hidden_kind && ex & WS_EX_APPWINDOW.0 == 0 {
            return false;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        let RECT { left, top, right, bottom } = win::window_rect(hwnd);
        cloaked == 0
            && right - left > 1
            && bottom - top > 1
            && GetWindowTextLengthW(hwnd) > 0
            && classify(hwnd, own) == Foreground::App
    }
}

/// Reads the current foreground window and decides. `looks` counts down while the answer is `Later`.
pub fn evaluate(own: &[u32], looks: &mut u8) -> Verdict {
    // SAFETY: no preconditions; a window that vanishes meanwhile counts as not on screen.
    let (hwnd, visible, minimised) = unsafe {
        let hwnd = GetForegroundWindow();
        (hwnd, IsWindowVisible(hwnd).as_bool(), IsIconic(hwnd).as_bool())
    };
    let kind = match classify(hwnd, own) {
        // A window can receive the foreground a moment before it appears.
        Foreground::App if !visible && *looks > 0 => {
            *looks -= 1;
            test_mode::note("foreground App, not on screen yet");
            return Verdict::Later;
        }
        // An application can be minimised or hidden and still hold the foreground.
        Foreground::App if !visible || minimised => Foreground::Shell,
        kind => kind,
    };
    test_mode::note(&format!("foreground {kind:?} visible {visible} minimised {minimised}"));
    match kind {
        Foreground::Desktop => Verdict::Show,
        Foreground::App => Verdict::Hide,
        Foreground::Own => Verdict::Keep,
        // Closing or minimising the last window often leaves the taskbar in the foreground.
        Foreground::Shell if !any_app_window(own) => Verdict::Show,
        Foreground::Shell => Verdict::Keep,
    }
}

/// True when the desktop itself covers the window, as it does after Win+D.
pub fn desktop_covers(hwnd: HWND) -> bool {
    let mut above = hwnd;
    // SAFETY: walks the z-order; GetWindow fails at the top or when a window disappears.
    unsafe {
        while let Ok(next) = GetWindow(above, GW_HWNDPREV) {
            above = next;
            if IsWindowVisible(above).as_bool() && is_desktop_window(above, &win::class_name(above)) {
                let r = win::window_rect(above);
                if r.right - r.left > 200 && r.bottom - r.top > 200 {
                    return true;
                }
            }
        }
    }
    false
}

/// Foreground and minimise notifications, delivered through the thread's message queue.
pub struct Watch([HWINEVENTHOOK; 2]);

impl Watch {
    pub fn start(callback: WINEVENTPROC) -> Watch {
        let hook = |min, max| {
            // SAFETY: an out-of-context hook needs no DLL; the callback is a plain function.
            unsafe { SetWinEventHook(min, max, None, callback, 0, 0, WINEVENT_OUTOFCONTEXT) }
        };
        Watch([
            hook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            hook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        ])
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        for hook in self.0 {
            // SAFETY: the hooks belong to this value and this thread.
            let _ = unsafe { UnhookWinEvent(hook) };
        }
    }
}
