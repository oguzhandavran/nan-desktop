//! XDG autostart: programs in ~/.config/autostart (and, if asked, the system's
//! /etc/xdg/autostart) start with the session, the way other desktops do it.
//! `xdg_autostart` in [general]: "off" (default), "user" or "all".

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One entry's [Desktop Entry] keys.
fn keys(path: &Path) -> Option<HashMap<String, String>> {
    Some(keys_text(&std::fs::read_to_string(path).ok()?))
}

/// The [Desktop Entry] keys of a .desktop file's text.
pub(crate) fn keys_text(text: &str) -> HashMap<String, String> {
    let mut f = HashMap::new();
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if in_entry && !line.starts_with('#') {
            if let Some((k, v)) = line.split_once('=') {
                f.entry(k.trim().to_string()).or_insert_with(|| v.trim().to_string());
            }
        }
    }
    f
}

pub fn on_path(bin: &str) -> bool {
    if bin.contains('/') {
        return Path::new(bin).is_file();
    }
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

/// The command an entry runs, or None when it should not start here.
pub fn command(f: &HashMap<String, String>, desktop: &str) -> Option<String> {
    let yes = |k: &str| f.get(k).is_some_and(|v| v == "true");
    let list = |k: &str| f.get(k).map(|v| v.split(';').filter(|s| !s.is_empty()).map(str::to_lowercase).collect::<Vec<_>>());
    if f.get("Type").is_some_and(|t| t != "Application") || yes("Hidden") || yes("Terminal") {
        return None;
    }
    if f.get("X-GNOME-Autostart-enabled").is_some_and(|v| v == "false") {
        return None;
    }
    // conditions are another desktop's settings (GSettings, GNOME3 ...): not ours
    if f.contains_key("AutostartCondition") || f.contains_key("X-GNOME-AutoRestart") && f.contains_key("X-GNOME-Autostart-Phase") {
        return None;
    }
    let me = desktop.to_lowercase();
    if let Some(only) = list("OnlyShowIn") {
        if !only.contains(&me) {
            return None;
        }
    }
    if list("NotShowIn").is_some_and(|not| not.contains(&me)) {
        return None;
    }
    if let Some(t) = f.get("TryExec") {
        if !on_path(t) {
            return None;
        }
    }
    let exec = crate::launcher::strip_field_codes(f.get("Exec")?);
    let bin = exec.split_whitespace().next()?.trim_matches('"');
    on_path(bin).then_some(exec)
}

/// Commands to start, by file name; a user file hides a system one of the same name.
pub fn commands(mode: &str) -> Vec<(String, String)> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let user = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config")).join("autostart");
    let mut dirs = vec![user];
    if mode == "all" {
        let sys = std::env::var("XDG_CONFIG_DIRS").unwrap_or_else(|_| "/etc/xdg".into());
        dirs.extend(sys.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("autostart")));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "desktop")).collect();
        paths.sort();
        for p in paths {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !seen.insert(name.clone()) {
                continue;
            }
            if let Some(cmd) = keys(&p).and_then(|f| command(&f, "NaNDE")) {
                out.push((name, cmd));
            }
        }
    }
    out
}

/// An XDG autostart entry as the editor shows it.
#[derive(Clone, Debug)]
pub struct Entry {
    /// file name, "foo.desktop"
    pub file: String,
    pub name: String,
    /// the file in effect: the user's copy, else the system's
    pub path: PathBuf,
    /// not Hidden, not disabled
    pub enabled: bool,
    /// would start in NaNDE when enabled (OnlyShowIn, TryExec... allow it)
    pub fits: bool,
}

fn user_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config")).join("autostart")
}

/// Every entry in the user's and the system's autostart folders.
pub fn entries() -> Vec<Entry> {
    let sys = std::env::var("XDG_CONFIG_DIRS").unwrap_or_else(|_| "/etc/xdg".into());
    let mut dirs = vec![user_dir()];
    dirs.extend(sys.split(':').filter(|d| !d.is_empty()).map(|d| Path::new(d).join("autostart")));
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "desktop")).collect();
        paths.sort();
        for p in paths {
            let file = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !seen.insert(file.clone()) {
                continue;
            }
            let Some(f) = keys(&p) else { continue };
            let enabled = !f.get("Hidden").is_some_and(|v| v == "true") && !f.get("X-GNOME-Autostart-enabled").is_some_and(|v| v == "false");
            let mut on = f.clone();
            on.remove("Hidden");
            on.remove("X-GNOME-Autostart-enabled");
            let fits = command(&on, "NaNDE").is_some();
            let name = f.get("Name").cloned().unwrap_or_else(|| file.trim_end_matches(".desktop").to_string());
            out.push(Entry { file, name, path: p, enabled, fits });
        }
    }
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// `text` with `key=val` in its [Desktop Entry] group (replaced or added).
fn set_key(text: &str, key: &str, val: &str) -> String {
    let mut out = Vec::new();
    let mut in_entry = false;
    let mut done = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            if in_entry && !done {
                out.push(format!("{key}={val}"));
                done = true;
            }
            in_entry = t == "[Desktop Entry]";
            out.push(line.to_string());
            continue;
        }
        if in_entry && t.split_once('=').is_some_and(|(k, _)| k.trim() == key) {
            if !done {
                out.push(format!("{key}={val}"));
                done = true;
            }
            continue;
        }
        out.push(line.to_string());
    }
    if !done {
        if !text.contains("[Desktop Entry]") {
            out.insert(0, "[Desktop Entry]".into());
        }
        out.push(format!("{key}={val}"));
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// Turn an entry on or off: the user's copy gets Hidden=true / false.
pub fn set_enabled(e: &Entry, on: bool) -> Result<(), String> {
    let text = std::fs::read_to_string(&e.path).map_err(|err| format!("{}: {err}", e.path.display()))?;
    let mut new = set_key(&text, "Hidden", if on { "false" } else { "true" });
    if on && text.contains("X-GNOME-Autostart-enabled") {
        new = set_key(&new, "X-GNOME-Autostart-enabled", "true");
    }
    let dir = user_dir();
    std::fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let dest = dir.join(&e.file);
    std::fs::write(&dest, new).map_err(|err| format!("{}: {err}", dest.display()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn toggles_an_entry() {
        let t = super::set_key("[Desktop Entry]\nName=A\nHidden=false\n[Action x]\nName=B\n", "Hidden", "true");
        assert_eq!(t, "[Desktop Entry]\nName=A\nHidden=true\n[Action x]\nName=B\n");
        let t = super::set_key("[Desktop Entry]\nName=A\n", "Hidden", "true");
        assert_eq!(t, "[Desktop Entry]\nName=A\nHidden=true\n");
    }

    use super::*;

    fn entry(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn filters() {
        let sh = [("Type", "Application"), ("Exec", "sh -c true %U")];
        assert_eq!(command(&entry(&sh), "NaNDE").as_deref(), Some("sh -c true"));
        let mut only = sh.to_vec();
        only.push(("OnlyShowIn", "KDE;"));
        assert!(command(&entry(&only), "NaNDE").is_none());
        let mut cond = sh.to_vec();
        cond.push(("AutostartCondition", "GSettings org.gnome.desktop.a11y.applications screen-reader-enabled"));
        assert!(command(&entry(&cond), "NaNDE").is_none());
        let mut off = sh.to_vec();
        off.push(("Hidden", "true"));
        assert!(command(&entry(&off), "NaNDE").is_none());
        let missing = [("Type", "Application"), ("Exec", "no-such-program-here")];
        assert!(command(&entry(&missing), "NaNDE").is_none());
    }
}
