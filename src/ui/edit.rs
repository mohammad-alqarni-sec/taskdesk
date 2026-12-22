//! Native EDIT controls: Windows supplies IME, bidirectional editing, clipboard and spelling
//! behaviour. This module adds matching colours and a direction that follows the text.

use super::theme::{BUTTON, FONT, TEXT, TEXT_MUTED};
use crate::core::{Result, bidi};
use crate::platform::win;
use std::sync::OnceLock;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::{EM_LIMITTEXT, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

/// Posted to the parent: wparam = key, lparam = the control. Enter, Escape and Tab only.
pub const EDIT_KEY: u32 = WM_APP + 60;

/// A GDI font that is deleted with its owner.
pub struct Font(HFONT);

impl Font {
    pub fn new(size: f32, scale: f32, weight: i32) -> Font {
        let mut f = LOGFONTW {
            lfHeight: -(size * scale).round() as i32,
            lfWeight: weight,
            lfCharSet: DEFAULT_CHARSET,
            lfQuality: CLEARTYPE_QUALITY,
            ..Default::default()
        };
        for (to, from) in f.lfFaceName.iter_mut().zip(FONT.encode_utf16()) {
            *to = from;
        }
        // SAFETY: `f` is live for the call.
        Font(unsafe { CreateFontIndirectW(&f) })
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: controls that used the font are destroyed first by their owners.
        let _ = unsafe { DeleteObject(self.0.into()) };
    }
}

pub struct Options<'a> {
    pub text: &'a str,
    pub cue: &'a str,
    pub multiline: bool,
    pub limit: usize,
}

pub fn create(parent: HWND, font: &Font, o: &Options) -> Result<HWND> {
    let lines = if o.multiline { ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN } else { ES_AUTOHSCROLL };
    // EDIT needs CRLF line ends.
    let text = if o.multiline { o.text.replace("\r\n", "\n").replace('\n', "\r\n") } else { o.text.to_owned() };
    // SAFETY: the control is a child of `parent` and is destroyed with it.
    unsafe {
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            &HSTRING::from(text),
            WS_CHILD | WINDOW_STYLE(lines as u32),
            0,
            0,
            10,
            10,
            Some(parent),
            None,
            Some(win::instance()),
            None,
        )?;
        SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0.0 as usize)), Some(LPARAM(0)));
        SendMessageW(edit, EM_LIMITTEXT, Some(WPARAM(o.limit)), None);
        // Owned by the control from here on; freed when it is destroyed.
        let cue = Box::into_raw(Box::new(o.cue.encode_utf16().collect::<Vec<u16>>()));
        if !SetWindowSubclass(edit, Some(subclass), 1, cue as usize).as_bool() {
            drop(Box::from_raw(cue));
        }
        follow_direction(edit);
        Ok(edit)
    }
}

/// Gives the control the reading order of its text. Every language stays aligned to the left.
pub fn follow_direction(edit: HWND) {
    let text = win::window_text(edit);
    if text.chars().nth(1).is_none() {
        // The hint appears or disappears here, and the control repaints only what it typed.
        // SAFETY: repaints a live control.
        let _ = unsafe { InvalidateRect(Some(edit), None, true) };
    }
    let rtl = bidi::is_rtl(&text);
    // SAFETY: plain style changes on a live control.
    unsafe {
        let ex = GetWindowLongPtrW(edit, GWL_EXSTYLE);
        let reading = WS_EX_RTLREADING.0 as isize;
        let new_ex = if rtl { ex | reading } else { ex & !reading };
        if ex != new_ex {
            SetWindowLongPtrW(edit, GWL_EXSTYLE, new_ex);
            let _ = InvalidateRect(Some(edit), None, true);
        }
    }
}

pub fn focus(edit: HWND, select_all: bool) {
    let start = if select_all { 0 } else { -1i32 as u32 as usize };
    let end = if select_all { -1 } else { win::window_text(edit).encode_utf16().count() as isize };
    // SAFETY: the control belongs to this thread.
    unsafe {
        let _ = SetFocus(Some(edit));
        let start = if select_all { start } else { end as usize };
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(start)), Some(LPARAM(end)));
    }
}

/// Answers WM_CTLCOLOREDIT without touching application state, because it can arrive at any time.
pub fn colors(dc: WPARAM) -> LRESULT {
    static BRUSH: OnceLock<usize> = OnceLock::new();
    let dc = HDC(dc.0 as *mut _);
    // SAFETY: the brush lives for the whole process.
    unsafe {
        SetTextColor(dc, COLORREF(TEXT.bgr()));
        SetBkColor(dc, COLORREF(BUTTON.bgr()));
        LRESULT(*BRUSH.get_or_init(|| CreateSolidBrush(COLORREF(BUTTON.bgr())).0 as usize) as isize)
    }
}

/// Rounded corners on Windows 11; a region elsewhere.
pub fn round_window(hwnd: HWND, r: RECT, radius: i32) {
    use windows::Win32::Graphics::Dwm::*;
    let (corner, no_border, dark) = (DWMWCP_ROUND, DWMWA_COLOR_NONE, 1i32);
    // SAFETY: each attribute is passed with its documented 4-byte type.
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, (&raw const no_border).cast(), 4);
        if DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, (&raw const corner).cast(), 4).is_err() {
            let region = CreateRoundRectRgn(0, 0, r.right - r.left + 1, r.bottom - r.top + 1, radius * 2, radius * 2);
            SetWindowRgn(hwnd, Some(region), true);
        }
    }
}

/// Draws the hint of an empty field. The system's own hint colour is unreadable on charcoal.
fn draw_cue(edit: HWND, cue: &[u16]) {
    let mut text = cue.to_vec();
    let mut r = RECT::default();
    // SAFETY: everything selected into the device context is put back before it is released.
    unsafe {
        if text.is_empty() || GetWindowTextLengthW(edit) > 0 || GetClientRect(edit, &mut r).is_err() {
            return;
        }
        let _ = HideCaret(Some(edit));
        let dc = GetDC(Some(edit));
        let font = SendMessageW(edit, WM_GETFONT, None, None).0;
        let old = SelectObject(dc, HGDIOBJ(font as *mut _));
        SetTextColor(dc, COLORREF(TEXT_MUTED.bgr()));
        SetBkMode(dc, TRANSPARENT);
        r.left += 1;
        DrawTextW(dc, &mut text, &mut r, DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
        SelectObject(dc, old);
        ReleaseDC(Some(edit), dc);
        let _ = ShowCaret(Some(edit));
    }
}

fn delete_word(edit: HWND) {
    use windows::Win32::UI::Controls::{EM_GETSEL, EM_REPLACESEL};
    let (mut start, mut end) = (0u32, 0u32);
    // SAFETY: the pointers are live for the synchronous messages.
    unsafe {
        SendMessageW(edit, EM_GETSEL, Some(WPARAM(&raw mut start as usize)), Some(LPARAM(&raw mut end as isize)));
        if start == end {
            let text: Vec<u16> = win::window_text(edit).encode_utf16().collect();
            let space = |i: usize| char::from_u32(u32::from(text[i])).is_some_and(char::is_whitespace);
            let mut at = (start as usize).min(text.len());
            while at > 0 && space(at - 1) {
                at -= 1;
            }
            while at > 0 && !space(at - 1) {
                at -= 1;
            }
            SendMessageW(edit, EM_SETSEL, Some(WPARAM(at)), Some(LPARAM(end as isize)));
        }
        SendMessageW(edit, EM_REPLACESEL, Some(WPARAM(1)), Some(LPARAM(PCWSTR(w!("").0).0 as isize)));
    }
}

unsafe extern "system" fn subclass(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _: usize, cue: usize) -> LRESULT {
    // SAFETY: called by Windows with a live control.
    unsafe {
        let multiline = GetWindowLongPtrW(hwnd, GWL_STYLE) & ES_MULTILINE as isize != 0;
        let cue = cue as *mut Vec<u16>;
        match msg {
            WM_PAINT => {
                let result = DefSubclassProc(hwnd, msg, w, l);
                draw_cue(hwnd, &*cue);
                return result;
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(subclass), 1);
                drop(Box::from_raw(cue));
            }
            WM_KEYDOWN => {
                let key = VIRTUAL_KEY(w.0 as u16);
                let handled =
                    matches!(key, VK_ESCAPE | VK_TAB) || key == VK_RETURN && (!multiline || win::key_down(VK_CONTROL));
                if handled {
                    if let Ok(parent) = GetParent(hwnd) {
                        win::post(parent, EDIT_KEY, w.0, hwnd.0 as isize);
                    }
                    return LRESULT(0);
                }
                if key == VK_BACK && win::key_down(VK_CONTROL) {
                    delete_word(hwnd);
                    return LRESULT(0);
                }
            }
            // The matching characters would beep or insert control codes.
            WM_CHAR if matches!(w.0, 0x1B | 0x09 | 0x7F) || w.0 == 0x0D && !multiline || w.0 == 0x0A => {
                return LRESULT(0);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, w, l)
    }
}
