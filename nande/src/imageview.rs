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

pub fn is_image(p: &Path) -> bool {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp")
}

/// A decoded picture: BGRA pixels for the GPU, and the file's own size.
struct Decoded {
    index: usize,
    result: Result<(u32, u32, Vec<u8>, (u32, u32)), String>,
}

pub struct Loaded {
    pub buffer: MemoryRenderBuffer,
    /// the texture's size (smaller than `orig` when shrunk on load)
    pub size: (i32, i32),
    /// the picture's size in the file
    pub orig: (u32, u32),
}

pub struct ImageView {
    pub files: Vec<PathBuf>,
    pub index: usize,
    /// None fits the screen; else pixels per picture pixel
    pub zoom: Option<f64>,
    /// how far the picture is moved from the middle, in screen pixels
    pub pan: (f64, f64),
    pub loaded: Option<Loaded>,
    pub error: Option<String>,
    slot: Arc<Mutex<Option<Decoded>>>,
    /// one black pixel, stretched behind the picture
    pub backdrop: MemoryRenderBuffer,
}

fn decode(path: &Path) -> Result<(u32, u32, Vec<u8>, (u32, u32)), String> {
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
        let mut v = ImageView { files, index, zoom: None, pan: (0.0, 0.0), loaded: None, error: None, slot: Default::default(), backdrop };
        v.load();
        v
    }

    pub fn path(&self) -> &Path {
        &self.files[self.index]
    }

    fn load(&mut self) {
        self.loaded = None;
        self.error = None;
        self.zoom = None;
        self.pan = (0.0, 0.0);
        let (path, index, slot) = (self.files[self.index].clone(), self.index, self.slot.clone());
        std::thread::spawn(move || {
            let result = decode(&path);
            *slot.lock().unwrap() = Some(Decoded { index, result });
        });
    }

    /// Take a finished decode. True when something changed.
    pub fn tick(&mut self) -> bool {
        let Some(d) = self.slot.lock().unwrap().take() else { return false };
        // a picture we already moved away from
        if d.index != self.index {
            return false;
        }
        match d.result {
            Ok((w, h, px, orig)) => {
                let buffer = MemoryRenderBuffer::from_slice(&px, Fourcc::Argb8888, (w as i32, h as i32), 1, Transform::Normal, None);
                self.loaded = Some(Loaded { buffer, size: (w as i32, h as i32), orig });
            }
            Err(e) => self.error = Some(e),
        }
        true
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
