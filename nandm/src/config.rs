//! /etc/nandm/config.toml. Every key is optional; see config.example.toml.

use serde::Deserialize;

pub const DEFAULT_PATH: &str = "/etc/nandm/config.toml";

#[derive(Deserialize, Debug, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// green | amber | cyan | red | magenta | blue | mono
    pub theme: String,
    /// Override theme colors with ANSI names (lightgreen, yellow, ...).
    pub fg: Option<String>,
    pub accent: Option<String>,

    /// What sits above the login box:
    ///   "clock" (big HH:MM), "none", "nan", "text:ANYTHING",
    ///   or an absolute path to a text file with your own ASCII art.
    pub art: String,
    /// Line under the art. {hostname} {user} {date} {time} are replaced.
    pub greeting: String,

    pub rain: bool,
    pub rain_density: usize,
    pub rain_glyphs: String,

    pub box_title: String,
    /// double | single | rounded | thick
    pub border: String,

    /// Keyboard layouts offered for the session ("tr", "tr(f)", "us").
    /// Empty: the system layout and "us".
    pub layouts: Vec<String>,
    /// Languages offered for the session ("tr_TR.UTF-8"). Empty: the
    /// locales generated in /etc/locale.gen.
    pub languages: Vec<String>,

    pub security: Security,
    pub accessibility: Accessibility,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Accessibility {
    /// Start in high contrast (F5 toggles; the last choice is remembered).
    pub high_contrast: bool,
    /// Start with large text (F6 toggles): a big console font.
    pub large_text: bool,
    /// The console font for large text. Empty: the first of ter-v32b,
    /// ter-132b, ter-v28b, ter-128b, latarcyrheb-sun32, solar24x32 found.
    pub large_font: String,
    /// "auto": a still screen (no rain, no glitches) when speakup is
    /// loaded; "on" / "off" force it.
    pub screen_reader: String,
}

impl Default for Accessibility {
    fn default() -> Self {
        Self {
            high_contrast: false,
            large_text: false,
            large_font: String::new(),
            screen_reader: "auto".into(),
        }
    }
}

#[derive(Deserialize, Debug, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Security {
    /// Failed passwords before the lockdown (pattern) screen. 0 disables it.
    pub lock_after: u32,
    /// First lockout after a wrong pattern; doubles each time.
    pub lockout_secs: u64,
    pub lockout_max_secs: u64,
    /// Red flashes, shaking, glitches and beeps on failures.
    pub effects: bool,
    pub beep: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "nan".into(),
            fg: None,
            accent: None,
            art: "clock".into(),
            greeting: "{hostname}  -  {date}".into(),
            rain: true,
            rain_density: 45,
            rain_glyphs: "01Na:./|\\+".into(),
            box_title: "login".into(),
            border: "double".into(),
            layouts: Vec::new(),
            languages: Vec::new(),
            security: Security::default(),
            accessibility: Accessibility::default(),
        }
    }
}

impl Default for Security {
    fn default() -> Self {
        Self {
            lock_after: 3,
            lockout_secs: 30,
            lockout_max_secs: 900,
            effects: true,
            beep: true,
        }
    }
}

impl Config {
    /// Missing file: defaults. Broken file: defaults plus the error to show.
    pub fn load(path: &str) -> (Self, Option<String>) {
        match std::fs::read_to_string(path) {
            Err(_) => (Self::default(), None),
            Ok(text) => match toml::from_str(&text) {
                Ok(c) => (c, None),
                Err(e) => {
                    let first = e.to_string().lines().next().unwrap_or("").to_string();
                    (Self::default(), Some(format!("{path}: {first}")))
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_parses() {
        let c: Config = toml::from_str(include_str!("../config.example.toml")).expect("config.example.toml");
        assert_eq!(c.accessibility.screen_reader, "auto");
        assert!(c.layouts.is_empty());
    }
}
