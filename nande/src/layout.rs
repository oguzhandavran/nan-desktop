//! Workspaces and master/stack tiling, all in grid cells so every window
//! snaps to the character grid.

use smithay::desktop::Window;

use crate::grid::CellRect;

pub const WORKSPACES: usize = 9;
const GAP: i32 = 1;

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
        }
    }
}

impl Workspace {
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

/// Frame rectangles (outer, including the 1-cell border) for `n` windows.
pub fn tile(n: usize, area: CellRect, ratio: f32) -> Vec<CellRect> {
    match n {
        0 => vec![],
        1 => vec![area],
        _ => {
            let mw = ((area.w as f32 * ratio) as i32).clamp(6, area.w - 6 - GAP);
            let mut out = vec![CellRect::new(area.x, area.y, mw, area.h)];
            let sx = area.x + mw + GAP;
            let sw = area.w - mw - GAP;
            let k = (n - 1) as i32;
            let each = ((area.h - GAP * (k - 1)) / k).max(3);
            for i in 0..k {
                let y = area.y + i * (each + GAP);
                let h = if i == k - 1 { area.y + area.h - y } else { each };
                out.push(CellRect::new(sx, y, sw, h.max(3)));
            }
            out
        }
    }
}
