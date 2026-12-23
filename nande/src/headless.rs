//! Headless backend (`nande --headless`): no monitor, no DRM master, no VT.
//! One virtual screen is drawn with GLES into an offscreen texture on a GPU
//! render node. Remote viewers see it through the built-in VNC server
//! (vnc.rs, a private Unix socket) or any wlr-screencopy client (grim,
//! wayvnc); they type and point through VNC or wlr-virtual-pointer and
//! virtual-keyboard, which NaNDE already offers.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use smithay::{
    backend::{
        allocator::{gbm::GbmDevice, Fourcc},
        egl::{EGLContext, EGLDisplay},
        input::{AxisSource, ButtonState, KeyState},
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer, ExportMem, Bind, Offscreen},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::calloop::{
        channel,
        timer::{TimeoutAction, Timer},
        EventLoop,
    },
    utils::{Rectangle, Transform},
};

use crate::grid::Raster;
use crate::render;
use crate::state::Nan;
use crate::vnc;

type Err = Box<dyn std::error::Error>;

/// What `--headless` was given.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub width: i32,
    pub height: i32,
    /// None: no VNC server.
    pub vnc: Option<std::path::PathBuf>,
    /// true: `--vnc` not given, the socket is named after the display.
    pub vnc_default: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { width: 1280, height: 800, vnc: None, vnc_default: true }
    }
}

/// "1920x1080" → (1920, 1080), within what a GPU texture holds.
pub fn parse_size(s: &str) -> Option<(i32, i32)> {
    let (w, h) = s.split_once(['x', 'X'])?;
    let (w, h): (i32, i32) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    ((64..=8192).contains(&w) && (64..=8192).contains(&h)).then_some((w, h))
}

/// The first render node, or NANDE_RENDER_NODE.
fn render_node() -> Result<std::path::PathBuf, Err> {
    if let Some(p) = std::env::var_os("NANDE_RENDER_NODE") {
        return Ok(p.into());
    }
    let mut nodes: Vec<_> = std::fs::read_dir("/dev/dri")?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("renderD")))
        .collect();
    nodes.sort();
    nodes.into_iter().next().ok_or_else(|| "no GPU render node in /dev/dri (set NANDE_RENDER_NODE)".into())
}

pub fn init(event_loop: &mut EventLoop<Nan>, state: &mut Nan, font_px: f32, opts: &Options) -> Result<(), Err> {
    let node = render_node()?;
    tracing::info!("headless: rendering on {}", node.display());
    let file = std::fs::OpenOptions::new().read(true).write(true).open(&node).map_err(|e| format!("{}: {e}", node.display()))?;
    let fd = smithay::backend::drm::DrmDeviceFd::new(smithay::utils::DeviceFd::from(std::os::fd::OwnedFd::from(file)));
    let gbm = GbmDevice::new(fd)?;
    // SAFETY: the GBM device lives in the render closure below as long as the renderer
    let display = unsafe { EGLDisplay::new(gbm.clone())? };
    let context = EGLContext::new(&display)?;
    // SAFETY: the context is fresh and only made current on this (the main) thread
    let mut renderer = unsafe { GlesRenderer::new(context)? };
    state.init_dmabuf(&renderer);

    let (w, h) = (opts.width, opts.height);
    let mode = Mode { size: (w, h).into(), refresh: 60_000 };
    let output = Output::new(
        "HEADLESS-1".into(),
        PhysicalProperties { size: (0, 0).into(), subpixel: Subpixel::Unknown, make: "NaN".into(), model: "headless".into() },
    );
    let _global = output.create_global::<Nan>(&state.display_handle);
    output.change_current_state(Some(mode), Some(Transform::Normal), None, Some((0, 0).into()));
    output.set_preferred(mode);

    let probe = Raster::load(font_px)?;
    state.cell_w = probe.cell_w;
    state.cell_h = probe.cell_h;
    state.add_screen(output.clone(), w, h, (0, 0));
    state.outman.known = vec![crate::outman::OutputInfo {
        name: output.name(),
        make: "NaN".into(),
        model: "headless".into(),
        physical: (0, 0),
        modes: vec![(w, h, mode.refresh, true)],
    }];

    let mut target = Offscreen::<smithay::backend::renderer::gles::GlesTexture>::create_buffer(&mut renderer, Fourcc::Abgr8888, (w, h).into())?;
    let scale = state.screens.last().map(|s| s.scale).unwrap_or(1.0);
    let (mut layer, mut overlay) = render::grid_layers(font_px, scale)?;
    let mut damage_tracker = OutputDamageTracker::from_output(&output);
    let pointers = render::Pointers::new();

    // ── remote viewers ──
    let shared = Arc::new(vnc::Shared::new(w as u16, h as u16));
    let vnc_path = if opts.vnc_default { vnc::socket_path(&state.socket_name.to_string_lossy()) } else { opts.vnc.clone() };
    if let Some(path) = vnc_path {
        let (tx, rx) = channel::channel::<vnc::Event>();
        let tx = std::sync::Mutex::new(tx);
        match vnc::serve(&path, shared.clone(), move |e| {
            let _ = tx.lock().map(|t| t.send(e));
        }) {
            Ok(()) => {
                tracing::info!("headless: VNC on {} (ssh -L 5901:{} this-host)", path.display(), path.display());
                std::env::set_var("NANDE_VNC_SOCKET", &path);
                state.vnc_socket = Some(path);
            }
            Err(e) => tracing::warn!("headless: no VNC server: {e}"),
        }
        let mut remote = Remote::default();
        event_loop.handle().insert_source(rx, move |event, _, state| {
            if let channel::Event::Msg(e) = event {
                remote.handle(state, e);
            }
        })?;
    }

    // a remote screen is never left open: locked at start, the lock screen
    // asks for the account password (PAM) before anything else shows
    event_loop.handle().insert_source(Timer::immediate(), |_, _, state: &mut Nan| {
        if !stays_unlocked() {
            state.run(crate::input::Action::Lock);
        }
        TimeoutAction::Drop
    })?;

    // ── render tick ──
    const FRAME: Duration = Duration::from_micros(16_667);
    let mut shot = std::env::var("NANDE_SHOT").ok();
    let mut frames: u64 = 0;
    event_loop.handle().insert_source(Timer::immediate(), move |_, _, state| {
        let Some(si) = state.screen_of(&output) else { return TimeoutAction::ToDuration(FRAME) };
        let started = std::time::Instant::now();
        if std::mem::take(&mut state.outputs_changed) {
            state.rescale();
        }
        if let Some(px) = state.font_change.take() {
            match (Raster::load(px), render::grid_layers(px, state.screens[si].scale)) {
                (Ok(probe), Ok((a, b))) => {
                    layer = a;
                    overlay = b;
                    state.set_cell_size(px, probe.cell_w, probe.cell_h);
                    damage_tracker = OutputDamageTracker::from_output(&output);
                }
                (Err(e), _) | (_, Err(e)) => tracing::warn!("font {px}: {e}"),
            }
        }
        if std::mem::take(&mut state.redraw_all) {
            damage_tracker = OutputDamageTracker::from_output(&output);
        }
        layer.update(state, si);
        let show_overlay = overlay.update_overlay(state, si);
        state.observe_panels(si, overlay.grid(), layer.grid());
        let pixels = {
            let mut fb = match renderer.bind(&mut target) {
                Ok(fb) => fb,
                Err(e) => {
                    tracing::warn!("headless bind: {e:?}");
                    return TimeoutAction::ToDuration(FRAME);
                }
            };
            // viewers get the pointer drawn into the picture
            let cursor = (!crate::capture::picking(state, &output)).then_some(&pointers);
            let elements = render::elements(state, si, &mut renderer, &layer, show_overlay.then_some(&overlay), cursor);
            crate::capture::process(state, si, &mut renderer, &elements);
            let damaged = match damage_tracker.render_output(&mut renderer, &mut fb, 0, &elements, state.filter.clear(crate::theme::clear_color())) {
                Ok(r) => r.damage.is_some_and(|d| !d.is_empty()),
                Err(e) => {
                    tracing::warn!("headless render: {e:?}");
                    false
                }
            };
            frames += 1;
            let dump = frames >= 180 && shot.is_some();
            let wanted = (damaged && shared.viewers.load(std::sync::atomic::Ordering::Relaxed) > 0) || dump;
            wanted.then(|| read_back(&mut renderer, &fb, w, h)).flatten()
        };
        if let Some(bgrx) = pixels {
            if frames >= 180 {
                if let Some(path) = shot.take() {
                    write_ppm(&bgrx, w, h, &path);
                }
            }
            shared.publish(w as u16, h as u16, bgrx);
        }
        crate::perf::frame(started.elapsed());
        render::send_frames(state, si, &output);
        state.lock_blanked(si);
        state.release_barriers(si);
        state.space.refresh();
        state.popups.cleanup();
        let _ = state.display_handle.flush_clients();
        TimeoutAction::ToDuration(FRAME.saturating_sub(started.elapsed()).max(Duration::from_millis(1)))
    })?;
    // keep the GBM device (and its fd) alive with the event loop
    let keep = gbm;
    event_loop.handle().insert_source(Timer::from_duration(Duration::from_secs(3600 * 24 * 365)), move |_, _, _| {
        let _ = &keep;
        TimeoutAction::Drop
    })?;
    Ok(())
}

/// Tests only: NANDE_HEADLESS_UNLOCKED=1 leaves the lock off, and only for an
/// instance started from inside another session (nested), never for one a
/// unit or a login started.
fn stays_unlocked() -> bool {
    std::env::var_os("NANDE_HEADLESS_UNLOCKED").is_some() && crate::NESTED.load(std::sync::atomic::Ordering::Relaxed)
}

/// The frame as top-down B, G, R, X rows.
fn read_back(
    renderer: &mut GlesRenderer,
    fb: &<GlesRenderer as smithay::backend::renderer::RendererSuper>::Framebuffer<'_>,
    w: i32,
    h: i32,
) -> Option<Vec<u8>> {
    let m = renderer.copy_framebuffer(fb, Rectangle::from_size((w, h).into()), Fourcc::Abgr8888).ok()?;
    let rgba = renderer.map_texture(&m).ok()?;
    Some(rgba_to_bgrx(rgba, w as usize, h as usize, BOTTOM_UP))
}

/// Offscreen textures read back bottom row first (GL's origin).
const BOTTOM_UP: bool = false;

/// R, G, B, A bytes (optionally bottom-up) → top-down B, G, R, 0.
pub fn rgba_to_bgrx(rgba: &[u8], w: usize, h: usize, bottom_up: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * h * 4);
    let rows: Box<dyn Iterator<Item = &[u8]>> =
        if bottom_up { Box::new(rgba.chunks_exact(w * 4).take(h).rev()) } else { Box::new(rgba.chunks_exact(w * 4).take(h)) };
    for row in rows {
        for px in row.chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0], 0]);
        }
    }
    out
}

fn write_ppm(bgrx: &[u8], w: i32, h: i32, path: &str) {
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for px in bgrx.chunks_exact(4) {
        out.extend_from_slice(&[px[2], px[1], px[0]]);
    }
    match std::fs::write(path, out) {
        Ok(()) => tracing::info!("frame dumped to {path}"),
        Err(e) => tracing::warn!("dump {path}: {e}"),
    }
}

/// Viewer input, turned into NaNDE input.
#[derive(Default)]
struct Remote {
    buttons: HashMap<usize, vnc::Buttons>,
    /// keys each viewer holds, released when it goes
    held: HashMap<usize, Vec<u32>>,
    /// keysym → xkb keycode for the layout it was built for
    keys: HashMap<u32, u32>,
    keys_for: Option<(String, String, usize)>,
    viewers: usize,
}

impl Remote {
    fn handle(&mut self, state: &mut Nan, e: vnc::Event) {
        let time = state.start_time.elapsed().as_millis() as u32;
        match e {
            vnc::Event::Connected { client } => {
                self.viewers += 1;
                // a whole new frame for the newcomer
                state.redraw_all = true;
                tracing::info!("vnc viewer {client} connected");
            }
            vnc::Event::Disconnected { client } => {
                self.viewers = self.viewers.saturating_sub(1);
                for code in self.held.remove(&client).unwrap_or_default() {
                    state.key(code.into(), KeyState::Released, time);
                }
                if let Some(b) = self.buttons.remove(&client) {
                    for (bit, code) in vnc::BUTTONS {
                        if b.0 & bit != 0 {
                            state.pointer_button(code, ButtonState::Released, time);
                        }
                    }
                }
                tracing::info!("vnc viewer {client} left");
                // the last one out locks the screen
                if self.viewers == 0 && !stays_unlocked() {
                    state.run(crate::input::Action::Lock);
                }
            }
            vnc::Event::Pointer { x, y, mask, client } => {
                state.activity();
                let pos = smithay::utils::Point::from((x as f64, y as f64));
                if state.pointer_loc != pos {
                    state.pointer_to(pos, time);
                }
                let (presses, (v, h)) = self.buttons.entry(client).or_default().step(mask);
                for (code, down) in presses {
                    state.pointer_button(code, if down { ButtonState::Pressed } else { ButtonState::Released }, time);
                }
                if v != 0 || h != 0 {
                    let mut s = crate::input::Scroll::new(time, AxisSource::Wheel);
                    s.amount = [h as f64 * 15.0, v as f64 * 15.0];
                    s.v120 = [(h != 0).then_some(h as f64 * 120.0), (v != 0).then_some(v as f64 * 120.0)];
                    state.pointer_axis(s);
                }
            }
            vnc::Event::Key { keysym, down, client } => {
                state.activity();
                let want = (state.config.xkb_layout.clone(), state.config.xkb_variant.clone(), state.layout_idx);
                if self.keys_for.as_ref() != Some(&want) {
                    self.keys = keysym_table(&want.0, &want.1, want.2);
                    self.keys_for = Some(want);
                }
                let Some(&code) = self.keys.get(&keysym) else {
                    tracing::debug!("vnc: keysym {keysym:#x} not in the layout");
                    return;
                };
                let held = self.held.entry(client).or_default();
                if down {
                    held.push(code);
                } else if let Some(i) = held.iter().position(|c| *c == code) {
                    held.remove(i);
                } else {
                    return;
                }
                state.key(code.into(), if down { KeyState::Pressed } else { KeyState::Released }, time);
            }
        }
    }
}

/// Which key gives each keysym in `layout`'s group, lowest shift level first
/// (a viewer sends Shift itself before an uppercase letter).
pub fn keysym_table(layout: &str, variant: &str, group: usize) -> HashMap<u32, u32> {
    use smithay::input::keyboard::xkb;
    let mut out = HashMap::new();
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let Some(keymap) = xkb::Keymap::new_from_names(&ctx, "", "", layout, variant, None, xkb::KEYMAP_COMPILE_NO_FLAGS) else { return out };
    let (min, max) = (keymap.min_keycode().raw(), keymap.max_keycode().raw());
    for level in 0..4 {
        for kc in min..=max {
            let code = xkb::Keycode::new(kc);
            let layouts = keymap.num_layouts_for_key(code);
            if layouts == 0 {
                continue;
            }
            let g = (group as u32).min(layouts - 1);
            if level >= keymap.num_levels_for_key(code, g) {
                continue;
            }
            for sym in keymap.key_get_syms_by_level(code, g, level) {
                out.entry(sym.raw()).or_insert(kc);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1920x1080"), Some((1920, 1080)));
        assert_eq!(parse_size("800X600"), Some((800, 600)));
        assert_eq!(parse_size("10x10"), None);
        assert_eq!(parse_size("99999x100"), None);
        assert_eq!(parse_size("wide"), None);
    }

    #[test]
    fn pixels_turn_and_flip() {
        // 1x2: top red, bottom blue
        let rgba = [255, 0, 0, 255, 0, 0, 255, 255];
        assert_eq!(rgba_to_bgrx(&rgba, 1, 2, false), [0, 0, 255, 0, 255, 0, 0, 0]);
        assert_eq!(rgba_to_bgrx(&rgba, 1, 2, true), [255, 0, 0, 0, 0, 0, 255, 0]);
    }

    #[test]
    fn us_keys_from_keysyms() {
        let t = keysym_table("us", "", 0);
        if t.is_empty() {
            return; // no xkb data on this machine
        }
        // xkb keycodes are evdev + 8: a is 30, A the same key, Return 28
        assert_eq!(t.get(&0x61), Some(&38));
        assert_eq!(t.get(&0x41), Some(&38));
        assert_eq!(t.get(&0xff0d), Some(&36));
        assert_eq!(t.get(&0xffe1), Some(&50)); // Shift_L
        // ! is shift+1 on us
        assert_eq!(t.get(&0x21), Some(&10));
    }

    #[test]
    fn turkish_keys_from_keysyms() {
        let t = keysym_table("tr", "", 0);
        if t.is_empty() {
            return;
        }
        // ı (dotless i, keysym 0x2b9) sits where us has i
        assert_eq!(t.get(&0x2b9), Some(&31));
    }
}
