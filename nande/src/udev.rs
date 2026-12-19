//! TTY backend: libseat session, DRM/KMS outputs, libinput input.
//! One GPU; every connected connector becomes a screen, with hotplug.

use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc, time::Duration};

use smithay::{
    backend::{
        allocator::{
            format::FormatSet,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
            Fourcc,
        },
        drm::{
            compositor::{DrmCompositor, FrameFlags},
            exporter::gbm::GbmFramebufferExporter,
            DrmDevice, DrmDeviceFd, DrmEvent,
        },
        egl::{EGLContext, EGLDisplay},
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{gles::GlesRenderer, ImportEgl},
        session::{libseat::LibSeatSession, Event as SessionEvent, Session},
        udev::{all_gpus, primary_gpu, UdevBackend, UdevEvent},
    },
    output::{Mode as WlMode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            EventLoop,
        },
        drm::control::{connector, crtc, Device as ControlDevice, ModeTypeFlags},
        input::Libinput,
        rustix::fs::OFlags,
        wayland_server::backend::GlobalId,
    },
    utils::DeviceFd,
};

use smithay::backend::input::InputEvent;
use crate::grid::Raster;
use crate::render::{self, GridLayer, Pointers};
use crate::state::Nan;

type Compositor = DrmCompositor<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, (), DrmDeviceFd>;

const FRAME: Duration = Duration::from_micros(16_667);

struct Surface {
    connector: connector::Handle,
    compositor: Compositor,
    output: Output,
    global: GlobalId,
    layer: GridLayer,
    overlay: GridLayer,
    /// A frame is queued and waiting for vblank.
    pending: bool,
}

struct Backend {
    drm: DrmDevice,
    gbm: GbmDevice<DrmDeviceFd>,
    renderer: GlesRenderer,
    render_formats: FormatSet,
    surfaces: HashMap<crtc::Handle, Surface>,
    pointers: Pointers,
    libinput: Libinput,
    font_px: f32,
    /// We own the VT (session active).
    active: bool,
}

type Err = Box<dyn std::error::Error>;

pub fn init(event_loop: &mut EventLoop<Nan>, state: &mut Nan, font_px: f32) -> Result<(), Err> {
    // ── session ──
    let (mut session, notifier) = LibSeatSession::new().map_err(|e| format!("libseat: {e}"))?;
    let seat = session.seat();
    state.session = Some(session.clone());

    // ── gpu ──
    let gpu: PathBuf = match std::env::var("NANDE_DRM_DEVICE") {
        Ok(p) => p.into(),
        Err(_) => primary_gpu(&seat)?
            .or_else(|| all_gpus(&seat).ok()?.into_iter().next())
            .ok_or("no GPU found")?,
    };
    tracing::info!("gpu {}", gpu.display());
    let fd = session
        .open(&gpu, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK)
        .map_err(|e| format!("open {}: {e}", gpu.display()))?;
    let fd = DrmDeviceFd::new(DeviceFd::from(fd));
    let (drm, drm_notifier) = DrmDevice::new(fd.clone(), true)?;
    let gbm = GbmDevice::new(fd)?;
    let drm_dev = drm.device_id();

    let display = unsafe { EGLDisplay::new(gbm.clone())? };
    let context = EGLContext::new(&display)?;
    let mut renderer = unsafe { GlesRenderer::new(context)? };
    if let Err(e) = renderer.bind_wl_display(&state.display_handle) {
        tracing::info!("EGL wl_display binding unavailable: {e}");
    }
    state.init_dmabuf(&renderer);
    let render_formats = renderer.egl_context().dmabuf_render_formats().clone();

    // cell size is global; probe it once
    let probe = Raster::load(font_px)?;
    state.cell_w = probe.cell_w;
    state.cell_h = probe.cell_h;

    // ── input ──
    let mut libinput =
        Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(session.clone().into());
    libinput
        .udev_assign_seat(&seat)
        .map_err(|_| format!("libinput: cannot assign seat {seat}"))?;
    let input_backend = LibinputInputBackend::new(libinput.clone());
    event_loop
        .handle()
        .insert_source(input_backend, |mut event, _, state| {
            if let InputEvent::DeviceAdded { device } = &mut event {
                configure_device(device);
            }
            state.process_input_event(event)
        })?;

    let backend = Rc::new(RefCell::new(Backend {
        drm,
        gbm,
        renderer,
        render_formats,
        surfaces: HashMap::new(),
        pointers: Pointers::new(),
        libinput,
        font_px,
        active: true,
    }));
    scan(&mut backend.borrow_mut(), state);
    if state.screens.is_empty() {
        return Err("no connected display with a usable CRTC".into());
    }

    // ── vblank: a frame reached the screen ──
    let b = backend.clone();
    event_loop.handle().insert_source(drm_notifier, move |event, _, _| match event {
        DrmEvent::VBlank(crtc) => {
            let mut b = b.borrow_mut();
            if let Some(s) = b.surfaces.get_mut(&crtc) {
                if let Err(e) = s.compositor.frame_submitted() {
                    tracing::warn!("frame_submitted: {e:?}");
                }
                s.pending = false;
            }
        }
        DrmEvent::Error(e) => tracing::error!("drm: {e:?}"),
    })?;

    // ── monitor hotplug ──
    let b = backend.clone();
    let udev = UdevBackend::new(&seat)?;
    event_loop.handle().insert_source(udev, move |event, _, state| {
        if let UdevEvent::Changed { device_id } = event {
            if device_id == drm_dev {
                let mut b = b.borrow_mut();
                if b.active {
                    scan(&mut b, state);
                }
            }
        }
    })?;

    // ── session: VT switches ──
    let b = backend.clone();
    event_loop.handle().insert_source(notifier, move |event, _, state| {
        let mut b = b.borrow_mut();
        match event {
            SessionEvent::PauseSession => {
                tracing::info!("session paused");
                b.active = false;
                b.libinput.suspend();
                b.drm.pause();
            }
            SessionEvent::ActivateSession => {
                tracing::info!("session resumed");
                if b.libinput.resume().is_err() {
                    tracing::error!("libinput resume failed");
                }
                if let Err(e) = b.drm.activate(false) {
                    tracing::error!("drm activate: {e}");
                }
                for s in b.surfaces.values_mut() {
                    if let Err(e) = s.compositor.reset_state() {
                        tracing::warn!("reset_state: {e}");
                    }
                    s.layer.invalidate();
                    s.overlay.invalidate();
                    s.pending = false;
                }
                b.active = true;
                // monitors may have changed while we were away
                scan(&mut b, state);
            }
        }
    })?;

    // ── render tick ──
    let b = backend;
    event_loop
        .handle()
        .insert_source(Timer::immediate(), move |_, _, state| {
            render_all(&mut b.borrow_mut(), state);
            TimeoutAction::ToDuration(FRAME)
        })?;

    Ok(())
}

/// Bring surfaces in line with connected connectors.
fn scan(b: &mut Backend, state: &mut Nan) {
    let Ok(res) = b.drm.resource_handles() else {
        return;
    };
    let connected: Vec<connector::Info> = res
        .connectors()
        .iter()
        .filter_map(|h| b.drm.get_connector(*h, true).ok())
        .filter(|c| c.state() == connector::State::Connected && !c.modes().is_empty())
        .collect();

    // unplugged
    let gone: Vec<crtc::Handle> = b
        .surfaces
        .iter()
        .filter(|(_, s)| !connected.iter().any(|c| c.handle() == s.connector))
        .map(|(c, _)| *c)
        .collect();
    for crtc in gone {
        if let Some(s) = b.surfaces.remove(&crtc) {
            tracing::info!("output {} disconnected", s.output.name());
            state.remove_screen(&s.output);
            state.display_handle.remove_global::<Nan>(s.global);
        }
    }

    // plugged in; internal panel first so it gets the leftmost slot
    let mut new: Vec<&connector::Info> = connected
        .iter()
        .filter(|c| !b.surfaces.values().any(|s| s.connector == c.handle()))
        .collect();
    new.sort_by_key(|c| c.interface() != connector::Interface::EmbeddedDisplayPort);
    for conn in new {
        if let Err(e) = add_output(b, state, conn, &res) {
            tracing::warn!("{}-{}: {e}", conn.interface().as_str(), conn.interface_id());
        }
    }
}

fn add_output(
    b: &mut Backend,
    state: &mut Nan,
    conn: &connector::Info,
    res: &smithay::reexports::drm::control::ResourceHandles,
) -> Result<(), Err> {
    let crtc = conn
        .encoders()
        .iter()
        .filter_map(|e| b.drm.get_encoder(*e).ok())
        .flat_map(|enc| res.filter_crtcs(enc.possible_crtcs()))
        .find(|c| !b.surfaces.contains_key(c))
        .ok_or("no free CRTC")?;
    let mode = conn
        .modes()
        .iter()
        .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
        .copied()
        .unwrap_or(conn.modes()[0]);

    let surface = b.drm.create_surface(crtc, mode, &[conn.handle()])?;
    let name = format!("{}-{}", conn.interface().as_str(), conn.interface_id());
    let (pw, ph) = conn.size().unwrap_or((0, 0));
    let output = Output::new(
        name.clone(),
        PhysicalProperties {
            size: (pw as i32, ph as i32).into(),
            subpixel: Subpixel::Unknown,
            make: "NaN".into(),
            model: name.clone(),
        },
    );
    let wl_mode = WlMode::from(mode);
    let global = output.create_global::<Nan>(&state.display_handle);
    output.set_preferred(wl_mode);

    let allocator = GbmAllocator::new(b.gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
    let exporter = GbmFramebufferExporter::new(b.gbm.clone(), None);
    let mut planes = b.drm.planes(&crtc)?;
    planes.overlay.clear();
    let compositor = DrmCompositor::new(
        &output,
        surface,
        Some(planes),
        allocator,
        exporter,
        [Fourcc::Argb8888, Fourcc::Xrgb8888],
        b.render_formats.clone(),
        b.drm.cursor_size(),
        Some(b.gbm.clone()),
    )
    .map_err(|e| format!("drm compositor: {e:?}"))?;

    // position is assigned by add_screen (screens are packed left to right)
    let x = state.screens.iter().map(|s| s.origin.x + s.size.0).max().unwrap_or(0);
    output.change_current_state(Some(wl_mode), None, None, Some((x, 0).into()));
    state.add_screen(output.clone(), wl_mode.size.w, wl_mode.size.h);
    tracing::info!("output {name} {}x{}@{} at x={x}", wl_mode.size.w, wl_mode.size.h, wl_mode.refresh);

    b.surfaces.insert(
        crtc,
        Surface {
            connector: conn.handle(),
            compositor,
            output,
            global,
            layer: GridLayer::new(Raster::load(b.font_px)?),
            overlay: GridLayer::new(Raster::load(b.font_px)?),
            pending: false,
        },
    );
    Ok(())
}

fn render_all(b: &mut Backend, state: &mut Nan) {
    if !b.active {
        return;
    }
    let Backend {
        surfaces, renderer, pointers, ..
    } = b;
    for s in surfaces.values_mut() {
        let Some(si) = state.screen_of(&s.output) else { continue };
        if !s.pending {
            s.layer.update(state, si);
            let show_overlay = s.overlay.update_overlay(state, si);
            let elements = render::elements(state, si, renderer, &s.layer, show_overlay.then_some(&s.overlay), Some(pointers));
            let queued = match s
                .compositor
                .render_frame(renderer, &elements, [0.0, 0.0, 0.0, 1.0], FrameFlags::DEFAULT)
            {
                Ok(result) => !result.is_empty,
                Err(e) => {
                    tracing::warn!("render {}: {e:?}", s.output.name());
                    false
                }
            };
            if queued {
                match s.compositor.queue_frame(()) {
                    Ok(()) => s.pending = true,
                    Err(e) => tracing::warn!("queue_frame: {e:?}"),
                }
            }
        }
        render::send_frames(state, si, &s.output);
    }
    state.space.refresh();
    state.popups.cleanup();
    let _ = state.display_handle.flush_clients();
}

/// Touchpads: tap to click, tap-and-drag, natural scrolling, no taps while typing.
fn configure_device(device: &mut smithay::reexports::input::Device) {
    if device.config_tap_finger_count() == 0 {
        return;
    }
    let _ = device.config_tap_set_enabled(true);
    let _ = device.config_tap_set_drag_enabled(true);
    let _ = device.config_dwt_set_enabled(true);
    if device.config_scroll_has_natural_scroll() {
        let _ = device.config_scroll_set_natural_scroll_enabled(true);
    }
    tracing::info!("touchpad {}: tap, drag, natural scroll", device.name());
}
