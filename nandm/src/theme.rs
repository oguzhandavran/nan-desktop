//! Themes use the 16 ANSI colors only: the Linux VT greetd runs on has no truecolor.

use ratatui::style::Color;

#[derive(Clone, Copy)]
pub struct Theme {
    pub fg: Color,
    pub accent: Color,
    pub dim: Color,
    pub error: Color,
    pub ok: Color,
}

pub const NAMES: &[&str] = &["green", "amber", "cyan", "red", "magenta", "blue", "mono"];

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
            error: if mono { Color::White } else { Color::LightRed },
            ok: if mono { Color::White } else { Color::LightGreen },
        })
    }

    /// Everything turns red while an alarm is up.
    pub fn alarm() -> Self {
        Self {
            fg: Color::Red,
            accent: Color::LightRed,
            dim: Color::Red,
            error: Color::LightRed,
            ok: Color::LightRed,
        }
    }
}
