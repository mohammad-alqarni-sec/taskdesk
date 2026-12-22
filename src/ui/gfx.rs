//! Direct2D and DirectWrite drawing into a memory bitmap. The software rasteriser is used on
//! purpose: a hardware device would add tens of megabytes to a window that is drawn only when
//! something changes. Bitmaps live only while a window is being updated.

use super::theme::{Color, FONT};
use crate::core::{Result, bidi};
use std::cell::RefCell;
use std::collections::HashMap;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::{HSTRING, Interface, w};
use windows_numerics::Vector2;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }

    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    pub fn inset(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, (self.w - 2.0 * dx).max(0.0), (self.h - 2.0 * dy).max(0.0))
    }

    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.right(), bottom: self.bottom() }
    }
}

/// A top-down 32-bit premultiplied bitmap selected into its own device context.
pub struct Surface {
    pub dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    pub w: i32,
    pub h: i32,
}

impl Surface {
    pub fn new(w: i32, h: i32) -> Result<Surface> {
        let (w, h) = (w.max(1), h.max(1));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: the bitmap stays selected until Drop; `bits` is valid for w * h pixels.
        unsafe {
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bitmap.into());
            Ok(Surface { dc, bitmap, old, bits: bits.cast(), w, h })
        }
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: the section holds exactly w * h pixels and `&mut self` makes the access unique.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize)
        }
    }

    /// Hands the pixels to a layered window. Windows keeps its own copy.
    pub fn present(&self, hwnd: HWND, at: POINT, opacity: u8) -> Result<()> {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: opacity,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let (size, origin) = (SIZE { cx: self.w, cy: self.h }, POINT::default());
        // SAFETY: all pointers reference live locals.
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                None,
                Some(&at),
                Some(&size),
                Some(self.dc),
                Some(&origin),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )?;
        }
        Ok(())
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: restores the original bitmap before deleting ours.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub size: f32,
    pub weight: i32,
    pub align: Align,
    /// Wrap onto several lines instead of ending with an ellipsis.
    pub wrap: bool,
}

/// Sides of the rectangle, whatever the direction of the text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

impl Style {
    pub const fn new(size: f32, weight: i32) -> Style {
        Style { size, weight, align: Align::Left, wrap: false }
    }

    pub const fn align(self, align: Align) -> Style {
        Style { align, ..self }
    }

    pub const fn wrap(self) -> Style {
        Style { wrap: true, ..self }
    }
}

type FormatKey = (u32, i32);

pub struct Gfx {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    round: ID2D1StrokeStyle,
    formats: RefCell<HashMap<FormatKey, (IDWriteTextFormat, IDWriteInlineObject)>>,
}

impl Gfx {
    pub fn new() -> Result<Gfx> {
        // SAFETY: COM creation; the wrappers own their references. Used on one thread only.
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            // An isolated factory keeps its font cache private and releases it with the process.
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let target = d2d.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            })?;
            // ClearType needs an opaque background, so transparent surfaces use grayscale.
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = target.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?;
            let round = d2d.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 10.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )?;
            Ok(Gfx { d2d, dwrite, target, brush, round, formats: RefCell::default() })
        }
    }

    /// Draws `w` by `h` pixels at `scale` pixels per unit.
    pub fn render(&self, w: i32, h: i32, scale: f32, draw: impl FnOnce(&Painter)) -> Result<Surface> {
        let surface = Surface::new(w, h)?;
        let bounds = RECT { left: 0, top: 0, right: surface.w, bottom: surface.h };
        // SAFETY: the surface outlives BeginDraw/EndDraw.
        unsafe {
            self.target.BindDC(surface.dc, &bounds)?;
            self.target.SetDpi(96.0 * scale, 96.0 * scale);
            self.target.BeginDraw();
            self.target.Clear(Some(&D2D1_COLOR_F::default()));
            draw(&Painter { gfx: self });
            self.target.EndDraw(None, None)?;
        }
        Ok(surface)
    }

    fn format(&self, style: Style) -> Result<(IDWriteTextFormat, IDWriteInlineObject)> {
        let key = ((style.size * 16.0) as u32, style.weight);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Ok(f.clone());
        }
        // SAFETY: strings outlive the calls.
        let made = unsafe {
            let format = self.dwrite.CreateTextFormat(
                &HSTRING::from(FONT),
                None,
                DWRITE_FONT_WEIGHT(style.weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                style.size,
                w!("en-us"),
            )?;
            let ellipsis = self.dwrite.CreateEllipsisTrimmingSign(&format)?;
            (format, ellipsis)
        };
        self.formats.borrow_mut().insert(key, made.clone());
        Ok(made)
    }

    fn layout(&self, text: &str, style: Style, w: f32, h: f32) -> Result<IDWriteTextLayout> {
        let (format, ellipsis) = self.format(style)?;
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let rtl = bidi::is_rtl(text);
        // "Leading" and "trailing" follow the reading direction.
        let align = match (style.align, rtl) {
            (Align::Left, false) | (Align::Right, true) => DWRITE_TEXT_ALIGNMENT_LEADING,
            (Align::Center, _) => DWRITE_TEXT_ALIGNMENT_CENTER,
            _ => DWRITE_TEXT_ALIGNMENT_TRAILING,
        };
        // SAFETY: setters on a layout owned here.
        unsafe {
            let layout = self.dwrite.CreateTextLayout(&utf16, &format, w.max(0.0), h.max(0.0))?;
            if rtl {
                layout.SetReadingDirection(DWRITE_READING_DIRECTION_RIGHT_TO_LEFT)?;
            }
            layout.SetTextAlignment(align)?;
            if style.wrap {
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            } else {
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            }
            // Cut inside a Latin word, Arabic text would show its ellipsis in the middle of the line.
            let mixed = rtl && text.contains(' ') && text.contains(|c: char| c.is_ascii_alphabetic());
            let granularity =
                if mixed { DWRITE_TRIMMING_GRANULARITY_WORD } else { DWRITE_TRIMMING_GRANULARITY_CHARACTER };
            let trimming = DWRITE_TRIMMING { granularity, ..Default::default() };
            layout.SetTrimming(&trimming, &ellipsis)?;
            Ok(layout)
        }
    }

    /// Size of the text, wrapped to `w` when the style wraps.
    pub fn measure(&self, text: &str, style: Style, w: f32) -> (f32, f32) {
        let mut m = DWRITE_TEXT_METRICS::default();
        // SAFETY: `m` is live for the call.
        let ok = self
            .layout(text, style, w, 10_000.0)
            .and_then(|l| unsafe { l.cast::<IDWriteTextLayout>()?.GetMetrics(&mut m) }.map_err(Into::into));
        if ok.is_ok() { (m.widthIncludingTrailingWhitespace, m.height) } else { (0.0, 0.0) }
    }
}

/// Drawing operations in device-independent units.
pub struct Painter<'a> {
    pub gfx: &'a Gfx,
}

/// Removes its clip when dropped.
pub struct Clip<'a>(&'a ID2D1DCRenderTarget);

impl Drop for Clip<'_> {
    fn drop(&mut self) {
        // SAFETY: pairs with the push that created this value.
        unsafe { self.0.PopAxisAlignedClip() };
    }
}

/// One figure: a start point followed by segments.
pub enum Seg {
    Line(f32, f32),
    Curve([f32; 6]),
}

impl<'a> Painter<'a> {
    fn brush(&self, c: Color) -> &'a ID2D1SolidColorBrush {
        let part = |shift: u32| (c.rgb >> shift & 0xFF) as f32 / 255.0;
        // SAFETY: the brush belongs to the target being drawn.
        unsafe { self.gfx.brush.SetColor(&D2D1_COLOR_F { r: part(16), g: part(8), b: part(0), a: c.a }) };
        &self.gfx.brush
    }

    pub fn round_rect(&self, r: Rect, radius: f32, c: Color) {
        let shape = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        // SAFETY: between BeginDraw and EndDraw, as for every method below.
        unsafe { self.gfx.target.FillRoundedRectangle(&shape, self.brush(c)) };
    }

    pub fn round_outline(&self, r: Rect, radius: f32, width: f32, c: Color) {
        let shape = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
        unsafe { self.gfx.target.DrawRoundedRectangle(&shape, self.brush(c), width, None) };
    }

    pub fn circle(&self, x: f32, y: f32, r: f32, c: Color) {
        self.ellipse(x, y, r, r, c);
    }

    pub fn ellipse(&self, x: f32, y: f32, rx: f32, ry: f32, c: Color) {
        let shape = D2D1_ELLIPSE { point: Vector2 { x, y }, radiusX: rx, radiusY: ry };
        unsafe { self.gfx.target.FillEllipse(&shape, self.brush(c)) };
    }

    pub fn ring(&self, x: f32, y: f32, r: f32, width: f32, c: Color) {
        let shape = D2D1_ELLIPSE { point: Vector2 { x, y }, radiusX: r, radiusY: r };
        unsafe { self.gfx.target.DrawEllipse(&shape, self.brush(c), width, None) };
    }

    /// Connected line with round caps and joins.
    pub fn stroke(&self, points: &[(f32, f32)], width: f32, c: Color) {
        let segs: Vec<Seg> = points[1..].iter().map(|p| Seg::Line(p.0, p.1)).collect();
        if let Ok(g) = self.geometry(points[0], &segs, false) {
            unsafe { self.gfx.target.DrawGeometry(&g, self.brush(c), width, &self.gfx.round) };
        }
    }

    pub fn fill(&self, start: (f32, f32), segs: &[Seg], c: Color) {
        if let Ok(g) = self.geometry(start, segs, true) {
            unsafe { self.gfx.target.FillGeometry(&g, self.brush(c), None) };
        }
    }

    fn geometry(&self, start: (f32, f32), segs: &[Seg], closed: bool) -> Result<ID2D1PathGeometry> {
        let v = |x, y| Vector2 { x, y };
        unsafe {
            let g = self.gfx.d2d.CreatePathGeometry()?;
            let sink = g.Open()?;
            sink.BeginFigure(
                v(start.0, start.1),
                if closed { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW },
            );
            for s in segs {
                match s {
                    Seg::Line(x, y) => sink.AddLine(v(*x, *y)),
                    Seg::Curve([a, b, c, d, e, f]) => {
                        sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: v(*a, *b), point2: v(*c, *d), point3: v(*e, *f) })
                    }
                }
            }
            sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            sink.Close()?;
            Ok(g)
        }
    }

    pub fn text(&self, text: &str, style: Style, r: Rect, c: Color) {
        let Ok(layout) = self.gfx.layout(text, style, r.w, r.h) else { return };
        let options = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP;
        // SAFETY: called between BeginDraw and EndDraw with live objects.
        unsafe { self.gfx.target.DrawTextLayout(Vector2 { x: r.x, y: r.y }, &layout, self.brush(c), options) };
    }

    pub fn clip(&self, r: Rect) -> Clip<'a> {
        // SAFETY: called while drawing; `Clip` pops it again.
        unsafe { self.gfx.target.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        Clip(&self.gfx.target)
    }
}
