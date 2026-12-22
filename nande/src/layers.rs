//! wlr-layer-shell: bars, launchers, wallpapers and notification daemons
//! from other projects (waybar, fuzzel, swaybg, mako, ...).
//!
//! Stacking, front to back: NaNDE's own overlay (launcher, panels), overlay
//! and top layers, windows, bottom and background layers, the ASCII desktop.
//! Exclusive zones (a bar's strip) shrink the window area. A layer surface
//! that wants the keyboard exclusively gets it while it is mapped; on-demand
//! ones get it when clicked.

use smithay::{
    desktop::{layer_map_for_output, LayerSurface, PopupKind, WindowSurfaceType},
    output::Output,
    reexports::wayland_server::protocol::{wl_output::WlOutput, wl_surface::WlSurface},
    utils::{Logical, Point},
    wayland::shell::{
        wlr_layer::{KeyboardInteractivity, Layer, LayerSurface as WlrLayerSurface, WlrLayerShellHandler, WlrLayerShellState},
        xdg::PopupSurface,
    },
};

use crate::state::Nan;

impl WlrLayerShellHandler for Nan {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.protocols.layer_shell
    }

    fn new_layer_surface(&mut self, surface: WlrLayerSurface, output: Option<WlOutput>, _layer: Layer, namespace: String) {
        let output = output
            .as_ref()
            .and_then(Output::from_resource)
            .or_else(|| self.screens.get(self.active).map(|s| s.output.clone()));
        let Some(output) = output else {
            surface.send_close();
            return;
        };
        tracing::info!("layer surface '{namespace}' on {}", output.name());
        let mut map = layer_map_for_output(&output);
        if let Err(e) = map.map_layer(&LayerSurface::new(surface, namespace)) {
            tracing::warn!("layer surface: {e:?}");
        }
    }

    fn new_popup(&mut self, _parent: WlrLayerSurface, popup: PopupSurface) {
        let _ = self.popups.track_popup(PopupKind::Xdg(popup));
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        for s in &self.screens {
            let mut map = layer_map_for_output(&s.output);
            let found = map.layers().find(|l| l.layer_surface() == &surface).cloned();
            if let Some(l) = found {
                map.unmap_layer(&l);
            }
        }
        if self.layer_focus.as_ref() == Some(surface.wl_surface()) {
            self.layer_focus = None;
        }
        self.relayout();
    }
}
smithay::delegate_layer_shell!(Nan);

/// Render elements for one layer group on a screen, front first.
pub fn layer_elements(
    output: &Output,
    layers: &[Layer],
    renderer: &mut smithay::backend::renderer::gles::GlesRenderer,
    scale: f64,
) -> Vec<smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement<smithay::backend::renderer::gles::GlesRenderer>> {
    use smithay::backend::renderer::element::{surface::render_elements_from_surface_tree, Kind};
    use smithay::desktop::PopupManager;
    let map = layer_map_for_output(output);
    let mut out = Vec::new();
    for &layer in layers {
        // later in the list is higher up: walk it backwards for front-first
        for l in map.layers_on(layer).rev() {
            let Some(geo) = map.layer_geometry(l) else { continue };
            let loc = geo.loc.to_physical_precise_round(scale);
            for (popup, offset) in PopupManager::popups_for_surface(l.wl_surface()) {
                let off = (offset - popup.geometry().loc).to_physical_precise_round(scale);
                out.extend(render_elements_from_surface_tree(renderer, popup.wl_surface(), loc + off, scale, 1.0, Kind::Unspecified));
            }
            out.extend(render_elements_from_surface_tree(renderer, l.wl_surface(), loc, scale, 1.0, Kind::Unspecified));
        }
    }
    out
}

/// The layer surfaces on an output.
pub fn layer_surfaces(output: &Output) -> Vec<WlSurface> {
    layer_map_for_output(output).layers().map(|l| l.wl_surface().clone()).collect()
}

/// Frame callbacks for every layer surface on an output.
pub fn send_layer_frames(output: &Output, now: std::time::Duration) {
    let map = layer_map_for_output(output);
    for l in map.layers() {
        l.send_frame(output, now, Some(std::time::Duration::ZERO), |_, _| Some(output.clone()));
    }
}

impl Nan {
    /// The output whose layer map holds this surface.
    pub fn layer_output(&self, surface: &WlSurface) -> Option<Output> {
        self.screens.iter().map(|s| s.output.clone()).find(|o| {
            layer_map_for_output(o).layer_for_surface(surface, WindowSurfaceType::TOPLEVEL).is_some()
        })
    }

    /// A layer surface committed: arrange, send its first configure, and
    /// lay windows out again in case its exclusive zone changed.
    pub fn layer_commit(&mut self, surface: &WlSurface) -> bool {
        let Some(output) = self.layer_output(surface) else { return false };
        let si = self.screens.iter().position(|s| s.output == output);
        let before = si.map(|si| self.layer_reserved(si));
        let initial_sent = smithay::wayland::compositor::with_states(surface, |states| {
            states
                .data_map
                .get::<smithay::wayland::shell::wlr_layer::LayerSurfaceData>()
                .map(|d| d.lock().unwrap().initial_configure_sent)
                .unwrap_or(true)
        });
        {
            let mut map = layer_map_for_output(&output);
            map.arrange();
            if !initial_sent {
                if let Some(l) = map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL) {
                    l.layer_surface().send_configure();
                }
            }
        }
        // relayout only when windows must move or the keyboard may change hands
        if !initial_sent || si.map(|si| self.layer_reserved(si)) != before {
            self.relayout();
        }
        true
    }

    /// The window area reserved by layer exclusive zones, in cells:
    /// (top, right, bottom, left).
    pub fn layer_reserved(&self, si: usize) -> [i32; 4] {
        let s = &self.screens[si];
        let zone = layer_map_for_output(&s.output).non_exclusive_zone();
        let (cw, ch) = (self.cell_w.max(1), self.cell_h.max(1));
        let (w, h) = s.size;
        let ceil = |v: i32, d: i32| (v + d - 1) / d;
        [
            ceil(zone.loc.y.max(0), ch),
            ceil((w - zone.loc.x - zone.size.w).max(0), cw),
            ceil((h - zone.loc.y - zone.size.h).max(0), ch),
            ceil(zone.loc.x.max(0), cw),
        ]
    }

    /// A layer surface under the pointer on these layers (front first).
    pub fn layer_surface_under(&self, pos: Point<f64, Logical>, layers: &[Layer]) -> Option<(WlSurface, Point<f64, Logical>)> {
        let si = self.screen_at(pos)?;
        let s = &self.screens[si];
        let local = pos - s.origin.to_f64();
        let map = layer_map_for_output(&s.output);
        for &layer in layers {
            if let Some(l) = map.layer_under(layer, local) {
                let geo = map.layer_geometry(l)?;
                if let Some((surface, p)) = l.surface_under(local - geo.loc.to_f64(), WindowSurfaceType::ALL) {
                    return Some((surface, (p + geo.loc + s.origin).to_f64()));
                }
            }
        }
        None
    }

    /// The layer surface that should have the keyboard: one that asked for
    /// it exclusively (top/overlay), else the one last clicked.
    pub fn layer_keyboard_focus(&self) -> Option<WlSurface> {
        for s in &self.screens {
            let map = layer_map_for_output(&s.output);
            for layer in [Layer::Overlay, Layer::Top] {
                if let Some(l) = map
                    .layers_on(layer)
                    .find(|l| l.cached_state().keyboard_interactivity == KeyboardInteractivity::Exclusive)
                {
                    return Some(l.wl_surface().clone());
                }
            }
        }
        self.layer_focus.clone()
    }

    /// A click landed on a layer surface: give it the keyboard if it takes it.
    pub fn layer_clicked(&mut self, surface: &WlSurface) -> bool {
        let Some(output) = self.layer_output(surface) else { return false };
        let takes = layer_map_for_output(&output)
            .layer_for_surface(surface, WindowSurfaceType::ALL)
            .is_some_and(|l| l.can_receive_keyboard_focus());
        if takes {
            self.layer_focus = Some(surface.clone());
            self.relayout();
        }
        true
    }
}
