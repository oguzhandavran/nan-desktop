//! An index of the file names under the home folder, so the file
//! manager's find (f) answers at once. It lives in
//! `$XDG_CACHE_HOME/nande/names` (one path per line, relative to home,
//! folders end in '/'), is built on a thread the first time it is needed
//! and again when it is older than `STALE`. Find still walks the folder
//! afterwards, so new files show up and gone ones drop out.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

const STALE: Duration = Duration::from_secs(15 * 60);
/// Names kept at most (a home with more is indexed in part).
const MAX: usize = 2_000_000;
/// Folders not worth indexing: caches and build output that churn.
const SKIP: &[&str] = &[".cache", ".git", "node_modules", ".local/share/Trash", ".cargo/registry", ".rustup"];

struct Index {
    built: SystemTime,
    paths: Vec<String>,
}

static INDEX: Mutex<Option<Arc<Index>>> = Mutex::new(None);
static BUILDING: AtomicBool = AtomicBool::new(false);

fn file() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| crate::files::home().join(".cache"));
    base.join("nande").join("names")
}

/// Walk `root`; paths relative to it, folders with a trailing '/'.
fn walk(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(root.join(&rel)) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let path = rel.join(e.file_name());
            let s = path.to_string_lossy().into_owned();
            if ft.is_dir() {
                if SKIP.contains(&s.as_str()) || SKIP.iter().any(|k| !k.contains('/') && e.file_name() == *k) {
                    continue;
                }
                out.push(format!("{s}/"));
                stack.push(path);
            } else {
                out.push(s);
            }
            if out.len() >= MAX {
                return out;
            }
        }
    }
    out
}

/// Build the index now (on the calling thread) and keep it.
fn build() {
    let paths = walk(&crate::files::home());
    let f = file();
    if let Some(dir) = f.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = f.with_extension("tmp");
    if std::fs::write(&tmp, paths.join("\n")).is_ok() {
        let _ = std::fs::rename(&tmp, &f);
    }
    *INDEX.lock().unwrap() = Some(Arc::new(Index { built: SystemTime::now(), paths }));
}

/// The index, read from disk the first time; a build starts on a thread
/// when there is none or it is old.
fn current() -> Option<Arc<Index>> {
    let mut slot = INDEX.lock().unwrap();
    if slot.is_none() {
        let f = file();
        if let (Ok(text), Ok(meta)) = (std::fs::read_to_string(&f), std::fs::metadata(&f)) {
            let built = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            *slot = Some(Arc::new(Index { built, paths: text.lines().map(str::to_string).collect() }));
        }
    }
    let idx = slot.clone();
    drop(slot);
    let old = idx.as_ref().is_none_or(|i| i.built.elapsed().map_or(true, |a| a > STALE));
    if old && !BUILDING.swap(true, Ordering::SeqCst) {
        std::thread::spawn(|| {
            build();
            BUILDING.store(false, Ordering::SeqCst);
        });
    }
    idx
}

/// Names under `dir` (inside home) whose own name contains `needle`
/// (lowercase), as paths relative to `dir`; folders end in '/'. None when
/// there is no index yet or `dir` is outside home.
pub fn query(dir: &Path, needle: &str, hidden: bool, max: usize) -> Option<Vec<String>> {
    let rel = dir.strip_prefix(crate::files::home()).ok()?;
    let idx = current()?;
    Some(search(&idx.paths, &rel.to_string_lossy(), needle, hidden, max))
}

fn search(paths: &[String], rel: &str, needle: &str, hidden: bool, max: usize) -> Vec<String> {
    let prefix = if rel.is_empty() { String::new() } else { format!("{}/", rel.trim_end_matches('/')) };
    let mut out = Vec::new();
    for p in paths {
        let Some(below) = p.strip_prefix(&prefix) else { continue };
        if below.is_empty() {
            continue;
        }
        let trimmed = below.trim_end_matches('/');
        let name = trimmed.rsplit('/').next().unwrap_or(trimmed);
        if !name.to_lowercase().contains(needle) {
            continue;
        }
        if !hidden && trimmed.split('/').any(|c| c.starts_with('.')) {
            continue;
        }
        out.push(below.to_string());
        if out.len() >= max {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walks_and_searches() {
        let root = std::env::temp_dir().join(format!("nande-index-{}", std::process::id()));
        std::fs::create_dir_all(root.join("docs/.secret")).unwrap();
        std::fs::create_dir_all(root.join(".cache/x")).unwrap();
        std::fs::write(root.join("docs/Report.txt"), "").unwrap();
        std::fs::write(root.join("docs/.secret/report-old.txt"), "").unwrap();
        std::fs::write(root.join(".cache/x/report.bin"), "").unwrap();
        let mut paths = walk(&root);
        paths.sort();
        assert!(paths.contains(&"docs/".to_string()) && paths.contains(&"docs/Report.txt".to_string()));
        assert!(!paths.iter().any(|p| p.starts_with(".cache")), "caches are skipped: {paths:?}");
        assert_eq!(search(&paths, "", "report", false, 10), vec!["docs/Report.txt"]);
        assert_eq!(search(&paths, "docs", "report", true, 10).len(), 2);
        assert_eq!(search(&paths, "docs", "doc", true, 10), Vec::<String>::new(), "the folder itself is not below itself");
        let _ = std::fs::remove_dir_all(&root);
    }
}
