//! The one panel component. Every overlay panel is built from these pieces so
//! they look and behave the same; the rules are written down in DESIGN.md.

use crate::desktop::{BG, FG, LINE, MID};
use crate::grid::{CellRect, Grid, Line, Rgb};

/// A centered panel: cleared box, single-line frame, " title " at x+2.
/// None when the screen is too small for `min_w` x `min_h`.
pub fn open(g: &mut Grid, w: i32, h: i32, min_w: i32, min_h: i32, title: &str, frame: Rgb) -> Option<CellRect> {
    let r = centered(g, w, h);
    if r.w < min_w || r.h < min_h {
        return None;
    }
    draw(g, r, title, frame);
    Some(r)
}

pub fn centered(g: &Grid, w: i32, h: i32) -> CellRect {
    let w = w.min(g.cols - 4);
    let h = h.min(g.rows - 4);
    CellRect::new((g.cols - w) / 2, (g.rows - h) / 2, w, h)
}

/// Frame and title at a given place (toasts, the calendar and weather panels place themselves).
pub fn draw(g: &mut Grid, r: CellRect, title: &str, frame: Rgb) {
    g.fill(r, ' ', FG, BG);
    g.frame(r, Line::Single, frame);
    if !title.is_empty() {
        g.text(r.x + 2, r.y, &format!(" {} ", crate::i18n::t(title)), FG, None, r.x + r.w - 2);
    }
}

/// Key hints on the bottom border: " enter pick  esc close ".
pub fn hint(g: &mut Grid, r: CellRect, text: &str) {
    g.text(r.x + 2, r.y + r.h - 1, &format!(" {} ", crate::i18n::t(text.trim())), MID, None, r.x + r.w - 2);
}

/// A horizontal rule inside the panel.
pub fn rule(g: &mut Grid, r: CellRect, y: i32) {
    for x in r.x + 3..r.x + r.w - 2 {
        g.put(x, y, '─', LINE);
    }
}

/// One list row; the selected one is inverted. Returns (fg, bg) for its text.
pub fn row(g: &mut Grid, r: CellRect, y: i32, selected: bool) -> (Rgb, Option<Rgb>) {
    if selected {
        g.fill(CellRect::new(r.x + 1, y, r.w - 2, 1), ' ', BG, FG);
        (BG, Some(FG))
    } else {
        (FG, None)
    }
}

/// First visible index so that `sel` stays on screen in a list of `rows`.
pub fn scroll(len: usize, rows: usize, sel: usize) -> usize {
    sel.saturating_sub(rows.saturating_sub(1)).min(len.saturating_sub(rows))
}
