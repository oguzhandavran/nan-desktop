//! ~/.config/nanterm/config.toml: font, colours, scrollback, the shell,
//! which keys nanterm keeps for itself, and reopening the last tabs.
//! Everything is optional; NANTERM_* variables still win, then this file,
//! then NaNDE's settings (NANDE_FONT, NANDE_PALETTE).
//!
//! ```toml
//! font = "~/.local/share/fonts/VT323-Regular.ttf"
//! font_size = 20
//! font_fallback = ["/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"]  # tried before fontconfig
//! ligatures = true         # "->" and "!=" as one shape when the font has them
//! history = 10000          # lines of scrollback
//! shell = "/usr/bin/fish"
//! restore_tabs = false     # reopen the last window's tabs and folders
//! clipboard_read = false   # let programs read the clipboard (OSC 52)
//! renderer = "gpu"         # "software": no EGL/OpenGL ES (NANTERM_RENDERER wins)
//!
//! [colors]                 # "#rrggbb"
//! foreground = "#e8f0ea"
//! background = "#000000"
//! cursor = "#33dd66"
//! selection = "#1d3a27"
//! palette = ["#2f553b", "#ff6b6b", ...]   # the 16 ANSI colours
//!
//! [keys]                   # false hands the keys to the program inside
//! tabs = true              # ctrl+tab, ctrl+page up/down, ctrl+shift+t
//! panes = true             # ctrl+shift+arrows, ctrl+shift+e/o/w
//! font_size = true         # ctrl+plus/minus/0
//! ```

use serde::Deserialize;

#[derive(Deserialize, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub font: Option<String>,
    pub font_size: Option<f32>,
    pub font_fallback: Vec<String>,
    pub ligatures: Option<bool>,
    pub history: Option<usize>,
    pub shell: Option<String>,
    pub restore_tabs: bool,
    pub clipboard_read: bool,
    pub renderer: Option<String>,
    pub colors: Colors,
    pub keys: Keys,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Colors {
    pub foreground: Option<String>,
    pub background: Option<String>,
    pub cursor: Option<String>,
    pub selection: Option<String>,
    pub palette: Vec<String>,
}

#[derive(Deserialize, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Keys {
    pub tabs: bool,
    pub panes: bool,
    pub font_size: bool,
}

impl Default for Keys {
    fn default() -> Self {
        Keys { tabs: true, panes: true, font_size: true }
    }
}

pub fn path() -> std::path::PathBuf {
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default());
    std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".config")).join("nanterm/config.toml")
}

/// "~/x" → "$HOME/x"
pub fn expand(p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", std::env::var("HOME").unwrap_or_default()),
        None => p.to_string(),
    }
}

/// "#rrggbb" → 0xrrggbb
pub fn color(s: &str) -> Option<u32> {
    let hex = s.trim().strip_prefix('#')?;
    (hex.len() == 6).then(|| u32::from_str_radix(hex, 16).ok()).flatten()
}

pub fn parse(text: &str) -> Result<Config, String> {
    let c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
    for s in [&c.colors.foreground, &c.colors.background, &c.colors.cursor, &c.colors.selection].into_iter().flatten().chain(&c.colors.palette) {
        if color(s).is_none() {
            return Err(format!("colors: '{s}' is not #rrggbb"));
        }
    }
    if !c.colors.palette.is_empty() && c.colors.palette.len() != 16 {
        return Err(format!("colors.palette: 16 colours, not {}", c.colors.palette.len()));
    }
    Ok(c)
}

static CONFIG: std::sync::OnceLock<Config> = std::sync::OnceLock::new();

/// The file, read once; a broken one is reported and ignored.
pub fn get() -> &'static Config {
    CONFIG.get_or_init(|| match std::fs::read_to_string(path()) {
        Ok(text) => parse(&text).unwrap_or_else(|e| {
            eprintln!("nanterm: {}: {e}", path().display());
            Config::default()
        }),
        Err(_) => Config::default(),
    })
}

// ── the last window's tabs ──

fn session_path() -> std::path::PathBuf {
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default());
    std::env::var_os("XDG_STATE_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".local/state")).join("nanterm/tabs")
}

/// One folder per line, the active tab first.
pub fn save_tabs(dirs: &[std::path::PathBuf]) {
    let p = session_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let text: String = dirs.iter().map(|d| format!("{}\n", d.display())).collect();
    let _ = std::fs::write(p, text);
}

/// The saved folders that still exist (taken: the file goes).
pub fn take_tabs() -> Vec<std::path::PathBuf> {
    let p = session_path();
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    let _ = std::fs::remove_file(&p);
    text.lines().map(std::path::PathBuf::from).filter(|d| d.is_dir()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_checks() {
        let c = parse("font_size = 18\nhistory = 500\n[colors]\nbackground = \"#101010\"\n[keys]\ntabs = false\n").unwrap();
        assert_eq!(c.font_size, Some(18.0));
        assert_eq!(c.history, Some(500));
        assert_eq!(c.colors.background.as_deref().and_then(color), Some(0x101010));
        assert!(!c.keys.tabs && c.keys.panes);
        assert!(parse("[colors]\ncursor = \"green\"\n").is_err());
        assert!(parse("[colors]\npalette = [\"#000000\"]\n").is_err());
        assert!(parse("fontsize = 3\n").is_err());
        assert!(parse("").unwrap().keys.font_size);
        let c = parse("ligatures = false\nfont_fallback = [\"~/a.ttf\"]\n").unwrap();
        assert_eq!((c.ligatures, c.font_fallback.len()), (Some(false), 1));
        assert_eq!(parse("renderer = \"software\"\n").unwrap().renderer.as_deref(), Some("software"));
    }
}
