//! Seams for automated tests. They do nothing unless TASKDESK_TEST is set, and then act only on the
//! data folder of the test: memory pressure from named events, screens described by a file, and a
//! log of why processes ended.

use super::{ipc, win};
use crate::store::data_dir;
use std::io::Write;
use windows::Win32::Foundation::{HANDLE, RECT};
use windows::Win32::System::Threading::CreateEventW;
use windows::core::HSTRING;

pub fn active() -> bool {
    std::env::var_os("TASKDESK_TEST").is_some()
}

/// Stands in for a memory notification of the system. Set and reset by the test.
pub fn memory_event(name: &str) -> Option<HANDLE> {
    if !active() {
        return None;
    }
    let name = HSTRING::from(format!("Local\\{}.{name}", ipc::class(ipc::Role::Monitor)));
    // SAFETY: the name outlives the call; the caller owns the handle.
    unsafe { CreateEventW(None, true, false, &name) }.ok()
}

/// Screens listed in `test-screens.json` as `[name, [left, top, right, bottom], dpi]`.
pub fn screens() -> Option<Vec<win::Monitor>> {
    if !active() {
        return None;
    }
    let text = std::fs::read_to_string(data_dir().join("test-screens.json")).ok()?;
    let list: Vec<(String, [i32; 4], u32)> = serde_json::from_str(&text).ok()?;
    let screen = |(name, [left, top, right, bottom], dpi): (String, [i32; 4], u32)| win::Monitor {
        name,
        work: RECT { left, top, right, bottom },
        dpi,
    };
    Some(list.into_iter().map(screen).collect::<Vec<_>>()).filter(|l| !l.is_empty())
}

pub fn note(text: &str) {
    if active()
        && let Ok(mut f) = std::fs::File::options().append(true).create(true).open(data_dir().join("test-log.txt"))
    {
        let _ = writeln!(f, "{} {text}", crate::core::time::now_ms());
    }
}
