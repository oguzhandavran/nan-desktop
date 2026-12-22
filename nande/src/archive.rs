//! The archive browser (i on an archive in the file manager, or `nande msg
//! archive <file>`): the folders inside a zip, tar, 7z or iso walked like a
//! folder, without extracting anything, and the chosen entries extracted
//! beside the archive. bsdtar does the reading; it refuses `..` and
//! absolute paths on its own, and `-k` keeps files that are already there.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use smithay::input::keyboard::Keysym;

use crate::desktop::{ACCENT, BG, FG, MID, RED};
use crate::grid::{CellRect, Grid};

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    /// the whole path inside the archive, without a trailing '/'
    pub path: String,
    pub dir: bool,
    pub size: u64,
    pub link: Option<String>,
}

/// One line of `bsdtar -tv`: "mode links owner group size month day time name".
pub fn parse_line(line: &str) -> Option<Member> {
    // the name is what follows the eighth field, spaces and all
    let mut rest = line;
    let mut fields = Vec::new();
    for _ in 0..8 {
        rest = rest.trim_start();
        let end = rest.find(char::is_whitespace)?;
        fields.push(&rest[..end]);
        rest = &rest[end..];
    }
    let name = rest.strip_prefix(' ').unwrap_or(rest);
    if name.is_empty() {
        return None;
    }
    let mode = fields[0];
    let size = fields[4].parse().unwrap_or(0);
    let (name, link) = match mode.starts_with('l') {
        true => match name.split_once(" -> ") {
            Some((n, t)) => (n, Some(t.to_string())),
            None => (name, None),
        },
        false => (name, None),
    };
    let dir = mode.starts_with('d') || name.ends_with('/');
    let path = name.trim_start_matches("./").trim_end_matches('/').to_string();
    (!path.is_empty()).then_some(Member { path, dir, size, link })
}

pub fn list(file: &Path) -> Result<Vec<Member>, String> {
    let out = std::process::Command::new("bsdtar")
        .arg("-tvf")
        .arg(file)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("bsdtar: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().last().unwrap_or("bsdtar failed").to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).lines().filter_map(parse_line).collect())
}

/// The entries directly inside `dir` ("" for the top): folders an archive
/// only implies (it lists "a/b.txt" but not "a/") are made up. Folders
/// first, then by name; a folder's size is what it holds.
pub fn children(all: &[Member], dir: &str) -> Vec<Member> {
    let prefix = if dir.is_empty() { String::new() } else { format!("{dir}/") };
    let mut out: Vec<Member> = Vec::new();
    for m in all {
        let Some(below) = m.path.strip_prefix(&prefix) else { continue };
        if below.is_empty() {
            continue;
        }
        let (first, deeper) = match below.split_once('/') {
            Some((f, _)) => (f, true),
            None => (below, false),
        };
        let path = format!("{prefix}{first}");
        let is_dir = deeper || m.dir;
        match out.iter_mut().find(|e| e.path == path) {
            Some(e) => {
                e.dir |= is_dir;
                if deeper {
                    e.size += m.size;
                }
            }
            None => out.push(Member { path, dir: is_dir, size: if deeper || !m.dir { m.size } else { 0 }, link: if deeper { None } else { m.link.clone() } }),
        }
    }
    out.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase())));
    out
}

/// bsdtar's arguments to extract `members` (paths inside) into `dest`,
/// dropping the `strip` leading folders the browser is inside of.
pub fn extract_args(file: &Path, dest: &Path, members: &[String], strip: usize) -> Vec<std::ffi::OsString> {
    let mut a: Vec<std::ffi::OsString> = vec!["-xkf".into(), file.into(), "-C".into(), dest.into()];
    if strip > 0 {
        a.push("--strip-components".into());
        a.push(strip.to_string().into());
    }
    a.push("--".into());
    a.extend(members.iter().map(Into::into));
    a
}

pub struct Archive {
    pub file: PathBuf,
    pub all: Vec<Member>,
    pub dir: String,
    pub shown: Vec<Member>,
    pub sel: usize,
    pub marked: Vec<String>,
    /// text of a member being looked at (v), and the first line shown
    pub view: Option<(String, Vec<String>, usize)>,
    pub status: Option<(String, bool)>,
    done: Arc<Mutex<Option<Result<String, String>>>>,
    hits: std::cell::RefCell<Vec<(CellRect, usize)>>,
}

impl Archive {
    pub fn open(file: PathBuf) -> Result<Self, String> {
        let all = list(&file)?;
        let mut a = Archive { file, all, dir: String::new(), shown: Vec::new(), sel: 0, marked: Vec::new(), view: None, status: None, done: Arc::default(), hits: Default::default() };
        a.go(String::new());
        Ok(a)
    }

    fn go(&mut self, dir: String) {
        self.shown = children(&self.all, &dir);
        // coming up out of a folder: keep it selected
        let from = self.dir.clone();
        self.dir = dir;
        self.sel = self.shown.iter().position(|m| m.path == from).unwrap_or(0);
    }

    fn up(&mut self) {
        if self.dir.is_empty() {
            return;
        }
        let parent = self.dir.rsplit_once('/').map(|(p, _)| p.to_string()).unwrap_or_default();
        self.go(parent);
    }

    fn depth(&self) -> usize {
        if self.dir.is_empty() {
            0
        } else {
            self.dir.split('/').count()
        }
    }

    /// Extract the marked entries (or the selected one) beside the archive.
    fn extract(&mut self) {
        let members: Vec<String> = if self.marked.is_empty() { self.shown.get(self.sel).map(|m| m.path.clone()).into_iter().collect() } else { self.marked.clone() };
        if members.is_empty() {
            return;
        }
        let dest = self.file.parent().map(Path::to_path_buf).unwrap_or_else(crate::files::home);
        let args = extract_args(&self.file, &dest, &members, self.depth());
        let n = members.len();
        self.marked.clear();
        self.status = Some((crate::i18n::t("extracting…").into(), false));
        let slot = self.done.clone();
        std::thread::spawn(move || {
            let r = crate::files::bsdtar(&args).map(|_| crate::i18n::tf("{} extracted to {}", &[&n.to_string(), &dest.display().to_string()]));
            *slot.lock().unwrap() = Some(r);
        });
    }

    /// Read a member's text (the first 64 KiB) to look at it here.
    fn look(&mut self) {
        let Some(m) = self.shown.get(self.sel).filter(|m| !m.dir).cloned() else { return };
        let out = std::process::Command::new("bsdtar").arg("-xOf").arg(&self.file).arg("--").arg(&m.path).stdin(std::process::Stdio::null()).output();
        match out {
            Ok(o) if o.status.success() => {
                let bytes = &o.stdout[..o.stdout.len().min(64 * 1024)];
                if bytes.contains(&0) {
                    self.status = Some((crate::i18n::t("not a text file").into(), true));
                    return;
                }
                let lines = String::from_utf8_lossy(bytes).lines().map(|l| l.replace('\t', "    ")).collect();
                self.view = Some((m.path, lines, 0));
            }
            Ok(o) => self.status = Some((String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("bsdtar failed").to_string(), true)),
            Err(e) => self.status = Some((e.to_string(), true)),
        }
    }
}

impl crate::apps::App for Archive {
    fn key(&mut self, sym: Keysym, ch: Option<char>) -> bool {
        if let Some((_, lines, top)) = self.view.as_mut() {
            match sym {
                Keysym::Up | Keysym::k => *top = top.saturating_sub(1),
                Keysym::Down | Keysym::j => *top = (*top + 1).min(lines.len().saturating_sub(1)),
                Keysym::Page_Up => *top = top.saturating_sub(20),
                Keysym::Page_Down | Keysym::space => *top = (*top + 20).min(lines.len().saturating_sub(1)),
                _ => self.view = None,
            }
            return true;
        }
        let n = self.shown.len();
        match sym {
            Keysym::Escape if !self.marked.is_empty() => self.marked.clear(),
            Keysym::Escape | Keysym::q => return false,
            Keysym::Up | Keysym::k => self.sel = self.sel.saturating_sub(1),
            Keysym::Down | Keysym::j => self.sel = (self.sel + 1).min(n.saturating_sub(1)),
            Keysym::Page_Up => self.sel = self.sel.saturating_sub(10),
            Keysym::Page_Down => self.sel = (self.sel + 10).min(n.saturating_sub(1)),
            Keysym::Home | Keysym::g => self.sel = 0,
            Keysym::End | Keysym::G => self.sel = n.saturating_sub(1),
            Keysym::BackSpace | Keysym::Left | Keysym::h => self.up(),
            Keysym::Return | Keysym::KP_Enter | Keysym::Right | Keysym::l => match self.shown.get(self.sel) {
                Some(m) if m.dir => self.go(m.path.clone()),
                Some(_) if sym == Keysym::Return || sym == Keysym::KP_Enter => self.look(),
                _ => {}
            },
            Keysym::space => {
                if let Some(m) = self.shown.get(self.sel) {
                    match self.marked.iter().position(|p| *p == m.path) {
                        Some(i) => {
                            self.marked.remove(i);
                        }
                        None => self.marked.push(m.path.clone()),
                    }
                    self.sel = (self.sel + 1).min(n.saturating_sub(1));
                }
            }
            _ => match ch {
                Some('x') | Some('a') => self.extract(),
                Some('v') | Some('i') => self.look(),
                _ => {}
            },
        }
        true
    }

    fn click(&mut self, col: i32, row: i32) -> bool {
        let hits = self.hits.borrow().clone();
        if let Some((_, i)) = hits.iter().skip(1).find(|(r, _)| crate::apps::inside(r, col, row)) {
            if *i == self.sel {
                // a second click opens a folder
                if let Some(m) = self.shown.get(*i).filter(|m| m.dir) {
                    let p = m.path.clone();
                    self.go(p);
                }
            } else {
                self.sel = *i;
            }
        }
        hits.first().is_some_and(|(r, _)| crate::apps::inside(r, col, row))
    }

    fn wheel(&mut self, down: bool) {
        if let Some((_, lines, top)) = self.view.as_mut() {
            *top = if down { (*top + 3).min(lines.len().saturating_sub(1)) } else { top.saturating_sub(3) };
            return;
        }
        self.sel = if down { (self.sel + 3).min(self.shown.len().saturating_sub(1)) } else { self.sel.saturating_sub(3) };
    }

    fn tick(&mut self) {
        if let Some(r) = self.done.lock().unwrap().take() {
            self.status = Some(match r {
                Ok(m) => (m, false),
                Err(e) => (e, true),
            });
        }
    }

    fn draw(&self, g: &mut Grid) {
        let w = (g.cols - 6).min(100);
        let h = (g.rows - 4).min(36);
        let name = self.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let Some(r) = crate::ui::open(g, w, h, 40, 10, "", crate::desktop::LINE) else { return };
        g.text(r.x + 2, r.y, &format!(" {} ", crate::i18n::tf("archive {}", &[&name])), FG, None, r.x + r.w - 2);
        let (left, right) = (r.x + 3, r.x + r.w - 2);
        let mut hits = self.hits.borrow_mut();
        hits.clear();
        hits.push((r, usize::MAX));
        if let Some((path, lines, top)) = &self.view {
            g.text(left, r.y + 1, path, ACCENT, None, right);
            crate::ui::rule(g, r, r.y + 2);
            for (i, l) in lines.iter().skip(*top).take((r.h - 4).max(0) as usize).enumerate() {
                g.text(left, r.y + 3 + i as i32, l, FG, None, right);
            }
            crate::ui::hint(g, r, "up/down scroll  any other key back");
            return;
        }
        let x = g.text(left, r.y + 1, "/", MID, None, right);
        g.text(x, r.y + 1, &self.dir, ACCENT, None, right);
        let rows = (r.h - 5).max(1) as usize;
        let first = crate::ui::scroll(self.shown.len(), rows, self.sel);
        for (i, m) in self.shown.iter().enumerate().skip(first).take(rows) {
            let y = r.y + 2 + (i - first) as i32;
            hits.push((CellRect::new(r.x + 1, y, r.w - 2, 1), i));
            let (fg, bg) = crate::ui::row(g, r, y, i == self.sel);
            let sel = i == self.sel;
            let mark = if self.marked.contains(&m.path) { "• " } else { "  " };
            let x = g.text(left, y, mark, if sel { BG } else { ACCENT }, bg, right);
            let own = m.path.rsplit('/').next().unwrap_or(&m.path);
            let label = if m.dir { format!("{own}/") } else { own.to_string() };
            let x = g.text(x, y, &label, if sel { BG } else if m.dir { ACCENT } else { fg }, bg, right - 10);
            if let Some(t) = &m.link {
                g.text(x + 1, y, &format!("→ {t}"), if sel { BG } else { MID }, bg, right - 10);
            }
            g.text(right - 9, y, &format!("{:>8}", crate::files::human(m.size)), if sel { BG } else { MID }, bg, right);
        }
        if self.shown.is_empty() {
            g.text(left, r.y + 2, crate::i18n::t("(empty)"), MID, None, right);
        }
        let sy = r.y + r.h - 2;
        let (msg, err) = match &self.status {
            Some((m, e)) => (m.clone(), *e),
            None => {
                let files = self.all.iter().filter(|m| !m.dir).count();
                let total: u64 = self.all.iter().map(|m| m.size).sum();
                let mut s = crate::i18n::tf("{} files, {}", &[&files.to_string(), &crate::files::human(total)]);
                if !self.marked.is_empty() {
                    s.push_str(&crate::i18n::tf(", {} marked", &[&self.marked.len().to_string()]));
                }
                (s, false)
            }
        };
        g.text(left, sy, &msg, if err { RED } else { MID }, None, right);
        crate::ui::hint(g, r, "enter open  space mark  x extract  backspace up  esc close");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(path: &str, dir: bool, size: u64) -> Member {
        Member { path: path.into(), dir, size, link: None }
    }

    #[test]
    fn parses_bsdtar_lines() {
        let l = "-rw-r--r--  0 1000   1000        3 Dec 23 02:41 proj/sub/a b.txt";
        assert_eq!(parse_line(l), Some(m("proj/sub/a b.txt", false, 3)));
        assert_eq!(parse_line("drwxr-xr-x  0 ozi    ozi         0 Dec 23 02:41 proj/"), Some(m("proj", true, 0)));
        let link = parse_line("lrwxrwxrwx  0 ozi    ozi         0 Dec 23  2024 lnk -> b c.txt").unwrap();
        assert_eq!((link.path.as_str(), link.link.as_deref()), ("lnk", Some("b c.txt")));
        assert_eq!(parse_line("garbage"), None);
        assert_eq!(parse_line("-rw-r--r--  0 0 0 3 Dec 23 02:41 ./x").unwrap().path, "x");
    }

    #[test]
    fn folders_inside() {
        // "deep/x" implies the folder "deep" though it is not listed
        let all = vec![m("proj", true, 0), m("proj/sub", true, 0), m("proj/sub/a.txt", false, 3), m("b.txt", false, 2), m("deep/x", false, 5)];
        let top = children(&all, "");
        let names: Vec<(&str, bool, u64)> = top.iter().map(|c| (c.path.as_str(), c.dir, c.size)).collect();
        assert_eq!(names, vec![("deep", true, 5), ("proj", true, 3), ("b.txt", false, 2)]);
        let sub = children(&all, "proj/sub");
        assert_eq!(sub, vec![m("proj/sub/a.txt", false, 3)]);
        assert!(children(&all, "nope").is_empty());
    }

    #[test]
    fn extract_arguments() {
        let a = extract_args(Path::new("/t/x.zip"), Path::new("/t"), &["proj/sub/a.txt".into()], 2);
        let s: Vec<String> = a.iter().map(|x| x.to_string_lossy().into_owned()).collect();
        assert_eq!(s, ["-xkf", "/t/x.zip", "-C", "/t", "--strip-components", "2", "--", "proj/sub/a.txt"]);
    }

    #[test]
    fn lists_and_extracts_a_real_zip() {
        let d = std::env::temp_dir().join(format!("nande-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src/proj/sub")).unwrap();
        std::fs::write(d.join("src/proj/sub/a.txt"), "hello").unwrap();
        std::fs::write(d.join("src/top.txt"), "t").unwrap();
        let zip = d.join("x.zip");
        let s = |v: &str| std::ffi::OsString::from(v);
        crate::files::bsdtar(&[s("-a"), s("-cf"), zip.clone().into(), s("-C"), d.join("src").into(), s("proj"), s("top.txt")]).unwrap();
        let mut a = Archive::open(zip.clone()).unwrap();
        assert_eq!(a.shown.iter().map(|m| m.path.as_str()).collect::<Vec<_>>(), ["proj", "top.txt"]);
        a.go("proj/sub".into());
        assert_eq!(a.depth(), 2);
        // extract the one file from inside proj/sub: it lands as a.txt beside the zip
        crate::files::bsdtar(&extract_args(&zip, &d, &["proj/sub/a.txt".into()], a.depth())).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "hello");
        // -k: a second extract keeps the file that is there
        std::fs::write(d.join("a.txt"), "mine").unwrap();
        let _ = crate::files::bsdtar(&extract_args(&zip, &d, &["proj/sub/a.txt".into()], 2));
        assert_eq!(std::fs::read_to_string(d.join("a.txt")).unwrap(), "mine");
        let _ = std::fs::remove_dir_all(&d);
    }
}
