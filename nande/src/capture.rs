//! Reading the screen back: wlr-screencopy for clients (grim, OBS, screen
//! sharing through xdg-desktop-portal-wlr), ext-image-copy-capture frames
//! (see imagecopy.rs), NaNDE's own screenshots and the Screenshot portal
//! (portal.rs; its ScreenCast streams read back here too).
//!
//! Requests are queued; the backend calls `process` while it draws an output,
//! with the same render elements, and we render them once more into an
//! offscreen texture and read the pixels back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{surface::WaylandSurfaceRenderElement, AsRenderElements, RenderElement},
            gles::{GlesRenderer, GlesTexture},
            utils::draw_render_elements,
            Bind, Color32F, ExportMem, Frame, Offscreen, Renderer,
        },
    },
    desktop::Window,
    output::Output,
    reexports::{
        wayland_protocols::ext::image_copy_capture::v1::server::ext_image_copy_capture_frame_v1::{
            ExtImageCopyCaptureFrameV1, FailureReason,
        },
        wayland_protocols_wlr::screencopy::v1::server::{
            zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
            zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
        },
        wayland_server::{
            protocol::{wl_buffer::WlBuffer, wl_shm},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        },
    },
    utils::{Physical, Point, Rectangle, Scale, Size, Transform},
    wayland::shm::with_buffer_contents_mut,
};

use crate::render::NanElement;
use crate::state::Nan;

pub enum Target {
    /// A screencopy client's shm buffer.
    Client { frame: ZwlrScreencopyFrameV1, buffer: WlBuffer, damage: bool },
    /// An ext-image-copy-capture client's shm buffer, the whole output.
    Ext { frame: ExtImageCopyCaptureFrameV1, buffer: WlBuffer },
    /// NaNDE's own screenshot, saved as PNG.
    Save,
    /// One pixel for the color picker.
    Pick,
    /// The Screenshot portal's picture, upright.
    Portal(crate::portal::Tx<crate::pwcast::Frame>),
}

pub struct Capture {
    pub output: Output,
    /// Output-local pixels.
    pub region: Rectangle<i32, Physical>,
    pub target: Target,
}

/// One window alone, for ext-image-copy-capture.
pub struct WindowCapture {
    pub window: Window,
    pub scale: f64,
    pub size: Size<i32, Physical>,
    pub frame: ExtImageCopyCaptureFrameV1,
    pub buffer: WlBuffer,
}

#[derive(Default)]
pub struct Captures {
    pub queue: Vec<Capture>,
    pub windows: Vec<WindowCapture>,
    /// Throttle for copy_with_damage (screen sharing streams).
    last_stream: Option<Instant>,
}

pub struct ScreencopyState;

impl ScreencopyState {
    pub fn new(dh: &DisplayHandle) -> Self {
        dh.create_global::<Nan, ZwlrScreencopyManagerV1, _>(3, ());
        ScreencopyState
    }
}

pub struct FrameData {
    output: Output,
    region: Rectangle<i32, Physical>,
    used: AtomicBool,
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for Nan {
    fn bind(
        _state: &mut Nan,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Nan>,
    ) {
        init.init(resource, ());
    }

    /// Sandboxed clients do not read the screen.
    fn can_view(client: Client, _data: &()) -> bool {
        crate::security::privileged(&client)
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        _manager: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        use zwlr_screencopy_manager_v1::Request;
        let (frame, output, region) = match request {
            Request::CaptureOutput { frame, output, .. } => (frame, output, None),
            Request::CaptureOutputRegion { frame, output, x, y, width, height, .. } => {
                (frame, output, Some(Rectangle::<i32, Physical>::new((x, y).into(), (width, height).into())))
            }
            Request::Destroy => return,
            _ => return,
        };
        let screen = Output::from_resource(&output).and_then(|o| state.screen_of(&o).map(|si| (o, si)));
        let Some((output, si)) = screen else {
            let f = init.init(frame, FrameData { output: dummy_output(state), region: Rectangle::default(), used: AtomicBool::new(true) });
            f.failed();
            return;
        };
        // the buffer is in physical pixels; a region request is in logical ones
        let (w, h) = state.screens[si].physical();
        let full = Rectangle::<i32, Physical>::from_size((w, h).into());
        let region = region.map(|r| state.screens[si].to_phys(r)).and_then(|r| r.intersection(full)).unwrap_or(full);
        let f = init.init(frame, FrameData { output, region, used: AtomicBool::new(false) });
        let (rw, rh) = (region.size.w as u32, region.size.h as u32);
        f.buffer(wl_shm::Format::Argb8888, rw, rh, rw * 4);
        if f.version() >= 3 {
            f.buffer_done();
        }
    }
}

fn dummy_output(state: &Nan) -> Output {
    state.screens.first().map(|s| s.output.clone()).expect("an output exists")
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Nan>,
    ) {
        use zwlr_screencopy_frame_v1::Request;
        let (buffer, damage) = match request {
            Request::Copy { buffer } => (buffer, false),
            Request::CopyWithDamage { buffer } => (buffer, true),
            Request::Destroy => return,
            _ => return,
        };
        if data.used.swap(true, Ordering::SeqCst) {
            frame.post_error(zwlr_screencopy_frame_v1::Error::AlreadyUsed, "frame already used");
            return;
        }
        // only shm buffers of the advertised size and format
        let ok = smithay::wayland::shm::with_buffer_contents(&buffer, |_, _, d| {
            d.width == data.region.size.w
                && d.height == data.region.size.h
                && d.stride == data.region.size.w * 4
                && matches!(d.format, wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888)
        })
        .unwrap_or(false);
        if !ok {
            frame.post_error(zwlr_screencopy_frame_v1::Error::InvalidBuffer, "invalid buffer");
            return;
        }
        state.captures.queue.push(Capture {
            output: data.output.clone(),
            region: data.region,
            target: Target::Client { frame: frame.clone(), buffer, damage },
        });
    }
}

/// Serve the captures waiting for screen `si`, using this frame's elements.
/// A color pick waits for this output: draw that frame without the cursor.
pub fn picking(state: &Nan, output: &Output) -> bool {
    state.captures.queue.iter().any(|c| matches!(c.target, Target::Pick) && c.output == *output)
}

/// Frames of a stream: sent at most about 30 times a second.
fn streams(t: &Target) -> bool {
    matches!(t, Target::Client { damage: true, .. } | Target::Ext { .. })
}

pub fn process(state: &mut Nan, si: usize, renderer: &mut GlesRenderer, elements: &[NanElement]) {
    crate::portal::frames(state, si, renderer, elements);
    if state.captures.queue.is_empty() && state.captures.windows.is_empty() {
        return;
    }
    let output = state.screens[si].output.clone();
    let now = Instant::now();
    let stream_due = state.captures.last_stream.is_none_or(|t| now - t >= Duration::from_millis(33));
    // single windows need no screen: whichever screen draws first serves them
    if stream_due && !state.captures.windows.is_empty() {
        state.captures.last_stream = Some(now);
        capture_windows(renderer, std::mem::take(&mut state.captures.windows));
    }
    let (mine, rest): (Vec<Capture>, Vec<Capture>) = std::mem::take(&mut state.captures.queue)
        .into_iter()
        .partition(|c| c.output == output && (stream_due || !streams(&c.target)));
    state.captures.queue = rest;
    if mine.is_empty() {
        return;
    }
    if mine.iter().any(|c| streams(&c.target)) {
        state.captures.last_stream = Some(now);
    }
    let (w, h) = state.screens[si].physical();
    // clients get the output's buffer orientation (they undo its transform);
    // our own screenshots are always upright
    let out_tf = output.current_transform();
    let mut upright: Option<Vec<u8>> = None;
    let mut buffer_space: Option<Vec<u8>> = None;
    let mut failed = false;
    let clear: Color32F = state.filter.clear(crate::theme::clear_color()).into();
    for c in &mine {
        let tf = if matches!(c.target, Target::Save | Target::Pick | Target::Portal(_)) { Transform::Normal } else { out_tf };
        let slot = if tf == Transform::Normal { &mut upright } else { &mut buffer_space };
        if slot.is_none() {
            match read_elements(renderer, elements, (w, h).into(), tf, state.screens[si].scale, clear, true) {
                Ok(p) => *slot = Some(p),
                Err(e) => {
                    tracing::warn!("capture failed: {e}");
                    failed = true;
                }
            }
        }
    }
    if failed {
        for c in mine {
            match c.target {
                Target::Client { frame, .. } => frame.failed(),
                Target::Ext { frame, .. } => frame.failed(FailureReason::Unknown),
                Target::Save | Target::Pick | Target::Portal(_) => {}
            }
        }
        return;
    }
    for c in mine {
        let tf = if matches!(c.target, Target::Save | Target::Pick | Target::Portal(_)) { Transform::Normal } else { out_tf };
        let pixels = if tf == Transform::Normal { upright.as_ref() } else { buffer_space.as_ref() };
        let Some(pixels) = pixels else { continue };
        let crop = crop(pixels, w, c.region);
        let (cw, ch) = (c.region.size.w, c.region.size.h);
        match c.target {
            Target::Client { frame, buffer, damage } => {
                if !write_shm(&buffer, &crop) {
                    frame.failed();
                    continue;
                }
                frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
                if damage {
                    frame.damage(0, 0, cw as u32, ch as u32);
                }
                let (hi, lo, ns) = monotonic();
                frame.ready(hi, lo, ns);
            }
            Target::Ext { frame, buffer } => ext_ready(&frame, &buffer, &crop, out_tf, cw, ch),
            Target::Save => crate::shot::save(state, crop, cw, ch),
            Target::Pick => crate::shot::picked(state, &crop),
            Target::Portal(tx) => tx.send(crate::pwcast::Frame { w: cw, h: ch, data: crop }),
        }
    }
}

/// Draw each window alone into its client's buffer.
fn capture_windows(renderer: &mut GlesRenderer, list: Vec<WindowCapture>) {
    use smithay::utils::IsAlive;
    for c in list {
        if !c.window.alive() {
            c.frame.failed(FailureReason::Stopped);
            continue;
        }
        // the window's own (0,0) is the buffer's corner, its shadow left out
        let geo = c.window.geometry();
        let loc: Point<i32, Physical> = Point::from((-geo.loc.x, -geo.loc.y)).to_f64().to_physical(c.scale).to_i32_round();
        let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
            c.window.render_elements(renderer, loc, Scale::from(c.scale), 1.0);
        match read_elements(renderer, &elements, c.size, Transform::Normal, c.scale, Color32F::TRANSPARENT, false) {
            Ok(px) => ext_ready(&c.frame, &c.buffer, &px, Transform::Normal, c.size.w, c.size.h),
            Err(e) => {
                tracing::warn!("window capture failed: {e}");
                c.frame.failed(FailureReason::Unknown);
            }
        }
    }
}

/// Copy `pixels` into a client's shm buffer.
fn write_shm(buffer: &WlBuffer, pixels: &[u8]) -> bool {
    with_buffer_contents_mut(buffer, |ptr, len, d| {
        // a client picks the offset; one past the pool would make even
        // `ptr.add` undefined, so check before pointing there
        let Ok(offset) = usize::try_from(d.offset) else { return false };
        if offset > len {
            return false;
        }
        let n = pixels.len().min(len - offset);
        // SAFETY: smithay hands us the mapped pool of `len` bytes; offset <= len
        // and offset + n <= len, and `pixels` is our own buffer, so the ranges
        // are valid and cannot overlap
        unsafe { std::ptr::copy_nonoverlapping(pixels.as_ptr(), ptr.add(offset), n) };
        true
    })
    .unwrap_or(false)
}

/// Now on CLOCK_MONOTONIC as (sec_hi, sec_lo, nsec); recorders line audio up against it.
fn monotonic() -> (u32, u32, u32) {
    let t: Duration = smithay::utils::Clock::<smithay::utils::Monotonic>::new().now().into();
    ((t.as_secs() >> 32) as u32, t.as_secs() as u32, t.subsec_nanos())
}

/// Fill an ext-image-copy-capture frame and tell its client.
fn ext_ready(frame: &ExtImageCopyCaptureFrameV1, buffer: &WlBuffer, pixels: &[u8], tf: Transform, w: i32, h: i32) {
    if !write_shm(buffer, pixels) {
        frame.failed(FailureReason::Unknown);
        return;
    }
    frame.transform(tf.into());
    frame.damage(0, 0, w, h);
    let (hi, lo, ns) = monotonic();
    frame.presentation_time(hi, lo, ns);
    frame.ready();
}

/// Top-down rows of B,G,R,A bytes (Argb8888 little endian).
pub fn read_elements<E: RenderElement<GlesRenderer>>(
    renderer: &mut GlesRenderer,
    elements: &[E],
    size: Size<i32, Physical>,
    transform: Transform,
    scale: f64,
    clear: Color32F,
    opaque: bool,
) -> Result<Vec<u8>, String> {
    let buf_size = size.to_logical(1).to_buffer(1, Transform::Normal);
    let mut tex: GlesTexture = renderer.create_buffer(Fourcc::Argb8888, buf_size).map_err(|e| format!("{e:?}"))?;
    let mut fb = renderer.bind(&mut tex).map_err(|e| format!("{e:?}"))?;
    {
        let damage = [Rectangle::from_size(size)];
        let mut frame = renderer.render(&mut fb, size, transform).map_err(|e| format!("{e:?}"))?;
        frame.clear(clear, &damage).map_err(|e| format!("{e:?}"))?;
        draw_render_elements::<GlesRenderer, _, _>(&mut frame, scale, elements, &damage).map_err(|e| format!("{e:?}"))?;
        let _ = frame.finish().map_err(|e| format!("{e:?}"))?;
    }
    let mapping = renderer
        .copy_framebuffer(&fb, Rectangle::from_size(buf_size), Fourcc::Argb8888)
        .map_err(|e| format!("{e:?}"))?;
    let data = renderer.map_texture(&mapping).map_err(|e| format!("{e:?}"))?;
    let mut out = data.to_vec();
    // a whole screen is opaque: windows may leave alpha < 255
    if opaque {
        for px in out.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }
    Ok(out)
}

fn crop(pixels: &[u8], width: i32, r: Rectangle<i32, Physical>) -> Vec<u8> {
    let stride = (width * 4) as usize;
    let mut out = Vec::with_capacity((r.size.w * r.size.h * 4) as usize);
    for y in r.loc.y..r.loc.y + r.size.h {
        let start = y as usize * stride + r.loc.x as usize * 4;
        out.extend_from_slice(&pixels[start..start + r.size.w as usize * 4]);
    }
    out
}
