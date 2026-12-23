//! nanterm: NaN desktop's terminal. A Wayland window that draws
//! alacritty_terminal's grid with the desktop's font and palette.

mod boxes;
mod config;
mod font;
#[cfg(any(test, fuzzing))]
mod fuzz;
mod gpu;
mod graphics;
mod keys;
mod panes;
mod shell;

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop as PtyLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Config, Osc52, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};

use panes::{neighbour, Divider, Node, Rect};

use smithay_client_toolkit::reexports::calloop::channel::{channel, Event as ChannelEvent, Sender};
use smithay_client_toolkit::reexports::calloop::{EventLoop, LoopHandle};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface};
use smithay_client_toolkit::reexports::client::{Connection, QueueHandle};
use smithay_client_toolkit::reexports::protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1};
use smithay_client_toolkit::reexports::protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
    wp_fractional_scale_v1::{self, WpFractionalScaleV1},
};
use smithay_client_toolkit::reexports::protocols::wp::viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_compositor, delegate_keyboard, delegate_output, delegate_pointer, delegate_registry, delegate_seat,
    delegate_shm, delegate_xdg_shell, delegate_xdg_window,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers},
        pointer::{cursor_shape::CursorShapeManager, PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        xdg::{
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
            XdgShell,
        },
        WaylandSurface,
    },
    shm::{
        slot::{Buffer, SlotPool},
        Shm, ShmHandler,
    },
};

const PAD: i32 = 6;
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

// ── palette: NaNDE's colors, with real hues for the ANSI slots ──

struct Palette {
    fg: u32,
    bg: u32,
    cursor: u32,
    selection: u32,
    ansi: [u32; 16],
}

const DARK_ANSI: [u32; 16] = [
    0x2f553b, 0xff6b6b, 0x5fc97e, 0xe8d86a, 0x6ab0f3, 0xc792ea, 0x56d4c4, 0xc8d3cb, // normal
    0x6f9a7d, 0xff8f8f, 0x33dd66, 0xffa657, 0x9ccfff, 0xe0a8ff, 0x9fe0e0, 0xe8f0ea, // bright
];
/// For light backgrounds: darker hues that read on paper.
const LIGHT_ANSI: [u32; 16] = [
    0x1b2a20, 0xc0392b, 0x2e7d4f, 0x8a6d00, 0x1f5fa8, 0x8e44ad, 0x16828a, 0x9fb3a5, // normal
    0x4f6b58, 0xe74c3c, 0x1f8a43, 0xb85c00, 0x2f7fd8, 0xa55cc6, 0x1fa0a8, 0x2b3a30, // bright
];

/// NaNDE's palette, from NANDE_PALETTE ("bg=#000000 text=#e8f0ea ...") when it set one.
fn palette() -> Palette {
    let env = std::env::var("NANDE_PALETTE").unwrap_or_default();
    let get = |role: &str, default: u32| {
        env.split_whitespace()
            .find_map(|kv| kv.strip_prefix(role)?.strip_prefix('='))
            .and_then(|v| u32::from_str_radix(v.trim_start_matches('#'), 16).ok())
            .unwrap_or(default)
    };
    let bg = get("bg", 0x000000);
    let luma = ((bg >> 16 & 0xff) * 3 + (bg >> 8 & 0xff) * 6 + (bg & 0xff)) / 10;
    let mut ansi = if luma > 128 { LIGHT_ANSI } else { DARK_ANSI };
    // the theme's own accent and text stand in for bright green and white
    ansi[10] = get("accent", ansi[10]);
    ansi[if luma > 128 { 0 } else { 15 }] = get("text", ansi[15]);
    let mut p = Palette { fg: get("text", 0xe8f0ea), bg, cursor: get("accent", 0x33dd66), selection: get("line", 0x1d3a27), ansi };
    // nanterm's own config.toml has the last word
    let c = &config::get().colors;
    let pick = |s: &Option<String>, d: u32| s.as_deref().and_then(config::color).unwrap_or(d);
    p.fg = pick(&c.foreground, p.fg);
    p.bg = pick(&c.background, p.bg);
    p.cursor = pick(&c.cursor, p.cursor);
    p.selection = pick(&c.selection, p.selection);
    for (slot, s) in p.ansi.iter_mut().zip(&c.palette) {
        *slot = config::color(s).unwrap_or(*slot);
    }
    p
}

static PALETTE: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();

fn pal() -> &'static Palette {
    PALETTE.get_or_init(palette)
}

fn pack(c: Rgb) -> u32 {
    (c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32
}

fn unpack(c: u32) -> Rgb {
    Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 }
}

/// The xterm 256-color table.
fn indexed(i: u8) -> u32 {
    match i {
        0..=15 => pal().ansi[i as usize],
        16..=231 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v as u32 };
            level(i / 36) << 16 | level((i / 6) % 6) << 8 | level(i % 6)
        }
        _ => {
            let v = 8 + 10 * (i as u32 - 232);
            v << 16 | v << 8 | v
        }
    }
}

fn named_default(n: NamedColor) -> u32 {
    let i = n as usize;
    if i < 16 {
        return pal().ansi[i];
    }
    match n {
        NamedColor::Foreground | NamedColor::BrightForeground => pal().fg,
        NamedColor::Background => pal().bg,
        NamedColor::Cursor => pal().cursor,
        NamedColor::DimForeground => dim(pal().fg),
        // DimBlack..DimWhite
        _ => {
            let base = i.saturating_sub(NamedColor::DimBlack as usize).min(7);
            dim(pal().ansi[base])
        }
    }
}

fn dim(c: u32) -> u32 {
    let f = |s: u32| ((c >> s & 0xff) * 2 / 3) << s;
    f(16) | f(8) | f(0)
}

fn blend(bg: u32, fg: u32, a: u8) -> u32 {
    if a == 255 {
        return fg;
    }
    let a = a as u32;
    let mix = |s: u32| (((fg >> s & 0xff) * a + (bg >> s & 0xff) * (255 - a)) / 255) << s;
    mix(16) | mix(8) | mix(0)
}

// ── the terminal side ──

/// Events from a pane's terminal thread carry the pane's id.
#[derive(Clone)]
struct Proxy {
    id: usize,
    tx: Sender<(usize, TermEvent)>,
}

impl EventListener for Proxy {
    fn send_event(&self, event: TermEvent) {
        let _ = self.tx.send((self.id, event));
    }
}

struct Size {
    cols: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// What one cell looks like on screen; redrawn only when it changes.
#[derive(Clone, Copy, PartialEq)]
struct Look {
    c: char,
    fg: u32,
    bg: u32,
    /// bit 0 underline, 1 strikeout, 2 wide, 3 cursor beam, 4 cursor underline, 5 hollow cursor
    deco: u8,
    /// a picture's piece drawn over the cell: id << 32 | row << 16 | column, 0 for none
    img: u64,
    /// ligature code from font::Font::shape (filled in by draw)
    lig: u32,
    /// the picture's animation frame up now
    frame: u16,
}

fn blank() -> Look {
    Look { c: ' ', fg: pal().fg, bg: pal().bg, deco: 0, img: 0, lig: 0, frame: 0 }
}

/// One shell: its terminal, its pty, and where it sits in the window.
struct Pane {
    term: Arc<FairMutex<Term<Proxy>>>,
    pty: Option<EventLoopSender>,
    shell_pid: Option<u32>,
    title: String,
    rect: Rect,
    /// columns, for the picture filter to fit pictures in
    cols: Arc<std::sync::atomic::AtomicUsize>,
    /// shell integration: each command's exit code
    marks: shell::Marks,
}

impl Pane {
    fn window_size(&self, font: &font::Font) -> WindowSize {
        WindowSize {
            num_lines: self.rect.lines as u16,
            num_cols: self.rect.cols as u16,
            cell_width: font.cell_w as u16,
            cell_height: font.cell_h as u16,
        }
    }

    fn cwd(&self) -> Option<std::path::PathBuf> {
        self.shell_pid.and_then(|p| std::fs::read_link(format!("/proc/{p}/cwd")).ok())
    }

    /// A program the shell is running (its name), if any: closing would end it.
    fn running(&self) -> Option<String> {
        let pid = self.shell_pid?;
        let kids = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).ok()?;
        let kid = kids.split_whitespace().next()?;
        let name = std::fs::read_to_string(format!("/proc/{kid}/comm")).ok()?;
        Some(name.trim().to_string())
    }
}

struct Tab {
    root: Node,
    focus: usize,
}

struct App {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    shm: Shm,
    pool: SlotPool,
    buffer: Option<Buffer>,
    window: Window,
    qh: QueueHandle<App>,
    cursor_shapes: Option<CursorShapeManager>,
    /// xdg-system-bell: a bell while unfocused tells the compositor
    bell: Option<smithay_client_toolkit::reexports::protocols::xdg::system_bell::v1::client::xdg_system_bell_v1::XdgSystemBellV1>,
    shape_device: Option<WpCursorShapeDeviceV1>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,

    font: font::Font,
    panes: HashMap<usize, Pane>,
    next_pane: usize,
    tabs: Vec<Tab>,
    tab: usize,
    /// the active tab's dividers and the tab bar's buttons, from the last layout
    dividers: Vec<Divider>,
    tab_hits: Vec<(usize, usize, usize)>,
    events: Sender<(usize, TermEvent)>,
    /// The first shell starts once the window has its size, so it sees the real one.
    first: Option<tty::Options>,
    title: String,
    mods: Modifiers,

    /// the buffer's size in pixels: the window's size times `scale`
    width: i32,
    height: i32,
    /// the window's size as the compositor sees it
    logical: (i32, i32),
    /// the screen's scale (1.25, 1.5, 2...): drawn at that size, shown
    /// through the viewport at the window's size, so text stays sharp
    scale: f64,
    /// the font size asked for, before the scale
    font_px: f32,
    viewport: Option<WpViewport>,
    /// kept alive: it brings the scale
    _fractional: Option<WpFractionalScaleV1>,
    /// the window's grid
    cols: usize,
    lines: usize,
    pixels: Vec<u32>,
    shown: Vec<Look>,
    configured: bool,
    dirty: bool,
    frame_pending: bool,
    exit: bool,

    pointer_at: (f64, f64),
    pressed: Option<u32>,
    selecting: bool,
    last_click: Option<(Instant, Point, u8)>,
    scroll_acc: f64,
    focused: bool,
    /// Searching the focused pane's scrollback (ctrl+shift+f).
    search: Option<Search>,
    /// Closing panes with programs running waits for a second request:
    /// the panes, and the line shown meanwhile.
    confirm: Option<(Vec<usize>, String)>,
    /// restore_tabs is on and nothing else was asked for (-d, -e)
    restore: bool,
    /// a moving kitty picture was on screen at the last draw
    animating: std::cell::Cell<bool>,
    /// drawing with EGL/GLES 2; None draws in software into `pixels`
    gpu: Option<gpu::Gpu>,
    /// NANTERM_FRAME_STATS: frames drawn, their total and longest time,
    /// and the total of the painting part (after the grid is read)
    stats: Option<(u32, Duration, Duration, Duration)>,
}

struct Search {
    text: String,
    origin: Point,
    current: Option<alacritty_terminal::term::search::Match>,
}

/// Plain text to a regex: special characters escaped; smart case.
fn search_regex(text: &str) -> String {
    let mut out = String::new();
    if !text.chars().any(char::is_uppercase) {
        out.push_str("(?i)");
    }
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

impl App {
    // ── panes and tabs ──

    fn focus_id(&self) -> usize {
        self.tabs.get(self.tab).map(|t| t.focus).unwrap_or(usize::MAX)
    }

    /// The focused pane. There is always one while the window is open.
    fn cur(&self) -> &Pane {
        &self.panes[&self.focus_id()]
    }

    fn term(&self) -> Arc<FairMutex<Term<Proxy>>> {
        self.cur().term.clone()
    }

    fn send(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        self.send_to(self.focus_id(), bytes);
    }

    fn send_to(&self, id: usize, bytes: impl Into<Cow<'static, [u8]>>) {
        if let Some(p) = self.panes.get(&id).and_then(|p| p.pty.as_ref()) {
            let _ = p.send(Msg::Input(bytes.into()));
        }
    }

    /// A new pane with a shell (or `opts`' command) started in `dir`.
    fn new_pane(&mut self, opts: Option<tty::Options>, dir: Option<std::path::PathBuf>, rect: Rect) -> Option<usize> {
        let id = self.next_pane;
        self.next_pane += 1;
        let proxy = Proxy { id, tx: self.events.clone() };
        // OSC 52: programs may always copy; reading the clipboard only when allowed
        let osc52 = if config::get().clipboard_read { Osc52::CopyPaste } else { Osc52::OnlyCopy };
        let config = Config { scrolling_history: config::get().history.unwrap_or(10_000).min(200_000), osc52, ..Config::default() };
        let size = Size { cols: rect.cols.max(2), lines: rect.lines.max(1) };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, proxy.clone())));
        let mut opts = opts.unwrap_or_else(|| tty::Options {
            shell: config::get().shell.as_deref().map(|s| tty::Shell::new(config::expand(s), Vec::new())),
            working_directory: None,
            drain_on_exit: true,
            env: HashMap::new(),
        });
        if dir.is_some() {
            opts.working_directory = dir;
        }
        let cols = Arc::new(std::sync::atomic::AtomicUsize::new(size.cols));
        let marks = shell::Marks::default();
        let mut pane = Pane { term: term.clone(), pty: None, shell_pid: None, title: "nanterm".into(), rect, cols: cols.clone(), marks: marks.clone() };
        let pty = match tty::new(&opts, pane.window_size(&self.font), 0) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("nanterm: cannot start the shell: {e}");
                return None;
            }
        };
        pane.shell_pid = Some(pty.child().id());
        let pty = match graphics::GfxPty::new(pty, cols, marks) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("nanterm: pty: {e}");
                return None;
            }
        };
        let pty_loop = PtyLoop::new(term, proxy, pty, true, false).expect("pty loop");
        pane.pty = Some(pty_loop.channel());
        pty_loop.spawn();
        self.panes.insert(id, pane);
        Some(id)
    }

    /// The area the active tab's panes share: below the tab bar, if any.
    fn pane_area(&self) -> Rect {
        let top = usize::from(self.tabs.len() > 1);
        Rect { col: 0, row: top, cols: self.cols, lines: self.lines.saturating_sub(top).max(1) }
    }

    /// Lay the active tab out; terminals whose size changed are told.
    fn relayout(&mut self) {
        let Some(tab) = self.tabs.get(self.tab) else { return };
        let (mut rects, mut dividers) = (Vec::new(), Vec::new());
        tab.root.place(self.pane_area(), &mut rects, &mut dividers);
        self.dividers = dividers;
        for (id, r) in rects {
            let font = &self.font;
            let Some(p) = self.panes.get_mut(&id) else { continue };
            if p.rect != r || p.term.lock().columns() != r.cols {
                p.rect = r;
                p.term.lock().resize(Size { cols: r.cols.max(2), lines: r.lines.max(1) });
                p.cols.store(r.cols.max(2), std::sync::atomic::Ordering::Relaxed);
                if let Some(pty) = &p.pty {
                    let _ = pty.send(Msg::Resize(p.window_size(font)));
                }
            }
        }
        self.shown.clear();
        self.update_title();
        self.dirty = true;
    }

    fn tab_rects(&self) -> Vec<(usize, Rect)> {
        let mut rects = Vec::new();
        if let Some(tab) = self.tabs.get(self.tab) {
            tab.root.place(self.pane_area(), &mut rects, &mut Vec::new());
        }
        rects
    }

    /// Run `f`, then tell programs that asked which pane lost and gained focus.
    fn moving_focus(&mut self, f: impl FnOnce(&mut Self)) {
        let before = self.focus_id();
        f(self);
        let after = self.focus_id();
        if before == after {
            return;
        }
        self.search = None;
        for (id, on) in [(before, false), (after, true)] {
            let Some(p) = self.panes.get(&id) else { continue };
            let report = {
                let mut t = p.term.lock();
                t.is_focused = on && self.focused;
                if !on {
                    t.selection = None;
                }
                t.mode().contains(TermMode::FOCUS_IN_OUT)
            };
            if report && self.focused {
                self.send_to(id, if on { &b"\x1b[I"[..] } else { &b"\x1b[O"[..] });
            }
        }
        self.relayout();
        self.request_redraw();
    }

    fn update_title(&mut self) {
        let t = self.panes.get(&self.focus_id()).map(|p| p.title.clone()).unwrap_or_default();
        let t = if self.tabs.len() > 1 { format!("[{}/{}] {t}", self.tab + 1, self.tabs.len()) } else { t };
        if t != self.title {
            self.window.set_title(t.clone());
            self.title = t;
        }
    }

    fn new_tab(&mut self) {
        let dir = self.cur().cwd();
        let was_single = self.tabs.len() == 1;
        // the tab bar appears with the second tab
        let area = Rect { row: 1, lines: self.lines.saturating_sub(1).max(1), ..self.pane_area() };
        let Some(id) = self.new_pane(None, dir, area) else { return };
        self.moving_focus(|app| {
            app.tabs.push(Tab { root: Node::Leaf(id), focus: id });
            app.tab = app.tabs.len() - 1;
        });
        if was_single {
            self.relayout();
        }
    }

    fn split(&mut self, side: bool) {
        let at = self.focus_id();
        let dir = self.cur().cwd();
        let r = self.cur().rect;
        let half = if side {
            Rect { cols: (r.cols / 2).max(2), ..r }
        } else {
            Rect { lines: (r.lines / 2).max(1), ..r }
        };
        let Some(id) = self.new_pane(None, dir, half) else { return };
        self.moving_focus(|app| {
            let tab = &mut app.tabs[app.tab];
            tab.root.split(at, id, side);
            tab.focus = id;
        });
    }

    /// Close panes the user asked to close. A program still running in one
    /// (a build, ssh, an editor) asks first: the same request again closes.
    fn request_close(&mut self, ids: Vec<usize>, again: &str) {
        let busy: Vec<String> = ids.iter().filter_map(|id| self.panes.get(id)?.running()).collect();
        let confirmed = self.confirm.as_ref().is_some_and(|(c, _)| *c == ids);
        if busy.is_empty() || confirmed {
            self.confirm = None;
            for id in ids {
                self.close_pane(id);
            }
            return;
        }
        let what = if busy.len() == 1 { busy[0].clone() } else { format!("{} programs", busy.len()) };
        self.confirm = Some((ids, format!(" {what} running: {again} again closes, other keys keep it ")));
        self.request_redraw();
    }

    /// A pane is gone (its shell exited, or ctrl+shift+w): its sibling or
    /// the next tab takes over; the last one closes the window.
    fn close_pane(&mut self, id: usize) {
        let Some(pane) = self.panes.remove(&id) else { return };
        if let Some(p) = &pane.pty {
            let _ = p.send(Msg::Shutdown);
        }
        let Some(ti) = self.tabs.iter().position(|t| t.root.contains(id)) else { return };
        let tab = self.tabs.remove(ti);
        let focus = tab.focus;
        match tab.root.remove(id) {
            Some(root) => {
                let focus = if focus == id || !root.contains(focus) { root.first() } else { focus };
                self.tabs.insert(ti, Tab { root, focus });
            }
            None => {
                if self.tab > ti || self.tab >= self.tabs.len() {
                    self.tab = self.tab.saturating_sub(1);
                }
            }
        }
        if self.tabs.is_empty() {
            self.exit = true;
            return;
        }
        self.search = None;
        if let Some(p) = self.panes.get(&self.focus_id()) {
            p.term.lock().is_focused = self.focused;
        }
        self.relayout();
        self.request_redraw();
    }

    fn go_tab(&mut self, i: usize) {
        if i < self.tabs.len() && i != self.tab {
            self.moving_focus(|app| app.tab = i);
        }
    }

    fn step_tab(&mut self, by: isize) {
        let n = self.tabs.len() as isize;
        if n > 1 {
            self.go_tab((self.tab as isize + by).rem_euclid(n) as usize);
        }
    }

    fn focus_dir(&mut self, dx: i32, dy: i32) {
        let rects = self.tab_rects();
        if let Some(id) = neighbour(&rects, self.focus_id(), dx, dy) {
            self.moving_focus(|app| app.tabs[app.tab].focus = id);
        }
    }

    fn grow(&mut self, dx: i32, dy: i32) {
        let id = self.focus_id();
        let side = dx != 0;
        let by = 0.05 * (dx + dy) as f32;
        if self.tabs[self.tab].root.grow(id, side, by) {
            self.relayout();
            self.request_redraw();
        }
    }

    /// Window pixels to a grid of cells; lay the panes out again.
    /// The padding around the grid, in buffer pixels.
    fn pad(&self) -> i32 {
        (PAD as f64 * self.scale).round() as i32
    }

    /// The window got a new size (in the compositor's units).
    fn resize(&mut self, w: i32, h: i32) {
        self.logical = (w.max(1), h.max(1));
        self.width = (self.logical.0 as f64 * self.scale).round() as i32;
        self.height = (self.logical.1 as f64 * self.scale).round() as i32;
        let surface = self.window.wl_surface();
        match &self.viewport {
            Some(v) => v.set_destination(self.logical.0, self.logical.1),
            // whole scales only, without a viewport
            None => surface.set_buffer_scale(self.scale.round().max(1.0) as i32),
        }
        let pad = self.pad();
        self.cols = (((self.width - 2 * pad) / self.font.cell_w).max(2)) as usize;
        self.lines = (((self.height - 2 * pad) / self.font.cell_h).max(1)) as usize;
        match &mut self.gpu {
            Some(g) => {
                g.resize(self.width, self.height);
                self.pixels = Vec::new();
            }
            None => self.pixels = vec![pal().bg; (self.width * self.height) as usize],
        }
        self.buffer = None;
        self.relayout();
        self.dirty = true;
    }

    /// The font at `px` (before the scale).
    fn set_font(&mut self, px: f32) {
        match font::Font::load(px * self.scale as f32) {
            Ok(f) => {
                self.font = f;
                self.font_px = px;
                if let Some(g) = &mut self.gpu {
                    g.clear_atlas();
                }
                self.resize(self.logical.0, self.logical.1);
            }
            Err(e) => eprintln!("nanterm: {e}"),
        }
    }

    /// The compositor told the screen's scale: draw at it.
    fn set_scale(&mut self, scale: f64) {
        let scale = scale.clamp(0.5, 8.0);
        if (scale - self.scale).abs() < 1e-3 {
            return;
        }
        self.scale = scale;
        if self.configured {
            self.set_font(self.font_px);
            self.request_redraw();
        } else if let Ok(f) = font::Font::load(self.font_px * scale as f32) {
            self.font = f;
        }
    }

    fn color(&self, c: Color, colors: &Colors) -> u32 {
        match c {
            Color::Spec(rgb) => pack(rgb),
            Color::Indexed(i) => colors[i as usize].map(pack).unwrap_or_else(|| indexed(i)),
            Color::Named(n) => colors[n].map(pack).unwrap_or_else(|| named_default(n)),
        }
    }

    /// The whole window as Looks: tab bar, dividers, every pane.
    fn looks(&mut self) -> Vec<Look> {
        let mut out = vec![blank(); self.cols * self.lines];
        let line_color = pal().ansi[8];
        if self.tabs.len() > 1 {
            self.tab_bar(&mut out);
        }
        for d in &self.dividers {
            for k in 0..d.len {
                let (col, row) = if d.down { (d.col, d.row + k) } else { (d.col + k, d.row) };
                if col < self.cols && row < self.lines {
                    out[row * self.cols + col] = Look { c: if d.down { '│' } else { '─' }, fg: line_color, bg: pal().bg, deco: 0, img: 0, lig: 0, frame: 0 };
                }
            }
        }
        let focus = self.focus_id();
        let mut ids = Vec::new();
        if let Some(t) = self.tabs.get(self.tab) {
            t.root.leaves(&mut ids);
        }
        for id in ids {
            if let Some(p) = self.panes.get(&id) {
                self.pane_looks(p, id == focus, &mut out);
            }
        }
        out
    }

    fn tab_bar(&mut self, out: &mut [Look]) {
        self.tab_hits.clear();
        for c in out.iter_mut().take(self.cols) {
            *c = Look { c: ' ', fg: pal().fg, bg: pal().selection, deco: 0, img: 0, lig: 0, frame: 0 };
        }
        let mut x = 0;
        for (i, t) in self.tabs.iter().enumerate() {
            let title = self.panes.get(&t.focus).map(|p| p.title.as_str()).unwrap_or("");
            let title: String = title.chars().take(24).collect();
            let label = format!(" {} {title} ", i + 1);
            let active = i == self.tab;
            let (fg, bg) = if active { (pal().bg, pal().cursor) } else { (pal().fg, pal().selection) };
            let start = x;
            for c in label.chars() {
                if x >= self.cols {
                    break;
                }
                out[x] = Look { c, fg, bg, deco: 0, img: 0, lig: 0, frame: 0 };
                x += 1;
            }
            self.tab_hits.push((start, x, i));
            if x < self.cols {
                x += 1;
            }
        }
    }

    /// One pane's grid, written at its place in the window.
    fn pane_looks(&self, p: &Pane, focused: bool, out: &mut [Look]) {
        let r = p.rect;
        let term = p.term.lock();
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let sel = content.selection;
        let colors = content.colors;
        let at = |row: usize, col: usize| (r.row + row) * self.cols + r.col + col;
        let fits = |row: usize, col: usize| row < r.lines && col < r.cols && r.row + row < self.lines && r.col + col < self.cols;
        let mut runs: HashMap<(usize, u32, u16), usize> = HashMap::new();
        let mut frames: HashMap<u32, (u16, bool)> = HashMap::new();
        let now = graphics::now_ms();
        let mut animating = false;
        // rows holding a prompt mark, and its command's number
        let mut prompts: Vec<(usize, usize)> = Vec::new();
        for ic in content.display_iter {
            let row = ic.point.line.0 + offset;
            let col = ic.point.column.0;
            if row < 0 || !fits(row as usize, col) {
                continue;
            }
            let row = row as usize;
            let cell = ic.cell;
            if let Some(n) = cell.zerowidth().and_then(shell::decode) {
                prompts.push((row, n));
            }
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                out[at(row, col)] = Look { c: ' ', fg: pal().fg, bg: u32::MAX, deco: 0, img: 0, lig: 0, frame: 0 };
                continue;
            }
            // bold brightens the eight base colors, dim darkens
            let mut fgc = cell.fg;
            if let Color::Named(n) = fgc {
                if cell.flags.contains(Flags::BOLD) && (n as usize) < 8 {
                    fgc = Color::Named(n.to_bright());
                } else if cell.flags.contains(Flags::DIM) {
                    fgc = Color::Named(n.to_dim());
                }
            }
            let mut fg = self.color(fgc, colors);
            let mut bg = self.color(cell.bg, colors);
            if cell.flags.contains(Flags::DIM) && !matches!(fgc, Color::Named(_)) {
                fg = dim(fg);
            }
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.flags.contains(Flags::HIDDEN) {
                fg = bg;
            }
            if sel.is_some_and(|s| s.contains(ic.point)) {
                bg = pal().selection;
                if fg == bg {
                    fg = pal().fg;
                }
            }
            let mut deco = 0;
            let link = cell.hyperlink();
            let picture = link.as_ref().and_then(|l| graphics::parse_link(l.uri()));
            let mut img = 0;
            let mut frame = 0;
            if let Some((id, prow)) = picture {
                // the column within the picture: from where its run starts on this row
                let start = *runs.entry((row, id, prow)).or_insert(col);
                img = (id as u64) << 32 | (prow as u64) << 16 | (col - start) as u64;
                let (f, moving) = *frames.entry(id).or_insert_with(|| {
                    graphics::get(id).map(|i| (i.frame(now).0 as u16, i.animated())).unwrap_or((0, false))
                });
                frame = f;
                animating |= moving;
            }
            // OSC 8 links are underlined, as in other terminals
            if cell.flags.intersects(Flags::ALL_UNDERLINES) || (link.is_some() && picture.is_none()) {
                deco |= 1;
            }
            if cell.flags.contains(Flags::STRIKEOUT) {
                deco |= 2;
            }
            // a wide character on the pane's last column would spill over its edge
            if cell.flags.contains(Flags::WIDE_CHAR) && col + 1 < r.cols {
                deco |= 4;
            }
            out[at(row, col)] = Look { c: cell.c, fg, bg, deco, img, lig: 0, frame };
        }
        if animating {
            self.animating.set(true);
        }
        // each finished command's exit code at the right end of its prompt row
        if !content.mode.contains(TermMode::ALT_SCREEN) && !prompts.is_empty() {
            let marks = p.marks.lock().unwrap();
            for (row, n) in prompts {
                let Some(Some(code)) = marks.get(n) else { continue };
                let (text, fg) = if *code == 0 { ("✓".to_string(), pal().ansi[2]) } else { (format!("✗ {code}"), pal().ansi[1]) };
                let len = text.chars().count();
                if r.cols < len + 2 {
                    continue;
                }
                let start = r.cols - len - 1;
                // only over empty cells: never hide what the prompt shows
                let free = (start - 1..r.cols).all(|c| fits(row, c) && out[at(row, c)].c == ' ' && out[at(row, c)].img == 0);
                if free {
                    for (k, c) in text.chars().enumerate() {
                        let l = &mut out[at(row, start + k)];
                        l.c = c;
                        l.fg = fg;
                    }
                }
            }
        }
        // the cursor: solid in the focused pane, hollow elsewhere
        let cur = content.cursor;
        let row = cur.point.line.0 + offset;
        if content.mode.contains(TermMode::SHOW_CURSOR) && row >= 0 && fits(row as usize, cur.point.column.0) {
            let l = &mut out[at(row as usize, cur.point.column.0)];
            let ccolor = colors[NamedColor::Cursor].map(pack).unwrap_or(pal().cursor);
            match cur.shape {
                CursorShape::Block if self.focused && focused => {
                    l.bg = ccolor;
                    l.fg = pal().bg;
                }
                CursorShape::Block | CursorShape::HollowBlock => l.deco |= 32,
                CursorShape::Beam => l.deco |= 8,
                CursorShape::Underline => l.deco |= 16,
                CursorShape::Hidden => {}
            }
        }
        // a close waiting for confirmation, over the pane's last row
        if let (Some((_, text)), true) = (&self.confirm, focused) {
            let row = r.lines - 1;
            let line: Vec<char> = text.chars().collect();
            for col in 0..r.cols {
                if !fits(row, col) {
                    break;
                }
                let c = line.get(col).copied().unwrap_or(' ');
                out[at(row, col)] = Look { c, fg: pal().bg, bg: pal().ansi[3], deco: 0, img: 0, lig: 0, frame: 0 };
            }
        }
        // the search line over the pane's last row
        if let (Some(s), true) = (&self.search, focused) {
            let row = r.lines - 1;
            let found = match (&s.current, s.text.is_empty()) {
                (_, true) => String::new(),
                (Some(_), false) => "   enter older  shift+enter newer  esc done".to_string(),
                (None, false) => "   no match".to_string(),
            };
            let line: Vec<char> = format!(" search: {}_{found}", s.text).chars().collect();
            for col in 0..r.cols {
                if !fits(row, col) {
                    break;
                }
                let c = line.get(col).copied().unwrap_or(' ');
                let accent = col >= 9 && col < 9 + s.text.chars().count() + 1;
                out[at(row, col)] = Look { c, fg: if accent { pal().cursor } else { pal().fg }, bg: pal().selection, deco: 0, img: 0, lig: 0, frame: 0 };
            }
        }
    }

    /// Find the search text from `from`, older (up) or newer (down); select and show it.
    fn search_step(&mut self, older: bool, restart: bool) {
        let term = self.term();
        let Some(s) = self.search.as_mut() else { return };
        if s.text.is_empty() {
            s.current = None;
            term.lock().selection = None;
            return;
        }
        let Ok(mut re) = alacritty_terminal::term::search::RegexSearch::new(&search_regex(&s.text)) else { return };
        let mut term = term.lock();
        use alacritty_terminal::index::Direction;
        let from = match (&s.current, restart) {
            (Some(m), false) if older => *m.start(),
            (Some(m), false) => *m.end(),
            _ => s.origin,
        };
        // step off the current match so the next one is found
        let from = if s.current.is_some() && !restart {
            if older {
                from.sub(&*term, alacritty_terminal::index::Boundary::None, 1)
            } else {
                from.add(&*term, alacritty_terminal::index::Boundary::None, 1)
            }
        } else {
            from
        };
        let dir = if older { Direction::Left } else { Direction::Right };
        let found = term.search_next(&mut re, from, dir, Side::Left, None);
        if let Some(m) = &found {
            term.scroll_to_point(*m.start());
            let mut sel = Selection::new(SelectionType::Simple, *m.start(), Side::Left);
            sel.update(*m.end(), Side::Right);
            term.selection = Some(sel);
        }
        drop(term);
        if let Some(s) = self.search.as_mut() {
            if found.is_some() || restart {
                s.current = found;
            }
        }
    }

    fn search_key(&mut self, ev: &KeyEvent) {
        let Some(s) = self.search.as_mut() else { return };
        match ev.keysym {
            Keysym::Escape => {
                self.search = None;
                self.term().lock().selection = None;
                self.scroll_to_bottom();
            }
            Keysym::Return | Keysym::KP_Enter => {
                let older = !self.mods.shift;
                self.search_step(older, false);
            }
            Keysym::BackSpace => {
                s.text.pop();
                self.search_step(true, true);
            }
            _ => {
                if let Some(t) = ev.utf8.as_deref().filter(|t| !t.chars().any(char::is_control)) {
                    s.text.push_str(t);
                    self.search_step(true, true);
                }
            }
        }
        self.request_redraw();
    }

    fn paint_cell(&mut self, col: usize, row: usize, l: Look) {
        let (cw, ch) = (self.font.cell_w, self.font.cell_h);
        let pad = self.pad();
        let x0 = pad + col as i32 * cw;
        let y0 = pad + row as i32 * ch;
        let wide = l.deco & 4 != 0;
        if l.bg == u32::MAX {
            // the right half of a wide character: its left half paints it
            return;
        }
        let w = if wide { cw * 2 } else { cw };
        let stride = self.width;
        let put = |px: &mut Vec<u32>, x: i32, y: i32, c: u32| {
            if x >= 0 && y >= 0 && x < stride && (y * stride + x) < px.len() as i32 {
                px[(y * stride + x) as usize] = c;
            }
        };
        for y in y0..y0 + ch {
            for x in x0..(x0 + w).min(self.width) {
                put(&mut self.pixels, x, y, l.bg);
            }
        }
        if l.c != ' ' && l.c != '\0' && l.lig == font::LIG_NONE {
            let (fg, bg) = (l.fg, l.bg);
            let width = self.width;
            let height = self.height;
            if let Some(g) = self.font.glyph(l.c) {
                let gx = x0 + g.left;
                let gy = y0 + g.top;
                for yy in 0..g.h {
                    let y = gy + yy as i32;
                    if y < y0 || y >= y0 + ch || y >= height {
                        continue;
                    }
                    for xx in 0..g.w {
                        let x = gx + xx as i32;
                        let (a, color) = match &g.color {
                            Some(px) => (((px[yy * g.w + xx]) >> 24) as u8, px[yy * g.w + xx] & 0xffffff),
                            None => (g.cov[yy * g.w + xx], fg),
                        };
                        if a == 0 || x < x0 || x >= x0 + w || x >= width {
                            continue;
                        }
                        let i = (y * width + x) as usize;
                        self.pixels[i] = blend(bg, color, a);
                    }
                }
            }
        }
        // a picture's piece, blended over the background
        if l.img != 0 {
            if let Some(img) = graphics::get((l.img >> 32) as u32) {
                let (prow, pcol) = ((l.img >> 16 & 0xffff) as i32, (l.img & 0xffff) as i32);
                let (sx, sy) = (pcol * cw, prow * ch);
                for dy in 0..ch {
                    let (y, iy) = (y0 + dy, sy + dy);
                    if iy as usize >= img.h || y >= self.height {
                        break;
                    }
                    for dx in 0..cw {
                        let (x, ix) = (x0 + dx, sx + dx);
                        if ix as usize >= img.w || x >= self.width {
                            break;
                        }
                        let p = img.frame_px(l.frame as usize)[iy as usize * img.w + ix as usize];
                        let a = (p >> 24) as u8;
                        if a != 0 {
                            let i = (y * self.width + x) as usize;
                            self.pixels[i] = blend(self.pixels[i], p & 0xffffff, a);
                        }
                    }
                }
            }
        }
        let line = |px: &mut Vec<u32>, y: i32, c: u32| {
            for x in x0..x0 + w {
                put(px, x, y, c);
            }
        };
        let base = (self.font.baseline + 2).min(ch - 1);
        if l.deco & 1 != 0 {
            line(&mut self.pixels, y0 + base, l.fg);
        }
        if l.deco & 2 != 0 {
            line(&mut self.pixels, y0 + ch / 2, l.fg);
        }
        let thick = (cw / 8).max(1);
        if l.deco & 8 != 0 {
            for y in y0..y0 + ch {
                for x in x0..x0 + thick {
                    put(&mut self.pixels, x, y, pal().cursor);
                }
            }
        }
        if l.deco & 16 != 0 {
            for t in 0..thick {
                line(&mut self.pixels, y0 + ch - 1 - t, pal().cursor);
            }
        }
        if l.deco & 32 != 0 {
            line(&mut self.pixels, y0, pal().cursor);
            line(&mut self.pixels, y0 + ch - 1, pal().cursor);
            for y in y0..y0 + ch {
                put(&mut self.pixels, x0, y, pal().cursor);
                put(&mut self.pixels, x0 + w - 1, y, pal().cursor);
            }
        }
    }

    /// Shape the row's runs of same-coloured text and mark the cells whose
    /// glyph the font's ligatures replace.
    fn ligatures(&mut self, row: &mut [Look]) {
        let mut start = 0;
        while start < row.len() {
            let same = |a: &Look, b: &Look| a.fg == b.fg && a.bg == b.bg && a.deco == b.deco && b.img == 0 && b.c != ' ' && b.c.is_ascii_graphic();
            if row[start].img != 0 || !row[start].c.is_ascii_graphic() {
                start += 1;
                continue;
            }
            let mut end = start + 1;
            while end < row.len() && same(&row[start], &row[end]) {
                end += 1;
            }
            if end - start >= 2 {
                let chars: Vec<char> = row[start..end].iter().map(|l| l.c).collect();
                if let Some(codes) = self.font.shape(&chars) {
                    for (l, code) in row[start..end].iter_mut().zip(codes) {
                        l.lig = code;
                    }
                }
            }
            start = end;
        }
    }

    /// A ligature glyph, drawn over the row after its cells (it may reach
    /// into the cells beside it).
    fn paint_ligature(&mut self, col: usize, row: usize, l: Look) {
        let (cw, ch) = (self.font.cell_w, self.font.cell_h);
        let pad = self.pad();
        let (x0, y0) = (pad + col as i32 * cw, pad + row as i32 * ch);
        let (width, height) = (self.width, self.height);
        let Some(g) = self.font.glyph_id((l.lig - 2) as u16) else { return };
        for yy in 0..g.h {
            let y = y0 + g.top + yy as i32;
            if y < y0 || y >= y0 + ch || y >= height {
                continue;
            }
            for xx in 0..g.w {
                let x = x0 + g.left + xx as i32;
                let a = g.cov[yy * g.w + xx];
                if a == 0 || x < pad || x >= width - pad {
                    continue;
                }
                let i = (y * width + x) as usize;
                self.pixels[i] = blend(self.pixels[i], l.fg, a);
            }
        }
    }

    fn draw(&mut self) {
        if !self.configured {
            return;
        }
        self.dirty = false;
        let started = Instant::now();
        let mut paint = Duration::ZERO;
        graphics::set_cell(self.font.cell_w, self.font.cell_h);
        self.animating.set(false);
        let mut looks = self.looks();
        let full = self.shown.len() != looks.len();
        let mut rows_changed: Vec<usize> = Vec::new();
        let mut todo: Vec<usize> = Vec::new();
        for row in 0..self.lines {
            let cells = row * self.cols..(row + 1) * self.cols;
            if self.font.ligatures() {
                self.ligatures(&mut looks[cells.clone()]);
            }
            todo.clear();
            for col in 0..self.cols {
                let i = row * self.cols + col;
                if !full && self.shown[i] == looks[i] {
                    // a wide character's right half repaints with its left
                    let left_wide_changed = col > 0 && looks[i - 1].deco & 4 != 0 && self.shown[i - 1] != looks[i - 1];
                    if !left_wide_changed {
                        continue;
                    }
                }
                todo.push(col);
            }
            if todo.is_empty() {
                continue;
            }
            // a ligature's glyph reaches over its neighbours: the whole row again
            let lig = |v: &[Look]| v.get(cells.clone()).is_some_and(|r| r.iter().any(|l| l.lig != font::LIG_NONE));
            if lig(&looks) || (!full && lig(&self.shown)) {
                todo = (0..self.cols).collect();
            }
            if self.gpu.is_none() {
                let t = Instant::now();
                for &col in &todo {
                    self.paint_cell(col, row, looks[row * self.cols + col]);
                }
                for &col in &todo {
                    let l = looks[row * self.cols + col];
                    if l.lig >= 2 {
                        self.paint_ligature(col, row, l);
                    }
                }
                paint += t.elapsed();
            }
            rows_changed.push(row);
        }
        self.shown = looks;
        if rows_changed.is_empty() && !full {
            return;
        }
        if self.gpu.is_some() {
            let looks = std::mem::take(&mut self.shown);
            let t = Instant::now();
            let ok = self.draw_gpu(&looks);
            paint += t.elapsed();
            self.shown = looks;
            if ok {
                self.frame_pending = true;
                self.count_frame(started, paint);
                return;
            }
            // the GPU failed: software from now on
            self.gpu = None;
            self.resize(self.logical.0, self.logical.1);
            self.shown.clear();
            return self.draw();
        }

        let t = Instant::now();
        let (w, h) = (self.width, self.height);
        let pad = self.pad();
        let stride = w * 4;
        let buffer = self.buffer.get_or_insert_with(|| self.pool.create_buffer(w, h, stride, wl_shm::Format::Xrgb8888).expect("buffer").0);
        let canvas = match self.pool.canvas(buffer) {
            Some(c) => c,
            None => {
                let (b, c) = self.pool.create_buffer(w, h, stride, wl_shm::Format::Xrgb8888).expect("buffer");
                *buffer = b;
                c
            }
        };
        // SAFETY: u32 pixels viewed as bytes; the length is exact
        let bytes = unsafe { std::slice::from_raw_parts(self.pixels.as_ptr() as *const u8, self.pixels.len() * 4) };
        canvas[..bytes.len()].copy_from_slice(bytes);
        let surface = self.window.wl_surface();
        if full {
            surface.damage_buffer(0, 0, w, h);
        } else {
            for row in &rows_changed {
                surface.damage_buffer(0, pad + *row as i32 * self.font.cell_h, w, self.font.cell_h);
            }
        }
        surface.frame(&self.qh, surface.clone());
        buffer.attach_to(surface).expect("attach");
        self.window.commit();
        self.frame_pending = true;
        paint += t.elapsed();
        self.count_frame(started, paint);
    }

    /// NANTERM_FRAME_STATS: every 120 frames, how long drawing took.
    fn count_frame(&mut self, started: Instant, painting: Duration) {
        let Some((n, total, max, paint)) = &mut self.stats else { return };
        let took = started.elapsed();
        *paint += painting;
        *n += 1;
        *total += took;
        *max = (*max).max(took);
        if *n % 120 == 0 {
            self.print_stats();
        }
    }

    fn print_stats(&self) {
        let Some((n, total, max, paint)) = self.stats else { return };
        let kind = if self.gpu.is_some() { "gpu" } else { "software" };
        let ms = |d: Duration| d.as_secs_f64() * 1000.0 / n.max(1) as f64;
        eprintln!(
            "nanterm: {kind} {}x{} frames {n} avg {:.3} ms (painting {:.3} ms) max {:.3} ms",
            self.width,
            self.height,
            ms(total),
            ms(paint),
            max.as_secs_f64() * 1000.0
        );
    }

    /// The whole window with the GPU: backgrounds, glyphs, pictures, then
    /// lines, cursors and ligatures, as paint_cell and paint_ligature draw
    /// them. False when the frame could not be shown.
    fn draw_gpu(&mut self, looks: &[Look]) -> bool {
        use gpu::{GlyphKey, Px};
        let Some(mut g) = self.gpu.take() else { return false };
        let (cw, ch) = (self.font.cell_w, self.font.cell_h);
        let pad = self.pad();
        let (width, height) = (self.width, self.height);
        let screen = Px { x: 0, y: 0, w: width, h: height };
        let bg = pal().bg;
        g.begin(bg);
        let (mut bgs, mut fgs) = (Vec::new(), Vec::new());
        let mut pics: HashMap<(u32, u16), Vec<(Px, Px)>> = HashMap::new();
        let cell_at = |col: usize, row: usize, wide: bool| {
            let w = if wide { cw * 2 } else { cw };
            Px { x: pad + col as i32 * cw, y: pad + row as i32 * ch, w, h: ch }.clip_to(screen)
        };
        for row in 0..self.lines {
            for col in 0..self.cols {
                let l = looks[row * self.cols + col];
                if l.bg == u32::MAX {
                    continue;
                }
                let (x0, y0) = (pad + col as i32 * cw, pad + row as i32 * ch);
                let Some(cell) = cell_at(col, row, l.deco & 4 != 0) else { continue };
                // the screen was cleared to the default background
                if l.bg != bg {
                    g.rect(&mut bgs, cell, l.bg);
                }
                if l.c != ' ' && l.c != '\0' && l.lig == font::LIG_NONE {
                    let key = GlyphKey::Char(l.c);
                    let placed = match g.cached(key) {
                        Some(p) => p,
                        None => match self.font.glyph(l.c) {
                            None => None,
                            Some(gl) => match g.glyph(key, gl) {
                                Ok(p) => p,
                                Err(()) => {
                                    // the atlas is full: show what uses it, start it again
                                    g.draw(&bgs);
                                    g.draw(&fgs);
                                    bgs.clear();
                                    fgs.clear();
                                    g.clear_atlas();
                                    g.glyph(key, gl).ok().flatten()
                                }
                            },
                        },
                    };
                    if let Some(p) = placed {
                        g.glyph_quad(&mut fgs, p, x0, y0, cell, l.fg);
                    }
                }
                if l.img != 0 {
                    let (prow, pcol) = ((l.img >> 16 & 0xffff) as i32, (l.img & 0xffff) as i32);
                    let src = Px { x: pcol * cw, y: prow * ch, w: cw, h: ch };
                    pics.entry(((l.img >> 32) as u32, l.frame)).or_default().push((Px { x: x0, y: y0, w: cw, h: ch }, src));
                }
            }
        }
        g.draw(&bgs);
        g.draw(&fgs);
        for ((id, frame), pieces) in pics {
            let Some(img) = graphics::get(id) else { continue };
            let bounds = Px { x: 0, y: 0, w: img.w as i32, h: img.h as i32 };
            let cut: Vec<(Px, Px)> = pieces
                .into_iter()
                .filter_map(|(dst, src)| {
                    let s = src.clip_to(bounds)?;
                    let d = Px { x: dst.x, y: dst.y, w: s.w, h: s.h }.clip_to(screen)?;
                    Some((d, Px { x: s.x + d.x - dst.x, y: s.y + d.y - dst.y, w: d.w, h: d.h }))
                })
                .collect();
            g.picture(&img, frame as usize, &cut);
        }
        let mut lines = Vec::new();
        let base = (self.font.baseline + 2).min(ch - 1);
        let thick = (cw / 8).max(1);
        let cursor = pal().cursor;
        for row in 0..self.lines {
            for col in 0..self.cols {
                let l = looks[row * self.cols + col];
                if l.bg == u32::MAX || l.deco & !4 == 0 {
                    continue;
                }
                let (x0, y0) = (pad + col as i32 * cw, pad + row as i32 * ch);
                let w = if l.deco & 4 != 0 { cw * 2 } else { cw };
                let mut put = |r: Px, c: u32| {
                    if let Some(r) = r.clip_to(screen) {
                        g.rect(&mut lines, r, c);
                    }
                };
                if l.deco & 1 != 0 {
                    put(Px { x: x0, y: y0 + base, w, h: 1 }, l.fg);
                }
                if l.deco & 2 != 0 {
                    put(Px { x: x0, y: y0 + ch / 2, w, h: 1 }, l.fg);
                }
                if l.deco & 8 != 0 {
                    put(Px { x: x0, y: y0, w: thick, h: ch }, cursor);
                }
                if l.deco & 16 != 0 {
                    put(Px { x: x0, y: y0 + ch - thick, w, h: thick }, cursor);
                }
                if l.deco & 32 != 0 {
                    put(Px { x: x0, y: y0, w, h: 1 }, cursor);
                    put(Px { x: x0, y: y0 + ch - 1, w, h: 1 }, cursor);
                    put(Px { x: x0, y: y0, w: 1, h: ch }, cursor);
                    put(Px { x: x0 + w - 1, y: y0, w: 1, h: ch }, cursor);
                }
            }
            // ligatures over the row, reaching into the cells beside them
            for col in 0..self.cols {
                let l = looks[row * self.cols + col];
                if l.lig < 2 {
                    continue;
                }
                let (x0, y0) = (pad + col as i32 * cw, pad + row as i32 * ch);
                let gid = (l.lig - 2) as u16;
                let key = GlyphKey::Id(gid);
                let placed = match g.cached(key) {
                    Some(p) => p,
                    None => match self.font.glyph_id(gid) {
                        None => None,
                        Some(gl) => match g.glyph(key, gl) {
                            Ok(p) => p,
                            Err(()) => {
                                g.draw(&lines);
                                lines.clear();
                                g.clear_atlas();
                                g.glyph(key, gl).ok().flatten()
                            }
                        },
                    },
                };
                let clip = Px { x: pad, y: y0, w: width - 2 * pad, h: ch };
                if let Some(p) = placed {
                    g.glyph_quad(&mut lines, p, x0, y0, clip, l.fg);
                }
            }
        }
        g.draw(&lines);
        let surface = self.window.wl_surface();
        surface.frame(&self.qh, surface.clone());
        let shown = match g.finish() {
            Ok(()) => true,
            Err(e) => {
                eprintln!("nanterm: {e}; drawing in software");
                false
            }
        };
        if shown {
            self.gpu = Some(g);
        }
        shown
    }

    fn request_redraw(&mut self) {
        self.dirty = true;
        if !self.frame_pending {
            self.draw();
        }
    }

    // ── clipboard (wl-clipboard) ──

    fn copy(text: &str, primary: bool) {
        let mut cmd = std::process::Command::new("wl-copy");
        if primary {
            cmd.arg("--primary");
        }
        if let Ok(mut child) = cmd.stdin(std::process::Stdio::piped()).spawn() {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(shell::strip(text).as_bytes());
            }
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }

    fn clipboard(primary: bool) -> String {
        let mut cmd = std::process::Command::new("wl-paste");
        cmd.arg("--no-newline");
        if primary {
            cmd.arg("--primary");
        }
        cmd.output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    }

    fn paste(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let bracketed = self.term().lock().mode().contains(TermMode::BRACKETED_PASTE);
        let mut out = Vec::with_capacity(text.len() + 12);
        if bracketed {
            out.extend_from_slice(b"\x1b[200~");
            // a pasted end marker must not end the paste early
            out.extend_from_slice(text.replace("\x1b[201~", "").as_bytes());
            out.extend_from_slice(b"\x1b[201~");
        } else {
            out.extend_from_slice(text.replace("\r\n", "\r").replace('\n', "\r").as_bytes());
        }
        self.scroll_to_bottom();
        self.send(out);
    }

    fn scroll_to_bottom(&mut self) {
        let term = self.term();
        let mut t = term.lock();
        if t.grid().display_offset() != 0 {
            t.scroll_display(Scroll::Bottom);
            drop(t);
            self.dirty = true;
        }
    }

    // ── keys ──

    /// Tabs and splits. True when the key was one of them.
    /// Scroll so the previous (older) or next prompt is at the top.
    fn jump_prompt(&mut self, older: bool) {
        let term = self.term();
        let mut t = term.lock();
        if t.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let offset = t.grid().display_offset() as i32;
        let top = -offset;
        let (history, lines, cols) = (t.grid().history_size() as i32, t.screen_lines() as i32, t.columns());
        let marked = |l: i32| {
            let row = &t.grid()[Line(l)];
            (0..cols).any(|c| row[Column(c)].zerowidth().and_then(shell::decode).is_some())
        };
        let target = if older { (-history..top).rev().find(|&l| marked(l)) } else { (top + 1..lines).find(|&l| marked(l)) };
        let want = match target {
            Some(l) => (-l).max(0),
            None if older => return,
            None => 0,
        };
        t.scroll_display(Scroll::Delta(want - offset));
        drop(t);
        self.request_redraw();
    }

    fn layout_key(&mut self, sym: Keysym) -> bool {
        let m = self.mods;
        let keys = &config::get().keys;
        if m.ctrl && !m.shift && !m.alt {
            if !keys.tabs {
                return false;
            }
            match sym {
                Keysym::Tab | Keysym::Page_Down => self.step_tab(1),
                Keysym::Page_Up => self.step_tab(-1),
                _ => return false,
            }
            return true;
        }
        if !(m.ctrl && m.shift) {
            return false;
        }
        let dir = match sym {
            Keysym::Left => Some((-1, 0)),
            Keysym::Right => Some((1, 0)),
            Keysym::Up => Some((0, -1)),
            Keysym::Down => Some((0, 1)),
            _ => None,
        };
        if let Some((dx, dy)) = dir {
            if !keys.panes {
                return false;
            }
            if m.alt {
                self.grow(dx, dy);
            } else {
                self.focus_dir(dx, dy);
            }
            return true;
        }
        match sym {
            Keysym::ISO_Left_Tab | Keysym::Tab if keys.tabs => self.step_tab(-1),
            Keysym::T | Keysym::t if keys.tabs => self.new_tab(),
            Keysym::W | Keysym::w if keys.panes => self.request_close(vec![self.focus_id()], "ctrl+shift+w"),
            Keysym::E | Keysym::e if keys.panes => self.split(true),
            Keysym::O | Keysym::o if keys.panes => self.split(false),
            _ => return false,
        }
        true
    }

    fn key(&mut self, ev: KeyEvent) {
        let m = self.mods;
        let sym = ev.keysym;
        if self.search.is_some() {
            return self.search_key(&ev);
        }
        // a close waiting for its second request: any other key calls it off
        let close_key = m.ctrl && m.shift && matches!(sym, Keysym::W | Keysym::w);
        if self.confirm.is_some() && !close_key {
            if !matches!(sym, Keysym::Shift_L | Keysym::Shift_R | Keysym::Control_L | Keysym::Control_R | Keysym::Alt_L | Keysym::Super_L) {
                self.confirm = None;
                self.request_redraw();
            }
            return;
        }
        if self.layout_key(sym) {
            return;
        }
        if m.ctrl && m.shift && matches!(sym, Keysym::F | Keysym::f) {
            // start where the cursor is: the bottom of the screen
            let origin = {
                let term = self.term();
                let t = term.lock();
                let c = t.grid().cursor.point;
                Point::new(c.line, Column(t.columns().saturating_sub(1)))
            };
            self.search = Some(Search { text: String::new(), origin, current: None });
            self.request_redraw();
            return;
        }
        // terminal shortcuts
        if m.ctrl && m.shift {
            match sym {
                Keysym::C | Keysym::c => {
                    if let Some(s) = self.term().lock().selection_to_string() {
                        Self::copy(&s, false);
                    }
                    return;
                }
                Keysym::V | Keysym::v => {
                    let t = Self::clipboard(false);
                    self.paste(&t);
                    return;
                }
                // shell integration: from prompt to prompt
                Keysym::Z | Keysym::z => return self.jump_prompt(true),
                Keysym::X | Keysym::x => return self.jump_prompt(false),
                // a new window in the shell's current folder
                Keysym::N | Keysym::n => {
                    let dir = self.cur().cwd();
                    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| "nanterm".into()));
                    if let Some(d) = dir {
                        cmd.current_dir(d);
                    }
                    if let Ok(mut c) = cmd.spawn() {
                        std::thread::spawn(move || c.wait());
                    }
                    return;
                }
                _ => {}
            }
        }
        if m.ctrl && !m.alt && config::get().keys.font_size {
            let px = self.font_px;
            match sym {
                Keysym::plus | Keysym::equal | Keysym::KP_Add | Keysym::asterisk => return self.set_font((px + 2.0).min(96.0)),
                Keysym::minus | Keysym::KP_Subtract => return self.set_font((px - 2.0).max(6.0)),
                Keysym::_0 | Keysym::KP_0 => return self.set_font(font::default_px()),
                _ => {}
            }
        }
        if m.shift && !m.ctrl {
            let page = self.cur().rect.lines as i32 - 1;
            let scroll = match sym {
                Keysym::Page_Up => Some(Scroll::Delta(page)),
                Keysym::Page_Down => Some(Scroll::Delta(-page)),
                Keysym::Home => Some(Scroll::Top),
                Keysym::End => Some(Scroll::Bottom),
                _ => None,
            };
            if let Some(s) = scroll {
                let term = self.term();
                if !term.lock().mode().contains(TermMode::ALT_SCREEN) {
                    term.lock().scroll_display(s);
                    self.request_redraw();
                    return;
                }
            }
            if sym == Keysym::Insert {
                let t = Self::clipboard(true);
                self.paste(&t);
                return;
            }
        }
        let app_cursor = self.term().lock().mode().contains(TermMode::APP_CURSOR);
        if let Some(bytes) = keys::encode(sym, ev.utf8.as_deref(), &m, app_cursor) {
            self.term().lock().selection = None;
            self.scroll_to_bottom();
            self.send(bytes);
            self.request_redraw();
        }
    }

    // ── mouse ──

    /// Window pixels to a window cell.
    fn window_cell(&self, x: f64, y: f64) -> (usize, usize, Side) {
        let pad = self.pad() as f64;
        let fx = (x - pad) / self.font.cell_w as f64;
        let col = (fx.max(0.0) as usize).min(self.cols.saturating_sub(1));
        let row = (((y - pad) / self.font.cell_h as f64).max(0.0) as usize).min(self.lines.saturating_sub(1));
        let side = if fx - fx.floor() < 0.5 { Side::Left } else { Side::Right };
        (col, row, side)
    }

    fn pane_at(&self, col: usize, row: usize) -> Option<usize> {
        let mut ids = Vec::new();
        self.tabs.get(self.tab)?.root.leaves(&mut ids);
        ids.into_iter().find(|id| self.panes.get(id).is_some_and(|p| p.rect.contains(col, row)))
    }

    /// Window pixels to a cell of pane `id`, clamped to the pane.
    fn cell_in(&self, id: usize, x: f64, y: f64) -> (usize, usize, Side) {
        let (col, row, side) = self.window_cell(x, y);
        let r = self.panes.get(&id).map(|p| p.rect).unwrap_or_default();
        let col = col.clamp(r.col, (r.col + r.cols).saturating_sub(1)) - r.col;
        let row = row.clamp(r.row, (r.row + r.lines).saturating_sub(1)) - r.row;
        (col, row, side)
    }

    fn grid_point(&self, id: usize, col: usize, row: usize) -> Point {
        let offset = self.panes[&id].term.lock().grid().display_offset() as i32;
        Point::new(Line(row as i32 - offset), Column(col))
    }

    /// The http(s) link under a cell of the focused pane, if any.
    fn url_at(&self, col: usize, row: usize) -> Option<String> {
        let p = self.cur();
        let cols = p.rect.cols;
        let term = p.term.lock();
        let line = Line(row as i32 - term.grid().display_offset() as i32);
        let cols = cols.min(term.columns());
        // an OSC 8 link on the cell wins (ls --hyperlink, gcc, systemctl)
        if let Some(link) = term.grid()[line][Column(col.min(cols.saturating_sub(1)))].hyperlink().filter(|l| !l.uri().starts_with(graphics::LINK)) {
            let uri = link.uri().to_string();
            if uri.contains("://") {
                return Some(uri);
            }
        }
        let text: Vec<char> = (0..cols).map(|c| term.grid()[line][Column(c)].c).collect();
        drop(term);
        find_url(&text, col)
    }

    fn mouse_mode(&self, id: usize) -> Option<TermMode> {
        let mode = *self.panes.get(&id)?.term.lock().mode();
        (mode.intersects(TermMode::MOUSE_MODE) && !self.mods.shift).then_some(mode)
    }

    /// Report a button to a program that asked for the mouse (SGR or X10 encoding).
    fn report(&self, id: usize, mode: TermMode, button: u8, col: usize, row: usize, press: bool) {
        let mut b = button;
        if self.mods.shift {
            b += 4;
        }
        if self.mods.alt {
            b += 8;
        }
        if self.mods.ctrl {
            b += 16;
        }
        if mode.contains(TermMode::SGR_MOUSE) {
            let fin = if press { 'M' } else { 'm' };
            self.send_to(id, format!("\x1b[<{b};{};{}{fin}", col + 1, row + 1).into_bytes());
        } else {
            let b = if press { b } else { 3 + (b & !3) };
            let enc = |v: usize| (32 + 1 + v).min(255) as u8;
            self.send_to(id, vec![0x1b, b'[', b'M', 32 + b, enc(col), enc(row)]);
        }
    }

    fn pointer_event(&mut self, ev: &PointerEvent) {
        // to buffer pixels, which the grid is laid out in
        let (x, y) = (ev.position.0 * self.scale, ev.position.1 * self.scale);
        // a held button keeps talking to the focused pane, else the one under the pointer
        let under = {
            let (c, r, _) = self.window_cell(x, y);
            self.pane_at(c, r)
        };
        let id = if self.pressed.is_some() || self.selecting { self.focus_id() } else { under.unwrap_or(self.focus_id()) };
        match ev.kind {
            PointerEventKind::Enter { serial } => {
                self.pointer_at = (x, y);
                if let Some(d) = &self.shape_device {
                    d.set_shape(serial, Shape::Text);
                }
            }
            PointerEventKind::Leave { .. } => {}
            PointerEventKind::Motion { .. } => {
                self.pointer_at = (x, y);
                let (col, row, side) = self.cell_in(id, x, y);
                if let Some(mode) = self.mouse_mode(id) {
                    if let Some(btn) = self.pressed {
                        if mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
                            let b = match btn {
                                BTN_LEFT => 0,
                                BTN_MIDDLE => 1,
                                _ => 2,
                            };
                            self.report(id, mode, b + 32, col, row, true);
                        }
                    } else if mode.contains(TermMode::MOUSE_MOTION) && under == Some(id) {
                        self.report(id, mode, 35, col, row, true);
                    }
                    return;
                }
                if self.selecting {
                    let p = self.grid_point(id, col, row);
                    if let Some(s) = self.panes[&id].term.lock().selection.as_mut() {
                        s.update(p, side);
                    }
                    self.request_redraw();
                }
            }
            PointerEventKind::Press { button, .. } => {
                // the tab bar: a click picks a tab, a middle click closes it
                let (_, wrow, _) = self.window_cell(x, y);
                if self.tabs.len() > 1 && wrow == 0 {
                    let (wcol, _, _) = self.window_cell(x, y);
                    if let Some(&(_, _, i)) = self.tab_hits.iter().find(|(a, b, _)| wcol >= *a && wcol < *b) {
                        if button == BTN_MIDDLE {
                            let mut ids = Vec::new();
                            self.tabs[i].root.leaves(&mut ids);
                            self.request_close(ids, "a middle click");
                        } else {
                            self.go_tab(i);
                        }
                    }
                    return;
                }
                let Some(id) = under else { return };
                if id != self.focus_id() {
                    self.moving_focus(|app| app.tabs[app.tab].focus = id);
                }
                let (col, row, side) = self.cell_in(id, x, y);
                self.pressed = Some(button);
                if let Some(mode) = self.mouse_mode(id) {
                    let b = match button {
                        BTN_LEFT => 0,
                        BTN_MIDDLE => 1,
                        BTN_RIGHT => 2,
                        _ => return,
                    };
                    self.report(id, mode, b, col, row, true);
                    return;
                }
                match button {
                    // ctrl+click opens a link
                    BTN_LEFT if self.mods.ctrl => {
                        if let Some(url) = self.url_at(col, row) {
                            let _ = std::process::Command::new("xdg-open").arg(url).spawn().map(|mut c| {
                                std::thread::spawn(move || c.wait());
                            });
                        }
                    }
                    BTN_LEFT => {
                        let p = self.grid_point(id, col, row);
                        // double click selects a word, triple a line
                        let clicks = match self.last_click {
                            Some((t, lp, n)) if t.elapsed() < Duration::from_millis(400) && lp == p => n % 3 + 1,
                            _ => 1,
                        };
                        self.last_click = Some((Instant::now(), p, clicks));
                        let ty = match clicks {
                            2 => SelectionType::Semantic,
                            3 => SelectionType::Lines,
                            _ => SelectionType::Simple,
                        };
                        self.panes[&id].term.lock().selection = Some(Selection::new(ty, p, side));
                        self.selecting = true;
                        self.request_redraw();
                    }
                    BTN_MIDDLE => {
                        let t = Self::clipboard(true);
                        self.paste(&t);
                    }
                    _ => {}
                }
            }
            PointerEventKind::Release { button, .. } => {
                self.pressed = None;
                if let Some(mode) = self.mouse_mode(id) {
                    let (col, row, _) = self.cell_in(id, x, y);
                    let b = match button {
                        BTN_LEFT => 0,
                        BTN_MIDDLE => 1,
                        BTN_RIGHT => 2,
                        _ => return,
                    };
                    self.report(id, mode, b, col, row, false);
                    return;
                }
                if button == BTN_LEFT && self.selecting {
                    self.selecting = false;
                    let text = {
                        let mut t = self.panes[&id].term.lock();
                        // a plain click with no drag leaves nothing selected
                        if t.selection.as_ref().is_some_and(|s| s.is_empty()) {
                            t.selection = None;
                        }
                        t.selection_to_string()
                    };
                    if let Some(s) = text.filter(|s| !s.is_empty()) {
                        Self::copy(&s, true);
                    }
                    self.request_redraw();
                }
            }
            PointerEventKind::Axis { vertical, .. } => {
                let lines = if vertical.discrete != 0 {
                    vertical.discrete * 3
                } else {
                    self.scroll_acc += vertical.absolute;
                    let n = (self.scroll_acc / self.font.cell_h as f64) as i32;
                    self.scroll_acc -= n as f64 * self.font.cell_h as f64;
                    n
                };
                // the wheel scrolls the pane under the pointer, focused or not
                let Some(id) = under else { return };
                if lines == 0 {
                    return;
                }
                let (col, row, _) = self.cell_in(id, x, y);
                if let Some(mode) = self.mouse_mode(id) {
                    let b = if lines < 0 { 64 } else { 65 };
                    for _ in 0..lines.unsigned_abs() {
                        self.report(id, mode, b, col, row, true);
                    }
                    return;
                }
                let term = self.panes[&id].term.clone();
                let mode = *term.lock().mode();
                if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
                    let up = lines < 0;
                    let app = mode.contains(TermMode::APP_CURSOR);
                    let seq: &[u8] = match (up, app) {
                        (true, true) => b"\x1bOA",
                        (true, false) => b"\x1b[A",
                        (false, true) => b"\x1bOB",
                        (false, false) => b"\x1b[B",
                    };
                    self.send_to(id, seq.repeat(lines.unsigned_abs() as usize));
                    return;
                }
                term.lock().scroll_display(Scroll::Delta(-lines));
                self.request_redraw();
            }
        }
    }

    // ── events from the terminal threads ──

    fn term_event(&mut self, id: usize, ev: TermEvent) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        match ev {
            TermEvent::Wakeup => self.request_redraw(),
            TermEvent::Title(t) => {
                pane.title = t;
                self.update_title();
                self.request_redraw();
            }
            TermEvent::ResetTitle => {
                pane.title = "nanterm".into();
                self.update_title();
                self.request_redraw();
            }
            TermEvent::PtyWrite(s) => self.send_to(id, s.into_bytes()),
            TermEvent::ClipboardStore(ty, text) => {
                Self::copy(&text, ty == alacritty_terminal::term::ClipboardType::Selection);
            }
            TermEvent::ClipboardLoad(ty, fmt) => {
                let text = Self::clipboard(ty == alacritty_terminal::term::ClipboardType::Selection);
                self.send_to(id, fmt(&text).into_bytes());
            }
            TermEvent::ColorRequest(i, fmt) => {
                let c = pane.term.lock().colors()[i].map(pack).unwrap_or_else(|| {
                    if i < 256 {
                        indexed(i as u8)
                    } else {
                        match i {
                            256 => pal().fg,
                            257 => pal().bg,
                            _ => pal().cursor,
                        }
                    }
                });
                self.send_to(id, fmt(unpack(c)).into_bytes());
            }
            TermEvent::TextAreaSizeRequest(fmt) => {
                let ws = pane.window_size(&self.font);
                self.send_to(id, fmt(ws).into_bytes());
            }
            TermEvent::ChildExit(_) | TermEvent::Exit => self.close_pane(id),
            // only worth telling when the user is looking elsewhere
            TermEvent::Bell if !self.focused || id != self.focus_id() => {
                if let Some(b) = &self.bell {
                    b.ring(Some(self.window.wl_surface()));
                }
            }
            _ => {}
        }
    }
}


/// The link around `col` in a line of cells: starts at "http://" or "https://",
/// ends at a space or a quote; trailing punctuation is left out.
fn find_url(text: &[char], col: usize) -> Option<String> {
    let stop = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`' | '\0');
    if col >= text.len() || stop(text[col]) {
        return None;
    }
    let mut a = col;
    while a > 0 && !stop(text[a - 1]) {
        a -= 1;
    }
    let mut b = col;
    while b + 1 < text.len() && !stop(text[b + 1]) {
        b += 1;
    }
    let word: String = text[a..=b].iter().collect();
    let start = word.find("https://").or_else(|| word.find("http://"))?;
    // the click must be on the link part of the word
    if a + word[..start].chars().count() > col {
        return None;
    }
    let url = word[start..].trim_end_matches(['.', ',', ';', ':', ')', ']', '}', '!', '?']);
    (url.len() > "https://".len()).then(|| url.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn urls() {
        let t: Vec<char> = "see (https://example.com/a?b=1). ok".chars().collect();
        assert_eq!(super::find_url(&t, 10).as_deref(), Some("https://example.com/a?b=1"));
        assert_eq!(super::find_url(&t, 1), None);
        assert_eq!(super::find_url(&t, 33), None);
    }
}

// ── Wayland plumbing ──

impl CompositorHandler for App {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, factor: i32) {
        // the exact scale comes from wp_fractional_scale when there is one
        if self._fractional.is_none() {
            self.set_scale(factor as f64);
        }
    }
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.frame_pending = false;
        if self.dirty {
            self.draw();
        }
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        // the window's close (mod+q): every pane, asking first if programs run
        if self.restore {
            // the active tab first, so it opens in front next time
            let order = std::iter::once(self.tab).chain((0..self.tabs.len()).filter(|&i| i != self.tab));
            let dirs: Vec<std::path::PathBuf> = order.filter_map(|i| self.panes.get(&self.tabs[i].focus)?.cwd()).collect();
            config::save_tabs(&dirs);
        }
        let ids: Vec<usize> = self.panes.keys().copied().collect();
        self.request_close(ids, "closing");
    }

    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window, configure: WindowConfigure, _: u32) {
        let unscale = |v: i32| (v as f64 / self.scale).round() as i32;
        let default_w = unscale(80 * self.font.cell_w + 2 * self.pad());
        let default_h = unscale(24 * self.font.cell_h + 2 * self.pad());
        let w = configure.new_size.0.map(|v| v.get() as i32).unwrap_or(default_w);
        let h = configure.new_size.1.map(|v| v.get() as i32).unwrap_or(default_h);
        let first = !self.configured;
        self.configured = true;
        if first || (w, h) != self.logical {
            self.resize(w, h);
        }
        if first {
            let opts = self.first.take();
            let mut dirs = if self.restore { config::take_tabs() } else { Vec::new() }.into_iter();
            let area = self.pane_area();
            match self.new_pane(opts, dirs.next(), area) {
                Some(id) => {
                    self.tabs.push(Tab { root: Node::Leaf(id), focus: id });
                    self.relayout();
                }
                None => std::process::exit(1),
            }
            // the other saved tabs, then back to the first
            for d in dirs {
                let area = Rect { row: 1, lines: self.lines.saturating_sub(1).max(1), ..self.pane_area() };
                if let Some(id) = self.new_pane(None, Some(d), area) {
                    self.tabs.push(Tab { root: Node::Leaf(id), focus: id });
                }
            }
            if self.tabs.len() > 1 {
                self.tab = 0;
                self.relayout();
            }
        }
        self.frame_pending = false;
        self.draw();
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            let handle = LOOP.with(|l| l.borrow().clone()).expect("loop handle");
            let kb = self
                .seat_state
                .get_keyboard_with_repeat(qh, &seat, None, handle, Box::new(|app: &mut App, _, ev| app.key(ev)))
                .ok();
            self.keyboard = kb;
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            if let Ok(p) = self.seat_state.get_pointer(qh, &seat) {
                self.shape_device = self.cursor_shapes.as_ref().map(|m| m.get_shape_device(&p, qh));
                self.pointer = Some(p);
            }
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Keyboard {
            if let Some(k) = self.keyboard.take() {
                k.release();
            }
        }
        if capability == Capability::Pointer {
            if let Some(p) = self.pointer.take() {
                p.release();
            }
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl KeyboardHandler for App {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32, _: &[u32], _: &[Keysym]) {
        self.focus(true);
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: &wl_surface::WlSurface, _: u32) {
        self.focus(false);
    }
    fn press_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, event: KeyEvent) {
        self.key(event);
    }
    fn release_key(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, _: KeyEvent) {}
    fn update_modifiers(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_keyboard::WlKeyboard, _: u32, modifiers: Modifiers, _: u32) {
        self.mods = modifiers;
    }
}

impl App {
    fn focus(&mut self, on: bool) {
        self.focused = on;
        let Some(p) = self.panes.get(&self.focus_id()) else { return };
        let report = {
            let mut t = p.term.lock();
            t.is_focused = on;
            t.mode().contains(TermMode::FOCUS_IN_OUT)
        };
        if report {
            self.send(if on { &b"\x1b[I"[..] } else { &b"\x1b[O"[..] });
        }
        self.request_redraw();
    }
}

impl PointerHandler for App {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        for ev in events {
            if &ev.surface == self.window.wl_surface() {
                self.pointer_event(ev);
            }
        }
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

delegate_compositor!(App);
delegate_output!(App);
delegate_shm!(App);
delegate_seat!(App);
delegate_keyboard!(App);
delegate_pointer!(App);
delegate_xdg_shell!(App);
delegate_xdg_window!(App);
delegate_registry!(App);

smithay_client_toolkit::reexports::client::delegate_noop!(App: ignore WpFractionalScaleManagerV1);
smithay_client_toolkit::reexports::client::delegate_noop!(App: ignore WpViewporter);
smithay_client_toolkit::reexports::client::delegate_noop!(App: ignore WpViewport);

impl smithay_client_toolkit::reexports::client::Dispatch<WpFractionalScaleV1, ()> for App {
    fn event(app: &mut Self, _: &WpFractionalScaleV1, event: wp_fractional_scale_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            // in 120ths
            app.set_scale(scale as f64 / 120.0);
        }
    }
}

impl smithay_client_toolkit::reexports::client::Dispatch<smithay_client_toolkit::reexports::protocols::xdg::system_bell::v1::client::xdg_system_bell_v1::XdgSystemBellV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &smithay_client_toolkit::reexports::protocols::xdg::system_bell::v1::client::xdg_system_bell_v1::XdgSystemBellV1,
        _: <smithay_client_toolkit::reexports::protocols::xdg::system_bell::v1::client::xdg_system_bell_v1::XdgSystemBellV1 as smithay_client_toolkit::reexports::client::Proxy>::Event,
        _: &(),
        _: &smithay_client_toolkit::reexports::client::Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

thread_local! {
    static LOOP: std::cell::RefCell<Option<LoopHandle<'static, App>>> = const { std::cell::RefCell::new(None) };
}

struct Args {
    dir: Option<std::path::PathBuf>,
    command: Option<(String, Vec<String>)>,
    title: String,
    app_id: String,
}

fn usage() -> ! {
    println!(
        "nanterm {}: NaN desktop's terminal\n\n\
         usage: nanterm [-d DIR] [-T TITLE] [--app-id ID] [-e COMMAND ARGS...]\n\n\
         keys:  ctrl+shift+c/v copy/paste   shift+insert paste selection\n\
         \x20      shift+pgup/pgdn scrollback   ctrl+plus/minus/0 font size\n\
         \x20      ctrl+shift+f search          ctrl+shift+n new window\n\
         \x20      ctrl+shift+t new tab         ctrl+tab, ctrl+pgup/pgdn switch tabs\n\
         \x20      ctrl+shift+e split beside    ctrl+shift+o split below\n\
         \x20      ctrl+shift+arrows focus      ctrl+shift+alt+arrows move the divider\n\
         \x20      ctrl+shift+w close the pane\n\n\
         config: ~/.config/nanterm/config.toml (font, font_size, font_fallback,\n\
         \x20       ligatures, history, shell, renderer = \"software\",\n\
         \x20       restore_tabs, [colors], [keys] tabs/panes/font_size = false)\n\
         env:   NANTERM_FONT, NANTERM_FONT_SIZE (else NANDE_FONT, NANDE_FONT_SIZE),\n\
         \x20      NANTERM_LIGATURES=0, NANTERM_RENDERER=software,\n\
         \x20      NANTERM_FRAME_STATS=1 (drawing times on stderr)",
        env!("CARGO_PKG_VERSION")
    );
    std::process::exit(0)
}

fn parse_args() -> Args {
    let mut args = Args { dir: None, command: None, title: "nanterm".into(), app_id: "nanterm".into() };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => usage(),
            "-v" | "--version" => {
                println!("nanterm {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0)
            }
            "-d" | "--directory" | "--working-directory" => args.dir = it.next().map(Into::into),
            "-T" | "--title" => args.title = it.next().unwrap_or(args.title),
            "--class" | "--app-id" => args.app_id = it.next().unwrap_or(args.app_id),
            "-e" | "--command" => {
                let rest: Vec<String> = it.by_ref().collect();
                if let Some((p, a)) = rest.split_first() {
                    args.command = Some((p.clone(), a.to_vec()));
                }
            }
            other => {
                if let Some(d) = other.strip_prefix("--working-directory=") {
                    args.dir = Some(d.into());
                } else {
                    eprintln!("nanterm: unknown argument {other} (see --help)");
                    std::process::exit(2);
                }
            }
        }
    }
    args
}

/// The GPU renderer, unless software is asked for or EGL is not there.
fn start_gpu(conn: &Connection, surface: &wl_surface::WlSurface) -> Option<gpu::Gpu> {
    use smithay_client_toolkit::reexports::client::Proxy as _;
    let env = std::env::var("NANTERM_RENDERER").ok();
    if !gpu::wanted(env.as_deref(), config::get().renderer.as_deref()) {
        return None;
    }
    let display = conn.backend().display_ptr() as *mut std::ffi::c_void;
    let surface = surface.id().as_ptr() as *mut std::ffi::c_void;
    match gpu::Gpu::new(display, surface, 1, 1) {
        Ok(g) => {
            if std::env::var_os("NANTERM_FRAME_STATS").is_some() {
                eprintln!("nanterm: drawing with {}", g.renderer);
            }
            Some(g)
        }
        Err(e) => {
            eprintln!("nanterm: no GPU drawing ({e}); drawing in software");
            None
        }
    }
}

fn main() {
    let args = parse_args();
    let font_px = font::default_px();
    let font = match font::Font::load(font_px) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("nanterm: {e}");
            std::process::exit(1);
        }
    };

    let conn = Connection::connect_to_env().unwrap_or_else(|e| {
        eprintln!("nanterm: no Wayland display: {e}");
        std::process::exit(1)
    });
    let (globals, event_queue) = registry_queue_init(&conn).expect("registry");
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<App> = EventLoop::try_new().expect("event loop");
    let handle = event_loop.handle();
    LOOP.with(|l| *l.borrow_mut() = Some(handle.clone()));
    WaylandSource::new(conn.clone(), event_queue).insert(handle.clone()).expect("wayland source");

    let compositor = CompositorState::bind(&globals, &qh).expect("wl_compositor");
    let xdg = XdgShell::bind(&globals, &qh).expect("xdg_wm_base");
    let shm = Shm::bind(&globals, &qh).expect("wl_shm");
    let cursor_shapes = CursorShapeManager::bind(&globals, &qh).ok();
    let bell = globals.bind(&qh, 1..=1, ()).ok();

    let surface = compositor.create_surface(&qh);
    // drawing at the screen's exact scale needs both of these
    let fractional_mgr: Option<WpFractionalScaleManagerV1> = globals.bind(&qh, 1..=1, ()).ok();
    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
    let (viewport, fractional) = match (&fractional_mgr, &viewporter) {
        (Some(m), Some(v)) => (Some(v.get_viewport(&surface, &qh, ())), Some(m.get_fractional_scale(&surface, &qh, ()))),
        _ => (None, None),
    };
    let window = xdg.create_window(surface, WindowDecorations::RequestServer, &qh);
    window.set_title(args.title.clone());
    window.set_app_id(args.app_id.clone());
    window.set_min_size(Some((120, 60)));
    window.commit();
    let gpu = start_gpu(&conn, window.wl_surface());

    // the first shell starts when the window has its size
    let (tx, rx) = channel::<(usize, TermEvent)>();
    tty::setup_env();
    std::env::set_var("TERM_PROGRAM", "nanterm");
    let restore = config::get().restore_tabs && args.command.is_none() && args.dir.is_none();
    let opts = tty::Options {
        shell: args.command.map(|(p, a)| tty::Shell::new(p, a)).or_else(|| config::get().shell.as_deref().map(|s| tty::Shell::new(config::expand(s), Vec::new()))),
        working_directory: args.dir.or_else(|| std::env::current_dir().ok()),
        drain_on_exit: true,
        env: HashMap::new(),
    };

    handle
        .insert_source(rx, |ev, _, app: &mut App| {
            if let ChannelEvent::Msg((id, ev)) = ev {
                app.term_event(id, ev);
            }
        })
        .expect("term channel");

    let pool = SlotPool::new(1920 * 1080 * 4, &shm).expect("shm pool");
    let mut app = App {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        shm,
        pool,
        buffer: None,
        window,
        qh: qh.clone(),
        cursor_shapes,
        bell,
        shape_device: None,
        keyboard: None,
        pointer: None,
        font,
        panes: HashMap::new(),
        next_pane: 1,
        tabs: Vec::new(),
        tab: 0,
        dividers: Vec::new(),
        tab_hits: Vec::new(),
        events: tx,
        first: Some(opts),
        title: String::new(),
        mods: Modifiers::default(),
        width: 0,
        height: 0,
        logical: (0, 0),
        scale: 1.0,
        font_px,
        viewport,
        _fractional: fractional,
        cols: 80,
        lines: 24,
        pixels: Vec::new(),
        shown: Vec::new(),
        configured: false,
        dirty: true,
        frame_pending: false,
        exit: false,
        pointer_at: (0.0, 0.0),
        pressed: None,
        selecting: false,
        last_click: None,
        scroll_acc: 0.0,
        focused: false,
        search: None,
        confirm: None,
        restore,
        animating: std::cell::Cell::new(false),
        gpu,
        stats: std::env::var_os("NANTERM_FRAME_STATS").map(|_| (0, Duration::ZERO, Duration::ZERO, Duration::ZERO)),
    };
    let _ = &app.compositor;

    while !app.exit {
        // a kitty animation on screen: wake for its next frame
        let wait = if app.animating.get() { 20 } else { 500 };
        if event_loop.dispatch(Duration::from_millis(wait), &mut app).is_err() {
            break;
        }
        if app.animating.get() {
            app.request_redraw();
        }
    }
    app.print_stats();
    for p in app.panes.values() {
        if let Some(pty) = &p.pty {
            let _ = pty.send(Msg::Shutdown);
        }
    }
}
