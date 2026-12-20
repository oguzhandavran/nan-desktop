//! The one panel component. Every overlay panel is built from these pieces so
//! they look and behave the same; the rules are written down in DESIGN.md.

use crate::desktop::{ACCENT, BG, FG, LINE, MID, RAISED, VOID};
use crate::grid::{CellRect, Grid, Line, Rgb};

/// A centered panel: shadow, filled surface, rounded frame, " title " at x+2.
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
    shadow(g, r);
    g.fill(r, ' ', FG, BG);
    g.frame(r, Line::Round, frame);
    if !title.is_empty() {
        g.text(r.x + 2, r.y, &format!(" {title} "), FG, None, r.x + r.w - 2);
    }
}

/// A one-cell shadow to the right and below, offset by one.
pub fn shadow(g: &mut Grid, r: CellRect) {
    for y in r.y + 1..=r.y + r.h {
        g.put_bg(r.x + r.w, y, ' ', VOID, VOID);
    }
    for x in r.x + 1..r.x + r.w {
        g.put_bg(x, r.y + r.h, ' ', VOID, VOID);
    }
}

/// Text in the panel's top-right corner on the frame: counts, a path, the time.
pub fn context(g: &mut Grid, r: CellRect, text: &str) {
    let t = format!(" {} ", text.trim());
    let x = r.x + r.w - 2 - t.chars().count() as i32;
    g.text(x.max(r.x + 2), r.y, &t, MID, None, r.x + r.w - 2);
}

/// Key hints on the bottom border: "enter pick  esc close". Each key is a
/// raised chip, its word beside it; what does not fit is dropped from the
/// end and an ellipsis says so.
pub fn hint(g: &mut Grid, r: CellRect, text: &str) {
    chips(g, r.x + 2, r.y + r.h - 1, text, r.x + r.w - 3);
}

/// "key word  key word" as key chips with their words, from x up to `right`.
/// Returns the x after the last one drawn.
pub fn chips(g: &mut Grid, x: i32, y: i32, text: &str, right: i32) -> i32 {
    let pairs: Vec<&str> = text.trim().split("  ").map(str::trim).filter(|p| !p.is_empty()).collect();
    let width = |p: &str| p.chars().count() as i32 + 2;
    let mut x = x;
    for (i, p) in pairs.iter().enumerate() {
        // keep room for the ellipsis unless this is the last pair
        let room = if i + 1 < pairs.len() { 3 } else { 0 };
        if x + width(p) + room > right {
            return g.text(x, y, " … ", MID, Some(BG), right + 1);
        }
        let (key, word) = p.split_once(' ').unwrap_or((p, ""));
        x = g.text(x, y, &format!(" {key} "), FG, Some(RAISED), right);
        if !word.is_empty() {
            x = g.text(x, y, &format!(" {word}"), MID, Some(BG), right);
        }
        x = g.text(x, y, " ", MID, Some(BG), right);
    }
    x
}

/// Width of `chips` for the same text, when it all fits.
pub fn chips_width(text: &str) -> i32 {
    text.trim().split("  ").map(str::trim).filter(|p| !p.is_empty()).map(|p| p.chars().count() as i32 + 3).sum()
}

/// A horizontal rule inside the panel.
pub fn rule(g: &mut Grid, r: CellRect, y: i32) {
    for x in r.x + 3..r.x + r.w - 2 {
        g.put(x, y, '─', LINE);
    }
}

/// Paint a row as selected: raised ground, an accent bar at its left edge.
/// Returns (fg, bg) for the text on it.
pub fn select(g: &mut Grid, x: i32, y: i32, w: i32) -> (Rgb, Option<Rgb>) {
    g.fill(CellRect::new(x, y, w, 1), ' ', FG, RAISED);
    g.put_bg(x, y, '▌', ACCENT, RAISED);
    (FG, Some(RAISED))
}

/// One list row. Returns (fg, bg) for its text.
pub fn row(g: &mut Grid, r: CellRect, y: i32, selected: bool) -> (Rgb, Option<Rgb>) {
    if selected {
        select(g, r.x + 1, y, r.w - 2)
    } else {
        (FG, None)
    }
}

/// First visible index so that `sel` stays on screen in a list of `rows`.
pub fn scroll(len: usize, rows: usize, sel: usize) -> usize {
    sel.saturating_sub(rows.saturating_sub(1)).min(len.saturating_sub(rows))
}
