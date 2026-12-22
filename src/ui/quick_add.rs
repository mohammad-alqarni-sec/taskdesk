//! Ctrl+Alt+T: a one-line window in its own short-lived process. It loads no drawing library,
//! so it opens quickly and the widget stays hidden. The previous window gets the focus back.

use super::{edit, erase};
use crate::core::{NewTask, Result};
use crate::platform::{
    ipc::{self, Role, Single},
    shell, win,
};
use crate::store::{Draft, Store, USER, data_dir};
use std::cell::Cell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, w};

thread_local! {
    static EDIT: Cell<HWND> = Cell::new(HWND::default());
    /// Focus was gained once; losing it afterwards means the user moved on.
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static SAVING: Cell<bool> = const { Cell::new(false) };
}

pub fn run() -> Result<()> {
    let Some(_single) = Single::acquire(Role::QuickAdd)? else { return Ok(()) };
    // SAFETY: no preconditions.
    let previous = unsafe { GetForegroundWindow() };
    let mut at = POINT::default();
    // SAFETY: `at` is live for the call.
    let _ = unsafe { GetCursorPos(&mut at) };
    let m = win::monitor_at(at);
    let scale = m.dpi as f32 / 96.0;
    let px = |v: f32| (v * scale).round() as i32;
    let (w, h) = (px(460.0), px(52.0));
    let (x, y) = (m.work.left + (m.work.right - m.work.left - w) / 2, m.work.top + (m.work.bottom - m.work.top) / 5);
    let class = ipc::class(Role::QuickAdd);
    win::register_class(&class, proc, CS_DROPSHADOW);
    // SAFETY: standard creation; the window and its child die with this thread.
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            &HSTRING::from(class),
            w!("Quick add"),
            WS_POPUP | WS_CLIPCHILDREN,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(win::instance()),
            None,
        )?;
        edit::round_window(hwnd, RECT { left: 0, top: 0, right: w, bottom: h }, px(12.0));
        let font = edit::Font::new(16.0, scale, 400);
        let options = edit::Options { text: "", cue: "Add a task, then press Enter", multiline: false, limit: 500 };
        let edit = edit::create(hwnd, &font, &options)?;
        let line = px(23.0);
        let _ = MoveWindow(edit, px(18.0), (h - line) / 2, w - px(36.0), line, false);
        let _ = ShowWindow(edit, SW_SHOWNA);
        EDIT.set(edit);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        edit::focus(edit, true);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !previous.is_invalid() && ACTIVE.get() {
            let _ = SetForegroundWindow(previous);
        }
        let _ = DestroyWindow(hwnd);
        drop(font);
    }
    Ok(())
}

/// Adds the typed task. The window stays open with the text if that fails.
fn save(hwnd: HWND) {
    let text = win::window_text(EDIT.get());
    if text.trim().is_empty() {
        // SAFETY: ends this thread's message loop.
        return unsafe { PostQuitMessage(0) };
    }
    SAVING.set(true);
    let added = Store::open(&data_dir(), USER)
        .and_then(|mut s| s.add(NewTask { title: text, ..Default::default() }).map(|_| drop(s.auto_backup())));
    match added {
        Ok(()) => {
            ipc::notify_data_changed(None);
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
        }
        Err(e) => {
            shell::message(Some(hwnd), &e.to_string(), MB_OK | MB_ICONWARNING);
            SAVING.set(false);
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return erase(hwnd, w),
        WM_CTLCOLOREDIT => return edit::colors(w),
        WM_COMMAND if win::high(w.0) == EN_CHANGE => edit::follow_direction(HWND(l.0 as *mut _)),
        WM_SETFOCUS => edit::focus(EDIT.get(), false),
        edit::EDIT_KEY if w.0 as u16 == VK_RETURN.0 => save(hwnd),
        // SAFETY: ends this thread's message loop.
        edit::EDIT_KEY if w.0 as u16 == VK_ESCAPE.0 => unsafe { PostQuitMessage(0) },
        edit::EDIT_KEY => {}
        WM_ACTIVATE if win::low(w.0) != WA_INACTIVE => ACTIVE.set(true),
        WM_ACTIVATE if ACTIVE.get() && !SAVING.get() => {
            // The user clicked elsewhere: keep unfinished text for the widget to offer again.
            let text = win::window_text(EDIT.get());
            if !text.trim().is_empty()
                && let Ok(s) = Store::open(&data_dir(), USER)
                && s.draft().is_ok_and(|d| d.is_none())
            {
                let _ = s.set_draft(Some(&Draft { task_id: None, text }));
            }
            ACTIVE.set(false);
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
        }
        // SAFETY: ends this thread's message loop.
        WM_CLOSE => unsafe { PostQuitMessage(0) },
        // SAFETY: default handling for everything else.
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    LRESULT(0)
}
