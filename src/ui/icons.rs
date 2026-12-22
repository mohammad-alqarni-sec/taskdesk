//! DuoTone icons drawn from vector geometry. Coordinates are fractions of the button square,
//! measured from duotone-icons.png.

use super::gfx::{Align, Painter, Rect, Seg, Style};
use super::theme::{BUTTON, Color, ICON_DARK, ICON_LIGHT, ICON_MID, TEXT_MUTED};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Search,
    Calendar,
    Bell,
    Sliders,
    ChevronDown,
    ChevronUp,
    ChevronLeft,
    ChevronRight,
    Close,
    Plus,
    Minus,
}

/// Draws an icon centred in `r`, sized by its shorter side.
pub fn draw(p: &Painter, icon: Icon, r: Rect, fade: f32) {
    let s = r.w.min(r.h);
    let (ox, oy) = (r.cx() - s / 2.0, r.cy() - s / 2.0);
    let at = |x: f32, y: f32| (ox + x * s, oy + y * s);
    let (light, mid, dark) = (ICON_LIGHT.alpha(fade), ICON_MID.alpha(fade), ICON_DARK.alpha(fade));
    let rect = |x: f32, y: f32, w: f32, h: f32| Rect::new(ox + x * s, oy + y * s, w * s, h * s);
    let line = |points: &[(f32, f32)], width: f32| {
        let points: Vec<(f32, f32)> = points.iter().map(|(x, y)| at(*x, *y)).collect();
        p.stroke(&points, width * s, light);
    };
    match icon {
        Icon::Search => {
            p.stroke(&[at(0.62, 0.65), at(0.765, 0.79)], 0.135 * s, mid);
            let (x, y) = at(0.42, 0.455);
            p.circle(x, y, 0.292 * s, light);
            p.circle(x, y, 0.207 * s, dark);
        }
        Icon::Calendar => {
            let body = rect(0.168, 0.22, 0.663, 0.616);
            p.round_rect(body, 0.11 * s, light);
            {
                let _clip = p.clip(rect(0.0, 0.387, 1.0, 0.613));
                p.round_rect(body, 0.11 * s, dark);
            }
            for x in [0.349, 0.648] {
                p.round_rect(rect(x - 0.041, 0.14, 0.082, 0.165), 0.041 * s, mid);
            }
            for x in [0.354, 0.55] {
                for y in [0.47, 0.637] {
                    p.round_rect(rect(x, y, 0.095, 0.094), 0.025 * s, light);
                }
            }
        }
        Icon::Bell => {
            let (x, y) = at(0.502, 0.212);
            p.circle(x, y, 0.06 * s, light);
            let c = |v: [f32; 6]| {
                let ((a, b), (c, d), (e, f)) = (at(v[0], v[1]), at(v[2], v[3]), at(v[4], v[5]));
                Seg::Curve([a, b, c, d, e, f])
            };
            p.fill(
                at(0.502, 0.195),
                &[
                    c([0.66, 0.2, 0.728, 0.33, 0.738, 0.47]),
                    c([0.748, 0.6, 0.827, 0.64, 0.827, 0.72]),
                    c([0.827, 0.75, 0.70, 0.77, 0.502, 0.77]),
                    c([0.304, 0.77, 0.177, 0.75, 0.177, 0.72]),
                    c([0.177, 0.64, 0.256, 0.6, 0.266, 0.47]),
                    c([0.276, 0.33, 0.344, 0.2, 0.502, 0.195]),
                ],
                light,
            );
            let (x, y) = at(0.502, 0.73);
            p.ellipse(x, y, 0.32 * s, 0.053 * s, dark);
            let _clip = p.clip(rect(0.0, 0.76, 1.0, 0.24));
            let (x, y) = at(0.502, 0.79);
            p.circle(x, y, 0.085 * s, light);
        }
        Icon::Sliders => {
            for (y, knob) in [(0.29, 0.62), (0.5, 0.36), (0.71, 0.66)] {
                line(&[(0.23, y), (0.77, y)], 0.052);
                let (x, y) = at(knob, y);
                p.circle(x, y, 0.092 * s, light);
                p.circle(x, y, 0.046 * s, BUTTON.alpha(fade));
            }
        }
        Icon::ChevronDown => line(&[(0.31, 0.42), (0.5, 0.6), (0.69, 0.42)], 0.075),
        Icon::ChevronUp => line(&[(0.31, 0.58), (0.5, 0.4), (0.69, 0.58)], 0.075),
        Icon::ChevronLeft => line(&[(0.58, 0.31), (0.4, 0.5), (0.58, 0.69)], 0.075),
        Icon::ChevronRight => line(&[(0.42, 0.31), (0.6, 0.5), (0.42, 0.69)], 0.075),
        Icon::Close => {
            line(&[(0.34, 0.34), (0.66, 0.66)], 0.07);
            line(&[(0.66, 0.34), (0.34, 0.66)], 0.07);
        }
        Icon::Plus => {
            line(&[(0.5, 0.26), (0.5, 0.74)], 0.075);
            line(&[(0.26, 0.5), (0.74, 0.5)], 0.075);
        }
        Icon::Minus => line(&[(0.26, 0.5), (0.74, 0.5)], 0.075),
    }
}

/// Small marks inside a task row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Link,
    Pin,
    High,
}

pub fn mark(p: &Painter, mark: Mark, r: Rect, c: Color) {
    let s = r.w.min(r.h);
    let at = |x: f32, y: f32| (r.cx() + (x - 0.5) * s, r.cy() + (y - 0.5) * s);
    match mark {
        // Two open links of a chain, on the diagonal.
        Mark::Link => {
            p.stroke(&[at(0.56, 0.3), at(0.66, 0.2), at(0.8, 0.34), at(0.62, 0.54), at(0.5, 0.46)], 0.1 * s, c);
            p.stroke(&[at(0.44, 0.7), at(0.34, 0.8), at(0.2, 0.66), at(0.38, 0.46), at(0.5, 0.54)], 0.1 * s, c);
        }
        Mark::Pin => {
            p.stroke(&[at(0.5, 0.62), at(0.5, 0.88)], 0.09 * s, TEXT_MUTED);
            p.fill(
                at(0.34, 0.14),
                &[
                    Seg::Line(at(0.66, 0.14).0, at(0.66, 0.14).1),
                    Seg::Line(at(0.62, 0.4).0, at(0.62, 0.4).1),
                    Seg::Line(at(0.76, 0.62).0, at(0.76, 0.62).1),
                    Seg::Line(at(0.24, 0.62).0, at(0.24, 0.62).1),
                    Seg::Line(at(0.38, 0.4).0, at(0.38, 0.4).1),
                ],
                c,
            );
        }
        Mark::High => p.text("!", Style::new(s * 1.05, 700).align(Align::Center), r, c),
    }
}

/// Completion circle: an outline while open; a solid matte disc with a black check when done.
pub fn check(p: &Painter, x: f32, y: f32, r: f32, done: bool, hover: bool) {
    use super::theme::{CHECK, FINISH, RING, TEXT};
    if done {
        p.circle(x, y, r + 0.4, FINISH);
        p.stroke(
            &[(x - r * 0.42, y + r * 0.02), (x - r * 0.1, y + r * 0.34), (x + r * 0.45, y - r * 0.32)],
            r * 0.25,
            CHECK,
        );
    } else {
        p.ring(x, y, r - 0.7, 1.4, if hover { TEXT } else { RING });
    }
}
