//! Small click-through windows that float above everything: the drag preview and tooltips.

use super::gfx::{Gfx, Painter};
use crate::core::Result;
use crate::platform::{ipc, win};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, w};

pub struct Overlay(HWND);

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: default handling only.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// A layered window that never takes the focus.
pub fn layered(class: &str, proc: win::WndProc, extra: WINDOW_EX_STYLE, owner: Option<HWND>) -> Result<HWND> {
    win::register_class(class, proc, CS_DBLCLKS);
    // SAFETY: standard creation with a class registered above.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | extra,
            &HSTRING::from(class),
            w!("TaskDesk"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            owner,
            None,
            Some(win::instance()),
            None,
        )?
    };
    Ok(hwnd)
}

impl Overlay {
    pub fn new() -> Result<Overlay> {
        let class = ipc::class(ipc::Role::Widget) + ".Overlay";
        Ok(Overlay(layered(&class, wndproc, WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOPMOST, None)?))
    }

    pub fn show(&self, gfx: &Gfx, at: POINT, size: (f32, f32), scale: f32, opacity: u8, draw: impl FnOnce(&Painter)) {
        let px = |v: f32| (v * scale).ceil() as i32;
        let drawn = gfx.render(px(size.0), px(size.1), scale, draw).and_then(|s| s.present(self.0, at, opacity));
        if drawn.is_ok() {
            // SAFETY: the window is owned by this value.
            let _ = unsafe { ShowWindow(self.0, SW_SHOWNOACTIVATE) };
        }
    }

    pub fn move_to(&self, at: POINT) {
        // SAFETY: the window is owned by this value.
        let _ = unsafe { SetWindowPos(self.0, None, at.x, at.y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) };
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        // SAFETY: destroys the window created by `new` on the same thread.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}
