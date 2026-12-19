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
