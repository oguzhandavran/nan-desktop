//! The built-in picture viewer: full screen, the folder's pictures in
//! order. Drawn as a texture over everything (sharp at any size), with a
//! caption line in the ASCII overlay.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::input::keyboard::Keysym;
use smithay::utils::Transform;

use crate::state::Nan;

/// Bigger pictures are shrunk on load: GPUs cap texture sizes.
const MAX_SIDE: u32 = 8192;

/// How long a picture stays in the slide show.
const SLIDE: std::time::Duration = std::time::Duration::from_secs(5);

pub fn is_image(p: &Path) -> bool {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp")
}

/// One frame: width, height, BGRA pixels, how long it shows (ms).
#[derive(Clone)]
struct Frame {
    w: u32,
    h: u32,
    px: Vec<u8>,
    ms: u32,
}

/// A decoded picture (an animated GIF has many frames) and the file's own size.
struct Decoded {
    index: usize,
    result: Result<(Vec<Frame>, (u32, u32)), String>,
}

pub struct Loaded {
    pub buffer: MemoryRenderBuffer,
    /// the texture's size (smaller than `orig` when shrunk on load)
    pub size: (i32, i32),
    /// the picture's size in the file (turned with the picture)
    pub orig: (u32, u32),
    /// the frames as decoded, before turning, and the file's size unturned
    raw: Vec<Frame>,
    base_orig: (u32, u32),
    /// the frames as shown, and which one is up
    frames: Vec<(MemoryRenderBuffer, u32)>,
    frame: usize,
    next_frame: std::time::Instant,
}

/// Quarter turns clockwise, then a mirror.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Turn {
    pub quarter: u8,
    pub mirror: bool,
}

fn rotate_cw(f: &Frame) -> Frame {
    let (w, h) = (f.w as usize, f.h as usize);
    let mut out = vec![0u8; f.px.len()];
    for y in 0..h {
        for x in 0..w {
            // (x, y) goes to (h-1-y, x) in a picture h wide
            let (nx, ny) = (h - 1 - y, x);
            let (src, dst) = ((y * w + x) * 4, (ny * h + nx) * 4);
            out[dst..dst + 4].copy_from_slice(&f.px[src..src + 4]);
        }
    }
    Frame { w: f.h, h: f.w, px: out, ms: f.ms }
}

fn mirror(f: &Frame) -> Frame {
    let w = f.w as usize;
    let mut out = f.px.clone();
    for row in out.chunks_exact_mut(w * 4) {
        for x in 0..w / 2 {
            for c in 0..4 {
                row.swap(x * 4 + c, (w - 1 - x) * 4 + c);
            }
        }
    }
    Frame { px: out, ..f.clone() }
}

fn turned(f: &Frame, t: Turn) -> Frame {
    let mut out = f.clone();
    for _ in 0..t.quarter % 4 {
        out = rotate_cw(&out);
    }
    if t.mirror {
        out = mirror(&out);
    }
    out
}

fn buffer(f: &Frame) -> MemoryRenderBuffer {
    MemoryRenderBuffer::from_slice(&f.px, Fourcc::Argb8888, (f.w as i32, f.h as i32), 1, Transform::Normal, None)
}

impl Loaded {
    fn build(raw: Vec<Frame>, orig: (u32, u32), turn: Turn) -> Self {
        let frames: Vec<(MemoryRenderBuffer, u32)> = raw.iter().map(|f| (buffer(&turned(f, turn)), f.ms)).collect();
        let first = turned(&raw[0], Turn { quarter: turn.quarter, mirror: false });
        let base_orig = orig;
        let orig = if turn.quarter % 2 == 1 { (orig.1, orig.0) } else { orig };
        Loaded {
            buffer: frames[0].0.clone(),
            size: (first.w as i32, first.h as i32),
            orig,
            raw,
            base_orig,
            frames,
            frame: 0,
            next_frame: std::time::Instant::now() + std::time::Duration::from_millis(frames_ms(0)),
        }
    }

    pub fn animated(&self) -> bool {
        self.frames.len() > 1
    }
}

/// A frame's delay, with the usual floor for "0" (browsers use ~100 ms).
fn frames_ms(ms: u32) -> u64 {
    if ms < 20 { 100 } else { ms as u64 }
}

/// Drawing marks on the picture (a): the picture as it was, and what is
/// drawn on it so far.
pub struct Marking {
    pub tool: crate::annotate::Tool,
    pub color: usize,
    pub shapes: Vec<crate::annotate::Shape>,
    /// a drag under way: where it began, in picture and screen pixels
    pub drag: Option<((i32, i32), (f64, f64))>,
    /// text being typed, and where it goes
    pub typing: Option<((i32, i32), String)>,
    base: Frame,
    font: Option<fontdue::Font>,
    pub saved: Option<PathBuf>,
}

pub struct ImageView {
    /// marks being drawn (a); `mark_next` starts it once the picture loads
    pub mark: Option<Marking>,
    pub mark_next: bool,
    pub files: Vec<PathBuf>,
    pub index: usize,
    /// None fits the screen; else pixels per picture pixel
    pub zoom: Option<f64>,
    /// how far the picture is moved from the middle, in screen pixels
    pub pan: (f64, f64),
    pub loaded: Option<Loaded>,
    pub error: Option<String>,
    pub turn: Turn,
    /// the slide show: the next picture comes at this time
    pub slideshow: Option<std::time::Instant>,
    slot: Arc<Mutex<Option<Decoded>>>,
    /// one black pixel, stretched behind the picture
    pub backdrop: MemoryRenderBuffer,
}

/// Frames past this many bytes are dropped (a long GIF can be huge).
const MAX_ANIM_BYTES: usize = 512 << 20;

fn decode(path: &Path) -> Result<(Vec<Frame>, (u32, u32)), String> {
    let is_gif = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    if is_gif {
        if let Some(r) = decode_gif(path) {
            return r;
        }
    }
    let (w, h, px, orig) = decode_still(path)?;
    Ok((vec![Frame { w, h, px, ms: 0 }], orig))
}

/// An animated GIF's frames; None for a still one (decoded the usual way).
fn decode_gif(path: &Path) -> Option<Result<(Vec<Frame>, (u32, u32)), String>> {
    use image::AnimationDecoder;
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let dec = image::codecs::gif::GifDecoder::new(file).ok()?;
    let mut out = Vec::new();
    let mut bytes = 0usize;
    for f in dec.into_frames() {
        let Ok(f) = f else { break };
        let (num, den) = f.delay().numer_denom_ms();
        let ms = num.checked_div(den).unwrap_or(0);
        let buf = f.into_buffer();
        let (w, h) = buf.dimensions();
        if w > MAX_SIDE || h > MAX_SIDE {
            return None;
        }
        let mut px = buf.into_raw();
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        bytes += px.len();
        out.push(Frame { w, h, px, ms });
        if bytes > MAX_ANIM_BYTES {
            break;
        }
    }
    if out.len() < 2 {
        return None;
    }
    let orig = (out[0].w, out[0].h);
    Some(Ok((out, orig)))
}

fn decode_still(path: &Path) -> Result<(u32, u32, Vec<u8>, (u32, u32)), String> {
    let img = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    let orig = (img.width(), img.height());
    let img = if orig.0 > MAX_SIDE || orig.1 > MAX_SIDE { img.thumbnail(MAX_SIDE, MAX_SIDE) } else { img };
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut px = rgba.into_raw();
    // RGBA to the BGRA that Argb8888 is in memory
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    Ok((w, h, px, orig))
}

impl ImageView {
    /// Open `path` with the other pictures of its folder around it.
    pub fn open(path: &Path) -> Self {
        let dir = path.parent().unwrap_or(Path::new("/"));
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| is_image(p) && p.is_file()).collect())
            .unwrap_or_default();
        files.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
        let index = files.iter().position(|p| p == path).unwrap_or_else(|| {
            files.insert(0, path.to_path_buf());
            0
        });
        let backdrop = MemoryRenderBuffer::from_slice(&[0x0c, 0x0c, 0x0c, 0xf0], Fourcc::Argb8888, (1, 1), 1, Transform::Normal, None);
        let mut v = ImageView { mark: None, mark_next: false, files, index, zoom: None, pan: (0.0, 0.0), loaded: None, error: None, turn: Turn::default(), slideshow: None, slot: Default::default(), backdrop };
        v.load();
        v
    }

    pub fn path(&self) -> &Path {
        &self.files[self.index]
    }

    fn load(&mut self) {
        self.mark = None;
        self.loaded = None;
        self.error = None;
        self.zoom = None;
        self.pan = (0.0, 0.0);
        self.turn = Turn::default();
        let (path, index, slot) = (self.files[self.index].clone(), self.index, self.slot.clone());
        std::thread::spawn(move || {
            let result = decode(&path);
            *slot.lock().unwrap() = Some(Decoded { index, result });
        });
    }

    /// Take a finished decode, show the next GIF frame, run the slide show.
    /// True when something changed.
    pub fn tick(&mut self) -> bool {
        let now = std::time::Instant::now();
        let mut changed = false;
        if let Some(l) = self.loaded.as_mut().filter(|l| l.animated() && now >= l.next_frame) {
            l.frame = (l.frame + 1) % l.frames.len();
            l.buffer = l.frames[l.frame].0.clone();
            l.next_frame = now + std::time::Duration::from_millis(frames_ms(l.frames[l.frame].1));
            changed = true;
        }
        if self.slideshow.is_some_and(|at| now >= at) && self.loaded.is_some() {
            self.slideshow = Some(now + SLIDE);
            self.step(1);
            changed = true;
        }
        let Some(d) = self.slot.lock().unwrap().take() else { return changed };
        // a picture we already moved away from
        if d.index != self.index {
            return changed;
        }
        match d.result {
            Ok((raw, orig)) => self.loaded = Some(Loaded::build(raw, orig, Turn::default())),
            Err(e) => self.error = Some(e),
        }
        if std::mem::take(&mut self.mark_next) {
            let _ = self.start_mark();
        }
        true
    }

    /// Begin drawing marks on the picture as shown.
    pub fn start_mark(&mut self) -> Result<(), String> {
        let l = self.loaded.as_ref().ok_or("not loaded")?;
        if l.animated() {
            return Err(crate::i18n::t("animated pictures are not saved").into());
        }
        let base = turned(&l.raw[0], self.turn);
        self.slideshow = None;
        self.mark = Some(Marking {
            tool: crate::annotate::Tool::Arrow,
            color: 0,
            shapes: Vec::new(),
            drag: None,
            typing: None,
            base,
            font: crate::annotate::font(),
            saved: None,
        });
        Ok(())
    }

    /// Stop drawing: the picture shows as it was.
    pub fn end_mark(&mut self) {
        if let (Some(m), Some(l)) = (self.mark.take(), self.loaded.as_mut()) {
            l.buffer = buffer(&m.base);
        }
    }

    /// The picture with its marks.
    fn marked(m: &Marking, typing: bool) -> Frame {
        let mut f = m.base.clone();
        let mut shapes = m.shapes.clone();
        if let Some((at, text)) = m.typing.as_ref().filter(|_| typing) {
            shapes.push(crate::annotate::Shape::Text { at: *at, text: format!("{text}|"), color: crate::annotate::COLORS[m.color] });
        }
        let mut c = crate::annotate::Canvas { w: f.w as i32, h: f.h as i32, px: &mut f.px };
        crate::annotate::draw(&mut c, &shapes, m.font.as_ref());
        f
    }

    fn redraw_mark(&mut self) {
        if let (Some(m), Some(l)) = (self.mark.as_ref(), self.loaded.as_mut()) {
            l.buffer = buffer(&Self::marked(m, true));
        }
    }

    /// A screen pixel to a picture pixel.
    pub fn to_picture(&self, screen: (i32, i32), at: (f64, f64)) -> Option<(i32, i32)> {
        let (x, y, w, h) = self.placement(screen)?;
        let l = self.loaded.as_ref()?;
        let px = ((at.0 - x) / w as f64 * l.size.0 as f64).floor() as i32;
        let py = ((at.1 - y) / h as f64 * l.size.1 as f64).floor() as i32;
        Some((px.clamp(0, l.size.0 - 1), py.clamp(0, l.size.1 - 1)))
    }

    /// A press or release while drawing marks.
    pub fn mark_button(&mut self, pressed: bool, screen: (i32, i32), at: (f64, f64)) {
        use crate::annotate::{Shape, Tool, COLORS};
        let Some(p) = self.to_picture(screen, at) else { return };
        let Some(m) = self.mark.as_mut() else { return };
        let color = COLORS[m.color];
        if pressed {
            if m.tool == Tool::Text {
                // a click elsewhere keeps what was typed so far
                if let Some((at, text)) = m.typing.take().filter(|(_, t)| !t.is_empty()) {
                    m.shapes.push(Shape::Text { at, text, color });
                }
                m.typing = Some((p, String::new()));
                self.redraw_mark();
            } else {
                m.drag = Some((p, at));
            }
            return;
        }
        let Some((a, _)) = m.drag.take() else { return };
        if (a.0 - p.0).abs() + (a.1 - p.1).abs() < 4 {
            return;
        }
        m.shapes.push(match m.tool {
            Tool::Arrow => Shape::Arrow { from: a, to: p, color },
            Tool::Box => Shape::Box { a, b: p, color },
            Tool::Blur => Shape::Blur { a, b: p },
            Tool::Text => return,
        });
        self.redraw_mark();
    }

    /// A key while drawing marks. Returns a message to show, if any.
    pub fn mark_key(&mut self, sym: Keysym, ch: Option<char>) -> Option<String> {
        use crate::annotate::{Shape, Tool, COLORS};
        let m = self.mark.as_mut()?;
        if let Some((at, text)) = m.typing.as_mut() {
            match sym {
                Keysym::Escape => m.typing = None,
                Keysym::Return | Keysym::KP_Enter => {
                    let (at, text) = (*at, std::mem::take(text));
                    m.typing = None;
                    if !text.is_empty() {
                        m.shapes.push(Shape::Text { at, text, color: COLORS[m.color] });
                    }
                }
                Keysym::BackSpace => {
                    text.pop();
                }
                _ => match ch {
                    Some(c) if !c.is_control() => text.push(c),
                    _ => return None,
                },
            }
            self.redraw_mark();
            return None;
        }
        match (sym, ch) {
            (Keysym::Escape, _) => {
                self.end_mark();
                return None;
            }
            (Keysym::Return | Keysym::KP_Enter, _) | (_, Some('S')) => {
                return Some(match self.save_marked() {
                    Ok(p) => crate::i18n::tf("saved as {} and copied", &[&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()]),
                    Err(e) => crate::i18n::tf("cannot save: {}", &[&e]),
                });
            }
            (Keysym::BackSpace, _) | (_, Some('u')) => {
                m.shapes.pop();
            }
            (_, Some('1')) | (_, Some('a')) => m.tool = Tool::Arrow,
            (_, Some('2')) | (_, Some('b')) => m.tool = Tool::Box,
            (_, Some('3')) | (_, Some('t')) => m.tool = Tool::Text,
            (_, Some('4')) | (_, Some('x')) => m.tool = Tool::Blur,
            (_, Some('c')) => m.color = (m.color + 1) % COLORS.len(),
            _ => return None,
        }
        self.redraw_mark();
        None
    }

    /// Write the marked picture beside the original and copy it.
    fn save_marked(&mut self) -> Result<PathBuf, String> {
        let m = self.mark.as_ref().ok_or("not marking")?;
        let f = Self::marked(m, false);
        let mut px = f.px;
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        let img = image::RgbaImage::from_raw(f.w, f.h, px).ok_or("bad size")?;
        let out = match &m.saved {
            Some(p) => p.clone(),
            None => crate::annotate::edited_path(self.path()),
        };
        img.save(&out).map_err(|e| e.to_string())?;
        if let Ok(file) = std::fs::File::open(&out) {
            if let Ok(mut c) = std::process::Command::new("wl-copy").args(["--type", "image/png"]).stdin(file).spawn() {
                std::thread::spawn(move || {
                    let _ = c.wait();
                });
            }
        }
        if let Some(m) = self.mark.as_mut() {
            m.saved = Some(out.clone());
        }
        Ok(out)
    }

    /// Something that needs the fast timer: a GIF playing.
    pub fn animating(&self) -> bool {
        self.loaded.as_ref().is_some_and(|l| l.animated())
    }

    fn set_turn(&mut self, t: Turn) {
        self.turn = t;
        if let Some(l) = self.loaded.take() {
            self.loaded = Some(Loaded::build(l.raw, l.base_orig, t));
        }
        self.zoom = None;
        self.pan = (0.0, 0.0);
    }

    /// Write the picture turned as shown, over the file.
    pub fn save_turned(&self) -> Result<(), String> {
        let l = self.loaded.as_ref().ok_or("not loaded")?;
        if l.animated() {
            return Err(crate::i18n::t("animated pictures are not saved").into());
        }
        let f = turned(&l.raw[0], self.turn);
        if f.w.max(f.h) < l.orig.0.max(l.orig.1) {
            return Err(crate::i18n::t("too big to save here").into());
        }
        let mut px = f.px;
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        let img = image::RgbaImage::from_raw(f.w, f.h, px).ok_or("bad size")?;
        let path = self.path();
        let jpeg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"));
        let r = if jpeg { image::DynamicImage::ImageRgba8(img).to_rgb8().save(path) } else { img.save(path) };
        r.map_err(|e| e.to_string())
    }

    pub fn step(&mut self, by: isize) {
        let n = self.files.len() as isize;
        if n > 1 {
            self.index = (self.index as isize + by).rem_euclid(n) as usize;
            self.load();
        }
    }

    fn go(&mut self, i: usize) {
        if i != self.index && i < self.files.len() {
            self.index = i;
            self.load();
        }
    }

    /// The scale fitting the picture in a screen (never enlarged past 1:1).
    pub fn fit(&self, screen: (i32, i32)) -> f64 {
        let Some(l) = &self.loaded else { return 1.0 };
        // in the file's pixels, also for a picture shrunk on load
        (screen.0 as f64 / l.orig.0.max(1) as f64).min(screen.1 as f64 / l.orig.1.max(1) as f64).min(1.0)
    }

    /// Where the picture goes on a screen: (x, y, width, height).
    pub fn placement(&self, screen: (i32, i32)) -> Option<(f64, f64, i32, i32)> {
        let l = self.loaded.as_ref()?;
        let scale = self.zoom.unwrap_or_else(|| self.fit(screen));
        let (w, h) = ((l.orig.0 as f64 * scale).round().max(1.0), (l.orig.1 as f64 * scale).round().max(1.0));
        let x = (screen.0 as f64 - w) / 2.0 + self.pan.0;
        let y = (screen.1 as f64 - h) / 2.0 + self.pan.1;
        Some((x, y, w as i32, h as i32))
    }

    fn zoom_by(&mut self, f: f64, screen: (i32, i32)) {
        let z = self.zoom.unwrap_or_else(|| self.fit(screen));
        let nz = (z * f).clamp(0.02, 32.0);
        self.pan = (self.pan.0 * nz / z, self.pan.1 * nz / z);
        self.zoom = Some(nz);
    }

    /// A key. Returns false to close the viewer.
    pub fn key(&mut self, sym: Keysym, ch: Option<char>, screen: (i32, i32)) -> bool {
        let zoomed = self.zoom.is_some_and(|z| z > self.fit(screen) + 1e-6);
        let step = 80.0;
        match sym {
            Keysym::Escape | Keysym::q => return false,
            Keysym::Left | Keysym::h if zoomed => self.pan.0 += step,
            Keysym::Right | Keysym::l if zoomed => self.pan.0 -= step,
            Keysym::Up | Keysym::k if zoomed => self.pan.1 += step,
            Keysym::Down | Keysym::j if zoomed => self.pan.1 -= step,
            Keysym::Right | Keysym::space | Keysym::Page_Down | Keysym::n | Keysym::l | Keysym::j | Keysym::Down => self.step(1),
            Keysym::Left | Keysym::BackSpace | Keysym::Page_Up | Keysym::p | Keysym::h | Keysym::k | Keysym::Up => self.step(-1),
            Keysym::Home | Keysym::g => self.go(0),
            Keysym::End | Keysym::G => self.go(self.files.len() - 1),
            _ => match ch {
                Some('r') => self.set_turn(Turn { quarter: (self.turn.quarter + 1) % 4, ..self.turn }),
                Some('R') => self.set_turn(Turn { quarter: (self.turn.quarter + 3) % 4, ..self.turn }),
                // a mirror after a turn: left-right as seen
                Some('f') => self.set_turn(Turn { mirror: !self.turn.mirror, ..self.turn }),
                Some('v') => self.set_turn(Turn { quarter: (self.turn.quarter + 2) % 4, mirror: !self.turn.mirror }),
                Some('s') => {
                    self.slideshow = match self.slideshow {
                        Some(_) => None,
                        None => Some(std::time::Instant::now() + SLIDE),
                    }
                }
                Some('+') | Some('=') => self.zoom_by(1.25, screen),
                Some('-') => self.zoom_by(0.8, screen),
                Some('0') => {
                    self.zoom = None;
                    self.pan = (0.0, 0.0);
                }
                Some('1') => {
                    self.zoom = Some(1.0);
                    self.pan = (0.0, 0.0);
                }
                _ => {}
            },
        }
        true
    }
}

impl Nan {
    pub fn open_image(&mut self, path: &Path) {
        self.image_view = Some(ImageView::open(path));
    }

    fn active_screen_size(&self) -> (i32, i32) {
        self.screens.get(self.active).map(|s| s.size).unwrap_or((1920, 1080))
    }

    pub fn image_key(&mut self, sym: Keysym, ch: Option<char>) {
        let screen = self.active_screen_size();
        let Some(v) = self.image_view.as_mut() else { return };
        if v.mark.is_some() {
            if let Some(msg) = v.mark_key(sym, ch) {
                self.osd_text(&msg);
            }
            return;
        }
        // a: draw marks on it
        if ch == Some('a') {
            if let Err(e) = v.start_mark() {
                self.osd_text(&e);
            }
            return;
        }
        // d: to the trash, then the next picture
        if ch == Some('d') {
            let path = v.path().to_path_buf();
            match crate::files::trash(&path) {
                Ok(()) => {
                    v.files.remove(v.index);
                    if v.files.is_empty() {
                        self.image_view = None;
                    } else {
                        v.index = v.index.min(v.files.len() - 1);
                        v.load();
                    }
                    self.osd_text("moved to the trash");
                    if let Some(f) = self.files.as_mut() {
                        f.reload();
                    }
                }
                Err(e) => self.osd_text(&crate::i18n::tf("cannot trash: {}", &[&e.to_string()])),
            }
            return;
        }
        // S: save the turned picture over the file
        if ch == Some('S') {
            let msg = match v.save_turned() {
                Ok(()) => crate::i18n::t("saved").to_string(),
                Err(e) => crate::i18n::tf("cannot save: {}", &[&e]),
            };
            self.osd_text(&msg);
            return;
        }
        // w: make it the background
        if ch == Some('w') {
            let path = v.path().to_path_buf();
            let home = crate::files::home();
            let shown = match path.strip_prefix(&home) {
                Ok(rel) => format!("~/{}", rel.display()),
                Err(_) => path.display().to_string(),
            };
            let msg = match crate::settings::set_value("general.background", &shown) {
                Ok(()) => crate::i18n::t("set as background").to_string(),
                Err(e) => e,
            };
            self.osd_text(&msg);
            return;
        }
        if !v.key(sym, ch, screen) {
            self.image_view = None;
        }
    }

    pub fn image_tick(&mut self) {
        if let Some(v) = self.image_view.as_mut() {
            v.tick();
        }
    }

    /// The wheel steps through pictures; with ctrl it zooms.
    pub fn image_wheel(&mut self, amount: f64, ctrl: bool) -> bool {
        let screen = self.active_screen_size();
        let Some(v) = self.image_view.as_mut() else { return false };
        if amount == 0.0 {
            return true;
        }
        if ctrl {
            v.zoom_by(if amount < 0.0 { 1.15 } else { 1.0 / 1.15 }, screen);
        } else {
            v.step(if amount > 0.0 { 1 } else { -1 });
        }
        true
    }

    /// Drawing marks: presses and releases go to the marks.
    pub fn image_mark_button(&mut self, pressed: bool, button: u32) -> bool {
        let screen = self.active_screen_size();
        let Some(s) = self.screens.get(self.active) else { return false };
        let at = (self.pointer_loc.x - s.origin.x as f64, self.pointer_loc.y - s.origin.y as f64);
        let Some(v) = self.image_view.as_mut().filter(|v| v.mark.is_some()) else { return false };
        if button == 0x110 {
            v.mark_button(pressed, screen, at);
        }
        true
    }

    /// Open a picture straight into drawing marks (a screenshot's "edit").
    pub fn annotate_image(&mut self, path: &Path) {
        let mut v = ImageView::open(path);
        v.mark_next = true;
        self.image_view = Some(v);
    }

    /// A click: the left third goes back, the rest forward; right click closes.
    pub fn image_click(&mut self, button: u32) -> bool {
        let screen = self.active_screen_size();
        let Some(s) = self.screens.get(self.active) else { return false };
        let x = self.pointer_loc.x - s.origin.x as f64;
        let Some(v) = self.image_view.as_mut() else { return false };
        match button {
            0x111 => self.image_view = None,
            0x110 => v.step(if x < screen.0 as f64 / 3.0 { -1 } else { 1 }),
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(f: &Frame, x: usize, y: usize) -> u8 {
        f.px[(y * f.w as usize + x) * 4]
    }

    #[test]
    fn decodes_gif_frames() {
        let path = std::env::var("NANDE_TEST_GIF").map(PathBuf::from).unwrap_or_else(|_| {
            let p = std::env::temp_dir().join(format!("nande-anim-{}.gif", std::process::id()));
            let mut enc = image::codecs::gif::GifEncoder::new(std::fs::File::create(&p).unwrap());
            for i in 0..3u8 {
                let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([i * 80, 10, 10, 255]));
                enc.encode_frame(image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(70, 1))).unwrap();
            }
            drop(enc);
            p
        });
        let (frames, orig) = decode(&path).unwrap();
        assert!(frames.len() >= 2, "{} frames", frames.len());
        assert!(orig.0 > 0);
    }

    #[test]
    fn turns_and_mirrors() {
        // 3x2: values 0..6 in the first byte
        let f = Frame { w: 3, h: 2, px: (0..6u8).flat_map(|v| [v, 0, 0, 255]).collect(), ms: 0 };
        let r = rotate_cw(&f);
        assert_eq!((r.w, r.h), (2, 3));
        // the bottom-left pixel (0,1)=3 lands top-left
        assert_eq!((px(&r, 0, 0), px(&r, 1, 0), px(&r, 0, 2), px(&r, 1, 2)), (3, 0, 5, 2));
        let m = mirror(&f);
        assert_eq!((px(&m, 0, 0), px(&m, 2, 0), px(&m, 1, 1)), (2, 0, 4));
        let four = turned(&f, Turn { quarter: 4, mirror: false });
        assert_eq!(four.px, f.px);
        let back = turned(&turned(&f, Turn { quarter: 1, mirror: false }), Turn { quarter: 3, mirror: false });
        assert_eq!(back.px, f.px);
    }
}
