//! Soft shadows, computed once per size into a separate click-through window. Keeping them out
//! of the main window lets clicks beside a panel reach the desktop.

use super::gfx::{Rect, Surface};
use crate::core::Result;

/// Space around the widget reserved for the shadow, in device-independent units.
pub const MARGIN: f32 = 30.0;

/// (vertical offset, blur sigma, strength): a wide ambient shadow and a tight contact shadow.
const LAYERS: [(f32, f32, f32); 2] = [(6.0, 9.0, 0.36), (1.5, 2.5, 0.24)];

/// Gauss error function (Abramowitz and Stegun 7.1.27), accurate to 5e-4.
fn erf(x: f32) -> f32 {
    let a = x.abs();
    let d = 1.0 + a * (0.278_393 + a * (0.230_389 + a * (0.000_972 + a * 0.078_108)));
    let y = 1.0 - 1.0 / (d * d * d * d);
    if x < 0.0 { -y } else { y }
}

/// Coverage of a blurred box along one axis.
fn band(at: f32, lo: f32, hi: f32, sigma: f32) -> f32 {
    let k = std::f32::consts::FRAC_1_SQRT_2 / sigma;
    0.5 * (erf((at - lo) * k) - erf((at - hi) * k))
}

/// Distance outside a rounded rectangle; negative inside.
fn distance(x: f32, y: f32, r: &Rect, radius: f32) -> f32 {
    let qx = (x - r.cx()).abs() - r.w / 2.0 + radius;
    let qy = (y - r.cy()).abs() - r.h / 2.0 + radius;
    qx.max(qy).min(0.0) + qx.max(0.0).hypot(qy.max(0.0)) - radius
}

/// Renders the shadows of `shapes` for a widget of `w` by `h` units.
pub fn render(shapes: &[(Rect, f32)], w: f32, h: f32, scale: f32) -> Result<Surface> {
    let size = |v: f32| ((v + 2.0 * MARGIN) * scale).ceil() as i32;
    let mut surface = Surface::new(size(w), size(h))?;
    let stride = surface.w as usize;
    let mut alpha = vec![0f32; surface.pixels().len()];
    // Pixels well inside a panel end up empty, so nothing is computed for them.
    let inside = |rect: &Rect, radius: f32, y: f32| {
        let px = |x: f32| (x + MARGIN) * scale;
        let straight = y >= rect.y + radius && y <= rect.bottom() - radius;
        let (from, to) = (px(rect.x).ceil() as usize + 1, (px(rect.right()).floor() as usize).saturating_sub(1));
        if straight && from < to { from..to.min(stride) } else { 0..0 }
    };
    for (rect, radius) in shapes {
        for (dy, sigma, strength) in LAYERS {
            let reach = sigma * 3.0;
            let col = |x: f32| ((x + MARGIN) * scale).clamp(0.0, stride as f32) as usize;
            let row = |y: f32| ((y + MARGIN) * scale).clamp(0.0, (alpha.len() / stride) as f32) as usize;
            let xs: Vec<f32> = (col(rect.x - reach)..col(rect.right() + reach))
                .map(|px| band((px as f32 + 0.5) / scale - MARGIN, rect.x, rect.right(), sigma))
                .collect();
            let start = col(rect.x - reach);
            for py in row(rect.y + dy - reach)..row(rect.bottom() + dy + reach) {
                let v = band((py as f32 + 0.5) / scale - MARGIN, rect.y + dy, rect.bottom() + dy, sigma) * strength;
                let skip = inside(rect, *radius, (py as f32 + 0.5) / scale - MARGIN);
                let end = start + xs.len();
                let parts = if skip.is_empty() { [start..end, end..end] } else { [start..skip.start, skip.end..end] };
                for part in parts {
                    let us = &xs[part.start - start..part.end - start];
                    for (a, u) in alpha[py * stride..][part].iter_mut().zip(us) {
                        // Combine like stacked translucent layers.
                        *a = 1.0 - (1.0 - *a) * (1.0 - u * v);
                    }
                }
            }
        }
    }
    // Nothing under the panels, so a translucent panel shows the desktop and not its own shadow.
    for (rect, radius) in shapes {
        let first = ((rect.y + MARGIN) * scale) as usize;
        let last = (((rect.bottom() + MARGIN) * scale).ceil() as usize).min(alpha.len() / stride);
        let left = ((rect.x + MARGIN) * scale) as usize;
        let right = (((rect.right() + MARGIN) * scale).ceil() as usize).min(stride);
        for py in first..last {
            let empty = inside(rect, *radius, (py as f32 + 0.5) / scale - MARGIN);
            alpha[py * stride..][empty.clone()].fill(0.0);
            for px in (left..right).filter(|px| !empty.contains(px)) {
                let (x, y) = ((px as f32 + 0.5) / scale - MARGIN, (py as f32 + 0.5) / scale - MARGIN);
                let outside = (distance(x, y, rect, *radius) * scale + 0.5).clamp(0.0, 1.0);
                alpha[py * stride + px] *= outside;
            }
        }
    }
    for (pixel, a) in surface.pixels().iter_mut().zip(&alpha) {
        // Premultiplied black: only the alpha channel is set.
        *pixel = ((a * 255.0 + 0.5) as u32) << 24;
    }
    Ok(surface)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soft_outside_and_empty_inside() {
        let r = Rect::new(0.0, 0.0, 100.0, 60.0);
        let mut s = render(&[(r, 12.0)], 100.0, 60.0, 1.0).unwrap();
        let w = s.w as usize;
        let m = MARGIN as usize;
        let at = |s: &mut Surface, x: usize, y: usize| s.pixels()[y * w + x] >> 24;
        assert_eq!(at(&mut s, m + 50, m + 30), 0, "inside");
        assert_eq!(at(&mut s, 0, 0), 0, "far corner");
        let (near, far) = (at(&mut s, m + 50, m + 62), at(&mut s, m + 50, m + 80));
        assert!(near > 60 && near < 160 && far < near / 2, "{near} {far}");
        // The skipped middle meets the computed edge without a seam, at any scale.
        let shapes = [(r, 12.0), (Rect::new(112.0, 0.0, 100.0, 90.0), 12.0)];
        for scale in [1.0, 1.25, 3.0] {
            let mut s = render(&shapes, 212.0, 90.0, scale).unwrap();
            let (w, y) = (s.w as usize, ((MARGIN + 30.0) * scale) as usize);
            let row: Vec<u32> = s.pixels()[y * w..][..w].iter().map(|p| p >> 24).collect();
            let at = |x: f32| ((x + MARGIN) * scale) as usize;
            assert!(row[at(2.0)..at(98.0)].iter().all(|a| *a == 0), "{scale}: {row:?}");
            assert!(row[at(100.0) + 2..at(112.0) - 1].iter().all(|a| *a > 40), "{scale}: {row:?}");
        }
    }
}
