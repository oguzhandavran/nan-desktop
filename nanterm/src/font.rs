//! The same font NaNDE draws its grid with, rasterized with fontdue.
//! Characters the font lacks come from the fallback list, then from the font
//! fontconfig names (CJK, symbols); colour emoji come from the bitmap strikes
//! of an emoji font (CBDT/sbix, decoded as PNG). Ligatures: runs of
//! punctuation are shaped with rustybuzz and the cells get the glyphs the
//! font's `calt`/`liga` lookups chose.

use std::collections::HashMap;

const CANDIDATES: &[&str] = &[
    "/usr/share/fonts/TTF/JetBrainsMonoNLNerdFontMono-Regular.ttf",
    "/usr/share/fonts/TTF/JetBrainsMonoNerdFontMono-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
    // Debian, Ubuntu, Fedora paths
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
];

fn user_pixel_font() -> Option<String> {
    let h = std::env::var("HOME").ok()?;
    let p = format!("{h}/.local/share/fonts/VT323-Regular.ttf");
    std::path::Path::new(&p).exists().then_some(p)
}

/// The size NaNDE would pick: NANDE_FONT_SIZE, else 24 px for VT323, 16 for vector fonts.
pub fn default_px() -> f32 {
    let env = |k: &str| std::env::var(k).ok()?.parse::<f32>().ok();
    if let Some(px) = env("NANTERM_FONT_SIZE").or(crate::config::get().font_size).or_else(|| env("NANDE_FONT_SIZE")) {
        return px.clamp(6.0, 96.0);
    }
    let path = font_path().unwrap_or_default().to_lowercase();
    if path.contains("vt323") {
        24.0
    } else {
        16.0
    }
}

pub fn font_path() -> Option<String> {
    std::env::var("NANTERM_FONT")
        .ok()
        .into_iter()
        .chain(crate::config::get().font.as_deref().map(crate::config::expand))
        .chain(std::env::var("NANDE_FONT").ok())
        .chain(user_pixel_font())
        .chain(CANDIDATES.iter().map(|s| s.to_string()))
        .find(|p| std::path::Path::new(p).exists())
}

pub struct Glyph {
    pub left: i32,
    pub top: i32,
    pub w: usize,
    pub h: usize,
    pub cov: Vec<u8>,
    /// a colour glyph (emoji), 0xAARRGGBB per pixel; `cov` is then empty
    pub color: Option<Vec<u32>>,
}

/// A cell's ligature code from [`Font::shape`]: draw as usual.
pub const LIG_NONE: u32 = 0;
/// The cell is covered by the glyph of a cell to its left: draw no glyph.
pub const LIG_COVERED: u32 = 1;

/// Characters that start or continue ligatures in programming fonts.
fn lig_char(c: char) -> bool {
    "-=<>!&|+*/\\:.~?#%_$^@;[]{}()".contains(c)
}

pub struct Font {
    main: fontdue::Font,
    fallback: Vec<(fontdue::Font, f32)>,
    crisp: bool,
    pub px: f32,
    pub cell_w: i32,
    pub cell_h: i32,
    pub baseline: i32,
    cache: HashMap<char, Option<Glyph>>,
    /// Fonts fontconfig found for characters the others lack, by path.
    extra: Vec<(String, fontdue::Font)>,
    /// the main font's file, for shaping; None when ligatures are off
    shaping: Option<Vec<u8>>,
    shaped: HashMap<String, Vec<u32>>,
    by_id: HashMap<u16, Option<Glyph>>,
    /// the colour emoji font's file (looked up once)
    emoji: Option<Option<Vec<u8>>>,
}

/// Ask fontconfig which installed font has `c`.
fn fc_match(c: char) -> Option<String> {
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", &format!(":charset={:x}", c as u32)])
        .output()
        .ok()?;
    let path = String::from_utf8(out.stdout).ok()?;
    (!path.is_empty() && std::path::Path::new(&path).exists()).then_some(path)
}

impl Font {
    pub fn load(px: f32) -> Result<Font, String> {
        let path = font_path().ok_or("no monospace font found (set NANTERM_FONT)")?;
        let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
        let main = fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).map_err(|e| format!("{path}: {e}"))?;
        let lm = main.horizontal_line_metrics(px).ok_or("font has no line metrics")?;
        let cell_w = main.metrics('M', px).advance_width.round().max(1.0) as i32;
        let cell_h = (lm.ascent - lm.descent).ceil().max(1.0) as i32;
        let cfg = crate::config::get();
        let fallback = cfg
            .font_fallback
            .iter()
            .map(|p| crate::config::expand(p))
            .chain(CANDIDATES.iter().map(|s| s.to_string()))
            .filter(|p| *p != path && std::path::Path::new(p).exists())
            .filter_map(|p| fontdue::Font::from_bytes(std::fs::read(p).ok()?, fontdue::FontSettings::default()).ok())
            .map(|f| {
                let adv = f.metrics('M', px).advance_width.max(1.0);
                let fpx = px * (cell_w as f32 / adv).min(1.0);
                (f, fpx)
            })
            .collect();
        let crisp = path.to_lowercase().contains("vt323") || std::env::var("NANDE_FONT_CRISP").is_ok();
        let ligatures = match std::env::var("NANTERM_LIGATURES") {
            Ok(v) => v != "0" && v != "false",
            Err(_) => cfg.ligatures.unwrap_or(true),
        };
        // only fonts with substitution lookups can make ligatures
        let shaping = ligatures.then(|| std::fs::read(&path).ok()).flatten().filter(|b| {
            rustybuzz::ttf_parser::Face::parse(b, 0).is_ok_and(|f| f.tables().gsub.is_some())
        });
        Ok(Font {
            main,
            fallback,
            crisp,
            px,
            cell_w,
            cell_h,
            baseline: lm.ascent.round() as i32,
            cache: HashMap::new(),
            extra: Vec::new(),
            shaping,
            shaped: HashMap::new(),
            by_id: HashMap::new(),
            emoji: None,
        })
    }

    pub fn ligatures(&self) -> bool {
        self.shaping.is_some()
    }

    /// Ligature codes for a run of cells with the same colours: one per
    /// character, [`LIG_NONE`], [`LIG_COVERED`], or 2 + the glyph id to draw.
    /// None when nothing in the run changes shape.
    pub fn shape(&mut self, run: &[char]) -> Option<Vec<u32>> {
        if run.len() < 2 || !run.windows(2).any(|w| lig_char(w[0]) && lig_char(w[1])) {
            return None;
        }
        let key: String = run.iter().collect();
        if let Some(v) = self.shaped.get(&key) {
            return (!v.is_empty()).then(|| v.clone());
        }
        let codes = self.shape_uncached(&key, run.len()).unwrap_or_default();
        if self.shaped.len() > 4096 {
            self.shaped.clear();
        }
        self.shaped.insert(key, codes.clone());
        (!codes.is_empty()).then_some(codes)
    }

    fn shape_uncached(&self, text: &str, n: usize) -> Option<Vec<u32>> {
        let face = rustybuzz::Face::from_slice(self.shaping.as_deref()?, 0)?;
        let mut buf = rustybuzz::UnicodeBuffer::new();
        buf.push_str(text);
        let out = rustybuzz::shape(&face, &[], buf);
        // byte offset of each character, to map clusters back to cells
        let starts: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        let mut codes = vec![LIG_NONE; n];
        let infos = out.glyph_infos();
        let mut changed = false;
        for (k, info) in infos.iter().enumerate() {
            let Ok(cell) = starts.binary_search(&(info.cluster as usize)) else { continue };
            let end = infos.get(k + 1).and_then(|i| starts.binary_search(&(i.cluster as usize)).ok()).unwrap_or(n);
            let c = text[starts[cell]..].chars().next()?;
            let gid = info.glyph_id as u16;
            if end > cell + 1 {
                // one glyph for several characters
                codes[cell] = gid as u32 + 2;
                for code in codes.iter_mut().take(end).skip(cell + 1) {
                    *code = LIG_COVERED;
                }
                changed = true;
            } else if gid != self.main.lookup_glyph_index(c) && codes[cell] == LIG_NONE {
                codes[cell] = gid as u32 + 2;
                changed = true;
            }
        }
        changed.then_some(codes)
    }

    /// A glyph of the main font by id (a ligature's piece).
    pub fn glyph_id(&mut self, gid: u16) -> Option<&Glyph> {
        if !self.by_id.contains_key(&gid) {
            let (m, mut cov) = self.main.rasterize_indexed(gid, self.px);
            let g = (m.width > 0 && m.height > 0).then(|| {
                if self.crisp {
                    cov.iter_mut().for_each(|v| *v = if *v >= 100 { 255 } else { 0 });
                }
                Glyph { left: m.xmin, top: self.baseline - m.height as i32 - m.ymin, w: m.width, h: m.height, cov, color: None }
            });
            self.by_id.insert(gid, g);
        }
        self.by_id.get(&gid).and_then(|g| g.as_ref())
    }

    /// A colour emoji, fitted into two cells.
    fn color_glyph(&mut self, c: char) -> Option<Glyph> {
        if !is_emoji(c) {
            return None;
        }
        let bytes = self.emoji.get_or_insert_with(|| emoji_font().and_then(|p| std::fs::read(p).ok())).as_deref()?;
        let face = rustybuzz::ttf_parser::Face::parse(bytes, 0).ok()?;
        let gid = face.glyph_index(c)?;
        let img = face.glyph_raster_image(gid, self.cell_h.max(1) as u16)?;
        if img.format != rustybuzz::ttf_parser::RasterImageFormat::PNG {
            return None;
        }
        let (sw, sh, src) = decode_png(img.data)?;
        // fit into two cells across and one down, keeping the aspect
        let (bw, bh) = (2 * self.cell_w as usize, self.cell_h as usize);
        let scale = (bw as f32 / sw as f32).min(bh as f32 / sh as f32);
        let (w, h) = (((sw as f32 * scale).round() as usize).max(1), ((sh as f32 * scale).round() as usize).max(1));
        Some(Glyph { left: ((bw - w.min(bw)) / 2) as i32, top: ((bh - h.min(bh)) / 2) as i32, w, h, cov: Vec::new(), color: Some(downscale(&src, sw, sh, w, h)) })
    }

    pub fn glyph(&mut self, c: char) -> Option<&Glyph> {
        if !self.cache.contains_key(&c) {
            let g = self.raster(c);
            self.cache.insert(c, g);
        }
        self.cache.get(&c).and_then(|g| g.as_ref())
    }

    fn raster(&mut self, c: char) -> Option<Glyph> {
        if let Some(cov) = crate::boxes::render(c, self.cell_w, self.cell_h) {
            return Some(Glyph { left: 0, top: 0, w: self.cell_w as usize, h: self.cell_h as usize, cov, color: None });
        }
        if let Some(g) = self.color_glyph(c) {
            return Some(g);
        }
        let has = |f: &fontdue::Font| f.lookup_glyph_index(c) != 0;
        if !has(&self.main) && !self.fallback.iter().any(|(f, _)| has(f)) && !self.extra.iter().any(|(_, f)| has(f)) {
            if let Some(path) = fc_match(c).filter(|p| !self.extra.iter().any(|(q, _)| q == p)) {
                if let Some(f) = std::fs::read(&path).ok().and_then(|b| fontdue::Font::from_bytes(b, fontdue::FontSettings::default()).ok()) {
                    self.extra.push((path, f));
                }
            }
        }
        let (font, px) = if has(&self.main) {
            (&self.main, self.px)
        } else if let Some((f, p)) = self.fallback.iter().find(|(f, _)| has(f)) {
            (f, *p)
        } else {
            // fontconfig's pick (CJK, symbols): sized to the line height
            self.extra.iter().find(|(_, f)| has(f)).map(|(_, f)| (f, self.px * 0.9))?
        };
        let (m, mut cov) = font.rasterize(c, px);
        if m.width == 0 || m.height == 0 {
            return None;
        }
        if self.crisp {
            for v in cov.iter_mut() {
                *v = if *v >= 100 { 255 } else { 0 };
            }
        }
        Some(Glyph {
            left: m.xmin,
            top: self.baseline - m.height as i32 - m.ymin,
            w: m.width,
            h: m.height,
            cov,
            color: None,
        })
    }
}

/// Pictographs that have a colour form (the main emoji blocks).
pub fn is_emoji(c: char) -> bool {
    matches!(c as u32, 0x1f300..=0x1f5ff | 0x1f600..=0x1f64f | 0x1f680..=0x1f6ff | 0x1f900..=0x1f9ff | 0x1fa70..=0x1faff | 0x1f1e6..=0x1f1ff)
}

/// The colour emoji font: fontconfig's "emoji" family, else Noto's usual paths.
fn emoji_font() -> Option<String> {
    std::process::Command::new("fc-match")
        .args(["-f", "%{file}", "emoji:color=true"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .filter(|p| p.to_lowercase().contains("emoji"))
        .into_iter()
        .chain(["/usr/share/fonts/noto/NotoColorEmoji.ttf", "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf", "/usr/share/fonts/google-noto-emoji/NotoColorEmoji.ttf"].map(String::from))
        .find(|p| std::path::Path::new(p).exists())
}

/// PNG bytes to 0xAARRGGBB pixels.
fn decode_png(data: &[u8]) -> Option<(usize, usize, Vec<u32>)> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(data));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h, n) = (info.width as usize, info.height as usize, info.color_type.samples());
    if w == 0 || h == 0 || w > 1024 || h > 1024 {
        return None;
    }
    let px = buf[..info.buffer_size()]
        .chunks_exact(n)
        .map(|p| {
            let (r, g, b, a) = match n {
                1 => (p[0], p[0], p[0], 255),
                2 => (p[0], p[0], p[0], p[1]),
                3 => (p[0], p[1], p[2], 255),
                _ => (p[0], p[1], p[2], p[3]),
            };
            (a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32
        })
        .collect();
    Some((w, h, px))
}

/// Box-filter `src` (sw×sh) down to w×h, averaging with alpha weights.
pub fn downscale(src: &[u32], sw: usize, sh: usize, w: usize, h: usize) -> Vec<u32> {
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let (y0, y1) = (y * sh / h, ((y + 1) * sh / h).max(y * sh / h + 1).min(sh));
        for x in 0..w {
            let (x0, x1) = (x * sw / w, ((x + 1) * sw / w).max(x * sw / w + 1).min(sw));
            let (mut a, mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64, 0u64);
            for sy in y0..y1 {
                for &p in &src[sy * sw + x0..sy * sw + x1] {
                    let pa = (p >> 24) as u64;
                    a += pa;
                    r += ((p >> 16) & 0xff) as u64 * pa;
                    g += ((p >> 8) & 0xff) as u64 * pa;
                    b += (p & 0xff) as u64 * pa;
                    n += 1;
                }
            }
            out.push(if a == 0 { 0 } else { ((a / n) as u32) << 24 | ((r / a) as u32) << 16 | ((g / a) as u32) << 8 | (b / a) as u32 });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscale_keeps_colour_and_alpha() {
        let src = vec![0xffff0000; 16];
        assert_eq!(downscale(&src, 4, 4, 2, 2), vec![0xffff0000; 4]);
        // half clear: alpha halves, colour stays
        let src = [0xff00ff00, 0, 0xff00ff00, 0];
        assert_eq!(downscale(&src, 2, 2, 1, 1), vec![0x7f00ff00]);
    }

    #[test]
    fn emoji_ranges() {
        assert!(is_emoji('😀') && is_emoji('🚀') && !is_emoji('a') && !is_emoji('中'));
        assert!(lig_char('-') && lig_char('>') && !lig_char(' '));
    }

    /// With a ligature font installed, "->" changes shape and "ab" does not.
    #[test]
    fn shapes_ligatures_when_the_font_has_them() {
        let path = "/usr/share/fonts/TTF/JetBrainsMonoNerdFontMono-Regular.ttf";
        let Ok(bytes) = std::fs::read(path) else { return };
        let main = fontdue::Font::from_bytes(bytes.clone(), fontdue::FontSettings::default()).unwrap();
        let mut f = Font {
            main,
            fallback: Vec::new(),
            crisp: false,
            px: 16.0,
            cell_w: 10,
            cell_h: 20,
            baseline: 15,
            cache: HashMap::new(),
            extra: Vec::new(),
            shaping: Some(bytes),
            shaped: HashMap::new(),
            by_id: HashMap::new(),
            emoji: None,
        };
        let codes = f.shape(&['a', '-', '>', 'b']).expect("-> is a ligature in JetBrains Mono");
        assert_eq!(codes.len(), 4);
        assert_eq!((codes[0], codes[3]), (LIG_NONE, LIG_NONE));
        assert!(codes[1] != LIG_NONE || codes[2] != LIG_NONE);
        assert!(f.shape(&['a', 'b']).is_none());
        // one piece is a blank spacer, another draws the arrow
        assert!(codes.iter().filter(|c| **c >= 2).any(|c| f.glyph_id((c - 2) as u16).is_some()));
    }
}
