//! Shell integration (OSC 133). The shell marks where each prompt starts
//! (A) and how each command ended (D;code). The output filter turns a
//! prompt mark into invisible zero-width characters on the prompt's first
//! cell: they scroll and go into the scrollback with the text, and carry
//! the command's number. The numbers index `Marks`, which keeps the exit
//! codes.

use std::sync::{Arc, Mutex};

/// Starts a mark: INVISIBLE SEPARATOR, zero width, never drawn.
pub const MARK: char = '\u{2063}';
/// The command's number follows in decimal, digit d as VARIATION SELECTOR-(d+1).
const DIGIT0: u32 = 0xfe00;

/// Each command's exit code, by number; None while it runs or if unknown.
pub type Marks = Arc<Mutex<Vec<Option<i32>>>>;

/// The characters standing for prompt number `n`.
pub fn encode(n: usize) -> String {
    let mut s = String::from(MARK);
    s.extend(n.to_string().bytes().filter_map(|d| char::from_u32(DIGIT0 + (d - b'0') as u32)));
    s
}

/// The prompt number in a cell's zero-width characters, if it has a mark.
pub fn decode(zw: &[char]) -> Option<usize> {
    let at = zw.iter().position(|&c| c == MARK)?;
    let mut n: Option<usize> = None;
    for &c in &zw[at + 1..] {
        let d = (c as u32).wrapping_sub(DIGIT0);
        if d > 9 {
            break;
        }
        n = Some(n.unwrap_or(0).checked_mul(10)?.checked_add(d as usize)?);
    }
    n
}

/// Text without marks, for the clipboard.
pub fn strip(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_mark = false;
    for c in s.chars() {
        if c == MARK {
            in_mark = true;
            continue;
        }
        if in_mark && (c as u32).wrapping_sub(DIGIT0) <= 9 {
            continue;
        }
        in_mark = false;
        out.push(c);
    }
    out
}

/// What an OSC 133 body asks for.
#[derive(Debug, PartialEq)]
pub enum Osc133 {
    /// a prompt starts
    Prompt,
    /// a command ended, with its exit code when given
    Done(Option<i32>),
    /// command start / output start: nothing to keep
    Other,
}

/// Parse what follows "133;".
pub fn parse(body: &[u8]) -> Osc133 {
    let s = String::from_utf8_lossy(body);
    let mut parts = s.split(';');
    match parts.next() {
        Some("A") => Osc133::Prompt,
        Some("D") => Osc133::Done(parts.next().and_then(|c| c.trim().parse().ok())),
        _ => Osc133::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line};
    use alacritty_terminal::term::{Config, Term};

    struct Size;
    impl Dimensions for Size {
        fn total_lines(&self) -> usize {
            5
        }
        fn screen_lines(&self) -> usize {
            5
        }
        fn columns(&self) -> usize {
            20
        }
    }

    #[test]
    fn round_trips() {
        for n in [0, 7, 42, 1234567] {
            let s: Vec<char> = encode(n).chars().collect();
            assert_eq!(decode(&s), Some(n));
        }
        assert_eq!(decode(&['a']), None);
        assert_eq!(strip(&format!("$ {}ls", encode(12))), "$ ls");
        // an emoji's own variation selector stays
        assert_eq!(strip("✔\u{fe0f}"), "✔\u{fe0f}");
    }

    #[test]
    fn parses_osc_133() {
        assert_eq!(parse(b"A"), Osc133::Prompt);
        assert_eq!(parse(b"A;click_events=1"), Osc133::Prompt);
        assert_eq!(parse(b"D;127"), Osc133::Done(Some(127)));
        assert_eq!(parse(b"D"), Osc133::Done(None));
        assert_eq!(parse(b"C"), Osc133::Other);
    }

    #[test]
    fn marks_ride_on_the_cell() {
        // the terminal keeps the mark as zero-width characters of the cell
        let mut t = Term::new(Config::default(), &Size, VoidListener);
        let mut p: alacritty_terminal::vte::ansi::Processor = alacritty_terminal::vte::ansi::Processor::new();
        p.advance(&mut t, format!("${} ls", encode(3)).as_bytes());
        let cell = &t.grid()[Line(0)][Column(0)];
        assert_eq!(cell.c, '$');
        assert_eq!(cell.zerowidth().and_then(decode), Some(3));
        assert_eq!(t.grid()[Line(0)][Column(1)].c, ' ', "no cell taken");
    }
}
