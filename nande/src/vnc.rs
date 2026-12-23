//! A small VNC (RFB 3.3/3.7/3.8) server for `nande --headless`.
//!
//! It listens on a Unix socket only: `$XDG_RUNTIME_DIR/<display>-vnc.sock`,
//! mode 0600 inside the user's 0700 runtime directory, so only the session's
//! own user reaches it. From another machine it is reached through ssh
//! (`ssh -L 5901:/run/user/1000/wayland-1-vnc.sock host`), which does the
//! authentication; there is no TCP listener at all. The session starts
//! locked and locks again when the last viewer leaves, so a viewer still
//! needs the account password (PAM, the lock screen).
//!
//! Frames go out in Raw encoding (every viewer speaks it), as the bounding
//! box of what changed since the viewer's last frame, in the pixel format
//! the viewer asked for. Keys arrive as X keysyms, pointer events as a
//! button mask and a position; both go to the main loop over a channel.

use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// What viewers send to the compositor.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Key { keysym: u32, down: bool, client: usize },
    Pointer { x: u16, y: u16, mask: u8, client: usize },
    Connected { client: usize },
    Disconnected { client: usize },
}

/// The last frame the compositor drew: top-down rows of B, G, R, X bytes.
#[derive(Default)]
pub struct Frame {
    pub width: u16,
    pub height: u16,
    pub serial: u64,
    pub bgrx: Vec<u8>,
}

/// Shared between the compositor (writes frames) and the viewer threads.
#[derive(Default)]
pub struct Shared {
    pub frame: Mutex<Frame>,
    pub fresh: Condvar,
    pub viewers: AtomicUsize,
}

impl Shared {
    /// The screen size viewers are told before the first frame.
    pub fn new(width: u16, height: u16) -> Self {
        let s = Shared::default();
        {
            let mut f = s.frame.lock().unwrap_or_else(|e| e.into_inner());
            f.width = width;
            f.height = height;
        }
        s
    }

    pub fn publish(&self, width: u16, height: u16, bgrx: Vec<u8>) {
        let mut f = self.frame.lock().unwrap_or_else(|e| e.into_inner());
        f.width = width;
        f.height = height;
        f.bgrx = bgrx;
        f.serial += 1;
        drop(f);
        self.fresh.notify_all();
    }
}

/// Where the socket goes for a Wayland display name.
pub fn socket_path(display: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(Path::new(&dir).join(format!("{display}-vnc.sock")))
}

/// A listening socket systemd passed us (nande-vnc.socket): the first of
/// LISTEN_FDS when LISTEN_PID is us. The variables are cleared so the
/// programs NaNDE starts do not take it for theirs.
pub fn inherited() -> Option<UnixListener> {
    use std::os::fd::FromRawFd;
    let pid = std::env::var("LISTEN_PID").ok()?;
    let fds = std::env::var("LISTEN_FDS").ok()?;
    std::env::remove_var("LISTEN_PID");
    std::env::remove_var("LISTEN_FDS");
    std::env::remove_var("LISTEN_FDNAMES");
    if !activated(&pid, &fds, std::process::id()) {
        return None;
    }
    // SAFETY: systemd hands fd 3 to us alone (LISTEN_PID is our pid) and
    // nothing else in the process has taken it
    let fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(3) };
    use smithay::reexports::rustix::net::sockopt::socket_type;
    match socket_type(&fd) {
        Ok(smithay::reexports::rustix::net::SocketType::STREAM) => Some(UnixListener::from(fd)),
        _ => {
            tracing::warn!("vnc: the passed fd 3 is not a stream socket");
            std::mem::forget(fd);
            None
        }
    }
}

/// LISTEN_PID names this process and LISTEN_FDS passes at least one.
pub fn activated(pid: &str, fds: &str, me: u32) -> bool {
    pid.parse::<u32>().ok() == Some(me) && fds.parse::<u32>().is_ok_and(|n| n >= 1)
}

/// Bind the socket (0600) and accept viewers on a thread.
pub fn serve<F>(path: &Path, shared: Arc<Shared>, send: F) -> io::Result<()>
where
    F: Fn(Event) + Send + Sync + 'static,
{
    use std::os::unix::fs::PermissionsExt;
    if let Some(listener) = inherited() {
        tracing::info!("vnc: socket from systemd");
        return accept(listener, shared, send);
    }
    if path.exists() {
        // a socket nobody answers on is left over from a crash
        if UnixStream::connect(path).is_ok() {
            return Err(io::Error::new(io::ErrorKind::AddrInUse, format!("{} is in use", path.display())));
        }
        std::fs::remove_file(path)?;
    }
    // created with no permissions for others from the first moment
    let old = unsafe { libc_umask(0o177) };
    let listener = UnixListener::bind(path);
    unsafe { libc_umask(old) };
    let listener = listener?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    accept(listener, shared, send)
}

fn accept<F>(listener: UnixListener, shared: Arc<Shared>, send: F) -> io::Result<()>
where
    F: Fn(Event) + Send + Sync + 'static,
{
    let send = Arc::new(send);
    std::thread::Builder::new().name("vnc".into()).spawn(move || {
        let mut next = 0usize;
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            if !same_user(&stream) {
                tracing::warn!("vnc: refused a viewer of another user");
                continue;
            }
            next += 1;
            let (id, shared, send) = (next, shared.clone(), send.clone());
            let _ = std::thread::Builder::new().name(format!("vnc-{id}")).spawn(move || {
                shared.viewers.fetch_add(1, Ordering::SeqCst);
                send(Event::Connected { client: id });
                match viewer(stream, id, &shared, &*send) {
                    // the viewer closed the connection
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {}
                    Err(e) => tracing::info!("vnc viewer {id}: {e}"),
                    Ok(()) => {}
                }
                shared.viewers.fetch_sub(1, Ordering::SeqCst);
                send(Event::Disconnected { client: id });
            });
        }
    })?;
    Ok(())
}

extern "C" {
    #[link_name = "umask"]
    fn libc_umask(mask: u32) -> u32;
}

/// The peer runs as our user (SO_PEERCRED), on top of the 0600 socket.
fn same_user(stream: &UnixStream) -> bool {
    use smithay::reexports::rustix::net::sockopt::socket_peercred;
    use smithay::reexports::rustix::process::getuid;
    socket_peercred(stream).map(|c| c.uid == getuid()).unwrap_or(false)
}

/// The pixel layout a viewer asked for (RFB PIXEL_FORMAT).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PixelFormat {
    pub bpp: u8,
    pub depth: u8,
    pub big_endian: bool,
    pub true_color: bool,
    pub max: [u16; 3],
    pub shift: [u8; 3],
}

impl PixelFormat {
    /// What we offer: 32 bits, B G R X in memory (little endian, red at 16).
    pub const NATIVE: PixelFormat = PixelFormat { bpp: 32, depth: 24, big_endian: false, true_color: true, max: [255; 3], shift: [16, 8, 0] };

    pub fn to_bytes(self) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[0] = self.bpp;
        b[1] = self.depth;
        b[2] = self.big_endian as u8;
        b[3] = self.true_color as u8;
        for i in 0..3 {
            b[4 + 2 * i..6 + 2 * i].copy_from_slice(&self.max[i].to_be_bytes());
            b[10 + i] = self.shift[i];
        }
        b
    }

    pub fn from_bytes(b: &[u8; 16]) -> Self {
        let m = |i: usize| u16::from_be_bytes([b[4 + 2 * i], b[5 + 2 * i]]);
        PixelFormat { bpp: b[0], depth: b[1], big_endian: b[2] != 0, true_color: b[3] != 0, max: [m(0), m(1), m(2)], shift: [b[10], b[11], b[12]] }
    }

    /// Formats we can produce: true colour at 8, 16 or 32 bits.
    pub fn usable(&self) -> bool {
        self.true_color && matches!(self.bpp, 8 | 16 | 32) && self.shift.iter().all(|s| *s < 32)
    }

    /// One pixel in this format, appended to `out`.
    pub fn put(&self, r: u8, g: u8, b: u8, out: &mut Vec<u8>) {
        let c = |v: u8, i: usize| ((v as u32 * self.max[i] as u32 + 127) / 255) << self.shift[i];
        let v = c(r, 0) | c(g, 1) | c(b, 2);
        match (self.bpp, self.big_endian) {
            (8, _) => out.push(v as u8),
            (16, false) => out.extend_from_slice(&(v as u16).to_le_bytes()),
            (16, true) => out.extend_from_slice(&(v as u16).to_be_bytes()),
            (_, false) => out.extend_from_slice(&v.to_le_bytes()),
            (_, true) => out.extend_from_slice(&v.to_be_bytes()),
        }
    }
}

/// x, y, w, h of what differs between two frames of the same size.
pub fn changed(old: &[u8], new: &[u8], width: usize, height: usize) -> Option<(usize, usize, usize, usize)> {
    if old.len() != new.len() || new.len() != width * height * 4 {
        return Some((0, 0, width, height));
    }
    let row = width * 4;
    let rows: Vec<usize> = (0..height).filter(|y| old[y * row..(y + 1) * row] != new[y * row..(y + 1) * row]).collect();
    let (&top, &bottom) = (rows.first()?, rows.last()?);
    let (mut left, mut right) = (width, 0);
    for &y in &rows {
        let o = &old[y * row..(y + 1) * row];
        let n = &new[y * row..(y + 1) * row];
        if let Some(x) = (0..width).find(|x| o[x * 4..x * 4 + 4] != n[x * 4..x * 4 + 4]) {
            left = left.min(x);
        }
        if let Some(x) = (0..width).rev().find(|x| o[x * 4..x * 4 + 4] != n[x * 4..x * 4 + 4]) {
            right = right.max(x);
        }
    }
    Some((left, top, right + 1 - left, bottom + 1 - top))
}

/// One FramebufferUpdate with a single Raw rectangle.
pub fn update(frame: &[u8], width: usize, rect: (usize, usize, usize, usize), pf: &PixelFormat) -> Vec<u8> {
    let (x, y, w, h) = rect;
    let mut out = Vec::with_capacity(16 + w * h * (pf.bpp as usize / 8));
    out.extend_from_slice(&[0, 0, 0, 1]);
    for v in [x, y, w, h] {
        out.extend_from_slice(&(v as u16).to_be_bytes());
    }
    out.extend_from_slice(&0i32.to_be_bytes()); // Raw
    for row in y..y + h {
        let start = (row * width + x) * 4;
        for px in frame[start..start + w * 4].chunks_exact(4) {
            if *pf == PixelFormat::NATIVE {
                out.extend_from_slice(px);
            } else {
                pf.put(px[2], px[1], px[0], &mut out);
            }
        }
    }
    out
}

/// What a viewer wants next.
#[derive(Default)]
struct Wants {
    /// A FramebufferUpdateRequest is waiting.
    asked: bool,
    /// The whole screen, not only changes.
    full: bool,
    format: Option<PixelFormat>,
    gone: bool,
}

fn viewer(mut s: UnixStream, id: usize, shared: &Arc<Shared>, send: &(dyn Fn(Event) + Send + Sync)) -> io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(30)))?;
    let minor = handshake(&mut s)?;
    s.set_read_timeout(None)?;
    let (w, h) = {
        let f = shared.frame.lock().unwrap_or_else(|e| e.into_inner());
        (f.width, f.height)
    };
    s.write_all(&server_init(w, h, minor))?;

    let wants = Arc::new((Mutex::new(Wants { format: Some(PixelFormat::NATIVE), ..Default::default() }), Condvar::new()));
    // frames go out from a second thread while this one reads
    let writer = {
        let mut out = s.try_clone()?;
        let (wants, shared) = (wants.clone(), shared.clone());
        std::thread::spawn(move || -> io::Result<()> {
            let mut last: Vec<u8> = Vec::new();
            let mut sent = 0u64;
            loop {
                let (full, pf) = {
                    let (m, cv) = &*wants;
                    let mut wv = m.lock().unwrap_or_else(|e| e.into_inner());
                    while !wv.asked && !wv.gone {
                        wv = cv.wait(wv).unwrap_or_else(|e| e.into_inner());
                    }
                    if wv.gone {
                        return Ok(());
                    }
                    (wv.full, wv.format.unwrap_or(PixelFormat::NATIVE))
                };
                // wait for a frame newer than the last one sent (or any, for a full one)
                let f = {
                    let mut f = shared.frame.lock().unwrap_or_else(|e| e.into_inner());
                    // (an empty frame: the compositor has not drawn for viewers yet)
                    while (!full && f.serial == sent) || f.bgrx.is_empty() {
                        let (g, _) = shared.fresh.wait_timeout(f, Duration::from_millis(200)).unwrap_or_else(|e| e.into_inner());
                        f = g;
                        if wants.0.lock().map(|w| w.gone).unwrap_or(true) {
                            return Ok(());
                        }
                    }
                    sent = f.serial;
                    (f.width as usize, f.height as usize, f.bgrx.clone())
                };
                let (fw, fh, px) = f;
                if fw == 0 || fh == 0 || px.len() != fw * fh * 4 {
                    continue;
                }
                let rect = if full { Some((0, 0, fw, fh)) } else { changed(&last, &px, fw, fh) };
                let Some(rect) = rect else { continue };
                {
                    let mut wv = wants.0.lock().unwrap_or_else(|e| e.into_inner());
                    wv.asked = false;
                    wv.full = false;
                }
                out.write_all(&update(&px, fw, rect, &pf))?;
                last = px;
            }
        })
    };

    let result = read_messages(&mut s, id, &wants, send);
    {
        let (m, cv) = &*wants;
        m.lock().unwrap_or_else(|e| e.into_inner()).gone = true;
        cv.notify_all();
    }
    let _ = s.shutdown(std::net::Shutdown::Both);
    let _ = writer.join();
    result
}

/// Version and security: RFB 3.3, 3.7 or 3.8 with security type None
/// (the socket's owner check is the authentication; see the module notes).
fn handshake<S: Read + Write>(s: &mut S) -> io::Result<u8> {
    s.write_all(b"RFB 003.008\n")?;
    let mut v = [0u8; 12];
    s.read_exact(&mut v)?;
    let minor = parse_version(&v).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not an RFB viewer"))?;
    if minor >= 7 {
        s.write_all(&[1, 1])?; // one type: None
        let mut pick = [0u8; 1];
        s.read_exact(&mut pick)?;
        if pick[0] != 1 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "viewer wants a security type we do not offer"));
        }
        if minor >= 8 {
            s.write_all(&0u32.to_be_bytes())?;
        }
    } else {
        s.write_all(&1u32.to_be_bytes())?;
    }
    let mut shared_flag = [0u8; 1];
    s.read_exact(&mut shared_flag)?;
    Ok(minor)
}

/// "RFB 003.00x\n" → x, for 3.3, 3.7 and 3.8 (others are treated as 3.3, as the spec says).
pub fn parse_version(v: &[u8; 12]) -> Option<u8> {
    if &v[..4] != b"RFB " || v[7] != b'.' || v[11] != b'\n' {
        return None;
    }
    let major: u32 = std::str::from_utf8(&v[4..7]).ok()?.parse().ok()?;
    let minor: u32 = std::str::from_utf8(&v[8..11]).ok()?.parse().ok()?;
    if major != 3 {
        return None;
    }
    Some(match minor {
        8.. => 8,
        7 => 7,
        _ => 3,
    })
}

pub fn server_init(w: u16, h: u16, _minor: u8) -> Vec<u8> {
    let name = b"NaNDE";
    let mut out = Vec::new();
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(&PixelFormat::NATIVE.to_bytes());
    out.extend_from_slice(&(name.len() as u32).to_be_bytes());
    out.extend_from_slice(name);
    out
}

/// Viewer to server messages, until the viewer goes away.
fn read_messages<R: Read>(s: &mut R, id: usize, wants: &(Mutex<Wants>, Condvar), send: &(dyn Fn(Event) + Send + Sync)) -> io::Result<()> {
    loop {
        match parse_message(s)? {
            Message::SetPixelFormat(pf) => {
                if !pf.usable() {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "colour-map pixel formats are not supported"));
                }
                let mut w = wants.0.lock().unwrap_or_else(|e| e.into_inner());
                w.format = Some(pf);
                // the next frame must be whole in the new format
                w.full = true;
            }
            Message::UpdateRequest { incremental } => {
                let mut w = wants.0.lock().unwrap_or_else(|e| e.into_inner());
                w.asked = true;
                w.full |= !incremental;
                wants.1.notify_all();
            }
            Message::Key { keysym, down } => send(Event::Key { keysym, down, client: id }),
            Message::Pointer { mask, x, y } => send(Event::Pointer { x, y, mask, client: id }),
            Message::Other => {}
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Message {
    SetPixelFormat(PixelFormat),
    UpdateRequest { incremental: bool },
    Key { keysym: u32, down: bool },
    Pointer { mask: u8, x: u16, y: u16 },
    /// SetEncodings (we always send Raw) or cut text (not shared).
    Other,
}

/// The most clipboard text a viewer may send in one message.
const CUT_MAX: usize = 1 << 20;

pub fn parse_message<R: Read>(s: &mut R) -> io::Result<Message> {
    let mut t = [0u8; 1];
    s.read_exact(&mut t)?;
    let mut buf = |n: usize| -> io::Result<Vec<u8>> {
        let mut b = vec![0u8; n];
        s.read_exact(&mut b)?;
        Ok(b)
    };
    Ok(match t[0] {
        0 => {
            let b = buf(19)?;
            let pf: [u8; 16] = b[3..19].try_into().unwrap();
            Message::SetPixelFormat(PixelFormat::from_bytes(&pf))
        }
        2 => {
            let b = buf(3)?;
            let n = u16::from_be_bytes([b[1], b[2]]) as usize;
            buf(n * 4)?;
            Message::Other
        }
        3 => {
            let b = buf(9)?;
            Message::UpdateRequest { incremental: b[0] != 0 }
        }
        4 => {
            let b = buf(7)?;
            Message::Key { down: b[0] != 0, keysym: u32::from_be_bytes([b[3], b[4], b[5], b[6]]) }
        }
        5 => {
            let b = buf(5)?;
            Message::Pointer { mask: b[0], x: u16::from_be_bytes([b[1], b[2]]), y: u16::from_be_bytes([b[3], b[4]]) }
        }
        6 => {
            let b = buf(7)?;
            let n = u32::from_be_bytes([b[3], b[4], b[5], b[6]]) as usize;
            if n > CUT_MAX {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "cut text too long"));
            }
            buf(n)?;
            Message::Other
        }
        other => return Err(io::Error::new(io::ErrorKind::InvalidData, format!("unknown message type {other}"))),
    })
}

/// Pointer state from a viewer, turned into what changed.
#[derive(Debug, Default, Clone, Copy)]
pub struct Buttons(pub u8);

/// evdev codes for RFB mask bits 0, 1, 2 (left, middle, right).
pub const BUTTONS: [(u8, u32); 3] = [(1, 0x110), (2, 0x112), (4, 0x111)];

impl Buttons {
    /// Presses (true) and releases (false) between the last mask and `now`,
    /// and wheel steps (vertical, horizontal) from bits 3 to 6.
    pub fn step(&mut self, now: u8) -> (Vec<(u32, bool)>, (i32, i32)) {
        let was = self.0;
        self.0 = now;
        let mut out = Vec::new();
        for (bit, code) in BUTTONS {
            if was & bit != now & bit {
                out.push((code, now & bit != 0));
            }
        }
        // wheel "buttons" count on the press
        let pressed = now & !was;
        let v = (pressed & 16 != 0) as i32 - (pressed & 8 != 0) as i32;
        let h = (pressed & 64 != 0) as i32 - (pressed & 32 != 0) as i32;
        (out, (v, h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_activation_is_ours_only() {
        assert!(activated("42", "1", 42));
        assert!(activated("42", "2", 42));
        assert!(!activated("41", "1", 42));
        assert!(!activated("42", "0", 42));
        assert!(!activated("", "1", 42));
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version(b"RFB 003.008\n"), Some(8));
        assert_eq!(parse_version(b"RFB 003.007\n"), Some(7));
        assert_eq!(parse_version(b"RFB 003.003\n"), Some(3));
        assert_eq!(parse_version(b"RFB 003.005\n"), Some(3));
        assert_eq!(parse_version(b"RFB 004.001\n"), None);
        assert_eq!(parse_version(b"GET / HTTP/1"), None);
    }

    /// A viewer's bytes and what the server wrote, for a handshake run.
    struct Pipe {
        input: io::Cursor<Vec<u8>>,
        output: Vec<u8>,
    }
    impl Read for Pipe {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.input.read(b)
        }
    }
    impl Write for Pipe {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.output.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn handshake_38_offers_only_none_and_reports_ok() {
        let mut p = Pipe { input: io::Cursor::new([b"RFB 003.008\n".as_slice(), &[1], &[1]].concat()), output: Vec::new() };
        assert_eq!(handshake(&mut p).unwrap(), 8);
        assert_eq!(p.output, [b"RFB 003.008\n".as_slice(), &[1, 1], &[0, 0, 0, 0]].concat());
    }

    #[test]
    fn handshake_33_and_a_refused_type() {
        let mut p = Pipe { input: io::Cursor::new([b"RFB 003.003\n".as_slice(), &[0]].concat()), output: Vec::new() };
        assert_eq!(handshake(&mut p).unwrap(), 3);
        assert_eq!(&p.output[12..], &[0, 0, 0, 1]);
        // VNC password auth (2) is not offered
        let mut p = Pipe { input: io::Cursor::new([b"RFB 003.008\n".as_slice(), &[2]].concat()), output: Vec::new() };
        assert!(handshake(&mut p).is_err());
    }

    #[test]
    fn server_init_layout() {
        let b = server_init(1280, 800, 8);
        assert_eq!(&b[..4], &[5, 0, 3, 32]);
        assert_eq!(PixelFormat::from_bytes(b[4..20].try_into().unwrap()), PixelFormat::NATIVE);
        assert_eq!(&b[20..24], &[0, 0, 0, 5]);
        assert_eq!(&b[24..], b"NaNDE");
    }

    #[test]
    fn pixel_formats() {
        let mut out = Vec::new();
        PixelFormat::NATIVE.put(0x11, 0x22, 0x33, &mut out);
        assert_eq!(out, [0x33, 0x22, 0x11, 0]);
        // RGB565 big endian: white and pure red
        let rgb565 = PixelFormat { bpp: 16, depth: 16, big_endian: true, true_color: true, max: [31, 63, 31], shift: [11, 5, 0] };
        let mut out = Vec::new();
        rgb565.put(255, 255, 255, &mut out);
        rgb565.put(255, 0, 0, &mut out);
        assert_eq!(out, [0xff, 0xff, 0xf8, 0x00]);
        // BGR233
        let bgr233 = PixelFormat { bpp: 8, depth: 8, big_endian: false, true_color: true, max: [7, 7, 3], shift: [0, 3, 6] };
        let mut out = Vec::new();
        bgr233.put(0, 0, 255, &mut out);
        assert_eq!(out, [0xc0]);
        assert!(rgb565.usable());
        assert!(!PixelFormat { true_color: false, ..rgb565 }.usable());
        assert!(!PixelFormat { bpp: 24, ..rgb565 }.usable());
    }

    #[test]
    fn changed_finds_the_bounding_box() {
        let (w, h) = (8, 6);
        let old = vec![0u8; w * h * 4];
        assert_eq!(changed(&old, &old, w, h), None);
        let mut new = old.clone();
        new[(2 * w + 3) * 4] = 9;
        new[(4 * w + 5) * 4 + 1] = 9;
        assert_eq!(changed(&old, &new, w, h), Some((3, 2, 3, 3)));
        // nothing sent yet: everything
        assert_eq!(changed(&[], &new, w, h), Some((0, 0, w, h)));
    }

    #[test]
    fn update_is_one_raw_rectangle() {
        let (w, h) = (2, 2);
        let frame: Vec<u8> = (0..(w * h * 4) as u8).collect();
        let u = update(&frame, w, (1, 1, 1, 1), &PixelFormat::NATIVE);
        assert_eq!(&u[..4], &[0, 0, 0, 1]);
        assert_eq!(&u[4..12], &[0, 1, 0, 1, 0, 1, 0, 1]);
        assert_eq!(&u[12..16], &[0, 0, 0, 0]);
        assert_eq!(&u[16..], &[12, 13, 14, 15]);
    }

    #[test]
    fn messages_parse() {
        let mut c = io::Cursor::new(vec![4, 1, 0, 0, 0, 0, 0xff, 0x0d]);
        assert_eq!(parse_message(&mut c).unwrap(), Message::Key { keysym: 0xff0d, down: true });
        let mut c = io::Cursor::new(vec![5, 1, 0, 10, 0, 20]);
        assert_eq!(parse_message(&mut c).unwrap(), Message::Pointer { mask: 1, x: 10, y: 20 });
        let mut c = io::Cursor::new(vec![3, 1, 0, 0, 0, 0, 0, 10, 0, 10]);
        assert_eq!(parse_message(&mut c).unwrap(), Message::UpdateRequest { incremental: true });
        let mut c = io::Cursor::new(vec![2, 0, 0, 2, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0x21]);
        assert_eq!(parse_message(&mut c).unwrap(), Message::Other);
        // cut text past the cap closes the viewer
        let mut c = io::Cursor::new(vec![6, 0, 0, 0, 0x7f, 0xff, 0xff, 0xff]);
        assert!(parse_message(&mut c).is_err());
        let mut c = io::Cursor::new(vec![99]);
        assert!(parse_message(&mut c).is_err());
    }

    #[test]
    fn buttons_and_wheel() {
        let mut b = Buttons::default();
        assert_eq!(b.step(1), (vec![(0x110, true)], (0, 0)));
        assert_eq!(b.step(1 | 4), (vec![(0x111, true)], (0, 0)));
        assert_eq!(b.step(0), (vec![(0x110, false), (0x111, false)], (0, 0)));
        // wheel down press, then its release: one step
        assert_eq!(b.step(16), (vec![], (1, 0)));
        assert_eq!(b.step(0), (vec![], (0, 0)));
        assert_eq!(b.step(8).1, (-1, 0));
        assert_eq!(b.step(32).1, (0, -1));
    }

    #[test]
    fn the_socket_is_private_and_answers_rfb() {
        let dir = std::env::temp_dir().join(format!("nande-vnc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("v.sock");
        let shared = Arc::new(Shared::default());
        shared.publish(2, 1, vec![1, 2, 3, 0, 4, 5, 6, 0]);
        let events = Arc::new(Mutex::new(Vec::new()));
        let ev = events.clone();
        serve(&path, shared.clone(), move |e| ev.lock().unwrap().push(e)).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        // a second server on the same socket is refused while the first answers
        assert!(serve(&path, Arc::new(Shared::default()), |_| {}).is_err());

        let mut s = UnixStream::connect(&path).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut v = [0u8; 12];
        s.read_exact(&mut v).unwrap();
        assert_eq!(&v, b"RFB 003.008\n");
        s.write_all(b"RFB 003.008\n").unwrap();
        let mut types = [0u8; 2];
        s.read_exact(&mut types).unwrap();
        assert_eq!(types, [1, 1]);
        s.write_all(&[1]).unwrap();
        let mut ok = [0u8; 4];
        s.read_exact(&mut ok).unwrap();
        assert_eq!(ok, [0; 4]);
        s.write_all(&[1]).unwrap();
        let mut init = vec![0u8; 24 + 5];
        s.read_exact(&mut init).unwrap();
        assert_eq!(&init[..4], &[0, 2, 0, 1]);
        // a full update request gets the frame
        s.write_all(&[3, 0, 0, 0, 0, 0, 0, 2, 0, 1]).unwrap();
        let mut upd = vec![0u8; 16 + 8];
        s.read_exact(&mut upd).unwrap();
        assert_eq!(&upd[16..], &[1, 2, 3, 0, 4, 5, 6, 0]);
        // a key reaches the compositor side
        s.write_all(&[4, 1, 0, 0, 0, 0, 0, 0x61]).unwrap();
        for _ in 0..50 {
            if events.lock().unwrap().iter().any(|e| matches!(e, Event::Key { keysym: 0x61, down: true, .. })) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(events.lock().unwrap().iter().any(|e| matches!(e, Event::Key { keysym: 0x61, .. })));
        drop(s);
        for _ in 0..50 {
            if events.lock().unwrap().iter().any(|e| matches!(e, Event::Disconnected { .. })) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(events.lock().unwrap().iter().any(|e| matches!(e, Event::Disconnected { .. })));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
