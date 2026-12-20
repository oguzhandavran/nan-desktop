//! The desktop folder as a live graph (`general.desk = "graph"`): the folder
//! in the middle, its files and folders around it, an open folder's entries
//! around that. Nodes push each other apart, links pull like springs, and
//! the whole settles (a force simulation, cooled like d3's). Links are drawn
//! in braille dots, two by four per cell, with a signal now and then running
//! out along them.
//!
//! It uses the empty desktop of the first screen and keeps clear of the
//! clock panel. Hovering a node lights it, its links and its neighbours;
//! drag a node to move it; click a folder to open or close it; double click
//! opens a file with its default app or a folder in the files panel; right
//! click shows it in the files panel.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use crate::desktop::{ACCENT, BG, FAINT, FG, LINE, SUBTLE};
use crate::grid::{CellRect, Grid, Rgb};

/// Behind the hovered node's name.
const DIM_HOVER: Rgb = LINE;

/// Entries shown of one folder; the rest become one "+N" node.
const PER_FOLDER: usize = 12;
/// Nodes at most.
const MAX_NODES: usize = 240;
/// How deep folders open on their own (0: the desktop's own folders).
const AUTO_DEPTH: u8 = 0;

#[derive(Clone, Debug)]
pub struct Node {
    pub path: PathBuf,
    pub name: String,
    pub dir: bool,
    pub depth: u8,
    pub parent: Option<usize>,
    /// a "+N" stand-in for entries not shown
    pub more: usize,
    pub open: bool,
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    fixed: bool,
}

pub struct Drag {
    node: usize,
    moved: bool,
    from: (f64, f64),
}

pub struct Graph {
    pub root: PathBuf,
    pub nodes: Vec<Node>,
    edges: Vec<(usize, usize)>,
    /// folders opened (deeper ones) or closed (the auto-opened) by clicks
    toggled: HashSet<PathBuf>,
    stamps: Vec<(PathBuf, Option<SystemTime>)>,
    /// simulation heat: 1 after a change, cools to 0 (still)
    alpha: f64,
    pub drag: Option<Drag>,
    last_click: Option<(Instant, usize)>,
    hits: RefCell<Vec<(CellRect, usize)>>,
    area: Cell<Option<CellRect>>,
    /// the clock panel last kept clear of (it comes and goes with windows)
    avoid: Option<CellRect>,
    born: Instant,
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// A stable number from a name, for spawn angles and signal timing.
fn hash(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn kind_color(name: &str, dir: bool) -> Rgb {
    crate::desk::kind_color(name, dir)
}

impl Graph {
    pub fn new(root: PathBuf) -> Self {
        let mut g = Graph {
            root,
            nodes: Vec::new(),
            edges: Vec::new(),
            toggled: HashSet::new(),
            stamps: Vec::new(),
            alpha: 1.0,
            drag: None,
            last_click: None,
            hits: RefCell::default(),
            area: Cell::new(None),
            avoid: None,
            born: Instant::now(),
        };
        g.rebuild();
        g
    }

    fn is_open(&self, path: &Path, depth: u8) -> bool {
        (depth <= AUTO_DEPTH) != self.toggled.contains(path)
    }

    /// Read the folders again; nodes that stay keep their place.
    fn rebuild(&mut self) {
        let old: HashMap<PathBuf, (f64, f64)> = self.nodes.iter().map(|n| (n.path.clone(), (n.x, n.y))).collect();
        let (cx, cy) = self.area.get().map(|r| (r.x as f64 + r.w as f64 / 2.0, r.y as f64 + r.h as f64 / 2.0)).unwrap_or((60.0, 25.0));
        let mut nodes = vec![Node {
            path: self.root.clone(),
            name: self.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "desktop".into()),
            dir: true,
            depth: 0,
            parent: None,
            more: 0,
            open: true,
            x: cx,
            y: cy,
            vx: 0.0,
            vy: 0.0,
            fixed: false,
        }];
        let mut edges = Vec::new();
        let mut stamps = vec![(self.root.clone(), mtime(&self.root))];
        // breadth first: (folder, its node, depth of its entries)
        let mut queue = std::collections::VecDeque::from([(self.root.clone(), 0usize, 0u8)]);
        while let Some((dir, at, depth)) = queue.pop_front() {
            let entries = crate::desk::list(&dir);
            let extra = entries.len().saturating_sub(PER_FOLDER);
            for (name, is_dir) in entries.into_iter().take(PER_FOLDER) {
                if nodes.len() >= MAX_NODES {
                    break;
                }
                let path = dir.join(&name);
                let open = is_dir && self.is_open(&path, depth);
                let i = nodes.len();
                nodes.push(Node { path: path.clone(), name, dir: is_dir, depth, parent: Some(at), more: 0, open, x: 0.0, y: 0.0, vx: 0.0, vy: 0.0, fixed: false });
                edges.push((at, i));
                if open {
                    stamps.push((path.clone(), mtime(&path)));
                    queue.push_back((path, i, depth + 1));
                }
            }
            if extra > 0 && nodes.len() < MAX_NODES {
                let i = nodes.len();
                nodes.push(Node { path: dir.join(format!("+{extra}")), name: format!("+{extra}"), dir: false, depth, parent: Some(at), more: extra, open: false, x: 0.0, y: 0.0, vx: 0.0, vy: 0.0, fixed: false });
                edges.push((at, i));
            }
        }
        // places: where they were, else beside the parent at an angle of their own
        let mut changed = nodes.len() != self.nodes.len();
        for i in 0..nodes.len() {
            if let Some(&(x, y)) = old.get(&nodes[i].path) {
                nodes[i].x = x;
                nodes[i].y = y;
            } else if let Some(p) = nodes[i].parent {
                changed = true;
                let a = (hash(&nodes[i].name) % 6283) as f64 / 1000.0;
                let dist = if nodes[i].depth == 0 { 10.0 } else { 5.0 };
                nodes[i].x = nodes[p].x + a.cos() * dist;
                nodes[i].y = nodes[p].y + a.sin() * dist / 2.0;
            }
        }
        self.nodes = nodes;
        self.edges = edges;
        self.stamps = stamps;
        self.drag = None;
        if changed {
            self.alpha = self.alpha.max(0.8);
        }
    }

    /// Read again when a shown folder changed. True when it did.
    pub fn refresh(&mut self, root: &Path) -> bool {
        if root != self.root || self.stamps.iter().any(|(p, t)| mtime(p) != *t) {
            if root != self.root {
                self.root = root.to_path_buf();
                self.nodes.clear();
                self.toggled.clear();
            }
            self.rebuild();
            return true;
        }
        false
    }

    pub fn hot(&self) -> bool {
        self.alpha > 0.0 || self.drag.is_some()
    }

    /// One step of the simulation inside `area`, kept out of `avoid`.
    pub fn step(&mut self, area: CellRect, avoid: Option<CellRect>) {
        if self.area.get() != Some(area) {
            // first placement or a new screen size: from the middle again
            if self.area.get().is_none() {
                let (cx, cy) = (area.x as f64 + area.w as f64 / 2.0, area.y as f64 + area.h as f64 / 2.0);
                let (ox, oy) = (self.nodes[0].x, self.nodes[0].y);
                for n in &mut self.nodes {
                    n.x += cx - ox;
                    n.y += cy - oy;
                }
            }
            self.area.set(Some(area));
            self.alpha = self.alpha.max(0.5);
        }
        if avoid != self.avoid {
            self.avoid = avoid;
            self.alpha = self.alpha.max(0.5);
        }
        if !self.hot() {
            return;
        }
        // with the clock panel up, it is the root: the folder hangs around it
        let dragging_root = self.drag.as_ref().is_some_and(|d| d.node == 0);
        if let (Some(o), false) = (avoid, dragging_root) {
            self.nodes[0].x = o.x as f64 + o.w as f64 / 2.0;
            self.nodes[0].y = o.y as f64 + o.h as f64 / 2.0;
            self.nodes[0].fixed = true;
        } else if !dragging_root {
            self.nodes[0].fixed = false;
        }
        // the first ring: an ellipse shaped like the screen, clear of the panel
        // (radii in the simulation's units, where a row counts two)
        let (pw, ph) = avoid.map(|o| (o.w as f64 / 2.0, o.h as f64)).unwrap_or((0.0, 0.0));
        let ring_x = (area.w as f64 * 0.3).max(pw + 10.0);
        let ring_y = (area.h as f64 * 0.72).max(ph + 6.0);
        let n = self.nodes.len();
        // y counts double: a cell is about twice as tall as it is wide
        let mut f = vec![(0.0f64, 0.0f64); n];
        for i in 0..n {
            for j in i + 1..n {
                let (a, b) = (&self.nodes[i], &self.nodes[j]);
                let dx = a.x - b.x;
                let dy = (a.y - b.y) * 2.0;
                let d2 = (dx * dx + dy * dy).max(1.0);
                let d = d2.sqrt();
                // apart: more for the first ring, whose labels are always shown
                let k = if a.depth == 0 && b.depth == 0 { 200.0 } else { 40.0 };
                let mut push = k / d2;
                // labels on the same row: push them apart up and down
                let wide = (a.name.chars().count().max(b.name.chars().count()) as f64 + 4.0).min(28.0);
                if dy.abs() < 3.0 && dx.abs() < wide {
                    push += 0.6;
                }
                let (ux, uy) = (dx / d, dy / d);
                f[i].0 += ux * push;
                f[i].1 += uy * push;
                f[j].0 -= ux * push;
                f[j].1 -= uy * push;
            }
        }
        for &(p, c) in &self.edges {
            let (a, b) = (&self.nodes[p], &self.nodes[c]);
            let dx = b.x - a.x;
            let dy = (b.y - a.y) * 2.0;
            let d = (dx * dx + dy * dy).sqrt().max(0.01);
            let rest = match (a.depth, b.parent) {
                _ if p == 0 => {
                    let (c, s) = (dx.abs().max(0.01), dy.abs());
                    let k = (c * c / (ring_x * ring_x) + s * s / (ring_y * ring_y)).sqrt();
                    (c * c + s * s).sqrt() / k.max(1e-6)
                }
                (0, _) => 10.0,
                _ => 7.0,
            };
            // the first ring holds its distance from the root firmly
            let pull = (d - rest) * if p == 0 { 0.2 } else { 0.06 };
            let (ux, uy) = (dx / d, dy / d);
            f[p].0 += ux * pull;
            f[p].1 += uy * pull;
            f[c].0 -= ux * pull;
            f[c].1 -= uy * pull;
        }
        let (cx, cy) = (area.x as f64 + area.w as f64 / 2.0, area.y as f64 + area.h as f64 / 2.0);
        let margin = 2.0;
        for (i, node) in self.nodes.iter_mut().enumerate() {
            // the root under the panel is not pushed out of it
            if node.fixed || (i == 0 && avoid.is_some()) {
                node.vx = 0.0;
                node.vy = 0.0;
                continue;
            }
            // toward the middle, the root more
            let g = if i == 0 { 0.06 } else { 0.012 };
            let (mut fx, mut fy) = (f[i].0 + (cx - node.x) * g, f[i].1 + (cy - node.y) * 2.0 * g);
            // soft walls: back in from the edges before the hard stop
            let (wx0, wx1) = (area.x as f64 + 4.0, (area.x + area.w) as f64 - 5.0);
            let (wy0, wy1) = (area.y as f64 + 2.0, (area.y + area.h) as f64 - 3.0);
            fx += (wx0 - node.x).max(0.0) * 0.4 - (node.x - wx1).max(0.0) * 0.4;
            fy += ((wy0 - node.y).max(0.0) * 0.8 - (node.y - wy1).max(0.0) * 0.8) * 2.0;
            // out of the clock panel, to its nearest side
            if let Some(o) = avoid {
                let (x0, x1) = (o.x as f64 - 3.0, (o.x + o.w) as f64 + 3.0);
                let (y0, y1) = (o.y as f64 - 1.5, (o.y + o.h) as f64 + 1.5);
                if node.x > x0 && node.x < x1 && node.y > y0 && node.y < y1 {
                    let out = [(x0 - node.x, 0.0), (x1 - node.x, 0.0), (0.0, (y0 - node.y) * 2.0), (0.0, (y1 - node.y) * 2.0)];
                    let (ox, oy) = out.iter().copied().min_by(|a, b| (a.0.abs() + a.1.abs()).total_cmp(&(b.0.abs() + b.1.abs()))).unwrap_or((0.0, 0.0));
                    fx += ox * 0.5;
                    fy += oy * 0.5;
                }
            }
            node.vx = (node.vx + fx * self.alpha) * 0.62;
            node.vy = (node.vy + fy * self.alpha / 2.0) * 0.62;
            node.x = (node.x + node.vx).clamp(area.x as f64 + margin, (area.x + area.w) as f64 - margin - 1.0);
            node.y = (node.y + node.vy).clamp(area.y as f64 + 0.5, (area.y + area.h) as f64 - 1.5);
            // never under the panel: out to its nearest side
            if let (Some(o), false) = (avoid, i == 0) {
                let (x0, x1) = (o.x as f64 - 1.0, (o.x + o.w) as f64 + 1.0);
                let (y0, y1) = (o.y as f64 - 1.0, (o.y + o.h) as f64 + 0.5);
                if node.x > x0 && node.x < x1 && node.y > y0 && node.y < y1 {
                    let d = [(node.x - x0) / 2.0, (x1 - node.x) / 2.0, node.y - y0, y1 - node.y];
                    let k = (0..4).min_by(|&a, &b| d[a].total_cmp(&d[b])).unwrap_or(0);
                    match k {
                        0 => node.x = x0,
                        1 => node.x = x1,
                        2 => node.y = y0,
                        _ => node.y = y1,
                    }
                }
            }
        }
        if self.drag.is_none() {
            self.alpha *= 0.985;
            if self.alpha < 0.004 {
                self.alpha = 0.0;
            }
        }
    }

    fn cell(&self, i: usize) -> (i32, i32) {
        (self.nodes[i].x.round() as i32, self.nodes[i].y.round() as i32)
    }

    /// The node under a cell (from the last frame's targets).
    pub fn hit(&self, col: i32, row: i32) -> Option<usize> {
        self.hits.borrow().iter().rev().find(|(r, _)| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h).map(|h| h.1)
    }

    fn shows_label(&self, i: usize, lit: &HashSet<usize>) -> bool {
        let n = &self.nodes[i];
        i == 0 || n.depth == 0 || n.more > 0 || lit.contains(&i) || (n.dir && n.open) || self.nodes.len() <= 40
    }

    /// Draw into `r`; `pointer` is the pointer's cell, for the hover light.
    pub fn draw(&self, g: &mut Grid, r: CellRect, pointer: Option<(i32, i32)>) {
        let mut hits = self.hits.borrow().clone();
        let hover = pointer.and_then(|(c, rw)| hits.iter().rev().find(|(h, _)| c >= h.x && c < h.x + h.w && rw >= h.y && rw < h.y + h.h).map(|h| h.1));
        let hover = self.drag.as_ref().map(|d| d.node).or(hover);
        let mut lit: HashSet<usize> = HashSet::new();
        if let Some(h) = hover {
            lit.insert(h);
            for &(a, b) in &self.edges {
                if a == h {
                    lit.insert(b);
                }
                if b == h {
                    lit.insert(a);
                }
            }
        }

        // links: braille dots on a 2x4 lattice per cell; per cell the
        // strongest colour wins (0 none, 1 dim, 2 normal, 3 lit, 4 signal)
        let (w, h) = (r.w.max(0) as usize, r.h.max(0) as usize);
        let mut bits = vec![0u8; w * h];
        let mut level = vec![0u8; w * h];
        let mut dot = |sx: i32, sy: i32, lv: u8| {
            let (cx, cy) = (sx.div_euclid(2), sy.div_euclid(4));
            let (x, y) = (cx - r.x, cy - r.y);
            if x < 0 || y < 0 || x >= r.w || y >= r.h {
                return;
            }
            const BIT: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
            let k = y as usize * w + x as usize;
            bits[k] |= BIT[sx.rem_euclid(2) as usize][sy.rem_euclid(4) as usize];
            level[k] = level[k].max(lv);
        };
        let secs = self.born.elapsed().as_secs_f64();
        for (e, &(a, b)) in self.edges.iter().enumerate() {
            let (ax, ay) = self.cell(a);
            let (bx, by) = self.cell(b);
            let (sx0, sy0, sx1, sy1) = (ax * 2 + 1, ay * 4 + 2, bx * 2 + 1, by * 4 + 2);
            let lv = match hover {
                Some(hv) if a == hv || b == hv => 3,
                Some(_) => 1,
                None => 2,
            };
            let steps = (sx1 - sx0).abs().max((sy1 - sy0).abs()).max(1);
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                dot(sx0 + ((sx1 - sx0) as f64 * t).round() as i32, sy0 + ((sy1 - sy0) as f64 * t).round() as i32, lv);
            }
            // a signal running outward now and then (always on lit links)
            let period = 5.0 + (hash(&self.nodes[b].name) % 70) as f64 / 10.0;
            let phase = (secs / period + (e as f64 * 0.37)).fract();
            let window = if lv == 3 { 1.0 } else { 0.25 };
            if phase < window {
                let t = phase / window;
                for k in 0..2 {
                    let tt = (t - k as f64 * 0.04).clamp(0.0, 1.0);
                    dot(sx0 + ((sx1 - sx0) as f64 * tt).round() as i32, sy0 + ((sy1 - sy0) as f64 * tt).round() as i32, 4);
                }
            }
        }
        for y in 0..h {
            for x in 0..w {
                let k = y * w + x;
                if bits[k] == 0 {
                    continue;
                }
                let color = match level[k] {
                    4 => FG,
                    3 => ACCENT,
                    2 => FAINT,
                    _ => LINE,
                };
                let ch = char::from_u32(0x2800 + bits[k] as u32).unwrap_or('·');
                g.put(r.x + x as i32, r.y + y as i32, ch, color);
            }
        }

        // nodes and their names over the links; names placed by importance,
        // one that would cover another is left out
        hits.clear();
        let end = r.x + r.w;
        let mut taken = vec![false; w * h];
        let free = |taken: &Vec<bool>, x0: i32, x1: i32, y: i32| -> bool {
            (x0..x1).all(|x| {
                let (cx, cy) = (x - r.x, y - r.y);
                cx >= 0 && cy >= 0 && cx < r.w && cy < r.h && !taken[cy as usize * w + cx as usize]
            })
        };
        let mut order: Vec<usize> = (0..self.nodes.len()).collect();
        order.sort_by_key(|&i| {
            let n = &self.nodes[i];
            let rank = if hover == Some(i) {
                0
            } else if i == 0 {
                1
            } else if lit.contains(&i) {
                2
            } else if n.depth == 0 {
                3
            } else if n.dir {
                4
            } else {
                5
            };
            (rank, i)
        });
        // every node's own cell is taken first: names do not cover nodes
        for i in 0..self.nodes.len() {
            let (x, y) = self.cell(i);
            let (cx, cy) = (x - r.x, y - r.y);
            if cx >= 0 && cy >= 0 && cx < r.w && cy < r.h {
                taken[cy as usize * w + cx as usize] = true;
            }
        }
        for i in order {
            let n = &self.nodes[i];
            let (x, y) = self.cell(i);
            if x < r.x || y < r.y || x >= end || y >= r.y + r.h {
                continue;
            }
            let dim = hover.is_some() && !lit.contains(&i);
            let base = if n.more > 0 { SUBTLE } else { kind_color(&n.name, n.dir) };
            let color = if dim { FAINT } else { base };
            let glyph = if i == 0 {
                '◉'
            } else if n.more > 0 {
                '◌'
            } else if n.dir {
                if n.open { '◆' } else { '◇' }
            } else {
                '•'
            };
            g.put_bg(x, y, glyph, color, BG);
            let mut rect = CellRect::new(x - 1, y, 3, 1);
            if self.shows_label(i, &lit) {
                let name = if n.more > 0 {
                    n.name.clone()
                } else {
                    let s: String = n.name.chars().take(if lit.contains(&i) { 40 } else { 22 }).collect();
                    if n.dir && i != 0 { format!("{s}/") } else { s }
                };
                let len = name.chars().count() as i32;
                // right of the node (a blank cell between), else left, else
                // centred on the row below or above, else none
                let spots = [
                    (x + 1, x + 2 + len, y, x + 2),
                    (x - 1 - len, x, y, x - 1 - len),
                    (x - len / 2, x - len / 2 + len, y + 1, x - len / 2),
                    (x - len / 2, x - len / 2 + len, y - 1, x - len / 2),
                ];
                let spot = spots.iter().copied().find(|&(g0, g1, gy, _)| g0 >= r.x && g1 <= end && free(&taken, g0, g1, gy));
                if let Some((gap0, gap1, ly, tx)) = spot {
                    let fg = if i == 0 { ACCENT } else if hover == Some(i) { FG } else if dim { FAINT } else if n.depth == 0 || lit.contains(&i) { base } else { SUBTLE };
                    let bg = if hover == Some(i) { DIM_HOVER } else { BG };
                    for gx in gap0..gap1 {
                        g.put_bg(gx, ly, ' ', fg, bg);
                        let (cx, cy) = (gx - r.x, ly - r.y);
                        taken[cy as usize * w + cx as usize] = true;
                    }
                    g.text(tx, ly, &name, fg, Some(bg), end);
                    let (x0, x1) = (gap0.min(x - 1), gap1.max(x + 2));
                    rect = if ly == y { CellRect::new(x0, y, x1 - x0, 1) } else { CellRect::new(x0, y.min(ly), x1 - x0, 2) };
                }
            }
            // the root under the clock panel is not a target there
            if !(i == 0 && n.fixed && self.drag.is_none()) {
                hits.push((rect, i));
            }
        }
        *self.hits.borrow_mut() = hits;
    }

    // ── pointer ──

    /// A press: start dragging the node under the pointer.
    pub fn press(&mut self, node: usize, at: (f64, f64)) {
        self.nodes[node].fixed = true;
        self.drag = Some(Drag { node, moved: false, from: at });
    }

    /// The pointer moved to cell `at` (fractional): the dragged node follows.
    pub fn motion(&mut self, at: (f64, f64)) {
        let Some(d) = self.drag.as_mut() else { return };
        if (at.0 - d.from.0).abs() + (at.1 - d.from.1).abs() > 0.8 {
            d.moved = true;
        }
        if d.moved {
            let n = &mut self.nodes[d.node];
            n.x = at.0;
            n.y = at.1;
            self.alpha = self.alpha.max(0.3);
        }
    }

    /// The release: what a click on a node does (a drag only moved it).
    pub fn release(&mut self) -> Option<Click> {
        let d = self.drag.take()?;
        self.nodes[d.node].fixed = false;
        if d.moved {
            self.alpha = self.alpha.max(0.3);
            return None;
        }
        let double = self.last_click.is_some_and(|(t, n)| n == d.node && t.elapsed() < std::time::Duration::from_millis(450));
        self.last_click = if double { None } else { Some((Instant::now(), d.node)) };
        let n = &self.nodes[d.node];
        if n.more > 0 {
            // "+N": the folder in the files panel
            return n.parent.map(|p| Click::Show(self.nodes[p].path.clone()));
        }
        if double {
            return Some(Click::Open(n.path.clone(), n.dir));
        }
        if n.dir && d.node != 0 {
            let path = n.path.clone();
            if !self.toggled.remove(&path) {
                self.toggled.insert(path);
            }
            self.rebuild();
        }
        None
    }

    pub fn path_of(&self, node: usize) -> Option<PathBuf> {
        self.nodes.get(node).filter(|n| n.more == 0).map(|n| n.path.clone())
    }
}

pub enum Click {
    Open(PathBuf, bool),
    Show(PathBuf),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PathBuf {
        let base = std::env::temp_dir().join(format!("nande-graph-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["2026-2027", "Ebooks Archive", "RefConf", "Robot Arm", "robot-kol-projesi", "YA_Sinav_Arsivi", "Yapay Zeka", "Yöneylem Araştırması Final"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        for f in ["silah sistem teknolojileri notu.pdf", "YA_Sinav_Arsivi.zip", "Yöneylem.md"] {
            std::fs::write(base.join(f), "").unwrap();
        }
        for i in 0..15 {
            std::fs::write(base.join("Robot Arm").join(format!("part{i}.stl")), "").unwrap();
        }
        for f in ["a.png", "notes.txt", "plan.pdf"] {
            std::fs::write(base.join("Yapay Zeka").join(f), "").unwrap();
        }
        base
    }

    #[test]
    fn builds_caps_and_settles() {
        let base = sample();
        let mut g = Graph::new(base.clone());
        // root + 11 entries + 12 of Robot Arm + "+3" + 3 of Yapay Zeka
        assert_eq!(g.nodes.len(), 1 + 11 + 12 + 1 + 3, "{:?}", g.nodes.iter().map(|n| &n.name).collect::<Vec<_>>());
        assert!(g.nodes.iter().any(|n| n.name == "+3"));
        let area = CellRect::new(2, 2, 180, 48);
        for _ in 0..600 {
            g.step(area, Some(CellRect::new(70, 16, 46, 17)));
        }
        assert_eq!(g.alpha, 0.0, "cools down");
        for n in &g.nodes {
            assert!(n.x >= 2.0 && n.x < 182.0 && n.y >= 2.0 && n.y < 50.0, "{} at {},{}", n.name, n.x, n.y);
        }
        // closing a folder takes its entries away
        let robot = g.nodes.iter().position(|n| n.name == "Robot Arm").unwrap();
        g.press(robot, (0.0, 0.0));
        let _ = g.release();
        assert_eq!(g.nodes.len(), 1 + 11 + 3);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// cargo test graph_picture -- --nocapture --ignored
    #[test]
    #[ignore]
    fn graph_picture() {
        let base = sample();
        let mut g = Graph::new(base.clone());
        let area = CellRect::new(1, 1, 190, 50);
        let clock = CellRect::new(72, 17, 46, 17);
        for _ in 0..700 {
            g.step(area, Some(clock));
        }
        let mut grid = Grid::new(192, 52, BG);
        g.draw(&mut grid, area, None);
        grid.fill(clock, ' ', FG, BG);
        grid.frame(clock, crate::grid::Line::Single, LINE);
        for y in 0..grid.rows {
            let row: String = (0..grid.cols).map(|x| grid.cells[(y * grid.cols + x) as usize].ch).collect();
            println!("{}", row.trim_end());
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
