//! Big numbers in plain ASCII, in the style of figlet's "standard" font:
//! the only way NaNDE draws large text (no block glyphs).

use crate::grid::{Grid, Rgb};

#[allow(dead_code)]
pub const HEIGHT: i32 = 5;

fn glyph(c: char) -> Option<[&'static str; 5]> {
    Some(match c {
        '0' => ["  ___  ", " / _ \\ ", "| | | |", "| |_| |", " \\___/ "],
        '1' => [" _ ", "/ |", "| |", "| |", "|_|"],
        '2' => [" ____  ", "|___ \\ ", "  __) |", " / __/ ", "|_____|"],
        '3' => [" _____ ", "|___ / ", "  |_ \\ ", " ___) |", "|____/ "],
        '4' => [" _  _   ", "| || |  ", "| || |_ ", "|__   _|", "   |_|  "],
        '5' => [" ____  ", "| ___| ", "|___ \\ ", " ___) |", "|____/ "],
        '6' => ["  __   ", " / /_  ", "| '_ \\ ", "| (_) |", " \\___/ "],
        '7' => [" _____ ", "|___  |", "   / / ", "  / /  ", " /_/   "],
        '8' => ["  ___  ", " ( _ ) ", " / _ \\ ", "| (_) |", " \\___/ "],
        '9' => ["  ___  ", " / _ \\ ", "| (_) |", " \\__, |", "   /_/ "],
        ':' => ["   ", " _ ", "(_)", " _ ", "(_)"],
        '-' => ["       ", "       ", " _____ ", "|_____|", "       "],
        '.' => ["   ", "   ", "   ", " _ ", "(_)"],
        ' ' => ["  ", "  ", "  ", "  ", "  "],
        _ => return None,
    })
}

#[allow(dead_code)]
/// Width in cells of `text` drawn big.
pub fn width(text: &str) -> i32 {
    text.chars().filter_map(glyph).map(|g| g[0].chars().count() as i32).sum()
}

/// Draw `text` with its top-left at (x, y). Spaces in glyphs stay transparent.
/// `colon_on` = false draws ':' faint (for a blinking clock).
pub fn draw(g: &mut Grid, x: i32, y: i32, text: &str, color: Rgb, faint: Rgb, colon_on: bool) -> i32 {
    let mut cx = x;
    for c in text.chars() {
        let Some(rows) = glyph(c) else { continue };
        let col = if c == ':' && !colon_on { faint } else { color };
        for (r, line) in rows.iter().enumerate() {
            for (i, ch) in line.chars().enumerate() {
                if ch != ' ' {
                    g.put(cx + i as i32, y + r as i32, ch, col);
                }
            }
        }
        cx += rows[0].chars().count() as i32;
    }
    cx - x
}
