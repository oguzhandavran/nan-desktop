//! Small system helpers: users, hostname, remembered login.

use std::fs;

/// Human users: uid 1000..60000 with a real login shell.
pub fn users() -> Vec<String> {
    let Ok(text) = fs::read_to_string("/etc/passwd") else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            if f.len() < 7 {
                return None;
            }
            let uid: u32 = f[2].parse().ok()?;
            let shell = f[6];
            ((1000..60000).contains(&uid)
                && !shell.ends_with("nologin")
                && !shell.ends_with("false"))
            .then(|| f[0].to_string())
        })
        .collect()
}

/// Full names from the GECOS field ("Ali Veli,,," → "Ali Veli"), as
/// NaNDE's account settings (or chfn, or AccountsService) set them.
pub fn real_names() -> std::collections::HashMap<String, String> {
    let text = fs::read_to_string("/etc/passwd").unwrap_or_default();
    parse_real_names(&text)
}

fn parse_real_names(text: &str) -> std::collections::HashMap<String, String> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let name = f.get(4)?.split(',').next()?.trim();
            (!name.is_empty() && name != f[0]).then(|| (f[0].to_string(), name.to_string()))
        })
        .collect()
}

pub fn hostname() -> String {
    fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "nan".into())
}

/// What the greeter remembers: last user and session, the keyboard layout
/// and language picked for the session, and the accessibility toggles.
/// The directory must be writable by the greeter user:
///   install -d -o greeter -g greeter /var/cache/nandm
const CACHE_DIR: &str = "/var/cache/nandm";

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub user: Option<String>,
    pub session: Option<String>,
    /// "" or missing: the system's own setting
    pub layout: Option<String>,
    pub lang: Option<String>,
    pub high_contrast: bool,
    pub large_text: bool,
}

/// The seat this greeter runs on (logind sets XDG_SEAT for greetd's
/// greeter session). None for seat0 or when unknown.
pub fn seat() -> Option<String> {
    std::env::var("XDG_SEAT").ok().filter(|s| valid_seat(s) && s != "seat0")
}

fn valid_seat(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// /var/cache/nandm/state, or state-<seat> on other seats, so each seat
/// remembers its own last user.
pub fn state_path(seat: Option<&str>) -> String {
    match seat.filter(|s| valid_seat(s) && *s != "seat0") {
        Some(s) => format!("{CACHE_DIR}/state-{s}"),
        None => format!("{CACHE_DIR}/state"),
    }
}

pub fn parse_state(text: &str) -> State {
    let mut r = State::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        let some = (!v.is_empty()).then(|| v.to_string());
        match k.trim() {
            "user" => r.user = some,
            "session" => r.session = some,
            "layout" => r.layout = some,
            "lang" => r.lang = some,
            "high_contrast" => r.high_contrast = v == "1",
            "large_text" => r.large_text = v == "1",
            _ => {}
        }
    }
    r
}

pub fn format_state(s: &State) -> String {
    let o = |v: &Option<String>| v.clone().unwrap_or_default().replace('\n', "");
    format!(
        "user={}\nsession={}\nlayout={}\nlang={}\nhigh_contrast={}\nlarge_text={}\n",
        o(&s.user),
        o(&s.session),
        o(&s.layout),
        o(&s.lang),
        s.high_contrast as u8,
        s.large_text as u8
    )
}

pub fn load_state(path: &str) -> State {
    fs::read_to_string(path).map(|t| parse_state(&t)).unwrap_or_default()
}

pub fn save_state(path: &str, s: &State) {
    // best effort: a missing cache dir must never block login
    let _ = fs::write(path, format_state(s));
}

/// Caps Lock is on (any keyboard's capslock LED).
pub fn caps_lock() -> bool {
    let Ok(dir) = std::fs::read_dir("/sys/class/leds") else { return false };
    dir.flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with("::capslock"))
        .any(|e| std::fs::read_to_string(e.path().join("brightness")).is_ok_and(|b| b.trim() != "0"))
}

/// The console keymap ("trq"), from /etc/vconsole.conf.
pub fn keymap() -> Option<String> {
    let conf = std::fs::read_to_string("/etc/vconsole.conf").ok()?;
    conf.lines().find_map(|l| l.strip_prefix("KEYMAP=")).map(|v| v.trim_matches('"').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_names() {
        let m = parse_real_names("ali:x:1000:1000:Ali Veli,,,:/home/ali:/bin/bash\nbob:x:1001:1001::/home/bob:/bin/sh\nroot:x:0:0:root:/root:/bin/bash\n");
        assert_eq!(m.get("ali").map(String::as_str), Some("Ali Veli"));
        assert!(!m.contains_key("bob"));
        assert!(!m.contains_key("root"));
    }

    #[test]
    fn state_round_trip() {
        let s = State {
            user: Some("ali".into()),
            session: Some("nande".into()),
            layout: Some("tr(f)".into()),
            lang: None,
            high_contrast: true,
            large_text: false,
        };
        assert_eq!(parse_state(&format_state(&s)), s);
        // the old two-line file still reads
        let old = parse_state("user=ali\nsession=nande\n");
        assert_eq!(old.user.as_deref(), Some("ali"));
        assert!(!old.high_contrast);
    }

    #[test]
    fn seat_paths() {
        assert_eq!(state_path(None), "/var/cache/nandm/state");
        assert_eq!(state_path(Some("seat0")), "/var/cache/nandm/state");
        assert_eq!(state_path(Some("seat1")), "/var/cache/nandm/state-seat1");
        assert_eq!(state_path(Some("../x")), "/var/cache/nandm/state");
    }
}
