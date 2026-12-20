//! Marks drawn on a picture (a screenshot, mostly): arrows, boxes, text and
//! blurred areas. Pixels are BGRA, as the picture viewer keeps them.

/// What a drag (or a click, for text) makes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    Arrow,
    Box,
    Text,
    Blur,
}

impl Tool {
    pub const ALL: [Tool; 4] = [Tool::Arrow, Tool::Box, Tool::Text, Tool::Blur];

    pub fn name(self) -> &'static str {
        match self {
            Tool::Arrow => "arrow",
            Tool::Box => "box",
            Tool::Text => "text",
            Tool::Blur => "blur",
        }
    }
}

/// Mark colors, as (r, g, b).
pub const COLORS: [(u8, u8, u8); 5] = [(0xe5, 0x39, 0x35), (0xfd, 0xd8, 0x35), (0x43, 0xa0, 0x47), (0x1e, 0x88, 0xe5), (0xff, 0xff, 0xff)];

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Arrow { from: (i32, i32), to: (i32, i32), color: (u8, u8, u8) },
    Box { a: (i32, i32), b: (i32, i32), color: (u8, u8, u8) },
    Text { at: (i32, i32), text: String, color: (u8, u8, u8) },
    Blur { a: (i32, i32), b: (i32, i32) },
}

/// A picture to draw on: BGRA rows, `w` wide.
pub struct Canvas<'a> {
    pub w: i32,
    pub h: i32,
    pub px: &'a mut [u8],
}

impl Canvas<'_> {
    fn put(&mut self, x: i32, y: i32, (r, g, b): (u8, u8, u8), a: f32) {
        if x < 0 || y < 0 || x >= self.w || y >= self.h || a <= 0.0 {
            return;
        }
        let o = ((y * self.w + x) * 4) as usize;
        let a = a.min(1.0);
        let mix = |old: u8, new: u8| (old as f32 * (1.0 - a) + new as f32 * a).round() as u8;
        self.px[o] = mix(self.px[o], b);
        self.px[o + 1] = mix(self.px[o + 1], g);
        self.px[o + 2] = mix(self.px[o + 2], r);
        self.px[o + 3] = 255;
    }

    /// A round-ended line `width` thick.
    fn line(&mut self, (x0, y0): (f32, f32), (x1, y1): (f32, f32), width: f32, color: (u8, u8, u8)) {
        let r = width / 2.0;
        let (minx, maxx) = ((x0.min(x1) - r - 1.0) as i32, (x0.max(x1) + r + 1.0) as i32);
        let (miny, maxy) = ((y0.min(y1) - r - 1.0) as i32, (y0.max(y1) + r + 1.0) as i32);
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        for y in miny.max(0)..=maxy.min(self.h - 1) {
            for x in minx.max(0)..=maxx.min(self.w - 1) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let t = (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0);
                let (cx, cy) = (x0 + t * dx, y0 + t * dy);
                let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                // a pixel of soft edge
                self.put(x, y, color, r + 0.5 - d);
            }
        }
    }

    fn arrow(&mut self, from: (i32, i32), to: (i32, i32), width: f32, color: (u8, u8, u8)) {
        let (a, b) = ((from.0 as f32, from.1 as f32), (to.0 as f32, to.1 as f32));
        self.line(a, b, width, color);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1.0 {
            return;
        }
        let (ux, uy) = (dx / len, dy / len);
        let head = (width * 4.0).min(len * 0.6);
        for side in [-1.0f32, 1.0] {
            // 30 degrees off the shaft, back from the tip
            let (c, s) = (0.866f32, 0.5 * side);
            let (hx, hy) = (-(ux * c - uy * s), -(ux * s + uy * c));
            self.line(b, (b.0 + hx * head, b.1 + hy * head), width, color);
        }
    }

    fn rect(&mut self, a: (i32, i32), b: (i32, i32), width: f32, color: (u8, u8, u8)) {
        let (x0, y0, x1, y1) = (a.0.min(b.0) as f32, a.1.min(b.1) as f32, a.0.max(b.0) as f32, a.1.max(b.1) as f32);
        self.line((x0, y0), (x1, y0), width, color);
        self.line((x1, y0), (x1, y1), width, color);
        self.line((x1, y1), (x0, y1), width, color);
        self.line((x0, y1), (x0, y0), width, color);
    }

    /// Blocks of one color each: nothing under it can be read back.
    fn pixelate(&mut self, a: (i32, i32), b: (i32, i32), block: i32) {
        let (x0, y0) = (a.0.min(b.0).max(0), a.1.min(b.1).max(0));
        let (x1, y1) = (a.0.max(b.0).min(self.w), a.1.max(b.1).min(self.h));
        let mut by = y0;
        while by < y1 {
            let mut bx = x0;
            while bx < x1 {
                let (ex, ey) = ((bx + block).min(x1), (by + block).min(y1));
                let mut sum = [0u32; 4];
                let mut n = 0u32;
                for y in by..ey {
                    for x in bx..ex {
                        let o = ((y * self.w + x) * 4) as usize;
                        for c in 0..4 {
                            sum[c] += self.px[o + c] as u32;
                        }
                        n += 1;
                    }
                }
                for y in by..ey {
                    for x in bx..ex {
                        let o = ((y * self.w + x) * 4) as usize;
                        for c in 0..4 {
                            self.px[o + c] = (sum[c] / n.max(1)) as u8;
                        }
                    }
                }
                bx += block;
            }
            by += block;
        }
    }

    /// Text with a dark outline, so it reads on any picture.
    fn text(&mut self, font: &fontdue::Font, size: f32, at: (i32, i32), text: &str, color: (u8, u8, u8)) {
        let mut pen = at.0 as f32;
        let base = at.1 as f32 + size;
        for ch in text.chars() {
            let (m, cov) = font.rasterize(ch, size);
            let gx = pen as i32 + m.xmin;
            let gy = base as i32 - m.height as i32 - m.ymin;
            for pass in 0..2 {
                for yy in 0..m.height as i32 {
                    for xx in 0..m.width as i32 {
                        let a = cov[(yy * m.width as i32 + xx) as usize] as f32 / 255.0;
                        if pass == 0 {
                            for (ox, oy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (1, 1)] {
                                self.put(gx + xx + ox, gy + yy + oy, (0, 0, 0), a * 0.8);
                            }
                        } else {
                            self.put(gx + xx, gy + yy, color, a);
                        }
                    }
                }
            }
            pen += m.advance_width;
        }
    }
}

/// Line width and text size for a picture: bigger pictures, bolder marks.
pub fn stroke(w: i32, h: i32) -> (f32, f32) {
    let s = (w.max(h) as f32 / 400.0).clamp(1.0, 4.0);
    (3.0 * s, 16.0 * s)
}

/// Draw the shapes, in order.
pub fn draw(c: &mut Canvas, shapes: &[Shape], font: Option<&fontdue::Font>) {
    let (width, size) = stroke(c.w, c.h);
    for s in shapes {
        match s {
            Shape::Arrow { from, to, color } => c.arrow(*from, *to, width, *color),
            Shape::Box { a, b, color } => c.rect(*a, *b, width, *color),
            Shape::Blur { a, b } => c.pixelate(*a, *b, (width * 4.0) as i32),
            Shape::Text { at, text, color } => {
                if let Some(f) = font {
                    c.text(f, size, *at, text, *color);
                }
            }
        }
    }
}

/// A font for text marks: the first sans or mono font found.
pub fn font() -> Option<fontdue::Font> {
    const CANDIDATES: &[&str] = &[
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/liberation/LiberationSans-Bold.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ];
    CANDIDATES
        .iter()
        .find_map(|p| fontdue::Font::from_bytes(std::fs::read(p).ok()?, fontdue::FontSettings::default()).ok())
}

/// Where an edited copy goes: "name-edited.png" beside it (then -2, -3..).
pub fn edited_path(p: &std::path::Path) -> std::path::PathBuf {
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = stem.strip_suffix("-edited").unwrap_or(&stem).to_string();
    let dir = p.parent().unwrap_or(std::path::Path::new("."));
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{stem}-edited.png") } else { format!("{stem}-edited-{n}.png") };
        let out = dir.join(name);
        if !out.exists() || out == p {
            return out;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(w: i32, h: i32) -> Vec<u8> {
        vec![0u8; (w * h * 4) as usize]
    }

    fn at(px: &[u8], w: i32, x: i32, y: i32) -> [u8; 4] {
        let o = ((y * w + x) * 4) as usize;
        [px[o], px[o + 1], px[o + 2], px[o + 3]]
    }

    #[test]
    fn boxes_and_arrows_land_on_their_pixels() {
        let (w, h) = (100, 80);
        let mut px = canvas(w, h);
        let red = COLORS[0];
        let mut c = Canvas { w, h, px: &mut px };
        draw(&mut c, &[Shape::Box { a: (10, 10), b: (60, 50), color: red }, Shape::Arrow { from: (70, 70), to: (90, 10), color: red }], None);
        // on the box's edge: red (BGRA)
        assert_eq!(at(&px, w, 30, 10), [red.2, red.1, red.0, 255]);
        // inside the box: untouched
        assert_eq!(at(&px, w, 30, 30), [0, 0, 0, 0]);
        // the arrow's tip
        assert_eq!(at(&px, w, 90, 10)[2], red.0);
    }

    #[test]
    fn blur_hides_detail() {
        let (w, h) = (16, 16);
        let mut px = canvas(w, h);
        // a checkerboard
        for y in 0..h {
            for x in 0..w {
                if (x + y) % 2 == 0 {
                    let o = ((y * w + x) * 4) as usize;
                    px[o..o + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
        let mut c = Canvas { w, h, px: &mut px };
        c.pixelate((0, 0), (16, 16), 4);
        let first = at(&px, w, 0, 0);
        assert!((0..4).all(|y| (0..4).all(|x| at(&px, w, x, y) == first)));
        assert!(first[0] > 100 && first[0] < 155);
    }

    #[test]
    fn edited_copies_get_new_names() {
        let dir = std::env::temp_dir().join(format!("nande-annot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shot = dir.join("Screenshot_1.png");
        assert_eq!(edited_path(&shot), dir.join("Screenshot_1-edited.png"));
        std::fs::write(dir.join("Screenshot_1-edited.png"), b"x").unwrap();
        assert_eq!(edited_path(&shot), dir.join("Screenshot_1-edited-2.png"));
        // editing the edited copy again writes over it
        assert_eq!(edited_path(&dir.join("Screenshot_1-edited.png")), dir.join("Screenshot_1-edited.png"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
