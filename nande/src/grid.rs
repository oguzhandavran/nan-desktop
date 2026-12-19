//! The character grid every NaNDE surface (bar, frames, background) is drawn on,
//! and its rasterizer. Box-drawing and block glyphs are drawn procedurally so
//! frames join pixel-perfectly across cells, like a real terminal does.

use std::collections::HashMap;

use smithay::utils::{Buffer, Rectangle};

pub type Rgb = [u8; 3];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
    /// Fully transparent (overlay layers): whatever is behind shows through.
    pub clear: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct CellRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl CellRect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    /// The area inside a 1-cell frame.
    pub fn inner(self) -> Self {
        Self::new(self.x + 1, self.y + 1, (self.w - 2).max(0), (self.h - 2).max(0))
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Grid {
    pub cols: i32,
    pub rows: i32,
    pub cells: Vec<Cell>,
}

#[derive(Clone, Copy)]
pub enum Line {
    Single,
    #[allow(dead_code)]
    Double,
}

impl Grid {
    pub fn new(cols: i32, rows: i32, bg: Rgb) -> Self {
        let blank = Cell { ch: ' ', fg: bg, bg, clear: false };
        Self {
            cols,
            rows,
            cells: vec![blank; (cols.max(0) * rows.max(0)) as usize],
        }
    }

    /// A grid that is see-through until something is drawn on it.
    pub fn transparent(cols: i32, rows: i32) -> Self {
        let blank = Cell { ch: ' ', fg: [0; 3], bg: [0; 3], clear: true };
        Self {
            cols,
            rows,
            cells: vec![blank; (cols.max(0) * rows.max(0)) as usize],
        }
    }

    /// Make a region see-through again.
    pub fn clear(&mut self, r: CellRect) {
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                if let Some(i) = self.idx(x, y) {
                    self.cells[i] = Cell { ch: ' ', fg: [0; 3], bg: [0; 3], clear: true };
                }
            }
        }
    }

    pub fn at(&self, x: i32, y: i32) -> char {
        self.idx(x, y).map(|i| self.cells[i].ch).unwrap_or(' ')
    }

    pub fn is_clear(&self) -> bool {
        self.cells.iter().all(|c| c.clear)
    }

    fn idx(&self, x: i32, y: i32) -> Option<usize> {
        (x >= 0 && y >= 0 && x < self.cols && y < self.rows).then(|| (y * self.cols + x) as usize)
    }

    pub fn put(&mut self, x: i32, y: i32, ch: char, fg: Rgb) {
        if let Some(i) = self.idx(x, y) {
            self.cells[i].ch = ch;
            self.cells[i].fg = fg;
        }
    }

    pub fn put_bg(&mut self, x: i32, y: i32, ch: char, fg: Rgb, bg: Rgb) {
        if let Some(i) = self.idx(x, y) {
            self.cells[i] = Cell { ch, fg, bg, clear: false };
        }
    }

    /// Write text, clipped to `max_x` (exclusive). Returns the x after the text.
    pub fn text(&mut self, x: i32, y: i32, s: &str, fg: Rgb, bg: Option<Rgb>, max_x: i32) -> i32 {
        let mut cx = x;
        for ch in s.chars() {
            if cx >= max_x.min(self.cols) {
                break;
            }
            match bg {
                Some(bg) => self.put_bg(cx, y, ch, fg, bg),
                None => self.put(cx, y, ch, fg),
            }
            cx += 1;
        }
        cx
    }

    pub fn fill(&mut self, r: CellRect, ch: char, fg: Rgb, bg: Rgb) {
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                self.put_bg(x, y, ch, fg, bg);
            }
        }
    }

    pub fn frame(&mut self, r: CellRect, line: Line, fg: Rgb) {
        if r.w < 2 || r.h < 2 {
            return;
        }
        let [h, v, tl, tr, bl, br] = match line {
            Line::Single => ['─', '│', '┌', '┐', '└', '┘'],
            Line::Double => ['═', '║', '╔', '╗', '╚', '╝'],
        };
        let (x1, y1) = (r.x + r.w - 1, r.y + r.h - 1);
        for x in r.x + 1..x1 {
            self.put(x, r.y, h, fg);
            self.put(x, y1, h, fg);
        }
        for y in r.y + 1..y1 {
            self.put(r.x, y, v, fg);
            self.put(x1, y, v, fg);
        }
        self.put(r.x, r.y, tl, fg);
        self.put(x1, r.y, tr, fg);
        self.put(r.x, y1, bl, fg);
        self.put(x1, y1, br, fg);
    }
}

// ───────────────────────── rasterizer ─────────────────────────

const FONT_CANDIDATES: &[&str] = &[
    "/usr/share/fonts/TTF/JetBrainsMonoNLNerdFontMono-Regular.ttf",
    "/usr/share/fonts/TTF/JetBrainsMonoNerdFontMono-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
];

/// VT323 (a pixel font) is drawn on its 24 px grid; vector fonts at 16 px.
pub fn default_px() -> f32 {
    let vt = std::env::var("NANDE_FONT").map(|f| f.to_lowercase().contains("vt323")).unwrap_or_else(|_| {
        std::env::var("HOME")
            .map(|h| std::path::Path::new(&h).join(".local/share/fonts/VT323-Regular.ttf").exists())
            .unwrap_or(false)
    });
    if vt { 24.0 } else { 16.0 }
}

pub struct Raster {
    font: fontdue::Font,
    /// For characters the main font lacks (Turkish letters, ° · in pixel fonts).
    fallback: Option<(fontdue::Font, f32)>,
    /// Pixel fonts: no antialiasing, every pixel fully on or off.
    crisp: bool,
    px: f32,
    pub cell_w: i32,
    pub cell_h: i32,
    baseline: i32,
    cache: HashMap<char, (fontdue::Metrics, Vec<u8>)>,
}

impl Raster {
    pub fn load(px: f32) -> Result<Self, String> {
        // a user-installed pixel font wins: ~/.local/share/fonts/VT323-Regular.ttf
        let user_font = std::env::var("HOME")
            .ok()
            .map(|h| format!("{h}/.local/share/fonts/VT323-Regular.ttf"));
        let path = std::env::var("NANDE_FONT")
            .ok()
            .into_iter()
            .chain(user_font)
            .chain(FONT_CANDIDATES.iter().map(|s| s.to_string()))
            .find(|p| std::path::Path::new(p).exists())
            .ok_or("no monospace font found (set NANDE_FONT)")?;
        let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
        let font = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default())
            .map_err(|e| format!("{path}: {e}"))?;
        let lm = font
            .horizontal_line_metrics(px)
            .ok_or("font has no horizontal metrics")?;
        let cell_w = font.metrics('M', px).advance_width.round().max(1.0) as i32;
        let cell_h = (lm.ascent - lm.descent).ceil().max(1.0) as i32;
        tracing::info!("font {path} @ {px}px -> cell {cell_w}x{cell_h}");
        let fallback = FONT_CANDIDATES
            .iter()
            .filter(|p| **p != path && std::path::Path::new(p).exists())
            .find_map(|p| fontdue::Font::from_bytes(std::fs::read(p).ok()?, fontdue::FontSettings::default()).ok())
            .map(|f| {
                // size it so its advance fits our cell
                let adv = f.metrics('M', px).advance_width.max(1.0);
                let fpx = px * (cell_w as f32 / adv).min(1.0);
                (f, fpx)
            });
        let crisp = path.to_lowercase().contains("vt323") || std::env::var("NANDE_FONT_CRISP").is_ok();
        Ok(Self {
            font,
            fallback,
            crisp,
            px,
            cell_w,
            cell_h,
            baseline: lm.ascent.round() as i32,
            cache: HashMap::new(),
        })
    }

    /// Redraw the cells of `grid` that differ from `prev` into an ARGB8888
    /// buffer of `grid.cols*cell_w` x `grid.rows*cell_h` pixels.
    /// Returns damaged regions in buffer coordinates.
    pub fn draw(&mut self, grid: &Grid, prev: Option<&Grid>, buf: &mut [u8]) -> Vec<Rectangle<i32, Buffer>> {
        let stride = grid.cols * self.cell_w;
        let prev = prev.filter(|p| p.cols == grid.cols && p.rows == grid.rows);
        let mut damage = Vec::new();
        for y in 0..grid.rows {
            let mut run: Option<(i32, i32)> = None;
            for x in 0..grid.cols {
                let i = (y * grid.cols + x) as usize;
                let cell = grid.cells[i];
                if prev.is_some_and(|p| p.cells[i] == cell) {
                    continue;
                }
                self.draw_cell(buf, stride, x * self.cell_w, y * self.cell_h, cell);
                run = Some(match run {
                    Some((s, _)) => (s, x),
                    None => (x, x),
                });
            }
            if let Some((s, e)) = run {
                damage.push(Rectangle::new(
                    (s * self.cell_w, y * self.cell_h).into(),
                    ((e - s + 1) * self.cell_w, self.cell_h).into(),
                ));
            }
        }
        damage
    }

    fn draw_cell(&mut self, buf: &mut [u8], stride: i32, px: i32, py: i32, cell: Cell) {
        let (cw, ch) = (self.cell_w, self.cell_h);
        if cell.clear {
            for y in 0..ch {
                let o = (((py + y) * stride + px) * 4) as usize;
                if let Some(row) = buf.get_mut(o..o + (cw * 4) as usize) {
                    row.fill(0);
                }
            }
            return;
        }
        let mut put = |x: i32, y: i32, a: u8| {
            if x < 0 || y < 0 || x >= cw || y >= ch {
                return;
            }
            let o = (((py + y) * stride + px + x) * 4) as usize;
            if o + 3 >= buf.len() {
                return;
            }
            let mix = |f: u8, b: u8| ((f as u32 * a as u32 + b as u32 * (255 - a as u32)) / 255) as u8;
            buf[o] = mix(cell.fg[2], cell.bg[2]);
            buf[o + 1] = mix(cell.fg[1], cell.bg[1]);
            buf[o + 2] = mix(cell.fg[0], cell.bg[0]);
            buf[o + 3] = 255;
        };
        for y in 0..ch {
            for x in 0..cw {
                put(x, y, 0);
            }
        }
        if cell.ch == ' ' {
            return;
        }
        if draw_procedural(cell.ch, cw, ch, &mut put) {
            return;
        }
        let px_size = self.px;
        let font = &self.font;
        let fallback = &self.fallback;
        let crisp = self.crisp;
        let (m, bitmap) = self.cache.entry(cell.ch).or_insert_with(|| {
            let (m, mut bmp) = match fallback {
                Some((fb, fpx)) if font.lookup_glyph_index(cell.ch) == 0 => fb.rasterize(cell.ch, *fpx),
                _ => font.rasterize(cell.ch, px_size),
            };
            if crisp {
                bmp.iter_mut().for_each(|a| *a = if *a >= 110 { 255 } else { 0 });
            }
            (m, bmp)
        });
        let ox = m.xmin;
        let oy = self.baseline - (m.height as i32 + m.ymin);
        for gy in 0..m.height as i32 {
            for gx in 0..m.width as i32 {
                let a = bitmap[(gy * m.width as i32 + gx) as usize];
                if a > 0 {
                    put(ox + gx, oy + gy, a);
                }
            }
        }
    }
}

/// Box drawing / block elements. Returns false for anything else.
fn draw_procedural(c: char, w: i32, h: i32, put: &mut impl FnMut(i32, i32, u8)) -> bool {
    let t = (w / 10).max(1);
    let (cx, cy) = (w / 2, h / 2);
    let mut rect = |x0: i32, y0: i32, x1: i32, y1: i32, a: u8| {
        for y in y0.max(0)..y1.min(h) {
            for x in x0.max(0)..x1.min(w) {
                put(x, y, a);
            }
        }
    };
    // blocks
    match c {
        '█' => return { rect(0, 0, w, h, 255); true },
        '▀' => return { rect(0, 0, w, h / 2, 255); true },
        '▄' => return { rect(0, h / 2, w, h, 255); true },
        '░' => return { rect(0, 0, w, h, 64); true },
        '▒' => return { rect(0, 0, w, h, 128); true },
        '▓' => return { rect(0, 0, w, h, 192); true },
        _ => {}
    }
    // single lines: (up, down, left, right)
    let single = match c {
        '─' => Some((0, 0, 1, 1)),
        '│' => Some((1, 1, 0, 0)),
        '┌' => Some((0, 1, 0, 1)),
        '┐' => Some((0, 1, 1, 0)),
        '└' => Some((1, 0, 0, 1)),
        '┘' => Some((1, 0, 1, 0)),
        '├' => Some((1, 1, 0, 1)),
        '┤' => Some((1, 1, 1, 0)),
        '┬' => Some((0, 1, 1, 1)),
        '┴' => Some((1, 0, 1, 1)),
        '┼' => Some((1, 1, 1, 1)),
        _ => None,
    };
    if let Some((u, d, l, r)) = single {
        let (x0, x1) = (cx - t / 2, cx - t / 2 + t);
        let (y0, y1) = (cy - t / 2, cy - t / 2 + t);
        if u == 1 { rect(x0, 0, x1, y1, 255); }
        if d == 1 { rect(x0, y0, x1, h, 255); }
        if l == 1 { rect(0, y0, x1, y1, 255); }
        if r == 1 { rect(x0, y0, w, y1, 255); }
        return true;
    }
    // double lines, two strokes `d` px either side of the center
    let d = (t + 1).max(2);
    let hl = |rect: &mut dyn FnMut(i32, i32, i32, i32, u8), y: i32, x0: i32, x1: i32| rect(x0, y, x1, y + t, 255);
    let vl = |rect: &mut dyn FnMut(i32, i32, i32, i32, u8), x: i32, y0: i32, y1: i32| rect(x, y0, x + t, y1, 255);
    let (n, p) = (-d, d);
    match c {
        '═' => { hl(&mut rect, cy + n, 0, w); hl(&mut rect, cy + p, 0, w); }
        '║' => { vl(&mut rect, cx + n, 0, h); vl(&mut rect, cx + p, 0, h); }
        '╔' => {
            hl(&mut rect, cy + n, cx + n, w); hl(&mut rect, cy + p, cx + p, w);
            vl(&mut rect, cx + n, cy + n, h); vl(&mut rect, cx + p, cy + p, h);
        }
        '╗' => {
            hl(&mut rect, cy + n, 0, cx + p + t); hl(&mut rect, cy + p, 0, cx + n + t);
            vl(&mut rect, cx + p, cy + n, h); vl(&mut rect, cx + n, cy + p, h);
        }
        '╚' => {
            hl(&mut rect, cy + p, cx + n, w); hl(&mut rect, cy + n, cx + p, w);
            vl(&mut rect, cx + n, 0, cy + p + t); vl(&mut rect, cx + p, 0, cy + n + t);
        }
        '╝' => {
            hl(&mut rect, cy + p, 0, cx + p + t); hl(&mut rect, cy + n, 0, cx + n + t);
            vl(&mut rect, cx + p, 0, cy + p + t); vl(&mut rect, cx + n, 0, cy + n + t);
        }
        _ => return false,
    }
    true
}
