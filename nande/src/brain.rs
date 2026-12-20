//! Brian's Brain, the desktop background: a three-state cellular automaton.
//! off -> on with exactly two "on" neighbours; on -> dying; dying -> off.
//! Drawn in ASCII with the palette's accents, muted, in slowly drifting bands.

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
        let cx = (self.rand() % (self.w as u64 - 6)) as i32;
        let cy = (self.rand() % (self.h as u64 - 6)) as i32;
        for dy in 0..5 {
            for dx in 0..5 {
                if self.rand().is_multiple_of(3) {
                    self.cells[((cy + dy) * self.w + cx + dx) as usize] = ON;
                }
            }
        }
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        if (w, h) != (self.w, self.h) {
            *self = Brain::new(w, h);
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
        } else if self.gen.is_multiple_of(40) {
            self.seed_patch();
        }
    }

    /// Paint onto a grid from row `top`, leaving the rest alone.
    pub fn draw(&self, g: &mut Grid, top: i32, bottom: i32) {
        let t = self.gen as f32 * 0.004;
        for y in top.max(0)..bottom.min(self.h) {
            for x in 0..self.w.min(g.cols) {
                let s = self.cells[(y * self.w + x) as usize];
                if s == OFF {
                    continue;
                }
                // diagonal bands of the palette's accents that slowly scroll
                let band = (x as f32 / self.w as f32 * 0.7 + y as f32 / self.h as f32 * 0.5 + t).fract();
                let c = SPECTRUM[(band * SPECTRUM.len() as f32) as usize % SPECTRUM.len()];
                // muted: the background must not compete with windows
                let (ch, color) = if s == ON { ('o', scale(c, 0.55)) } else { ('.', scale(c, 0.28)) };
                g.put(x, y, ch, color);
            }
        }
    }
}

fn scale(c: Rgb, k: f32) -> Rgb {
    c.map(|v| (v as f32 * k) as u8)
}
