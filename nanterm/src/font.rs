//! The same font NaNDE draws its grid with, rasterized with fontdue.

use std::collections::HashMap;

const CANDIDATES: &[&str] = &[
    "/usr/share/fonts/TTF/JetBrainsMonoNLNerdFontMono-Regular.ttf",
    "/usr/share/fonts/TTF/JetBrainsMonoNerdFontMono-Regular.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/usr/share/fonts/liberation/LiberationMono-Regular.ttf",
];

/// NaNDE's pixel fonts, in its order, with the size each is crisp at.
const PIXEL_FONTS: &[(&str, f32)] = &[("DepartureMono-Regular.otf", 22.0), ("VT323-Regular.ttf", 24.0)];

fn user_pixel_font() -> Option<String> {
    let h = std::env::var("HOME").ok()?;
    PIXEL_FONTS.iter().map(|(f, _)| format!("{h}/.local/share/fonts/{f}")).find(|p| std::path::Path::new(p).exists())
}

fn pixel_size(path: &str) -> Option<f32> {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    PIXEL_FONTS.iter().find(|(f, _)| name == f.to_lowercase() || (f.starts_with("VT323") && name.contains("vt323"))).map(|p| p.1)
}

/// The size NaNDE would pick: NANDE_FONT_SIZE, else 24 px for VT323, 16 for vector fonts.
pub fn default_px() -> f32 {
    if let Some(px) = ["NANTERM_FONT_SIZE", "NANDE_FONT_SIZE"]
        .iter()
        .find_map(|k| std::env::var(k).ok()?.parse::<f32>().ok())
    {
        return px.clamp(6.0, 96.0);
    }
    pixel_size(&font_path().unwrap_or_default()).unwrap_or(16.0)
}

pub fn font_path() -> Option<String> {
    ["NANTERM_FONT", "NANDE_FONT"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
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
        let fallback = CANDIDATES
            .iter()
            .filter(|p| **p != path && std::path::Path::new(p).exists())
            .filter_map(|p| fontdue::Font::from_bytes(std::fs::read(p).ok()?, fontdue::FontSettings::default()).ok())
            .map(|f| {
                let adv = f.metrics('M', px).advance_width.max(1.0);
                let fpx = px * (cell_w as f32 / adv).min(1.0);
                (f, fpx)
            })
            .collect();
        let crisp = pixel_size(&path).is_some() || std::env::var("NANDE_FONT_CRISP").is_ok();
        Ok(Font { main, fallback, crisp, px, cell_w, cell_h, baseline: lm.ascent.round() as i32, cache: HashMap::new(), extra: Vec::new() })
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
            return Some(Glyph { left: 0, top: 0, w: self.cell_w as usize, h: self.cell_h as usize, cov });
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
        })
    }
}
