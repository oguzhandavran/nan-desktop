//! Default apps: which app opens web links, mail, folders, pictures...
//! Written to ~/.config/nande-mimeapps.list ([Default Applications]): xdg-open
//! and GIO read `<desktop>-mimeapps.list` before mimeapps.list, and only in
//! that desktop's session, so a NaNDE-only tool (`nande msg ...`) never
//! becomes the default under another desktop. Read from both.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::launcher::Handler;

/// (label, the types it sets; the first one finds the candidates)
pub const CATEGORIES: &[(&str, &[&str])] = &[
    ("web browser", &["x-scheme-handler/http", "x-scheme-handler/https", "text/html", "application/xhtml+xml"]),
    ("e-mail", &["x-scheme-handler/mailto"]),
    ("files", &["inode/directory"]),
    ("pictures", &["image/png", "image/jpeg", "image/gif", "image/webp", "image/bmp", "image/svg+xml"]),
    ("video", &["video/mp4", "video/x-matroska", "video/webm", "video/quicktime", "video/x-msvideo"]),
    ("music", &["audio/mpeg", "audio/flac", "audio/ogg", "audio/x-wav", "audio/mp4"]),
    ("text", &["text/plain", "text/markdown", "application/x-shellscript"]),
    ("pdf", &["application/pdf"]),
];

/// Per category: the apps that can open it and which one is the default.
#[derive(Default, Clone)]
pub struct Choice {
    pub apps: Vec<Handler>,
    pub current: Option<usize>,
}

pub type Shared = Arc<Mutex<Option<Vec<Choice>>>>;

/// Find the candidates on a thread (reading every desktop file takes a while).
pub fn scan(into: Shared) {
    std::thread::spawn(move || {
        let lists = read_lists();
        let out = CATEGORIES
            .iter()
            .map(|(_, types)| {
                let mut apps = crate::launcher::handlers(types[0]);
                let id = lookup(&lists, types[0]);
                // "text/html" handlers count as browsers too
                if types[0].starts_with("x-scheme-handler/http") {
                    for h in crate::launcher::handlers("text/html") {
                        if !apps.iter().any(|a| a.id == h.id || a.name == h.name) {
                            apps.push(h);
                        }
                    }
                }
                let current = id.and_then(|id| apps.iter().position(|a| a.id == id));
                Choice { apps, current }
            })
            .collect();
        *into.lock().unwrap() = Some(out);
    });
}

fn config_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"))
}

fn user_list() -> PathBuf {
    config_dir().join("nande-mimeapps.list")
}

/// The [Default Applications] sections in lookup order.
fn read_lists() -> Vec<String> {
    let mut files = vec![user_list(), config_dir().join("mimeapps.list")];
    let data = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for d in data.split(':').filter(|d| !d.is_empty()) {
        files.push(PathBuf::from(d).join("applications/mimeapps.list"));
        files.push(PathBuf::from(d).join("applications/defaults.list"));
    }
    files.iter().filter_map(|f| std::fs::read_to_string(f).ok()).collect()
}

/// The desktop id (without .desktop) set for `mime`.
fn lookup(lists: &[String], mime: &str) -> Option<String> {
    for text in lists {
        let mut in_defaults = false;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_defaults = line == "[Default Applications]";
            } else if in_defaults {
                if let Some((k, v)) = line.split_once('=') {
                    if k.trim() == mime {
                        let first = v.split(';').map(str::trim).find(|s| !s.is_empty())?;
                        return Some(first.trim_end_matches(".desktop").to_string());
                    }
                }
            }
        }
    }
    None
}

/// `text` with mime=id.desktop set for each of `types` in [Default Applications].
pub fn set_in<'a>(text: &str, types: &[&'a str], id: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut in_defaults = false;
    let mut found_section = false;
    let mut done: Vec<&'a str> = Vec::new();
    let flush = |out: &mut Vec<String>, done: &mut Vec<&'a str>| {
        for t in types {
            if !done.contains(t) {
                out.push(format!("{t}={id}.desktop"));
                done.push(t);
            }
        }
    };
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            if in_defaults {
                // drop trailing blank lines so the new keys stay in the section
                while out.last().is_some_and(|l| l.trim().is_empty()) {
                    out.pop();
                }
                flush(&mut out, &mut done);
                out.push(String::new());
            }
            in_defaults = t == "[Default Applications]";
            found_section |= in_defaults;
            out.push(line.to_string());
            continue;
        }
        if in_defaults {
            if let Some((k, _)) = t.split_once('=') {
                if let Some(ty) = types.iter().find(|ty| **ty == k.trim()) {
                    out.push(format!("{ty}={id}.desktop"));
                    done.push(ty);
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }
    if in_defaults {
        while out.last().is_some_and(|l| l.trim().is_empty()) {
            out.pop();
        }
        flush(&mut out, &mut done);
    }
    if !found_section {
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push("[Default Applications]".into());
        flush(&mut out, &mut done);
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// Make `id` the default for a category.
pub fn set(category: usize, id: &str) -> Result<(), String> {
    let path = user_list();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let new = set_in(&text, CATEGORIES[category].1, id);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(&path, new).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_defaults() {
        let a = set_in("", &["text/plain", "text/markdown"], "nedit");
        assert_eq!(a, "[Default Applications]\ntext/plain=nedit.desktop\ntext/markdown=nedit.desktop\n");
        let b = set_in("[Added Associations]\nx=y\n\n[Default Applications]\ntext/plain=old.desktop\nimage/png=v.desktop\n\n[Other]\nq=1\n", &["text/plain", "text/markdown"], "new");
        assert!(b.contains("text/plain=new.desktop\nimage/png=v.desktop\ntext/markdown=new.desktop\n\n[Other]"), "{b}");
        assert!(b.starts_with("[Added Associations]\nx=y"));
        let lists = vec![b];
        assert_eq!(lookup(&lists, "text/markdown").as_deref(), Some("new"));
        assert_eq!(lookup(&lists, "x").as_deref(), None);
    }
}
