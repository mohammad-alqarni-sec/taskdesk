//! How TaskDesk processes find and notify each other: window classes, messages, named mutexes.
//! Messages carry no task data; receivers read the database.

use super::win;
use crate::core::Result;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_APP};
use windows::core::{HSTRING, PCWSTR};

/// Tasks changed on disk. Sent to every TaskDesk window.
pub const DATA_CHANGED: u32 = WM_APP + 1;
/// Settings changed on disk. The monitor answers 1 when the global shortcut is registered.
pub const SETTINGS_CHANGED: u32 = WM_APP + 2;
/// To the monitor: the user asked for the widget. To the UI: show; wparam is a `Show` value.
pub const SHOW: u32 = WM_APP + 3;
pub const HIDE: u32 = WM_APP + 4;
/// To the UI: save and exit. To the monitor: exit everything.
pub const EXIT: u32 = WM_APP + 5;
/// UI to monitor: the window is ready for a show or hide decision.
pub const UI_READY: u32 = WM_APP + 6;
/// To the UI: release caches because memory is low.
pub const TRIM: u32 = WM_APP + 7;
/// To the UI: open the settings panel.
pub const OPEN_SETTINGS: u32 = WM_APP + 8;
/// To the monitor: is the global shortcut registered?
pub const QUERY_HOTKEY: u32 = WM_APP + 9;

/// `SHOW` wparam: how the widget should sit among other windows.
pub const SHOW_ON_DESKTOP: usize = 0;
/// Requested by the user while another application is open.
pub const SHOW_ABOVE: usize = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Monitor,
    Widget,
    QuickAdd,
}

/// Separate data directories are separate installations and must not see each other.
fn suffix() -> String {
    match std::env::var("TASKDESK_DATA_DIR") {
        Ok(dir) if !dir.is_empty() => {
            // FNV-1a over the normalised path.
            let hash = dir
                .to_lowercase()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .bytes()
                .fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
            format!(".{hash:016x}")
        }
        _ => String::new(),
    }
}

pub fn class(role: Role) -> String {
    format!("TaskDesk.{role:?}{}", suffix())
}

pub fn find(role: Role) -> Option<HWND> {
    // SAFETY: a lookup by class name; the string outlives the call.
    unsafe { FindWindowExW(None, None, &HSTRING::from(class(role)), PCWSTR::null()) }.ok().filter(|h| !h.is_invalid())
}

/// Tells open windows to re-read the tasks.
pub fn notify_data_changed(except: Option<HWND>) {
    for role in [Role::Monitor, Role::Widget] {
        if let Some(hwnd) = find(role).filter(|h| Some(*h) != except) {
            win::post(hwnd, DATA_CHANGED, 0, 0);
        }
    }
}

/// Sends a request that expects an answer, without hanging on a stuck process.
pub fn ask(role: Role, msg: u32) -> Option<usize> {
    let mut answer = 0usize;
    // SAFETY: `answer` is live for the call, which returns within the timeout.
    let ok = unsafe {
        SendMessageTimeoutW(find(role)?, msg, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 1500, Some(&mut answer))
    };
    (ok.0 != 0).then_some(answer)
}

/// Held for the life of a process so that only one per role runs in a session.
pub struct Single(HANDLE);

impl Single {
    /// `None` when another process already holds the role.
    pub fn acquire(role: Role) -> Result<Option<Single>> {
        // SAFETY: GetLastError is read directly after the call that sets it.
        unsafe {
            let handle = CreateMutexW(None, false, &HSTRING::from(format!("Local\\{}", class(role))))?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return Ok(None);
            }
            Ok(Some(Single(handle)))
        }
    }
}

impl Drop for Single {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this value.
        let _ = unsafe { CloseHandle(self.0) };
    }
}
