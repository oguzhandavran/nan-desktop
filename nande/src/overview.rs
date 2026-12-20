//! mod+g: all nine workspaces at once, as a 3x3 grid of boxes listing their
//! windows. Arrows pick a workspace, tab a window in it, enter goes there;
//! shift+arrows carry the picked window to the next workspace over.

use smithay::input::keyboard::Keysym;
use smithay::utils::IsAlive;

use crate::layout::WORKSPACES;
use crate::state::Nan;

pub struct Overview {
    /// the picked workspace, 0..9
    pub ws: usize,
    /// the picked window in it
    pub win: usize,
}

/// The workspace one step away in the 3x3 grid, or None at the edge.
pub fn neighbour(ws: usize, dx: i32, dy: i32) -> Option<usize> {
    let (x, y) = ((ws % 3) as i32 + dx, (ws / 3) as i32 + dy);
    ((0..3).contains(&x) && (0..3).contains(&y)).then_some((y * 3 + x) as usize).filter(|&n| n < WORKSPACES)
}

impl Nan {
    pub fn toggle_overview(&mut self) {
        if self.overview.take().is_some() {
            return;
        }
        let ws = self.current_ws();
        let win = self.workspaces[ws].focus;
        self.overview = Some(Overview { ws, win });
    }

    /// A click while the overview is open: a window goes to it, a box to that
    /// workspace, outside the panel closes it. True while the overview is open.
    pub fn overview_click(&mut self) -> bool {
        if self.overview.is_none() {
            return false;
        }
        let Some(s) = self.screens.get(self.active) else { return false };
        let local = self.pointer_loc - s.origin.to_f64();
        let (col, row) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        let inside = |r: &crate::grid::CellRect| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h;
        let hits = self.overview_hits.borrow().clone();
        // rows first (they sit inside boxes), then boxes, then the panel
        let hit = hits.iter().filter(|h| h.2.is_some()).find(|h| inside(&h.0)).or_else(|| hits.iter().filter(|h| h.2.is_none() && h.1 != usize::MAX).find(|h| inside(&h.0)));
        match hit {
            // a window: going there or dragging it waits for the release
            Some(&(_, ws, Some(win))) => {
                self.overview = Some(Overview { ws, win });
                self.overview_press = Some((ws, win));
            }
            Some(&(_, ws, None)) => {
                let win = self.workspaces[ws].focus;
                self.overview = Some(Overview { ws, win });
                self.overview_key(Keysym::Return, None, false);
            }
            None if !hits.first().is_some_and(|h| inside(&h.0)) => self.overview = None,
            None => {}
        }
        true
    }

    /// The release after a press on a window: dropped on another box, the
    /// window moves to that workspace; else go to it.
    pub fn overview_release(&mut self) {
        let Some((from, win)) = self.overview_press.take() else { return };
        if self.overview.is_none() {
            return;
        }
        let Some(s) = self.screens.get(self.active) else { return };
        let local = self.pointer_loc - s.origin.to_f64();
        let (col, row) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        let target = self
            .overview_hits
            .borrow()
            .iter()
            .filter(|h| h.2.is_none() && h.1 != usize::MAX)
            .find(|h| col >= h.0.x && col < h.0.x + h.0.w && row >= h.0.y && row < h.0.y + h.0.h)
            .map(|h| h.1);
        match target {
            Some(to) if to != from => {
                let Some(w) = self.workspaces[from].windows.get(win).cloned() else { return };
                self.focus_window(&w);
                self.run(crate::input::Action::MoveTo(to));
                let win = self.workspaces[to].windows.iter().position(|x| *x == w).unwrap_or(0);
                // the overview stays, now on the window's new home
                self.overview = Some(Overview { ws: to, win });
            }
            _ => self.overview_key(Keysym::Return, None, false),
        }
    }

    pub fn overview_key(&mut self, sym: Keysym, ch: Option<char>, shift: bool) {
        let Some(o) = self.overview.as_mut() else { return };
        let step = match sym {
            Keysym::Left | Keysym::h | Keysym::H => Some((-1, 0)),
            Keysym::Right | Keysym::l | Keysym::L => Some((1, 0)),
            Keysym::Up | Keysym::k | Keysym::K => Some((0, -1)),
            Keysym::Down | Keysym::j | Keysym::J => Some((0, 1)),
            _ => None,
        };
        if let Some((dx, dy)) = step {
            let Some(to) = neighbour(o.ws, dx, dy) else { return };
            if shift {
                // carry the picked window over
                let Some(w) = self.workspaces[o.ws].windows.get(o.win).cloned() else { return };
                self.focus_window(&w);
                self.run(crate::input::Action::MoveTo(to));
                let win = self.workspaces[to].windows.iter().position(|x| *x == w).unwrap_or(0);
                self.overview = Some(Overview { ws: to, win });
            } else {
                o.ws = to;
                o.win = self.workspaces[to].focus;
            }
            return;
        }
        match sym {
            Keysym::Escape | Keysym::q => self.overview = None,
            Keysym::Tab => {
                let n = self.workspaces[o.ws].windows.len().max(1);
                o.win = (o.win + 1) % n;
            }
            Keysym::ISO_Left_Tab => {
                let n = self.workspaces[o.ws].windows.len().max(1);
                o.win = (o.win + n - 1) % n;
            }
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                let (ws, win) = (o.ws, o.win);
                self.overview = None;
                match self.workspaces[ws].windows.get(win).filter(|w| w.alive()).cloned() {
                    Some(w) => {
                        if let Some(i) = self.minimized.iter().position(|m| *m == w) {
                            self.minimized.remove(i);
                        }
                        self.focus_window(&w);
                    }
                    None => self.run(crate::input::Action::Workspace(ws)),
                }
            }
            _ => {
                // a digit picks that workspace
                if let Some(d) = ch.and_then(|c| c.to_digit(10)).filter(|d| (1..=WORKSPACES as u32).contains(d)) {
                    o.ws = d as usize - 1;
                    o.win = self.workspaces[o.ws].focus;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn grid() {
        assert_eq!(super::neighbour(0, 1, 0), Some(1));
        assert_eq!(super::neighbour(0, -1, 0), None);
        assert_eq!(super::neighbour(4, 0, 1), Some(7));
        assert_eq!(super::neighbour(8, 0, 1), None);
    }
}
