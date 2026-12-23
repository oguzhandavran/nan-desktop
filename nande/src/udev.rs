//! TTY backend: libseat session, DRM/KMS outputs, libinput input.
//! One GPU; every connected connector becomes a screen, with hotplug.

use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc, time::Duration};

use smithay::utils::Transform;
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

/// Frames carry the presentation feedback of what they show (presentation-time).
type Feedback = Option<smithay::desktop::utils::OutputPresentationFeedback>;
type Compositor = DrmCompositor<GbmAllocator<DrmDeviceFd>, GbmFramebufferExporter<DrmDeviceFd>, Feedback, DrmDeviceFd>;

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
    /// variable refresh can be switched without a modeset
    vrr_ok: bool,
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

impl crate::lease::LeaseDevice for Backend {
    fn drm(&self) -> &DrmDevice {
        &self.drm
    }
    fn used_crtcs(&self) -> Vec<crtc::Handle> {
        self.surfaces.keys().copied().collect()
    }
}

type Err = Box<dyn std::error::Error>;

pub fn init(event_loop: &mut EventLoop<Nan>, state: &mut Nan, font_px: f32) -> Result<(), Err> {
    // ── session ──
    let (mut session, notifier) = LibSeatSession::new().map_err(|e| format!("libseat: {e}"))?;
    // libseat opened the session on logind's seat for us (XDG_SEAT); every
    // device below is looked up on that seat only (udev ID_SEAT, see seat.rs)
    let seat = session.seat();
    tracing::info!("seat {seat}");
    state.session = Some(session.clone());

    // ── gpu ──
    let gpu: PathBuf = match std::env::var("NANDE_DRM_DEVICE") {
        Ok(p) => {
            let p = PathBuf::from(p);
            crate::seat::check_gpu(&p, &seat)?;
            p
        }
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
    // explicit sync where the kernel can wait on syncobjs (NANDE_NO_SYNCOBJ=1 turns it off)
    if std::env::var_os("NANDE_NO_SYNCOBJ").is_none() && smithay::wayland::drm_syncobj::supports_syncobj_eventfd(&fd) {
        state.syncobj_state = Some(smithay::wayland::drm_syncobj::DrmSyncobjState::new::<Nan>(&state.display_handle, fd.clone()));
        tracing::info!("explicit sync (linux-drm-syncobj-v1) on");
    }
    let gbm = GbmDevice::new(fd)?;
    let drm_dev = drm.device_id();

    // SAFETY: the GBM device (and the DRM fd under it) is kept in the backend
    // state for as long as the display and renderer live
    let display = unsafe { EGLDisplay::new(gbm.clone())? };
    let context = EGLContext::new(&display)?;
    // SAFETY: the context is fresh and only made current on this (the main) thread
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
            match &mut event {
                InputEvent::DeviceAdded { device } => state.add_input_device(device),
                InputEvent::DeviceRemoved { device } => state.remove_input_device(device),
                _ => {}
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
    let device: Rc<RefCell<dyn crate::lease::LeaseDevice>> = backend.clone();
    state.drm_lease = crate::lease::Lease::new(&state.display_handle, device);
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
                match s.compositor.frame_submitted() {
                    Ok(Some(Some(mut fb))) => {
                        let now = smithay::utils::Clock::<smithay::utils::Monotonic>::new().now();
                        let refresh = s
                            .output
                            .current_mode()
                            .filter(|m| m.refresh > 0)
                            .map(|m| smithay::wayland::presentation::Refresh::fixed(Duration::from_nanos(1_000_000_000_000 / m.refresh as u64)))
                            .unwrap_or(smithay::wayland::presentation::Refresh::Unknown);
                        use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind;
                        fb.presented(now, refresh, 0, Kind::Vsync);
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!("frame_submitted: {e:?}"),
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
                // leases cannot outlive our hold on the GPU
                if let Some(l) = state.drm_lease.as_mut() {
                    l.state.suspend();
                }
            }
            SessionEvent::ActivateSession => {
                tracing::info!("session resumed");
                if b.libinput.resume().is_err() {
                    tracing::error!("libinput resume failed");
                }
                if let Some(l) = state.drm_lease.as_mut() {
                    l.state.resume::<Nan>();
                }
                if let Err(e) = b.drm.activate(false) {
                    tracing::error!("drm activate: {e}");
                }
                // the VT we came back from may have left its own gamma
                state.gamma.dirty = true;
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
    // VR headsets are offered for lease, never made screens
    let (headsets, connected): (Vec<connector::Info>, Vec<connector::Info>) =
        connected.into_iter().partition(|c| crate::lease::non_desktop(&b.drm, c.handle()));
    if let Some(l) = state.drm_lease.as_mut() {
        let named: Vec<(connector::Handle, String)> =
            headsets.iter().map(|c| (c.handle(), format!("{}-{}", c.interface().as_str(), c.interface_id()))).collect();
        l.sync(&named);
    }

    // what is plugged in, on or off (for wlr-output-management)
    state.outman.known = connected
        .iter()
        .map(|c| crate::outman::OutputInfo {
            name: format!("{}-{}", c.interface().as_str(), c.interface_id()),
            make: "NaN".into(),
            model: format!("{}-{}", c.interface().as_str(), c.interface_id()),
            physical: c.size().map(|(w, h)| (w as i32, h as i32)).unwrap_or((0, 0)),
            modes: c
                .modes()
                .iter()
                .map(|m| {
                    let wl = WlMode::from(*m);
                    (wl.size.w, wl.size.h, wl.refresh, m.mode_type().contains(ModeTypeFlags::PREFERRED))
                })
                .collect(),
        })
        .collect();
    state.outman.dirty = true;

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
            state.gamma_output_gone(&s.output);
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
    let name = format!("{}-{}", conn.interface().as_str(), conn.interface_id());
    let conf = state.output_conf(&name);
    if conf.as_ref().and_then(|c| c.enabled) == Some(false) {
        tracing::info!("output {name} is turned off");
        return Ok(());
    }
    let mode = pick_mode(conn.modes(), conf.as_ref()).ok_or("connector offers no modes")?;
    let surface = b.drm.create_surface(crtc, mode, &[conn.handle()])?;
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

    // the configured position, or packed right of the others
    let transform = conf.as_ref().and_then(|c| c.transform()).unwrap_or(Transform::Normal);
    let at = conf
        .as_ref()
        .and_then(|c| c.position)
        .map(|[x, y]| (x, y))
        .unwrap_or_else(|| (state.screens.iter().map(|s| s.origin.x + s.size.0).max().unwrap_or(0), 0));
    output.change_current_state(Some(wl_mode), Some(transform), None, Some(at.into()));
    let size = transform.transform_size(wl_mode.size);
    state.add_screen(output.clone(), size.w, size.h, at);
    let gamma_len = b.drm.get_crtc(crtc).map(|c| c.gamma_length()).unwrap_or(0);
    state.gamma.sizes.insert(name.clone(), gamma_len);
    state.gamma.dirty = true;
    tracing::info!("output {name} {}x{}@{} at {at:?} {transform:?}", wl_mode.size.w, wl_mode.size.h, wl_mode.refresh);

    // VRR only where it switches without a modeset (no blank flash)
    let vrr_ok = matches!(compositor.vrr_supported(conn.handle()), Ok(smithay::backend::drm::VrrSupport::Supported));
    if vrr_ok {
        tracing::info!("output {name} supports variable refresh");
    }
    let scale = state.screens.last().map(|s| s.scale).unwrap_or(1.0);
    let layers = crate::render::grid_layers(b.font_px, scale)?;
    b.surfaces.insert(
        crtc,
        Surface {
            vrr_ok,
            connector: conn.handle(),
            compositor,
            output,
            global,
            layer: layers.0,
            overlay: layers.1,
            pending: false,
        },
    );
    Ok(())
}

/// Presentation feedback of every surface drawn on this screen.
fn presentation_feedback(state: &Nan, si: usize, output: &Output) -> smithay::desktop::utils::OutputPresentationFeedback {
    use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind;
    let mut fb = smithay::desktop::utils::OutputPresentationFeedback::new(output);
    let o = output.clone();
    for t in &state.screens[si].tiles {
        t.window.take_presentation_feedback(&mut fb, |_, _| Some(o.clone()), |_, _| Kind::empty());
    }
    let map = smithay::desktop::layer_map_for_output(output);
    for l in map.layers() {
        l.take_presentation_feedback(&mut fb, |_, _| Some(o.clone()), |_, _| Kind::empty());
    }
    fb
}

/// The configured mode if the monitor has it (closest refresh), else the preferred one.
/// None when the connector lists no modes (it is going away).
fn pick_mode(modes: &[smithay::reexports::drm::control::Mode], conf: Option<&crate::config::OutputConf>) -> Option<smithay::reexports::drm::control::Mode> {
    let preferred = modes.iter().find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED)).or(modes.first()).copied()?;
    let Some((w, h, hz)) = conf.and_then(|c| c.mode()) else { return Some(preferred) };
    let same: Vec<_> = modes.iter().filter(|m| m.size() == (w, h)).copied().collect();
    let pick = match hz {
        Some(hz) => same.iter().min_by(|a, b| (a.vrefresh() as f32 - hz).abs().total_cmp(&(b.vrefresh() as f32 - hz).abs())).copied(),
        None => same.iter().max_by_key(|m| (m.mode_type().contains(ModeTypeFlags::PREFERRED), m.vrefresh())).copied(),
    };
    Some(pick.unwrap_or_else(|| {
        tracing::warn!("mode {w}x{h} not offered; using the preferred one");
        preferred
    }))
}

/// The config's [[output]] sections changed: apply mode, position and
/// transform to running outputs, drop disabled ones, add enabled ones.
fn reconfigure(b: &mut Backend, state: &mut Nan) {
    let crtcs: Vec<crtc::Handle> = b.surfaces.keys().copied().collect();
    for crtc in crtcs {
        let (conn_handle, output) = {
            let s = &b.surfaces[&crtc];
            (s.connector, s.output.clone())
        };
        let name = output.name();
        let conf = state.output_conf(&name);
        if conf.as_ref().and_then(|c| c.enabled) == Some(false) {
            if let Some(s) = b.surfaces.remove(&crtc) {
                tracing::info!("output {name} turned off");
                state.gamma_output_gone(&s.output);
                state.remove_screen(&s.output);
                state.display_handle.remove_global::<Nan>(s.global);
            }
            continue;
        }
        let Ok(info) = b.drm.get_connector(conn_handle, false) else { continue };
        let Some(mode) = pick_mode(info.modes(), conf.as_ref()) else { continue };
        let wl_mode = WlMode::from(mode);
        let s = b.surfaces.get_mut(&crtc).unwrap();
        if output.current_mode() != Some(wl_mode) {
            if let Err(e) = s.compositor.use_mode(mode) {
                tracing::warn!("output {name}: mode change failed: {e:?}");
                continue;
            }
            output.set_preferred(wl_mode);
        }
        let transform = conf.as_ref().and_then(|c| c.transform()).unwrap_or(Transform::Normal);
        let at = conf.as_ref().and_then(|c| c.position).map(|[x, y]| (x, y)).unwrap_or_else(|| {
            let o = state.screens.iter().find(|sc| sc.output == output).map(|sc| sc.origin).unwrap_or_default();
            (o.x, o.y)
        });
        output.change_current_state(Some(wl_mode), Some(transform), None, Some(at.into()));
        let size = transform.transform_size(wl_mode.size);
        state.resize_screen(&output, size.w, size.h);
        state.move_screen(&output, at);
        tracing::info!("output {name} now {}x{}@{} at {at:?} {transform:?}", wl_mode.size.w, wl_mode.size.h, wl_mode.refresh);
    }
    // a changed scale: new logical sizes, the grid rasterized anew (font_change)
    state.rescale();
    scan(b, state);
}

fn render_all(b: &mut Backend, state: &mut Nan) {
    if !b.active {
        return;
    }
    if std::mem::take(&mut state.outputs_changed) {
        reconfigure(b, state);
    }
    if let Some(px) = state.font_change.take() {
        let cell = match Raster::load(px) {
            Ok(probe) => Some((probe.cell_w, probe.cell_h)),
            Err(e) => {
                tracing::warn!("font {px}: {e}");
                None
            }
        };
        for s in b.surfaces.values_mut().filter(|_| cell.is_some()) {
            let scale = state.screen_of(&s.output).map(|si| state.screens[si].scale).unwrap_or(1.0);
            match crate::render::grid_layers(px, scale) {
                Ok((a, o)) => {
                    s.layer = a;
                    s.overlay = o;
                }
                Err(e) => tracing::warn!("font {px}: {e}"),
            }
        }
        if let Some((cw, ch)) = cell {
            b.font_px = px;
            state.set_cell_size(px, cw, ch);
        }
    }
    if std::mem::take(&mut state.gamma.dirty) {
        for (crtc, s) in &b.surfaces {
            if let Some(r) = state.gamma_for(&s.output.name()) {
                let n = r.len() / 3;
                if let Err(e) = b.drm.set_gamma(*crtc, &r[..n], &r[n..2 * n], &r[2 * n..]) {
                    tracing::warn!("gamma on {}: {e}", s.output.name());
                }
            }
        }
    }
    if std::mem::take(&mut state.redraw_all) {
        for s in b.surfaces.values_mut() {
            s.compositor.reset_buffers();
        }
    }
    let Backend {
        surfaces, renderer, pointers, ..
    } = b;
    for s in surfaces.values_mut() {
        let Some(si) = state.screen_of(&s.output) else { continue };
        if s.vrr_ok {
            let want = state.vrr_wanted(si);
            if want != s.compositor.vrr_enabled() {
                match s.compositor.use_vrr(want) {
                    Ok(()) => tracing::info!("vrr {} on {}", if want { "on" } else { "off" }, s.output.name()),
                    Err(e) => {
                        tracing::warn!("vrr on {}: {e:?}", s.output.name());
                        s.vrr_ok = false;
                    }
                }
            }
        }
        if !s.pending {
            let started = std::time::Instant::now();
            s.layer.update(state, si);
            let show_overlay = s.overlay.update_overlay(state, si);
            state.observe_panels(si, s.overlay.grid(), s.layer.grid());
            // a color pick reads this frame: leave the cursor out of it
            let cursor = (!crate::capture::picking(state, &s.output)).then_some(&*pointers);
            let elements = render::elements(state, si, renderer, &s.layer, show_overlay.then_some(&s.overlay), cursor);
            crate::capture::process(state, si, renderer, &elements);
            let queued = match s
                .compositor
                .render_frame(renderer, &elements, state.filter.clear(crate::theme::clear_color()), FrameFlags::DEFAULT)
            {
                Ok(result) => !result.is_empty,
                Err(e) => {
                    tracing::warn!("render {}: {e:?}", s.output.name());
                    false
                }
            };
            if queued {
                crate::perf::frame(started.elapsed());
                let fb = presentation_feedback(state, si, &s.output);
                match s.compositor.queue_frame(Some(fb)) {
                    Ok(()) => s.pending = true,
                    Err(e) => tracing::warn!("queue_frame: {e:?}"),
                }
            }
        }
        render::send_frames(state, si, &s.output);
        state.lock_blanked(si);
        state.release_barriers(si);
    }
    state.space.refresh();
    state.popups.cleanup();
    let _ = state.display_handle.flush_clients();
}

