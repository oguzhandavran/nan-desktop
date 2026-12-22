//! The desktop folder (XDG_DESKTOP_DIR) on the desktop itself, at the left
//! edge of the first screen, as an ASCII tree ("tree", the default), or over
//! the whole empty desktop as a live graph ("graph", graph.rs), or not at
//! all ("off"): `general.desk`. `general.desk_pin` (tree only)
//! (or the `desk_pin` action) keeps windows off it, else they cover it.
//!
//! Click a folder to open or close it, double click to open a file (with the
//! default app) or a folder (in the files panel); right click shows it in the
//! files panel; drag carries it into an app. The wheel scrolls the tree.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use crate::desktop::{ACCENT, BG, FAINT, FG, LINE, ORANGE, PURPLE, SUBTLE, YELLOW};
use crate::grid::{CellRect, Grid, Rgb};
use crate::state::Nan;

/// Rows kept at most (a desktop folder with a huge tree open).
const MAX_ROWS: usize = 2000;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    Tree,
    Graph,
}

impl View {
    pub fn from_config(s: Option<&str>) -> Option<View> {
        match s.unwrap_or("tree") {
            "off" | "none" | "" => None,
            "graph" => Some(View::Graph),
            _ => Some(View::Tree),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub dir: bool,
    /// tree lines in front of the name: "│  ├─ "
    pub prefix: String,
}

pub struct Desk {
    pub root: PathBuf,
    pub open: HashSet<PathBuf>,
    pub rows: Vec<Row>,
    stamps: Vec<(PathBuf, Option<SystemTime>)>,
    pub sel: Option<PathBuf>,
    pub scroll: usize,
    last_click: Option<(Instant, PathBuf)>,
    /// Click targets drawn this frame (screen 0), and the whole area.
    pub hits: RefCell<Vec<(CellRect, PathBuf)>>,
    pub area: std::cell::Cell<Option<CellRect>>,
    wheel: f64,
    /// the graph view, made when first shown
    pub graph: Option<crate::graph::Graph>,
    /// A folder of its own (the side drawer's), else the desktop folder.
    fixed: Option<PathBuf>,
}

/// XDG_DESKTOP_DIR from user-dirs.dirs, else ~/Desktop.
pub fn desktop_dir() -> PathBuf {
    let home = crate::files::home();
    let dirs = std::fs::read_to_string(home.join(".config/user-dirs.dirs")).unwrap_or_default();
    dirs.lines()
        .find_map(|l| l.strip_prefix("XDG_DESKTOP_DIR="))
        .map(|v| PathBuf::from(v.trim_matches('"').replace("$HOME", &home.to_string_lossy())))
        .filter(|p| *p != home)
        .unwrap_or_else(|| home.join("Desktop"))
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// A folder's entries: no hidden ones, folders first, by name.
pub fn list(dir: &Path) -> Vec<(String, bool)> {
    let mut v: Vec<(String, bool)> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') {
                        return None;
                    }
                    let dir = e.path().is_dir();
                    Some((name, dir))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    v
}

/// The rows of `dir` and its open folders, with tree lines.
pub fn build(dir: &Path, open: &HashSet<PathBuf>) -> Vec<Row> {
    fn walk(dir: &Path, open: &HashSet<PathBuf>, depth: usize, lead: &str, out: &mut Vec<Row>) {
        let entries = list(dir);
        let n = entries.len();
        for (i, (name, is_dir)) in entries.into_iter().enumerate() {
            if out.len() >= MAX_ROWS {
                return;
            }
            let last = i + 1 == n;
            let path = dir.join(&name);
            out.push(Row { path: path.clone(), name, depth, dir: is_dir, prefix: format!("{lead}{}", if last { "└─" } else { "├─" }) });
            if is_dir && open.contains(&path) {
                let lead = format!("{lead}{}", if last { "  " } else { "│ " });
                walk(&path, open, depth + 1, &lead, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, open, 0, "", &mut out);
    out
}

/// A file's colour by its kind.
pub fn kind_color(name: &str, dir: bool) -> Rgb {
    if dir {
        return ACCENT;
    }
    let ext = Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "avif" => PURPLE,
        "zip" | "tar" | "gz" | "xz" | "zst" | "7z" | "rar" | "bz2" => ORANGE,
        "pdf" | "doc" | "docx" | "docm" | "odt" | "epub" | "ppt" | "pptx" | "xls" | "xlsx" => YELLOW,
        "sh" | "py" | "rs" | "appimage" | "desktop" => crate::desktop::GREEN,
        _ => FG,
    }
}

impl Desk {
    pub fn new() -> Self {
        Self::make(None)
    }

    /// A tree of `root` that stays on it (the side drawer's files).
    pub fn at(root: PathBuf) -> Self {
        Self::make(Some(root))
    }

    fn make(fixed: Option<PathBuf>) -> Self {
        let mut d = Desk {
            root: fixed.clone().unwrap_or_else(desktop_dir),
            open: HashSet::new(),
            rows: Vec::new(),
            stamps: Vec::new(),
            sel: None,
            scroll: 0,
            last_click: None,
            hits: RefCell::default(),
            area: std::cell::Cell::new(None),
            wheel: 0.0,
            graph: None,
            fixed,
        };
        d.rebuild();
        d
    }

    fn rebuild(&mut self) {
        self.open.retain(|p| p.is_dir());
        self.rows = build(&self.root, &self.open);
        self.stamps = std::iter::once(&self.root).chain(self.open.iter()).map(|p| (p.clone(), mtime(p))).collect();
        self.scroll = self.scroll.min(self.rows.len().saturating_sub(1));
    }

    /// Read again when the folder or an open one changed. True when it did.
    pub fn refresh(&mut self) -> bool {
        let root = self.fixed.clone().unwrap_or_else(desktop_dir);
        if root != self.root || self.stamps.iter().any(|(p, t)| mtime(p) != *t) {
            self.root = root.clone();
            self.rebuild();
            if let Some(g) = self.graph.as_mut() {
                g.refresh(&root);
            }
            return true;
        }
        self.graph.as_mut().is_some_and(|g| g.refresh(&root))
    }

    pub fn toggle(&mut self, dir: &Path) {
        if !self.open.remove(dir) {
            self.open.insert(dir.to_path_buf());
        }
        self.rebuild();
    }

    /// Width in cells the view takes on a screen `cols` wide.
    pub fn width(view: View, cols: i32) -> i32 {
        match view {
            View::Tree => 34.min(cols / 3),
            View::Graph => cols - 2,
        }
    }

    /// Draw into `r`; remembers the click targets.
    pub fn draw(&self, g: &mut Grid, r: CellRect, view: View, pointer: Option<(i32, i32)>) {
        self.area.set(Some(r));
        if view == View::Graph {
            if let Some(graph) = &self.graph {
                graph.draw(g, r, pointer);
            }
            return;
        }
        let mut hits = self.hits.borrow_mut();
        hits.clear();
        if r.w < 12 || r.h < 6 {
            return;
        }
        // no panel: drawn straight onto the desktop, like the graph; the
        // background shows between the names
        let end = r.x + r.w;
        let name = self.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "desktop".into()).to_lowercase();
        let x = g.text(r.x + 1, r.y, "◉ ", ACCENT, Some(BG), end);
        let x = g.text(x, r.y, &name, SUBTLE, Some(BG), end);
        let count = format!(" · {}", self.rows.iter().filter(|r| r.depth == 0).count());
        g.text(x, r.y, &count, FAINT, Some(BG), end);
        let inner = CellRect::new(r.x + 1, r.y + 1, r.w - 1, r.h - 1);
        if self.rows.is_empty() {
            g.text(inner.x + 1, inner.y, crate::i18n::t("empty folder"), FAINT, None, inner.x + inner.w);
            return;
        }
        self.draw_tree(g, inner, &mut hits);
    }

    fn draw_tree(&self, g: &mut Grid, r: CellRect, hits: &mut Vec<(CellRect, PathBuf)>) {
        let end = r.x + r.w;
        // the last row is kept for the "more below" mark
        let shown = (r.h - 1).max(1) as usize;
        let first = self.scroll.min(self.rows.len().saturating_sub(shown));
        for (k, row) in self.rows.iter().skip(first).take(shown).enumerate() {
            let y = r.y + k as i32;
            let sel = self.sel.as_ref() == Some(&row.path);
            let x = g.text(r.x, y, &row.prefix, FAINT, Some(BG), end);
            let mark = if row.dir {
                if self.open.contains(&row.path) { "▾" } else { "▸" }
            } else {
                "·"
            };
            let x = g.text(x, y, mark, if row.dir { ACCENT } else { FAINT }, Some(BG), end);
            let x = g.text(x, y, " ", FG, Some(BG), end);
            let name = if row.dir { format!("{}/", row.name) } else { row.name.clone() };
            let color = kind_color(&row.name, row.dir);
            let w = (name.chars().count() as i32).min(end - x);
            if sel {
                g.fill(CellRect::new(x, y, w.max(1), 1), ' ', FG, LINE);
                g.text(x, y, &name, FG, Some(LINE), end);
            } else {
                g.text(x, y, &name, color, Some(BG), end);
            }
            // only the drawn part is a target: the rest is the desktop's
            hits.push((CellRect::new(r.x, y, x + w - r.x, 1), row.path.clone()));
        }
        // more below / above
        if first + shown < self.rows.len() {
            g.text(r.x, r.y + r.h - 1, "↓", FAINT, Some(BG), end);
        }
        if first > 0 {
            g.text(r.x + r.w - 2, r.y - 1, "↑", FAINT, Some(BG), end);
        }
    }

    /// The row a cell is on, if any.
    pub fn hit(&self, col: i32, row: i32) -> Option<PathBuf> {
        self.hits.borrow().iter().rev().find(|(r, _)| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h).map(|(_, p)| p.clone())
    }

    pub fn over(&self, col: i32, row: i32) -> bool {
        self.area.get().is_some_and(|r| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h)
    }
}

impl Nan {
    /// Where the desktop folder goes on screen `si`, if it shows there.
    pub fn desk_rect(&self, si: usize) -> Option<(CellRect, View)> {
        if si != 0 || self.desk.is_none() {
            return None;
        }
        let view = View::from_config(self.config.general.desk.as_deref())?;
        let s = self.screens.get(si)?;
        let [t, _, b, _] = s.reserved;
        let top = 2.max(t);
        // right of the left drawer; the graph also keeps off the right one
        let (dl, dr) = self.drawer_widths(si);
        let left = dl + 1;
        let w = match view {
            View::Graph => Desk::width(view, s.cols) - dl - dr,
            View::Tree => Desk::width(view, s.cols),
        };
        let h = s.rows - top - 1.max(b);
        // the graph: the whole desktop below the bar
        let h = if view == View::Graph { h - 1 } else { h };
        (w >= 12 && h >= 6).then(|| (CellRect::new(left, top, w, h), view))
    }

    /// Cells the pinned view keeps windows off, at the left of screen 0.
    pub fn desk_reserve(&self, si: usize) -> i32 {
        if si != 0 || !self.config.general.desk_pin {
            return 0;
        }
        match (self.desk.as_ref(), View::from_config(self.config.general.desk.as_deref()), self.screens.get(si)) {
            (Some(_), Some(View::Tree), Some(s)) => self.drawer_widths(si).0 + Desk::width(View::Tree, s.cols) + 2,
            _ => 0,
        }
    }

    pub fn desk_tick(&mut self) {
        let view = View::from_config(self.config.general.desk.as_deref());
        let want = view.is_some();
        match (&mut self.desk, want) {
            (Some(d), true) => {
                if view == Some(View::Graph) && d.graph.is_none() {
                    d.graph = Some(crate::graph::Graph::new(d.root.clone()));
                }
                d.refresh();
            }
            (None, true) => {
                self.desk = Some(Desk::new());
                self.relayout();
            }
            (Some(_), false) => {
                self.desk = None;
                self.relayout();
            }
            (None, false) => {}
        }
    }

    /// The pointer's cell on screen 0, when the view is there under no window.
    fn desk_cell(&self) -> Option<(i32, i32)> {
        let d = self.desk.as_ref()?;
        let s = self.screens.first()?;
        if self.screen_at(self.pointer_loc) != Some(0) || self.space.element_under(self.pointer_loc).is_some() {
            return None;
        }
        use smithay::wayland::shell::wlr_layer::Layer;
        if self.layer_surface_under(self.pointer_loc, &[Layer::Overlay, Layer::Top, Layer::Bottom, Layer::Background]).is_some() {
            return None;
        }
        let local = self.pointer_loc - s.origin.to_f64();
        let cell = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        d.over(cell.0, cell.1).then_some(cell)
    }

    /// A click on the desktop folder. True when it was on it.
    pub fn desk_click(&mut self, button: u32) -> bool {
        const LEFT: u32 = 0x110;
        const RIGHT: u32 = 0x111;
        if self.modal_open() {
            return false;
        }
        let Some((col, row)) = self.desk_cell() else { return false };
        if self.desk_graph_shown() {
            return self.graph_press(button, col, row);
        }
        let Some(d) = self.desk.as_mut() else { return false };
        let Some(path) = d.hit(col, row) else { return false };
        let dir = path.is_dir();
        match button {
            LEFT => {
                let double = d.last_click.as_ref().is_some_and(|(t, p)| *p == path && t.elapsed() < std::time::Duration::from_millis(450));
                d.sel = Some(path.clone());
                if double {
                    d.last_click = None;
                    if dir {
                        // the first click opened it in the tree: undo that
                        d.toggle(&path);
                        self.files = Some(crate::files::Files::showing(&path));
                    } else {
                        self.spawn(&["xdg-open".into(), path.to_string_lossy().into_owned()]);
                    }
                } else {
                    d.last_click = Some((Instant::now(), path.clone()));
                    if dir {
                        d.toggle(&path);
                    }
                    // a drag from here carries it into an app
                    self.files_press = Some((self.pointer_loc, vec![path]));
                }
            }
            RIGHT => {
                d.sel = Some(path.clone());
                self.files = Some(crate::files::Files::showing(&path));
            }
            _ => {}
        }
        true
    }

    /// The wheel over the tree: three rows a click.
    pub fn desk_wheel(&mut self, amount: f64) -> bool {
        if self.modal_open() || self.desk_cell().is_none() {
            return false;
        }
        let Some(d) = self.desk.as_mut() else { return false };
        d.wheel += amount;
        while d.wheel.abs() >= 15.0 {
            let down = d.wheel > 0.0;
            d.wheel -= 15.0_f64.copysign(d.wheel);
            d.scroll = if down { (d.scroll + 3).min(d.rows.len().saturating_sub(1)) } else { d.scroll.saturating_sub(3) };
        }
        true
    }

    fn desk_graph_shown(&self) -> bool {
        View::from_config(self.config.general.desk.as_deref()) == Some(View::Graph) && self.desk.as_ref().is_some_and(|d| d.graph.is_some())
    }

    /// The pointer's cell on screen 0, fractional.
    fn pointer_cell_f(&self) -> Option<(f64, f64)> {
        let s = self.screens.first()?;
        let local = self.pointer_loc - s.origin.to_f64();
        Some((local.x / self.cell_w as f64 - 0.5, local.y / self.cell_h as f64 - 0.5))
    }

    /// A press on the graph: a node starts a drag (left) or shows in the
    /// files panel (right). Empty space is the desktop's.
    fn graph_press(&mut self, button: u32, col: i32, row: i32) -> bool {
        const LEFT: u32 = 0x110;
        const RIGHT: u32 = 0x111;
        let at = self.pointer_cell_f().unwrap_or((col as f64, row as f64));
        let Some(g) = self.desk.as_mut().and_then(|d| d.graph.as_mut()) else { return false };
        let Some(node) = g.hit(col, row) else { return false };
        match button {
            LEFT => g.press(node, at),
            RIGHT => {
                if let Some(p) = g.path_of(node) {
                    self.files = Some(crate::files::Files::showing(&p));
                }
            }
            _ => {}
        }
        true
    }

    /// The pointer moved: a dragged node follows.
    pub fn desk_motion(&mut self) {
        let Some(at) = self.pointer_cell_f() else { return };
        if let Some(g) = self.desk.as_mut().and_then(|d| d.graph.as_mut()).filter(|g| g.drag.is_some()) {
            g.motion(at);
        }
    }

    /// A release ends a node drag; without a move it was a click.
    pub fn desk_release(&mut self) {
        let Some(g) = self.desk.as_mut().and_then(|d| d.graph.as_mut()).filter(|g| g.drag.is_some()) else { return };
        match g.release() {
            Some(crate::graph::Click::Open(path, true)) | Some(crate::graph::Click::Show(path)) => {
                self.files = Some(crate::files::Files::showing(&path));
            }
            Some(crate::graph::Click::Open(path, false)) => {
                self.spawn(&["xdg-open".into(), path.to_string_lossy().into_owned()]);
            }
            None => {}
        }
    }

    /// One step of the graph's simulation (a fast timer; idle once settled).
    pub fn graph_step(&mut self) {
        if !self.desk_graph_shown() {
            return;
        }
        let Some((r, _)) = self.desk_rect(0) else { return };
        // keep clear of the clock panel while it shows
        let avoid = self.screens.first().filter(|s| s.tiles.is_empty()).and_then(|s| crate::desktop::clock_area(self, s.cols - self.drawer_widths(0).1, s.rows, crate::desktop::clock_left(self, 0)));
        if let Some(g) = self.desk.as_mut().and_then(|d| d.graph.as_mut()) {
            g.step(r, avoid);
        }
    }

    /// A left click on the empty desktop's clock folds or opens it (and
    /// keeps that in config.toml). True when it was on it.
    pub fn clock_click(&mut self, button: u32) -> bool {
        if button != 0x110 || self.modal_open() {
            return false;
        }
        let Some(si) = self.screen_at(self.pointer_loc) else { return false };
        let Some(s) = self.screens.get(si) else { return false };
        if !s.tiles.is_empty() || self.space.element_under(self.pointer_loc).is_some() {
            return false;
        }
        use smithay::wayland::shell::wlr_layer::Layer;
        if self.layer_surface_under(self.pointer_loc, &[Layer::Overlay, Layer::Top, Layer::Bottom]).is_some() {
            return false;
        }
        let local = self.pointer_loc - s.origin.to_f64();
        let (col, row) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        let left = crate::desktop::clock_left(self, si);
        // the day's passage: the calendar, with all of it
        if let Some(d) = crate::desktop::daily_rect(self, s.cols - self.drawer_widths(si).1, s.rows, left) {
            if col >= d.x && col < d.x + d.w && row >= d.y && row < d.y + d.h {
                if row == d.y {
                    // the heading folds or opens the card
                    let open = !crate::desktop::card_open(self);
                    self.config.general.daily_card = Some(open);
                    if let Err(e) = crate::settings::set_bool("general.daily_card", open) {
                        tracing::warn!("daily_card: {e}");
                    }
                } else {
                    self.calendar = Some(crate::calendar::Calendar::open());
                }
                return true;
            }
        }
        let cols = s.cols - self.drawer_widths(si).1;
        let Some(r) = crate::desktop::clock_rect(self, cols, s.rows, left) else { return false };
        if col < r.x || col >= r.x + r.w || row < r.y || row >= r.y + r.h {
            return false;
        }
        let open = !crate::desktop::clock_open(self);
        self.config.general.desk_clock = Some(open);
        if let Err(e) = crate::settings::set_bool("general.desk_clock", open) {
            tracing::warn!("desk_clock: {e}");
        }
        true
    }

    pub fn toggle_desk_pin(&mut self) {
        self.config.general.desk_pin = !self.config.general.desk_pin;
        self.relayout();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_lines_and_open_folders() {
        let base = std::env::temp_dir().join(format!("nande-desk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("b/inner")).unwrap();
        std::fs::write(base.join("a.txt"), "").unwrap();
        std::fs::write(base.join("b/x.png"), "").unwrap();
        std::fs::write(base.join(".hidden"), "").unwrap();
        let rows = build(&base, &HashSet::new());
        let names: Vec<_> = rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["b", "a.txt"]);
        assert_eq!(rows[0].prefix, "├─");
        assert_eq!(rows[1].prefix, "└─");
        let open: HashSet<PathBuf> = [base.join("b")].into();
        let rows = build(&base, &open);
        let shown: Vec<_> = rows.iter().map(|r| format!("{}{}", r.prefix, r.name)).collect();
        assert_eq!(shown, ["├─b", "│ ├─inner", "│ └─x.png", "└─a.txt"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn views_from_config() {
        assert_eq!(View::from_config(None), Some(View::Tree));
        assert_eq!(View::from_config(Some("graph")), Some(View::Graph));
        assert_eq!(View::from_config(Some("off")), None);
    }
}
