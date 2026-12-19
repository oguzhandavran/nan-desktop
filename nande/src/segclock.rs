//! The big clock: seven segment digits drawn with dots, unlit segments
//! ghosted (after ascii-magic-art's digital-clock, "dots" look).

use crate::grid::{Grid, Rgb};

/// Digit geometry: width, rows per vertical segment, segment thickness.
#[derive(Clone, Copy)]
pub struct Size {
    digit_w: i32,
    vert_h: i32,
    thick: i32,
    colon_w: i32,
}

/// The original: 8 x 11, double-width segments.
#[allow(dead_code)]
pub const LARGE: Size = Size { digit_w: 8, vert_h: 4, thick: 2, colon_w: 6 };
/// 5 x 7, single dots.
pub const SMALL: Size = Size { digit_w: 5, vert_h: 2, thick: 1, colon_w: 3 };

const GAP: i32 = 2;
// segments a b c d e f g as bits
const DIG: [u8; 10] = [0x3f, 0x06, 0x5b, 0x4f, 0x66, 0x6d, 0x7d, 0x07, 0x7f, 0x6f];
const LIT: char = '●';
const GHOST: char = '·';

impl Size {
    pub fn height(self) -> i32 {
        3 + 2 * self.vert_h
    }

    /// Width of `text` (digits and ':').
    pub fn width(self, text: &str) -> i32 {
        let mut w = 0;
        let mut prev_digit = false;
        for c in text.chars() {
            if c.is_ascii_digit() {
                if prev_digit {
                    w += GAP;
                }
                w += self.digit_w;
                prev_digit = true;
            } else if c == ':' {
                w += self.colon_w;
                prev_digit = false;
            }
        }
        w
    }

    fn segment(self, g: &mut Grid, x: i32, y: i32, s: u8, on: bool, lit: Rgb, ghost: Rgb) {
        let (ch, col) = if on { (LIT, lit) } else { (GHOST, ghost) };
        let (t, vh, w) = (self.thick, self.vert_h, self.digit_w);
        let mut h = |yy: i32| {
            for xx in x + t..x + w - t {
                g.put(xx, yy, ch, col);
            }
        };
        match s {
            0 => h(y),
            6 => h(y + vh + 1),
            3 => h(y + 2 * vh + 2),
            _ => {
                let (cx, y0) = match s {
                    1 => (x + w - t, y + 1),
                    2 => (x + w - t, y + vh + 2),
                    4 => (x, y + vh + 2),
                    _ => (x, y + 1),
                };
                for j in 0..vh {
                    for i in 0..t {
                        g.put(cx + i, y0 + j, ch, col);
                    }
                }
            }
        }
    }

    /// Draw `text` ("12:34" or "12:34:56") with its top-left at (x, y).
    /// `colon_on` = false ghosts the colons (blink). Returns the width.
    pub fn draw(self, g: &mut Grid, x: i32, y: i32, text: &str, lit: Rgb, ghost: Rgb, colon_on: bool) -> i32 {
        let mut cx = x;
        let mut prev_digit = false;
        for c in text.chars() {
            if let Some(d) = c.to_digit(10) {
                if prev_digit {
                    cx += GAP;
                }
                let bits = DIG[d as usize];
                // ghosts first so lit segments win where they meet
                for s in 0..7 {
                    if bits >> s & 1 == 0 {
                        self.segment(g, cx, y, s, false, lit, ghost);
                    }
                }
                for s in 0..7 {
                    if bits >> s & 1 == 1 {
                        self.segment(g, cx, y, s, true, lit, ghost);
                    }
                }
                cx += self.digit_w;
                prev_digit = true;
            } else if c == ':' {
                let (ch, col) = if colon_on { (LIT, lit) } else { (GHOST, ghost) };
                let vh = self.vert_h;
                let off = (self.colon_w - self.thick) / 2;
                for yy in [y + 1 + vh / 2, y + vh + 1 + vh / 2] {
                    for i in 0..self.thick {
                        g.put(cx + off + i, yy, ch, col);
                    }
                }
                cx += self.colon_w;
                prev_digit = false;
            }
        }
        cx - x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_matches_the_original_layout() {
        // digits at 3, 13, 27, 37, 51, 61 in a 72 column piece
        assert_eq!(LARGE.width("12:34"), 42);
        assert_eq!(LARGE.width("12:34:56"), 66);
        assert_eq!(LARGE.height(), 11);
    }

    #[test]
    fn small_sizes() {
        assert_eq!(SMALL.width("12:34:56"), 42);
        assert_eq!(SMALL.height(), 7);
    }
}
