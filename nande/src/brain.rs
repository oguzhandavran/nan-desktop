//! Brian's Brain, the desktop background: a three-state cellular automaton.
//! off -> on with exactly two "on" neighbours; on -> dying; dying -> off.
//! It lives at braille resolution, 2 x 4 cells of the automaton in each grid
//! cell, drawn with the palette's accents, muted, in slowly drifting bands.

use crate::desktop::SPECTRUM;
use crate::grid::{Grid, Rgb};

const OFF: u8 = 0;
const ON: u8 = 1;
const DYING: u8 = 2;

pub struct Brain {
    pub w: i32,
    pub h: i32,
    cells: Vec<u8>,
    next: Vec<u8>,
    pub gen: u64,
    rng: u64,
}

impl Brain {
    pub fn new(w: i32, h: i32) -> Self {
        let n = (w.max(0) * h.max(0)) as usize;
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1)
            | 1;
        let mut b = Self { w, h, cells: vec![OFF; n], next: vec![OFF; n], gen: 0, rng: seed };
        b.sprinkle(n / 5);
        b
    }

    fn rand(&mut self) -> u64 {
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        self.rng.wrapping_mul(0x2545F4914F6CDD1D)
    }

    fn sprinkle(&mut self, count: usize) {
        if self.cells.is_empty() {
            return;
        }
        for _ in 0..count {
            let i = (self.rand() % self.cells.len() as u64) as usize;
            self.cells[i] = ON;
        }
    }

    /// Drop a small random seed patch so the field never dies out.
    fn seed_patch(&mut self) {
        if self.w < 8 || self.h < 8 {
            return;
        }
        let cx = (self.rand() % (self.w as u64 - 7)) as i32;
        let cy = (self.rand() % (self.h as u64 - 7)) as i32;
        for dy in 0..6 {
            for dx in 0..6 {
                if self.rand() % 3 == 0 {
                    self.cells[((cy + dy) * self.w + cx + dx) as usize] = ON;
                }
            }
        }
    }

    /// A field for a grid of cols x rows cells: one dot per automaton cell.
    pub fn for_cells(cols: i32, rows: i32) -> Self {
        Brain::new(cols * 2, rows * 4)
    }

    pub fn resize_cells(&mut self, cols: i32, rows: i32) {
        if (cols * 2, rows * 4) != (self.w, self.h) {
            *self = Brain::for_cells(cols, rows);
        }
    }

    pub fn step(&mut self) {
        let (w, h) = (self.w, self.h);
        if w < 3 || h < 3 {
            return;
        }
        let mut alive = 0usize;
        for y in 0..h {
            let up = ((y + h - 1) % h) * w;
            let mid = y * w;
            let down = ((y + 1) % h) * w;
            for x in 0..w {
                let l = (x + w - 1) % w;
                let r = (x + 1) % w;
                let i = (mid + x) as usize;
                self.next[i] = match self.cells[i] {
                    ON => DYING,
                    DYING => OFF,
                    _ => {
                        let c = &self.cells;
                        let n = [up + l, up + x, up + r, mid + l, mid + r, down + l, down + x, down + r]
                            .iter()
                            .filter(|&&j| c[j as usize] == ON)
                            .count();
                        if n == 2 { ON } else { OFF }
                    }
                };
                alive += (self.next[i] == ON) as usize;
            }
        }
        std::mem::swap(&mut self.cells, &mut self.next);
        self.gen += 1;
        // keep it alive and moving
        if alive < self.cells.len() / 150 {
            for _ in 0..4 {
                self.seed_patch();
            }
        } else if self.gen % 40 == 0 {
            self.seed_patch();
        }
    }

    /// Paint onto a grid from row `top`, leaving the rest alone.
    pub fn draw(&self, g: &mut Grid, top: i32, bottom: i32) {
        let t = self.gen as f32 * 0.004;
        let (cols, rows) = (self.w / 2, self.h / 4);
        for y in top.max(0)..bottom.min(rows) {
            for x in 0..cols.min(g.cols) {
                // the cell's 2 x 4 automaton cells: the live ones, else the dying
                let mut on = [[false; 2]; 4];
                let mut dying = [[false; 2]; 4];
                let (mut any_on, mut any_dying) = (false, false);
                for (r, (on_row, dying_row)) in on.iter_mut().zip(dying.iter_mut()).enumerate() {
                    for c in 0..2 {
                        let s = self.cells[((y * 4 + r as i32) * self.w + x * 2 + c as i32) as usize];
                        on_row[c] = s == ON;
                        dying_row[c] = s == DYING;
                        any_on |= s == ON;
                        any_dying |= s == DYING;
                    }
                }
                if !any_on && !any_dying {
                    continue;
                }
                // diagonal bands of the palette's accents that slowly scroll
                let band = (x as f32 / cols as f32 * 0.7 + y as f32 / rows as f32 * 0.5 + t).fract();
                let c = SPECTRUM[(band * SPECTRUM.len() as f32) as usize % SPECTRUM.len()];
                // muted: the background must not compete with windows
                let (ch, color) = if any_on { (crate::art::braille(on), scale(c, 0.5)) } else { (crate::art::braille(dying), scale(c, 0.22)) };
                g.put(x, y, ch, color);
            }
        }
    }
}

fn scale(c: Rgb, k: f32) -> Rgb {
    c.map(|v| (v as f32 * k) as u8)
}
