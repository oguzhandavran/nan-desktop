//! Image wallpaper rendered as dithered ASCII: brightness picks the glyph
//! (Floyd-Steinberg over a density ramp); colour is the nearest palette colour.

use crate::grid::{Grid, Rgb};

const RAMP: &[char] = &[' ', '.', ':', '-', '=', '+', '*', '#', '%', '@'];

pub struct Wallpaper {
    img: image::RgbImage,
}

/// One screen's worth of cells.
pub struct Cells {
    pub cols: i32,
    pub rows: i32,
    cells: Vec<(char, Rgb, Rgb)>,
}

impl Wallpaper {
    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let img = image::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self { img: img.to_rgb8() })
    }

    /// The image cover-fitted to the screen, one glyph per cell.
    pub fn render(&self, cols: i32, rows: i32, cell_w: i32, cell_h: i32) -> Cells {
        render_rgb(&self.img, cols, rows, cell_w, cell_h)
    }
}

/// Any picture cover-fitted to cols x rows cells, dithered to glyphs.
pub fn render_rgb(img: &image::RgbImage, cols: i32, rows: i32, cell_w: i32, cell_h: i32) -> Cells {
    {
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let (sw, sh) = ((cols * cell_w) as f32, (rows * cell_h) as f32);
        let scale = (sw / iw).max(sh / ih);
        // image pixels per screen pixel, and the centred crop offset
        let k = 1.0 / scale;
        let (ox, oy) = ((iw - sw * k) / 2.0, (ih - sh * k) / 2.0);
        let n = (cols.max(0) * rows.max(0)) as usize;
        let mut lum = vec![0f32; n];
        let mut col = vec![[0f32; 3]; n];
        const SX: i32 = 4;
        const SY: i32 = 6;
        for cy in 0..rows {
            for cx in 0..cols {
                let mut acc = [0f32; 3];
                for j in 0..SY {
                    for i in 0..SX {
                        let px = ox + ((cx * cell_w) as f32 + (i as f32 + 0.5) * cell_w as f32 / SX as f32) * k;
                        let py = oy + ((cy * cell_h) as f32 + (j as f32 + 0.5) * cell_h as f32 / SY as f32) * k;
                        let p = img.get_pixel(
                            (px as u32).min(img.width() - 1),
                            (py as u32).min(img.height() - 1),
                        );
                        for c in 0..3 {
                            acc[c] += p[c] as f32;
                        }
                    }
                }
                let i = (cy * cols + cx) as usize;
                let a = acc.map(|v| v / (SX * SY) as f32 / 255.0);
                col[i] = a;
                // a little lift: dark art would otherwise vanish into blanks
                lum[i] = (0.2126 * a[0] + 0.7152 * a[1] + 0.0722 * a[2]).powf(0.75);
            }
        }

        // stretch contrast between the 2nd and 99th percentile
        let mut sorted = lum.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        if !sorted.is_empty() {
            let lo = sorted[sorted.len() * 2 / 100];
            let hi = sorted[(sorted.len() * 99 / 100).min(sorted.len() - 1)].max(lo + 0.05);
            for l in &mut lum {
                *l = ((*l - lo) / (hi - lo)).clamp(0.0, 1.0);
            }
        }

        // Floyd-Steinberg on brightness, quantised to the ramp
        let levels = (RAMP.len() - 1) as f32;
        let mut cells = vec![(' ', [0u8; 3], [0u8; 3]); n];
        for cy in 0..rows {
            for cx in 0..cols {
                let i = (cy * cols + cx) as usize;
                let v = lum[i].clamp(0.0, 1.0);
                let q = (v * levels).round();
                let err = v - q / levels;
                let mut spread = |dx: i32, dy: i32, w: f32| {
                    let (x, y) = (cx + dx, cy + dy);
                    if x >= 0 && x < cols && y < rows {
                        lum[(y * cols + x) as usize] += err * w;
                    }
                };
                spread(1, 0, 7.0 / 16.0);
                spread(-1, 1, 3.0 / 16.0);
                spread(0, 1, 5.0 / 16.0);
                spread(1, 1, 1.0 / 16.0);
                let ch = RAMP[q as usize];
                // colour comes from the palette only: nearest accent by hue, greys by brightness
                let rgb = to_palette(col[i], v);
                cells[i] = (ch, rgb, [0; 3]);
            }
        }
        Cells { cols, rows, cells }
    }
}

impl Cells {
    pub fn draw(&self, g: &mut Grid, top: i32, bottom: i32) {
        for y in top.max(0)..bottom.min(self.rows) {
            for x in 0..self.cols.min(g.cols) {
                let (ch, fg, _) = self.cells[(y * self.cols + x) as usize];
                if ch != ' ' {
                    g.put(x, y, ch, fg);
                }
            }
        }
    }
}

/// NANDE_BG: "brain", "dots" or an image path; default ~/.config/nande/wallpaper.{jpg,png}.
pub fn find() -> Option<std::path::PathBuf> {
    if let Ok(v) = std::env::var("NANDE_BG") {
        return (v != "brain" && v != "dots").then(|| v.into());
    }
    let dir = std::path::PathBuf::from(std::env::var("HOME").ok()?).join(".config/nande");
    ["wallpaper.jpg", "wallpaper.jpeg", "wallpaper.png"]
        .iter()
        .map(|f| dir.join(f))
        .find(|p| p.is_file())
}

fn hue(c: [f32; 3]) -> Option<f32> {
    let max = c[0].max(c[1]).max(c[2]);
    let min = c[0].min(c[1]).min(c[2]);
    let d = max - min;
    if max <= 0.0 || d / max < 0.18 {
        return None; // greyish
    }
    let h = if max == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if max == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    Some(h / 6.0)
}

fn to_palette(c: [f32; 3], level: f32) -> Rgb {
    use crate::desktop::{FAINT, SPECTRUM, SUBTLE, TEXT};
    match hue(c) {
        None if level > 0.66 => TEXT,
        None if level > 0.33 => SUBTLE,
        None => FAINT,
        Some(h) => *SPECTRUM
            .iter()
            .min_by(|a, b| {
                let ha = hue(a.map(|v| v as f32 / 255.0)).unwrap_or(0.0);
                let hb = hue(b.map(|v| v as f32 / 255.0)).unwrap_or(0.0);
                let da = (ha - h).abs().min(1.0 - (ha - h).abs());
                let db = (hb - h).abs().min(1.0 - (hb - h).abs());
                da.total_cmp(&db)
            })
            .unwrap_or(&SUBTLE),
    }
}
