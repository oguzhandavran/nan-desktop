//! Nested backend: NaNDE runs as a window inside another Wayland/X11 session.

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{damage::OutputDamageTracker, gles::GlesRenderer, ExportMem},
        winit::{self, WinitEvent},
    },
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::calloop::EventLoop,
    utils::{Rectangle, Transform},
};

use crate::grid::Raster;
use crate::render;
use crate::state::Nan;

pub fn init(event_loop: &mut EventLoop<Nan>, state: &mut Nan, font_px: f32) -> Result<(), Box<dyn std::error::Error>> {
    let (mut backend, winit) = winit::init::<GlesRenderer>()?;
    let size = backend.window_size();
    let mode = Mode { size, refresh: 60_000 };
    let output = Output::new(
        "nande-winit".into(),
        PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "NaN".into(),
            model: "nested".into(),
        },
    );
    let _global = output.create_global::<Nan>(&state.display_handle);
    output.change_current_state(Some(mode), Some(Transform::Flipped180), None, Some((0, 0).into()));
    output.set_preferred(mode);

    state.init_dmabuf(backend.renderer());
    // the cell grid in logical pixels; the layers draw it at the screen's scale
    let probe = Raster::load(font_px)?;
    state.cell_w = probe.cell_w;
    state.cell_h = probe.cell_h;
    state.add_screen(output.clone(), size.w, size.h, (0, 0));
    state.outman.known = vec![crate::outman::OutputInfo {
        name: output.name(),
        make: "NaN".into(),
        model: "nested".into(),
        physical: (0, 0),
        modes: vec![(mode.size.w, mode.size.h, mode.refresh, true)],
    }];

    let scale = state.screens.last().map(|s| s.scale).unwrap_or(1.0);
    let (mut layer, mut overlay) = render::grid_layers(font_px, scale)?;
    let mut damage_tracker = OutputDamageTracker::from_output(&output);
    // dev aid: NANDE_SHOT=/path.ppm dumps one frame ~3s after start
    let mut shot = std::env::var("NANDE_SHOT").ok();
    let mut frames: u64 = 0;
    // frames are paced to 60 per second: a host without vsync (Xvfb in CI)
    // would otherwise have us redraw in a busy loop
    let backend = std::rc::Rc::new(std::cell::RefCell::new(backend));
    let paced = backend.clone();
    let due = std::rc::Rc::new(std::cell::Cell::new(false));
    let handle = event_loop.handle();

    event_loop.handle().insert_source(winit, move |event, _, state| match event {
        WinitEvent::Resized { size, .. } => {
            output.change_current_state(Some(Mode { size, refresh: 60_000 }), None, None, None);
            state.resize_screen(&output, size.w, size.h);
        }
        WinitEvent::Input(event) => state.process_input_event(event),
        WinitEvent::Redraw => {
            let Some(si) = state.screen_of(&output) else { return };
            let mut backend = backend.borrow_mut();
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
                        // a new scale changes what the damage tracker remembers
                        damage_tracker = OutputDamageTracker::from_output(&output);
                    }
                    (Err(e), _) | (_, Err(e)) => tracing::warn!("font {px}: {e}"),
                }
            }
            if std::mem::take(&mut state.redraw_all) {
                damage_tracker = OutputDamageTracker::from_output(&output);
            }
            let size = backend.window_size();
            layer.update(state, si);
            let show_overlay = overlay.update_overlay(state, si);
            state.observe_panels(si, overlay.grid(), layer.grid());
            {
                let (renderer, mut framebuffer) = backend.bind().unwrap();
                // the host draws the pointer when nested
                let elements = render::elements(state, si, renderer, &layer, show_overlay.then_some(&overlay), None);
                crate::capture::process(state, si, renderer, &elements);
                if let Err(e) = damage_tracker.render_output(renderer, &mut framebuffer, 0, &elements, state.filter.clear(crate::theme::clear_color())) {
                    tracing::warn!("render failed: {e:?}");
                }
                frames += 1;
                if frames == 180 {
                    if let Some(path) = shot.take() {
                        dump_frame(renderer, &framebuffer, size.w, size.h, &path);
                    }
                }
            }
            let _ = backend.submit(Some(&[Rectangle::from_size(size)]));
            crate::perf::frame(started.elapsed());
            // presentation-time: the host gives no vblank times, "now" is close enough
            {
                use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::Kind;
                let mut fb = smithay::desktop::utils::OutputPresentationFeedback::new(&output);
                for t in &state.screens[si].tiles {
                    t.window.take_presentation_feedback(&mut fb, |_, _| Some(output.clone()), |_, _| Kind::empty());
                }
                let now = smithay::utils::Clock::<smithay::utils::Monotonic>::new().now();
                fb.presented(now, smithay::wayland::presentation::Refresh::fixed(std::time::Duration::from_micros(16_667)), 0, Kind::empty());
            }

            render::send_frames(state, si, &output);
            state.lock_blanked(si);
            state.release_barriers(si);
            state.space.refresh();
            state.popups.cleanup();
            let _ = state.display_handle.flush_clients();
            const FRAME: std::time::Duration = std::time::Duration::from_micros(16_667);
            let left = FRAME.saturating_sub(started.elapsed());
            if left.is_zero() {
                backend.window().request_redraw();
            } else if !due.get() {
                due.set(true);
                let (paced, due) = (paced.clone(), due.clone());
                let timer = smithay::reexports::calloop::timer::Timer::from_duration(left);
                let _ = handle.insert_source(timer, move |_, _, _| {
                    due.set(false);
                    paced.borrow().window().request_redraw();
                    smithay::reexports::calloop::timer::TimeoutAction::Drop
                });
            }
        }
        WinitEvent::CloseRequested => state.loop_signal.stop(),
        _ => {}
    })?;
    Ok(())
}

fn dump_frame(
    renderer: &mut GlesRenderer,
    fb: &<GlesRenderer as smithay::backend::renderer::RendererSuper>::Framebuffer<'_>,
    w: i32,
    h: i32,
    path: &str,
) {
    let result = renderer
        .copy_framebuffer(fb, Rectangle::from_size((w, h).into()), Fourcc::Abgr8888)
        .and_then(|m| renderer.map_texture(&m).map(|b| b.to_vec()));
    match result {
        Ok(rgba) => {
            let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
            // GL reads bottom-up
            for row in rgba.chunks_exact((w * 4) as usize).rev() {
                for px in row.chunks_exact(4) {
                    out.extend_from_slice(&px[..3]);
                }
            }
            match std::fs::write(path, out) {
                Ok(()) => tracing::info!("frame dumped to {path}"),
                Err(e) => tracing::warn!("dump {path}: {e}"),
            }
        }
        Err(e) => tracing::warn!("frame dump failed: {e:?}"),
    }
}
