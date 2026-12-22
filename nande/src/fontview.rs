//! The font viewer (i on a .ttf/.otf in the file manager, or `nande msg font
//! <file>`): the font's names and a sample drawn with the font itself, two
//! by two pixels to a cell in quadrant blocks, and a key to install it for
//! this user (`~/.local/share/fonts`, then fc-cache).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use smithay::input::keyboard::Keysym;

use crate::desktop::{ACCENT, FG, MID, RED};
use crate::grid::Grid;

/// A coverage bitmap, one byte per pixel.
pub struct Bitmap {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Bitmap {
    fn new(w: usize, h: usize) -> Self {
        Bitmap { w, h, px: vec![0; w * h] }
    }

    fn get(&self, x: usize, y: usize) -> u8 {
        if x < self.w && y < self.h {
            self.px[y * self.w + x]
        } else {
            0
        }
    }

    /// The quadrant block for cell (cx, cy): two pixels across, and two
    /// bands of `k` pixel rows down (a cell is about twice as tall as wide,
    /// so k = 2 keeps the letters' shape). A band is on when most of it is.
    pub fn cell(&self, cx: usize, cy: usize, k: usize) -> char {
        const Q: [char; 16] = [' ', '▘', '▝', '▀', '▖', '▌', '▞', '▛', '▗', '▚', '▐', '▜', '▄', '▙', '▟', '█'];
        let k = k.max(1);
        let on = |x: usize, band: usize| {
            let sum: u32 = (0..k).map(|i| self.get(x, band * k + i) as u32).sum();
            sum / k as u32 >= 110
        };
        let (x, b) = (cx * 2, cy * 2);
        let i = on(x, b) as usize | (on(x + 1, b) as usize) << 1 | (on(x, b + 1) as usize) << 2 | (on(x + 1, b + 1) as usize) << 3;
        Q[i]
    }
}

/// Lay `text` out at `px` pixels, wrapped at `width` pixels on spaces.
pub fn render(font: &fontdue::Font, text: &str, px: f32, width: usize) -> Bitmap {
    let lm = font.horizontal_line_metrics(px);
    let (ascent, line_h) = lm.map(|m| (m.ascent, m.new_line_size)).unwrap_or((px * 0.8, px * 1.2));
    let line_h = line_h.ceil().max(1.0) as usize;
    let adv = |c: char| font.metrics(c, px).advance_width;
    // wrap first, so the bitmap is the right height
    let mut lines: Vec<String> = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        let mut w = 0.0;
        for word in para.split(' ') {
            let ww: f32 = word.chars().map(adv).sum();
            let sp = adv(' ');
            if !line.is_empty() && w + sp + ww > width as f32 {
                lines.push(std::mem::take(&mut line));
                w = 0.0;
            }
            if !line.is_empty() {
                line.push(' ');
                w += sp;
            }
            line.push_str(word);
            w += ww;
        }
        lines.push(line);
    }
    let mut bm = Bitmap::new(width, line_h * lines.len());
    for (li, line) in lines.iter().enumerate() {
        let base = li as f32 * line_h as f32 + ascent;
        let mut pen = 0.0f32;
        for c in line.chars() {
            let (m, cov) = font.rasterize(c, px);
            let gx = (pen + m.xmin as f32).round() as i64;
            let gy = (base - m.height as f32 - m.ymin as f32).round() as i64;
            for y in 0..m.height {
                for x in 0..m.width {
                    let (tx, ty) = (gx + x as i64, gy + y as i64);
                    if tx >= 0 && ty >= 0 && (tx as usize) < bm.w && (ty as usize) < bm.h {
                        let i = ty as usize * bm.w + tx as usize;
                        bm.px[i] = bm.px[i].max(cov[y * m.width + x]);
                    }
                }
            }
            pen += m.advance_width;
        }
    }
    bm
}

/// (family, style, full name) from the name table.
pub fn names(data: &[u8]) -> (String, String, String) {
    let Ok(face) = ttf_parser::Face::parse(data, 0) else { return Default::default() };
    let get = |id: u16| {
        face.names()
            .into_iter()
            .filter(|n| n.name_id == id)
            .find_map(|n| n.to_string())
            .unwrap_or_default()
    };
    (get(ttf_parser::name_id::FAMILY), get(ttf_parser::name_id::SUBFAMILY), get(ttf_parser::name_id::FULL_NAME))
}

pub fn fonts_dir() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| crate::files::home().join(".local/share"));
    data.join("fonts")
}

/// Copy the font into `dir`; Err when one of that name is there already.
pub fn install_to(file: &Path, dir: &Path) -> Result<PathBuf, String> {
    let name = file.file_name().ok_or("no file name")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let to = dir.join(name);
    if to.exists() {
        return Err(crate::i18n::tf("{} is already installed", &[&name.to_string_lossy()]));
    }
    std::fs::copy(file, &to).map_err(|e| e.to_string())?;
    Ok(to)
}

pub fn is_font(p: &Path) -> bool {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "ttf" | "otf" | "ttc")
}

pub const SAMPLE: &str = "The quick brown fox jumps over the lazy dog. Pijamalı hasta yağız şoföre çabucak güvendi.";

pub struct FontView {
    pub file: PathBuf,
    font: fontdue::Font,
    pub family: String,
    pub style: String,
    pub full: String,
    pub glyphs: u16,
    pub mono: bool,
    /// the sample's size in pixels
    pub px: f32,
    /// characters of the sample the font lacks
    pub missing: String,
    pub status: Option<(String, bool)>,
    done: Arc<Mutex<Option<Result<String, String>>>>,
    hit: std::cell::Cell<crate::grid::CellRect>,
}

impl FontView {
    pub fn open(file: PathBuf) -> Result<Self, String> {
        let data = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let font = fontdue::Font::from_bytes(data.as_slice(), fontdue::FontSettings::default()).map_err(|e| crate::i18n::tf("not a font: {}", &[e]))?;
        let (family, style, full) = names(&data);
        let face = ttf_parser::Face::parse(&data, 0).ok();
        let glyphs = face.as_ref().map(|f| f.number_of_glyphs()).unwrap_or(0);
        let mono = face.as_ref().is_some_and(|f| f.is_monospaced());
        let mut missing: Vec<char> = SAMPLE.chars().filter(|c| !c.is_whitespace() && font.lookup_glyph_index(*c) == 0).collect();
        missing.dedup();
        Ok(FontView { file, font, family, style, full, glyphs, mono, px: 28.0, missing: missing.into_iter().collect(), status: None, done: Arc::default(), hit: Default::default() })
    }

    fn install(&mut self) {
        match install_to(&self.file, &fonts_dir()) {
            Ok(to) => {
                self.status = Some((crate::i18n::t("installed; updating the font cache…").into(), false));
                let slot = self.done.clone();
                let dir = fonts_dir();
                std::thread::spawn(move || {
                    let ok = std::process::Command::new("fc-cache").arg("-f").arg(&dir).stdin(std::process::Stdio::null()).output().is_ok_and(|o| o.status.success());
                    let msg = if ok { crate::i18n::tf("installed to {}", &[&to.display().to_string()]) } else { crate::i18n::tf("installed to {} (fc-cache failed)", &[&to.display().to_string()]) };
                    *slot.lock().unwrap() = Some(Ok(msg));
                });
            }
            Err(e) => self.status = Some((e, true)),
        }
    }
}

impl crate::apps::App for FontView {
    fn key(&mut self, sym: Keysym, ch: Option<char>) -> bool {
        match sym {
            Keysym::Escape | Keysym::q => return false,
            Keysym::Up | Keysym::plus | Keysym::equal => self.px = (self.px + 4.0).min(96.0),
            Keysym::Down | Keysym::minus => self.px = (self.px - 4.0).max(8.0),
            Keysym::Return | Keysym::KP_Enter => self.install(),
            _ => {
                if ch == Some('I') || ch == Some('i') {
                    self.install();
                }
            }
        }
        true
    }

    fn click(&mut self, col: i32, row: i32) -> bool {
        crate::apps::inside(&self.hit.get(), col, row)
    }

    fn wheel(&mut self, down: bool) {
        self.px = if down { (self.px - 2.0).max(8.0) } else { (self.px + 2.0).min(96.0) };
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
        let w = (g.cols - 6).min(110);
        let h = (g.rows - 4).min(40);
        let Some(r) = crate::ui::open(g, w, h, 40, 12, "", crate::desktop::LINE) else { return };
        self.hit.set(r);
        let name = self.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        g.text(r.x + 2, r.y, &format!(" {} ", crate::i18n::tf("font {}", &[&name])), FG, None, r.x + r.w - 2);
        let (left, right) = (r.x + 3, r.x + r.w - 2);
        let title = if self.full.is_empty() { format!("{} {}", self.family, self.style) } else { self.full.clone() };
        let x = g.text(left, r.y + 1, &title, ACCENT, None, right);
        let mut info = crate::i18n::tf("{} glyphs", &[&self.glyphs.to_string()]);
        if self.mono {
            info.push_str(&format!(", {}", crate::i18n::t("monospaced")));
        }
        info.push_str(&format!(", {}px", self.px));
        g.text(x + 2, r.y + 1, &info, MID, None, right);
        crate::ui::rule(g, r, r.y + 2);
        // the samples, drawn with the font: big name, the alphabet, a sentence
        let cols = (right - left).max(1) as usize;
        let text = format!("{}\nABCDEFGHIJKLM NOPQRSTUVWXYZ abcdefghijklm nopqrstuvwxyz 0123456789 ĞÜŞİÖÇ ğüşıöç\n{}", if self.family.is_empty() { &name } else { &self.family }, SAMPLE);
        let bm = render(&self.font, &text, self.px, cols * 2);
        let rows = ((r.h - 6).max(1) as usize).min(bm.h.div_ceil(4));
        for cy in 0..rows {
            for cx in 0..cols {
                let c = bm.cell(cx, cy, 2);
                if c != ' ' {
                    g.put(left + cx as i32, r.y + 3 + cy as i32, c, FG);
                }
            }
        }
        let sy = r.y + r.h - 2;
        crate::ui::rule(g, r, sy - 1);
        let (msg, err) = match &self.status {
            Some((m, e)) => (m.clone(), *e),
            None if !self.missing.is_empty() => (crate::i18n::tf("missing: {}", &[&self.missing]), false),
            None => (self.file.display().to_string(), false),
        };
        g.text(left, sy, &msg, if err { RED } else { MID }, None, right);
        crate::ui::hint(g, r, "enter install  up/down size  esc close");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A font that is surely here: the one NaNDE draws with.
    fn some_font() -> Option<PathBuf> {
        let out = std::process::Command::new("fc-match").args(["-f", "%{file}", "monospace"]).output().ok()?;
        let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).to_string());
        (p.is_file() && is_font(&p)).then_some(p)
    }

    #[test]
    fn quadrants() {
        let mut bm = Bitmap::new(4, 2);
        bm.px = vec![255, 0, 255, 255, 0, 255, 255, 255];
        assert_eq!(bm.cell(0, 0, 1), '▚');
        assert_eq!(bm.cell(1, 0, 1), '█');
        assert_eq!(bm.cell(5, 5, 1), ' ', "outside is blank");
        // two rows to a band: the upper band is the average of rows 0 and 1
        assert_eq!(bm.cell(0, 0, 2), '▀');
    }

    #[test]
    fn renders_and_names_a_font() {
        let Some(p) = some_font() else { return };
        let v = FontView::open(p.clone()).unwrap();
        assert!(!v.family.is_empty(), "{p:?} has a family name");
        assert!(v.glyphs > 50);
        let bm = render(&v.font, "Hello world, wrapped", 16.0, 60);
        assert!(bm.h > 16, "wraps onto more than one line");
        assert!(bm.px.iter().any(|&c| c > 200), "some ink");
    }

    #[test]
    fn installs_once() {
        let Some(p) = some_font() else { return };
        let dir = std::env::temp_dir().join(format!("nande-fonts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let to = install_to(&p, &dir).unwrap();
        assert!(to.is_file());
        assert!(install_to(&p, &dir).is_err(), "a second install is refused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn not_a_font() {
        let f = std::env::temp_dir().join(format!("nande-notfont-{}.ttf", std::process::id()));
        std::fs::write(&f, b"hello").unwrap();
        assert!(FontView::open(f.clone()).is_err());
        let _ = std::fs::remove_file(&f);
    }
}
