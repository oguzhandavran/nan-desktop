//! Pictures in the terminal: sixel (DCS … q … ST) and the kitty graphics
//! protocol (APC G … ST). alacritty_terminal knows neither, so the pty is
//! wrapped and its output filtered before the parser sees it: a picture is
//! decoded and kept here, and in its place the terminal gets blank cells
//! carrying an OSC 8 link "nanterm-img:ID:ROW". The cells scroll and go into
//! the scrollback like text, and the renderer paints the picture over them.
//!
//! Kitty pictures may come inline (t=d), from a file (t=f), a temporary file
//! (t=t, removed after reading) or POSIX shared memory (t=s, unlinked after
//! reading), zlib-compressed (o=z) or not. Animation: a=f adds or edits
//! frames, a=a starts, stops and times them; the renderer picks the frame
//! by the clock.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite, Pty};
use polling::{Event, PollMode, Poller};

/// A decoded picture, 0xAARRGGBB.
#[derive(Clone, Default)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
    /// kitty animation: the frames after the first, each with the time it
    /// stays up in ms (negative: skipped)
    pub frames: Vec<(Vec<u32>, i32)>,
    /// how long the first frame stays up
    pub gap: i32,
    /// the frames play (a=a,s=2 or 3)
    pub running: bool,
    /// the frame shown while stopped, 0 for the first
    pub current: usize,
}

/// A frame's default time on screen, as in kitty.
const DEFAULT_GAP: i32 = 40;

impl Image {
    fn still(w: usize, h: usize, px: Vec<u32>) -> Image {
        Image { w, h, px, gap: DEFAULT_GAP, ..Default::default() }
    }

    pub fn animated(&self) -> bool {
        self.running && !self.frames.is_empty()
    }

    pub fn frame_px(&self, n: usize) -> &[u32] {
        if n == 0 {
            &self.px
        } else {
            self.frames.get(n - 1).map(|(p, _)| p.as_slice()).unwrap_or(&self.px)
        }
    }

    /// The frame up at `t` ms after the clock's start: its number and pixels.
    pub fn frame(&self, t: u64) -> (usize, &[u32]) {
        if !self.animated() {
            return (self.current, self.frame_px(self.current));
        }
        let gaps: Vec<u64> = std::iter::once(self.gap).chain(self.frames.iter().map(|(_, g)| *g)).map(|g| g.max(0) as u64).collect();
        let total: u64 = gaps.iter().sum();
        if total == 0 {
            return (self.current, self.frame_px(self.current));
        }
        let mut t = t % total;
        for (n, g) in gaps.iter().enumerate() {
            if t < *g {
                return (n, self.frame_px(n));
            }
            t -= g;
        }
        (0, &self.px)
    }
}

static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Milliseconds on the animation clock.
pub fn now_ms() -> u64 {
    EPOCH.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// Link prefix that marks a picture's cells.
pub const LINK: &str = "nanterm-img:";
/// Pictures kept; the oldest go first (their cells then show blank).
const KEEP: usize = 64;
/// Largest picture accepted, either side.
const MAX_SIDE: usize = 4096;
/// Largest escape sequence collected (a big PNG in base64).
const MAX_SEQ: usize = 48 << 20;

static IMAGES: Mutex<VecDeque<(u32, Arc<Image>)>> = Mutex::new(VecDeque::new());
static NEXT: AtomicU32 = AtomicU32::new(1);
static CELL_W: AtomicI32 = AtomicI32::new(8);
static CELL_H: AtomicI32 = AtomicI32::new(16);

/// The renderer's cell size, so pictures take the right number of cells.
pub fn set_cell(w: i32, h: i32) {
    CELL_W.store(w.max(1), Ordering::Relaxed);
    CELL_H.store(h.max(1), Ordering::Relaxed);
}

/// Keep a picture and give the bytes that stand for it in the terminal.
fn show(img: Image) -> Vec<u8> {
    show_id(img).1
}

/// [`show`], also giving the id the picture is shown under.
fn show_id(img: Image) -> (u32, Vec<u8>) {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let out = placeholder(id, &img);
    let mut all = IMAGES.lock().unwrap();
    all.push_back((id, Arc::new(img)));
    while all.len() > KEEP {
        all.pop_front();
    }
    (id, out)
}

pub fn get(id: u32) -> Option<Arc<Image>> {
    IMAGES.lock().unwrap().iter().find(|(i, _)| *i == id).map(|(_, img)| img.clone())
}

/// Swap a shown picture for a new version (a new frame came).
fn replace(id: u32, img: Image) {
    if let Some(slot) = IMAGES.lock().unwrap().iter_mut().find(|(i, _)| *i == id) {
        slot.1 = Arc::new(img);
    }
}

/// "nanterm-img:7:2" → (7, 2)
pub fn parse_link(uri: &str) -> Option<(u32, u16)> {
    let (id, row) = uri.strip_prefix(LINK)?.split_once(':')?;
    Some((id.parse().ok()?, row.parse().ok()?))
}

/// Fit into `cols` cells across (nearest neighbour), keeping the aspect.
fn fit(img: Image, cols: usize) -> Image {
    let max_w = cols.max(1) * CELL_W.load(Ordering::Relaxed) as usize;
    if img.w <= max_w {
        return img;
    }
    let w = max_w;
    let h = (img.h * w / img.w).max(1);
    let scale = |src: &[u32]| {
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            let sy = y * img.h / h;
            for x in 0..w {
                px.push(src[sy * img.w + x * img.w / w]);
            }
        }
        px
    };
    let frames = img.frames.iter().map(|(p, g)| (scale(p), *g)).collect();
    Image { w, h, px: scale(&img.px), frames, ..img }
}

/// The bytes the terminal gets instead of a picture: rows of linked blanks,
/// then the cursor at the start of the line below, as after a sixel.
fn placeholder(id: u32, img: &Image) -> Vec<u8> {
    let (cw, ch) = (CELL_W.load(Ordering::Relaxed) as usize, CELL_H.load(Ordering::Relaxed) as usize);
    let cols = img.w.div_ceil(cw).max(1);
    let rows = img.h.div_ceil(ch).max(1);
    let mut out = Vec::new();
    for r in 0..rows {
        out.extend_from_slice(format!("\x1b]8;id=nimg{id}-{r};{LINK}{id}:{r}\x1b\\").as_bytes());
        out.extend(std::iter::repeat_n(b' ', cols));
        out.extend_from_slice(b"\x1b]8;;\x1b\\");
        if r + 1 < rows {
            // back under the first cell and down a line (scrolling at the bottom)
            out.extend_from_slice(format!("\x1b[{cols}D\n").as_bytes());
        }
    }
    out.extend_from_slice(b"\r\n");
    out
}

// ── sixel ──

fn hls(h: f32, l: f32, s: f32) -> u32 {
    // sixel hue 0 is blue; shift to the usual wheel where 0 is red
    let h = ((h + 240.0) % 360.0) / 360.0;
    let (l, s) = (l / 100.0, s / 100.0);
    if s == 0.0 {
        let v = (l * 255.0) as u32;
        return 0xff00_0000 | v << 16 | v << 8 | v;
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let ch = |t: f32| {
        let t = (t + 1.0) % 1.0;
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v * 255.0).round() as u32
    };
    0xff00_0000 | ch(h + 1.0 / 3.0) << 16 | ch(h) << 8 | ch(h - 1.0 / 3.0)
}

/// Decode a sixel body (the part after 'q'). Unset pixels stay clear.
pub fn sixel(data: &[u8]) -> Option<Image> {
    let mut pal: Vec<u32> = (0..256u32)
        .map(|i| {
            // the VT340's first sixteen, then greys
            const VT: [u32; 16] = [
                0x000000, 0x3333cc, 0xcc2121, 0x33cc33, 0xcc33cc, 0x33cccc, 0xcccc33, 0x878787, 0x424242, 0x545499, 0x994242, 0x549954, 0x995499, 0x549999,
                0x999954, 0xcccccc,
            ];
            0xff00_0000 | VT.get(i as usize).copied().unwrap_or((i * 0x010101) & 0xffffff)
        })
        .collect();
    let (mut w, mut h) = (0usize, 0usize);
    let mut px: Vec<u32> = Vec::new();
    let grow = |px: &mut Vec<u32>, w: &mut usize, h: &mut usize, nw: usize, nh: usize| {
        if nw <= *w && nh <= *h {
            return;
        }
        let (nw, nh) = (nw.max(*w), nh.max(*h));
        let mut out = vec![0u32; nw * nh];
        for y in 0..*h {
            out[y * nw..y * nw + *w].copy_from_slice(&px[y * *w..(y + 1) * *w]);
        }
        *px = out;
        *w = nw;
        *h = nh;
    };
    let (mut x, mut y, mut color, mut i) = (0usize, 0usize, 0usize, 0usize);
    let num = |i: &mut usize| -> Vec<usize> {
        let mut v = vec![0usize];
        while *i < data.len() {
            match data[*i] {
                c @ b'0'..=b'9' => {
                    let last = v.last_mut().unwrap();
                    *last = (*last * 10 + (c - b'0') as usize).min(1 << 20);
                }
                b';' => v.push(0),
                _ => break,
            }
            *i += 1;
        }
        v
    };
    while i < data.len() {
        let c = data[i];
        i += 1;
        match c {
            b'"' => {
                let v = num(&mut i);
                if let (Some(&pw), Some(&ph)) = (v.get(2), v.get(3)) {
                    grow(&mut px, &mut w, &mut h, pw.min(MAX_SIDE), ph.min(MAX_SIDE));
                }
            }
            b'#' => {
                let v = num(&mut i);
                color = v[0] % 256;
                if v.len() >= 5 {
                    let (a, b, cc) = (v[2] as f32, v[3] as f32, v[4] as f32);
                    pal[color] = if v[1] == 1 {
                        hls(a, b, cc)
                    } else {
                        let p = |n: f32| ((n.min(100.0) * 255.0 / 100.0).round() as u32) & 0xff;
                        0xff00_0000 | p(a) << 16 | p(b) << 8 | p(cc)
                    };
                }
            }
            b'$' => x = 0,
            b'-' => {
                x = 0;
                y += 6;
            }
            b'!' | b'?'..=b'~' => {
                let (n, s) = if c == b'!' {
                    let n = num(&mut i)[0].max(1);
                    let Some(&s) = data.get(i) else { break };
                    i += 1;
                    (n, s)
                } else {
                    (1, c)
                };
                if !(b'?'..=b'~').contains(&s) {
                    continue;
                }
                let bits = s - b'?';
                if x + n > MAX_SIDE || y + 6 > MAX_SIDE {
                    x += n;
                    continue;
                }
                if bits != 0 {
                    grow(&mut px, &mut w, &mut h, x + n, y + 6);
                    for b in 0..6 {
                        if bits & (1 << b) != 0 {
                            let row = (y + b) * w;
                            px[row + x..row + x + n].fill(pal[color]);
                        }
                    }
                }
                x += n;
            }
            _ => {}
        }
    }
    (w > 0 && h > 0).then_some(Image::still(w, h, px))
}

// ── kitty ──

fn base64(s: &[u8]) -> Vec<u8> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for &c in s {
        let Some(v) = val(c) else { continue };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn png(data: &[u8]) -> Option<Image> {
    let mut dec = png::Decoder::new(io::Cursor::new(data));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width as usize, info.height as usize);
    if w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    raw(&buf[..info.buffer_size()], w, h, info.color_type.samples())
}

/// RGB, RGBA, grey or grey+alpha bytes to pixels.
fn raw(b: &[u8], w: usize, h: usize, n: usize) -> Option<Image> {
    // sizes come from the app (s=, v=): bound them before multiplying
    if n == 0 || w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || b.len() < w * h * n {
        return None;
    }
    let px = b
        .chunks_exact(n)
        .take(w * h)
        .map(|p| {
            let (r, g, bl, a) = match n {
                1 => (p[0], p[0], p[0], 255),
                2 => (p[0], p[0], p[0], p[1]),
                3 => (p[0], p[1], p[2], 255),
                _ => (p[0], p[1], p[2], p[3]),
            };
            (a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | bl as u32
        })
        .collect();
    Some(Image::still(w, h, px))
}

#[derive(Default)]
struct Kitty {
    /// a transmission split over several APCs (m=1): its keys and data so far
    partial: Option<(Vec<(u8, String)>, Vec<u8>)>,
    /// pictures sent with a=t, by their i=, to show later with a=p
    stored: Vec<(u32, Arc<Image>)>,
    /// where stored pictures are shown: (i=, shown id, columns it was fitted to)
    placed: Vec<(u32, u32, usize)>,
    /// files and shared memory may be read (off while fuzzing: t=t and t=s delete)
    media: bool,
    /// image numbers (I=) and the ids given to them, newest last
    numbers: Vec<(u32, u32)>,
}

impl Kitty {
    fn live() -> Kitty {
        Kitty { media: true, ..Default::default() }
    }

    fn keep(&mut self, id: u32, img: Image) {
        self.stored.retain(|(i, _)| *i != id);
        self.stored.push((id, Arc::new(img)));
        if self.stored.len() > KEEP {
            let (gone, _) = self.stored.remove(0);
            self.placed.retain(|(i, _, _)| *i != gone);
        }
    }

    /// A stored picture changed: its shown copies change with it.
    fn update(&mut self, id: u32, img: Image) {
        for &(_, shown, cols) in self.placed.iter().filter(|(i, _, _)| *i == id) {
            replace(shown, fit(img.clone(), cols));
        }
        self.keep(id, img);
    }
}

/// Read a picture's bytes from a file, a temporary file or shared memory.
/// `name` is the path (t=f, t=t) or the shared memory object's name (t=s).
/// Temporary files and shared memory are removed once read, as the protocol says.
fn read_medium(t: &str, name: &[u8], size: Option<usize>, offset: Option<usize>) -> Result<Vec<u8>, &'static str> {
    use std::io::{Seek, SeekFrom};
    use std::path::{Path, PathBuf};
    let name = std::str::from_utf8(name).map_err(|_| "EINVAL:bad file name")?;
    let path = if t == "s" {
        let n = name.trim_start_matches('/');
        if n.is_empty() || n.contains('/') || n == ".." {
            return Err("EINVAL:bad shared memory name");
        }
        Path::new("/dev/shm").join(n)
    } else {
        PathBuf::from(name)
    };
    if !path.is_absolute() {
        return Err("EINVAL:the path must be absolute");
    }
    if t == "t" && !name.contains("tty-graphics-protocol") {
        return Err("EPERM:temporary file names must contain tty-graphics-protocol");
    }
    let real = path.canonicalize().map_err(|_| "ENOENT:no such file")?;
    let dev = real.starts_with("/dev") && !real.starts_with("/dev/shm");
    if dev || real.starts_with("/proc") || real.starts_with("/sys") || !real.is_file() {
        return Err("EPERM:not a regular file");
    }
    let tmp = [std::env::temp_dir(), PathBuf::from("/tmp"), PathBuf::from("/dev/shm")];
    if t == "t" && !tmp.iter().any(|d| real.starts_with(d)) {
        return Err("EPERM:temporary file outside the temporary folder");
    }
    let mut f = File::open(&real).map_err(|_| "EBADF:cannot open")?;
    if let Some(o) = offset {
        f.seek(SeekFrom::Start(o as u64)).map_err(|_| "EINVAL:bad offset")?;
    }
    let mut buf = Vec::new();
    let limit = size.unwrap_or(MAX_SEQ).min(MAX_SEQ) as u64;
    f.take(limit).read_to_end(&mut buf).map_err(|_| "EBADF:cannot read")?;
    if t == "t" || t == "s" {
        let _ = std::fs::remove_file(&real);
    }
    Ok(buf)
}

/// Pixels from transmitted bytes: PNG (f=100), RGB (24) or RGBA (32).
fn decode(data: &[u8], f: usize, w: usize, h: usize) -> Option<Image> {
    match f {
        100 => png(data),
        24 => raw(data, w, h, 3),
        32 => raw(data, w, h, 4),
        _ => None,
    }
}

/// a=f: paste `src` into a frame of `img` (1-based `edit`, else a new one).
fn frame(img: &mut Image, src: &Image, at: (usize, usize), edit: Option<usize>, base: Option<usize>, gap: Option<i32>, replace: bool) -> Result<(), &'static str> {
    let count = img.frames.len() + 1;
    let mut canvas = match (edit, base) {
        (Some(n), _) if (1..=count).contains(&n) => img.frame_px(n - 1).to_vec(),
        (Some(_), _) => return Err("ENOENT:no such frame"),
        (None, Some(n)) if (1..=count).contains(&n) => img.frame_px(n - 1).to_vec(),
        (None, Some(_)) => return Err("ENOENT:no such base frame"),
        (None, None) => vec![0; img.w * img.h],
    };
    for sy in 0..src.h {
        let y = at.1 + sy;
        if y >= img.h {
            break;
        }
        for sx in 0..src.w {
            let x = at.0 + sx;
            if x >= img.w {
                break;
            }
            let (p, d) = (src.px[sy * src.w + sx], &mut canvas[y * img.w + x]);
            let a = p >> 24;
            *d = if replace || a == 255 || *d >> 24 == 0 {
                p
            } else if a == 0 {
                *d
            } else {
                let mix = |s: u32, t: u32| (s * a + t * (255 - a)) / 255;
                let ch = |v: u32, sh: u32| mix(v >> sh & 0xff, *d >> sh & 0xff) << sh;
                0xff00_0000 | ch(p, 16) | ch(p, 8) | ch(p, 0)
            };
        }
    }
    match edit {
        Some(1) => {
            img.px = canvas;
            if let Some(g) = gap {
                img.gap = g;
            }
        }
        Some(n) => {
            let f = &mut img.frames[n - 2];
            f.0 = canvas;
            if let Some(g) = gap {
                f.1 = g;
            }
        }
        None => {
            if img.frames.len() >= 1000 {
                return Err("ENOSPC:too many frames");
            }
            img.frames.push((canvas, gap.unwrap_or(DEFAULT_GAP)));
        }
    }
    Ok(())
}

/// What a kitty command leads to: bytes for the terminal, a reply for the app.
fn kitty(k: &mut Kitty, body: &[u8], cols: usize) -> (Vec<u8>, Option<String>) {
    let (ctrl, payload) = match body.iter().position(|&c| c == b';') {
        Some(p) => (&body[..p], &body[p + 1..]),
        None => (body, &b""[..]),
    };
    let mut keys: Vec<(u8, String)> = String::from_utf8_lossy(ctrl)
        .split(',')
        .filter_map(|kv| {
            let (k, v) = kv.split_once('=')?;
            Some((*k.as_bytes().first()?, v.to_string()))
        })
        .collect();
    let mut data = base64(payload);
    let more = keys.iter().any(|(k, v)| *k == b'm' && v == "1");
    if let Some((first, mut so_far)) = k.partial.take() {
        // later chunks carry only m= (and maybe q=); the first chunk's keys count
        so_far.extend_from_slice(&data);
        data = so_far;
        let q = keys.iter().find(|(k, _)| *k == b'q').cloned();
        keys = first;
        if let Some(q) = q {
            keys.retain(|(k, _)| *k != b'q');
            keys.push(q);
        }
    }
    if more {
        if data.len() < MAX_SEQ {
            k.partial = Some((keys, data));
        }
        return (Vec::new(), None);
    }
    let get = |c: u8| keys.iter().find(|(k, _)| *k == c).map(|(_, v)| v.as_str());
    let num = |c: u8| get(c).and_then(|v| v.parse::<usize>().ok());
    let int = |c: u8| get(c).and_then(|v| v.parse::<i32>().ok());
    let action = get(b'a').unwrap_or("t");
    let number = num(b'I').unwrap_or(0) as u32;
    let mut id = num(b'i').unwrap_or(0) as u32;
    if id == 0 && number != 0 {
        // an image number: a new picture gets a fresh id, later commands find it
        if matches!(action, "t" | "T") {
            id = 0x8000_0000 | NEXT.fetch_add(1, Ordering::Relaxed);
            k.numbers.push((number, id));
            if k.numbers.len() > KEEP {
                k.numbers.remove(0);
            }
        } else {
            id = k.numbers.iter().rev().find(|(n, _)| *n == number).map(|(_, i)| *i).unwrap_or(0);
        }
    }
    let quiet = num(b'q').unwrap_or(0);
    let reply = |msg: &str| -> Option<String> {
        if (id == 0 && number == 0) || quiet >= 2 || (quiet == 1 && msg == "OK") {
            None
        } else if number != 0 {
            Some(format!("\x1b_Gi={id},I={number};{msg}\x1b\\"))
        } else {
            Some(format!("\x1b_Gi={id};{msg}\x1b\\"))
        }
    };
    // the bytes behind the command: inline, from a file or shared memory; maybe compressed
    let mut payload = || -> Result<Vec<u8>, &'static str> {
        let raw = match get(b't').unwrap_or("d") {
            "d" => std::mem::take(&mut data),
            m @ ("f" | "t" | "s") if k.media => read_medium(m, &data, num(b'S'), num(b'O'))?,
            "f" | "t" | "s" => return Err("EINVAL:files and shared memory are off"),
            _ => return Err("EINVAL:unknown transmission medium"),
        };
        match get(b'o') {
            None => Ok(raw),
            Some("z") => miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&raw, MAX_SEQ).map_err(|_| "EINVAL:bad zlib data"),
            Some(_) => Err("EINVAL:unknown compression"),
        }
    };
    match action {
        "q" => (Vec::new(), reply("OK")),
        "d" => (Vec::new(), None),
        "p" => match k.stored.iter().find(|(i, _)| *i == id) {
            Some((_, img)) => {
                let (shown, out) = show_id(fit((**img).clone(), cols));
                k.placed.push((id, shown, cols));
                k.placed.truncate(KEEP * 4);
                (out, reply("OK"))
            }
            None => (Vec::new(), reply("ENOENT:no such image")),
        },
        "t" | "T" => {
            let bytes = match payload() {
                Ok(b) => b,
                Err(e) => return (Vec::new(), reply(e)),
            };
            let Some(img) = decode(&bytes, num(b'f').unwrap_or(32), num(b's').unwrap_or(0), num(b'v').unwrap_or(0)) else {
                return (Vec::new(), reply("EBADPNG:cannot decode"));
            };
            if id != 0 {
                k.keep(id, img.clone());
            }
            if action == "t" {
                return (Vec::new(), reply("OK"));
            }
            let (shown, out) = show_id(fit(img, cols));
            if id != 0 {
                k.placed.push((id, shown, cols));
            }
            (out, reply("OK"))
        }
        "f" => {
            let Some(mut img) = k.stored.iter().find(|(i, _)| *i == id).map(|(_, img)| (**img).clone()) else {
                return (Vec::new(), reply("ENOENT:no such image"));
            };
            let bytes = match payload() {
                Ok(b) => b,
                Err(e) => return (Vec::new(), reply(e)),
            };
            let (w, h) = (num(b's').unwrap_or(img.w), num(b'v').unwrap_or(img.h));
            let src = if bytes.is_empty() {
                // no data: a frame made from the base frame alone
                Image::still(0, 0, Vec::new())
            } else {
                let Some(src) = decode(&bytes, num(b'f').unwrap_or(32), w, h) else {
                    return (Vec::new(), reply("EBADPNG:cannot decode"));
                };
                src
            };
            let at = (num(b'x').unwrap_or(0), num(b'y').unwrap_or(0));
            let edit = num(b'r').filter(|&r| r > 0);
            let base = num(b'c').filter(|&c| c > 0);
            if let Err(e) = frame(&mut img, &src, at, edit, base, int(b'z'), num(b'X') == Some(1)) {
                return (Vec::new(), reply(e));
            }
            k.update(id, img);
            (Vec::new(), reply("OK"))
        }
        "a" => {
            let Some(mut img) = k.stored.iter().find(|(i, _)| *i == id).map(|(_, img)| (**img).clone()) else {
                return (Vec::new(), reply("ENOENT:no such image"));
            };
            match num(b's') {
                Some(1) => img.running = false,
                Some(2 | 3) => img.running = true,
                _ => {}
            }
            if let (Some(r), Some(z)) = (num(b'r'), int(b'z')) {
                match r {
                    1 => img.gap = z,
                    r if r >= 2 && r - 2 < img.frames.len() => img.frames[r - 2].1 = z,
                    _ => return (Vec::new(), reply("ENOENT:no such frame")),
                }
            }
            if let Some(c) = num(b'c').filter(|&c| c >= 1 && c <= img.frames.len() + 1) {
                img.current = c - 1;
            }
            k.update(id, img);
            (Vec::new(), reply("OK"))
        }
        _ => (Vec::new(), reply("EINVAL:unknown action")),
    }
}

/// Fuzzing: kitty commands (split at 0x1e, so chunked transfers happen)
/// through one session's state.
#[cfg(any(test, fuzzing))]
pub(crate) fn fuzz_kitty(data: &[u8], cols: usize) {
    let mut k = Kitty::default();
    for body in data.split(|&b| b == 0x1e) {
        let _ = kitty(&mut k, body, cols);
    }
}

/// Fuzzing: bytes from the pty through the escape filter (sixel DCS,
/// kitty APC, everything else passed on). Returns what reaches the terminal.
#[cfg(any(test, fuzzing))]
pub(crate) fn fuzz_stream(data: &[u8], cols: usize) -> Vec<u8> {
    let null = || File::options().read(true).write(true).open("/dev/null").expect("/dev/null");
    let mut f = Filter {
        file: null(),
        replies: null(),
        cols: Arc::new(AtomicUsize::new(cols)),
        state: State::Text,
        out: VecDeque::new(),
        kitty: Kitty::default(),
        marks: Default::default(),
        mark_due: None,
    };
    f.feed(data);
    f.out.into_iter().collect()
}

// ── the filter ──

enum State {
    Text,
    Esc,
    /// inside a CSI or an escape with intermediates: passed on, but its
    /// bytes are not text (a prompt mark must not land in the middle)
    Ctl,
    /// collecting DCS (true) or APC (false); the escape before ST seen
    Seq { dcs: bool, buf: Vec<u8>, esc: bool },
    /// collecting an OSC; the escape before ST seen
    Osc { buf: Vec<u8>, esc: bool },
}

pub struct Filter {
    file: File,
    replies: File,
    cols: Arc<AtomicUsize>,
    state: State,
    out: VecDeque<u8>,
    kitty: Kitty,
    /// shell integration: the exit codes, and a prompt mark waiting for the
    /// prompt's first character (with the UTF-8 bytes it still needs)
    marks: crate::shell::Marks,
    mark_due: Option<(usize, u8)>,
}

impl Filter {
    fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.byte(b);
        }
    }

    fn byte(&mut self, b: u8) {
        match &mut self.state {
            State::Text => {
                if b == 0x1b {
                    self.state = State::Esc;
                } else {
                    self.out.push_back(b);
                    self.text_byte(b);
                }
            }
            State::Esc => match b {
                b'P' => self.state = State::Seq { dcs: true, buf: Vec::new(), esc: false },
                b'_' => self.state = State::Seq { dcs: false, buf: Vec::new(), esc: false },
                b']' => self.state = State::Osc { buf: Vec::new(), esc: false },
                0x1b => self.out.push_back(0x1b),
                // CSI, or an escape with intermediates (charsets): until the final byte
                b'[' | 0x20..=0x2f => {
                    self.out.extend([0x1b, b]);
                    self.state = State::Ctl;
                }
                _ => {
                    self.out.extend([0x1b, b]);
                    self.state = State::Text;
                }
            },
            State::Ctl => {
                if b == 0x1b {
                    // cut short by another escape
                    self.state = State::Esc;
                    return;
                }
                self.out.push_back(b);
                if (0x40..=0x7e).contains(&b) {
                    self.state = State::Text;
                }
            }
            State::Seq { dcs, buf, esc } => {
                if *esc {
                    *esc = false;
                    if b == b'\\' {
                        let (dcs, buf) = (*dcs, std::mem::take(buf));
                        self.state = State::Text;
                        self.finish(dcs, buf);
                        return;
                    }
                    buf.push(0x1b);
                }
                if b == 0x1b {
                    *esc = true;
                } else if buf.len() < MAX_SEQ {
                    buf.push(b);
                } else {
                    // too big: give up on it
                    self.state = State::Text;
                }
            }
            State::Osc { buf, esc } => {
                if *esc {
                    let buf = std::mem::take(buf);
                    self.state = State::Text;
                    if b == b'\\' {
                        self.finish_osc(buf, b"\x1b\\");
                    } else {
                        // an escape cut it short: pass it on as it came
                        self.out.extend([0x1b, b']']);
                        self.out.extend(buf);
                        self.state = State::Esc;
                        self.byte(b);
                    }
                    return;
                }
                match b {
                    0x07 => {
                        let buf = std::mem::take(buf);
                        self.state = State::Text;
                        self.finish_osc(buf, b"\x07");
                    }
                    0x1b => *esc = true,
                    // only short ones are looked at; long ones (OSC 52) stream on
                    _ if buf.len() >= 64 => {
                        self.out.extend([0x1b, b']']);
                        self.out.extend(std::mem::take(buf));
                        self.out.push_back(b);
                        self.state = State::Text;
                    }
                    _ => buf.push(b),
                }
            }
        }
    }

    /// A text byte went out: a waiting prompt mark goes after the first
    /// whole printable character.
    fn text_byte(&mut self, b: u8) {
        let Some((n, left)) = self.mark_due else { return };
        let done = if left > 0 {
            if b & 0xc0 != 0x80 {
                // a broken sequence: wait for the next character
                self.mark_due = Some((n, 0));
                return;
            }
            left == 1
        } else if b >= 0xc0 {
            self.mark_due = Some((n, b.leading_ones() as u8 - 1));
            return;
        } else {
            (0x20..0x7f).contains(&b)
        };
        if done {
            self.out.extend(crate::shell::encode(n).bytes());
            self.mark_due = None;
        } else if left > 0 {
            self.mark_due = Some((n, left - 1));
        }
    }

    /// An OSC is complete. Shell marks stay here; the rest goes on.
    fn finish_osc(&mut self, buf: Vec<u8>, end: &[u8]) {
        use crate::shell::{parse, Osc133};
        let Some(body) = buf.strip_prefix(b"133;") else {
            self.out.extend([0x1b, b']']);
            self.out.extend(buf);
            self.out.extend(end);
            return;
        };
        let mut marks = self.marks.lock().unwrap();
        match parse(body) {
            Osc133::Prompt => {
                marks.push(None);
                self.mark_due = Some((marks.len() - 1, 0));
            }
            Osc133::Done(code) => {
                if let Some(last) = marks.last_mut() {
                    *last = code.or(*last);
                }
            }
            Osc133::Other => {}
        }
    }

    fn finish(&mut self, dcs: bool, buf: Vec<u8>) {
        let cols = self.cols.load(Ordering::Relaxed);
        if dcs {
            // sixel: numeric parameters then q
            let start = buf.iter().position(|c| !(c.is_ascii_digit() || *c == b';'));
            if let Some(p) = start.filter(|&p| buf[p] == b'q') {
                if let Some(img) = sixel(&buf[p + 1..]) {
                    self.out.extend(show(fit(img, cols)));
                }
                return;
            }
            // any other DCS goes on to the terminal as it was
            self.out.extend([0x1b, b'P']);
            self.out.extend(buf);
            self.out.extend([0x1b, b'\\']);
        } else if let Some(body) = buf.strip_prefix(b"G") {
            let (bytes, reply) = kitty(&mut self.kitty, body, cols);
            self.out.extend(bytes);
            if let Some(r) = reply {
                let _ = self.replies.write_all(r.as_bytes());
            }
        }
        // other APCs: the terminal would ignore them anyway
    }
}

impl Read for Filter {
    fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
        let mut tmp = [0u8; 0x10000];
        while self.out.is_empty() {
            let n = self.file.read(&mut tmp)?;
            if n == 0 {
                return Ok(0);
            }
            self.feed(&tmp[..n]);
        }
        let n = dst.len().min(self.out.len());
        for (d, s) in dst.iter_mut().zip(self.out.drain(..n)) {
            *d = s;
        }
        Ok(n)
    }
}

/// alacritty's pty with its output going through the filter.
pub struct GfxPty {
    inner: Pty,
    filter: Filter,
}

impl GfxPty {
    pub fn new(mut inner: Pty, cols: Arc<AtomicUsize>, marks: crate::shell::Marks) -> io::Result<Self> {
        let file = inner.reader().try_clone()?;
        let replies = inner.writer().try_clone()?;
        Ok(GfxPty { inner, filter: Filter { file, replies, cols, state: State::Text, out: VecDeque::new(), kitty: Kitty::live(), marks, mark_due: None } })
    }
}

impl EventedReadWrite for GfxPty {
    type Reader = Filter;
    type Writer = File;

    unsafe fn register(&mut self, poll: &Arc<Poller>, ev: Event, mode: PollMode) -> io::Result<()> {
        // SAFETY: the inner pty lives as long as self, which the caller keeps registered
        unsafe { self.inner.register(poll, ev, mode) }
    }
    fn reregister(&mut self, poll: &Arc<Poller>, ev: Event, mode: PollMode) -> io::Result<()> {
        self.inner.reregister(poll, ev, mode)
    }
    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        self.inner.deregister(poll)
    }
    fn reader(&mut self) -> &mut Filter {
        &mut self.filter
    }
    fn writer(&mut self) -> &mut File {
        self.inner.writer()
    }
}

impl EventedPty for GfxPty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.inner.next_child_event()
    }
}

impl OnResize for GfxPty {
    fn on_resize(&mut self, size: WindowSize) {
        self.inner.on_resize(size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixel_decodes() {
        // a 2x6 red bar then one green pixel row below via '-'
        let img = sixel(b"\"1;1;3;12#1;2;100;0;0#1~~-#2;2;0;100;0@").unwrap();
        assert_eq!((img.w, img.h), (3, 12));
        assert_eq!(img.px[0], 0xffff0000);
        assert_eq!(img.px[5 * 3 + 1], 0xffff0000);
        assert_eq!(img.px[2], 0, "unset stays clear");
        assert_eq!(img.px[6 * 3], 0xff00ff00);
        let rep = sixel(b"#0;2;0;0;100!5~").unwrap();
        assert_eq!(rep.w, 5);
        assert_eq!(rep.px[4], 0xff0000ff);
    }

    #[test]
    fn hls_hues() {
        assert_eq!(hls(120.0, 50.0, 100.0), 0xffff0000, "sixel hue 120 is red");
        assert_eq!(hls(0.0, 50.0, 100.0), 0xff0000ff, "0 is blue");
    }

    #[test]
    fn base64_and_raw() {
        assert_eq!(base64(b"aGVsbG8="), b"hello");
        let img = raw(&[255, 0, 0, 255, 0, 255, 0, 128], 2, 1, 4).unwrap();
        assert_eq!(img.px, vec![0xffff0000, 0x8000ff00]);
    }

    #[test]
    fn links() {
        assert_eq!(parse_link("nanterm-img:12:3"), Some((12, 3)));
        assert_eq!(parse_link("https://x"), None);
    }

    #[test]
    fn kitty_chunks_and_replies() {
        set_cell(8, 16);
        let mut k = Kitty::default();
        // 1x1 RGBA red in two chunks
        let (b, r) = kitty(&mut k, b"a=T,f=32,s=1,v=1,i=5,m=1;/w", 80);
        assert!(b.is_empty() && r.is_none());
        let (b, r) = kitty(&mut k, b"m=0;AAD/", 80);
        assert_eq!(r.as_deref(), Some("\x1b_Gi=5;OK\x1b\\"));
        let s = String::from_utf8(b).unwrap();
        let (id, _) = parse_link(s.split(';').nth(2).unwrap().split('\x1b').next().unwrap()).unwrap();
        assert_eq!(get(id).unwrap().px, vec![0xffff0000]);
        assert_eq!(kitty(&mut k, b"a=q,i=9;", 80).1.as_deref(), Some("\x1b_Gi=9;OK\x1b\\"));
        assert!(kitty(&mut k, b"a=T,t=f,i=3;eA==", 80).1.unwrap().contains("EINVAL"));
    }

    fn b64(bytes: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in bytes.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                out.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
            }
        }
        out
    }

    fn shown(bytes: &[u8]) -> Arc<Image> {
        let s = String::from_utf8_lossy(bytes);
        let (id, _) = parse_link(s.split(';').nth(2).unwrap().split('\x1b').next().unwrap()).unwrap();
        get(id).unwrap()
    }

    #[test]
    fn kitty_from_files_and_shared_memory() {
        set_cell(8, 16);
        let mut k = Kitty::live();
        let dir = std::env::temp_dir().join(format!("nanterm-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // a plain file, read with an offset and a size; it stays
        let file = dir.join("pic.rgba");
        std::fs::write(&file, [9, 9, 255, 0, 0, 255, 7]).unwrap();
        let cmd = format!("a=T,t=f,f=32,s=1,v=1,O=2,S=4,i=1;{}", b64(file.to_str().unwrap().as_bytes()));
        let (b, r) = kitty(&mut k, cmd.as_bytes(), 80);
        assert_eq!(r.as_deref(), Some("\x1b_Gi=1;OK\x1b\\"));
        assert_eq!(shown(&b).px, vec![0xffff0000]);
        assert!(file.exists());
        // a temporary file goes once read, and needs the marker in its name
        let temp = dir.join("tty-graphics-protocol-1.rgb");
        std::fs::write(&temp, [0, 255, 0]).unwrap();
        let cmd = format!("a=T,t=t,f=24,s=1,v=1;{}", b64(temp.to_str().unwrap().as_bytes()));
        assert_eq!(shown(&kitty(&mut k, cmd.as_bytes(), 80).0).px, vec![0xff00ff00]);
        assert!(!temp.exists());
        let cmd = format!("a=T,t=t,f=24,s=1,v=1,i=2;{}", b64(file.to_str().unwrap().as_bytes()));
        assert!(kitty(&mut k, cmd.as_bytes(), 80).1.unwrap().contains("EPERM"));
        // shared memory: by name under /dev/shm, unlinked after reading
        if std::path::Path::new("/dev/shm").is_dir() {
            let name = format!("nanterm-test-{}", std::process::id());
            std::fs::write(format!("/dev/shm/{name}"), [0, 0, 255, 255]).unwrap();
            let cmd = format!("a=T,t=s,f=32,s=1,v=1,S=4;{}", b64(name.as_bytes()));
            assert_eq!(shown(&kitty(&mut k, cmd.as_bytes(), 80).0).px, vec![0xff0000ff]);
            assert!(!std::path::Path::new(&format!("/dev/shm/{name}")).exists());
        }
        // not under /proc, not relative
        for bad in ["/proc/self/environ", "relative/path"] {
            let cmd = format!("a=T,t=f,i=3;{}", b64(bad.as_bytes()));
            assert!(kitty(&mut k, cmd.as_bytes(), 80).1.unwrap().starts_with("\x1b_Gi=3;E"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kitty_image_numbers() {
        set_cell(8, 16);
        let mut k = Kitty::default();
        let r = kitty(&mut k, format!("a=T,f=32,s=1,v=1,I=42;{}", b64(&[1, 2, 3, 255])).as_bytes(), 80).1.unwrap();
        assert!(r.contains(",I=42;OK"), "{r:?}");
        // a frame for the picture by its number
        let r = kitty(&mut k, format!("a=f,f=32,s=1,v=1,c=1,I=42;{}", b64(&[4, 5, 6, 255])).as_bytes(), 80).1.unwrap();
        assert!(r.ends_with("OK\x1b\\"), "{r:?}");
        assert!(kitty(&mut k, b"a=a,s=3,I=43", 80).1.unwrap().contains("ENOENT"));
    }

    #[test]
    fn kitty_zlib() {
        set_cell(8, 16);
        let mut k = Kitty::default();
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&[1, 2, 3, 255], 6);
        let cmd = format!("a=T,f=32,s=1,v=1,o=z;{}", b64(&packed));
        assert_eq!(shown(&kitty(&mut k, cmd.as_bytes(), 80).0).px, vec![0xff010203]);
    }

    #[test]
    fn kitty_animation_frames() {
        set_cell(8, 16);
        let mut k = Kitty::default();
        // a 2x1 red picture, stored then placed
        let red = b64(&[255, 0, 0, 255, 255, 0, 0, 255]);
        assert!(kitty(&mut k, format!("a=t,f=32,s=2,v=1,i=7;{red}").as_bytes(), 80).1.unwrap().ends_with("OK\x1b\\"));
        let (b, _) = kitty(&mut k, b"a=p,i=7", 80);
        // frame 2: the first frame with its right pixel green, 100 ms
        let green = b64(&[0, 255, 0, 255]);
        let r = kitty(&mut k, format!("a=f,i=7,c=1,x=1,s=1,v=1,z=100;{green}").as_bytes(), 80).1;
        assert_eq!(r.as_deref(), Some("\x1b_Gi=7;OK\x1b\\"));
        // a frame number that is not there
        assert!(kitty(&mut k, format!("a=f,i=7,r=9,s=1,v=1;{green}").as_bytes(), 80).1.unwrap().contains("ENOENT"));
        let img = shown(&b);
        assert_eq!(img.frames.len(), 1);
        assert_eq!(img.frames[0].0, vec![0xffff0000, 0xff00ff00]);
        assert!(!img.animated());
        // run it: 40 ms of frame 1, then 100 of frame 2
        kitty(&mut k, b"a=a,i=7,s=3", 80);
        let img = shown(&b);
        assert!(img.animated());
        assert_eq!(img.frame(10).0, 0);
        assert_eq!(img.frame(50).0, 1);
        assert_eq!(img.frame(150).0, 0, "loops");
        // gaps can change; stopped shows the chosen frame
        kitty(&mut k, b"a=a,i=7,r=1,z=1000", 80);
        assert_eq!(shown(&b).frame(500).0, 0);
        kitty(&mut k, b"a=a,i=7,s=1,c=2", 80);
        assert_eq!(shown(&b).frame(0), (1, &[0xffff0000, 0xff00ff00][..]));
    }

    fn filter() -> Filter {
        Filter {
            file: File::open("/dev/null").unwrap(),
            replies: File::options().write(true).open("/dev/null").unwrap(),
            cols: Arc::new(AtomicUsize::new(80)),
            state: State::Text,
            out: VecDeque::new(),
            kitty: Kitty::default(),
            marks: Default::default(),
            mark_due: None,
        }
    }

    #[test]
    fn filter_marks_prompts_and_passes_other_oscs() {
        let mut f = filter();
        // OSC 133 goes; a color before the prompt is not its first character
        f.feed(b"\x1b]133;D;0\x07\x1b]133;A\x07\x1b[1;32m\xe2\x9d\xaf ls\x1b]133;B\x1b\\");
        let s = String::from_utf8(f.out.drain(..).collect()).unwrap();
        assert_eq!(s, format!("\x1b[1;32m\u{276f}{} ls", crate::shell::encode(0)));
        f.feed(b"\x1b]133;C\x07out\r\n\x1b]133;D;2\x07\x1b]133;A\x07$ ");
        let s = String::from_utf8(f.out.drain(..).collect()).unwrap();
        assert_eq!(s, format!("out\r\n${} ", crate::shell::encode(1)));
        assert_eq!(*f.marks.lock().unwrap(), vec![Some(2), None]);
        // titles, links and long OSC 52 pass through whole
        let other = b"\x1b]0;title\x07\x1b]8;;http://x\x1b\\a\x1b]52;c;aGVsbG8gaGVsbG8gaGVsbG8gaGVsbG8gaGVsbG8gaGVsbG8gaGVsbG8gaGVsbG8gaGVsbG8=\x07";
        f.feed(other);
        assert_eq!(f.out.drain(..).collect::<Vec<u8>>(), other.to_vec());
    }

    #[test]
    fn filter_passes_text_and_swaps_pictures() {
        set_cell(8, 16);
        let mut f = filter();
        f.feed(b"ab\x1b[1mc\x1bPq#0;2;100;0;0~\x1b\\d\x1bP1$r\x1b\\");
        let out: Vec<u8> = f.out.drain(..).collect();
        let s = String::from_utf8_lossy(&out);
        assert!(s.starts_with("ab\x1b[1mc\x1b]8;"), "{s:?}");
        assert!(s.contains(LINK));
        assert!(s.ends_with("\r\nd\x1bP1$r\x1b\\"), "other DCS kept: {s:?}");
    }
}
