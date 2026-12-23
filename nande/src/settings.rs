//! The settings panel (mod+s): the everyday options of config.toml without
//! opening an editor. Every change is written to the file at once, comments
//! and order kept (toml_edit), and the live reload applies it.

use toml_edit::{value, DocumentMut, Item as TomlItem, Table};

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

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
    /// the default app for a category (index into defaults::CATEGORIES)
    App(usize),
    /// general.background: dots, brain or a picture found on disk
    Background,
    /// a system setting through systemd: "timezone", "ntp", "locale"
    Sys(&'static str),
    /// enter opens a list inside settings: "keys" or "autostart"
    Sub(&'static str),
    /// enter does something: "report" copies the system report
    Do(&'static str),
}

/// The field of a window rule being typed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RuleField {
    New,
    App,
    Title,
    Size,
}

/// A list shown in place of the items.
pub enum Sub {
    Keys { sel: usize, rows: Vec<crate::shortcuts::Row>, capture: bool, pending: Option<String> },
    /// xdg: general.xdg_autostart, off / user / all
    Autostart { sel: usize, rows: Vec<AutoRow>, input: Option<String>, xdg: String },
    /// the user's account: name, password, picture. `input` is a field
    /// being typed; `parts` the password answers so far.
    Account { sel: usize, page: crate::account::Shared, input: Option<String>, parts: Vec<String> },
    /// CUPS: printers, then jobs; `adding` picks a device to add
    Printers { sel: usize, q: crate::printers::SharedQueue, adding: Option<usize> },
    /// [[rule]] tables: app → workspace, floating, size. `input` is a
    /// field being typed: (which, text).
    Rules { sel: usize, rows: Vec<crate::config::Rule>, input: Option<(RuleField, String)> },
    /// a system page (VPN, power, users...); `input` a question being answered
    Sys { sel: usize, page: crate::syspage::Shared, input: Option<crate::syspage::Prompt> },
}

pub enum AutoRow {
    /// config.toml's autostart array: (index, command)
    Cmd(usize, String),
    Xdg(crate::autostart::Entry),
}

impl Sub {
    pub fn len(&self) -> usize {
        match self {
            Sub::Keys { rows, .. } => rows.len(),
            Sub::Autostart { rows, .. } => rows.len(),
            Sub::Rules { rows, .. } => rows.len(),
            Sub::Printers { q, adding: None, .. } => {
                let q = q.lock().unwrap();
                q.printers.len() + q.jobs.len()
            }
            Sub::Printers { q, adding: Some(_), .. } => q.lock().unwrap().devices.as_ref().map_or(0, |d| d.len()),
            Sub::Account { .. } => 4,
            Sub::Sys { page, .. } => page.lock().unwrap().rows().len(),
        }
    }

    pub fn sel(&mut self) -> &mut usize {
        match self {
            Sub::Keys { sel, .. } | Sub::Autostart { sel, .. } | Sub::Rules { sel, .. } | Sub::Printers { sel, .. } | Sub::Account { sel, .. } | Sub::Sys { sel, .. } => sel,
        }
    }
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
    it("look", "language", "general.language", Kind::Choice(&["auto", "tr", "en", "de", "es", "fr"], 0), ""),
    it("look", "theme", "general.theme", Kind::Choice(crate::theme::BUILT_IN, 0), ""),
    it("look", "frame lines", "general.border", Kind::Choice(&["single", "double"], 0), ""),
    it("look", "default layout", "general.layout", Kind::Choice(&["tile", "bstack", "grid", "columns", "scroll"], 0), ""),
    it("look", "window gaps", "general.gap", Kind::Int(1, 0, 4, 1), ""),
    it("look", "animations", "general.animations", Kind::Bool(true), ""),
    it("look", "apps follow theme", "general.theme_apps", Kind::Bool(false), ""),
    it("look", "background", "general.background", Kind::Background, ""),
    it("desktop", "desktop folder", "general.desk", Kind::Choice(&["tree", "graph", "off"], 0), ""),
    it("desktop", "keep windows off it", "general.desk_pin", Kind::Bool(false), ""),
    it("desktop", "clock panel", "general.desk_clock", Kind::Bool(true), ""),
    it("desktop", "month and system widgets", "general.desk_widgets", Kind::Bool(true), ""),
    it("desktop", "passage card", "general.daily_card", Kind::Bool(true), ""),
    it("desktop", "left drawer", "general.drawer_left", Kind::Bool(false), ""),
    it("desktop", "right drawer", "general.drawer_right", Kind::Bool(false), ""),
    it("keyboard", "layout", "keyboard.layout", Kind::Text(""), ""),
    it("keyboard", "variant", "keyboard.variant", Kind::Text(""), ""),
    it("keyboard", "options", "keyboard.options", Kind::Text(""), ""),
    it("keyboard", "repeat rate", "keyboard.repeat_rate", Kind::Int(30, 5, 80, 5), "/s"),
    it("keyboard", "repeat delay", "keyboard.repeat_delay", Kind::Int(300, 100, 1000, 50), "ms"),
    it("keyboard", "shortcuts", "", Kind::Sub("keys"), ""),
    it("mouse & touchpad", "tap to click", "touchpad.tap", Kind::Bool(true), ""),
    it("mouse & touchpad", "natural scrolling", "touchpad.natural_scroll", Kind::Bool(true), ""),
    it("mouse & touchpad", "off while typing", "touchpad.disable_while_typing", Kind::Bool(true), ""),
    it("mouse & touchpad", "touchpad speed", "touchpad.speed", Kind::Float(0.0, -1.0, 1.0, 0.1), ""),
    it("mouse & touchpad", "mouse speed", "touchpad.mouse_speed", Kind::Float(0.0, -1.0, 1.0, 0.1), ""),
    it("accessibility", "sticky keys", "accessibility.sticky_keys", Kind::Bool(false), ""),
    it("accessibility", "slow keys", "accessibility.slow_keys", Kind::Int(0, 0, 2000, 50), "ms"),
    it("accessibility", "bounce keys", "accessibility.bounce_keys", Kind::Int(0, 0, 2000, 50), "ms"),
    it("accessibility", "mouse keys", "accessibility.mouse_keys", Kind::Bool(false), ""),
    it("display", "brightness", "", Kind::Live("brightness"), ""),
    it("display", "night light", "", Kind::Live("night"), ""),
    it("display", "night light warmth", "night_light.temperature", Kind::Int(4000, 1000, 6500, 250), "K"),
    it("display", "night light from", "night_light.from", Kind::Text(""), ""),
    it("display", "night light to", "night_light.to", Kind::Text(""), ""),
    it("display", "variable refresh (vrr)", "general.vrr", Kind::Choice(&["off", "on", "games"], 0), ""),
    it("display", "x11 apps", "general.xwayland", Kind::Choice(&["satellite", "off"], 0), ""),
    it("display", "screens", "", Kind::Open("displays"), ""),
    it("accessibility", "color filter", "accessibility.color_filter", Kind::Choice(&["none", "protanopia", "deuteranopia", "tritanopia"], 0), ""),
    it("accessibility", "filter mode", "accessibility.filter_mode", Kind::Choice(&["correct", "simulate"], 0), ""),
    it("accessibility", "invert colors", "accessibility.invert", Kind::Bool(false), ""),
    it("accessibility", "zoom follows focus", "accessibility.magnifier_follow", Kind::Bool(true), ""),
    it("accessibility", "auto keyboard", "accessibility.osk_auto", Kind::Bool(false), ""),
    it("accessibility", "speak panels", "accessibility.speech", Kind::Bool(false), ""),
    it("sound", "volume", "", Kind::Live("volume"), ""),
    it("sound", "outputs and inputs", "", Kind::Open("sound"), ""),
    it("network", "wifi", "", Kind::Open("wifi"), ""),
    it("network", "bluetooth", "", Kind::Open("bluetooth"), ""),
    it("network", "vpn", "", Kind::Sub("vpn"), ""),
    it("network", "hotspot", "", Kind::Sub("hotspot"), ""),
    it("network", "proxy", "", Kind::Sub("proxy"), ""),
    it("notifications", "do not disturb", "", Kind::Live("dnd"), ""),
    it("notifications", "quiet from (22:00)", "general.dnd_from", Kind::Text(""), ""),
    it("notifications", "quiet until (07:00)", "general.dnd_to", Kind::Text(""), ""),
    it("power", "power mode", "", Kind::Live("profile"), ""),
    it("power", "keep awake", "", Kind::Live("awake"), ""),
    it("power", "battery & lid", "", Kind::Sub("power"), ""),
    it("power", "screen off after", "idle.screen_off", Kind::Int(300, 0, 7200, 60), "s"),
    it("power", "lock after", "idle.lock", Kind::Int(330, 0, 7200, 60), "s"),
    it("power", "suspend after", "idle.suspend", Kind::Int(900, 0, 14400, 300), "s"),
    it("power", "suspend on mains", "idle.suspend_on_ac", Kind::Bool(false), ""),
    it("power", "battery warning", "battery.warn", Kind::Int(15, 5, 50, 5), "%"),
    it("power", "battery critical", "battery.critical", Kind::Int(5, 2, 20, 1), "%"),
    it("default apps", "web browser", "", Kind::App(0), ""),
    it("default apps", "e-mail", "", Kind::App(1), ""),
    it("default apps", "files", "", Kind::App(2), ""),
    it("default apps", "pictures", "", Kind::App(3), ""),
    it("default apps", "video", "", Kind::App(4), ""),
    it("default apps", "music", "", Kind::App(5), ""),
    it("default apps", "text", "", Kind::App(6), ""),
    it("default apps", "pdf", "", Kind::App(7), ""),
    it("date & region", "time zone", "", Kind::Sys("timezone"), ""),
    it("date & region", "set time automatically", "", Kind::Sys("ntp"), ""),
    it("date & region", "system language", "", Kind::Sys("locale"), ""),
    it("account", "user account", "", Kind::Sub("account"), ""),
    it("account", "other users", "", Kind::Sub("users"), ""),
    it("printers", "printers & jobs", "", Kind::Sub("printers"), ""),
    it("security & sharing", "firewall", "", Kind::Sub("firewall"), ""),
    it("security & sharing", "sharing", "", Kind::Sub("sharing"), ""),
    it("apps", "terminal", "general.terminal", Kind::Choice(&["kitty", "alacritty", "foot", "nanterm", "wezterm"], 0), ""),
    it("apps", "mount usb disks", "general.automount", Kind::Bool(true), ""),
    it("apps", "screenshot folder", "general.screenshot_dir", Kind::Text(""), ""),
    it("apps", "xdg autostart", "general.xdg_autostart", Kind::Choice(&["off", "user", "all"], 0), ""),
    it("apps", "startup apps", "", Kind::Sub("autostart"), ""),
    it("apps", "window rules", "", Kind::Sub("rules"), ""),
    it("about", "NaNDE", "", Kind::Info("version"), ""),
    it("about", "user", "", Kind::Info("host"), ""),
    it("about", "system", "", Kind::Info("os"), ""),
    it("about", "kernel", "", Kind::Info("kernel"), ""),
    it("about", "session", "", Kind::Info("session"), ""),
    it("about", "computer", "", Kind::Info("machine"), ""),
    it("about", "processor", "", Kind::Info("cpu"), ""),
    it("about", "graphics", "", Kind::Info("gpu"), ""),
    it("about", "memory", "", Kind::Info("memory"), ""),
    it("about", "disk", "", Kind::Info("disk"), ""),
    it("about", "uptime", "", Kind::Info("uptime"), ""),
    it("about", "config file", "", Kind::Info("config"), ""),
    it("about", "system report", "", Kind::Do("report"), ""),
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
    defaults: crate::defaults::Shared,
    /// background choices: dots, brain, then pictures
    backgrounds: Vec<String>,
    sys: Arc<Mutex<HashMap<&'static str, String>>>,
    /// what a system command running on a thread said
    note: Arc<Mutex<Option<String>>>,
    pub sub: Option<Sub>,
    /// the focused window's app id: what a new window rule starts from
    pub suggest: String,
    /// when the system report was copied (the item says so for a while)
    pub copied: Option<std::time::Instant>,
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
        let s = Settings::from_doc(doc, error);
        crate::defaults::scan(s.defaults.clone());
        sys_read(s.sys.clone());
        crate::about::start();
        s
    }

    fn from_doc(doc: DocumentMut, error: Option<String>) -> Self {
        Settings {
            sel: 0,
            doc,
            input: None,
            error,
            hits: Default::default(),
            wheel: 0.0,
            defaults: Default::default(),
            backgrounds: backgrounds(),
            sys: Default::default(),
            note: Default::default(),
            sub: None,
            suggest: String::new(),
            copied: None,
        }
    }

    /// Waiting for a key combination (the shortcut editor): every key comes here.
    pub fn capturing(&self) -> bool {
        matches!(self.sub, Some(Sub::Keys { capture: true, .. }))
    }

    pub fn open_sub(&mut self, name: &str, modkey: crate::state::ModKey) {
        if let Some(kind) = crate::syspage::Kind::from_name(name) {
            self.sub = Some(Sub::Sys { sel: 0, page: crate::syspage::open(kind), input: None });
            return;
        }
        self.sub = Some(match name {
            "keys" => Sub::Keys { sel: 0, rows: crate::shortcuts::rows(&self.doc, modkey), capture: false, pending: None },
            "account" => {
                let page = crate::account::Shared::default();
                crate::account::load(page.clone());
                Sub::Account { sel: 0, page, input: None, parts: Vec::new() }
            }
            "rules" => Sub::Rules { sel: 0, rows: self.rule_rows(), input: None },
            "printers" => {
                let q = crate::printers::SharedQueue::default();
                crate::printers::refresh(q.clone());
                Sub::Printers { sel: 0, q, adding: None }
            }
            _ => Sub::Autostart {
                sel: 0,
                rows: self.auto_rows(),
                input: None,
                xdg: self.get("general.xdg_autostart").and_then(|v| v.as_str()).unwrap_or("off").to_string(),
            },
        });
    }

    fn auto_rows(&self) -> Vec<AutoRow> {
        let mut rows: Vec<AutoRow> = Vec::new();
        if let Some(a) = self.doc.get("autostart").and_then(|a| a.as_array()) {
            rows.extend(a.iter().enumerate().filter_map(|(i, v)| Some(AutoRow::Cmd(i, v.as_str()?.to_string()))));
        }
        rows.extend(crate::autostart::entries().into_iter().map(AutoRow::Xdg));
        rows
    }

    /// The [[rule]] tables as rules (one that does not parse shows empty).
    fn rule_rows(&self) -> Vec<crate::config::Rule> {
        let Some(a) = self.doc.get("rule").and_then(|a| a.as_array_of_tables()) else { return Vec::new() };
        a.iter().map(|t| toml::from_str(&t.to_string()).unwrap_or_default()).collect()
    }

    /// Change rule `i`'s `key` (None removes it); a new rule when `i` is past the end.
    fn set_rule(&mut self, i: usize, key: &str, v: Option<toml_edit::Item>) {
        if self.doc.get("rule").and_then(|a| a.as_array_of_tables()).is_none() {
            self.doc.insert("rule", toml_edit::Item::ArrayOfTables(toml_edit::ArrayOfTables::new()));
        }
        let Some(a) = self.doc["rule"].as_array_of_tables_mut() else { return };
        if i >= a.len() {
            a.push(toml_edit::Table::new());
        }
        let Some(t) = a.get_mut(i.min(a.len() - 1)) else { return };
        match v {
            Some(v) => {
                t.insert(key, v);
            }
            None => {
                t.remove(key);
            }
        }
    }

    fn refresh_rules(&mut self, sel: Option<usize>) {
        let rows = self.rule_rows();
        if let Some(Sub::Rules { rows: r, sel: s, .. }) = self.sub.as_mut() {
            *s = sel.unwrap_or(*s).min(rows.len().saturating_sub(1));
            *r = rows;
        }
    }

    fn autostart_array(&mut self) -> &mut toml_edit::Array {
        if self.doc.get("autostart").and_then(|a| a.as_array()).is_none() {
            // a top-level key must come before the tables
            self.doc.insert("autostart", value(toml_edit::Array::new()));
            if let Some(mut k) = self.doc.as_table_mut().key_mut("autostart") {
                k.leaf_decor_mut().set_prefix("");
            }
            self.doc.as_table_mut().sort_values_by(|a, _, b, _| (a.get() != "autostart").cmp(&(b.get() != "autostart")));
        }
        self.doc["autostart"].as_array_mut().expect("an array")
    }

    /// A key in a list. Returns true when config.toml changed.
    fn sub_key(&mut self, sym: smithay::input::keyboard::Keysym, ch: Option<char>, combo: Option<&str>, modkey: crate::state::ModKey) -> bool {
        use smithay::input::keyboard::Keysym as K;
        let Some(sub) = self.sub.as_mut() else { return false };
        let n = sub.len();
        match sub {
            Sub::Keys { sel, rows, capture, pending } => {
                if *capture {
                    match (sym, combo) {
                        (K::Escape, _) => *capture = false,
                        (_, Some(c)) => {
                            *capture = false;
                            if c == rows[*sel].keys {
                                return false;
                            }
                            match crate::shortcuts::conflict(rows, c, *sel, modkey) {
                                Some(other) => *pending = Some(format!("{c}\t{}", other.what)),
                                None => {
                                    crate::shortcuts::assign(&mut self.doc, rows, *sel, c, modkey);
                                    *rows = crate::shortcuts::rows(&self.doc, modkey);
                                    return true;
                                }
                            }
                        }
                        _ => {}
                    }
                    return false;
                }
                if let Some(p) = pending.take() {
                    if matches!(sym, K::Return | K::KP_Enter) {
                        let keys = p.split('\t').next().unwrap_or("").to_string();
                        crate::shortcuts::assign(&mut self.doc, rows, *sel, &keys, modkey);
                        *rows = crate::shortcuts::rows(&self.doc, modkey);
                        return true;
                    }
                    return false;
                }
                match sym {
                    K::Escape | K::q => self.sub = None,
                    K::Up | K::k => *sel = (*sel + n.max(1) - 1) % n.max(1),
                    K::Down | K::j => *sel = (*sel + 1) % n.max(1),
                    K::Page_Up => *sel = sel.saturating_sub(10),
                    K::Page_Down => *sel = (*sel + 10).min(n.saturating_sub(1)),
                    K::Return | K::KP_Enter | K::space if n > 0 => *capture = true,
                    K::d | K::Delete if n > 0 => {
                        crate::shortcuts::remove(&mut self.doc, rows, *sel);
                        *rows = crate::shortcuts::rows(&self.doc, modkey);
                        *sel = (*sel).min(rows.len().saturating_sub(1));
                        return true;
                    }
                    K::r => {
                        crate::shortcuts::reset_freed(&mut self.doc);
                        *rows = crate::shortcuts::rows(&self.doc, modkey);
                        return true;
                    }
                    _ => {}
                }
                false
            }
            Sub::Sys { sel, page, input } => {
                if let Some(q) = input.as_mut() {
                    match sym {
                        K::Escape => *input = None,
                        K::BackSpace => {
                            q.text.pop();
                        }
                        K::Tab if q.path => q.text = crate::editor::complete_path(&q.text),
                        K::Return | K::KP_Enter => {
                            let q = input.take().expect("a question");
                            *input = crate::syspage::submit(page, q);
                        }
                        _ => {
                            if let Some(c) = ch.filter(|c| !c.is_control()) {
                                q.text.push(c);
                            }
                        }
                    }
                    return false;
                }
                *sel = (*sel).min(n.saturating_sub(1));
                match sym {
                    K::Escape | K::q => self.sub = None,
                    K::Up | K::k => *sel = (*sel + n.max(1) - 1) % n.max(1),
                    K::Down | K::j => *sel = (*sel + 1) % n.max(1),
                    _ => *input = crate::syspage::key(page, *sel, sym, ch),
                }
                false
            }
            Sub::Account { sel, page, input, parts } => {
                use crate::account::apply;
                let Some(text) = input.as_mut() else {
                    match sym {
                        K::Escape | K::q => self.sub = None,
                        K::Up | K::k => *sel = (*sel + 3) % 4,
                        K::Down | K::j => *sel = (*sel + 1) % 4,
                        // login screen: automatic login on/off, through pkexec nandm
                        K::Return | K::KP_Enter | K::space if *sel == 3 => {
                            let (me, on) = {
                                let g = page.lock().unwrap();
                                (g.info.user.clone(), g.info.autologin.as_deref() == Some(g.info.user.as_str()))
                            };
                            if !me.is_empty() && !page.lock().unwrap().busy {
                                let done = if on { "automatic login off" } else { "automatic login on" };
                                apply(page.clone(), done, move || crate::account::set_autologin(!on));
                            }
                        }
                        K::Return | K::KP_Enter | K::space => {
                            parts.clear();
                            page.lock().unwrap().msg = None;
                            *input = Some(match *sel {
                                0 => page.lock().unwrap().info.real.clone(),
                                2 => "~/Pictures/".into(),
                                _ => String::new(),
                            });
                        }
                        _ => {}
                    }
                    return false;
                };
                match sym {
                    K::Escape => {
                        *input = None;
                        parts.clear();
                    }
                    K::BackSpace => {
                        text.pop();
                    }
                    K::Tab if *sel == 2 => *text = crate::editor::complete_path(text),
                    K::Return | K::KP_Enter => {
                        let t = std::mem::take(text);
                        let user = page.lock().unwrap().info.user.clone();
                        match *sel {
                            0 => {
                                *input = None;
                                apply(page.clone(), "name changed", move || crate::account::set_real_name(&user, t.trim()));
                            }
                            1 => {
                                parts.push(t);
                                if parts.len() < 3 {
                                    return false;
                                }
                                *input = None;
                                let p = std::mem::take(parts);
                                if p[1] != p[2] {
                                    page.lock().unwrap().msg = Some((crate::i18n::t("the new passwords differ").into(), true));
                                } else if p[1].is_empty() {
                                    page.lock().unwrap().msg = Some((crate::i18n::t("the new password is empty").into(), true));
                                } else {
                                    apply(page.clone(), "password changed", move || crate::account::change_password(&p[0], &p[1]));
                                }
                            }
                            _ => {
                                *input = None;
                                let path = std::path::PathBuf::from(crate::config::expand(t.trim()));
                                apply(page.clone(), "picture set", move || crate::account::set_picture(&user, &path).map(|_| ()));
                            }
                        }
                    }
                    _ => {
                        if let Some(c) = ch.filter(|c| !c.is_control()) {
                            text.push(c);
                        }
                    }
                }
                false
            }
            Sub::Printers { sel, q, adding } => {
                use crate::printers::{run, scan};
                let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<String>>();
                if let Some(pick) = adding.as_mut() {
                    match sym {
                        K::Escape | K::q => *adding = None,
                        K::Up | K::k => *pick = pick.saturating_sub(1),
                        K::Down | K::j => *pick = (*pick + 1).min(n.saturating_sub(1)),
                        K::Return | K::KP_Enter => {
                            let dev = q.lock().unwrap().devices.as_ref().and_then(|d| d.get(*pick).cloned());
                            if let Some(d) = dev {
                                let name = crate::printers::name_for(&d.uri);
                                // driverless (IPP Everywhere) over IPP: what most printers since 2013
                                // speak; others get the generic PostScript driver
                                let model = crate::printers::model_for(&d.uri);
                                run(q.clone(), s(&["lpadmin", "-p", &name, "-E", "-v", &d.uri, "-m", model]), true, "printer added");
                                *adding = None;
                            }
                        }
                        _ => {}
                    }
                    return false;
                }
                let (printer, job) = {
                    let g = q.lock().unwrap();
                    let np = g.printers.len();
                    (g.printers.get(*sel).cloned(), if *sel >= np { g.jobs.get(*sel - np).cloned() } else { None })
                };
                match (sym, ch) {
                    (K::Escape, _) | (_, Some('q')) => self.sub = None,
                    (K::Up, _) | (_, Some('k')) => *sel = (*sel + n.max(1) - 1) % n.max(1),
                    (K::Down, _) | (_, Some('j')) => *sel = (*sel + 1) % n.max(1),
                    (K::Return | K::KP_Enter | K::space, _) => {
                        if let Some(p) = printer {
                            run(q.clone(), s(&["lpoptions", "-d", &p.name]), false, "default printer set");
                        }
                    }
                    (_, Some('t')) => {
                        if let Some(p) = printer {
                            let page = ["/usr/share/cups/data/testprint", "/usr/share/cups/data/default-testpage.pdf"]
                                .into_iter()
                                .find(|f| std::path::Path::new(f).exists());
                            match page {
                                Some(f) => run(q.clone(), s(&["lp", "-d", &p.name, f]), false, "test page sent"),
                                None => q.lock().unwrap().note = Some((crate::i18n::t("no test page found").into(), true)),
                            }
                        }
                    }
                    (_, Some('e')) => {
                        if let Some(p) = printer {
                            run(q.clone(), s(&["cupsenable", &p.name]), true, "printer resumed");
                        }
                    }
                    (K::Delete, _) | (_, Some('d')) => {
                        if let Some(j) = job {
                            run(q.clone(), s(&["cancel", &j.id]), true, "job cancelled");
                        } else if let Some(p) = printer {
                            run(q.clone(), s(&["lpadmin", "-x", &p.name]), true, "printer removed");
                            *sel = sel.saturating_sub(1);
                        }
                    }
                    (_, Some('a')) => {
                        scan(q.clone());
                        *adding = Some(0);
                    }
                    (_, Some('r')) => crate::printers::refresh(q.clone()),
                    _ => {}
                }
                false
            }
            Sub::Rules { sel, rows, input } => {
                let i = *sel;
                if let Some((field, text)) = input.as_mut() {
                    match sym {
                        K::Escape => *input = None,
                        K::Return | K::KP_Enter => {
                            let (field, text) = (*field, text.trim().to_string());
                            *input = None;
                            match field {
                                RuleField::New if !text.is_empty() => {
                                    let n = rows.len();
                                    self.set_rule(n, "app_id", Some(value(text)));
                                    self.refresh_rules(Some(n));
                                }
                                RuleField::App if !text.is_empty() => {
                                    self.set_rule(i, "app_id", Some(value(text)));
                                    self.refresh_rules(None);
                                }
                                RuleField::Title => {
                                    self.set_rule(i, "title", (!text.is_empty()).then(|| value(text)));
                                    self.refresh_rules(None);
                                }
                                RuleField::Size => {
                                    if !text.is_empty() && crate::config::parse_size(&text).is_none() {
                                        self.error = Some(crate::i18n::t("size is columns x rows, like 100x30").into());
                                        return false;
                                    }
                                    self.set_rule(i, "size", (!text.is_empty()).then(|| value(text)));
                                    self.refresh_rules(None);
                                }
                                _ => return false,
                            }
                            return true;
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
                    return false;
                }
                let rule = rows.get(i).cloned();
                match (sym, ch) {
                    (K::Escape | K::q, _) => self.sub = None,
                    (K::Up | K::k, _) => *sel = (i + n.max(1) - 1) % n.max(1),
                    (K::Down | K::j, _) => *sel = (i + 1) % n.max(1),
                    (_, Some('a' | 'n' | '+')) => *input = Some((RuleField::New, self.suggest.clone())),
                    (_, Some('e')) if rule.is_some() => *input = Some((RuleField::App, rule.and_then(|r| r.app_id).unwrap_or_default())),
                    (_, Some('t')) if rule.is_some() => *input = Some((RuleField::Title, rule.and_then(|r| r.title).unwrap_or_default())),
                    (_, Some('z')) if rule.is_some() => *input = Some((RuleField::Size, rule.and_then(|r| r.size).unwrap_or_default())),
                    (_, Some(c @ '0'..='9')) if rule.is_some() => {
                        let ws = c.to_digit(10).unwrap_or(0) as i64;
                        self.set_rule(i, "workspace", (ws > 0).then(|| value(ws)));
                        self.refresh_rules(None);
                        return true;
                    }
                    (_, Some(c @ ('f' | 'F' | 's'))) if rule.is_some() => {
                        let r = rule.unwrap_or_default();
                        let (key, now) = match c {
                            'f' => ("float", r.float),
                            'F' => ("fullscreen", r.fullscreen),
                            _ => ("sticky", r.sticky),
                        };
                        let next = now != Some(true);
                        self.set_rule(i, key, next.then(|| value(true)));
                        self.refresh_rules(None);
                        return true;
                    }
                    (K::Delete, _) | (_, Some('d')) if rule.is_some() => {
                        if let Some(a) = self.doc.get_mut("rule").and_then(|a| a.as_array_of_tables_mut()) {
                            a.remove(i);
                            if a.is_empty() {
                                self.doc.remove("rule");
                            }
                        }
                        self.refresh_rules(None);
                        return true;
                    }
                    _ => {}
                }
                false
            }
            Sub::Autostart { sel, rows, input, .. } => {
                if let Some(text) = input.as_mut() {
                    match sym {
                        K::Escape => *input = None,
                        K::Return | K::KP_Enter => {
                            let cmd = text.trim().to_string();
                            *input = None;
                            if !cmd.is_empty() {
                                self.autostart_array().push(cmd);
                                let rows = self.auto_rows();
                                if let Some(Sub::Autostart { rows: r, sel, .. }) = self.sub.as_mut() {
                                    *sel = rows.iter().filter(|r| matches!(r, AutoRow::Cmd(..))).count().saturating_sub(1);
                                    *r = rows;
                                }
                                return true;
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
                    return false;
                }
                match sym {
                    K::Escape | K::q => self.sub = None,
                    K::Up | K::k => *sel = (*sel + n.max(1) - 1) % n.max(1),
                    K::Down | K::j => *sel = (*sel + 1) % n.max(1),
                    K::a | K::n | K::plus => *input = Some(String::new()),
                    K::Return | K::KP_Enter | K::space | K::Left | K::Right if n > 0 => {
                        if let AutoRow::Xdg(e) = &mut rows[*sel] {
                            match crate::autostart::set_enabled(e, !e.enabled) {
                                Ok(()) => e.enabled = !e.enabled,
                                Err(err) => self.error = Some(err),
                            }
                        }
                    }
                    K::d | K::Delete if n > 0 => {
                        if let AutoRow::Cmd(i, _) = rows[*sel] {
                            self.autostart_array().remove(i);
                            let rows = self.auto_rows();
                            if let Some(Sub::Autostart { rows: r, sel, .. }) = self.sub.as_mut() {
                                *sel = (*sel).min(rows.len().saturating_sub(1));
                                *r = rows;
                            }
                            return true;
                        }
                    }
                    _ => {}
                }
                false
            }
        }
    }

    /// An error to show: the file's or a system command's.
    pub fn problem(&self) -> Option<String> {
        self.error.clone().or_else(|| self.note.lock().unwrap().clone())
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
            Kind::Open(_) | Kind::Sub(_) => "open  >".into(),
            Kind::Do(_) if self.copied.is_some_and(|t| t.elapsed().as_secs() < 5) => "copied to the clipboard".into(),
            Kind::Do(_) => "copy  >".into(),
            Kind::Live(_) | Kind::Info(_) => String::new(),
            Kind::App(c) => match self.defaults.lock().unwrap().as_ref().map(|d| d[c].clone()) {
                None => "looking...".into(),
                Some(ch) if ch.apps.is_empty() => "no apps".into(),
                Some(ch) => ch.current.map(|k| ch.apps[k].name.clone()).unwrap_or_else(|| "not set".into()),
            },
            Kind::Background => {
                let b = v.and_then(|v| v.as_str()).unwrap_or("dots");
                if b == "dots" || b == "brain" { b.into() } else { std::path::Path::new(b).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or(b.into()) }
            }
            Kind::Sys(n) => self.sys.lock().unwrap().get(n).cloned().unwrap_or_else(|| "...".into()),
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
            Kind::Open(_) | Kind::Live(_) | Kind::Info(_) | Kind::Sub(_) | Kind::Do(_) => return false,
            Kind::App(c) => {
                let mut guard = self.defaults.lock().unwrap();
                let Some(ch) = guard.as_mut().map(|d| &mut d[c]) else { return false };
                if ch.apps.is_empty() {
                    return false;
                }
                let n = ch.apps.len() as i64;
                let next = match ch.current {
                    Some(k) => (k as i64 + dir).rem_euclid(n) as usize,
                    None => if dir > 0 { 0 } else { n as usize - 1 },
                };
                match crate::defaults::set(c, &ch.apps[next].id) {
                    Ok(()) => ch.current = Some(next),
                    Err(e) => {
                        drop(guard);
                        self.error = Some(e);
                    }
                }
                return false;
            }
            Kind::Background => {
                let now = cur.and_then(|v| v.as_str().map(String::from)).unwrap_or("dots".into());
                let at = self.backgrounds.iter().position(|x| *x == now).map(|k| k as i64).unwrap_or(if dir > 0 { -1 } else { 0 });
                let next = (at + dir).rem_euclid(self.backgrounds.len() as i64) as usize;
                let b = self.backgrounds[next].clone();
                if b == "dots" {
                    self.remove(i.key);
                } else {
                    self.set(i.key, value(b));
                }
            }
            Kind::Sys("ntp") => {
                let on = self.sys.lock().unwrap().get("ntp").is_some_and(|v| v == "on");
                self.sys.lock().unwrap().insert("ntp", if on { "off" } else { "on" }.into());
                sys_run(vec!["timedatectl".into(), "set-ntp".into(), (!on).to_string()], self.note.clone());
                return false;
            }
            Kind::Sys(n) => {
                self.input = Some(self.sys.lock().unwrap().get(n).cloned().unwrap_or_default());
                return false;
            }
        }
        true
    }

    /// Enter on a text item: store it (empty removes the key).
    pub fn commit_text(&mut self) -> bool {
        let Some(text) = self.input.take() else { return false };
        let key = ITEMS[self.sel].key;
        let t = text.trim();
        if let Kind::Sys(n) = ITEMS[self.sel].kind {
            let cmd: Vec<String> = match n {
                "timezone" => {
                    let known = !t.contains("..") && std::path::Path::new("/usr/share/zoneinfo").join(t).is_file();
                    if !known {
                        self.error = Some(crate::i18n::tf("unknown time zone: {}", &[t]));
                        return false;
                    }
                    vec!["timedatectl".into(), "set-timezone".into(), t.into()]
                }
                _ => {
                    if t.is_empty() || t.contains(char::is_whitespace) {
                        return false;
                    }
                    vec!["localectl".into(), "set-locale".into(), format!("LANG={t}")]
                }
            };
            self.error = None;
            self.sys.lock().unwrap().insert(n, t.to_string());
            sys_run(cmd, self.note.clone());
            return false;
        }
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
        if s.sub.is_some() {
            // a list: a click on a row picks it; outside the panel closes
            if !hits.first().is_some_and(|h| inside(&h.0)) {
                self.settings = None;
            } else if let Some(&(_, i, _)) = hits.iter().skip(1).find(|h| inside(&h.0)) {
                if let Some(sub) = self.settings.as_mut().and_then(|s| s.sub.as_mut()) {
                    *sub.sel() = i;
                }
            }
            return true;
        }
        match hits.iter().skip(1).find(|h| inside(&h.0)) {
            Some(&(_, item, on_value)) => {
                if let Some(s) = self.settings.as_mut() {
                    s.input = None;
                    s.sel = item;
                }
                if on_value {
                    self.settings_key(if button == 0x111 { K::Left } else { K::Right }, None, None);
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
            if let Some(sub) = s.sub.as_mut() {
                let n = sub.len();
                let sel = sub.sel();
                *sel = if down { (*sel + 1).min(n.saturating_sub(1)) } else { sel.saturating_sub(1) };
                continue;
            }
            s.sel = if down { (s.sel + 1).min(ITEMS.len() - 1) } else { s.sel.saturating_sub(1) };
        }
        true
    }

    pub fn settings_key(&mut self, sym: smithay::input::keyboard::Keysym, ch: Option<char>, combo: Option<String>) {
        use smithay::input::keyboard::Keysym as K;
        let modkey = self.config.modkey;
        let suggest = self.ws().focused().map(crate::state::window_app_id).unwrap_or_default();
        let Some(s) = self.settings.as_mut() else { return };
        s.suggest = suggest;
        if s.sub.is_some() {
            if s.sub_key(sym, ch, combo.as_deref(), modkey) {
                s.save();
            }
            return;
        }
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
            (Kind::Do("report"), Some(_)) => {
                s.copied = Some(std::time::Instant::now());
                let text = self.system_report();
                self.set_clipboard(text);
                return;
            }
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
            K::Return | K::KP_Enter | K::space | K::Right | K::l if matches!(ITEMS[s.sel].kind, Kind::Sub(_)) => {
                let Kind::Sub(name) = ITEMS[s.sel].kind else { return };
                s.open_sub(name, modkey);
                return;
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

/// Set one whole number in config.toml (comments kept).
pub fn set_int(key: &str, v: i64) -> Result<(), String> {
    let mut s = Settings::open();
    if let Some(e) = s.error.take() {
        return Err(e);
    }
    s.set(key, value(v));
    s.save();
    s.error.map_or(Ok(()), Err)
}

/// Set one value in config.toml (comments kept); the live reload applies it.
pub fn set_value(key: &str, v: &str) -> Result<(), String> {
    let mut s = Settings::open();
    if let Some(e) = s.error.take() {
        return Err(e);
    }
    s.set(key, value(v));
    s.save();
    s.error.map_or(Ok(()), Err)
}

/// Set one true/false value in config.toml, as `set_value`.
pub fn set_bool(key: &str, v: bool) -> Result<(), String> {
    let mut s = Settings::open();
    if let Some(e) = s.error.take() {
        return Err(e);
    }
    s.set(key, value(v));
    s.save();
    s.error.map_or(Ok(()), Err)
}

/// Background choices: the two built-in ones, then pictures in the usual places.
fn backgrounds() -> Vec<String> {
    use std::path::{Path, PathBuf};
    fn walk(dir: &Path, depth: u32, home: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if out.len() >= 202 {
                return;
            }
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if p.is_dir() {
                if depth > 0 {
                    walk(&p, depth - 1, home, out);
                }
            } else if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") {
                let shown = match p.strip_prefix(home) {
                    Ok(rel) => format!("~/{}", rel.display()),
                    Err(_) => p.display().to_string(),
                };
                if !out.contains(&shown) {
                    out.push(shown);
                }
            }
        }
    }
    let mut out = vec!["dots".to_string(), "brain".to_string()];
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    for (d, depth) in [(home.join("Pictures/Wallpapers"), 1), (home.join("Pictures"), 0), (home.join(".local/share/backgrounds"), 1), ("/usr/share/backgrounds".into(), 1)] {
        walk(&d, depth, &home, &mut out);
    }
    out
}

/// Time zone and language from files, automatic time from timedatectl (on a thread).
fn sys_read(into: Arc<Mutex<HashMap<&'static str, String>>>) {
    let tz = std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| p.to_string_lossy().split_once("zoneinfo/").map(|x| x.1.to_string()))
        .unwrap_or_else(|| std::env::var("TZ").unwrap_or_else(|_| "UTC".into()));
    let lang = std::fs::read_to_string("/etc/locale.conf")
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("LANG=").map(|v| v.trim_matches('"').to_string())))
        .or_else(|| std::env::var("LANG").ok())
        .unwrap_or_else(|| "C".into());
    {
        let mut m = into.lock().unwrap();
        m.insert("timezone", tz);
        m.insert("locale", lang);
    }
    std::thread::spawn(move || {
        let out = std::process::Command::new("timedatectl").args(["show", "-p", "NTP", "--value"]).stdin(std::process::Stdio::null()).output();
        let v = match out {
            Ok(o) if o.status.success() => if String::from_utf8_lossy(&o.stdout).trim() == "yes" { "on" } else { "off" },
            _ => "needs systemd",
        };
        into.lock().unwrap().insert("ntp", v.into());
    });
}

/// Run a system command on a thread (it may wait for a polkit password,
/// which the compositor draws, so it must not block); its error lands in `note`.
fn sys_run(cmd: Vec<String>, note: Arc<Mutex<Option<String>>>) {
    *note.lock().unwrap() = None;
    std::thread::spawn(move || {
        let out = std::process::Command::new(&cmd[0]).args(&cmd[1..]).stdin(std::process::Stdio::null()).output();
        let err = match out {
            Ok(o) if o.status.success() => None,
            Ok(o) => Some(String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("failed").to_string()),
            Err(e) => Some(format!("{}: {e}", cmd[0])),
        };
        *note.lock().unwrap() = err;
    });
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
            "version" => format!("{} (smithay {})", env!("CARGO_PKG_VERSION"), crate::about::smithay_version()),
            "host" => st.user_host.clone(),
            "kernel" => st.kernel.clone(),
            "cpu" => cpu_name(),
            "memory" => format!("{} of {} used", crate::stats::human(st.mem_used), crate::stats::human(st.mem_total)),
            "disk" => format!("{} of {} used", crate::stats::human(st.disk_used), crate::stats::human(st.disk_total)),
            "uptime" => crate::stats::uptime(st.uptime_s),
            "config" => crate::config::path().display().to_string(),
            "session" => crate::about::session(),
            "os" | "machine" | "gpu" => match crate::about::get() {
                None => "...".into(),
                Some(f) if name == "os" => f.os.clone(),
                Some(f) if name == "machine" => f.machine.clone(),
                Some(f) if f.gpus.is_empty() => "?".into(),
                Some(f) => f.gpus.join(", "),
            },
            _ => String::new(),
        }
    }

    /// The text "copy system report" puts on the clipboard.
    pub fn system_report(&self) -> String {
        let screens: Vec<String> = self
            .screens
            .iter()
            .map(|s| {
                let mode = s.output.current_mode().map(|m| format!("{}x{}@{}", m.size.w, m.size.h, (m.refresh as f64 / 1000.0).round())).unwrap_or_default();
                format!("{} {mode} scale {}", s.output.name(), s.scale)
            })
            .collect();
        crate::about::report(&self.stats, &cpu_name(), &screens)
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
        let mut s = Settings::from_doc("# mine\n[touchpad]\ntap = true # keep\n".parse().unwrap(), None);
        s.sel = tap;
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

    #[test]
    fn autostart_goes_before_the_tables() {
        let mut s = Settings::from_doc("# top\n[general]\ngap = 2\n".parse().unwrap(), None);
        s.autostart_array().push("syncthing");
        let out = s.doc.to_string();
        assert!(out.starts_with("autostart = [\"syncthing\"]"), "{out}");
        assert!(out.contains("[general]\ngap = 2"));
        let back: crate::config::File = toml::from_str(&out).unwrap();
        assert_eq!(back.autostart, vec!["syncthing".to_string()]);
    }
}
