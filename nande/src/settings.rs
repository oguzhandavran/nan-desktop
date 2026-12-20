//! The settings panel (mod+s): the everyday options of config.toml without
//! opening an editor. Every change is written to the file at once, comments
//! and order kept (toml_edit), and the live reload applies it.

use toml_edit::{value, DocumentMut, Item as TomlItem, Table};

use crate::state::Nan;

#[derive(Clone, Copy)]
pub enum Kind {
    Bool(bool),
    /// default, min, max, step
    Int(i64, i64, i64, i64),
    Float(f64, f64, f64, f64),
    /// default index into the choices
    Choice(&'static [&'static str], usize),
    /// free text, with its default
    Text(&'static str),
    /// not a value: enter opens another panel (an action name)
    Open(&'static str),
    /// a live setting, not in the file: brightness, volume, power mode...
    Live(&'static str),
    /// read only: a line of system information
    Info(&'static str),
}

pub struct Item {
    pub section: &'static str,
    pub label: &'static str,
    /// "touchpad.tap"
    pub key: &'static str,
    pub kind: Kind,
    pub unit: &'static str,
}

const fn it(section: &'static str, label: &'static str, key: &'static str, kind: Kind, unit: &'static str) -> Item {
    Item { section, label, key, kind, unit }
}

pub const ITEMS: &[Item] = &[
    it("look", "language", "general.language", Kind::Choice(&["auto", "tr", "en"], 0), ""),
    it("look", "theme", "general.theme", Kind::Choice(crate::theme::BUILT_IN, 0), ""),
    it("look", "frame lines", "general.border", Kind::Choice(&["single", "double"], 0), ""),
    it("look", "default layout", "general.layout", Kind::Choice(&["tile", "bstack", "grid", "columns", "scroll"], 0), ""),
    it("look", "window gaps", "general.gap", Kind::Int(1, 0, 4, 1), ""),
    it("look", "animations", "general.animations", Kind::Bool(true), ""),
    it("look", "apps follow theme", "general.theme_apps", Kind::Bool(false), ""),
    it("keyboard", "layout", "keyboard.layout", Kind::Text(""), ""),
    it("keyboard", "variant", "keyboard.variant", Kind::Text(""), ""),
    it("keyboard", "options", "keyboard.options", Kind::Text(""), ""),
    it("keyboard", "repeat rate", "keyboard.repeat_rate", Kind::Int(30, 5, 80, 5), "/s"),
    it("keyboard", "repeat delay", "keyboard.repeat_delay", Kind::Int(300, 100, 1000, 50), "ms"),
    it("mouse & touchpad", "tap to click", "touchpad.tap", Kind::Bool(true), ""),
    it("mouse & touchpad", "natural scrolling", "touchpad.natural_scroll", Kind::Bool(true), ""),
    it("mouse & touchpad", "off while typing", "touchpad.disable_while_typing", Kind::Bool(true), ""),
    it("mouse & touchpad", "touchpad speed", "touchpad.speed", Kind::Float(0.0, -1.0, 1.0, 0.1), ""),
    it("mouse & touchpad", "mouse speed", "touchpad.mouse_speed", Kind::Float(0.0, -1.0, 1.0, 0.1), ""),
    it("display", "brightness", "", Kind::Live("brightness"), ""),
    it("display", "night light", "", Kind::Live("night"), ""),
    it("display", "night light warmth", "night_light.temperature", Kind::Int(4000, 1000, 6500, 250), "K"),
    it("display", "night light from", "night_light.from", Kind::Text(""), ""),
    it("display", "night light to", "night_light.to", Kind::Text(""), ""),
    it("display", "screens", "", Kind::Open("displays"), ""),
    it("sound", "volume", "", Kind::Live("volume"), ""),
    it("sound", "outputs and inputs", "", Kind::Open("sound"), ""),
    it("network", "wifi", "", Kind::Open("wifi"), ""),
    it("network", "bluetooth", "", Kind::Open("bluetooth"), ""),
    it("notifications", "do not disturb", "", Kind::Live("dnd"), ""),
    it("power", "power mode", "", Kind::Live("profile"), ""),
    it("power", "keep awake", "", Kind::Live("awake"), ""),
    it("power", "screen off after", "idle.screen_off", Kind::Int(300, 0, 7200, 60), "s"),
    it("power", "lock after", "idle.lock", Kind::Int(330, 0, 7200, 60), "s"),
    it("power", "suspend after", "idle.suspend", Kind::Int(900, 0, 14400, 300), "s"),
    it("power", "suspend on mains", "idle.suspend_on_ac", Kind::Bool(false), ""),
    it("power", "battery warning", "battery.warn", Kind::Int(15, 5, 50, 5), "%"),
    it("power", "battery critical", "battery.critical", Kind::Int(5, 2, 20, 1), "%"),
    it("apps", "terminal", "general.terminal", Kind::Choice(&["kitty", "alacritty", "foot", "nanterm", "wezterm"], 0), ""),
    it("apps", "mount usb disks", "general.automount", Kind::Bool(true), ""),
    it("apps", "screenshot folder", "general.screenshot_dir", Kind::Text(""), ""),
    it("apps", "xdg autostart", "general.xdg_autostart", Kind::Choice(&["off", "user", "all"], 0), ""),
    it("about", "NaNDE", "", Kind::Info("version"), ""),
    it("about", "user", "", Kind::Info("host"), ""),
    it("about", "kernel", "", Kind::Info("kernel"), ""),
    it("about", "processor", "", Kind::Info("cpu"), ""),
    it("about", "memory", "", Kind::Info("memory"), ""),
    it("about", "disk", "", Kind::Info("disk"), ""),
    it("about", "uptime", "", Kind::Info("uptime"), ""),
    it("about", "config file", "", Kind::Info("config"), ""),
];

pub struct Settings {
    pub sel: usize,
    doc: DocumentMut,
    /// Editing a text item: the text so far.
    pub input: Option<String>,
    pub error: Option<String>,
    /// Click targets drawn this frame: (row, item, the value part?).
    pub hits: std::cell::RefCell<Vec<(crate::grid::CellRect, usize, bool)>>,
    wheel: f64,
}

fn split(key: &str) -> (&str, &str) {
    key.split_once('.').unwrap_or(("general", key))
}

impl Settings {
    pub fn open() -> Self {
        let text = std::fs::read_to_string(crate::config::path()).unwrap_or_default();
        let (doc, error) = match text.parse::<DocumentMut>() {
            Ok(d) => (d, None),
            Err(e) => (DocumentMut::new(), Some(format!("config.toml does not parse: {e}"))),
        };
        Settings { sel: 0, doc, input: None, error, hits: Default::default(), wheel: 0.0 }
    }

    fn get(&self, key: &str) -> Option<&TomlItem> {
        let (t, k) = split(key);
        self.doc.get(t)?.as_table_like()?.get(k)
    }

    /// The value as shown, falling back to the default.
    pub fn shown(&self, i: &Item) -> String {
        let v = self.get(i.key);
        match i.kind {
            Kind::Bool(d) => if v.and_then(|v| v.as_bool()).unwrap_or(d) { "on" } else { "off" }.into(),
            Kind::Int(d, ..) => format!("{}{}", v.and_then(|v| v.as_integer()).unwrap_or(d), i.unit),
            Kind::Float(d, ..) => format!("{:+.1}", v.and_then(|v| v.as_float().or(v.as_integer().map(|n| n as f64))).unwrap_or(d)),
            Kind::Choice(c, d) => v.and_then(|v| v.as_str()).unwrap_or(c[d]).to_string(),
            Kind::Text(d) => {
                let s = v.and_then(|v| v.as_str()).unwrap_or(d);
                if s.is_empty() { "default".into() } else { s.into() }
            }
            Kind::Open(_) => "open  >".into(),
            Kind::Live(_) | Kind::Info(_) => String::new(),
        }
    }

    /// A fraction 0..1 for number items (drawn as a slider).
    pub fn fraction(&self, i: &Item) -> Option<f64> {
        let v = self.get(i.key);
        match i.kind {
            Kind::Int(d, lo, hi, _) => Some((v.and_then(|v| v.as_integer()).unwrap_or(d) - lo) as f64 / (hi - lo) as f64),
            Kind::Float(d, lo, hi, _) => Some((v.and_then(|v| v.as_float()).unwrap_or(d) - lo) / (hi - lo)),
            _ => None,
        }
    }

    fn table(&mut self, name: &str) -> &mut Table {
        if !self.doc.contains_key(name) {
            self.doc.insert(name, TomlItem::Table(Table::new()));
        }
        self.doc[name].as_table_mut().expect("a table")
    }

    fn set(&mut self, key: &str, v: TomlItem) {
        let (t, k) = split(key);
        self.table(t).insert(k, v);
    }

    fn remove(&mut self, key: &str) {
        let (t, k) = split(key);
        if let Some(t) = self.doc.get_mut(t).and_then(|t| t.as_table_like_mut()) {
            t.remove(k);
        }
    }

    /// left/right: step a value. Returns true if something changed.
    pub fn step(&mut self, dir: i64) -> bool {
        let i = &ITEMS[self.sel];
        let cur = self.get(i.key).cloned();
        match i.kind {
            Kind::Bool(d) => {
                let b = cur.and_then(|v| v.as_bool()).unwrap_or(d);
                self.set(i.key, value(!b));
            }
            Kind::Int(d, lo, hi, st) => {
                let n = cur.and_then(|v| v.as_integer()).unwrap_or(d);
                let m = (n + dir * st).clamp(lo, hi);
                if m == n {
                    return false;
                }
                self.set(i.key, value(m));
            }
            Kind::Float(d, lo, hi, st) => {
                let n = cur.and_then(|v| v.as_float().or(v.as_integer().map(|n| n as f64))).unwrap_or(d);
                let m = ((n + dir as f64 * st) * 10.0).round() / 10.0;
                let m = m.clamp(lo, hi);
                self.set(i.key, value(m));
            }
            Kind::Choice(c, d) => {
                let now = cur.and_then(|v| v.as_str().map(String::from)).unwrap_or(c[d].into());
                let at = c.iter().position(|x| *x == now).unwrap_or(d) as i64;
                let next = (at + dir).rem_euclid(c.len() as i64) as usize;
                self.set(i.key, value(c[next]));
            }
            Kind::Text(_) => {
                self.input = Some(cur.and_then(|v| v.as_str().map(String::from)).unwrap_or_default());
                return false;
            }
            Kind::Open(_) | Kind::Live(_) | Kind::Info(_) => return false,
        }
        true
    }

    /// Enter on a text item: store it (empty removes the key).
    pub fn commit_text(&mut self) -> bool {
        let Some(text) = self.input.take() else { return false };
        let key = ITEMS[self.sel].key;
        let t = text.trim();
        if t.is_empty() {
            self.remove(key);
        } else {
            self.set(key, value(t));
        }
        true
    }

    pub fn save(&mut self) {
        let path = crate::config::path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        self.error = std::fs::write(&path, self.doc.to_string()).err().map(|e| format!("{}: {e}", path.display()));
    }
}

impl Nan {
    pub fn toggle_settings(&mut self) {
        self.settings = match self.settings {
            Some(_) => None,
            None => {
                crate::profiles::refresh(self.profiles.clone());
                Some(Settings::open())
            }
        };
    }

    /// A click in settings: a row picks it, a click on its value changes it
    /// (right button: the other way); outside the panel closes it.
    pub fn settings_click(&mut self, button: u32) -> bool {
        use smithay::input::keyboard::Keysym as K;
        let Some(s) = self.settings.as_ref() else { return false };
        let Some(scr) = self.screens.get(self.active) else { return false };
        let local = self.pointer_loc - scr.origin.to_f64();
        let (col, row) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        let hits = s.hits.borrow().clone();
        let inside = |r: &crate::grid::CellRect| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h;
        match hits.iter().skip(1).find(|h| inside(&h.0)) {
            Some(&(_, item, on_value)) => {
                if let Some(s) = self.settings.as_mut() {
                    s.input = None;
                    s.sel = item;
                }
                if on_value {
                    self.settings_key(if button == 0x111 { K::Left } else { K::Right }, None);
                }
            }
            None if !hits.first().is_some_and(|h| inside(&h.0)) => self.settings = None,
            None => {}
        }
        true
    }

    pub fn settings_wheel(&mut self, amount: f64) -> bool {
        let Some(s) = self.settings.as_mut() else { return false };
        s.wheel += amount;
        while s.wheel.abs() >= 15.0 {
            let down = s.wheel > 0.0;
            s.wheel -= 15.0_f64.copysign(s.wheel);
            s.sel = if down { (s.sel + 1).min(ITEMS.len() - 1) } else { s.sel.saturating_sub(1) };
        }
        true
    }

    pub fn settings_key(&mut self, sym: smithay::input::keyboard::Keysym, ch: Option<char>) {
        use smithay::input::keyboard::Keysym as K;
        let Some(s) = self.settings.as_mut() else { return };
        if let Some(text) = s.input.as_mut() {
            match sym {
                K::Escape => s.input = None,
                K::Return | K::KP_Enter => {
                    if s.commit_text() {
                        s.save();
                    }
                }
                K::BackSpace => {
                    text.pop();
                }
                _ => {
                    if let Some(c) = ch.filter(|c| !c.is_control()) {
                        text.push(c);
                    }
                }
            }
            return;
        }
        let n = ITEMS.len();
        // tab / page keys: the next or previous section
        let section_step = match sym {
            K::Tab | K::Page_Down => Some(1),
            K::ISO_Left_Tab | K::Page_Up => Some(-1),
            _ => None,
        };
        if let Some(by) = section_step {
            let secs = sections();
            let at = secs.iter().position(|(name, _)| *name == ITEMS[s.sel].section).unwrap_or(0) as isize;
            let next = (at + by).rem_euclid(secs.len() as isize) as usize;
            s.sel = secs[next].1;
            return;
        }
        let dir = match sym {
            K::Left | K::h | K::minus => Some(-1),
            K::Right | K::l | K::plus | K::Return | K::KP_Enter | K::space => Some(1),
            _ => None,
        };
        match (ITEMS[s.sel].kind, dir) {
            (Kind::Live(name), Some(d)) => {
                self.live_step(name, d);
                return;
            }
            (Kind::Info(_), Some(_)) => return,
            _ => {}
        }
        let changed = match sym {
            K::Escape | K::q => {
                self.settings = None;
                return;
            }
            K::Up | K::k => {
                s.sel = (s.sel + n - 1) % n;
                false
            }
            K::Down | K::j => {
                s.sel = (s.sel + 1) % n;
                false
            }
            K::Return | K::KP_Enter | K::space | K::Right | K::l if matches!(ITEMS[s.sel].kind, Kind::Open(_)) => {
                let Kind::Open(name) = ITEMS[s.sel].kind else { return };
                if let Some(action) = crate::config::parse_action(name) {
                    self.settings = None;
                    self.run(action);
                }
                return;
            }
            K::Left | K::h | K::minus => s.step(-1),
            K::Right | K::l | K::plus | K::Return | K::KP_Enter | K::space => s.step(1),
            _ => false,
        };
        if changed {
            s.save();
        }
    }
}

/// The sections in order, each with its first item.
pub fn sections() -> Vec<(&'static str, usize)> {
    let mut out: Vec<(&'static str, usize)> = Vec::new();
    for (i, it) in ITEMS.iter().enumerate() {
        if out.last().is_none_or(|l| l.0 != it.section) {
            out.push((it.section, i));
        }
    }
    out
}

// ── live settings and system information ──

impl Nan {
    /// A level the OSD just showed (fresher than the polled one).
    fn recent_osd(&self, label: &str) -> Option<(u32, bool)> {
        let o = self.osd.lock().unwrap();
        o.as_ref().filter(|o| o.label == label && o.at.elapsed().as_secs() < 30).and_then(|o| Some((o.value?, o.muted)))
    }

    /// What a live item shows, and a fraction for a slider.
    pub fn live_value(&self, name: &str) -> (String, Option<f64>) {
        let onoff = |b: bool| (if b { "on" } else { "off" }.to_string(), None);
        match name {
            "brightness" => match self.recent_osd("brightness").map(|v| v.0 as u8).or(self.stats.brightness) {
                Some(v) => (format!("{v}%"), Some(v as f64 / 100.0)),
                None => ("no backlight".into(), None),
            },
            "volume" => {
                let polled = self.net.lock().unwrap().default_output().map(|d| (d.volume, d.mute));
                match self.recent_osd("volume").or(polled) {
                    Some((v, muted)) => (if muted { format!("{v}% muted") } else { format!("{v}%") }, Some(v.min(100) as f64 / 100.0)),
                    None => ("no sound server".into(), None),
                }
            }
            "profile" => {
                let p = self.profiles.lock().unwrap();
                if p.active.is_empty() { ("needs power-profiles-daemon".into(), None) } else { (format!("< {} >", p.active), None) }
            }
            "dnd" => onoff(self.dnd),
            "night" => onoff(self.gamma.night),
            "awake" => onoff(self.caffeine),
            _ => (String::new(), None),
        }
    }

    pub fn live_step(&mut self, name: &str, dir: i64) {
        use crate::media::Media;
        match name {
            "brightness" => crate::media::run(if dir > 0 { Media::BrightUp } else { Media::BrightDown }, self.osd.clone()),
            "volume" => crate::media::run(if dir > 0 { Media::VolUp } else { Media::VolDown }, self.osd.clone()),
            "profile" => crate::profiles::step(self.profiles.clone(), dir),
            "dnd" => self.quick_toggle(2),
            "night" => self.toggle_night_light(),
            "awake" => self.toggle_caffeine(),
            _ => {}
        }
    }

    pub fn info_value(&self, name: &str) -> String {
        let st = &self.stats;
        match name {
            "version" => format!("{} (Wayland)", env!("CARGO_PKG_VERSION")),
            "host" => st.user_host.clone(),
            "kernel" => st.kernel.clone(),
            "cpu" => cpu_name(),
            "memory" => format!("{} of {} used", crate::stats::human(st.mem_used), crate::stats::human(st.mem_total)),
            "disk" => format!("{} of {} used", crate::stats::human(st.disk_used), crate::stats::human(st.disk_total)),
            "uptime" => crate::stats::uptime(st.uptime_s),
            "config" => crate::config::path().display().to_string(),
            _ => String::new(),
        }
    }
}

/// The processor's model name, read once.
fn cpu_name() -> String {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        let info = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let name = info.lines().find_map(|l| l.strip_prefix("model name")?.split_once(':').map(|x| x.1.trim().to_string())).unwrap_or_default();
        let cores = info.lines().filter(|l| l.starts_with("processor")).count();
        if cores > 0 { format!("{name} ({cores} threads)") } else { name }
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_keep_comments() {
        let tap = ITEMS.iter().position(|i| i.key == "touchpad.tap").unwrap();
        let mut s = Settings { sel: tap, doc: "# mine\n[touchpad]\ntap = true # keep\n".parse().unwrap(), input: None, error: None, hits: Default::default(), wheel: 0.0 };
        assert!(s.step(1));
        let out = s.doc.to_string();
        assert!(out.contains("# mine") && out.contains("tap = false"));
        s.sel = ITEMS.iter().position(|i| i.key == "keyboard.repeat_rate").unwrap();
        s.step(1);
        assert!(s.doc.to_string().contains("repeat_rate = 35"));
        s.sel = ITEMS.iter().position(|i| i.key == "general.layout").unwrap();
        s.step(1);
        assert!(s.doc.to_string().contains("layout = \"bstack\""));
    }
}
