//! The desktop folder (XDG_DESKTOP_DIR) on the desktop itself, at the left
//! edge of the first screen: an ASCII tree, or a graph of nodes and links.
//! `general.desk` picks the view ("tree", "graph", "off"); `general.desk_pin`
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
use crate::grid::{CellRect, Grid, Line, Rgb};
use crate::state::Nan;

/// Rows kept at most (a desktop folder with a huge tree open).
const MAX_ROWS: usize = 2000;
/// First-level nodes the graph draws; the rest become one "+N" node.
const GRAPH_NODES: usize = 28;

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
    /// index of the parent row (None: in the desktop folder itself)
    pub parent: Option<usize>,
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
fn list(dir: &Path) -> Vec<(String, bool)> {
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
    fn walk(dir: &Path, open: &HashSet<PathBuf>, depth: usize, lead: &str, parent: Option<usize>, out: &mut Vec<Row>) {
        let entries = list(dir);
        let n = entries.len();
        for (i, (name, is_dir)) in entries.into_iter().enumerate() {
            if out.len() >= MAX_ROWS {
                return;
            }
            let last = i + 1 == n;
            let path = dir.join(&name);
            let me = out.len();
            out.push(Row { path: path.clone(), name, depth, dir: is_dir, prefix: format!("{lead}{}", if last { "└─" } else { "├─" }), parent });
            if is_dir && open.contains(&path) {
                let lead = format!("{lead}{}", if last { "  " } else { "│ " });
                walk(&path, open, depth + 1, &lead, Some(me), out);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, open, 0, "", None, &mut out);
    out
}

/// A file's colour by its kind.
fn kind_color(name: &str, dir: bool) -> Rgb {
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
        let mut d = Desk {
            root: desktop_dir(),
            open: HashSet::new(),
            rows: Vec::new(),
            stamps: Vec::new(),
            sel: None,
            scroll: 0,
            last_click: None,
            hits: RefCell::default(),
            area: std::cell::Cell::new(None),
            wheel: 0.0,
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
        let root = desktop_dir();
        if root != self.root || self.stamps.iter().any(|(p, t)| mtime(p) != *t) {
            self.root = root;
            self.rebuild();
            return true;
        }
        false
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
            View::Graph => (cols * 2 / 5).clamp(40.min(cols / 2), 96),
        }
    }

    /// Draw into `r`; remembers the click targets.
    pub fn draw(&self, g: &mut Grid, r: CellRect, view: View) {
        self.area.set(Some(r));
        let mut hits = self.hits.borrow_mut();
        hits.clear();
        if r.w < 12 || r.h < 6 {
            return;
        }
        g.fill(r, ' ', FG, BG);
        g.frame(r, Line::Single, LINE);
        let title = format!(" {} ", self.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "desktop".into()).to_lowercase());
        g.text(r.x + 2, r.y, &title, SUBTLE, None, r.x + r.w - 2);
        let count = format!(" {} ", self.rows.iter().filter(|r| r.depth == 0).count());
        g.text(r.x + r.w - 2 - count.chars().count() as i32, r.y, &count, FAINT, None, r.x + r.w - 1);
        let inner = r.inner();
        if self.rows.is_empty() {
            g.text(inner.x + 1, inner.y, crate::i18n::t("empty folder"), FAINT, None, inner.x + inner.w);
            return;
        }
        match view {
            View::Tree => self.draw_tree(g, inner, &mut hits),
            View::Graph => self.draw_graph(g, inner, &mut hits),
        }
    }

    fn draw_tree(&self, g: &mut Grid, r: CellRect, hits: &mut Vec<(CellRect, PathBuf)>) {
        let end = r.x + r.w;
        let shown = r.h.max(1) as usize;
        let first = self.scroll.min(self.rows.len().saturating_sub(shown));
        for (k, row) in self.rows.iter().skip(first).take(shown).enumerate() {
            let y = r.y + k as i32;
            let sel = self.sel.as_ref() == Some(&row.path);
            let x = g.text(r.x, y, &row.prefix, LINE, None, end);
            let mark = if row.dir {
                if self.open.contains(&row.path) { "▾" } else { "▸" }
            } else {
                "·"
            };
            let x = g.text(x, y, mark, if row.dir { ACCENT } else { FAINT }, None, end) + 1;
            let name = if row.dir { format!("{}/", row.name) } else { row.name.clone() };
            let color = kind_color(&row.name, row.dir);
            let w = (name.chars().count() as i32).min(end - x);
            if sel {
                g.fill(CellRect::new(x, y, w.max(1), 1), ' ', BG, FG);
                g.text(x, y, &name, BG, Some(FG), end);
            } else {
                g.text(x, y, &name, color, None, end);
            }
            hits.push((CellRect::new(r.x, y, r.w, 1), row.path.clone()));
        }
        // more below / above
        if first + shown < self.rows.len() {
            g.text(r.x + r.w - 2, r.y + r.h - 1, "↓", FAINT, None, end);
        }
        if first > 0 {
            g.text(r.x + r.w - 2, r.y, "↑", FAINT, None, end);
        }
    }

    fn draw_graph(&self, g: &mut Grid, r: CellRect, hits: &mut Vec<(CellRect, PathBuf)>) {
        // the root in the middle, its entries on an ellipse, an open
        // folder's entries fanned out behind it
        let (cx, cy) = (r.x as f64 + r.w as f64 / 2.0, r.y as f64 + r.h as f64 / 2.0);
        let (rx, ry) = ((r.w as f64 / 2.0 - 6.0).max(4.0), (r.h as f64 / 2.0 - 1.0).max(2.0));
        let top: Vec<usize> = self.rows.iter().enumerate().filter(|(_, r)| r.depth == 0).map(|(i, _)| i).collect();
        let extra = top.len().saturating_sub(GRAPH_NODES);
        let top_shown = &top[..top.len().min(GRAPH_NODES)];
        let n = top_shown.len() + usize::from(extra > 0);
        // (row, x, y, angle)
        let mut nodes: Vec<(Option<usize>, f64, f64, f64)> = Vec::new();
        // the inner ring; rows are about twice as tall as columns are wide
        let (l1x, l1y) = (0.55, 0.62);
        for (k, &i) in top_shown.iter().enumerate() {
            let a = -std::f64::consts::FRAC_PI_2 + k as f64 / n.max(1) as f64 * std::f64::consts::TAU;
            nodes.push((Some(i), cx + a.cos() * rx * l1x, cy + a.sin() * ry * l1y, a));
        }
        if extra > 0 {
            let a = -std::f64::consts::FRAC_PI_2 + top_shown.len() as f64 / n as f64 * std::f64::consts::TAU;
            nodes.push((None, cx + a.cos() * rx * l1x, cy + a.sin() * ry * l1y, a));
        }
        let clampx = |x: f64| (x.round() as i32).clamp(r.x, r.x + r.w - 1);
        let clampy = |y: f64| (y.round() as i32).clamp(r.y, r.y + r.h - 1);
        // links first, nodes over them
        for &(_, x, y, _) in &nodes {
            link(g, r, (clampx(cx), clampy(cy)), (clampx(x), clampy(y)), LINE);
        }
        // an open first-level folder: its entries in a column beside its
        // label, joined by a bracket (├─), on the outer side
        // (row, x, y, label to the right)
        let mut kids_at: Vec<(usize, i32, i32, bool, usize)> = Vec::new();
        for &(row, px, py, _) in &nodes {
            let Some(pi) = row else { continue };
            let kids: Vec<usize> = self.rows.iter().enumerate().filter(|(_, c)| c.parent == Some(pi)).map(|(i, _)| i).take(9).collect();
            if kids.is_empty() {
                continue;
            }
            let right = px >= cx;
            let (px, py) = (clampx(px), clampy(py));
            let label_w = self.rows[pi].name.chars().take(22).count() as i32 + 3;
            let m = kids.len() as i32;
            let y0 = (py - (m - 1) / 2).clamp(r.y, (r.y + r.h - m).max(r.y));
            // the bracket's column right past the label; names are cut to the room left
            let bx = if right { px + label_w + 1 } else { px - label_w - 1 };
            let room = if right { r.x + r.w - bx - 4 } else { bx - r.x - 3 };
            if room >= 8 {
                let room = (room as usize).min(18);
                let (ya, yb) = (y0.min(py), (y0 + m - 1).max(py));
                // from the label to the bracket
                g.put(if right { px + label_w } else { px - label_w }, py, '─', FAINT);
                for y in ya..=yb {
                    let kid = y >= y0 && y < y0 + m;
                    let (inside, outside) = (y == py, kid);
                    let (left, rightc) = if right { (inside, outside) } else { (outside, inside) };
                    g.put(bx, y, box_char(y > ya, y < yb, left, rightc), FAINT);
                }
                for (j, &k) in kids.iter().enumerate() {
                    let y = y0 + j as i32;
                    let (dash, at) = if right { (bx + 1, bx + 2) } else { (bx - 1, bx - 2) };
                    g.put(dash, y, '─', FAINT);
                    kids_at.push((k, at, y, right, room));
                }
                continue;
            }
            // no room beside it (near the edge): a branch hanging below the
            // node (above it near the bottom), names on the same side as its label
            let below = py + m < r.y + r.h;
            let room = if right { r.x + r.w - px - 4 } else { px - r.x - 3 };
            if room < 3 {
                continue;
            }
            let room = (room as usize).min(18);
            for (j, &k) in kids.iter().enumerate() {
                let y = if below { py + 1 + j as i32 } else { py - 1 - j as i32 };
                if y < r.y || y >= r.y + r.h {
                    break;
                }
                let last = j + 1 == kids.len();
                let ch = match (below, last) {
                    (true, false) | (false, false) => if right { '├' } else { '┤' },
                    (true, true) => if right { '└' } else { '┘' },
                    (false, true) => if right { '┌' } else { '┐' },
                };
                g.put(px, y, ch, FAINT);
                let (dash, at) = if right { (px + 1, px + 2) } else { (px - 1, px - 2) };
                g.put(dash, y, '─', FAINT);
                kids_at.push((k, at, y, right, room));
            }
        }
        let end = r.x + r.w;
        let mut label = |g: &mut Grid, x: i32, y: i32, right: bool, glyph: &str, text: &str, color: Rgb, sel: bool, path: Option<&PathBuf>| {
            let w = text.chars().count() as i32 + 2;
            let lx = if right { x } else { (x - w + 1).max(r.x) };
            let (gx, tx) = if right { (lx, lx + 2) } else { (lx + w - 1, lx) };
            g.put(gx, y, glyph.chars().next().unwrap_or('●'), color);
            if sel {
                g.text(tx, y, text, BG, Some(FG), end);
            } else {
                g.text(tx, y, text, color, None, if right { end } else { gx - 1 });
            }
            if let Some(p) = path {
                hits.push((CellRect::new(lx, y, w, 1), p.clone()));
            }
        };
        for &(ci, x, y, right, room) in &kids_at {
            let row = &self.rows[ci];
            let name: String = row.name.chars().take(room.saturating_sub(usize::from(row.dir))).collect();
            let name = if row.dir { format!("{name}/") } else { name };
            label(g, x, y, right, if row.dir { "◇" } else { "∘" }, &name, kind_color(&row.name, row.dir), self.sel.as_ref() == Some(&row.path), Some(&row.path));
        }
        for &(row, x, y, _) in &nodes {
            let right = x >= cx;
            match row {
                Some(i) => {
                    let row = &self.rows[i];
                    let name: String = row.name.chars().take(22).collect();
                    let open = self.open.contains(&row.path);
                    let name = if row.dir { format!("{name}/") } else { name };
                    let glyph = if row.dir { if open { "◆" } else { "◈" } } else { "●" };
                    label(g, clampx(x), clampy(y), right, glyph, &name, kind_color(&row.name, row.dir), self.sel.as_ref() == Some(&row.path), Some(&row.path));
                }
                None => label(g, clampx(x), clampy(y), right, "+", &format!("{extra}"), FAINT, false, None),
            }
        }
        // the root
        let name = self.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let w = name.chars().count() as i32 + 4;
        let x0 = (cx.round() as i32 - w / 2).max(r.x);
        let y0 = cy.round() as i32;
        g.text(x0, y0, &format!("[ {name} ]"), ACCENT, Some(BG), end);
    }

    /// The row a cell is on, if any.
    pub fn hit(&self, col: i32, row: i32) -> Option<PathBuf> {
        self.hits.borrow().iter().rev().find(|(r, _)| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h).map(|(_, p)| p.clone())
    }

    pub fn over(&self, col: i32, row: i32) -> bool {
        self.area.get().is_some_and(|r| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h)
    }
}

/// The box character joining the given sides.
fn box_char(up: bool, down: bool, left: bool, right: bool) -> char {
    match (up, down, left, right) {
        (true, true, true, true) => '┼',
        (true, true, false, true) => '├',
        (true, true, true, false) => '┤',
        (false, true, true, true) => '┬',
        (true, false, true, true) => '┴',
        (false, true, false, true) => '┌',
        (true, false, false, true) => '└',
        (false, true, true, false) => '┐',
        (true, false, true, false) => '┘',
        (false, false, _, _) => '─',
        _ => '│',
    }
}

/// A straight link of line characters chosen by slope (cells are about twice
/// as tall as wide), leaving the end cells for the nodes.
fn link(g: &mut Grid, r: CellRect, (x0, y0): (i32, i32), (x1, y1): (i32, i32), color: Rgb) {
    let (dx, dy) = (x1 - x0, y1 - y0);
    let steps = dx.abs().max(dy.abs());
    if steps < 2 {
        return;
    }
    // box lines where they join cleanly (flat, upright, about 45°), dots between
    let slope = if dx == 0 { f64::INFINITY } else { (dy as f64 * 2.0 / dx as f64).abs() };
    let ch = if slope < 0.3 {
        '─'
    } else if slope > 5.0 {
        '│'
    } else if (1.6..=2.6).contains(&slope) {
        if (dx > 0) == (dy > 0) { '╲' } else { '╱' }
    } else {
        '·'
    };
    for s in 1..steps {
        let x = x0 + (dx as f64 * s as f64 / steps as f64).round() as i32;
        let y = y0 + (dy as f64 * s as f64 / steps as f64).round() as i32;
        if x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h {
            g.put(x, y, ch, color);
        }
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
        let [t, _, b, l] = s.reserved;
        let top = 2.max(t);
        let left = 1.max(l.min(1));
        let w = Desk::width(view, s.cols);
        let h = s.rows - top - 1.max(b);
        (w >= 12 && h >= 6).then(|| (CellRect::new(left, top, w, h), view))
    }

    /// Cells the pinned view keeps windows off, at the left of screen 0.
    pub fn desk_reserve(&self, si: usize) -> i32 {
        if si != 0 || !self.config.general.desk_pin {
            return 0;
        }
        match (self.desk.as_ref(), View::from_config(self.config.general.desk.as_deref()), self.screens.get(si)) {
            (Some(_), Some(view), Some(s)) => Desk::width(view, s.cols) + 2,
            _ => 0,
        }
    }

    pub fn desk_tick(&mut self) {
        let want = View::from_config(self.config.general.desk.as_deref()).is_some();
        match (&mut self.desk, want) {
            (Some(d), true) => {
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
        let Some(d) = self.desk.as_mut() else { return false };
        let Some(path) = d.hit(col, row) else { return true };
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
        assert_eq!(rows[2].parent, Some(0));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Every label and link stays inside the frame; prints the picture
    /// (cargo test graph_fits -- --nocapture).
    #[test]
    fn graph_fits() {
        let base = std::env::temp_dir().join(format!("nande-graph-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["2026-2027", "Ebooks Archive", "RefConf", "Robot Arm", "robot-kol-projesi", "YA_Sinav_Arsivi", "Yapay Zeka", "Yöneylem Araştırması Final"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        for f in ["silah sistem teknolojileri notu.pdf", "YA_Sinav_Arsivi.zip", "Yöneylem.md"] {
            std::fs::write(base.join(f), "").unwrap();
        }
        for f in ["a.png", "notes.txt", "plan.pdf", "sub"] {
            std::fs::write(base.join("Robot Arm").join(f), "").unwrap();
        }
        let mut d = Desk { root: base.clone(), ..Desk::new() };
        d.open.insert(base.join("Robot Arm"));
        d.rebuild();
        for (w, h) in [(76, 52), (40, 30)] {
            let mut g = Grid::new(w + 4, h + 4, BG);
            let r = CellRect::new(2, 2, w, h);
            d.draw(&mut g, r, View::Graph);
            let mut out = String::new();
            for y in 0..g.rows {
                for x in 0..g.cols {
                    let c = g.cells[(y * g.cols + x) as usize].ch;
                    if (x < r.x || x >= r.x + r.w || y < r.y || y >= r.y + r.h) && c != ' ' {
                        panic!("drawn outside at {x},{y}: {c:?}");
                    }
                    out.push(c);
                }
                out.push('\n');
            }
            println!("{out}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn views_from_config() {
        assert_eq!(View::from_config(None), Some(View::Tree));
        assert_eq!(View::from_config(Some("graph")), Some(View::Graph));
        assert_eq!(View::from_config(Some("off")), None);
    }
}
