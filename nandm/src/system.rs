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

/// Last user + session. The directory must be writable by the greeter user:
///   install -d -o greeter -g greeter /var/cache/nandm
const CACHE: &str = "/var/cache/nandm/state";

#[derive(Default)]
pub struct Remembered {
    pub user: Option<String>,
    pub session: Option<String>,
}

pub fn load_remembered() -> Remembered {
    let mut r = Remembered::default();
    if let Ok(text) = fs::read_to_string(CACHE) {
        for line in text.lines() {
            match line.split_once('=') {
                Some(("user", v)) if !v.is_empty() => r.user = Some(v.into()),
                Some(("session", v)) if !v.is_empty() => r.session = Some(v.into()),
                _ => {}
            }
        }
    }
    r
}

pub fn save_remembered(user: &str, session: &str) {
    // best effort: a missing cache dir must never block login
    let _ = fs::write(CACHE, format!("user={user}\nsession={session}\n"));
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
}
