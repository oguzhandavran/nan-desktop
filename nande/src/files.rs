//! The built-in file manager (mod+e): places on the left, the folder in the
//! middle, a preview on the right. Keyboard first, in the same grid as every
//! other panel. Copy, move and delete run on a worker thread; delete moves to
//! the freedesktop trash so it can be undone from any other file manager.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use smithay::input::keyboard::Keysym;

use crate::state::Nan;

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub link: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Pane {
    Places,
    List,
}

#[derive(Clone, PartialEq)]
pub enum Input {
    Filter,
    Rename,
    /// several marked files: a name pattern for all of them
    BatchRename,
    NewFolder,
    /// "delete N items? y/n"
    Confirm,
    /// find in this folder and below
    Find,
    /// in the trash: "delete N for good? y/n"
    Purge,
    /// a network address to mount (places pane, c)
    Connect,
    /// its password, shown as dots; empty for key or guest login
    Password(String),
    /// a save dialog: the file's name
    SaveName,
    /// a save dialog: "replace it? y/n"
    Overwrite(PathBuf),
    /// the tags of the marked files (or the selected one), space separated
    Tags,
}

/// A text file read whole, shown in place of the folder (i).
pub struct Viewer {
    pub path: PathBuf,
    pub lines: Vec<String>,
    pub top: usize,
    pub search: Option<String>,
    pub typing: bool,
    /// Lines that match the search.
    pub hits: Vec<usize>,
}

impl Viewer {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
        if meta.len() > 32 * 1024 * 1024 {
            return Err(crate::i18n::t("over 32 MB: open it in an editor (e)").into());
        }
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        if bytes.iter().take(8192).any(|b| *b == 0) {
            return Err(crate::i18n::t("not a text file").into());
        }
        let text = String::from_utf8_lossy(&bytes);
        let lines = text.lines().map(|l| l.replace('\t', "    ")).collect();
        Ok(Viewer { path, lines, top: 0, search: None, typing: false, hits: Vec::new() })
    }

    fn find(&mut self) {
        let q = self.search.clone().unwrap_or_default().to_lowercase();
        self.hits = if q.is_empty() {
            Vec::new()
        } else {
            self.lines.iter().enumerate().filter(|(_, l)| l.to_lowercase().contains(&q)).map(|(i, _)| i).collect()
        };
    }

    /// The next hit after the top line (or before, going back), wrapping.
    fn jump(&mut self, forward: bool) {
        if self.hits.is_empty() {
            return;
        }
        let next = if forward {
            self.hits.iter().find(|&&h| h > self.top).or(self.hits.first())
        } else {
            self.hits.iter().rev().find(|&&h| h < self.top).or(self.hits.last())
        };
        if let Some(&h) = next {
            self.top = h;
        }
    }

    /// Keys while viewing. Returns false when the viewer should close.
    pub fn key(&mut self, sym: Keysym, ch: Option<char>, page: usize) -> bool {
        if self.typing {
            let q = self.search.get_or_insert_with(String::new);
            match sym {
                Keysym::Escape => {
                    self.typing = false;
                    self.search = None;
                    self.hits.clear();
                }
                Keysym::Return | Keysym::KP_Enter => {
                    self.typing = false;
                    self.find();
                    let top = self.top;
                    self.top = top.saturating_sub(1);
                    self.jump(true);
                }
                Keysym::BackSpace => {
                    q.pop();
                }
                _ => {
                    if let Some(c) = ch.filter(|c| !c.is_control()) {
                        q.push(c);
                    }
                }
            }
            return true;
        }
        let last = self.lines.len().saturating_sub(1);
        match sym {
            Keysym::Escape | Keysym::q | Keysym::i => return false,
            Keysym::Down | Keysym::j => self.top = (self.top + 1).min(last),
            Keysym::Up | Keysym::k => self.top = self.top.saturating_sub(1),
            Keysym::Page_Down | Keysym::space => self.top = (self.top + page).min(last),
            Keysym::Page_Up | Keysym::b => self.top = self.top.saturating_sub(page),
            Keysym::Home | Keysym::g => self.top = 0,
            Keysym::End | Keysym::G => self.top = last.saturating_sub(page.saturating_sub(1)),
            _ => match ch {
                Some('/') => {
                    self.typing = true;
                    self.search = Some(String::new());
                }
                Some('n') => self.jump(true),
                Some('N') => self.jump(false),
                _ => {}
            },
        }
        true
    }
}

/// A picture shrunk for the preview, decoded on a worker thread.
#[derive(Default)]
pub struct Picture {
    pub path: Option<PathBuf>,
    /// (width, height, RGB pixels); None while decoding or when it failed
    pub pixels: Option<(u32, u32, Vec<[u8; 3]>)>,
    pub failed: bool,
}

pub fn is_picture(p: &Path) -> bool {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg")
}

/// What a click in the file manager lands on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Panel,
    Place(usize),
    /// an index into `shown`
    Row(usize),
}

/// "open with" (o): the apps for the selected file's type.
pub struct OpenWith {
    pub path: PathBuf,
    pub mime: String,
    pub apps: Vec<crate::launcher::Handler>,
    pub sel: usize,
}

/// A copy or move in flight: what the status line shows, and esc's stop flag.
#[derive(Default, Clone)]
pub struct Progress {
    pub total: u64,
    pub done: u64,
    pub file: String,
    pub started: Option<std::time::Instant>,
    pub cancel: bool,
}

pub type Shared = Arc<Mutex<Option<Progress>>>;

/// The properties box (p): permissions to toggle, the owner to change,
/// the size of a folder counted on a thread.
pub struct Props {
    pub path: PathBuf,
    pub dir: bool,
    pub mode: u32,
    pub owner: String,
    pub group: String,
    pub modified: String,
    /// (bytes, files) once counted
    pub size: Arc<Mutex<Option<(u64, u64)>>>,
    /// the permission bit picked: 0..9, owner read first
    pub bit: usize,
    /// typing a new owner ("user" or "user:group")
    pub input: Option<String>,
}

fn group_name(gid: u32) -> String {
    std::fs::read_to_string("/etc/group")
        .ok()
        .and_then(|t| t.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.len() > 2 && f[2] == gid.to_string()).then(|| f[0].to_string())
        }))
        .unwrap_or_else(|| gid.to_string())
}

fn count(p: &Path, out: &mut (u64, u64)) {
    let Ok(meta) = std::fs::symlink_metadata(p) else { return };
    if meta.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                count(&e.path(), out);
            }
        }
    } else {
        out.0 += meta.len();
        out.1 += 1;
    }
}

impl Props {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let meta = std::fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        let size: Arc<Mutex<Option<(u64, u64)>>> = Arc::default();
        if meta.is_dir() {
            let (slot, p) = (size.clone(), path.clone());
            std::thread::spawn(move || {
                let mut n = (0, 0);
                count(&p, &mut n);
                *slot.lock().unwrap() = Some(n);
            });
        } else {
            *size.lock().unwrap() = Some((meta.len(), 1));
        }
        Ok(Props {
            dir: meta.is_dir(),
            mode: meta.permissions().mode() & 0o7777,
            owner: crate::tasks::users().remove(&meta.uid()).unwrap_or_else(|| meta.uid().to_string()),
            group: group_name(meta.gid()),
            modified: when(meta.modified().ok()),
            size,
            bit: 0,
            input: None,
            path,
        })
    }

    /// Flip the picked bit on disk.
    fn toggle(&mut self) -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        let mask = 0o400 >> self.bit;
        let mode = self.mode ^ mask;
        std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())?;
        self.mode = mode;
        Ok(())
    }
}

/// What each entry of a folder holds on disk, measured in a thread.
#[derive(Default)]
pub struct Usage {
    pub dir: PathBuf,
    pub sizes: std::collections::HashMap<String, u64>,
    pub done: bool,
    changed: bool,
}

#[cfg(test)]
impl Usage {
    pub fn total(&self) -> u64 {
        self.sizes.values().sum()
    }
}

pub struct Files {
    /// the disk usage view (s): entries sort by what they hold
    pub usage: Option<Arc<Mutex<Usage>>>,
    usage_gen: Arc<std::sync::atomic::AtomicUsize>,
    pub props: Option<Props>,
    pub open_with: Option<OpenWith>,
    pub progress: Shared,
    pub picture: Arc<Mutex<Picture>>,
    pub viewer: Option<Viewer>,
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    /// Indices into `entries` after the filter.
    pub shown: Vec<usize>,
    pub sel: usize,
    pub pane: Pane,
    pub place: usize,
    pub hidden: bool,
    pub filter: String,
    pub input: Option<(Input, String)>,
    /// Marked for copy/move: (paths, cut)
    pub clip: Option<(Vec<PathBuf>, bool)>,
    pub marked: Vec<PathBuf>,
    /// Text preview of the selection, cached by path.
    pub preview: std::cell::RefCell<Option<(PathBuf, Vec<String>)>>,
    /// Status line and whether it is an error.
    pub status: Arc<Mutex<Option<(String, bool)>>>,
    /// A worker finished: reload the folder.
    pub stale: Arc<Mutex<bool>>,
    /// Finding below the folder (f): the text, and the paths found so far
    /// (relative to dir). The search thread stops when `find_gen` moves on.
    pub find: Option<String>,
    found: Arc<Mutex<Vec<Entry>>>,
    find_gen: Arc<std::sync::atomic::AtomicUsize>,
    /// Folders visited, for going back to the same row.
    history: Vec<(PathBuf, String)>,
    /// Click targets drawn this frame, the panel first.
    pub hits: std::cell::RefCell<Vec<(crate::grid::CellRect, Hit)>>,
    /// the last click on a row, for double clicks
    last_click: Option<(std::time::Instant, usize)>,
    wheel: f64,
    /// Open tabs: each one's folder and selected row; `tab` is the one shown,
    /// whose entry is only brought up to date when leaving it.
    pub tabs: Vec<(PathBuf, String)>,
    pub tab: usize,
    /// thumbnails in a grid instead of the list (z); tiles per row, from the last frame
    pub grid: bool,
    pub grid_cols: std::cell::Cell<usize>,
    /// two panes side by side (ctrl+d): the first two tabs
    pub dual: bool,
    /// the other pane's folder as last read
    other: std::cell::RefCell<Option<(PathBuf, bool, Vec<Entry>)>>,
    /// An app's open / save dialog (the FileChooser portal): what it asks
    /// for, and where the answer goes. Closing the panel cancels it.
    pub pick: Option<(crate::xdg::PickRequest, crate::xdg::Reply)>,
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()))
}

/// Home, the XDG user folders that exist, and the root.
pub fn places() -> Vec<(String, PathBuf)> {
    let home = home();
    let mut out = vec![("home".to_string(), home.clone())];
    let dirs = std::fs::read_to_string(home.join(".config/user-dirs.dirs")).unwrap_or_default();
    for (key, label) in [
        ("DESKTOP", "desktop"),
        ("DOWNLOAD", "downloads"),
        ("DOCUMENTS", "documents"),
        ("PICTURES", "pictures"),
        ("VIDEOS", "videos"),
        ("MUSIC", "music"),
    ] {
        let path = dirs
            .lines()
            .find_map(|l| l.strip_prefix(&format!("XDG_{key}_DIR=")))
            .map(|v| PathBuf::from(v.trim_matches('"').replace("$HOME", &home.to_string_lossy())));
        if let Some(p) = path.filter(|p| p.is_dir() && *p != home) {
            out.push((label.to_string(), p));
        }
    }
    if recent_file().is_file() {
        out.push((RECENT.into(), home.clone()));
    }
    if crate::tags::load().map.values().any(|t| t.iter().any(|x| x == crate::tags::STAR)) {
        out.push((STARRED.into(), home.clone()));
    }
    let trash = home.join(".local/share/Trash/files");
    if trash.is_dir() {
        out.push(("trash".into(), trash));
    }
    for (path, name) in bookmarks() {
        if path.is_dir() && !out.iter().any(|(_, p)| *p == path) {
            out.push((format!("» {name}"), path));
        }
    }
    for (name, path) in crate::disks::mounted() {
        out.push((format!("⏏ {name}"), path));
    }
    for (name, path) in crate::netmount::mounted() {
        out.push((format!("⇄ {name}"), path));
    }
    out.push(("root /".into(), PathBuf::from("/")));
    out
}

/// The place that lists recently used files.
pub const RECENT: &str = "recent";
/// The place that lists starred files.
pub const STARRED: &str = "starred";

fn recent_file() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share"));
    data.join("recently-used.xbel")
}

/// Files in recently-used.xbel (what GTK apps opened), newest first, those still there.
pub fn recent_files(max: usize) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(recent_file()).unwrap_or_default();
    let attr = |tag: &str, name: &str| -> Option<String> {
        let start = tag.find(&format!("{name}=\""))? + name.len() + 2;
        let end = tag[start..].find('"')? + start;
        Some(tag[start..end].to_string())
    };
    let unescape = |s: &str| s.replace("&apos;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
    let mut items: Vec<(String, PathBuf)> = text
        .split("<bookmark ")
        .skip(1)
        .filter_map(|b| {
            let tag = &b[..b.find('>')?];
            let href = unescape(&attr(tag, "href")?);
            let path = PathBuf::from(percent_decode(href.strip_prefix("file://")?));
            let when = attr(tag, "modified").or_else(|| attr(tag, "visited")).unwrap_or_default();
            Some((when, path))
        })
        .collect();
    items.sort_by(|a, b| b.0.cmp(&a.0));
    items.into_iter().map(|(_, p)| p).filter(|p| p.exists()).take(max).collect()
}

/// GTK's bookmarks file, shared with Nautilus, Thunar and file dialogs.
fn bookmarks_file() -> PathBuf {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"));
    config.join("gtk-3.0/bookmarks")
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            // bytes, not a str slice: a % before a multi-byte letter must not panic
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for &c in s.as_bytes() {
        if c.is_ascii_alphanumeric() || b"/-_.~".contains(&c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

/// (folder, label) of each local bookmark.
pub fn bookmarks() -> Vec<(PathBuf, String)> {
    let text = std::fs::read_to_string(bookmarks_file()).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (uri, label) = l.split_once(' ').map(|(u, n)| (u, Some(n))).unwrap_or((l, None));
            let path = PathBuf::from(percent_decode(uri.strip_prefix("file://")?));
            let label = label.map(str::to_string).unwrap_or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()));
            Some((path, label))
        })
        .collect()
}

/// Add the folder to the bookmarks, or take it out if it is there. True if added.
pub fn toggle_bookmark(dir: &Path) -> std::io::Result<bool> {
    let file = bookmarks_file();
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let uri = format!("file://{}", percent_encode(&dir.to_string_lossy()));
    let mut lines: Vec<&str> = text.lines().collect();
    let before = lines.len();
    lines.retain(|l| l.split(' ').next() != Some(uri.as_str()));
    let added = lines.len() == before;
    let line;
    if added {
        line = uri;
        lines.push(&line);
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = lines.join("\n");
    out.push('\n');
    std::fs::write(&file, out)?;
    Ok(added)
}

fn read_dir(dir: &Path) -> Result<Vec<Entry>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| e.to_string())?;
    let mut v: Vec<Entry> = rd
        .flatten()
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let link = e.file_type().is_ok_and(|t| t.is_symlink());
            let meta = std::fs::metadata(e.path()).ok();
            Entry {
                name,
                dir: meta.as_ref().is_some_and(|m| m.is_dir()),
                link,
                size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
                modified: meta.and_then(|m| m.modified().ok()),
            }
        })
        .collect();
    // folders first, then by name, case ignored
    v.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(v)
}

pub fn human(n: u64) -> String {
    let units = ["B", "K", "M", "G", "T"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < units.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n}B")
    } else {
        format!("{v:.1}{}", units[u])
    }
}

/// "12 dec 14:03", or with the year when it is not this year.
pub fn when(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return String::new() };
    let dt: chrono::DateTime<chrono::Local> = t.into();
    let now = chrono::Local::now();
    if chrono::Datelike::year(&dt) == chrono::Datelike::year(&now) {
        crate::i18n::date(&dt.format("%d %b %H:%M").to_string()).to_lowercase()
    } else {
        crate::i18n::date(&dt.format("%d %b  %Y").to_string()).to_lowercase()
    }
}

impl Files {
    pub fn open(dir: Option<PathBuf>) -> Self {
        let mut f = Files {
            usage: None,
            usage_gen: Arc::default(),
            props: None,
            progress: Arc::default(),
            picture: Arc::default(),
            viewer: None,
            open_with: None,
            dir: dir.unwrap_or_else(home),
            entries: Vec::new(),
            shown: Vec::new(),
            sel: 0,
            pane: Pane::List,
            place: 0,
            hidden: false,
            filter: String::new(),
            input: None,
            clip: None,
            marked: Vec::new(),
            preview: Default::default(),
            status: Arc::default(),
            stale: Arc::default(),
            find: None,
            found: Arc::default(),
            find_gen: Arc::default(),
            history: Vec::new(),
            hits: Default::default(),
            last_click: None,
            wheel: 0.0,
            tabs: Vec::new(),
            tab: 0,
            pick: None,
            grid: false,
            grid_cols: std::cell::Cell::new(1),
            dual: false,
            other: Default::default(),
        };
        f.tabs.push((f.dir.clone(), String::new()));
        f.reload();
        f
    }

    /// A folder, or a file selected in its folder.
    pub fn showing(path: &Path) -> Self {
        match path.parent() {
            Some(dir) if !path.is_dir() => {
                let mut f = Files::open(Some(dir.to_path_buf()));
                if let Some(n) = path.file_name() {
                    f.select(&n.to_string_lossy());
                }
                f
            }
            _ => Files::open(Some(path.to_path_buf())),
        }
    }

    fn say(&self, msg: impl Into<String>, err: bool) {
        *self.status.lock().unwrap() = Some((msg.into(), err));
    }

    pub fn reload(&mut self) {
        // the other pane may have changed too (a copy into it)
        self.other.get_mut().take();
        let keep = self.selected().map(|e| e.name.clone());
        if self.find.is_some() {
            self.entries = self.found.lock().unwrap().clone();
            self.refilter();
            if let Some(name) = keep {
                self.select_name(&name);
            }
            *self.preview.borrow_mut() = None;
            return;
        }
        match read_dir(&self.dir) {
            Ok(v) => self.entries = v,
            Err(e) => {
                self.entries.clear();
                self.say(format!("{}: {e}", self.dir.display()), true);
            }
        }
        if self.usage.as_ref().is_some_and(|u| u.lock().unwrap().dir != self.dir) {
            self.start_usage();
        }
        self.refilter();
        if let Some(name) = keep {
            self.select_name(&name);
        }
        *self.preview.borrow_mut() = None;
    }

    pub fn refilter(&mut self) {
        let f = self.filter.to_lowercase();
        self.shown = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| self.hidden || !e.name.starts_with('.'))
            .filter(|(_, e)| f.is_empty() || e.name.to_lowercase().contains(&f))
            // a dialog: its file type filter; a folder dialog shows folders only
            .filter(|(_, e)| match &self.pick {
                Some((r, _)) => e.dir || (!r.directory && r.passes(&e.name)),
                None => true,
            })
            .map(|(i, _)| i)
            .collect();
        if let Some(u) = self.usage.as_ref().filter(|_| self.find.is_none()) {
            let u = u.lock().unwrap();
            if u.dir == self.dir {
                let size = |i: &usize| u.sizes.get(&self.entries[*i].name).copied().unwrap_or(0);
                self.shown.sort_by_key(|i| std::cmp::Reverse(size(i)));
            }
        }
        self.sel = self.sel.min(self.shown.len().saturating_sub(1));
    }

    /// Put the selection on an entry by name.
    pub fn select(&mut self, name: &str) {
        self.select_name(name);
    }

    fn select_name(&mut self, name: &str) {
        if let Some(i) = self.shown.iter().position(|&i| self.entries[i].name == name) {
            self.sel = i;
        }
    }

    pub fn selected(&self) -> Option<&Entry> {
        self.shown.get(self.sel).map(|&i| &self.entries[i])
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        self.selected().map(|e| self.dir.join(&e.name))
    }

    /// What an operation acts on: the marked files, else the selection.
    fn targets(&self) -> Vec<PathBuf> {
        if self.marked.is_empty() {
            self.selected_path().into_iter().collect()
        } else {
            self.marked.clone()
        }
    }

    /// Start finding `text` below the folder, on a thread.
    pub fn start_find(&mut self, text: String) {
        use std::sync::atomic::Ordering;
        let gen = self.find_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.found.lock().unwrap().clear();
        self.find = Some(text.clone());
        self.sel = 0;
        self.filter.clear();
        self.reload();
        let (root, hidden) = (self.dir.clone(), self.hidden);
        let (found, stale, status, gens) = (self.found.clone(), self.stale.clone(), self.status.clone(), self.find_gen.clone());
        *status.lock().unwrap() = Some((crate::i18n::tf("finding '{}'..", &[&text]), false));
        std::thread::spawn(move || {
            let needle = text.to_lowercase();
            let entry = |rel: String, path: &Path| {
                let meta = std::fs::symlink_metadata(path).ok();
                let link = meta.as_ref().is_some_and(|m| m.file_type().is_symlink());
                let meta = std::fs::metadata(path).ok();
                Entry { name: rel, dir: meta.as_ref().is_some_and(|m| m.is_dir()), link, size: meta.as_ref().map(|m| m.len()).unwrap_or(0), modified: meta.and_then(|m| m.modified().ok()) }
            };
            // the name index answers at once; the walk below then confirms
            let mut listed: std::collections::HashSet<String> = std::collections::HashSet::new();
            if let Some(quick) = crate::nameindex::query(&root, &needle, hidden, 2000) {
                let mut f = found.lock().unwrap();
                for rel in quick {
                    let rel = rel.trim_end_matches('/').to_string();
                    let path = root.join(&rel);
                    if path.symlink_metadata().is_ok() {
                        f.push(entry(rel.clone(), &path));
                        listed.insert(rel);
                    }
                }
                drop(f);
                *stale.lock().unwrap() = true;
            }
            let mut walked: std::collections::HashSet<String> = std::collections::HashSet::new();
            let mut stack = vec![root.clone()];
            let (mut seen, mut hits) = (0usize, 0usize);
            let mut last_push = std::time::Instant::now();
            while let Some(dir) = stack.pop() {
                if gens.load(Ordering::SeqCst) != gen {
                    return;
                }
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                for e in rd.flatten() {
                    seen += 1;
                    let name = e.file_name().to_string_lossy().into_owned();
                    if !hidden && name.starts_with('.') {
                        continue;
                    }
                    let Ok(ft) = e.file_type() else { continue };
                    let path = e.path();
                    if ft.is_dir() {
                        stack.push(path.clone());
                    }
                    if name.to_lowercase().contains(&needle) {
                        let rel = path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().into_owned();
                        if !listed.contains(&rel) {
                            found.lock().unwrap().push(entry(rel.clone(), &path));
                        }
                        walked.insert(rel);
                        hits += 1;
                    }
                    if hits >= 2000 || seen >= 500_000 {
                        stack.clear();
                        break;
                    }
                }
                // show results as they come, a few times a second
                if last_push.elapsed() > std::time::Duration::from_millis(300) {
                    last_push = std::time::Instant::now();
                    *stale.lock().unwrap() = true;
                }
            }
            if gens.load(Ordering::SeqCst) == gen {
                let early = hits >= 2000 || seen >= 500_000;
                // a whole walk knows best: names the index had but the folder lost go
                if !early {
                    found.lock().unwrap().retain(|e| walked.contains(&e.name));
                }
                let more = if early { crate::i18n::t(" (stopped early)") } else { "" };
                *status.lock().unwrap() = Some((crate::i18n::tf("{} found for '{}'{}   esc back to the folder", &[&hits.to_string(), &text, more]), false));
                *stale.lock().unwrap() = true;
            }
        });
    }

    /// The recently used files, as find results with whole paths.
    pub fn show_recent(&mut self) {
        let n = recent_files(200).len();
        self.show_list("recent files", recent_files(200), crate::i18n::tf("{} recent files   esc back", &[&n.to_string()]));
    }

    /// Files with a tag (`starred` for the stars), as find results with whole paths.
    pub fn show_tagged(&mut self, tag: &str) {
        let tag = tag.trim_start_matches('#').to_lowercase();
        let paths = crate::tags::load().with(&tag);
        let n = paths.len().to_string();
        let msg = if tag == crate::tags::STAR { crate::i18n::tf("{} starred   esc back", &[&n]) } else { crate::i18n::tf("{} tagged #{}   esc back", &[&n, &tag]) };
        self.show_list(&format!("#{tag}"), paths, msg);
    }

    /// Whole paths shown as find results under `label`, in the order given.
    fn show_list(&mut self, label: &str, paths: Vec<PathBuf>, status: String) {
        self.find_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let from = self.selected().map(|e| e.name.clone()).unwrap_or_default();
        self.history.push((self.dir.clone(), from));
        self.dir = home();
        let entries: Vec<Entry> = paths
            .into_iter()
            .map(|p| {
                let meta = std::fs::metadata(&p).ok();
                Entry {
                    name: p.to_string_lossy().into_owned(),
                    dir: meta.as_ref().is_some_and(|m| m.is_dir()),
                    link: false,
                    size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
                    modified: meta.and_then(|m| m.modified().ok()),
                }
            })
            .collect();
        *self.found.lock().unwrap() = entries;
        self.find = Some(label.into());
        self.sel = 0;
        self.filter.clear();
        self.marked.clear();
        self.reload();
        // keep the given order: reload sorted nothing, the list is as found
        *self.status.lock().unwrap() = Some((status, false));
    }

    /// Find files below the folder whose text holds `text` (content search,
    /// on only with `content_search = true`): text files up to 2 MiB, on a
    /// thread, nothing leaves the machine.
    pub fn start_grep(&mut self, text: String) {
        use std::sync::atomic::Ordering;
        let gen = self.find_gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.found.lock().unwrap().clear();
        self.find = Some(format!("\"{text}"));
        self.sel = 0;
        self.filter.clear();
        self.reload();
        let (root, hidden) = (self.dir.clone(), self.hidden);
        let (found, stale, status, gens) = (self.found.clone(), self.stale.clone(), self.status.clone(), self.find_gen.clone());
        *status.lock().unwrap() = Some((crate::i18n::tf("looking inside files for '{}'..", &[&text]), false));
        std::thread::spawn(move || {
            let hits = grep(&root, &text, hidden, 500, || gens.load(Ordering::SeqCst) != gen, |rel, path| {
                let meta = std::fs::metadata(path).ok();
                found.lock().unwrap().push(Entry { name: rel, dir: false, link: false, size: meta.as_ref().map(|m| m.len()).unwrap_or(0), modified: meta.and_then(|m| m.modified().ok()) });
                *stale.lock().unwrap() = true;
            });
            if gens.load(Ordering::SeqCst) == gen {
                *status.lock().unwrap() = Some((crate::i18n::tf("{} files hold '{}'   esc back to the folder", &[&hits.to_string(), &text]), false));
                *stale.lock().unwrap() = true;
            }
        });
    }

    /// Leave the find results for the plain folder.
    pub fn end_find(&mut self) {
        if self.find.take().is_some() {
            self.find_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.status.lock().unwrap() = None;
            self.sel = 0;
            self.reload();
        }
    }

    /// Turn the disk usage view on or off.
    pub fn toggle_usage(&mut self) {
        let keep = self.selected().map(|e| e.name.clone());
        if self.usage.take().is_some() {
            self.usage_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        } else {
            self.start_usage();
        }
        self.refilter();
        if let Some(name) = keep {
            self.select_name(&name);
        }
    }

    /// Measure every entry of the folder, biggest files first known.
    fn start_usage(&mut self) {
        use std::sync::atomic::Ordering;
        let gen = self.usage_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let usage = Arc::new(Mutex::new(Usage { dir: self.dir.clone(), ..Default::default() }));
        self.usage = Some(usage.clone());
        let live = self.usage_gen.clone();
        let dir = self.dir.clone();
        let entries: Vec<(String, bool, u64)> = self.entries.iter().map(|e| (e.name.clone(), e.dir && !e.link, e.size)).collect();
        {
            // files are known at once
            let mut u = usage.lock().unwrap();
            for (name, is_dir, size) in &entries {
                if !is_dir {
                    u.sizes.insert(name.clone(), *size);
                }
            }
        }
        std::thread::spawn(move || {
            for (name, _, _) in entries.iter().filter(|e| e.1) {
                if live.load(Ordering::SeqCst) != gen {
                    return;
                }
                let n = tree_size(&dir.join(name));
                let mut u = usage.lock().unwrap();
                u.sizes.insert(name.clone(), n);
                u.changed = true;
            }
            let mut u = usage.lock().unwrap();
            u.done = true;
            u.changed = true;
        });
    }

    pub fn go(&mut self, dir: PathBuf) {
        self.find = None;
        self.find_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let from = self.selected().map(|e| e.name.clone()).unwrap_or_default();
        self.history.push((self.dir.clone(), from));
        self.dir = dir;
        self.sel = 0;
        self.filter.clear();
        self.marked.clear();
        self.reload();
    }

    /// A new tab on the same folder, shown at once (ctrl+t).
    pub fn new_tab(&mut self) {
        let here = (self.dir.clone(), self.selected().map(|e| e.name.clone()).unwrap_or_default());
        self.tabs[self.tab] = here.clone();
        self.tab += 1;
        self.tabs.insert(self.tab, here);
    }

    /// Close the tab shown; false when it is the last one (ctrl+w).
    pub fn close_tab(&mut self) -> bool {
        if self.tabs.len() < 2 {
            return false;
        }
        self.tabs.remove(self.tab);
        let to = self.tab.min(self.tabs.len() - 1);
        self.tab = usize::MAX;
        self.switch_tab(to);
        true
    }

    /// Show tab `to` (ctrl+tab, ctrl+1..9); the clipboard carries across.
    pub fn switch_tab(&mut self, to: usize) {
        if to >= self.tabs.len() || to == self.tab {
            return;
        }
        let here = (self.dir.clone(), self.selected().map(|e| e.name.clone()).unwrap_or_default());
        if let Some(t) = self.tabs.get_mut(self.tab) {
            *t = here;
        }
        self.tab = to;
        let (dir, name) = self.tabs[to].clone();
        self.usage = None;
        self.usage_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.go(dir);
        self.select_name(&name);
    }

    pub fn up(&mut self) {
        if self.find.is_some() {
            return self.end_find();
        }
        let Some(parent) = self.dir.parent().map(Path::to_path_buf) else { return };
        let name = self.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.dir = parent;
        self.sel = 0;
        self.filter.clear();
        self.marked.clear();
        self.reload();
        self.select_name(&name);
    }

    pub fn back(&mut self) {
        if let Some((dir, name)) = self.history.pop() {
            self.dir = dir;
            self.sel = 0;
            self.filter.clear();
            self.reload();
            self.select_name(&name);
        }
    }

    /// Text lines for the preview pane (computed lazily, cached).
    /// The selected picture, shrunk to at most 240 px; starts decoding when needed.
    pub fn picture(&self) -> Option<(u32, u32, Vec<[u8; 3]>)> {
        let path = self.selected_path().filter(|p| is_picture(p))?;
        let mut pic = self.picture.lock().unwrap();
        if pic.path.as_ref() == Some(&path) {
            return pic.pixels.clone();
        }
        pic.path = Some(path.clone());
        pic.pixels = None;
        pic.failed = false;
        let shared = self.picture.clone();
        let stale = self.stale.clone();
        std::thread::spawn(move || {
            let decoded = image::open(&path).ok().map(|img| {
                let small = img.thumbnail(240, 240).to_rgb8();
                let (w, h) = small.dimensions();
                (w, h, small.pixels().map(|p| p.0).collect::<Vec<_>>())
            });
            let mut pic = shared.lock().unwrap();
            // only if the selection did not move on meanwhile
            if pic.path.as_ref() == Some(&path) {
                pic.failed = decoded.is_none();
                pic.pixels = decoded;
            }
            drop(pic);
            *stale.lock().unwrap() = true;
        });
        None
    }

    pub fn preview_lines(&self, max: usize) -> Vec<String> {
        let Some(path) = self.selected_path() else { return Vec::new() };
        if let Some((p, lines)) = self.preview.borrow().as_ref() {
            if *p == path {
                return lines.clone();
            }
        }
        let mut lines = preview(&path, max);
        // in the trash, say where it came from
        if in_trash(&self.dir) {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if let (Some(from), Some(slot)) = (trashed_from(&name), lines.get_mut(1)) {
                *slot = crate::i18n::tf("from {}", &[&from.display().to_string()]);
            }
        }
        *self.preview.borrow_mut() = Some((path, lines.clone()));
        lines
    }

    /// Two panes side by side, or one. The panes are the first two tabs;
    /// a second tab is opened on the same folder when there is none.
    pub fn toggle_dual(&mut self) {
        self.dual = !self.dual;
        if self.dual {
            if self.tabs.len() < 2 {
                self.new_tab();
            } else if self.tab > 1 {
                self.switch_tab(0);
            }
        }
        self.other.borrow_mut().take();
    }

    /// The tab shown in the other pane, in two-pane mode.
    pub fn other_tab(&self) -> Option<usize> {
        (self.dual && self.tabs.len() >= 2).then_some(if self.tab == 0 { 1 } else { 0 })
    }

    /// The other pane's folder and what it holds (read again when it changed).
    pub fn other_listing(&self) -> Option<(PathBuf, Vec<Entry>)> {
        let dir = self.tabs[self.other_tab()?].0.clone();
        let mut cache = self.other.borrow_mut();
        if cache.as_ref().is_none_or(|(d, h, _)| *d != dir || *h != self.hidden) {
            let list = read_dir(&dir).unwrap_or_default().into_iter().filter(|e| self.hidden || !e.name.starts_with('.')).collect();
            *cache = Some((dir.clone(), self.hidden, list));
        }
        cache.as_ref().map(|(d, _, l)| (d.clone(), l.clone()))
    }

    /// Switch panes in two-pane mode.
    pub fn switch_pane(&mut self) {
        if let Some(o) = self.other_tab() {
            self.switch_tab(o);
        }
    }

    /// The thumbnail of a shown entry, when it can have one (asked for if not ready).
    pub fn thumb(&self, e: &Entry) -> Option<crate::thumbs::Pixels> {
        let path = self.dir.join(&e.name);
        if e.dir || !crate::thumbs::can_thumb(&path) {
            return None;
        }
        let mtime = e.modified.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
        crate::thumbs::get(&path, mtime)
    }

    fn move_sel(&mut self, d: isize) {
        let n = self.shown.len() as isize;
        if n > 0 {
            self.sel = (self.sel as isize + d).clamp(0, n - 1) as usize;
        }
    }
}

/// "rwxr-xr-x ozi", as ls shows it.
fn owner_and_mode(meta: &std::fs::Metadata) -> String {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let m = meta.permissions().mode();
    let mut s = String::new();
    for shift in [6, 3, 0] {
        let b = (m >> shift) & 7;
        s.push(if b & 4 != 0 { 'r' } else { '-' });
        s.push(if b & 2 != 0 { 'w' } else { '-' });
        s.push(if b & 1 != 0 { 'x' } else { '-' });
    }
    let user = crate::tasks::users().remove(&meta.uid()).unwrap_or_else(|| meta.uid().to_string());
    format!("{s} {user}")
}

fn preview(path: &Path, max: usize) -> Vec<String> {
    let Ok(meta) = std::fs::metadata(path) else { return vec![crate::i18n::t("(unreadable)").into()] };
    if meta.is_dir() {
        let mut v: Vec<String> = match std::fs::read_dir(path) {
            Ok(rd) => rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect(),
            Err(e) => return vec![e.to_string()],
        };
        v.sort_by_key(|n| n.to_lowercase());
        let n = v.len();
        let mut out = vec![crate::i18n::tf("{} items   {}", &[&n.to_string(), &owner_and_mode(&meta)])];
        out.push(String::new());
        out.extend(v.into_iter().take(max.saturating_sub(2)));
        return out;
    }
    let mut out = vec![format!("{}   {}   {}", human(meta.len()), owner_and_mode(&meta), when(meta.modified().ok())), String::new()];
    // text: the first lines; anything with NUL bytes is binary
    let mut buf = vec![0u8; 8192];
    let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut buf)).unwrap_or(0);
    buf.truncate(n);
    if buf.contains(&0) {
        let kind = mime_guess(path, &buf);
        out.push(kind.to_string());
        return out;
    }
    let text = String::from_utf8_lossy(&buf);
    out.extend(text.lines().take(max.saturating_sub(2)).map(|l| l.replace('\t', "    ")));
    out
}

fn mime_guess(path: &Path, head: &[u8]) -> &'static str {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if head.starts_with(b"\x89PNG") || head.starts_with(b"\xff\xd8") || head.starts_with(b"GIF8") || ext == "webp" {
        "image"
    } else if head.starts_with(b"%PDF") {
        "pdf document"
    } else if head.starts_with(b"PK") {
        "zip archive"
    } else if head.starts_with(b"\x7fELF") {
        "program"
    } else if ["mp4", "mkv", "webm", "mov", "avi"].contains(&ext.as_str()) {
        "video"
    } else if ["mp3", "flac", "ogg", "opus", "wav", "m4a"].contains(&ext.as_str()) {
        "audio"
    } else {
        "binary file"
    }
}

/// $VISUAL, $EDITOR, else the first of nvim, vim, nano, vi that is installed.
fn editor() -> Vec<String> {
    if let Some(e) = ["VISUAL", "EDITOR"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty())) {
        return e.split_whitespace().map(String::from).collect();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    ["nvim", "vim", "nano", "vi"]
        .iter()
        .find(|e| std::env::split_paths(&path).any(|d| d.join(e).is_file()))
        .map(|e| vec![e.to_string()])
        .unwrap_or_else(|| vec!["vi".into()])
}

/// The terminal started in `dir`, optionally running a program.
pub fn terminal_command(terminal: &[String], dir: &Path, run: Option<Vec<String>>) -> Vec<String> {
    let mut cmd = terminal.to_vec();
    let bin = cmd.first().map(|t| t.rsplit('/').next().unwrap_or("").to_string()).unwrap_or_default();
    let dir = dir.to_string_lossy().into_owned();
    // (folder flag, flag before the program or None when it is positional)
    let (dir_flag, run_flag) = match bin.as_str() {
        "kitty" => (Some("--directory"), None),
        "foot" | "footclient" => (Some("--working-directory"), None),
        "alacritty" => (Some("--working-directory"), Some("-e")),
        "nanterm" => (Some("-d"), Some("-e")),
        "wezterm" => {
            cmd.extend(["start".into(), "--cwd".into(), dir.clone()]);
            (None, None)
        }
        _ => (None, Some("-e")),
    };
    if let Some(f) = dir_flag {
        cmd.push(f.into());
        cmd.push(dir);
    }
    if let Some(run) = run {
        if let Some(f) = run_flag {
            cmd.push(f.into());
        }
        cmd.extend(run);
    }
    cmd
}

/// Copy a file or a folder tree.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(from)?;
        std::os::unix::fs::symlink(target, to)
    } else if meta.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

/// Bytes under a path (symlinks count as themselves).
pub fn tree_size(p: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(p) else { return 0 };
    if meta.is_dir() {
        std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| tree_size(&e.path())).sum()).unwrap_or(0)
    } else {
        meta.len()
    }
}

fn cancelled() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::Interrupted, crate::i18n::t("cancelled"))
}

/// copy_tree, counting bytes into `prog` and stopping when it is cancelled
/// (the half-written file goes).
fn copy_tree_counted(from: &Path, to: &Path, prog: &Shared) -> std::io::Result<()> {
    use std::io::{Read, Write};
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(from)?;
        return std::os::unix::fs::symlink(target, to);
    }
    if meta.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy_tree_counted(&e.path(), &to.join(e.file_name()), prog)?;
        }
        return std::fs::set_permissions(to, meta.permissions());
    }
    if let Some(p) = prog.lock().unwrap().as_mut() {
        p.file = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    }
    let mut src = std::fs::File::open(from)?;
    let mut dst = std::fs::File::create(to)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if prog.lock().unwrap().as_ref().is_some_and(|p| p.cancel) {
            drop(dst);
            let _ = std::fs::remove_file(to);
            return Err(cancelled());
        }
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        dst.write_all(&buf[..n])?;
        if let Some(p) = prog.lock().unwrap().as_mut() {
            p.done += n as u64;
        }
    }
    dst.set_permissions(meta.permissions())?;
    Ok(())
}

/// Copy (or move: rename when it can, else copy and delete) `paths` into
/// `dir`, with progress. Returns how many went.
pub fn paste(paths: &[PathBuf], dir: &Path, cut: bool, prog: &Shared) -> Result<usize, String> {
    // a move within one file system is a rename: no bytes to count
    let mut left: Vec<(PathBuf, PathBuf)> = Vec::new();
    for p in paths {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let to = free_name(dir, &name);
        if cut && std::fs::rename(p, &to).is_ok() {
            continue;
        }
        left.push((p.clone(), to));
    }
    let total = left.iter().map(|(p, _)| tree_size(p)).sum();
    *prog.lock().unwrap() = Some(Progress { total, started: Some(std::time::Instant::now()), ..Default::default() });
    let r = (|| {
        for (p, to) in &left {
            if let Err(e) = copy_tree_counted(p, to, prog) {
                // a folder half copied goes too
                if to.is_dir() {
                    let _ = std::fs::remove_dir_all(to);
                }
                return Err(if e.kind() == std::io::ErrorKind::Interrupted { e.to_string() } else { format!("{}: {e}", p.display()) });
            }
            if cut {
                let gone = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
                gone.map_err(|e| format!("{}: {e}", p.display()))?;
            }
        }
        Ok(paths.len())
    })();
    *prog.lock().unwrap() = None;
    r
}

/// "name", "name (2)", "name (3)" ... the first that does not exist yet.
/// A new name from a pattern: `{name}` is the old name without its
/// extension, `{ext}` its extension, a run of `#` the file's number
/// (1, 2, ... padded to as many digits as there are #).
pub fn pattern_name(pattern: &str, old: &str, n: usize) -> String {
    let (stem, ext) = match old.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, e),
        _ => (old, ""),
    };
    let mut out = pattern.replace("{name}", stem).replace("{ext}", ext);
    // the longest run of # first, so "##" inside "###" is not split
    if let Some(run) = (1..=out.chars().filter(|c| *c == '#').count()).rev().map(|k| "#".repeat(k)).find(|r| out.contains(r.as_str())) {
        out = out.replacen(&run, &format!("{n:0w$}", w = run.len()), 1);
    }
    // no extension: no dangling dot
    out.trim_end_matches('.').to_string()
}

/// Rename `paths` (in their order) by a pattern. Nothing moves if any new
/// name is empty, repeats or would replace a file outside the set. Names
/// go through temporary ones, so a.txt → b.txt, b.txt → a.txt works.
fn batch_rename(paths: &[PathBuf], pattern: &str) -> Result<usize, String> {
    if pattern.contains('/') {
        return Err(crate::i18n::t("a name cannot hold '/'").into());
    }
    let mut plan: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (i, p) in paths.iter().enumerate() {
        let old = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let new = pattern_name(pattern, &old, i + 1);
        if new.is_empty() {
            return Err(crate::i18n::t("the pattern gives an empty name").into());
        }
        let to = p.parent().unwrap_or(Path::new("/")).join(&new);
        if plan.iter().any(|(_, t)| *t == to) {
            return Err(crate::i18n::tf("two files would be named {}", &[&new]));
        }
        if to.symlink_metadata().is_ok() && !paths.contains(&to) {
            return Err(crate::i18n::tf("{} already exists", &[&new]));
        }
        plan.push((p.clone(), to));
    }
    let plan: Vec<_> = plan.into_iter().filter(|(a, b)| a != b).collect();
    let mut moved = Vec::new();
    for (i, (from, _)) in plan.iter().enumerate() {
        let tmp = from.with_file_name(format!(".nande-rename-{}-{i}", std::process::id()));
        if let Err(e) = std::fs::rename(from, &tmp) {
            // put back what already moved
            for (from, tmp) in moved.iter().rev() {
                let _ = std::fs::rename(tmp, from);
            }
            return Err(e.to_string());
        }
        moved.push((from.clone(), tmp));
    }
    for ((_, tmp), (_, to)) in moved.iter().zip(plan.iter()) {
        std::fs::rename(tmp, to).map_err(|e| e.to_string())?;
    }
    Ok(plan.len())
}

/// Two files side by side as a unified diff, in the text viewer.
fn compare(a: &Path, b: &Path) -> Result<Viewer, String> {
    let out = std::process::Command::new("diff")
        .args(["-u", "--label"])
        .arg(a.file_name().unwrap_or_default())
        .arg("--label")
        .arg(b.file_name().unwrap_or_default())
        .arg(a)
        .arg(b)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| crate::i18n::tf("cannot run diff: {}", &[&e.to_string()]))?;
    // diff says 0 same, 1 different, 2 trouble
    let lines: Vec<String> = match out.status.code() {
        Some(0) => vec![crate::i18n::t("the two files are the same").to_string()],
        Some(1) => String::from_utf8_lossy(&out.stdout).lines().map(|l| l.replace('\t', "    ")).collect(),
        _ => return Err(String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("diff failed").to_string()),
    };
    Ok(Viewer { path: a.to_path_buf(), lines, top: 0, search: None, typing: false, hits: Vec::new() })
}

pub fn free_name(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (2..).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|p| !p.exists()).unwrap()
}

/// Move to the freedesktop trash: files/ plus an info/ record.
pub fn trash(path: &Path) -> std::io::Result<()> {
    let base = home().join(".local/share/Trash");
    let (files, info) = (base.join("files"), base.join("info"));
    std::fs::create_dir_all(&files)?;
    std::fs::create_dir_all(&info)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let dest = free_name(&files, &name);
    let dest_name = dest.file_name().unwrap().to_string_lossy().into_owned();
    let abs = std::fs::canonicalize(path)?;
    let date = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
    // the spec wants Path URL-escaped
    std::fs::write(info.join(format!("{dest_name}.trashinfo")), format!("[Trash Info]\nPath={}\nDeletionDate={date}\n", percent_encode(&abs.to_string_lossy())))?;
    if std::fs::rename(path, &dest).is_err() {
        // another filesystem: copy, then remove
        copy_tree(path, &dest)?;
        if path.is_dir() {
            std::fs::remove_dir_all(path)?;
        } else {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}

const ARCHIVES: &[&str] = &[".tar.gz", ".tar.xz", ".tar.zst", ".tar.bz2", ".tgz", ".txz", ".tbz2", ".tar", ".zip", ".7z", ".rar", ".iso", ".cpio", ".jar", ".apk"];

/// Walk `root` for text files holding `needle` (case folded); `hit` gets
/// each one (path relative to root, whole path). Skips big and binary files,
/// caches and VCS folders; stops at `max` hits or when `stop` says so.
pub fn grep(root: &Path, needle: &str, hidden: bool, max: usize, stop: impl Fn() -> bool, mut hit: impl FnMut(String, &Path)) -> usize {
    use std::io::Read;
    const BIG: u64 = 2 * 1024 * 1024;
    let needle = needle.to_lowercase();
    if needle.is_empty() {
        return 0;
    }
    let (mut hits, mut seen) = (0, 0usize);
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if stop() {
                return hits;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if !hidden && name.starts_with('.') {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !matches!(name.as_str(), ".git" | "node_modules" | "target" | ".cache") {
                    stack.push(e.path());
                }
                continue;
            }
            if !ft.is_file() || e.metadata().map_or(true, |m| m.len() > BIG) {
                continue;
            }
            seen += 1;
            let mut buf = Vec::new();
            if std::fs::File::open(e.path()).and_then(|f| f.take(BIG).read_to_end(&mut buf)).is_err() {
                continue;
            }
            // a NUL early on: not text
            if buf[..buf.len().min(8192)].contains(&0) {
                continue;
            }
            if String::from_utf8_lossy(&buf).to_lowercase().contains(&needle) {
                let path = e.path();
                let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().into_owned();
                hit(rel, &path);
                hits += 1;
                if hits >= max {
                    return hits;
                }
            }
            if seen >= 200_000 {
                return hits;
            }
        }
    }
    hits
}

/// The name without its archive ending, if it is an archive bsdtar reads.
pub fn archive_stem(name: &str) -> Option<&str> {
    let lower = name.to_lowercase();
    ARCHIVES.iter().find(|e| lower.ends_with(*e) && lower.len() > e.len()).map(|e| &name[..name.len() - e.len()])
}

pub fn bsdtar(args: &[std::ffi::OsString]) -> Result<(), String> {
    let out = std::process::Command::new("bsdtar")
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("bsdtar: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(err.lines().last().unwrap_or("bsdtar failed").to_string())
    }
}

/// Extract an archive beside itself: one top-level item comes out as
/// itself, several go into a folder named after the archive.
fn extract(file: &Path, dir: &Path, stem: &str) -> Result<PathBuf, String> {
    let stem = stem.to_string();
    let tmp = free_name(dir, &format!(".{stem}.extracting"));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    if let Err(e) = bsdtar(&["-xf".into(), file.as_os_str().to_os_string(), "-C".into(), tmp.clone().into_os_string()]) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    let inside: Vec<PathBuf> = std::fs::read_dir(&tmp).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
    let to = match inside.as_slice() {
        [one] => {
            let name = one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(stem);
            let to = free_name(dir, &name);
            std::fs::rename(one, &to).map_err(|e| e.to_string())?;
            std::fs::remove_dir(&tmp).map_err(|e| e.to_string())?;
            to
        }
        _ => {
            let to = free_name(dir, &stem);
            std::fs::rename(&tmp, &to).map_err(|e| e.to_string())?;
            to
        }
    };
    Ok(to)
}

fn trash_dir() -> PathBuf {
    home().join(".local/share/Trash")
}

/// Is this the trash's files/ folder?
pub fn in_trash(dir: &Path) -> bool {
    dir == trash_dir().join("files")
}

/// Where a trashed file came from, by its .trashinfo record.
pub fn trashed_from(name: &str) -> Option<PathBuf> {
    let info = std::fs::read_to_string(trash_dir().join("info").join(format!("{name}.trashinfo"))).ok()?;
    let path = info.lines().find_map(|l| l.strip_prefix("Path="))?;
    Some(PathBuf::from(percent_decode(path)))
}

/// Put a trashed file back where it was (beside it, renamed, if the place is taken).
fn restore(path: &Path) -> std::io::Result<PathBuf> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let from = trashed_from(&name).ok_or_else(|| std::io::Error::other(format!("{name}: no trash record")))?;
    let parent = from.parent().map(Path::to_path_buf).unwrap_or_else(home);
    std::fs::create_dir_all(&parent)?;
    let to = if from.exists() { free_name(&parent, &from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name.clone())) } else { from };
    if std::fs::rename(path, &to).is_err() {
        copy_tree(path, &to)?;
        if path.is_dir() {
            std::fs::remove_dir_all(path)?;
        } else {
            std::fs::remove_file(path)?;
        }
    }
    let _ = std::fs::remove_file(trash_dir().join("info").join(format!("{name}.trashinfo")));
    Ok(to)
}

/// Delete a trashed file for good, with its record.
fn purge(path: &Path) -> std::io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if path.is_dir() && !path.is_symlink() {
        std::fs::remove_dir_all(path)?;
    } else {
        std::fs::remove_file(path)?;
    }
    let _ = std::fs::remove_file(trash_dir().join("info").join(format!("{name}.trashinfo")));
    Ok(())
}

impl Nan {
    /// Answer the open dialog with `paths` and close the panel.
    pub fn files_pick_finish(&mut self, paths: Vec<PathBuf>) {
        if let Some((_, reply)) = self.files.as_mut().and_then(|f| f.pick.take()) {
            reply.send(paths);
        }
        self.files = None;
    }

    /// FileManager1 calls and the portal's dialogs (xdg.rs).
    pub fn xdg_msg(&mut self, m: crate::xdg::Msg) {
        use crate::xdg::Msg;
        // nothing opens over the lock screen; a dialog is cancelled
        if self.lock.is_some() {
            return;
        }
        match m {
            Msg::Portal(m) => self.portal_msg(m),
            Msg::Show(paths) => {
                if let Some(p) = paths.first() {
                    self.files = Some(Files::showing(p));
                }
            }
            Msg::Props(path) => {
                let mut f = Files::showing(&path);
                if let Ok(p) = Props::open(path) {
                    f.props = Some(p);
                }
                self.files = Some(f);
            }
            Msg::Pick(req, reply) => {
                let mut f = Files::open(req.folder.clone().filter(|d| d.is_dir()));
                if req.save {
                    f.input = Some((Input::SaveName, req.name.clone()));
                    f.select(&req.name);
                }
                f.pick = Some((req, reply));
                f.refilter();
                // a dialog already open is cancelled by the drop
                self.files = Some(f);
            }
        }
    }

    pub fn toggle_files(&mut self) {
        self.files = match self.files {
            Some(_) => None,
            // from a terminal: start in its shell's folder
            None => Some(Files::open(self.focused_shell_dir())),
        };
    }

    fn files_worker(&mut self, label: &str, job: impl FnOnce() -> Result<String, String> + Send + 'static) {
        let Some(f) = self.files.as_ref() else { return };
        let (status, stale) = (f.status.clone(), f.stale.clone());
        *status.lock().unwrap() = Some((format!("{}..", crate::i18n::t(label)), false));
        std::thread::spawn(move || {
            let r = job();
            *status.lock().unwrap() = Some(match r {
                Ok(m) => (m, false),
                Err(e) => (e, true),
            });
            *stale.lock().unwrap() = true;
        });
    }

    /// Files dropped on the panel from an app: copied into the folder shown.
    pub fn files_drop(&mut self, paths: Vec<PathBuf>) {
        let Some(f) = self.files.as_ref() else { return };
        if paths.is_empty() {
            return;
        }
        if f.progress.lock().unwrap().is_some() {
            f.say(crate::i18n::t("a copy is already running"), true);
            return;
        }
        let (dir, prog) = (f.dir.clone(), f.progress.clone());
        self.files_worker("copying", move || {
            let n = paste(&paths, &dir, false, &prog)?;
            Ok(crate::i18n::tf("{} copied", &[&n.to_string()]))
        });
    }

    /// Is this point over the open file manager panel?
    pub fn over_files_panel(&self, pos: smithay::utils::Point<f64, smithay::utils::Logical>) -> bool {
        let (Some(f), Some(s)) = (self.files.as_ref(), self.screens.get(self.active)) else { return false };
        let local = pos - s.origin.to_f64();
        let (col, row) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        let hits = f.hits.borrow();
        hits.first().is_some_and(|(r, _)| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h)
    }

    /// The pointer's cell on the active screen.
    fn pointer_cell(&self) -> Option<(i32, i32)> {
        let s = self.screens.get(self.active)?;
        let local = self.pointer_loc - s.origin.to_f64();
        Some(((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32))
    }

    /// A click while the file manager is open: pick a place or a row; a
    /// second click on the same row opens it. True while it is open.
    pub fn files_click(&mut self, button: u32) -> bool {
        if self.files.is_none() {
            return false;
        }
        let Some((col, row)) = self.pointer_cell() else { return false };
        let f = self.files.as_mut().unwrap();
        if f.viewer.is_some() || f.input.is_some() || f.open_with.is_some() {
            return true;
        }
        let hit = f.hits.borrow().iter().rev().find(|(r, _)| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h).map(|h| h.1);
        const LEFT: u32 = 0x110;
        match hit {
            Some(Hit::Place(i)) if button == LEFT => {
                f.pane = Pane::Places;
                f.place = i;
                self.files_key(Keysym::Return, None, false);
            }
            Some(Hit::Row(i)) if button == LEFT => {
                f.pane = Pane::List;
                let double = f.last_click.is_some_and(|(t, r)| r == i && t.elapsed() < std::time::Duration::from_millis(450));
                f.sel = i.min(f.shown.len().saturating_sub(1));
                f.last_click = Some((std::time::Instant::now(), i));
                // a drag from here carries the marked files, or this one
                let paths = if f.marked.is_empty() { f.selected_path().into_iter().collect() } else { f.marked.clone() };
                self.files_press = Some((self.pointer_loc, paths));
                if double {
                    f.last_click = None;
                    self.files_key(Keysym::Return, None, false);
                }
            }
            // outside the panel: close it, like a menu
            None => self.files = None,
            _ => {}
        }
        true
    }

    /// The wheel over the file manager: three rows a click. True while it is open.
    pub fn files_wheel(&mut self, amount: f64) -> bool {
        let Some(f) = self.files.as_mut() else { return false };
        f.wheel += amount;
        while f.wheel.abs() >= 15.0 {
            let down = f.wheel > 0.0;
            f.wheel -= 15.0_f64.copysign(f.wheel);
            match f.viewer.as_mut() {
                Some(v) => {
                    v.top = if down { (v.top + 3).min(v.lines.len().saturating_sub(1)) } else { v.top.saturating_sub(3) };
                }
                None => f.move_sel(if down { 3 } else { -3 }),
            }
        }
        true
    }

    pub fn files_key(&mut self, sym: Keysym, ch: Option<char>, ctrl: bool) {
        let Some(f) = self.files.as_mut() else { return };
        if let Some(v) = f.viewer.as_mut() {
            // e from the viewer: edit the same file here, E in $EDITOR
            if !v.typing && ch == Some('e') {
                let path = v.path.clone();
                f.viewer = None;
                self.open_editor(Some(path));
                return;
            }
            if !v.typing && ch == Some('E') {
                let path = v.path.clone();
                let dir = path.parent().map(Path::to_path_buf).unwrap_or_else(home);
                let mut run = editor();
                run.push(path.to_string_lossy().into_owned());
                let cmd = terminal_command(&self.config.terminal, &dir, Some(run));
                self.spawn(&cmd);
                return;
            }
            if !v.key(sym, ch, 20) {
                f.viewer = None;
            }
            return;
        }
        // the properties box
        if let Some(p) = f.props.as_mut() {
            if let Some(text) = p.input.as_mut() {
                match sym {
                    Keysym::Escape => p.input = None,
                    Keysym::BackSpace => {
                        text.pop();
                    }
                    Keysym::Return | Keysym::KP_Enter => {
                        let who = text.trim().to_string();
                        p.input = None;
                        if who.is_empty() || who.contains(char::is_whitespace) {
                            return;
                        }
                        let path = p.path.clone();
                        f.props = None;
                        // our own files need nothing; others ask polkit for a password.
                        // "--": a name or file starting with '-' is not an option
                        // (pkexec runs chown as root)
                        self.files_worker("changing the owner", move || {
                            let target = path.to_string_lossy().into_owned();
                            let plain = std::process::Command::new("chown").args(["--", &who, &target]).stdin(std::process::Stdio::null()).output();
                            let out = match plain {
                                Ok(o) if o.status.success() => o,
                                _ => std::process::Command::new("pkexec").args(["chown", "--", &who, &target]).stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string())?,
                            };
                            if out.status.success() {
                                Ok(crate::i18n::tf("owner is now {}", &[&who]))
                            } else {
                                Err(String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("chown failed").to_string())
                            }
                        });
                    }
                    _ => {
                        if let Some(c) = ch.filter(|c| !c.is_control()) {
                            text.push(c);
                        }
                    }
                }
                return;
            }
            match sym {
                Keysym::Escape | Keysym::q | Keysym::P => f.props = None,
                Keysym::Left | Keysym::h => p.bit = if p.bit % 3 == 0 { p.bit + 2 } else { p.bit - 1 },
                Keysym::Right | Keysym::l => p.bit = if p.bit % 3 == 2 { p.bit - 2 } else { p.bit + 1 },
                Keysym::Up | Keysym::k => p.bit = (p.bit + 6) % 9,
                Keysym::Down | Keysym::j => p.bit = (p.bit + 3) % 9,
                Keysym::space | Keysym::Return | Keysym::KP_Enter => {
                    if let Err(e) = p.toggle() {
                        let msg = crate::i18n::tf("cannot change it: {}", &[&e]);
                        f.say(msg, true);
                    }
                    f.reload();
                }
                Keysym::o => p.input = Some(format!("{}:{}", p.owner, p.group)),
                _ => {}
            }
            return;
        }
        // choosing an app to open the file with
        if let Some(o) = f.open_with.as_mut() {
            match sym {
                Keysym::Up | Keysym::k => o.sel = o.sel.saturating_sub(1),
                Keysym::Down | Keysym::j => o.sel = (o.sel + 1).min(o.apps.len().saturating_sub(1)),
                Keysym::Return | Keysym::KP_Enter | Keysym::d => {
                    let Some(app) = o.apps.get(o.sel).cloned() else {
                        f.open_with = None;
                        return;
                    };
                    let path = o.path.to_string_lossy().into_owned();
                    let mime = o.mime.clone();
                    let dir = f.dir.clone();
                    f.open_with = None;
                    // d: also make it the default for this type
                    if sym == Keysym::d {
                        let ok = crate::launcher::xdg_mime(&["default", &format!("{}.desktop", app.id), &mime]).is_some();
                        f.say(if ok { crate::i18n::tf("{} opens {} from now on", &[&app.name, &mime]) } else { crate::i18n::t("xdg-mime failed").into() }, !ok);
                    }
                    let cmd = crate::launcher::exec_with_file(&app.exec, &path);
                    if app.terminal {
                        let run = vec!["/bin/sh".into(), "-c".into(), cmd];
                        self.spawn(&terminal_command(&self.config.terminal, &dir, Some(run)));
                    } else {
                        self.spawn(&["/bin/sh".into(), "-c".into(), cmd]);
                    }
                }
                _ => f.open_with = None,
            }
            return;
        }
        // text entry: filter, rename, new folder, confirm
        if let Some((kind, text)) = f.input.as_mut() {
            let kind = kind.clone();
            match sym {
                Keysym::Escape => {
                    if kind == Input::Filter {
                        f.filter.clear();
                        f.refilter();
                    }
                    f.input = None;
                }
                Keysym::Return | Keysym::KP_Enter => {
                    // a password keeps its spaces
                    let raw = std::mem::take(text);
                    let text = raw.trim().to_string();
                    f.input = None;
                    match kind {
                        Input::Filter => {}
                        Input::Find => {
                            // #tag: files with that tag; "text: files holding the text
                            if text == "#" {
                                let all = crate::tags::load().all();
                                let list: Vec<String> = all.iter().map(|(t, n)| format!("#{t} ({n})")).collect();
                                f.say(if list.is_empty() { crate::i18n::t("no tags yet: # on a file gives it some").to_string() } else { list.join("  ") }, false);
                            } else if let Some(tag) = text.strip_prefix('#').filter(|t| !t.is_empty()) {
                                f.show_tagged(tag);
                            } else if let Some(words) = text.strip_prefix('"').map(|w| w.trim_end_matches('"')).filter(|w| !w.is_empty()) {
                                if self.config.general.content_search == Some(true) {
                                    f.start_grep(words.to_string());
                                } else {
                                    f.say(crate::i18n::t("looking inside files is off: content_search = true under [general] turns it on"), true);
                                }
                            } else if !text.is_empty() {
                                f.start_find(text);
                            }
                        }
                        Input::Tags => {
                            let targets = f.targets();
                            match crate::tags::set(&targets, &text) {
                                Ok(()) => {
                                    f.marked.clear();
                                    let tags = crate::tags::clean(&text);
                                    f.say(if tags.is_empty() { crate::i18n::tf("tags taken off {}", &[&targets.len().to_string()]) } else { crate::i18n::tf("{} tagged {}", &[&targets.len().to_string(), &tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" ")]) }, false);
                                }
                                Err(e) => f.say(crate::i18n::tf("tags: {}", &[&e.to_string()]), true),
                            }
                        }
                        Input::Rename => {
                            if let Some(p) = f.selected_path().filter(|_| !text.is_empty() && !text.contains('/')) {
                                // beside the file (find results live below dir, recent ones anywhere)
                                let to = p.parent().unwrap_or(&f.dir).join(&text);
                                match std::fs::rename(&p, &to) {
                                    Ok(()) => {
                                        crate::tags::rename(&p, &to);
                                        f.reload();
                                        f.select_name(&text);
                                    }
                                    Err(e) => f.say(crate::i18n::tf("rename: {}", &[&e.to_string()]), true),
                                }
                            }
                        }
                        Input::BatchRename => {
                            let paths = f.marked.clone();
                            match batch_rename(&paths, &text) {
                                Ok(n) => {
                                    f.marked.clear();
                                    f.reload();
                                    f.say(crate::i18n::tf("{} renamed", &[&n.to_string()]), false);
                                }
                                Err(e) => f.say(crate::i18n::tf("rename: {}", &[&e]), true),
                            }
                        }
                        Input::NewFolder => {
                            if !text.is_empty() && !text.contains('/') {
                                match std::fs::create_dir(f.dir.join(&text)) {
                                    Ok(()) => {
                                        f.reload();
                                        f.select_name(&text);
                                    }
                                    Err(e) => f.say(crate::i18n::tf("new folder: {}", &[&e.to_string()]), true),
                                }
                            }
                        }
                        Input::Connect => match crate::netmount::normalize(&text) {
                            Some(uri) => f.input = Some((Input::Password(uri), String::new())),
                            None => f.say(crate::i18n::t("not a network address"), true),
                        },
                        Input::Password(uri) => self.files_worker("connecting", move || crate::netmount::mount(&uri, &raw)),
                        Input::SaveName => {
                            if !text.is_empty() && !text.contains('/') {
                                if let Some((r, _)) = f.pick.as_mut() {
                                    r.name = text.clone();
                                }
                                let to = f.dir.join(&text);
                                if to.exists() {
                                    f.input = Some((Input::Overwrite(to), String::new()));
                                } else {
                                    self.files_pick_finish(vec![to]);
                                }
                            }
                        }
                        Input::Confirm | Input::Purge | Input::Overwrite(_) => {}
                    }
                }
                Keysym::BackSpace => {
                    text.pop();
                    if kind == Input::Filter {
                        f.filter = text.clone();
                        f.refilter();
                    }
                }
                _ if kind == Input::Purge => {
                    let yes = matches!(ch, Some('y') | Some('Y') | Some('e') | Some('E'));
                    f.input = None;
                    if yes {
                        let targets = f.targets();
                        f.marked.clear();
                        self.files_worker("deleting", move || {
                            for p in &targets {
                                purge(p).map_err(|e| format!("{}: {e}", p.display()))?;
                            }
                            Ok(crate::i18n::tf("{} deleted for good", &[&targets.len().to_string()]))
                        });
                    }
                }
                // a save dialog over an existing file: no goes back to the name
                _ if matches!(kind, Input::Overwrite(_)) => {
                    let Input::Overwrite(path) = kind else { return };
                    if matches!(ch, Some('y') | Some('Y') | Some('e') | Some('E')) {
                        f.input = None;
                        self.files_pick_finish(vec![path]);
                    } else {
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        f.input = Some((Input::SaveName, name));
                    }
                }
                _ if kind == Input::Confirm => {
                    let yes = matches!(ch, Some('y') | Some('Y') | Some('e') | Some('E'));
                    f.input = None;
                    if yes {
                        let targets = f.targets();
                        f.marked.clear();
                        self.files_worker("moving to trash", move || {
                            for p in &targets {
                                trash(p).map_err(|e| format!("{}: {e}", p.display()))?;
                            }
                            Ok(crate::i18n::tf("{} moved to the trash", &[&targets.len().to_string()]))
                        });
                    }
                }
                _ => {
                    if let Some(c) = ch.filter(|c| !c.is_control()) {
                        text.push(c);
                        if kind == Input::Filter {
                            f.filter = text.clone();
                            f.sel = 0;
                            f.refilter();
                        }
                    }
                }
            }
            return;
        }

        // an app's open / save dialog
        if let Some((req, _)) = f.pick.as_mut() {
            let enter = matches!(sym, Keysym::Return | Keysym::KP_Enter);
            // ctrl+f: the next file type
            if ctrl && matches!(sym, Keysym::f | Keysym::F) && !req.filters.is_empty() {
                req.filter = (req.filter + 1) % req.filters.len();
                f.refilter();
                return;
            }
            let (save, folder, multiple, name) = (req.save, req.directory, req.multiple, req.name.clone());
            // ctrl+s: back to the name box
            if ctrl && matches!(sym, Keysym::s | Keysym::S) && save {
                f.input = Some((Input::SaveName, name));
                return;
            }
            if f.pane == Pane::List && enter {
                let sel = f.selected().cloned();
                // ctrl+enter: this folder (a folder dialog), the name box (save)
                if ctrl || (folder && sel.is_none()) {
                    if folder {
                        let target = match &sel {
                            Some(e) if e.dir && !ctrl => f.dir.join(&e.name),
                            _ => f.dir.clone(),
                        };
                        return self.files_pick_finish(vec![target]);
                    }
                    if save {
                        f.input = Some((Input::SaveName, name));
                        return;
                    }
                }
                match sel {
                    Some(e) if !e.dir && save => {
                        f.input = Some((Input::Overwrite(f.dir.join(&e.name)), String::new()));
                        return;
                    }
                    Some(e) if !e.dir && !folder => {
                        let picked: Vec<PathBuf> = if multiple && !f.marked.is_empty() {
                            f.marked.iter().filter(|p| !p.is_dir()).cloned().collect()
                        } else {
                            vec![f.dir.join(&e.name)]
                        };
                        return self.files_pick_finish(picked);
                    }
                    // a folder: go in, below
                    _ => {}
                }
            }
        }

        if f.pane == Pane::Places {
            let places = places();
            match sym {
                Keysym::Escape | Keysym::q => self.files = None,
                Keysym::Up | Keysym::k => f.place = f.place.saturating_sub(1),
                Keysym::Down | Keysym::j => f.place = (f.place + 1).min(places.len() - 1),
                Keysym::Tab | Keysym::Right | Keysym::l => f.pane = Pane::List,
                // eject a mounted disk, disconnect a network share
                Keysym::u => {
                    let Some((name, path)) = places.get(f.place).cloned() else { return };
                    let net = name.starts_with('⇄');
                    if !name.starts_with('⏏') && !net {
                        return;
                    }
                    if f.dir.starts_with(&path) {
                        f.go(home());
                        f.pane = Pane::Places;
                    }
                    if net {
                        self.files_worker("disconnecting", move || crate::netmount::unmount(&path));
                    } else {
                        self.files_worker("ejecting", move || crate::disks::eject(&path));
                    }
                }
                // connect to a server: sftp://, smb://, ftp://, dav://
                Keysym::c => f.input = Some((Input::Connect, String::new())),
                Keysym::Return | Keysym::KP_Enter => {
                    if let Some((name, p)) = places.get(f.place) {
                        if name == RECENT {
                            f.show_recent();
                        } else if name == STARRED {
                            f.show_tagged(crate::tags::STAR);
                        } else {
                            f.go(p.clone());
                        }
                        f.pane = Pane::List;
                    }
                }
                _ => {}
            }
            return;
        }

        // tabs, before the list's own keys (tab alone switches panes)
        if ctrl {
            let n = f.tabs.len();
            match sym {
                Keysym::t | Keysym::T => return f.new_tab(),
                Keysym::w | Keysym::W => {
                    if !f.close_tab() {
                        self.files = None;
                    }
                    return;
                }
                Keysym::Tab | Keysym::Page_Down => return f.switch_tab((f.tab + 1) % n),
                Keysym::ISO_Left_Tab | Keysym::Page_Up => return f.switch_tab((f.tab + n - 1) % n),
                _ if (Keysym::_1.raw()..=Keysym::_9.raw()).contains(&sym.raw()) => {
                    return f.switch_tab((sym.raw() - Keysym::_1.raw()) as usize);
                }
                _ => {}
            }
        }
        let page = 10;
        let copying = f.progress.lock().unwrap().is_some();
        match sym {
            // esc stops a copy first
            Keysym::Escape if copying => {
                if let Some(p) = f.progress.lock().unwrap().as_mut() {
                    p.cancel = true;
                }
            }
            Keysym::Escape if !f.marked.is_empty() => f.marked.clear(),
            Keysym::Escape if f.find.is_some() => f.end_find(),
            Keysym::Escape | Keysym::q => self.files = None,
            // the grid: up and down by a row of tiles, left and right by one
            Keysym::Up | Keysym::k if f.grid => f.move_sel(-(f.grid_cols.get().max(1) as isize)),
            Keysym::Down | Keysym::j if f.grid => f.move_sel(f.grid_cols.get().max(1) as isize),
            Keysym::Left | Keysym::h if f.grid => f.move_sel(-1),
            Keysym::Right | Keysym::l if f.grid => f.move_sel(1),
            Keysym::Up | Keysym::k => f.move_sel(-1),
            Keysym::Down | Keysym::j => f.move_sel(1),
            Keysym::Page_Up => f.move_sel(-page),
            Keysym::Page_Down => f.move_sel(page),
            Keysym::Home | Keysym::g => f.sel = 0,
            Keysym::End | Keysym::G => f.sel = f.shown.len().saturating_sub(1),
            Keysym::Tab if f.dual => f.switch_pane(),
            Keysym::Tab => f.pane = Pane::Places,
            // two panes: F5 copies, F6 moves the marked files (or this one) across
            Keysym::F5 | Keysym::F6 if f.dual => {
                let cut = sym == Keysym::F6;
                let paths = f.targets();
                let Some(dir) = f.other_tab().map(|o| f.tabs[o].0.clone()) else { return };
                if paths.is_empty() || dir == f.dir {
                    return;
                }
                if f.progress.lock().unwrap().is_some() {
                    f.say(crate::i18n::t("a copy is already running"), true);
                    return;
                }
                f.marked.clear();
                let prog = f.progress.clone();
                self.files_worker(if cut { "moving" } else { "copying" }, move || {
                    let n = paste(&paths, &dir, cut, &prog)?;
                    Ok(crate::i18n::tf(if cut { "{} moved" } else { "{} copied" }, &[&n.to_string()]))
                });
            }
            Keysym::BackSpace | Keysym::Left | Keysym::h => f.up(),
            Keysym::Return | Keysym::KP_Enter | Keysym::Right | Keysym::l => {
                let Some(e) = f.selected().cloned() else { return };
                let p = f.dir.join(&e.name);
                if e.dir {
                    f.go(p);
                } else if sym == Keysym::Return || sym == Keysym::KP_Enter {
                    self.spawn(&["xdg-open".into(), p.to_string_lossy().into_owned()]);
                }
            }
            Keysym::space => {
                // mark / unmark, then move down
                if let Some(p) = f.selected_path() {
                    match f.marked.iter().position(|m| *m == p) {
                        Some(i) => {
                            f.marked.remove(i);
                        }
                        None => f.marked.push(p),
                    }
                    f.move_sel(1);
                }
            }
            _ if ctrl && matches!(sym, Keysym::a | Keysym::A) => {
                f.marked = f.shown.iter().map(|&i| f.dir.join(&f.entries[i].name)).collect();
            }
            _ if ctrl && matches!(sym, Keysym::h | Keysym::H) => {
                f.hidden = !f.hidden;
                f.refilter();
            }
            _ if ctrl && matches!(sym, Keysym::d | Keysym::D) => f.toggle_dual(),
            _ => match ch {
                Some('.') => {
                    f.hidden = !f.hidden;
                    f.refilter();
                }
                Some('/') => f.input = Some((Input::Filter, f.filter.clone())),
                Some('z') | Some('Z') => f.grid = !f.grid,
                Some('s') | Some('S') => f.toggle_usage(),
                Some('f') | Some('F') => f.input = Some((Input::Find, f.find.clone().unwrap_or_default())),
                Some('~') => f.go(home()),
                Some('-') => f.back(),
                Some('c') | Some('y') => {
                    let t = f.targets();
                    f.say(crate::i18n::tf("{} copied", &[&t.len().to_string()]), false);
                    // apps can paste them too (the keyboard's way to drag a file into one)
                    let mimes = ["text/uri-list", "text/plain;charset=utf-8", "text/plain"].iter().map(|m| m.to_string()).collect();
                    smithay::wayland::selection::data_device::set_data_device_selection(
                        &self.display_handle,
                        &self.seat,
                        mimes,
                        std::sync::Arc::new(crate::dnd::uri_list(&t)),
                    );
                    f.clip = Some((t, false));
                    f.marked.clear();
                }
                Some('x') => {
                    let t = f.targets();
                    f.say(crate::i18n::tf("{} cut", &[&t.len().to_string()]), false);
                    f.clip = Some((t, true));
                    f.marked.clear();
                }
                Some('v') | Some('p') => {
                    let Some((paths, cut)) = f.clip.clone() else { return };
                    if cut {
                        f.clip = None;
                    }
                    if f.progress.lock().unwrap().is_some() {
                        f.say(crate::i18n::t("a copy is already running"), true);
                        return;
                    }
                    let (dir, prog) = (f.dir.clone(), f.progress.clone());
                    self.files_worker(if cut { "moving" } else { "copying" }, move || {
                        let n = paste(&paths, &dir, cut, &prog)?;
                        Ok(crate::i18n::tf(if cut { "{} moved" } else { "{} copied" }, &[&n.to_string()]))
                    });
                }
                Some('d') | Some('D') => {
                    let n = f.targets().len();
                    if n > 0 {
                        // in the trash, d deletes for good
                        let kind = if in_trash(&f.dir) { Input::Purge } else { Input::Confirm };
                        f.input = Some((kind, String::new()));
                    }
                }
                // in the trash, r puts things back
                Some('r') | Some('R') if in_trash(&f.dir) => {
                    let targets = f.targets();
                    f.marked.clear();
                    if !targets.is_empty() {
                        self.files_worker("restoring", move || {
                            let mut last = PathBuf::new();
                            for p in &targets {
                                last = restore(p).map_err(|e| format!("{}: {e}", p.display()))?;
                            }
                            Ok(match targets.len() {
                                1 => crate::i18n::tf("restored to {}", &[&last.display().to_string()]),
                                n => crate::i18n::tf("{} restored", &[&n.to_string()]),
                            })
                        });
                    }
                }
                // several marked: one pattern renames them all
                Some('r') | Some('R') if f.marked.len() > 1 => f.input = Some((Input::BatchRename, "{name}-##.{ext}".into())),
                // two marked: what differs between them
                Some('=') => match f.marked.as_slice() {
                    [a, b] => match compare(a, b) {
                        Ok(v) => f.viewer = Some(v),
                        Err(e) => f.say(e, true),
                    },
                    _ => f.say(crate::i18n::t("mark two files to compare them"), true),
                },
                Some('r') | Some('R') => {
                    if let Some(e) = f.selected() {
                        let name = e.name.clone();
                        f.input = Some((Input::Rename, name));
                    }
                }
                Some('n') | Some('N') => f.input = Some((Input::NewFolder, String::new())),
                // star the marked files (or this one); a second time takes it off
                Some('*') => {
                    let t = f.targets();
                    if !t.is_empty() {
                        match crate::tags::toggle_star(&t) {
                            Ok(on) => f.say(crate::i18n::tf(if on { "{} starred" } else { "{} no longer starred" }, &[&t.len().to_string()]), false),
                            Err(e) => f.say(crate::i18n::tf("tags: {}", &[&e.to_string()]), true),
                        }
                        f.marked.clear();
                    }
                }
                // tags: typed as words, "#" optional
                Some('#') => {
                    let t = f.targets();
                    if let Some(first) = t.first() {
                        let now = crate::tags::load().of(first).iter().filter(|x| *x != crate::tags::STAR).cloned().collect::<Vec<_>>().join(" ");
                        f.input = Some((Input::Tags, now));
                    }
                }
                // a terminal in this folder
                Some('t') | Some('T') => {
                    let cmd = terminal_command(&self.config.terminal, &f.dir, None);
                    self.spawn(&cmd);
                }
                // archives: extract the selected one, or pack the marked into a zip
                Some('a') | Some('A') => {
                    let targets = f.targets();
                    if targets.is_empty() {
                        return;
                    }
                    let dir = f.dir.clone();
                    let single = (targets.len() == 1).then(|| targets[0].clone());
                    let stem = single.as_ref().and_then(|p| p.file_name()).and_then(|n| archive_stem(&n.to_string_lossy()).map(str::to_string));
                    f.marked.clear();
                    match (single, stem) {
                        (Some(file), Some(stem)) => {
                            self.files_worker("extracting", move || {
                                let to = extract(&file, &dir, &stem)?;
                                Ok(crate::i18n::tf("extracted {}", &[&to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()]))
                            });
                        }
                        _ => {
                            let base = match targets.as_slice() {
                                [one] => one.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "archive".into()),
                                _ => dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "archive".into()),
                            };
                            self.files_worker("packing", move || {
                                let out = free_name(&dir, &format!("{base}.zip"));
                                let mut args: Vec<std::ffi::OsString> = vec!["-a".into(), "-cf".into(), out.clone().into_os_string(), "-C".into(), dir.clone().into_os_string(), "--".into()];
                                args.extend(targets.iter().filter_map(|p| p.file_name().map(|n| n.to_os_string())));
                                bsdtar(&args)?;
                                Ok(crate::i18n::tf("packed into {}", &[&out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()]))
                            });
                        }
                    }
                }
                // the full path(s) to the clipboard
                Some('Y') => {
                    let paths: Vec<String> = f.targets().iter().map(|p| p.to_string_lossy().into_owned()).collect();
                    if !paths.is_empty() {
                        let text = paths.join("\n");
                        f.say(if paths.len() == 1 { crate::i18n::tf("copied {}", &[&text]) } else { crate::i18n::tf("{} paths copied", &[&paths.len().to_string()]) }, false);
                        self.spawn(&["wl-copy".into(), "--".into(), text]);
                    }
                }
                // bookmark this folder (shared with GTK file dialogs)
                Some('b') | Some('B') => {
                    let dir = f.dir.clone();
                    match toggle_bookmark(&dir) {
                        Ok(true) => f.say(crate::i18n::tf("{} bookmarked", &[&dir.display().to_string()]), false),
                        Ok(false) => f.say(crate::i18n::tf("{} no longer bookmarked", &[&dir.display().to_string()]), false),
                        Err(e) => f.say(crate::i18n::tf("bookmark: {}", &[&e.to_string()]), true),
                    }
                }
                // open with: pick an app for this file type
                Some('o') | Some('O') => {
                    let Some(e) = f.selected().filter(|e| !e.dir) else { return };
                    let path = f.dir.join(&e.name);
                    let mime = crate::launcher::xdg_mime(&["query", "filetype", &path.to_string_lossy()])
                        .filter(|m| m.contains('/'))
                        .unwrap_or_else(|| "application/octet-stream".into());
                    let mut apps = crate::launcher::handlers(&mime);
                    if mime.starts_with("text/") || mime == "application/octet-stream" {
                        // any text editor will do for text
                        for h in crate::launcher::handlers("text/plain") {
                            if !apps.iter().any(|a| a.id == h.id) {
                                apps.push(h);
                            }
                        }
                    }
                    if apps.is_empty() {
                        f.say(crate::i18n::tf("no app opens {}", &[&mime]), true);
                    } else {
                        f.open_with = Some(OpenWith { path, mime, apps, sel: 0 });
                    }
                }
                // properties: permissions, owner, size
                Some('P') => {
                    let Some(e) = f.selected() else { return };
                    match Props::open(f.dir.join(&e.name)) {
                        Ok(p) => f.props = Some(p),
                        Err(err) => f.say(err, true),
                    }
                }
                // view a text file or a picture here
                Some('i') | Some('I') => {
                    let Some(e) = f.selected().filter(|e| !e.dir) else { return };
                    let path = f.dir.join(&e.name);
                    if crate::imageview::is_image(&path) {
                        self.open_image(&path);
                        return;
                    }
                    // an archive: its folders, without extracting; a font: a sample
                    if archive_stem(&e.name).is_some() || crate::fontview::is_font(&path) {
                        let opened: Result<Box<dyn crate::apps::App>, String> = if crate::fontview::is_font(&path) {
                            crate::fontview::FontView::open(path).map(|a| Box::new(a) as _)
                        } else {
                            crate::archive::Archive::open(path).map(|a| Box::new(a) as _)
                        };
                        match opened {
                            Ok(a) => self.app = Some(a),
                            Err(err) => f.say(err, true),
                        }
                        return;
                    }
                    match Viewer::open(path) {
                        Ok(v) => f.viewer = Some(v),
                        Err(err) => f.say(err, true),
                    }
                }
                // e: the built-in editor
                Some('e') => {
                    let Some(e) = f.selected().filter(|e| !e.dir) else { return };
                    let path = f.dir.join(&e.name);
                    self.open_editor(Some(path));
                }
                // E: $EDITOR, in a terminal
                Some('E') => {
                    let Some(e) = f.selected().filter(|e| !e.dir) else { return };
                    let path = f.dir.join(&e.name).to_string_lossy().into_owned();
                    let mut run = editor();
                    run.push(path);
                    let cmd = terminal_command(&self.config.terminal, &f.dir, Some(run));
                    self.spawn(&cmd);
                }
                _ => {}
            },
        }
    }

    /// Called from the overlay tick: reload after a worker finished.
    pub fn files_tick(&mut self) {
        if let Some(f) = self.files.as_mut() {
            if std::mem::take(&mut *f.stale.lock().unwrap()) {
                f.reload();
            }
            let resort = f.usage.as_ref().is_some_and(|u| std::mem::take(&mut u.lock().unwrap().changed));
            if resort {
                let keep = f.selected().map(|e| e.name.clone());
                f.refilter();
                if let Some(name) = keep {
                    f.select_name(&name);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grep_finds_text_not_binaries() {
        let d = std::env::temp_dir().join(format!("nande-grep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub/.git")).unwrap();
        std::fs::write(d.join("sub/a.txt"), "Some Secret here").unwrap();
        std::fs::write(d.join("b.bin"), b"secret\0\0").unwrap();
        std::fs::write(d.join("sub/.git/c"), "secret").unwrap();
        std::fs::write(d.join("other.txt"), "nothing").unwrap();
        let mut got = Vec::new();
        let n = grep(&d, "SECRET", true, 10, || false, |rel, _| got.push(rel));
        assert_eq!((n, got), (1, vec!["sub/a.txt".to_string()]));
        assert_eq!(grep(&d, "secret", true, 10, || true, |_, _| {}), 0, "stops when told");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn name_patterns() {
        assert_eq!(pattern_name("{name}-##.{ext}", "photo.jpg", 3), "photo-03.jpg");
        assert_eq!(pattern_name("trip ###", "x.png", 12), "trip 012");
        assert_eq!(pattern_name("{name}.{ext}", "README", 1), "README");
        assert_eq!(pattern_name("{name}.bak", ".bashrc", 1), ".bashrc.bak");
    }

    #[test]
    fn batch_rename_swaps_and_refuses_clashes() {
        let d = std::env::temp_dir().join(format!("nande-batch-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (a, b, c) = (d.join("a.txt"), d.join("b.txt"), d.join("c.txt"));
        std::fs::write(&a, "A").unwrap();
        std::fs::write(&b, "B").unwrap();
        std::fs::write(&c, "C").unwrap();
        // b then a, numbered: b → f-1, a → f-2
        assert_eq!(batch_rename(&[b.clone(), a.clone()], "f-#.{ext}").unwrap(), 2);
        assert_eq!(std::fs::read_to_string(d.join("f-1.txt")).unwrap(), "B");
        // a name of a file outside the set is never replaced
        assert!(batch_rename(&[d.join("f-1.txt")], "c.txt").is_err());
        assert!(batch_rename(&[d.join("f-1.txt"), d.join("f-2.txt")], "same").is_err());
        assert!(d.join("f-2.txt").exists(), "nothing moved after a refusal");
        let v = compare(&d.join("f-1.txt"), &c).unwrap();
        assert!(v.lines.iter().any(|l| l == "-B") && v.lines.iter().any(|l| l == "+C"), "{:?}", v.lines);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn trash_and_restore() {
        // a private HOME: trash() and restore() work under it
        let h = std::env::temp_dir().join(format!("nande-trash-{}", std::process::id()));
        let old = std::env::var_os("HOME");
        std::env::set_var("HOME", &h);
        let docs = h.join("my docs");
        std::fs::create_dir_all(&docs).unwrap();
        let file = docs.join("ç a.txt");
        std::fs::write(&file, "hi").unwrap();
        trash(&file).unwrap();
        assert!(!file.exists());
        let trashed = h.join(".local/share/Trash/files/ç a.txt");
        assert!(trashed.exists());
        assert_eq!(trashed_from("ç a.txt"), Some(file.clone()));
        // the place is taken: restored beside it
        std::fs::write(&file, "new").unwrap();
        let to = restore(&trashed).unwrap();
        assert_eq!(to, docs.join("ç a (2).txt"));
        assert!(!h.join(".local/share/Trash/info/ç a.txt.trashinfo").exists());
        match old {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        std::fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn extract_one_or_many() {
        let d = std::env::temp_dir().join(format!("nande-arc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("proj/sub")).unwrap();
        std::fs::write(d.join("proj/sub/a.txt"), "a").unwrap();
        std::fs::write(d.join("b.txt"), "b").unwrap();
        let s = |v: &[&str]| v.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        let one = d.join("one.zip");
        bsdtar(&[s(&["-a", "-cf"]), vec![one.clone().into_os_string()], s(&["-C"]), vec![d.clone().into_os_string()], s(&["proj"])].concat()).unwrap();
        let many = d.join("many.tar.gz");
        bsdtar(&[s(&["-a", "-cf"]), vec![many.clone().into_os_string()], s(&["-C"]), vec![d.clone().into_os_string()], s(&["proj", "b.txt"])].concat()).unwrap();
        // one folder inside: it comes out as itself, beside the original
        assert_eq!(extract(&one, &d, "one").unwrap(), d.join("proj (2)"));
        assert!(d.join("proj (2)/sub/a.txt").exists());
        assert_eq!(extract(&many, &d, "many").unwrap(), d.join("many"));
        assert!(d.join("many/b.txt").exists() && d.join("many/proj/sub/a.txt").exists());
        assert!(!std::fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".extracting")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn recent_parse() {
        let h = std::env::temp_dir().join(format!("nande-recent-{}", std::process::id()));
        std::fs::create_dir_all(&h).unwrap();
        let (a, b) = (h.join("old file.txt"), h.join("new&.txt"));
        std::fs::write(&a, "").unwrap();
        std::fs::write(&b, "").unwrap();
        let xbel = format!(
            "<xbel>\n<bookmark href=\"file://{}\" modified=\"2026-01-01T00:00:00Z\">\n</bookmark>\n<bookmark href=\"file://{}\" modified=\"2026-12-01T00:00:00Z\">\n</bookmark>\n<bookmark href=\"file:///gone\" modified=\"2026-12-02T00:00:00Z\"></bookmark></xbel>",
            percent_encode(&a.to_string_lossy()),
            percent_encode(&b.to_string_lossy()).replace('&', "&amp;")
        );
        let old = std::env::var_os("XDG_DATA_HOME");
        std::env::set_var("XDG_DATA_HOME", &h);
        std::fs::write(h.join("recently-used.xbel"), xbel).unwrap();
        assert_eq!(recent_files(10), vec![b.clone(), a.clone()]);
        match old {
            Some(v) => std::env::set_var("XDG_DATA_HOME", v),
            None => std::env::remove_var("XDG_DATA_HOME"),
        }
        std::fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn archives() {
        assert_eq!(archive_stem("a.tar.gz"), Some("a"));
        assert_eq!(archive_stem("Photos.ZIP"), Some("Photos"));
        assert_eq!(archive_stem("notes.txt"), None);
        assert_eq!(archive_stem(".zip"), None);
    }

    #[test]
    fn percent() {
        assert_eq!(percent_decode("/home/ozi/Masa%C3%BCst%C3%BC"), "/home/ozi/Masaüstü");
        assert_eq!(percent_encode("/home/ozi/Masaüstü a"), "/home/ozi/Masa%C3%BCst%C3%BC%20a");
        assert_eq!(percent_decode("/a%2"), "/a%2");
        assert_eq!(percent_decode("/a%üb"), "/a%üb");
    }

    #[test]
    fn paste_counts_and_cancels() {
        let base = std::env::temp_dir().join(format!("nande-paste-{}", std::process::id()));
        let (src, dst) = (base.join("src"), base.join("dst"));
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(src.join("a"), vec![1u8; 3000]).unwrap();
        std::fs::write(src.join("sub/b"), vec![2u8; 500]).unwrap();
        let prog: Shared = Arc::default();
        assert_eq!(tree_size(&src), 3500);
        assert_eq!(paste(std::slice::from_ref(&src), &dst, false, &prog), Ok(1));
        assert_eq!(std::fs::read(dst.join("src/sub/b")).unwrap().len(), 500);
        assert!(prog.lock().unwrap().is_none());
        // a cancelled copy leaves nothing behind
        *prog.lock().unwrap() = Some(Progress { cancel: true, ..Default::default() });
        let to = dst.join("again");
        let r = copy_tree_counted(&src, &to, &prog);
        if to.is_dir() {
            let _ = std::fs::remove_dir_all(&to);
        }
        assert_eq!(r.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
        assert!(!dst.join("again").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn props_toggle_bits() {
        use std::os::unix::fs::PermissionsExt;
        let p = std::env::temp_dir().join(format!("nande-props-{}", std::process::id()));
        std::fs::write(&p, "x").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut pr = Props::open(p.clone()).unwrap();
        assert_eq!(pr.mode, 0o644);
        assert_eq!(*pr.size.lock().unwrap(), Some((1, 1)));
        pr.bit = 2; // owner run
        pr.toggle().unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o744);
        pr.bit = 7; // others write
        pr.toggle().unwrap();
        assert_eq!(pr.mode, 0o746);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn free_names() {
        let d = std::env::temp_dir().join(format!("nande-files-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.txt"), "x").unwrap();
        assert_eq!(free_name(&d, "a.txt"), d.join("a (2).txt"));
        assert_eq!(free_name(&d, "b.txt"), d.join("b.txt"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn terminal_commands() {
        let d = Path::new("/tmp");
        let run = Some(vec!["vim".to_string(), "a".to_string()]);
        assert_eq!(terminal_command(&["kitty".into()], d, run.clone()), ["kitty", "--directory", "/tmp", "vim", "a"]);
        assert_eq!(terminal_command(&["nanterm".into()], d, run), ["nanterm", "-d", "/tmp", "-e", "vim", "a"]);
        assert_eq!(terminal_command(&["foot".into()], d, None), ["foot", "--working-directory", "/tmp"]);
    }

    #[test]
    fn sizes() {
        assert_eq!(human(512), "512B");
        assert_eq!(human(1536), "1.5K");
    }

    #[test]
    fn tabs_keep_their_folders() {
        let dir = std::env::temp_dir().join(format!("nande-tabs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a/x")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        let mut f = Files::open(Some(dir.join("a")));
        f.new_tab();
        assert_eq!((f.tabs.len(), f.tab), (2, 1));
        f.go(dir.join("b"));
        f.switch_tab(0);
        assert_eq!(f.dir, dir.join("a"));
        assert_eq!(f.selected().map(|e| e.name.as_str()), Some("x"));
        f.switch_tab(1);
        assert_eq!(f.dir, dir.join("b"));
        assert!(f.close_tab());
        assert_eq!((f.tabs.len(), f.tab, f.dir.clone()), (1, 0, dir.join("a")));
        assert!(!f.close_tab());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn usage_sorts_by_size() {
        let dir = std::env::temp_dir().join(format!("nande-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("big/inner")).unwrap();
        std::fs::write(dir.join("big/inner/a"), vec![0u8; 50_000]).unwrap();
        std::fs::write(dir.join("small"), vec![0u8; 10]).unwrap();
        std::fs::write(dir.join("mid"), vec![0u8; 1000]).unwrap();
        let mut f = Files::open(Some(dir.clone()));
        f.toggle_usage();
        for _ in 0..200 {
            if f.usage.as_ref().unwrap().lock().unwrap().done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        f.refilter();
        let names: Vec<&str> = f.shown.iter().map(|i| f.entries[*i].name.as_str()).collect();
        assert_eq!(names, ["big", "mid", "small"]);
        assert_eq!(f.usage.as_ref().unwrap().lock().unwrap().total(), 51_010);
        f.toggle_usage();
        assert!(f.usage.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
