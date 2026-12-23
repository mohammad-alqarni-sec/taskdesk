//! Small helpers shared by every window.

use crate::core::Result;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromPoint,
};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCSTR, PCWSTR, w};

pub type WndProc = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

pub fn instance() -> HINSTANCE {
    // SAFETY: a null name asks for this executable, which is always loaded.
    unsafe { GetModuleHandleW(None) }.map(Into::into).unwrap_or_default()
}

pub fn register_class(name: &str, proc: WndProc, style: WNDCLASS_STYLES) {
    let name = HSTRING::from(name);
    // SAFETY: the class name outlives the call and Windows copies it. Registering twice fails harmlessly.
    unsafe {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style,
            lpfnWndProc: Some(proc),
            hInstance: instance(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: icon(32),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&class);
    }
}

/// The executable's icon at a pixel size. Shared by the system, so it is never destroyed here.
pub fn icon(size: i32) -> HICON {
    // SAFETY: resource 1 is embedded by build.rs; a failure yields a null icon.
    unsafe {
        LoadImageW(Some(instance()), PCWSTR(std::ptr::without_provenance(1)), IMAGE_ICON, size, size, LR_SHARED)
            .map(|h| HICON(h.0))
            .unwrap_or_default()
    }
}

pub fn point(l: LPARAM) -> POINT {
    POINT { x: i32::from(l.0 as u16 as i16), y: i32::from((l.0 >> 16) as u16 as i16) }
}

pub fn low(v: usize) -> u32 {
    (v & 0xFFFF) as u32
}

pub fn high(v: usize) -> u32 {
    (v >> 16 & 0xFFFF) as u32
}

pub fn key_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: reads this thread's keyboard state.
    unsafe { GetKeyState(i32::from(key.0)) < 0 }
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: the buffer length is passed through the slice.
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn window_text(hwnd: HWND) -> String {
    // SAFETY: the buffer length is passed through the slice.
    unsafe {
        let mut buf = vec![0u16; GetWindowTextLengthW(hwnd).max(0) as usize + 1];
        let n = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

pub fn set_window_text(hwnd: HWND, text: &str) {
    // SAFETY: Windows copies the string.
    let _ = unsafe { SetWindowTextW(hwnd, &HSTRING::from(text)) };
}

pub fn window_rect(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    // SAFETY: `r` is live for the call.
    let _ = unsafe { GetWindowRect(hwnd, &mut r) };
    r
}

pub fn post(hwnd: HWND, msg: u32, w: usize, l: isize) -> bool {
    // SAFETY: only plain integers are passed.
    unsafe { PostMessageW(Some(hwnd), msg, WPARAM(w), LPARAM(l)) }.is_ok()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub work: RECT,
    pub dpi: u32,
}

fn describe(monitor: HMONITOR) -> Option<Monitor> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let (mut x, mut y) = (96, 96);
    // SAFETY: `cbSize` announces the extended structure, whose first field is MONITORINFO.
    unsafe {
        if !GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()).as_bool() {
            return None;
        }
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
    }
    let end = info.szDevice.iter().position(|c| *c == 0).unwrap_or(info.szDevice.len());
    Some(Monitor { name: String::from_utf16_lossy(&info.szDevice[..end]), work: info.monitorInfo.rcWork, dpi: x })
}

pub fn monitor_at(p: POINT) -> Monitor {
    if let Some(list) = super::test_mode::screens() {
        let away = |lo: i32, at: i32, hi: i32| i64::from((lo - at).max(at - hi + 1).max(0));
        let distance =
            |m: &Monitor| away(m.work.left, p.x, m.work.right).pow(2) + away(m.work.top, p.y, m.work.bottom).pow(2);
        if let Some(m) = list.into_iter().min_by_key(distance) {
            return m;
        }
    }
    // SAFETY: MONITOR_DEFAULTTONEAREST always yields a monitor.
    let found = describe(unsafe { MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST) });
    found.unwrap_or(Monitor { name: String::new(), work: RECT { left: 0, top: 0, right: 1280, bottom: 720 }, dpi: 96 })
}

pub fn monitors() -> Vec<Monitor> {
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC};
    use windows::core::BOOL;
    if let Some(list) = super::test_mode::screens() {
        return list;
    }
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        // SAFETY: `out` is the vector passed below, alive for the whole enumeration.
        let list = unsafe { &mut *(out.0 as *mut Vec<Monitor>) };
        list.extend(describe(m));
        true.into()
    }
    let mut list: Vec<Monitor> = Vec::new();
    // SAFETY: the callback runs synchronously, before `list` goes out of scope.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut list as isize)) };
    list
}

/// Asks the theme engine for dark context menus. The two entry points are exported by ordinal
/// only; if a future Windows drops them, menus simply stay light.
pub fn enable_dark_menus() {
    // SAFETY: uxtheme.dll is loaded from System32. On the supported builds (1903+) ordinal 135 is
    // SetPreferredAppMode(int) -> int and ordinal 136 is FlushMenuThemes().
    unsafe {
        let Ok(module) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        let (Some(set), Some(flush)) =
            (GetProcAddress(module, PCSTR(135 as *const u8)), GetProcAddress(module, PCSTR(136 as *const u8)))
        else {
            return;
        };
        let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set);
        const FORCE_DARK: i32 = 2;
        set(FORCE_DARK);
        flush();
    }
}

/// Puts text on the clipboard.
pub fn copy_text(owner: HWND, text: &str) -> Result<()> {
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: the block is large enough for `wide`. After SetClipboardData succeeds it belongs to
    // Windows; before that it is freed here.
    unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE, size_of_val(wide.as_slice()))?;
        let to = GlobalLock(block).cast::<u16>();
        if to.is_null() {
            let _ = GlobalFree(Some(block));
            return Err(windows::core::Error::from_thread().into());
        }
        to.copy_from_nonoverlapping(wide.as_ptr(), wide.len());
        let _ = GlobalUnlock(block);
        let set = OpenClipboard(Some(owner)).and_then(|()| {
            let set =
                EmptyClipboard().and_then(|()| SetClipboardData(CF_UNICODETEXT, Some(HANDLE(block.0))).map(|_| ()));
            let _ = CloseClipboard();
            set
        });
        if set.is_err() {
            let _ = GlobalFree(Some(block));
        }
        Ok(set?)
    }
}
