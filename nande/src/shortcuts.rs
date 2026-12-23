//! The shortcut editor (settings > keyboard > shortcuts): every key NaNDE
//! answers, the built-in ones and config.toml's [[bind]] entries, with a way
//! to press a new combination for one and a warning when it is taken.
//! A changed default is written as two [[bind]] entries: the new keys with
//! the action, and the old keys with action = "none".

use smithay::input::keyboard::{xkb, Keysym, ModifiersState};
use toml_edit::{value, ArrayOfTables, DocumentMut, Item, Table};

use crate::config::BindFile;
use crate::state::ModKey;

/// The built-in keys that have an action name (see binding() in input.rs).
pub const DEFAULTS: &[(&str, &str)] = &[
    ("mod+Return", "terminal"),
    ("mod+d", "launcher"),
    ("mod+q", "close"),
    ("mod+j", "focus_next"),
    ("mod+k", "focus_prev"),
    ("mod+shift+j", "swap_next"),
    ("mod+shift+k", "swap_prev"),
    ("mod+space", "promote"),
    ("mod+shift+l", "grow"),
    ("mod+shift+h", "shrink"),
    ("mod+Tab", "cycle_layout"),
    ("mod+shift+space", "layout_next"),
    ("mod+f", "float"),
    ("mod+shift+f", "fullscreen"),
    ("mod+t", "monocle"),
    ("mod+m", "minimize"),
    ("mod+shift+m", "restore"),
    ("mod+grave", "scratchpad"),
    ("mod+u", "focus_urgent"),
    ("mod+BackSpace", "workspace_back"),
    ("mod+comma", "master_less"),
    ("mod+period", "master_more"),
    ("mod+shift+s", "sticky"),
    ("mod+o", "next_screen"),
    ("mod+shift+o", "move_to_next_screen"),
    ("mod+g", "overview"),
    ("mod+a", "dashboard"),
    ("mod+c", "calendar"),
    ("mod+r", "reminders"),
    ("mod+shift+t", "kanban"),
    ("mod+y", "note"),
    ("mod+z", "clocks"),
    ("mod+shift+a", "drawer_left"),
    ("mod+shift+d", "drawer_right"),
    ("mod+w", "weather"),
    ("mod+i", "wifi"),
    ("mod+b", "bluetooth"),
    ("mod+v", "sound"),
    ("mod+n", "dismiss"),
    ("mod+shift+n", "notifications"),
    ("mod+shift+v", "clipboard"),
    ("mod+s", "settings"),
    ("mod+e", "files"),
    ("mod+p", "displays"),
    ("ctrl+shift+Escape", "tasks"),
    ("mod+shift+x", "color_picker"),
    ("mod+shift+b", "night_light"),
    ("mod+shift+c", "caffeine"),
    ("mod+equal", "font_bigger"),
    ("mod+minus", "font_smaller"),
    ("mod+0", "font_reset"),
    ("mod+ctrl+equal", "zoom_in"),
    ("mod+ctrl+minus", "zoom_out"),
    ("mod+ctrl+0", "zoom_reset"),
    ("mod+ctrl+c", "color_filter"),
    ("mod+ctrl+i", "invert_colors"),
    ("mod+ctrl+r", "speech"),
    ("mod+F6", "focus_regions"),
    ("Print", "screenshot_region"),
    ("shift+Print", "screenshot_window"),
    ("mod+Print", "screenshot"),
    ("ctrl+Print", "record"),
    ("mod+F1", "help"),
    ("mod+Escape", "lock"),
    ("mod+shift+p", "power"),
    ("mod+shift+r", "restart"),
    ("mod+shift+e", "quit"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub keys: String,
    /// an action name, or "run: <command>"
    pub what: String,
    /// from [[bind]] (index in the array), not built in
    pub user: Option<usize>,
}

/// (logo, alt, ctrl, shift, sym): what makes two key strings the same keys.
type Combo = (bool, bool, bool, bool, Keysym);

pub fn combo(keys: &str, modkey: ModKey) -> Option<Combo> {
    let b = crate::config::parse_bind(&BindFile { keys: keys.into(), exec: None, action: Some("none".into()) }, modkey).ok()?;
    Some((b.logo, b.alt, b.ctrl, b.shift, b.sym))
}

/// The key string for a key press: "mod+shift+x". None for a lone modifier.
pub fn name(modkey: ModKey, mods: &ModifiersState, sym: Keysym) -> Option<String> {
    let raw = sym.raw();
    // Shift_L .. Hyper_R, ISO level shifts
    if (0xffe1..=0xffee).contains(&raw) || (0xfe01..=0xfe13).contains(&raw) {
        return None;
    }
    let mut out = String::new();
    let (as_mod_logo, as_mod_alt) = match modkey {
        ModKey::Super => (mods.logo, false),
        ModKey::Alt => (false, mods.alt),
    };
    if as_mod_logo || as_mod_alt {
        out.push_str("mod+");
    }
    if mods.logo && !as_mod_logo {
        out.push_str("super+");
    }
    if mods.alt && !as_mod_alt {
        out.push_str("alt+");
    }
    if mods.ctrl {
        out.push_str("ctrl+");
    }
    if mods.shift {
        out.push_str("shift+");
    }
    // shift+b arrives as B: name the key, not the letter
    let base = xkb::keysym_from_name(&xkb::keysym_get_name(sym).to_lowercase(), xkb::KEYSYM_NO_FLAGS);
    let key = if base != Keysym::NoSymbol && sym.key_char().is_some_and(|c| c.is_alphabetic()) { base } else { sym };
    out.push_str(&xkb::keysym_get_name(key));
    Some(out)
}

/// config.toml's [[bind]] entries: (keys, action, exec).
fn user_binds(doc: &DocumentMut) -> Vec<(String, Option<String>, Option<String>)> {
    let Some(arr) = doc.get("bind").and_then(|b| b.as_array_of_tables()) else { return Vec::new() };
    arr.iter()
        .map(|t| {
            let s = |k: &str| t.get(k).and_then(|v| v.as_str()).map(String::from);
            (s("keys").unwrap_or_default(), s("action"), s("exec"))
        })
        .collect()
}

/// Every key in effect: [[bind]] entries first, then the defaults they leave.
pub fn rows(doc: &DocumentMut, modkey: ModKey) -> Vec<Row> {
    let user = user_binds(doc);
    let taken: Vec<Combo> = user.iter().filter_map(|(k, ..)| combo(k, modkey)).collect();
    let mut out = Vec::new();
    for (i, (keys, action, exec)) in user.iter().enumerate() {
        let what = match (action, exec) {
            (Some(a), _) if a == "none" => continue,
            (Some(a), _) => a.clone(),
            (None, Some(e)) => format!("run: {e}"),
            _ => continue,
        };
        out.push(Row { keys: keys.clone(), what, user: Some(i) });
    }
    for (keys, action) in DEFAULTS {
        if combo(keys, modkey).is_some_and(|c| taken.contains(&c)) {
            continue;
        }
        out.push(Row { keys: keys.to_string(), what: action.to_string(), user: None });
    }
    out
}

/// The row already on `keys`, other than `except`.
pub fn conflict<'a>(rows: &'a [Row], keys: &str, except: usize, modkey: ModKey) -> Option<&'a Row> {
    let c = combo(keys, modkey)?;
    rows.iter().enumerate().find(|(i, r)| *i != except && combo(&r.keys, modkey) == Some(c)).map(|(_, r)| r)
}

fn binds(doc: &mut DocumentMut) -> &mut ArrayOfTables {
    if doc.get("bind").and_then(|b| b.as_array_of_tables()).is_none() {
        doc.insert("bind", Item::ArrayOfTables(ArrayOfTables::new()));
    }
    doc["bind"].as_array_of_tables_mut().expect("array of tables")
}

fn push(doc: &mut DocumentMut, keys: &str, action: &str) {
    let mut t = Table::new();
    t.insert("keys", value(keys));
    t.insert("action", value(action));
    binds(doc).push(t);
}

/// Put `row` on `keys`. A [[bind]] entry that held `keys` goes.
pub fn assign(doc: &mut DocumentMut, rows: &[Row], at: usize, keys: &str, modkey: ModKey) {
    let row = rows[at].clone();
    let other = conflict(rows, keys, at, modkey).and_then(|r| r.user);
    match row.user {
        Some(i) => {
            binds(doc).get_mut(i).expect("bind").insert("keys", value(keys));
        }
        None => {
            push(doc, keys, &row.what);
            push(doc, &row.keys, "none");
        }
    }
    if let Some(i) = other {
        binds(doc).remove(i);
    }
}

/// d: a [[bind]] entry goes (a default comes back); a default key is freed.
pub fn remove(doc: &mut DocumentMut, rows: &[Row], at: usize) {
    match rows[at].user {
        Some(i) => binds(doc).remove(i),
        None => push(doc, &rows[at].keys, "none"),
    }
}

/// r: every [[bind]] with action = "none" goes: the defaults come back.
pub fn reset_freed(doc: &mut DocumentMut) {
    let b = binds(doc);
    b.retain(|t| t.get("action").and_then(|v| v.as_str()) != Some("none"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_built_in_keys() {
        for (keys, action) in DEFAULTS {
            let b = crate::config::parse_bind(&BindFile { keys: keys.to_string(), exec: None, action: Some(action.to_string()) }, ModKey::Super)
                .unwrap_or_else(|e| panic!("{e}"));
            let mods = ModifiersState { logo: b.logo, alt: b.alt, ctrl: b.ctrl, shift: b.shift, ..Default::default() };
            let built = crate::input::binding_for_test(ModKey::Super, &mods, b.sym);
            assert_eq!(format!("{built:?}"), format!("{:?}", b.action), "{keys} should be {action}");
        }
    }

    #[test]
    fn move_a_default_and_a_user_key() {
        let mut doc: DocumentMut = "[[bind]]\nkeys = \"mod+shift+t\"\nexec = \"foot\"\n".parse().unwrap();
        let r = rows(&doc, ModKey::Super);
        assert_eq!(r[0], Row { keys: "mod+shift+t".into(), what: "run: foot".into(), user: Some(0) });
        let term = r.iter().position(|x| x.what == "terminal").unwrap();
        // onto the user key: it is a conflict, and assigning drops the old entry
        assert_eq!(conflict(&r, "mod+shift+T", term, ModKey::Super).map(|x| x.what.as_str()), Some("run: foot"));
        assign(&mut doc, &r, term, "mod+shift+t", ModKey::Super);
        let r = rows(&doc, ModKey::Super);
        assert_eq!(r[0], Row { keys: "mod+shift+t".into(), what: "terminal".into(), user: Some(0) });
        assert!(!r.iter().any(|x| x.keys == "mod+Return"));
        reset_freed(&mut doc);
        assert!(rows(&doc, ModKey::Super).iter().any(|x| x.keys == "mod+Return" && x.what == "terminal"));
    }

    #[test]
    fn names_key_presses() {
        let m = ModifiersState { logo: true, shift: true, ..Default::default() };
        assert_eq!(name(ModKey::Super, &m, Keysym::B).as_deref(), Some("mod+shift+b"));
        assert_eq!(name(ModKey::Super, &m, Keysym::Shift_L), None);
        let a = ModifiersState { alt: true, ctrl: true, ..Default::default() };
        assert_eq!(name(ModKey::Super, &a, Keysym::t).as_deref(), Some("alt+ctrl+t"));
        assert_eq!(name(ModKey::Alt, &a, Keysym::Return).as_deref(), Some("mod+ctrl+Return"));
    }
}
