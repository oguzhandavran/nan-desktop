//! Tags and stars on files, for the file manager. They live in
//! `$XDG_DATA_HOME/nande/tags`, one file per line: its whole path, a tab,
//! then its tags separated by spaces. A star is the tag `starred`. Paths
//! that no longer exist are dropped when the file is written again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

pub const STAR: &str = "starred";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tags {
    pub map: BTreeMap<PathBuf, Vec<String>>,
}

fn file() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| crate::files::home().join(".local/share"));
    data.join("nande").join("tags")
}

/// Tag words: lowercase, no spaces or '#', each once.
pub fn clean(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in text.split(|c: char| c.is_whitespace() || c == ',') {
        let w = w.trim_start_matches('#').to_lowercase();
        if !w.is_empty() && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

pub fn parse(text: &str) -> Tags {
    let mut t = Tags::default();
    for line in text.lines() {
        let Some((path, tags)) = line.split_once('\t') else { continue };
        let tags = clean(tags);
        if !path.is_empty() && !tags.is_empty() {
            t.map.insert(PathBuf::from(path), tags);
        }
    }
    t
}

pub fn write(t: &Tags) -> String {
    let mut out = String::new();
    for (p, tags) in &t.map {
        // a newline or tab in a name would break the line: such files are not kept
        let s = p.to_string_lossy();
        if tags.is_empty() || s.contains(['\n', '\t']) {
            continue;
        }
        out.push_str(&format!("{s}\t{}\n", tags.join(" ")));
    }
    out
}

/// The last file read and its time, so drawing every frame costs a stat.
static CACHE: Mutex<Option<(PathBuf, Option<SystemTime>, Tags)>> = Mutex::new(None);

pub fn load() -> Tags {
    load_from(&file())
}

fn load_from(f: &Path) -> Tags {
    let mtime = std::fs::metadata(f).and_then(|m| m.modified()).ok();
    let mut c = CACHE.lock().unwrap();
    if let Some((p, t, tags)) = c.as_ref() {
        if p == f && *t == mtime {
            return tags.clone();
        }
    }
    let tags = parse(&std::fs::read_to_string(f).unwrap_or_default());
    *c = Some((f.to_path_buf(), mtime, tags.clone()));
    tags
}

fn save(f: &Path, t: &mut Tags) -> std::io::Result<()> {
    t.map.retain(|p, tags| !tags.is_empty() && p.symlink_metadata().is_ok());
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = f.with_extension("tmp");
    std::fs::write(&tmp, write(t))?;
    std::fs::rename(&tmp, f)?;
    *CACHE.lock().unwrap() = None;
    Ok(())
}

impl Tags {
    pub fn of(&self, p: &Path) -> &[String] {
        self.map.get(p).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn starred(&self, p: &Path) -> bool {
        self.of(p).iter().any(|t| t == STAR)
    }

    /// Paths with `tag`, in path order.
    pub fn with(&self, tag: &str) -> Vec<PathBuf> {
        let tag = tag.trim_start_matches('#').to_lowercase();
        self.map.iter().filter(|(_, t)| t.contains(&tag)).map(|(p, _)| p.clone()).collect()
    }

    /// Every tag in use but the star, with how many files have it.
    pub fn all(&self) -> Vec<(String, usize)> {
        let mut n: BTreeMap<String, usize> = BTreeMap::new();
        for t in self.map.values().flatten().filter(|t| *t != STAR) {
            *n.entry(t.clone()).or_default() += 1;
        }
        n.into_iter().collect()
    }
}

/// Star the paths, or take the star off when all of them have it.
/// Returns whether they are starred now.
pub fn toggle_star(paths: &[PathBuf]) -> std::io::Result<bool> {
    toggle_star_in(&file(), paths)
}

fn toggle_star_in(f: &Path, paths: &[PathBuf]) -> std::io::Result<bool> {
    let mut t = load_from(f);
    let all = paths.iter().all(|p| t.starred(p));
    for p in paths {
        let tags = t.map.entry(p.clone()).or_default();
        tags.retain(|x| x != STAR);
        if !all {
            tags.push(STAR.into());
        }
    }
    save(f, &mut t)?;
    Ok(!all)
}

/// Set the tags of the paths (the star is kept as it was).
pub fn set(paths: &[PathBuf], text: &str) -> std::io::Result<()> {
    set_in(&file(), paths, text)
}

fn set_in(f: &Path, paths: &[PathBuf], text: &str) -> std::io::Result<()> {
    let mut t = load_from(f);
    for p in paths {
        let star = t.starred(p);
        let mut tags = clean(text);
        tags.retain(|x| x != STAR);
        if star {
            tags.push(STAR.into());
        }
        t.map.insert(p.clone(), tags);
    }
    save(f, &mut t)
}

/// A file moved or was renamed: its tags go with it.
pub fn rename(from: &Path, to: &Path) {
    rename_in(&file(), from, to);
}

fn rename_in(f: &Path, from: &Path, to: &Path) {
    let mut t = load_from(f);
    if let Some(tags) = t.map.remove(from) {
        t.map.insert(to.to_path_buf(), tags);
        let _ = save(f, &mut t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_write_round_trip() {
        let t = parse("/h/a.txt\twork  #Urgent starred\n/h/b\t\nbroken line\n/h/c d.png\tphotos,work\n");
        assert_eq!(t.of(Path::new("/h/a.txt")), ["work", "urgent", "starred"]);
        assert!(t.starred(Path::new("/h/a.txt")));
        assert!(t.of(Path::new("/h/b")).is_empty(), "no tags, no entry");
        assert_eq!(t.with("#work"), vec![PathBuf::from("/h/a.txt"), PathBuf::from("/h/c d.png")]);
        assert_eq!(t.all(), vec![("photos".into(), 1), ("urgent".into(), 1), ("work".into(), 2)]);
        assert_eq!(parse(&write(&t)), t);
    }

    #[test]
    fn clean_words() {
        assert_eq!(clean(" #A, b  a  ##c "), ["a", "b", "c"]);
        assert!(clean("  ").is_empty());
    }

    #[test]
    fn star_set_and_rename_on_disk() {
        let d = std::env::temp_dir().join(format!("nande-tags-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::write(&a, "").unwrap();
        std::fs::write(&b, "").unwrap();
        let f = d.join("data/nande/tags");
        assert!(toggle_star_in(&f, &[a.clone()]).unwrap());
        // one starred, one not: both get the star; then both lose it
        assert!(toggle_star_in(&f, &[a.clone(), b.clone()]).unwrap());
        assert!(load_from(&f).starred(&b));
        assert!(!toggle_star_in(&f, &[a.clone(), b.clone()]).unwrap());
        set_in(&f, &[a.clone()], "#music loud").unwrap();
        toggle_star_in(&f, &[a.clone()]).unwrap();
        set_in(&f, &[a.clone()], "music").unwrap();
        assert_eq!(load_from(&f).of(&a), ["music", "starred"], "setting tags keeps the star");
        let c = d.join("c");
        std::fs::rename(&a, &c).unwrap();
        rename_in(&f, &a, &c);
        assert_eq!(load_from(&f).with("music"), vec![c.clone()]);
        // a file that is gone drops out on the next write
        std::fs::remove_file(&c).unwrap();
        set_in(&f, &[b.clone()], "x").unwrap();
        assert!(load_from(&f).with("music").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
