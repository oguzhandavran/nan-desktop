//! The run launcher: desktop applications, fuzzy matching, usage history.

use std::{collections::HashMap, fs, path::PathBuf};

#[derive(Clone, Debug)]
pub struct App {
    pub id: String,
    pub name: String,
    pub comment: String,
    pub keywords: String,
    pub exec: String,
    pub terminal: bool,
}

pub struct Launcher {
    pub query: String,
    pub selected: usize,
    pub results: Vec<usize>,
    apps: Vec<App>,
    history: HashMap<String, u32>,
}

impl Launcher {
    pub fn open() -> Self {
        let mut l = Self {
            query: String::new(),
            selected: 0,
            results: Vec::new(),
            apps: load_apps(),
            history: load_history(),
        };
        l.refilter();
        l
    }

    pub fn app(&self, i: usize) -> &App {
        &self.apps[i]
    }

    pub fn refilter(&mut self) {
        let q = self.query.to_lowercase();
        let mut scored: Vec<(i64, usize)> = self
            .apps
            .iter()
            .enumerate()
            .filter_map(|(i, a)| {
                let s = score(&q, a)?;
                Some((s + 40 * *self.history.get(&a.id).unwrap_or(&0) as i64, i))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| self.apps[a.1].name.cmp(&self.apps[b.1].name)));
        self.results = scored.into_iter().map(|(_, i)| i).collect();
        self.selected = self.selected.min(self.results.len().saturating_sub(1));
    }

    pub fn move_sel(&mut self, step: isize) {
        let n = self.results.len() as isize;
        if n > 0 {
            self.selected = (self.selected as isize + step).rem_euclid(n) as usize;
        }
    }

    /// Command line for the current choice. With no match, the query runs as a shell command.
    pub fn choose(&mut self, terminal: &[String]) -> Option<Vec<String>> {
        if let Some(&i) = self.results.get(self.selected) {
            let app = self.apps[i].clone();
            *self.history.entry(app.id.clone()).or_default() += 1;
            save_history(&self.history);
            let mut cmd = Vec::new();
            if app.terminal {
                cmd.extend(terminal.iter().cloned());
                cmd.push("-e".into());
            }
            cmd.extend(["/bin/sh".into(), "-c".into(), app.exec]);
            return Some(cmd);
        }
        let q = self.query.trim();
        (!q.is_empty()).then(|| vec!["/bin/sh".into(), "-c".into(), q.to_string()])
    }
}

fn score(q: &str, a: &App) -> Option<i64> {
    if q.is_empty() {
        return Some(0);
    }
    let name = a.name.to_lowercase();
    if name.starts_with(q) {
        return Some(1000 - name.len() as i64);
    }
    if let Some(p) = name.find(q) {
        return Some(700 - p as i64);
    }
    if a.keywords.contains(q) || a.id.to_lowercase().contains(q) {
        return Some(400);
    }
    // subsequence: every query char in order, fewer gaps is better
    let mut gaps = 0i64;
    let mut it = name.chars();
    for qc in q.chars() {
        let mut found = false;
        for nc in it.by_ref() {
            if nc == qc {
                found = true;
                break;
            }
            gaps += 1;
        }
        if !found {
            return a.comment.to_lowercase().contains(q).then_some(50);
        }
    }
    Some(200 - gaps)
}

fn data_dirs() -> Vec<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_default();
    let user = std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{home}/.local/share"));
    let sys = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    let mut dirs: Vec<PathBuf> = vec![PathBuf::from(user)];
    dirs.extend(sys.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
    // flatpak exports, if not already listed
    for extra in [format!("{home}/.local/share/flatpak/exports/share"), "/var/lib/flatpak/exports/share".into()] {
        let p = PathBuf::from(extra);
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    dirs
}

fn load_apps() -> Vec<App> {
    let lang = std::env::var("LANG").unwrap_or_default();
    let lang = lang.split(['_', '.']).next().unwrap_or("").to_string();
    let mut seen = std::collections::HashSet::new();
    let mut apps = Vec::new();
    for dir in data_dirs() {
        let Ok(rd) = fs::read_dir(dir.join("applications")) else { continue };
        let mut paths: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
            .collect();
        paths.sort();
        for p in paths {
            let Some(id) = p.file_stem().and_then(|s| s.to_str()).map(String::from) else { continue };
            // first dir wins (user overrides system)
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(app) = parse(&p, id, &lang) {
                apps.push(app);
            }
        }
    }
    apps
}

fn parse(path: &PathBuf, id: String, lang: &str) -> Option<App> {
    let text = fs::read_to_string(path).ok()?;
    let mut f: HashMap<String, String> = HashMap::new();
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
        if let Some((k, v)) = line.split_once('=') {
            f.entry(k.trim().to_string()).or_insert_with(|| v.trim().to_string());
        }
    }
    let get = |k: &str| f.get(&format!("{k}[{lang}]")).or_else(|| f.get(k)).cloned();
    if f.get("Type").map(String::as_str) != Some("Application")
        || f.get("NoDisplay").map(String::as_str) == Some("true")
        || f.get("Hidden").map(String::as_str) == Some("true")
    {
        return None;
    }
    let exec = strip_field_codes(f.get("Exec")?);
    Some(App {
        id,
        name: get("Name")?,
        comment: get("Comment").or_else(|| get("GenericName")).unwrap_or_default(),
        keywords: get("Keywords").unwrap_or_default().to_lowercase(),
        exec,
        terminal: f.get("Terminal").map(String::as_str) == Some("true"),
    })
}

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

fn history_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    let state = std::env::var("XDG_STATE_HOME").unwrap_or_else(|_| format!("{home}/.local/state"));
    PathBuf::from(state).join("nande/launcher-history")
}

fn load_history() -> HashMap<String, u32> {
    fs::read_to_string(history_path())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (n, id) = l.split_once('\t')?;
            Some((id.to_string(), n.parse().ok()?))
        })
        .collect()
}

fn save_history(h: &HashMap<String, u32>) {
    let p = history_path();
    if let Some(dir) = p.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let text: String = h.iter().map(|(id, n)| format!("{n}\t{id}\n")).collect();
    let _ = fs::write(p, text);
}
