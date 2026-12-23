//! ~/.config/nande/config.toml: keys, rules, keyboard, touchpad, idle, battery, autostart.
//!
//! The file is optional; a commented default is written on first start. It is
//! watched while NaNDE runs and re-applied when it changes. NANDE_* environment
//! variables still override it (handy for nested test runs).

use std::path::PathBuf;

use serde::Deserialize;
use smithay::input::keyboard::{xkb, Keysym, ModifiersState};

use crate::input::Action;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ModKey {
    Super,
    Alt,
}

impl ModKey {
    pub fn label(self) -> &'static str {
        match self {
            ModKey::Super => "super",
            ModKey::Alt => "alt",
        }
    }
}

// ── the file as written ──

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct File {
    pub general: General,
    pub keyboard: Keyboard,
    pub touchpad: Touchpad,
    pub idle: Idle,
    pub battery: Battery,
    pub autostart: Vec<String>,
    pub bind: Vec<BindFile>,
    pub rule: Vec<Rule>,
    pub output: Vec<OutputConf>,
    pub night_light: NightLight,
    pub accessibility: crate::access::Accessibility,
}

/// `[night_light]`: warmer colours in the evening.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct NightLight {
    /// Kelvin; 6500 is neutral, lower is warmer.
    pub temperature: u32,
    /// "20:00": turn on by itself at this time (both from and to are needed).
    pub from: Option<String>,
    /// "07:00": and off again here.
    pub to: Option<String>,
}

impl Default for NightLight {
    fn default() -> Self {
        Self { temperature: 4000, from: None, to: None }
    }
}

/// One `[[output]]`: how a monitor is driven.
#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct OutputConf {
    /// Connector name ("eDP-1", "HDMI-A-1"); '*' is a wildcard.
    pub name: String,
    /// "1920x1080@60", "1920x1080" or "preferred".
    pub mode: Option<String>,
    /// Top-left corner in the layout, pixels. Default: right of the others.
    pub position: Option<[i32; 2]>,
    /// normal, 90, 180, 270, flipped, flipped-90, flipped-180, flipped-270.
    pub transform: Option<String>,
    /// false turns the monitor off.
    pub enabled: Option<bool>,
    /// Fractional scale for high-DPI screens: 1, 1.25, 1.5, 2...
    pub scale: Option<f64>,
}

impl OutputConf {
    /// (width, height, refresh Hz) from `mode`; None for preferred.
    pub fn mode(&self) -> Option<(u16, u16, Option<f32>)> {
        let m = self.mode.as_deref()?.trim();
        if m == "preferred" || m.is_empty() {
            return None;
        }
        let (size, hz) = match m.split_once('@') {
            Some((s, r)) => (s, Some(r.trim_end_matches("Hz").parse::<f32>().ok()?)),
            None => (m, None),
        };
        let (w, h) = size.split_once('x')?;
        Some((w.trim().parse().ok()?, h.trim().parse().ok()?, hz))
    }

    pub fn transform(&self) -> Option<smithay::utils::Transform> {
        use smithay::utils::Transform as T;
        Some(match self.transform.as_deref()? {
            "normal" | "0" => T::Normal,
            "90" => T::_90,
            "180" => T::_180,
            "270" => T::_270,
            "flipped" => T::Flipped,
            "flipped-90" => T::Flipped90,
            "flipped-180" => T::Flipped180,
            "flipped-270" => T::Flipped270,
            _ => return None,
        })
    }
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    /// "super" or "alt"
    #[serde(rename = "mod")]
    pub modkey: Option<String>,
    pub terminal: Option<String>,
    pub font: Option<String>,
    pub font_size: Option<f32>,
    /// "dots", "brain" or a picture path
    pub background: Option<String>,
    pub city: Option<String>,
    pub screenshot_dir: Option<String>,
    /// Cells between tiled windows (0..4).
    pub gap: Option<i32>,
    /// Window frames: "single" or "double".
    pub border: Option<String>,
    /// Layout new workspaces start with: tile, bstack, grid, columns.
    pub layout: Option<String>,
    /// Windows in the master area of a new workspace.
    pub master: Option<usize>,
    /// Master share of the screen, 0.2..0.8.
    pub ratio: Option<f32>,
    /// Names shown next to workspace numbers in the bar, in order.
    pub workspace_names: Vec<String>,
    /// Do not disturb by the clock: from "22:00" to "07:00" (both needed).
    pub dnd_from: Option<String>,
    pub dnd_to: Option<String>,
    /// Apps whose notifications are dropped (not even kept in the history),
    /// and apps whose notifications only go to the history (no toast).
    /// Matched against the app name, case ignored.
    pub notify_block: Vec<String>,
    pub notify_quiet: Vec<String>,
    /// Sound in screen recordings: "desktop" (default), "mic" or "off".
    pub record_audio: Option<String>,
    /// GTK and Qt apps in NaNDE's colours (adds an import to gtk.css).
    pub theme_apps: bool,
    /// Short character wipes on workspace switches (default on).
    pub animations: Option<bool>,
    /// Mount USB sticks and SD cards when they are plugged in (default on).
    pub automount: Option<bool>,
    /// A built-in theme (nan light amber ice mono) or a theme file.
    pub theme: Option<String>,
    /// XDG autostart entries to start: "off" (default), "user" or "all".
    pub xdg_autostart: Option<String>,
    /// Interface language: "tr", "en", "de", "es", "fr" (or any code with a user file); unset follows LANG.
    pub language: Option<String>,
    /// Variable refresh rate: "off" (default), "on", or "games" (fullscreen windows).
    pub vrr: Option<String>,
    /// X11 apps: "satellite" (default, xwayland-satellite) or "off".
    pub xwayland: Option<String>,
    /// The desktop folder: "tree" at the left edge (default), "graph" over the empty desktop, or "off".
    pub desk: Option<String>,
    /// Keep windows off it (else they cover it).
    pub desk_pin: bool,
    /// The clock panel on an empty desktop: open (default) or folded to one
    /// line; a click on it switches.
    pub desk_clock: Option<bool>,
    /// The month and the system's state in the empty workspace's corner.
    pub desk_widgets: Option<bool>,
    /// The day's passage from a book of daily readings, under the clock and
    /// in the calendar (default on when the book is there).
    pub daily: Option<bool>,
    /// The passage card on the desktop: open (default) or folded to its
    /// heading; a click on the heading switches.
    pub daily_card: Option<bool>,
    /// That book: an epub with "January 1st" ... headings (default
    /// ~/.local/share/nande/daily.epub).
    pub daily_book: Option<String>,
    /// The side drawers (mod+shift+a, mod+shift+d, or the bar's ends):
    /// open windows, files and notes at the left; calendar, the day's
    /// passage, reminders, kanban and notifications at the right.
    pub drawer_left: Option<bool>,
    pub drawer_right: Option<bool>,
    /// The left drawer's folder (default: home).
    pub drawer_root: Option<String>,
    /// The drawers' width in cells (default 32); dragging a drawer's edge sets it.
    pub drawer_width: Option<i32>,
    /// The file manager's find may look inside files ("text): off unless true.
    pub content_search: Option<bool>,
    /// The editor talks to language servers (rust-analyzer, pyright) when installed; false turns it off.
    pub lsp: Option<bool>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Keyboard {
    pub layout: Option<String>,
    pub variant: Option<String>,
    pub options: Option<String>,
    pub repeat_rate: i32,
    pub repeat_delay: i32,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self { layout: None, variant: None, options: None, repeat_rate: 30, repeat_delay: 300 }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Touchpad {
    pub tap: bool,
    pub natural_scroll: bool,
    pub disable_while_typing: bool,
    /// -1.0 (slow) .. 1.0 (fast)
    pub speed: f64,
    /// mice and other pointers
    pub mouse_speed: f64,
}

impl Default for Touchpad {
    fn default() -> Self {
        Self { tap: true, natural_scroll: true, disable_while_typing: true, speed: 0.0, mouse_speed: 0.0 }
    }
}

/// Seconds; 0 turns a step off.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Idle {
    pub screen_off: u64,
    pub lock: u64,
    pub suspend: u64,
    /// Also suspend when on mains power.
    pub suspend_on_ac: bool,
}

impl Default for Idle {
    fn default() -> Self {
        Self { screen_off: 300, lock: 330, suspend: 900, suspend_on_ac: false }
    }
}

/// Percent.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Battery {
    pub warn: u8,
    pub critical: u8,
}

impl Default for Battery {
    fn default() -> Self {
        Self { warn: 15, critical: 5 }
    }
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct BindFile {
    /// e.g. "mod+shift+b", "Print", "ctrl+alt+t"
    pub keys: String,
    /// shell command
    pub exec: Option<String>,
    /// built-in action name, or "none" to unbind a default key
    pub action: Option<String>,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Rule {
    /// matched case-insensitively; '*' is a wildcard
    pub app_id: Option<String>,
    pub title: Option<String>,
    /// 1..9
    pub workspace: Option<usize>,
    pub float: Option<bool>,
    pub fullscreen: Option<bool>,
    /// floats and shows on every workspace (picture-in-picture players)
    pub sticky: Option<bool>,
    /// a floating frame of this many cells, "100x30", in the middle
    pub size: Option<String>,
}

/// "100x30" as (columns, rows); both at least 12x4.
pub fn parse_size(s: &str) -> Option<(i32, i32)> {
    let (w, h) = s.trim().split_once(['x', 'X', '×'])?;
    let (w, h) = (w.trim().parse::<i32>().ok()?, h.trim().parse::<i32>().ok()?);
    (w >= 12 && h >= 4 && w <= 1000 && h <= 1000).then_some((w, h))
}

impl Rule {
    pub fn matches(&self, app_id: &str, title: &str) -> bool {
        if self.app_id.is_none() && self.title.is_none() {
            return false;
        }
        self.app_id.as_deref().is_none_or(|p| glob(p, app_id)) && self.title.as_deref().is_none_or(|p| glob(p, title))
    }
}

/// Case-insensitive match with '*' wildcards.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && p[pi] != '*' && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            pi += 1;
            mark = ti;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

// ── resolved configuration ──

#[derive(Clone, Debug)]
pub struct Bind {
    pub logo: bool,
    pub alt: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub sym: Keysym,
    pub action: Option<Action>,
}

impl Bind {
    pub fn hits(&self, mods: &ModifiersState, sym: Keysym) -> bool {
        self.sym == sym && self.logo == mods.logo && self.alt == mods.alt && self.ctrl == mods.ctrl && self.shift == mods.shift
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub modkey: ModKey,
    pub terminal: Vec<String>,
    pub xkb_layout: String,
    pub xkb_variant: String,
    pub xkb_options: Option<String>,
    pub brain: bool,
    pub keyboard: Keyboard,
    pub touchpad: Touchpad,
    pub night_light: NightLight,
    pub accessibility: crate::access::Accessibility,
    pub idle: Idle,
    pub battery: Battery,
    pub autostart: Vec<String>,
    pub binds: Vec<Bind>,
    pub rules: Vec<Rule>,
    pub outputs: Vec<OutputConf>,
    pub general: General,
}

impl Config {
    /// The `[[output]]` for a connector, the first match wins.
    pub fn output(&self, name: &str) -> Option<&OutputConf> {
        self.outputs.iter().find(|o| glob(&o.name, name))
    }

    pub fn gap(&self) -> i32 {
        self.general.gap.unwrap_or(1).clamp(0, 4)
    }

    pub fn border(&self) -> crate::grid::Line {
        match self.general.border.as_deref() {
            Some("double") => crate::grid::Line::Double,
            _ => crate::grid::Line::Single,
        }
    }

    pub fn layout(&self) -> crate::layout::Layout {
        self.general.layout.as_deref().and_then(crate::layout::Layout::parse).unwrap_or_default()
    }
}

pub fn path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
    base.join("nande").join("config.toml")
}

pub const DEFAULT: &str = include_str!("../data/config.toml");

/// Read and parse the file. Missing file = defaults (and the default is written out).
pub fn read_file() -> Result<File, String> {
    let p = path();
    match std::fs::read_to_string(&p) {
        Ok(s) => {
            let (table, notes) = migrate(&s).map_err(|e| format!("{}: {}", p.display(), e.trim()))?;
            *MIGRATION_NOTES.lock().unwrap() = notes;
            File::deserialize(toml::Value::Table(table)).map_err(|e| format!("{}: {}", p.display(), e.to_string().trim()))
        }
        Err(_) => {
            if let Some(dir) = p.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&p, DEFAULT);
            Ok(File::default())
        }
    }
}

/// Settings that were renamed: (old, new). An old name still works, with a
/// note saying what to write instead.
pub const RENAMED: &[(&str, &str)] = &[
    ("general.gaps", "general.gap"),
    ("general.modifier", "general.mod"),
    ("general.wallpaper", "general.background"),
    ("general.font_px", "general.font_size"),
    ("general.lang", "general.language"),
    ("touchpad.natural_scrolling", "touchpad.natural_scroll"),
    ("touchpad.tap_to_click", "touchpad.tap"),
    ("idle.lock_after", "idle.lock"),
    ("idle.suspend_after", "idle.suspend"),
];

/// Notes from the last read: old setting names that were moved.
pub static MIGRATION_NOTES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn take_migration_notes() -> Vec<String> {
    std::mem::take(&mut *MIGRATION_NOTES.lock().unwrap())
}

/// Parse the file and move renamed settings to their new names.
pub fn migrate(text: &str) -> Result<(toml::Table, Vec<String>), String> {
    let mut table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
    let mut notes = Vec::new();
    for (old, new) in RENAMED {
        let (ot, ok) = old.split_once('.').unwrap_or(("", old));
        let (nt, nk) = new.split_once('.').unwrap_or(("", new));
        let Some(value) = table.get_mut(ot).and_then(|t| t.as_table_mut()).and_then(|t| t.remove(ok)) else { continue };
        let target = table.entry(nt).or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let Some(target) = target.as_table_mut() else { continue };
        if target.contains_key(nk) {
            notes.push(format!("'{old}' is ignored: '{new}' is set too; remove the old line"));
        } else {
            target.insert(nk.to_string(), value);
            notes.push(format!("'{old}' is now '{new}'; it still works, rename it when you can"));
        }
    }
    Ok((table, notes))
}

pub fn mtime() -> Option<std::time::SystemTime> {
    std::fs::metadata(path()).and_then(|m| m.modified()).ok()
}

impl Config {
    /// File + environment. `nested` picks alt as the default mod key.
    pub fn build(file: &File, nested: bool) -> Result<Config, String> {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let modkey = match env("NANDE_MOD").or(file.general.modkey.clone()).as_deref() {
            Some("super") | Some("logo") | Some("win") => ModKey::Super,
            Some("alt") => ModKey::Alt,
            Some(other) => return Err(format!("general.mod: '{other}' (use super or alt)")),
            None if nested => ModKey::Alt,
            None => ModKey::Super,
        };
        let terminal = env("NANDE_TERMINAL")
            .or(file.general.terminal.clone())
            .map(|t| t.split_whitespace().map(String::from).collect())
            .unwrap_or_else(default_terminal);
        let (sys_layout, sys_variant, sys_options) = system_keyboard();
        let kb = &file.keyboard;
        let xkb_layout = env("NANDE_XKB_LAYOUT").or(kb.layout.clone()).unwrap_or(sys_layout);
        // a layout picked at login (NaNDM sets NANDE_XKB_LAYOUT) comes with its
        // own variant, or none: the system's variant belongs to the system layout
        let login_layout = env("NANDE_XKB_LAYOUT").is_some();
        let xkb_variant = match env("NANDE_XKB_VARIANT") {
            Some(v) => v,
            None if login_layout => String::new(),
            None => kb.variant.clone().unwrap_or(sys_variant),
        };
        let xkb_options = env("NANDE_XKB_OPTIONS").or(kb.options.clone()).or(sys_options).filter(|s| !s.is_empty());
        if !(1000..=10000).contains(&file.night_light.temperature) {
            return Err(format!("night_light.temperature {} (1000..10000 kelvin)", file.night_light.temperature));
        }
        for t in [&file.night_light.from, &file.night_light.to].into_iter().flatten() {
            let ok = t.split_once(':').is_some_and(|(h, m)| h.parse::<u32>().is_ok_and(|h| h < 24) && m.parse::<u32>().is_ok_and(|m| m < 60));
            if !ok {
                return Err(format!("night_light: '{t}' is not a time (use 20:00)"));
            }
        }
        file.accessibility.check()?;
        for o in &file.output {
            if o.name.is_empty() {
                return Err("[[output]] needs a name (eDP-1, HDMI-A-1, ...)".into());
            }
            if o.mode.as_deref().is_some_and(|m| m != "preferred") && o.mode().is_none() {
                return Err(format!("output {}: mode '{}' (use 1920x1080@60, 1920x1080 or preferred)", o.name, o.mode.clone().unwrap_or_default()));
            }
            if o.transform.is_some() && o.transform().is_none() {
                return Err(format!("output {}: transform '{}' (normal, 90, 180, 270, flipped, flipped-90, ...)", o.name, o.transform.clone().unwrap_or_default()));
            }
        }
        if let Some(l) = file.general.layout.as_deref() {
            if crate::layout::Layout::parse(l).is_none() {
                return Err(format!("general.layout: '{l}' (use tile, bstack, grid or columns)"));
            }
        }
        if let Some(b) = file.general.border.as_deref() {
            if b != "single" && b != "double" {
                return Err(format!("general.border: '{b}' (use single or double)"));
            }
        }
        let a = &file.accessibility;
        for (name, ms) in [("slow_keys", a.slow_keys), ("bounce_keys", a.bounce_keys)] {
            if ms > 5000 {
                return Err(format!("accessibility.{name}: {ms} (0..5000 milliseconds, 0 is off)"));
            }
        }
        let background = env("NANDE_BG").or(file.general.background.clone());

        let mut binds = Vec::new();
        for b in &file.bind {
            binds.push(parse_bind(b, modkey)?);
        }
        for (i, r) in file.rule.iter().enumerate() {
            if r.workspace.is_some_and(|w| !(1..=crate::layout::WORKSPACES).contains(&w)) {
                return Err(format!("rule {}: workspace must be 1..{}", i + 1, crate::layout::WORKSPACES));
            }
        }
        Ok(Config {
            modkey,
            terminal,
            xkb_layout,
            xkb_variant,
            xkb_options,
            brain: background.as_deref() == Some("brain"),
            keyboard: kb.clone(),
            touchpad: file.touchpad.clone(),
            idle: file.idle.clone(),
            night_light: file.night_light.clone(),
            accessibility: file.accessibility.clone(),
            battery: file.battery.clone(),
            autostart: file.autostart.clone(),
            binds,
            rules: file.rule.clone(),
            outputs: file.output.clone(),
            general: General { background, ..file.general.clone() },
        })
    }

    /// Settings the rest of the program reads from the environment.
    pub fn export_env(&self) {
        let set = |k: &str, v: &Option<String>| {
            if let (Some(v), None) = (v, std::env::var_os(k)) {
                std::env::set_var(k, v);
            }
        };
        set("NANDE_FONT", &self.general.font.as_ref().map(|f| expand(f)));
        set("NANDE_CITY", &self.general.city);
        set("NANDE_BG", &self.general.background.as_ref().map(|f| expand(f)));
    }

    pub fn font_px(&self) -> f32 {
        std::env::var("NANDE_FONT_SIZE")
            .ok()
            .and_then(|s| s.parse().ok())
            .or(self.general.font_size)
            .unwrap_or_else(crate::grid::default_px)
    }

    pub fn screenshot_dir(&self) -> PathBuf {
        if let Some(d) = &self.general.screenshot_dir {
            return PathBuf::from(expand(d));
        }
        let pictures = std::process::Command::new("xdg-user-dir")
            .arg("PICTURES")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("{}/Pictures", std::env::var("HOME").unwrap_or_default()));
        PathBuf::from(pictures).join("Screenshots")
    }
}

/// A path from a command: ~/x, /x, or a file:// URI (from desktop files' %u).
pub fn path_arg(p: &str) -> std::path::PathBuf {
    let p = p.trim();
    crate::xdg::uri_to_path(p).unwrap_or_else(|| std::path::PathBuf::from(expand(p)))
}

pub fn expand(p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", std::env::var("HOME").unwrap_or_default()),
        None => p.to_string(),
    }
}

pub fn parse_bind(b: &BindFile, modkey: ModKey) -> Result<Bind, String> {
    let mut bind = Bind { logo: false, alt: false, ctrl: false, shift: false, sym: Keysym::NoSymbol, action: None };
    let parts: Vec<&str> = b.keys.split('+').map(str::trim).collect();
    let Some((key, mods)) = parts.split_last() else {
        return Err(format!("bind '{}': empty", b.keys));
    };
    for m in mods {
        match m.to_lowercase().as_str() {
            "mod" => match modkey {
                ModKey::Super => bind.logo = true,
                ModKey::Alt => bind.alt = true,
            },
            "super" | "logo" | "win" => bind.logo = true,
            "alt" => bind.alt = true,
            "ctrl" | "control" => bind.ctrl = true,
            "shift" => bind.shift = true,
            other => return Err(format!("bind '{}': unknown modifier '{other}'", b.keys)),
        }
    }
    let name = match *key {
        "enter" => "Return",
        "esc" => "Escape",
        "space" => "space",
        "tab" => "Tab",
        k => k,
    };
    bind.sym = xkb::keysym_from_name(name, xkb::KEYSYM_CASE_INSENSITIVE);
    if bind.sym == Keysym::NoSymbol {
        return Err(format!("bind '{}': unknown key '{key}'", b.keys));
    }
    bind.action = match (&b.exec, &b.action) {
        (Some(cmd), None) => Some(Action::Exec(cmd.clone())),
        (None, Some(a)) if a == "none" => None,
        (None, Some(a)) => Some(parse_action(a).ok_or_else(|| format!("bind '{}': unknown action '{a}'", b.keys))?),
        _ => return Err(format!("bind '{}': give exactly one of exec or action", b.keys)),
    };
    Ok(bind)
}

pub fn parse_action(name: &str) -> Option<Action> {
    let mut it = name.split_whitespace();
    let head = it.next()?;
    let arg: Option<usize> = it.next().and_then(|n| n.parse().ok());
    let ws = |n: Option<usize>| n.filter(|n| (1..=crate::layout::WORKSPACES).contains(n)).map(|n| n - 1);
    Some(match head {
        "terminal" => Action::Terminal,
        "launcher" => Action::Launcher,
        "close" => Action::Close,
        "fullscreen" => Action::Fullscreen,
        "monocle" => Action::Monocle,
        "float" => Action::ToggleFloat,
        "minimize" => Action::Minimize,
        "restore" => Action::Restore,
        "promote" => Action::Promote,
        "cycle_layout" => Action::CycleLayout,
        "scratchpad" => Action::Scratchpad,
        "caffeine" => Action::Caffeine,
        "focus_urgent" => Action::FocusUrgent,
        "workspace_back" => Action::WorkspaceBack,
        "night_light" => Action::NightLight,
        // color_filter cycles; color_filter deuteranopia picks one
        "color_filter" => Action::ColorFilter(match name.split_whitespace().nth(1) {
            Some(k) => Some(crate::access::ColorBlind::parse(k)?),
            None => None,
        }),
        "invert_colors" => Action::InvertColors,
        "speech" => Action::Speech,
        "focus_regions" => Action::FocusRegion,
        "switcher" => Action::Switcher(false),
        "record" => Action::Record,
        "font_bigger" => Action::FontZoom(1),
        "font_smaller" => Action::FontZoom(-1),
        "font_reset" => Action::FontZoom(0),
        "zoom_in" => Action::Zoom(1),
        "zoom_out" => Action::Zoom(-1),
        "zoom_reset" => Action::Zoom(0),
        "settings" => Action::Settings,
        "desk_pin" => Action::DeskPin,
        "files" => match name.split_once(char::is_whitespace).map(|(_, p)| p.trim()).filter(|p| !p.is_empty()) {
            Some(p) => Action::FilesAt(p.to_string()),
            None => Action::Files,
        },
        "view" => Action::View(name.split_once(char::is_whitespace).map(|(_, p)| p.trim().to_string()).filter(|p| !p.is_empty())?),
        // edit [PATH]: the built-in editor; no path opens the notes file
        "edit" => Action::Edit(name.split_once(char::is_whitespace).map(|(_, p)| p.trim().to_string()).filter(|p| !p.is_empty())),
        "tasks" => Action::Tasks,
        "disks" => Action::App("disks".into()),
        // archive PATH / font PATH: browse an archive, look at a font
        "archive" | "font" => Action::App(format!("{head} {}", name.split_once(char::is_whitespace).map(|(_, p)| p.trim()).filter(|p| !p.is_empty())?)),
        "color_picker" => Action::ColorPicker,
        "displays" => Action::Displays,
        "overview" => Action::Overview,
        "osk" => Action::Osk,
        "sticky" => Action::Sticky,
        "master_more" => Action::Masters(1),
        "master_less" => Action::Masters(-1),
        "grow" => Action::Grow(0.25),
        "shrink" => Action::Grow(-0.25),
        "focus_left" => Action::Nudge(-2, 0, 0, 0),
        "focus_right" => Action::Nudge(2, 0, 0, 0),
        "focus_up" => Action::Nudge(0, -1, 0, 0),
        "focus_down" => Action::Nudge(0, 1, 0, 0),
        "focus_next" => Action::Focus(1),
        "focus_prev" => Action::Focus(-1),
        "swap_next" => Action::Swap(1),
        "swap_prev" => Action::Swap(-1),
        "next_screen" => Action::NextScreen,
        "move_to_next_screen" => Action::MoveToNextScreen,
        "dashboard" => Action::Dashboard,
        "calendar" => Action::Calendar,
        "reminders" => Action::Reminders,
        "kanban" => Action::Kanban,
        "drawer_left" => Action::Drawer(0),
        "drawer_right" => Action::Drawer(1),
        "note" => Action::NewNote,
        "clocks" => Action::Clocks,
        "weather" => Action::Weather,
        "wifi" => Action::Net(0),
        "bluetooth" => Action::Net(1),
        "sound" => Action::Net(2),
        "help" | "keys" => Action::Help,
        "tour" => Action::Tour,
        "power" => Action::Power,
        "lock" => Action::Lock,
        "restart" => Action::Restart,
        "quit" => Action::Quit,
        "layout_next" => Action::LayoutNext,
        "screenshot" => Action::Screenshot(crate::shot::Kind::Screen),
        "screenshot_region" => Action::Screenshot(crate::shot::Kind::Region),
        "screenshot_window" => Action::Screenshot(crate::shot::Kind::Window),
        "clipboard" => Action::Clipboard,
        "notifications" => Action::Notifications,
        "do_not_disturb" => Action::DoNotDisturb,
        "dismiss" => Action::Dismiss,
        "workspace" => Action::Workspace(ws(arg)?),
        "move_to" => Action::MoveTo(ws(arg)?),
        _ => return None,
    })
}

fn default_terminal() -> Vec<String> {
    for t in ["kitty", "alacritty", "foot", "nanterm"] {
        let found = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).any(|d| d.join(t).is_file()))
            .unwrap_or(false);
        if found {
            return vec![t.into()];
        }
    }
    vec!["kitty".into()]
}

/// What localectl wrote to /etc/vconsole.conf.
fn system_keyboard() -> (String, String, Option<String>) {
    let conf = std::fs::read_to_string("/etc/vconsole.conf").unwrap_or_default();
    let get = |key: &str| {
        conf.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches('"').to_string())
    };
    (get("XKBLAYOUT").unwrap_or_default(), get("XKBVARIANT").unwrap_or_default(), get("XKBOPTIONS"))
}

#[cfg(test)]
mod fuzz {
    //! IPC input fuzz: `nande msg` passes any line from any local program to
    //! parse_action. Random and mutated lines must never panic. The iteration
    //! count grows with NANDE_FUZZ_ITERS (CI runs more).

    use super::parse_action;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            // xorshift64*
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545F4914F6CDD1D)
        }
        fn pick<'a>(&mut self, v: &[&'a str]) -> &'a str {
            v[(self.next() % v.len() as u64) as usize]
        }
    }

    const WORDS: &[&str] = &[
        "workspace", "move_to", "exec", "edit", "media", "net", "nudge", "screenshot", "terminal", "lock",
        "restart", "focus", "swap", "ratio", "grow", "masters", "vt", "0", "1", "9", "10", "-1", "99999999999999999999",
        "", " ", "\t", "\u{0}", "é", "🙂", "--", "../../", "$(reboot)", "a b c", "\n",
    ];

    #[test]
    fn parse_action_never_panics() {
        let iters: usize = std::env::var("NANDE_FUZZ_ITERS").ok().and_then(|n| n.parse().ok()).unwrap_or(20_000);
        let mut rng = Rng(0x9E3779B97F4A7C15);
        for _ in 0..iters {
            let line = match rng.next() % 3 {
                // words from the grammar, glued at random
                0 => (0..rng.next() % 5).map(|_| rng.pick(WORDS)).collect::<Vec<_>>().join(" "),
                // random bytes made into text
                1 => {
                    let bytes: Vec<u8> = (0..rng.next() % 64).map(|_| rng.next() as u8).collect();
                    String::from_utf8_lossy(&bytes).into_owned()
                }
                // random unicode scalars
                _ => (0..rng.next() % 32).filter_map(|_| char::from_u32((rng.next() % 0x11_0000) as u32)).collect(),
            };
            let _ = parse_action(&line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIPPED: &str = include_str!("../data/config.toml");

    #[test]
    fn shipped_config_builds() {
        let file: File = toml::from_str(SHIPPED).expect("data/config.toml parses");
        Config::build(&file, false).expect("data/config.toml builds");
    }

    #[test]
    fn documented_actions_parse() {
        let block: String = SHIPPED
            .lines()
            .skip_while(|l| !l.starts_with("# Actions:"))
            .take_while(|l| l.starts_with('#') && !l.trim_start_matches('#').trim().is_empty())
            .map(|l| l.trim_start_matches("# Actions:").trim_start_matches('#').to_string() + " ")
            .collect();
        // quoted actions take a number
        let mut names: Vec<String> = Vec::new();
        let mut rest = block.as_str();
        while let Some(i) = rest.find('"') {
            names.extend(rest[..i].split_whitespace().map(String::from));
            let end = rest[i + 1..].find('"').map(|j| i + 1 + j).unwrap();
            names.push(rest[i + 1..end].replace('N', "3"));
            rest = &rest[end + 1..];
        }
        names.extend(rest.split_whitespace().map(String::from));
        assert!(names.len() > 40, "found {names:?}");
        for n in names {
            assert!(parse_action(&n).is_some(), "documented action '{n}' does not parse");
        }
    }

    #[test]
    fn every_uncommented_example_is_valid() {
        // each commented "key = value" line, uncommented on its own, still builds
        let mut table = String::from("general");
        for line in SHIPPED.lines() {
            let l = line.trim_start_matches('#').trim();
            if l.starts_with("[[") {
                break;
            }
            if l.starts_with('[') && l.ends_with(']') {
                table = l.trim_matches(|c| c == '[' || c == ']').to_string();
                continue;
            }
            let Some((k, v)) = l.split_once('=') else { continue };
            let k = k.trim();
            if k.is_empty() || k.contains(' ') || !line.starts_with('#') {
                continue;
            }
            let v = v.split(" #").next().unwrap().trim();
            // autostart is a top-level key, written below other sections' comments
            let doc = if k == "autostart" { format!("{k} = {v}\n") } else { format!("[{table}]\n{k} = {v}\n") };
            let file: File = match toml::from_str(&doc) {
                Ok(f) => f,
                Err(e) => panic!("example '{k} = {v}' in [{table}] does not parse: {e}"),
            };
            if let Err(e) = Config::build(&file, false) {
                panic!("example '{k} = {v}' in [{table}]: {e}");
            }
        }
    }

    #[test]
    fn accessibility_table_and_its_limits() {
        let file: File = toml::from_str("[accessibility]\nsticky_keys = true\nslow_keys = 300\nbounce_keys = 50\nmouse_keys = true\n").unwrap();
        let c = Config::build(&file, false).unwrap();
        assert!(c.accessibility.sticky_keys && c.accessibility.mouse_keys);
        assert_eq!((c.accessibility.slow_keys, c.accessibility.bounce_keys), (300, 50));
        let file: File = toml::from_str("[accessibility]\nbounce_keys = 9000\n").unwrap();
        assert!(Config::build(&file, false).unwrap_err().contains("bounce_keys"));
        assert!(toml::from_str::<File>("[accessibility]\nsticky = true\n").is_err());
    }

    #[test]
    fn renamed_settings_move_with_a_note() {
        let (t, notes) = migrate("[general]\ngaps = 2\nmodifier = \"alt\"\n[touchpad]\ntap = false\ntap_to_click = true\n").unwrap();
        let f = File::deserialize(toml::Value::Table(t)).unwrap();
        assert_eq!(f.general.gap, Some(2));
        assert_eq!(f.general.modkey.as_deref(), Some("alt"));
        // the new name wins when both are there
        assert!(!f.touchpad.tap);
        assert_eq!(notes.len(), 3);
        assert!(notes.iter().any(|n| n.contains("ignored")));
    }

    #[test]
    fn renamed_targets_are_real_settings() {
        for (_, new) in RENAMED {
            let (t, k) = new.split_once('.').unwrap();
            let doc = format!("[{t}]\n{k} = {}\n", if k.contains("speed") { "0.0" } else { "1" });
            // a wrong type is fine here; an unknown key is not
            if let Err(e) = toml::from_str::<File>(&doc) {
                assert!(!e.to_string().contains("unknown field"), "{new}: {e}");
            }
        }
    }

    #[test]
    fn output_modes() {
        let o = |m: &str| OutputConf { name: "x".into(), mode: Some(m.into()), ..Default::default() };
        assert_eq!(o("1920x1080@60").mode(), Some((1920, 1080, Some(60.0))));
        assert_eq!(o("2560x1440").mode(), Some((2560, 1440, None)));
        assert_eq!(o("preferred").mode(), None);
        assert_eq!(o("big").mode(), None);
    }

    #[test]
    fn globbing() {
        assert!(glob("firefox", "Firefox"));
        assert!(glob("*fox", "firefox"));
        assert!(glob("org.*.Nautilus", "org.gnome.Nautilus"));
        assert!(!glob("fire", "firefox"));
        assert!(glob("*", ""));
    }

    #[test]
    fn default_file_parses() {
        let f: File = toml::from_str(DEFAULT).expect("default config");
        assert!(f.bind.is_empty() || f.bind.iter().all(|b| !b.keys.is_empty()));
    }

    #[test]
    fn binds() {
        let b = parse_bind(&BindFile { keys: "mod+shift+B".into(), exec: Some("firefox".into()), action: None }, ModKey::Super).unwrap();
        assert!(b.logo && b.shift && !b.alt && b.sym == Keysym::b);
        assert!(parse_bind(&BindFile { keys: "mod+x".into(), exec: None, action: Some("nope".into()) }, ModKey::Super).is_err());
        assert!(matches!(parse_action("workspace 3"), Some(Action::Workspace(2))));
    }
}
