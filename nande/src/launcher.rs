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

/// A row above the apps: a calculation, a file, a command.
#[derive(Clone, Debug)]
pub struct Entry {
    pub label: String,
    pub detail: String,
    pub cmd: Vec<String>,
    /// Tab puts this into the query (a directory to go into).
    pub complete: Option<String>,
}

pub struct Launcher {
    pub query: String,
    pub selected: usize,
    pub results: Vec<usize>,
    /// Shown before the apps; `selected` counts these first.
    pub extra: Vec<Entry>,
    apps: Vec<App>,
    history: HashMap<String, u32>,
    /// open windows: (workspace, index, app id, title)
    windows: Vec<(usize, usize, String, String)>,
}

impl Launcher {
    pub fn open() -> Self {
        Self::with_windows(Vec::new())
    }

    /// The launcher that also finds the open windows.
    pub fn with_windows(windows: Vec<(usize, usize, String, String)>) -> Self {
        let mut l = Self {
            windows,
            query: String::new(),
            selected: 0,
            results: Vec::new(),
            extra: Vec::new(),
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
        self.extra = extras(&self.query);
        if self.extra.is_empty() || self.extra.iter().all(|e| e.label.starts_with('=')) {
            let more = search(&self.query, &self.windows);
            self.extra.extend(more);
        }
        // a path or a command: no app list
        let t = self.query.trim_start();
        if t.starts_with('/') || t.starts_with('~') || t.starts_with('>') || t.starts_with(':') {
            self.results.clear();
            self.selected = self.selected.min(self.extra.len().saturating_sub(1));
            return;
        }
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
        self.selected = self.selected.min((self.extra.len() + self.results.len()).saturating_sub(1));
    }

    pub fn move_sel(&mut self, step: isize) {
        let n = (self.extra.len() + self.results.len()) as isize;
        if n > 0 {
            self.selected = (self.selected as isize + step).rem_euclid(n) as usize;
        }
    }

    /// Command line for the current choice. With no match, the query runs as a shell command.
    pub fn choose(&mut self, terminal: &[String]) -> Option<Vec<String>> {
        if let Some(e) = self.extra.get(self.selected) {
            return Some(e.cmd.clone());
        }
        if let Some(&i) = self.results.get(self.selected - self.extra.len()) {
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

    /// Tab on a directory row: go into it.
    pub fn complete(&mut self) -> bool {
        match self.extra.get(self.selected).and_then(|e| e.complete.clone()) {
            Some(q) => {
                self.query = q;
                self.selected = 0;
                self.refilter();
                true
            }
            None => false,
        }
    }
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_else(|_| "/".into())
}

/// Rows for the query: "= 42" for a sum, files for a path, a shell line for ">".
/// Global search below the exact rows: unit conversion, settings items,
/// open windows, file names (from the name index), file contents ("?word"),
/// and plugins: executables in ~/.config/nande/search.d get the query as
/// their argument and print "label<TAB>detail<TAB>shell command" lines.
fn search(query: &str, windows: &[(usize, usize, String, String)]) -> Vec<Entry> {
    let q = query.trim();
    let mut out = Vec::new();
    if let Some(word) = q.strip_prefix('?') {
        return contents(word.trim());
    }
    if let Some((v, unit)) = crate::units::convert(q) {
        let text = format!("{} {unit}", crate::calc::show((v * 1e6).round() / 1e6));
        out.push(Entry { label: format!("= {text}"), detail: "enter copies".into(), cmd: vec!["wl-copy".into(), text], complete: None });
    }
    let lq = q.to_lowercase();
    if lq.chars().count() < 3 {
        return out;
    }
    for (ws, i, app, title) in windows {
        if app.to_lowercase().contains(&lq) || title.to_lowercase().contains(&lq) {
            out.push(Entry {
                label: format!("▭ {title}"),
                detail: format!("{app} · workspace {}", ws + 1),
                cmd: vec!["nande".into(), "msg".into(), "show_window".into(), ws.to_string(), i.to_string()],
                complete: None,
            });
        }
    }
    for (n, item) in crate::settings::ITEMS.iter().enumerate() {
        let label = crate::i18n::t(item.label);
        let section = crate::i18n::t(item.section);
        if item.label.contains(&lq) || label.to_lowercase().contains(&lq) || item.section.contains(&lq) || section.to_lowercase().contains(&lq) {
            out.push(Entry {
                label: format!("⚙ {label}"),
                detail: format!("settings · {section}"),
                cmd: vec!["nande".into(), "msg".into(), "settings_at".into(), n.to_string()],
                complete: None,
            });
        }
        if out.len() > 12 {
            break;
        }
    }
    let home = PathBuf::from(home());
    if let Some(found) = crate::nameindex::query(&home, &lq, false, 6) {
        for rel in found {
            let full = home.join(rel.trim_end_matches('/'));
            out.push(Entry {
                label: format!("~/{rel}"),
                detail: if rel.ends_with('/') { "folder".into() } else { "file".into() },
                cmd: vec!["xdg-open".into(), full.to_string_lossy().into_owned()],
                complete: None,
            });
        }
    }
    out.extend(plugins(q));
    out
}

/// Files under home whose text holds `word` (ripgrep, a short time limit).
fn contents(word: &str) -> Vec<Entry> {
    if word.chars().count() < 3 {
        return vec![Entry { label: "? text".into(), detail: "files that contain it (3+ letters)".into(), cmd: Vec::new(), complete: None }];
    }
    let home = home();
    let lines = run_limited(
        std::process::Command::new("rg").args(["-l", "-i", "-F", "--max-filesize", "2M", "--max-count", "1", "--", word, &home]),
        std::time::Duration::from_millis(700),
    );
    lines
        .into_iter()
        .take(30)
        .map(|path| Entry {
            label: path.replacen(&home, "~", 1),
            detail: "contains it   enter opens".into(),
            cmd: vec!["xdg-open".into(), path],
            complete: None,
        })
        .collect()
}

/// The search plugins' answers.
fn plugins(q: &str) -> Vec<Entry> {
    let dir = crate::config::path().parent().map(|d| d.join("search.d")).unwrap_or_default();
    let Ok(rd) = fs::read_dir(&dir) else { return Vec::new() };
    let mut out = Vec::new();
    let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    paths.sort();
    for p in paths {
        for line in run_limited(std::process::Command::new(&p).arg(q), std::time::Duration::from_millis(250)).into_iter().take(10) {
            let mut parts = line.splitn(3, '\t');
            let (Some(label), detail, cmd) = (parts.next(), parts.next().unwrap_or(""), parts.next().unwrap_or("")) else { continue };
            if label.trim().is_empty() {
                continue;
            }
            out.push(Entry {
                label: label.to_string(),
                detail: detail.to_string(),
                cmd: if cmd.trim().is_empty() { Vec::new() } else { vec!["/bin/sh".into(), "-c".into(), cmd.to_string()] },
                complete: None,
            });
        }
    }
    out
}

/// Run `cmd`, give it `limit`, and return its output lines (killed when late).
fn run_limited(cmd: &mut std::process::Command, limit: std::time::Duration) -> Vec<String> {
    use std::io::Read;
    let Ok(mut child) = cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn() else {
        return Vec::new();
    };
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = stdout.as_mut() {
            let _ = o.take(256 * 1024).read_to_string(&mut s);
        }
        s
    });
    let deadline = std::time::Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    reader.join().unwrap_or_default().lines().map(String::from).collect()
}

fn extras(query: &str) -> Vec<Entry> {
    let q = query.trim();
    if let Some(cmd) = q.strip_prefix('>') {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return vec![Entry { label: "> command".into(), detail: "type a shell command".into(), cmd: Vec::new(), complete: None }];
        }
        return vec![Entry { label: format!("> {cmd}"), detail: "run".into(), cmd: vec!["/bin/sh".into(), "-c".into(), cmd.into()], complete: None }];
    }
    if q.starts_with('/') || q.starts_with('~') {
        return files(q);
    }
    // ":heart": emoji, copied and typed into the window that had focus
    if let Some(e) = q.strip_prefix(':') {
        return crate::emoji::search(e, 40)
            .into_iter()
            .map(|(ch, names)| Entry {
                // the variation selector (U+FE0F) would show as an empty cell
                label: format!("{}  {}", ch.replace('\u{fe0f}', ""), names.split(' ').take(3).collect::<Vec<_>>().join(" ")),
                detail: "copy and type".into(),
                cmd: vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    r#"printf %s "$1" | wl-copy; sleep 0.15; command -v wtype >/dev/null && wtype -- "$1""#.into(),
                    "emoji".into(),
                    ch.into(),
                ],
                complete: None,
            })
            .collect();
    }
    // NaNDE's own settings panel
    let lq = q.to_lowercase();
    if lq.len() >= 3 && ["displays", "monitors", "screens", "ekranlar", "resolution", "çözünürlük"].iter().any(|w| w.starts_with(&lq)) {
        return vec![Entry {
            label: "NaNDE displays".into(),
            detail: "resolution, rotation, placement (mod+p)".into(),
            cmd: vec!["nande".into(), "msg".into(), "displays".into()],
            complete: None,
        }];
    }
    if lq.len() >= 3 && ["tasks", "task manager", "görevler", "system monitor", "processes"].iter().any(|w| w.starts_with(&lq)) {
        return vec![Entry {
            label: "NaNDE tasks".into(),
            detail: "running programs, process tree, GPU, disk and network (ctrl+shift+esc)".into(),
            cmd: vec!["nande".into(), "msg".into(), "tasks".into()],
            complete: None,
        }];
    }
    if lq.len() >= 3 && ["disks", "diskler", "disk tool", "partitions", "bölümler", "smart", "format"].iter().any(|w| w.starts_with(&lq)) {
        return vec![Entry {
            label: "NaNDE disks".into(),
            detail: "drives, partitions, SMART health, mount, format".into(),
            cmd: vec!["nande".into(), "msg".into(), "disks".into()],
            complete: None,
        }];
    }
    if lq.len() >= 3 && ["files", "dosyalar", "file manager"].iter().any(|w| w.starts_with(&lq)) {
        return vec![Entry {
            label: "NaNDE files".into(),
            detail: "the built-in file manager".into(),
            cmd: vec!["nande".into(), "msg".into(), "files".into()],
            complete: None,
        }];
    }
    if lq.len() >= 3 && ["settings", "ayarlar", "preferences"].iter().any(|w| w.starts_with(&lq)) {
        return vec![Entry {
            label: "NaNDE settings".into(),
            detail: "touchpad, keyboard, idle, look".into(),
            cmd: vec!["nande".into(), "msg".into(), "settings".into()],
            complete: None,
        }];
    }
    if let Some(v) = crate::calc::eval(q) {
        let text = crate::calc::show(v);
        return vec![Entry {
            label: format!("= {text}"),
            detail: "enter copies".into(),
            cmd: vec!["wl-copy".into(), text],
            complete: None,
        }];
    }
    Vec::new()
}

/// Entries of the typed directory whose names start with the last part.
fn files(q: &str) -> Vec<Entry> {
    let expanded = match q.strip_prefix('~') {
        Some(rest) => format!("{}{rest}", home()),
        None => q.to_string(),
    };
    let (dir, prefix) = match expanded.rfind('/') {
        Some(i) => (&expanded[..=i], &expanded[i + 1..]),
        None => return Vec::new(),
    };
    let shown_dir = match q.rfind('/') {
        Some(i) => &q[..=i],
        None => q,
    };
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let lower = prefix.to_lowercase();
    let mut list: Vec<(bool, String)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            // hidden files only when asked for
            if name.starts_with('.') && !prefix.starts_with('.') {
                return None;
            }
            name.to_lowercase().starts_with(&lower).then(|| (e.path().is_dir(), name))
        })
        .collect();
    list.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
    let mut out = Vec::new();
    // the directory itself first, so enter on "~/Downloads/" opens it
    if prefix.is_empty() {
        out.push(Entry {
            label: shown_dir.to_string(),
            detail: "open folder".into(),
            cmd: vec!["xdg-open".into(), dir.to_string()],
            complete: None,
        });
    }
    out.extend(list.into_iter().take(200).map(|(is_dir, name)| {
        let full = format!("{dir}{name}");
        let shown = format!("{shown_dir}{name}{}", if is_dir { "/" } else { "" });
        Entry {
            label: shown.clone(),
            detail: if is_dir { "folder   tab into".into() } else { "file   ctrl+enter edits".into() },
            cmd: vec!["xdg-open".into(), full],
            complete: is_dir.then_some(shown),
        }
    }));
    out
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

/// An app that can open a file type.
#[derive(Clone, Debug)]
pub struct Handler {
    pub id: String,
    pub name: String,
    /// Exec with its field codes left in
    pub exec: String,
    pub terminal: bool,
    /// what opens this type now (xdg-mime query default)
    pub default: bool,
}

/// Apps whose MimeType lists `mime` (or its group, "image/*"), the default first.
pub fn handlers(mime: &str) -> Vec<Handler> {
    let lang = std::env::var("LANG").unwrap_or_default();
    let lang = lang.split(['_', '.']).next().unwrap_or("").to_string();
    let group = format!("{}/*", mime.split('/').next().unwrap_or(""));
    let default = xdg_mime(&["query", "default", mime]).map(|d| d.trim_end_matches(".desktop").to_string()).unwrap_or_default();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in data_dirs() {
        let Ok(rd) = fs::read_dir(dir.join("applications")) else { continue };
        for p in rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "desktop")) {
            let Some(id) = p.file_stem().and_then(|s| s.to_str()).map(String::from) else { continue };
            if !seen.insert(id.clone()) {
                continue;
            }
            let Ok(text) = fs::read_to_string(&p) else { continue };
            let mut f: HashMap<String, String> = HashMap::new();
            let mut in_entry = false;
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_entry = line == "[Desktop Entry]";
                } else if in_entry {
                    if let Some((k, v)) = line.split_once('=') {
                        f.entry(k.trim().to_string()).or_insert_with(|| v.trim().to_string());
                    }
                }
            }
            let types = f.get("MimeType").cloned().unwrap_or_default();
            if !types.split(';').any(|t| t == mime || t == group) || f.get("Hidden").is_some_and(|h| h == "true") {
                continue;
            }
            let (Some(exec), Some(name)) = (f.get("Exec").cloned(), f.get(&format!("Name[{lang}]")).or_else(|| f.get("Name")).cloned()) else { continue };
            let default = id == default;
            out.push(Handler { id, name, exec, terminal: f.get("Terminal").is_some_and(|t| t == "true"), default });
        }
    }
    out.sort_by(|a, b| b.default.cmp(&a.default).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    // one row per name (a browser often ships two desktop files)
    let mut names = std::collections::HashSet::new();
    out.retain(|h| names.insert(h.name.clone()));
    out
}

/// Run xdg-mime and return its output. It runs on the compositor's thread, so
/// it must not reach our own displays: xdg-mime asks X (xprop) which desktop
/// this is, and X waits for us, so DISPLAY and WAYLAND_DISPLAY are left out.
pub fn xdg_mime(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("xdg-mime")
        .args(args)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_CURRENT_DESKTOP", "X-Generic")
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A shell command from an Exec line and a file: %f %F %u %U become the
/// quoted path, other codes go; with none the path is added at the end.
pub fn exec_with_file(exec: &str, path: &str) -> String {
    let quoted = format!("'{}'", path.replace('\'', "'\\''"));
    let mut out = String::new();
    let mut used = false;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('%') => out.push('%'),
            Some('f' | 'F' | 'u' | 'U') if !used => {
                out.push_str(&quoted);
                used = true;
            }
            _ => {}
        }
    }
    let mut out = out.trim().to_string();
    if !used {
        out.push(' ');
        out.push_str(&quoted);
    }
    out
}

fn parse(path: &PathBuf, id: String, lang: &str) -> Option<App> {
    parse_entry(&fs::read_to_string(path).ok()?, id, lang)
}

/// A .desktop file's text to a launcher row (None: hidden or not an app).
pub(crate) fn parse_entry(text: &str, id: String, lang: &str) -> Option<App> {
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

pub fn strip_field_codes(s: &str) -> String {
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
    crate::state_dir().join("launcher-history")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_search() {
        let rows = super::search("10 km in mi", &[]);
        assert_eq!(rows[0].label, "= 6.213712 mi");
        let rows = super::search("touchpad", &[(1, 0, "firefox".into(), "touchpad docs".into())]);
        assert!(rows.iter().any(|r| r.cmd.contains(&"show_window".to_string())));
        assert!(rows.iter().any(|r| r.cmd.contains(&"settings_at".to_string())));
    }

    #[test]
    fn exec_codes() {
        assert_eq!(exec_with_file("loupe %U", "/a b/c'd.png"), "loupe '/a b/c'\\''d.png'");
        assert_eq!(exec_with_file("gimp", "/x.png"), "gimp '/x.png'");
        assert_eq!(exec_with_file("app --icon %i %f", "/x"), "app --icon  '/x'");
    }
}
