//! Colours and measures taken from the approved references: floating-en.png, the first row of
//! material-comparison.png, the middle row of palette-comparison.png and duotone-icons.png.

use crate::core::Status;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub rgb: u32,
    pub a: f32,
}

impl Color {
    pub const fn new(rgb: u32) -> Color {
        Color { rgb, a: 1.0 }
    }

    pub const fn alpha(self, a: f32) -> Color {
        Color { rgb: self.rgb, a }
    }

    /// GDI order (0x00BBGGRR).
    pub const fn bgr(self) -> u32 {
        (self.rgb & 0xFF) << 16 | self.rgb & 0xFF00 | self.rgb >> 16
    }
}

pub const TOOLBAR: Color = Color::new(0x20242A);
pub const PANEL: Color = Color::new(0x191B20);
/// Panel under a dragged task.
pub const PANEL_TARGET: Color = Color::new(0x22252C);
pub const BUTTON: Color = Color::new(0x15171B);
pub const BUTTON_HOVER: Color = Color::new(0x2B2F37);
pub const BUTTON_PRESSED: Color = Color::new(0x0E1012);
pub const ROW_HOVER: Color = Color::new(0x23262D);
pub const ROW_SELECTED: Color = Color::new(0x2B2F38);
pub const HANDLE: Color = Color::new(0x4A5060);
pub const TEXT: Color = Color::new(0xF8F5F2);
pub const TEXT_DONE: Color = Color::new(0xA2A4A9);
pub const TEXT_LOW: Color = Color::new(0xC2C3C7);
pub const TEXT_MUTED: Color = Color::new(0x9A9EA8);
pub const RING: Color = Color::new(0xA9ABB0);
pub const FOCUS: Color = Color::new(0xC9CCD3);
pub const CHECK: Color = Color::new(0x0B0C0E);

pub const ICON_LIGHT: Color = Color::new(0xF8F5F2);
pub const ICON_MID: Color = Color::new(0x787B81);
pub const ICON_DARK: Color = Color::new(0x4A4B52);

pub const FINISH: Color = Color::new(0x78B47C);

pub fn status(s: Status) -> Color {
    match s {
        Status::Todo => Color::new(0x569CD2),
        Status::InProgress => Color::new(0xD9AF44),
        Status::Finish => FINISH,
    }
}

pub const FONT: &str = "Segoe UI";
