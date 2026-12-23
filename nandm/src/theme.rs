//! Themes use the 16 ANSI colors only: the Linux VT greetd runs on has no truecolor.

use ratatui::style::Color;

#[derive(Clone, Copy)]
pub struct Theme {
    pub fg: Color,
    pub accent: Color,
    pub dim: Color,
    /// Frames and rules.
    pub line: Color,
    pub error: Color,
    pub ok: Color,
}

pub const NAMES: &[&str] = &["nan", "green", "amber", "cyan", "red", "magenta", "blue", "mono"];

/// NaNDE's palette, loaded into the Linux console's 16 colors for the "nan"
/// theme (OSC P). Index -> RRGGBB.
const NAN_VT: [(u8, &str); 9] = [
    (0x0, "000000"), // black: background
    (0x1, "ff6b6b"), // red: errors
    (0x2, "6f9a7d"), // green: secondary text
    (0x3, "ffa657"), // yellow: warnings
    (0x7, "6f9a7d"), // gray
    (0x8, "1d3a27"), // dark gray: frames
    (0x9, "ff6b6b"), // light red
    (0xa, "33dd66"), // light green: accent
    (0xf, "e8f0ea"), // white: text
];

/// On the Linux console, swap in NaNDE's colors. Returns true if it did.
pub fn load_vt_palette() -> bool {
    if std::env::var("TERM").as_deref() != Ok("linux") {
        return false;
    }
    let mut s = String::new();
    for (i, rgb) in NAN_VT {
        s.push_str(&format!("\x1b]P{i:x}{rgb}"));
    }
    use std::io::Write;
    let mut out = std::io::stdout();
    out.write_all(s.as_bytes()).and_then(|_| out.flush()).is_ok()
}

/// Back to the console's default colors (before a session starts on this VT).
pub fn reset_vt_palette() {
    use std::io::Write;
    let mut out = std::io::stdout();
    let _ = out.write_all(b"\x1b]R").and_then(|_| out.flush());
}

pub fn color(name: &str) -> Option<Color> {
    Some(match name.to_ascii_lowercase().replace(['-', '_', ' '], "").as_str() {
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" | "amber" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" | "purple" => Color::Magenta,
        "cyan" => Color::Cyan,
        "gray" | "grey" => Color::Gray,
        "darkgray" | "darkgrey" => Color::DarkGray,
        "lightred" => Color::LightRed,
        "lightgreen" => Color::LightGreen,
        "lightyellow" => Color::LightYellow,
        "lightblue" => Color::LightBlue,
        "lightmagenta" | "pink" => Color::LightMagenta,
        "lightcyan" => Color::LightCyan,
        "white" => Color::White,
        _ => return None,
    })
}

impl Theme {
    pub fn by_name(name: &str) -> Option<Self> {
        if name == "nan" {
            // white text, green accent, dark green frames: same roles as NaNDE
            return Some(Self {
                fg: Color::White,
                accent: Color::LightGreen,
                dim: Color::Green,
                line: Color::DarkGray,
                error: Color::LightRed,
                ok: Color::LightGreen,
            });
        }
        let (fg, accent) = match name {
            "green" => (Color::Green, Color::LightGreen),
            "amber" => (Color::Yellow, Color::LightYellow),
            "cyan" => (Color::Cyan, Color::LightCyan),
            "red" => (Color::Red, Color::LightRed),
            "magenta" => (Color::Magenta, Color::LightMagenta),
            "blue" => (Color::Blue, Color::LightBlue),
            "mono" => (Color::Gray, Color::White),
            _ => return None,
        };
        let mono = name == "mono";
        Some(Self {
            fg,
            accent,
            dim: Color::DarkGray,
            line: fg,
            error: if mono { Color::White } else { Color::LightRed },
            ok: if mono { Color::White } else { Color::LightGreen },
        })
    }

    /// High contrast: white and bright yellow on black, colors the NaN VT
    /// palette leaves alone (it remaps gray and green).
    pub fn high_contrast() -> Self {
        Self {
            fg: Color::White,
            accent: Color::LightYellow,
            dim: Color::White,
            line: Color::White,
            error: Color::LightRed,
            ok: Color::LightCyan,
        }
    }

    /// Everything turns red while an alarm is up.
    pub fn alarm() -> Self {
        Self {
            fg: Color::Red,
            accent: Color::LightRed,
            dim: Color::Red,
            line: Color::Red,
            error: Color::LightRed,
            ok: Color::LightRed,
        }
    }
}
