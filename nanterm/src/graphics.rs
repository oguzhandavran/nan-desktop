//! Pictures in the terminal: sixel (DCS … q … ST) and the kitty graphics
//! protocol (APC G … ST). alacritty_terminal knows neither, so the pty is
//! wrapped and its output filtered before the parser sees it: a picture is
//! decoded and kept here, and in its place the terminal gets blank cells
//! carrying an OSC 8 link "nanterm-img:ID:ROW". The cells scroll and go into
//! the scrollback like text, and the renderer paints the picture over them.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite, Pty};
use polling::{Event, PollMode, Poller};

/// A decoded picture, 0xAARRGGBB.
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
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
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let out = placeholder(id, &img);
    let mut all = IMAGES.lock().unwrap();
    all.push_back((id, Arc::new(img)));
    while all.len() > KEEP {
        all.pop_front();
    }
    out
}

pub fn get(id: u32) -> Option<Arc<Image>> {
    IMAGES.lock().unwrap().iter().find(|(i, _)| *i == id).map(|(_, img)| img.clone())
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
    let mut px = Vec::with_capacity(w * h);
    for y in 0..h {
        let sy = y * img.h / h;
        for x in 0..w {
            px.push(img.px[sy * img.w + x * img.w / w]);
        }
    }
    Image { w, h, px }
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
    (w > 0 && h > 0).then_some(Image { w, h, px })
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
    Some(Image { w, h, px })
}

#[derive(Default)]
struct Kitty {
    /// a transmission split over several APCs (m=1): its keys and data so far
    partial: Option<(Vec<(u8, String)>, Vec<u8>)>,
    /// pictures sent with a=t, by their i=, to show later with a=p
    stored: Vec<(u32, Arc<Image>)>,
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
    let action = get(b'a').unwrap_or("t");
    let id = num(b'i').unwrap_or(0) as u32;
    let quiet = num(b'q').unwrap_or(0);
    let reply = |msg: &str| -> Option<String> {
        if id == 0 || quiet >= 2 || (quiet == 1 && msg == "OK") {
            None
        } else {
            Some(format!("\x1b_Gi={id};{msg}\x1b\\"))
        }
    };
    match action {
        "q" => (Vec::new(), reply("OK")),
        "d" => (Vec::new(), None),
        "p" => match k.stored.iter().find(|(i, _)| *i == id) {
            Some((_, img)) => {
                (show(fit(Image { w: img.w, h: img.h, px: img.px.clone() }, cols)), reply("OK"))
            }
            None => (Vec::new(), reply("ENOENT:no such image")),
        },
        "t" | "T" => {
            if get(b't').is_some_and(|t| t != "d") {
                return (Vec::new(), reply("EINVAL:only direct transmission"));
            }
            if get(b'o').is_some() {
                return (Vec::new(), reply("EINVAL:compression not supported"));
            }
            let img = match num(b'f').unwrap_or(32) {
                100 => png(&data),
                24 => raw(&data, num(b's').unwrap_or(0), num(b'v').unwrap_or(0), 3),
                32 => raw(&data, num(b's').unwrap_or(0), num(b'v').unwrap_or(0), 4),
                _ => None,
            };
            let Some(img) = img else { return (Vec::new(), reply("EBADPNG:cannot decode")) };
            if action == "t" {
                if id != 0 {
                    k.stored.retain(|(i, _)| *i != id);
                    k.stored.push((id, Arc::new(img)));
                    if k.stored.len() > KEEP {
                        k.stored.remove(0);
                    }
                }
                return (Vec::new(), reply("OK"));
            }
            (show(fit(img, cols)), reply("OK"))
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
        Ok(GfxPty { inner, filter: Filter { file, replies, cols, state: State::Text, out: VecDeque::new(), kitty: Kitty::default(), marks, mark_due: None } })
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
