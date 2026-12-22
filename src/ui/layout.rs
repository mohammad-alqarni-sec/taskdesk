//! Pure geometry of the widget in device-independent units, relative to its top left corner.
//! Nothing here depends on task language: columns and controls never move.

use super::gfx::Rect;
use crate::core::Status;

pub const GAP: f32 = 12.0;
pub const TOOLBAR_H: f32 = 44.0;
pub const TOOLBAR_RADIUS: f32 = 15.0;
pub const PANEL_RADIUS: f32 = 12.0;
pub const PAD: f32 = 14.5;
const HEADER_H: f32 = 35.0;
const FOOTER_H: f32 = 9.0;
/// Extra reach of a panel as a drop target.
const DROP_REACH: f32 = 28.0;
const COLLAPSED_W: f32 = 284.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Add,
    Search,
    Calendar,
    Bell,
    Settings,
    Collapse,
}

impl Button {
    pub const ALL: [Button; 6] =
        [Button::Add, Button::Search, Button::Calendar, Button::Bell, Button::Settings, Button::Collapse];
}

#[derive(Clone, Debug)]
pub struct Input {
    pub width: f32,
    pub font: f32,
    pub max_rows: u32,
    /// Space from the top of the widget to the bottom of the work area.
    pub available: f32,
    pub counts: [usize; 3],
    pub scroll: [f32; 3],
    /// Column with an open editor for a new task.
    pub adding: Option<Status>,
    pub collapsed: bool,
    pub focus: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub rect: Rect,
    /// Visible part of the list.
    pub list: Rect,
    pub rows: usize,
    pub scroll: f32,
    pub max_scroll: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub toolbar: Rect,
    pub panels: [Option<Panel>; 3],
    pub buttons: Vec<(Button, Rect)>,
    pub handle: Rect,
    pub row_h: f32,
    pub w: f32,
    pub h: f32,
}

pub fn row_height(font: f32) -> f32 {
    (font * 1.93).round()
}

/// Smallest height that keeps the toolbar and three rows usable.
pub fn min_height(font: f32, collapsed: bool) -> f32 {
    if collapsed { TOOLBAR_H } else { TOOLBAR_H + GAP + HEADER_H + FOOTER_H + 3.0 * row_height(font) }
}

impl Layout {
    pub fn new(i: &Input) -> Layout {
        let row_h = row_height(i.font);
        let w = if i.collapsed { COLLAPSED_W } else { i.width };
        let toolbar = Rect::new(0.0, 0.0, w, TOOLBAR_H);
        let icon = |from_right: f32| Rect::new(w - 13.0 - 32.0 - from_right * 42.0, 7.0, 32.0, 30.0);
        let mut buttons = Vec::with_capacity(6);
        if i.collapsed {
            buttons.push((Button::Collapse, icon(0.0)));
        } else {
            buttons.push((Button::Add, Rect::new(10.0, 7.0, (i.font * 5.6 + 36.0).round(), 30.0)));
            for (n, b) in Button::ALL[1..].iter().rev().enumerate() {
                buttons.push((*b, icon(n as f32)));
            }
        }
        // Centred, as approved, unless a narrow width would push it into the buttons.
        let mid = if i.collapsed { w - 82.0 } else { w / 2.0 };
        let handle = Rect::new(mid - 21.5, TOOLBAR_H / 2.0 - 2.75, 43.0, 5.5);
        let handle = if i.collapsed { Rect { w: 24.0, x: mid - 12.0, ..handle } } else { handle };

        let mut panels = [None; 3];
        let mut h = TOOLBAR_H;
        if !i.collapsed {
            let column = (w - 2.0 * GAP) / 3.0;
            let top = TOOLBAR_H + GAP;
            let fit = ((i.available - top - HEADER_H - FOOTER_H - GAP) / row_h).floor().max(1.0) as usize;
            for s in Status::ALL {
                if i.focus && s != Status::InProgress {
                    continue;
                }
                let n = s.index();
                let rows = i.counts[n] + usize::from(i.adding == Some(s));
                // An empty column keeps one row for its message.
                let shown = rows.max(1).min(i.max_rows as usize).min(fit);
                let rect =
                    Rect::new(n as f32 * (column + GAP), top, column, HEADER_H + shown as f32 * row_h + FOOTER_H);
                let list = Rect::new(rect.x, rect.y + HEADER_H, column, shown as f32 * row_h);
                let max_scroll = rows.saturating_sub(shown) as f32 * row_h;
                panels[n] = Some(Panel { rect, list, rows, scroll: i.scroll[n].clamp(0.0, max_scroll), max_scroll });
                h = h.max(rect.bottom());
            }
        }
        Layout { toolbar, panels, buttons, handle, row_h, w, h }
    }

    pub fn panel(&self, s: Status) -> Option<&Panel> {
        self.panels[s.index()].as_ref()
    }

    pub fn surfaces(&self) -> impl Iterator<Item = (Rect, f32)> {
        std::iter::once((self.toolbar, TOOLBAR_RADIUS))
            .chain(self.panels.iter().flatten().map(|p| (p.rect, PANEL_RADIUS)))
    }

    pub fn header(&self, s: Status) -> Option<Rect> {
        self.panel(s).map(|p| Rect::new(p.rect.x, p.rect.y, p.rect.w, HEADER_H))
    }

    /// Unclipped rectangle of a row.
    pub fn row(&self, s: Status, index: usize) -> Option<Rect> {
        let p = self.panel(s)?;
        Some(Rect::new(p.rect.x, p.list.y + index as f32 * self.row_h - p.scroll, p.rect.w, self.row_h))
    }

    pub fn row_at(&self, x: f32, y: f32) -> Option<(Status, usize)> {
        Status::ALL.into_iter().find_map(|s| {
            let p = self.panel(s).filter(|p| p.list.contains(x, y))?;
            let index = ((y - p.list.y + p.scroll) / self.row_h) as usize;
            (index < p.rows).then_some((s, index))
        })
    }

    /// Column and insertion index for a drop. The gaps and the desktop are not targets.
    pub fn drop_at(&self, x: f32, y: f32) -> Option<(Status, usize)> {
        Status::ALL.into_iter().find_map(|s| {
            let p = self.panel(s)?;
            if !Rect::new(p.rect.x, p.rect.y, p.rect.w, p.rect.h + DROP_REACH).contains(x, y) {
                return None;
            }
            let index = ((y - p.list.y + p.scroll) / self.row_h).round().max(0.0) as usize;
            Some((s, index.min(p.rows)))
        })
    }

    /// Scroll offset that brings a row fully into view.
    pub fn scroll_to(&self, s: Status, index: usize) -> f32 {
        let Some(p) = self.panel(s) else { return 0.0 };
        let top = index as f32 * self.row_h;
        p.scroll.min(top).max(top + self.row_h - p.list.h).clamp(0.0, p.max_scroll)
    }
}

/// Keeps a group of `size` inside `[lo, hi]`; a group that does not fit starts at `lo`.
pub fn keep_inside(at: i32, size: i32, lo: i32, hi: i32) -> i32 {
    at.min(hi - size).max(lo)
}

/// Moves an edge onto a guide line when it is close to it.
pub fn snap(at: i32, size: i32, lo: i32, hi: i32, margin: i32, reach: i32) -> i32 {
    for target in [lo + margin, hi - margin - size, lo, hi - size] {
        if (at - target).abs() <= reach {
            return target;
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(counts: [usize; 3]) -> Input {
        Input {
            width: 650.0,
            font: 14.5,
            max_rows: 10,
            available: 900.0,
            counts,
            scroll: [0.0; 3],
            adding: None,
            collapsed: false,
            focus: false,
        }
    }

    fn heights(l: &Layout) -> Vec<f32> {
        l.panels.iter().flatten().map(|p| p.rect.h).collect()
    }

    #[test]
    fn only_the_long_column_grows() {
        let a = heights(&Layout::new(&input([2, 6, 2])));
        assert_eq!(a[0], a[2]);
        assert_eq!(a[1] - a[0], 4.0 * row_height(14.5));
        let b = heights(&Layout::new(&input([2, 5, 3])));
        assert_eq!((b[0], a[1] - b[1], b[2] - a[2]), (a[0], row_height(14.5), row_height(14.5)));
    }

    #[test]
    fn columns_share_a_top_and_keep_their_order() {
        let l = Layout::new(&input([0, 40, 3]));
        let p: Vec<_> = l.panels.iter().flatten().collect();
        assert!(p.iter().all(|x| x.rect.y == TOOLBAR_H + GAP));
        assert!(p[0].rect.right() + GAP - p[1].rect.x < 0.01 && p[1].rect.x < p[2].rect.x);
        assert!((p[2].rect.right() - 650.0).abs() < 0.01);
    }

    #[test]
    fn long_lists_scroll_within_the_limits() {
        let l = Layout::new(&input([0, 40, 0]));
        let p = l.panel(Status::InProgress).unwrap();
        assert_eq!((p.list.h, p.max_scroll), (10.0 * l.row_h, 30.0 * l.row_h));
        let low = Layout::new(&Input { available: 260.0, ..input([0, 40, 0]) });
        assert!(low.h <= 260.0);
        assert_eq!(l.scroll_to(Status::InProgress, 39), p.max_scroll);
        assert_eq!(l.scroll_to(Status::InProgress, 3), 0.0);
    }

    #[test]
    fn gaps_and_space_below_are_not_targets() {
        let l = Layout::new(&input([2, 6, 2]));
        let first = l.panel(Status::Todo).unwrap().rect;
        assert_eq!(l.drop_at(first.right() + GAP / 2.0, first.y + 20.0), None);
        assert_eq!(l.drop_at(first.cx(), first.bottom() + 60.0), None);
        assert_eq!(l.drop_at(first.cx(), first.y + 5.0), Some((Status::Todo, 0)));
        assert_eq!(l.drop_at(first.cx(), first.bottom() + 5.0), Some((Status::Todo, 2)));
        assert_eq!(l.row_at(first.cx(), l.row(Status::Todo, 1).unwrap().cy()), Some((Status::Todo, 1)));
    }

    #[test]
    fn toolbar_controls_never_overlap() {
        for (width, font) in [(520.0, 20.0), (650.0, 14.5), (1100.0, 12.0)] {
            let l = Layout::new(&Input { width, font, ..input([1, 1, 1]) });
            let mut r: Vec<Rect> = l.buttons.iter().map(|b| b.1).chain([l.handle]).collect();
            r.sort_by(|a, b| a.x.total_cmp(&b.x));
            assert!(r.windows(2).all(|w| w[0].right() < w[1].x), "{width} {font}: {r:?}");
        }
    }

    #[test]
    fn collapsed_and_focus_modes() {
        let l = Layout::new(&Input { collapsed: true, ..input([2, 6, 2]) });
        assert_eq!((l.h, l.panels.iter().flatten().count(), l.buttons.len()), (TOOLBAR_H, 0, 1));
        let l = Layout::new(&Input { focus: true, ..input([2, 6, 2]) });
        assert!(l.panel(Status::Todo).is_none() && l.panel(Status::InProgress).is_some());
    }

    #[test]
    fn placement_helpers() {
        assert_eq!(keep_inside(5000, 100, 0, 1000), 900);
        assert_eq!(keep_inside(-50, 2000, 0, 1000), 0);
        assert_eq!(snap(27, 100, 0, 1000, 24, 8), 24);
        assert_eq!(snap(874, 100, 0, 1000, 24, 8), 876);
        assert_eq!(snap(400, 100, 0, 1000, 24, 8), 400);
    }
}
