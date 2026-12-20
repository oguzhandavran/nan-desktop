//! Workspaces and master/stack tiling, all in grid cells so every window
//! snaps to the character grid.

use smithay::desktop::Window;

use crate::grid::CellRect;

pub const WORKSPACES: usize = 9;

/// How tiled windows are arranged. `mod+tab` steps through them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Layout {
    /// Master column on the left, the rest stacked on the right.
    #[default]
    Tile,
    /// Master row on top, the rest side by side below.
    BStack,
    /// Rows and columns, as square as the count allows.
    Grid,
    /// Every window a column of its own.
    Columns,
    /// Columns on an endless strip; the screen shows a few and follows focus (niri).
    Scroll,
}

impl Layout {
    pub const ALL: [Layout; 5] = [Layout::Tile, Layout::BStack, Layout::Grid, Layout::Columns, Layout::Scroll];

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|l| *l == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    pub fn name(self) -> &'static str {
        match self {
            Layout::Tile => "tile",
            Layout::BStack => "bstack",
            Layout::Grid => "grid",
            Layout::Columns => "columns",
            Layout::Scroll => "scroll",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|l| l.name() == s)
    }
}

/// Everything `tile` needs besides the count and the area.
pub struct Params<'a> {
    pub layout: Layout,
    pub ratio: f32,
    pub nmaster: usize,
    pub gap: i32,
    /// Size weight per window, in order (1.0 = even share).
    pub weights: &'a [f32],
}

pub struct Workspace {
    pub windows: Vec<Window>,
    pub focus: usize,
    pub ratio: f32,
    /// Floating windows and their frames (cells, screen-relative), last on top.
    pub floating: Vec<(Window, CellRect)>,
    /// Dialogs the user tiled by hand: do not auto-float them again.
    pub forced_tiled: Vec<Window>,
    /// Window covering the whole screen (no bar, no frame).
    pub fullscreen: Option<Window>,
    /// Monocle: only the focused tiled window is shown, using the whole work area.
    pub monocle: bool,
    pub layout: Layout,
    /// Windows in the master area.
    pub nmaster: usize,
    /// Size weights set by hand (default 1.0).
    pub weights: Vec<(Window, f32)>,
    /// Scroll layout: the first column on screen.
    pub scroll: usize,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            windows: Vec::new(),
            focus: 0,
            ratio: 0.55,
            floating: Vec::new(),
            forced_tiled: Vec::new(),
            fullscreen: None,
            monocle: false,
            layout: Layout::Tile,
            nmaster: 1,
            weights: Vec::new(),
            scroll: 0,
        }
    }
}

impl Workspace {
    /// Scroll layout: columns on screen at once; the master ratio sets their width.
    pub fn scroll_visible(&self) -> usize {
        ((1.0 / self.ratio.max(0.1)).round() as usize).clamp(1, 6)
    }

    /// Keep the focused column on screen. Returns (columns left of the screen, right of it).
    pub fn follow_scroll(&mut self) -> (usize, usize) {
        let tiled: Vec<&Window> = self.windows.iter().filter(|w| self.float_rect(w).is_none()).collect();
        let n = tiled.len();
        let v = self.scroll_visible().min(n.max(1));
        let fi = self.focused().and_then(|f| tiled.iter().position(|w| *w == f)).unwrap_or(0);
        if fi < self.scroll {
            self.scroll = fi;
        } else if fi >= self.scroll + v {
            self.scroll = fi + 1 - v;
        }
        self.scroll = self.scroll.min(n.saturating_sub(v));
        (self.scroll, n.saturating_sub(self.scroll + v))
    }

    pub fn focused(&self) -> Option<&Window> {
        self.windows.get(self.focus)
    }

    pub fn clamp_focus(&mut self) {
        if self.focus >= self.windows.len() {
            self.focus = self.windows.len().saturating_sub(1);
        }
    }

    pub fn cycle_focus(&mut self, step: isize) {
        let n = self.windows.len() as isize;
        if n > 0 {
            self.focus = (self.focus as isize + step).rem_euclid(n) as usize;
        }
    }

    pub fn swap(&mut self, step: isize) {
        let n = self.windows.len() as isize;
        if n < 2 {
            return;
        }
        let j = (self.focus as isize + step).rem_euclid(n) as usize;
        self.windows.swap(self.focus, j);
        self.focus = j;
    }

    pub fn promote(&mut self) {
        if self.focus > 0 && self.focus < self.windows.len() {
            let w = self.windows.remove(self.focus);
            self.windows.insert(0, w);
            self.focus = 0;
        }
    }

    pub fn weight(&self, w: &Window) -> f32 {
        self.weights.iter().find(|(x, _)| x == w).map_or(1.0, |(_, f)| *f)
    }

    /// Grow (or shrink) the focused window's share of its column or row.
    pub fn grow(&mut self, by: f32) {
        let Some(w) = self.focused().cloned() else { return };
        let v = (self.weight(&w) + by).clamp(0.25, 4.0);
        match self.weights.iter_mut().find(|(x, _)| *x == w) {
            Some(slot) => slot.1 = v,
            None => self.weights.push((w, v)),
        }
    }

    /// Move the focused window to index `j`'s place (swap).
    pub fn swap_with(&mut self, j: usize) {
        if j < self.windows.len() && self.focus < self.windows.len() && j != self.focus {
            self.windows.swap(self.focus, j);
            self.focus = j;
        }
    }

    pub fn float_rect(&self, w: &Window) -> Option<CellRect> {
        self.floating.iter().find(|(x, _)| x == w).map(|(_, r)| *r)
    }

    pub fn set_float(&mut self, w: &Window, r: CellRect) {
        match self.floating.iter_mut().find(|(x, _)| x == w) {
            Some(slot) => slot.1 = r,
            None => self.floating.push((w.clone(), r)),
        }
        self.forced_tiled.retain(|x| x != w);
    }

    pub fn unfloat(&mut self, w: &Window) {
        self.floating.retain(|(x, _)| x != w);
        if !self.forced_tiled.contains(w) {
            self.forced_tiled.push(w.clone());
        }
    }

    /// Move a floating window to the top of the stack.
    pub fn raise(&mut self, w: &Window) {
        if let Some(i) = self.floating.iter().position(|(x, _)| x == w) {
            let f = self.floating.remove(i);
            self.floating.push(f);
        }
    }

    pub fn remove(&mut self, w: &Window) -> bool {
        if self.fullscreen.as_ref() == Some(w) {
            self.fullscreen = None;
        }
        self.floating.retain(|(x, _)| x != w);
        self.forced_tiled.retain(|x| x != w);
        self.weights.retain(|(x, _)| x != w);
        let Some(i) = self.windows.iter().position(|x| x == w) else {
            return false;
        };
        self.windows.remove(i);
        if i < self.focus || self.focus >= self.windows.len() {
            self.focus = self.focus.saturating_sub(1);
        }
        self.clamp_focus();
        true
    }
}

/// Split `len` cells starting at `start` into parts sized by `weights`,
/// `gap` cells apart, at least `min` each. Returns (offset, size) pairs.
fn split(start: i32, len: i32, weights: &[f32], gap: i32, min: i32) -> Vec<(i32, i32)> {
    let k = weights.len() as i32;
    if k == 0 {
        return vec![];
    }
    let free = (len - gap * (k - 1)).max(min * k);
    let total: f32 = weights.iter().sum::<f32>().max(0.001);
    let mut out = Vec::with_capacity(weights.len());
    let mut pos = start;
    let mut used = 0;
    for (i, w) in weights.iter().enumerate() {
        let size = if i as i32 == k - 1 {
            (free - used).max(min)
        } else {
            ((free as f32 * w / total).round() as i32).max(min)
        };
        out.push((pos, size));
        pos += size + gap;
        used += size;
    }
    out
}

/// Frame rectangles (outer, including the 1-cell border) for `n` windows.
pub fn tile(n: usize, area: CellRect, p: &Params) -> Vec<CellRect> {
    if n == 0 {
        return vec![];
    }
    let w = |i: usize| p.weights.get(i).copied().unwrap_or(1.0);
    let gap = p.gap.max(0);
    let nm = p.nmaster.clamp(1, n);
    match p.layout {
        _ if n == 1 => vec![area],
        Layout::Tile | Layout::BStack => {
            let horizontal = p.layout == Layout::Tile;
            let (len, min_main) = if horizontal { (area.w, 6) } else { (area.h, 3) };
            let has_stack = n > nm;
            let main = if has_stack {
                ((len as f32 * p.ratio) as i32).clamp(min_main, (len - min_main - gap).max(min_main))
            } else {
                len
            };
            let mut out = Vec::with_capacity(n);
            let mweights: Vec<f32> = (0..nm).map(w).collect();
            let sweights: Vec<f32> = (nm..n).map(w).collect();
            if horizontal {
                for (y, h) in split(area.y, area.h, &mweights, gap, 3) {
                    out.push(CellRect::new(area.x, y, main, h));
                }
                if has_stack {
                    let sx = area.x + main + gap;
                    for (y, h) in split(area.y, area.h, &sweights, gap, 3) {
                        out.push(CellRect::new(sx, y, area.x + area.w - sx, h));
                    }
                }
            } else {
                for (x, wd) in split(area.x, area.w, &mweights, gap, 6) {
                    out.push(CellRect::new(x, area.y, wd, main));
                }
                if has_stack {
                    let sy = area.y + main + gap;
                    for (x, wd) in split(area.x, area.w, &sweights, gap, 6) {
                        out.push(CellRect::new(x, sy, wd, area.y + area.h - sy));
                    }
                }
            }
            out
        }
        Layout::Columns | Layout::Scroll => {
            let ws: Vec<f32> = (0..n).map(w).collect();
            split(area.x, area.w, &ws, gap, 6).into_iter().map(|(x, wd)| CellRect::new(x, area.y, wd, area.h)).collect()
        }
        Layout::Grid => {
            let cols = (n as f32).sqrt().ceil() as usize;
            let rows = n.div_ceil(cols);
            let row_rects = split(area.y, area.h, &vec![1.0; rows], gap, 3);
            let mut out = Vec::with_capacity(n);
            for (r, (y, h)) in row_rects.into_iter().enumerate() {
                // the last row takes what is left, stretched across
                let in_row = if r == rows - 1 { n - cols * (rows - 1) } else { cols };
                let first = r * cols;
                let ws: Vec<f32> = (first..first + in_row).map(w).collect();
                for (x, wd) in split(area.x, area.w, &ws, gap, 6) {
                    out.push(CellRect::new(x, y, wd, h));
                }
            }
            out
        }
    }
}

/// Index of the nearest frame from `from` in a direction (dx, dy one of -1/0/1).
pub fn neighbour(frames: &[CellRect], from: usize, dx: i32, dy: i32) -> Option<usize> {
    let f = frames.get(from)?;
    let (cx, cy) = (f.x * 2 + f.w, f.y * 2 + f.h);
    frames
        .iter()
        .enumerate()
        .filter(|(i, r)| {
            *i != from && {
                // strictly beyond the current frame's edge, and overlapping across
                let beyond = match (dx, dy) {
                    (1, _) => r.x >= f.x + f.w,
                    (-1, _) => r.x + r.w <= f.x,
                    (_, 1) => r.y >= f.y + f.h,
                    _ => r.y + r.h <= f.y,
                };
                let overlap = if dx != 0 { r.y < f.y + f.h && r.y + r.h > f.y } else { r.x < f.x + f.w && r.x + r.w > f.x };
                beyond && overlap
            }
        })
        .min_by_key(|(_, r)| {
            let (rx, ry) = (r.x * 2 + r.w, r.y * 2 + r.h);
            (rx - cx).abs() + (ry - cy).abs()
        })
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(layout: Layout, nmaster: usize, weights: &[f32]) -> Params<'_> {
        Params { layout, ratio: 0.5, nmaster, gap: 1, weights }
    }

    fn covers(rects: &[CellRect], area: CellRect) {
        for r in rects {
            assert!(r.x >= area.x && r.y >= area.y && r.x + r.w <= area.x + area.w && r.y + r.h <= area.y + area.h, "{r:?} outside {area:?}");
        }
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                let apart = a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                assert!(apart, "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn every_layout_fits_and_never_overlaps() {
        let area = CellRect::new(0, 2, 160, 42);
        for layout in Layout::ALL {
            for n in 1..=9 {
                for nm in 1..=3 {
                    let r = tile(n, area, &params(layout, nm, &[]));
                    assert_eq!(r.len(), n, "{layout:?} n={n}");
                    covers(&r, area);
                }
            }
        }
    }

    #[test]
    fn tile_uses_the_whole_height() {
        let area = CellRect::new(0, 2, 100, 40);
        let r = tile(3, area, &params(Layout::Tile, 1, &[]));
        assert_eq!(r[0].h, 40);
        assert_eq!(r[2].y + r[2].h, 42);
    }

    #[test]
    fn weights_grow_a_window() {
        let area = CellRect::new(0, 0, 100, 41);
        let r = tile(3, area, &params(Layout::Tile, 1, &[1.0, 2.0, 1.0]));
        assert!(r[1].h > r[2].h);
    }

    #[test]
    fn two_masters_share_the_column() {
        let area = CellRect::new(0, 0, 100, 41);
        let r = tile(3, area, &params(Layout::Tile, 2, &[]));
        assert_eq!(r[0].x, r[1].x);
        assert!(r[2].x > r[0].x);
    }

    #[test]
    fn neighbours_by_direction() {
        let area = CellRect::new(0, 0, 100, 41);
        let r = tile(3, area, &params(Layout::Tile, 1, &[]));
        assert_eq!(neighbour(&r, 0, 1, 0), Some(1));
        assert_eq!(neighbour(&r, 1, 0, 1), Some(2));
        assert_eq!(neighbour(&r, 2, -1, 0), Some(0));
        assert_eq!(neighbour(&r, 0, -1, 0), None);
    }
}
