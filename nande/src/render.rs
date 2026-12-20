//! Backend-independent scene for one screen: pointer, popups, windows
//! (cropped to their tile), and the ASCII grid layer at the back.

use std::time::Duration;

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
                utils::{CropRenderElement, RescaleRenderElement},
                Kind,
            },
            gles::GlesRenderer,
        },
    },
    desktop::{utils::send_frames_surface_tree, PopupManager},
    input::pointer::{CursorIcon, CursorImageStatus, CursorImageSurfaceData},
    output::Output,
    render_elements,
    utils::{IsAlive, Logical, Physical, Point, Rectangle, Scale, Transform},
    wayland::compositor::with_states,
};

use crate::desktop;
use crate::filter::Filtered;
use crate::grid::{Grid, Raster};
use crate::state::Nan;

render_elements! {
    pub NanElement<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Cropped=CropRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    Memory=MemoryRenderBufferRenderElement<GlesRenderer>,
    // the magnifier: the same, scaled around the pointer
    ZSurface=RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    ZCropped=RescaleRenderElement<CropRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>,
    ZMemory=RescaleRenderElement<MemoryRenderBufferRenderElement<GlesRenderer>>,
    // windows through the app filter (filter.rs), and their popups
    Filtered=Filtered<CropRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>,
    FilteredPopup=Filtered<WaylandSurfaceRenderElement<GlesRenderer>>,
    ZFiltered=RescaleRenderElement<Filtered<CropRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>>,
    ZFilteredPopup=RescaleRenderElement<Filtered<WaylandSurfaceRenderElement<GlesRenderer>>>,
}

/// CPU-side ASCII layer, re-rasterized only where cells change.
pub struct GridLayer {
    pub raster: Raster,
    buffer: MemoryRenderBuffer,
    prev: Option<Grid>,
    size: (i32, i32),
    /// The grid's size in logical pixels: the buffer (rasterized at the
    /// screen's scale) is drawn stretched to it.
    logical: (i32, i32),
}

/// The two grid layers of a screen: the font at the screen's scale, so the
/// text stays sharp. The cell grid itself stays in logical pixels (`state.cell_w`).
pub fn grid_layers(px: f32, scale: f64) -> Result<(GridLayer, GridLayer), String> {
    let px = px * scale as f32;
    Ok((GridLayer::new(Raster::load(px)?), GridLayer::new(Raster::load(px)?)))
}

impl GridLayer {
    pub fn new(raster: Raster) -> Self {
        Self {
            raster,
            buffer: MemoryRenderBuffer::new(Fourcc::Argb8888, (1, 1), 1, Transform::Normal, None),
            prev: None,
            size: (0, 0),
            logical: (1, 1),
        }
    }

    fn resize(&mut self, cols: i32, rows: i32) {
        let size = (cols.max(1) * self.raster.cell_w, rows.max(1) * self.raster.cell_h);
        if size != self.size {
            self.buffer = MemoryRenderBuffer::new(Fourcc::Argb8888, size, 1, Transform::Normal, None);
            self.prev = None;
            self.size = size;
        }
    }

    /// The whole buffer: drawn stretched over `logical`.
    fn src(&self) -> Rectangle<f64, Logical> {
        Rectangle::from_size((self.size.0.max(1) as f64, self.size.1.max(1) as f64).into())
    }

    /// Force a full redraw (e.g. after a VT switch).
    pub fn invalidate(&mut self) {
        self.prev = None;
    }

    /// Re-compose screen `si` and upload changed cells.
    pub fn update(&mut self, state: &Nan, si: usize) {
        self.update_with(state, si, desktop::compose(state, si));
    }

    /// Overlay variant. Returns false if the overlay is empty (skip drawing it).
    pub fn update_overlay(&mut self, state: &Nan, si: usize) -> bool {
        let grid = crate::overlay::compose(state, si);
        let visible = !grid.is_clear();
        self.update_with(state, si, grid);
        visible
    }

    fn update_with(&mut self, state: &Nan, si: usize, grid: Grid) {
        let s = &state.screens[si];
        self.resize(s.cols, s.rows);
        self.logical = (s.cols.max(1) * state.cell_w, s.rows.max(1) * state.cell_h);
        if self.prev.as_ref() == Some(&grid) {
            return;
        }
        let raster = &mut self.raster;
        let prev = self.prev.as_ref();
        let mut ctx = self.buffer.render();
        let _ = ctx.draw(|buf| Ok::<_, ()>(raster.draw(&grid, prev, buf)));
        drop(ctx);
        self.prev = Some(grid);
    }
}

// ── pointer art: X outline, . fill ──

fn pointer_buffer(shape: crate::cursors::Shape) -> MemoryRenderBuffer {
    let a = crate::cursors::art(shape);
    // RGBA -> little-endian ARGB8888 (B G R A in memory)
    let px: Vec<u8> = a.rgba(1).chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    MemoryRenderBuffer::from_slice(&px, Fourcc::Argb8888, (a.width() as i32, a.height() as i32), 1, Transform::Normal, None)
}

pub struct Pointers {
    shapes: Vec<(crate::cursors::Shape, MemoryRenderBuffer, Point<i32, Physical>)>,
}

impl Pointers {
    pub fn new() -> Self {
        let shapes = crate::cursors::ALL
            .iter()
            .map(|&s| {
                let hot = crate::cursors::art(s).hot;
                (s, pointer_buffer(s), Point::from((hot.0 as i32, hot.1 as i32)))
            })
            .collect();
        Self { shapes }
    }

    fn get(&self, icon: CursorIcon) -> (&MemoryRenderBuffer, Point<i32, Physical>) {
        let want = crate::cursors::shape_for(icon);
        let e = self.shapes.iter().find(|e| e.0 == want).unwrap_or(&self.shapes[0]);
        (&e.1, e.2)
    }
}

fn pointer_elements(state: &Nan, renderer: &mut GlesRenderer, pointers: &Pointers, pos: Point<i32, Physical>, scale: f64) -> Vec<NanElement> {
    let mut out = Vec::new();
    let named = |icon: CursorIcon| pointers.get(icon);
    let (buf, hot) = match &state.cursor_status {
        CursorImageStatus::Hidden => return out,
        CursorImageStatus::Surface(s) if s.alive() => {
            let hotspot = with_states(s, |st| {
                st.data_map
                    .get::<CursorImageSurfaceData>()
                    .map(|d| d.lock().unwrap().hotspot)
                    .unwrap_or_default()
            });
            let at = pos - Point::from(((hotspot.x as f64 * scale).round() as i32, (hotspot.y as f64 * scale).round() as i32));
            out.extend(render_elements_from_surface_tree(renderer, s, at, scale, 1.0, Kind::Cursor));
            return out;
        }
        CursorImageStatus::Named(icon) => named(*icon),
        CursorImageStatus::Surface(_) => named(CursorIcon::Default),
    };
    let at = pos.to_f64() - hot.to_f64().upscale(scale);
    match MemoryRenderBufferRenderElement::from_buffer(renderer, at, buf, None, None, None, Kind::Cursor) {
        Ok(e) => out.push(NanElement::Memory(e)),
        Err(e) => tracing::warn!("pointer upload failed: {e:?}"),
    }
    out
}

/// Front-to-back element list for screen `si`.
pub fn elements(
    state: &Nan,
    si: usize,
    renderer: &mut GlesRenderer,
    layer: &GridLayer,
    overlay: Option<&GridLayer>,
    pointers: Option<&Pointers>,
) -> Vec<NanElement> {
    let out = scene(state, si, renderer, layer, overlay, pointers);
    // the magnifier: everything scaled around the pointer, so what is under
    // the pointer stays under it and clicks land where they look
    if state.zoom <= 1.0 || state.lock.is_some() || state.screen_at(state.pointer_loc) != Some(si) {
        return out;
    }
    let at: Point<i32, Physical> = (state.pointer_loc - state.screens[si].origin.to_f64()).to_physical(state.screens[si].scale).to_i32_round();
    let scale = Scale::from(state.zoom);
    out.into_iter()
        .map(|e| match e {
            NanElement::Surface(e) => NanElement::ZSurface(RescaleRenderElement::from_element(e, at, scale)),
            NanElement::Cropped(e) => NanElement::ZCropped(RescaleRenderElement::from_element(e, at, scale)),
            NanElement::Memory(e) => NanElement::ZMemory(RescaleRenderElement::from_element(e, at, scale)),
            NanElement::Filtered(e) => NanElement::ZFiltered(RescaleRenderElement::from_element(e, at, scale)),
            NanElement::FilteredPopup(e) => NanElement::ZFilteredPopup(RescaleRenderElement::from_element(e, at, scale)),
            other => other,
        })
        .collect()
}

fn scene(
    state: &Nan,
    si: usize,
    renderer: &mut GlesRenderer,
    layer: &GridLayer,
    overlay: Option<&GridLayer>,
    pointers: Option<&Pointers>,
) -> Vec<NanElement> {
    let scale = Scale::from(state.screens[si].scale);
    let screen = &state.screens[si];
    let origin = screen.origin;
    let mut out: Vec<NanElement> = Vec::new();

    if let Some(p) = pointers {
        if state.screen_at(state.pointer_loc) == Some(si) {
            let pos = (state.pointer_loc - origin.to_f64()).to_physical(scale).to_i32_round();
            out.extend(pointer_elements(state, renderer, p, pos, screen.scale));
        }
    }

    // the overview's (and alt+tab's) live windows sit in front of its panel
    if (state.overview.is_some() || state.switcher.is_some()) && si == state.active && state.lock.is_none() {
        out.extend(thumbnails(state, renderer));
    }

    if let Some(o) = overlay {
        match MemoryRenderBufferRenderElement::from_buffer(renderer, (0.0, 0.0), &o.buffer, None, Some(o.src()), Some(o.logical.into()), Kind::Unspecified) {
            Ok(e) => out.push(NanElement::Memory(e)),
            Err(e) => tracing::warn!("overlay upload failed: {e:?}"),
        }
    }

    // locked: the opaque lock grid only, never client content
    if state.lock.is_some() {
        return out;
    }

    // the picture viewer covers the active screen: picture, then a dark backdrop
    if let (Some(v), true) = (&state.image_view, si == state.active) {
        if let Some((x, y, w, h)) = v.placement(screen.size) {
            if let Some(l) = &v.loaded {
                // the whole texture, stretched to the placement
                let src = Rectangle::from_size((l.size.0 as f64, l.size.1 as f64).into());
                let at = (x * screen.scale, y * screen.scale);
                match MemoryRenderBufferRenderElement::from_buffer(renderer, at, &l.buffer, None, Some(src), Some((w, h).into()), Kind::Unspecified) {
                    Ok(e) => out.push(NanElement::Memory(e)),
                    Err(e) => tracing::warn!("picture upload failed: {e:?}"),
                }
            }
        }
        let one = Rectangle::from_size((1.0, 1.0).into());
        if let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(renderer, (0.0, 0.0), &v.backdrop, None, Some(one), Some(screen.size.into()), Kind::Unspecified) {
            out.push(NanElement::Memory(e));
        }
        return out;
    }

    // the app filter: one setup for the frame, then per window
    let filter = crate::filter::Mode::from_config(state.config.general.app_filter.as_deref()).and_then(|m| {
        let cell = (state.cell_w as f64 * screen.scale, state.cell_h as f64 * screen.scale);
        crate::filter::setup(renderer, m, cell, screen.size.1 as f64 * screen.scale, &state.filter_ids)
    });
    let mut popups: Vec<NanElement> = Vec::new();
    let mut windows = Vec::new();
    for t in &screen.tiles {
        let Some(tl) = t.window.toplevel() else { continue };
        let filtered = filter.as_ref().filter(|_| {
            crate::filter::applies(&crate::state::window_app_id(&t.window), state.config.general.filter_skip.as_deref(), &state.filter_skip)
        });
        let Some(loc) = state.space.element_location(&t.window) else { continue };
        let geo_loc = t.window.geometry().loc;
        // where the surface's (0,0) lands, relative to this screen
        let render_loc: Point<i32, Physical> = (loc - geo_loc - origin).to_physical_precise_round(scale);
        let surface = tl.wl_surface();

        for (popup, offset) in PopupManager::popups_for_surface(surface) {
            let off = (geo_loc + offset - popup.geometry().loc).to_physical_precise_round(scale);
            let elems = render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<_>>(
                renderer,
                popup.wl_surface(),
                render_loc + off,
                scale,
                1.0,
                Kind::Unspecified,
            );
            popups.extend(elems.into_iter().map(|e| match filtered {
                Some(f) => NanElement::FilteredPopup(Filtered::new(e, f, &state.filter_ids)),
                None => NanElement::Surface(e),
            }));
        }

        let crop: Rectangle<i32, Physical> = Rectangle::new(
            (t.area.loc - origin).to_physical_precise_round(scale),
            t.area.size.to_physical_precise_round(scale),
        );
        let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
            render_elements_from_surface_tree(renderer, surface, render_loc, scale, 1.0, Kind::Unspecified);
        windows.extend(
            elems
                .into_iter()
                .filter_map(|e| CropRenderElement::from_element(e, scale, crop))
                .map(|e| match filtered {
                    Some(f) => NanElement::Filtered(Filtered::new(e, f, &state.filter_ids)),
                    None => NanElement::Cropped(e),
                }),
        );
    }
    use smithay::wayland::shell::wlr_layer::Layer;
    let front = crate::layers::layer_elements(&screen.output, &[Layer::Overlay, Layer::Top], renderer, screen.scale);
    out.extend(front.into_iter().map(NanElement::Surface));
    out.extend(popups);
    out.extend(windows);
    let back = crate::layers::layer_elements(&screen.output, &[Layer::Bottom, Layer::Background], renderer, screen.scale);
    out.extend(back.into_iter().map(NanElement::Surface));
    // a fullscreen window hides the desktop entirely (also behind translucent terminals)
    if screen.tiles.iter().any(|t| t.fullscreen) {
        return out;
    }

    match MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        (0.0, 0.0),
        &layer.buffer,
        None,
        Some(layer.src()),
        Some(layer.logical.into()),
        Kind::Unspecified,
    ) {
        Ok(e) => out.push(NanElement::Memory(e)),
        Err(e) => tracing::warn!("grid upload failed: {e:?}"),
    }
    out
}

/// Each window of the overview, scaled into its slot (aspect kept, centred).
fn thumbnails(state: &Nan, renderer: &mut GlesRenderer) -> Vec<NanElement> {
    let mut out = Vec::new();
    let (cw, ch) = (state.cell_w, state.cell_h);
    for (cell, win) in state.overview_thumbs.borrow().iter() {
        let Some(tl) = win.toplevel() else { continue };
        let geo = win.geometry();
        if geo.size.w <= 0 || geo.size.h <= 0 {
            continue;
        }
        // physical pixels on the active screen
        let k = state.screens.get(state.active).map(|s| s.scale).unwrap_or(1.0);
        let px = |v: i32| (v as f64 * k).round() as i32;
        let (tx, ty, tw, th) = (px(cell.x * cw), px(cell.y * ch), px(cell.w * cw), px(cell.h * ch));
        let full = geo.size.to_physical_precise_round(k);
        let s = (tw as f64 / full.w as f64).min(th as f64 / full.h as f64).min(1.0);
        let (dw, dh) = (full.w as f64 * s, full.h as f64 * s);
        let at: Point<i32, Physical> = (tx + ((tw as f64 - dw) / 2.0) as i32, ty + ((th as f64 - dh) / 2.0) as i32).into();
        // the surface's (0,0) so its content starts at `at`, cropped to the content
        let render_loc = at - geo.loc.to_physical_precise_round(k);
        let crop: Rectangle<i32, Physical> = Rectangle::new(at, full);
        let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
            render_elements_from_surface_tree(renderer, tl.wl_surface(), render_loc, Scale::from(k), 1.0, Kind::Unspecified);
        out.extend(
            elems
                .into_iter()
                .filter_map(|e| CropRenderElement::from_element(e, Scale::from(k), crop))
                .map(|e| NanElement::ZCropped(RescaleRenderElement::from_element(e, at, Scale::from(s)))),
        );
    }
    out
}

/// Frame callbacks for everything shown on screen `si`.
pub fn send_frames(state: &Nan, si: usize, output: &Output) {
    let now = state.start_time.elapsed();
    for t in &state.screens[si].tiles {
        t.window.send_frame(output, now, Some(Duration::ZERO), |_, _| Some(output.clone()));
    }
    // windows shown live in the overview keep drawing too
    if (state.overview.is_some() || state.switcher.is_some()) && si == state.active {
        for (_, w) in state.overview_thumbs.borrow().iter() {
            w.send_frame(output, now, Some(Duration::ZERO), |_, _| Some(output.clone()));
        }
    }
    crate::layers::send_layer_frames(output, now);
    if let CursorImageStatus::Surface(s) = &state.cursor_status {
        if state.screen_at(state.pointer_loc) == Some(si) {
            send_frames_surface_tree(s, output, now, Some(Duration::ZERO), |_, _| Some(output.clone()));
        }
    }
}

