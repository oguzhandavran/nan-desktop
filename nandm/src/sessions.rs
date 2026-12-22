//! Session discovery from wayland-sessions/*.desktop, plus a plain TTY shell entry.

use std::{collections::HashSet, fs, path::Path};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Wayland,
    Tty,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub exec: String,
    pub desktop_names: Option<String>,
    pub kind: Kind,
}

const WAYLAND_DIRS: &[&str] = &[
    "/usr/local/share/wayland-sessions",
    "/usr/share/wayland-sessions",
];

impl Session {
    /// Command and extra environment for greetd's start_session.
    /// greetd joins `cmd` with spaces and runs
    /// `/bin/sh -c '. /etc/profile; . ~/.profile; exec <cmd>'` itself,
    /// so we hand it one shell-ready string and no extra shell or `exec`.
    pub fn command(&self) -> (Vec<String>, Vec<String>) {
        let cmd = vec![self.exec.clone()];
        let mut env = Vec::new();
        match self.kind {
            Kind::Wayland => {
                env.push("XDG_SESSION_TYPE=wayland".into());
                env.push(format!("XDG_SESSION_DESKTOP={}", self.id));
                if let Some(d) = &self.desktop_names {
                    env.push(format!("XDG_CURRENT_DESKTOP={d}"));
                }
            }
            Kind::Tty => env.push("XDG_SESSION_TYPE=tty".into()),
        }
        (cmd, env)
    }
}

pub fn load() -> Vec<Session> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for dir in WAYLAND_DIRS {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let mut paths: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
            .collect();
        paths.sort();
        for p in paths {
            let Some(id) = p.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else {
                continue;
            };
            // earlier dirs (/usr/local) override later ones
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(s) = parse(&p, id) {
                out.push(s);
            }
        }
    }
    out.sort_by_key(|s| s.name.to_lowercase());
    out.push(Session {
        id: "tty".into(),
        name: "TTY shell".into(),
        exec: "\"${SHELL:-/bin/sh}\" -l".into(),
        desktop_names: None,
        kind: Kind::Tty,
    });
    out
}

fn parse(path: &Path, id: String) -> Option<Session> {
    parse_text(&fs::read_to_string(path).ok()?, id)
}

/// A session .desktop file's text (None: hidden or missing Name/Exec).
pub(crate) fn parse_text(text: &str, id: String) -> Option<Session> {
    let (mut name, mut exec, mut desktop_names) = (None, None, None);
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "Name" => name = Some(v.to_string()),
            "Exec" => exec = Some(strip_field_codes(v)),
            "DesktopNames" => desktop_names = Some(v.trim_end_matches(';').replace(';', ":")),
            "NoDisplay" | "Hidden" if v == "true" => return None,
            _ => {}
        }
    }
    Some(Session {
        id,
        name: name?,
        exec: exec?,
        desktop_names,
        kind: Kind::Wayland,
    })
}

/// Drop desktop-entry field codes (%f, %U, ...); "%%" becomes "%".
fn strip_field_codes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            if chars.next() == Some('%') {
                out.push('%');
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}
