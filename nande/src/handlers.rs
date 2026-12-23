//! Wayland protocol handlers.

use smithay::{
    backend::renderer::utils::on_commit_buffer_handler,
    delegate_compositor, delegate_data_device, delegate_output, delegate_seat, delegate_shm,
    delegate_dmabuf, delegate_primary_selection, delegate_viewporter, delegate_xdg_activation, delegate_xdg_decoration, delegate_xdg_shell,
    backend::allocator::dmabuf::Dmabuf,
    desktop::{find_popup_root_surface, get_popup_toplevel_coords, PopupKind, Window},
    input::{pointer::CursorImageStatus, Seat, SeatHandler, SeatState},
    reexports::{
        wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecoMode,
        wayland_server::{
            protocol::{wl_buffer, wl_seat, wl_surface::WlSurface},
            Client, Resource,
        },
    },
    utils::Serial,
    wayland::{
        buffer::BufferHandler,
        dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        compositor::{get_parent, is_sync_subsurface, CompositorClientState, CompositorHandler, CompositorState},
        output::OutputHandler,
        selection::{
            data_device::{
                set_data_device_focus, DataDeviceHandler, DataDeviceState,
            },
            primary_selection::{PrimarySelectionHandler, PrimarySelectionState},
            SelectionHandler,
        },
        xdg_activation::{XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData},
        shell::xdg::{
            decoration::XdgDecorationHandler, PopupSurface, PositionerState, ToplevelSurface,
            XdgShellHandler, XdgShellState,
        },
        shm::{ShmHandler, ShmState},
    },
};

use crate::state::{ClientState, Nan};

// ── seat ──

impl SeatHandler for Nan {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Nan> {
        &mut self.seat_state
    }
    fn cursor_image(&mut self, seat: &Seat<Self>, image: CursorImageStatus) {
        // a transient seat's pointer is not drawn: its cursor is not ours
        if seat == &self.seat {
            self.cursor_status = image;
        }
    }
    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let dh = &self.display_handle;
        let client = focused.and_then(|s| dh.get_client(s.id()).ok());
        set_data_device_focus(dh, seat, client);
        if seat == &self.seat {
            self.access_focus_changed(focused);
            self.transient_follow(focused);
        }
    }
}
delegate_seat!(Nan);

// ── clipboard / dnd ──

impl SelectionHandler for Nan {
    /// Text NaNDE serves itself (picked from the clipboard history).
    type SelectionUserData = std::sync::Arc<String>;

    fn new_selection(
        &mut self,
        ty: smithay::wayland::selection::SelectionTarget,
        source: Option<smithay::wayland::selection::SelectionSource>,
        seat: Seat<Self>,
    ) {
        if ty == smithay::wayland::selection::SelectionTarget::Clipboard {
            if let Some(src) = source {
                self.capture_selection(src.mime_types(), &seat);
            }
        }
    }

    fn send_selection(
        &mut self,
        _ty: smithay::wayland::selection::SelectionTarget,
        _mime_type: String,
        fd: std::os::fd::OwnedFd,
        _seat: Seat<Self>,
        user_data: &Self::SelectionUserData,
    ) {
        crate::center::serve(user_data.clone(), fd);
    }
}
impl DataDeviceHandler for Nan {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}
delegate_data_device!(Nan);

// ── output ──

impl OutputHandler for Nan {}
delegate_output!(Nan);

// ── compositor / shm ──

impl CompositorHandler for Nan {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }
    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }
    fn new_surface(&mut self, surface: &WlSurface) {
        crate::syncobj::watch(surface);
    }
    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            if let Some((_, window)) = self.find_window(&root) {
                window.on_commit();
                self.fit_float(&window);
            }
        }

        // initial configure for new toplevels, carrying the tiled size;
        // app_id/title are known by now, so window rules apply here
        if let Some((_, window)) = self.find_window(surface) {
            if let Some(tl) = window.toplevel() {
                if !tl.is_initial_configure_sent() {
                    self.apply_rules(&window);
                    self.place_restored(&window);
                    // rules may move, float or hide it: lay out again before the first configure
                    self.relayout();
                    let tl = window.toplevel().unwrap();
                    tl.send_configure();
                }
            }
        }

        self.layer_commit(surface);

        self.popups.commit(surface);
        if let Some(PopupKind::Xdg(xdg)) = self.popups.find_popup(surface) {
            if !xdg.is_initial_configure_sent() {
                let _ = xdg.send_configure();
            }
        }
    }
}

impl BufferHandler for Nan {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}
impl ShmHandler for Nan {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}
delegate_compositor!(Nan);
delegate_shm!(Nan);

// ── xdg-shell ──

impl XdgShellHandler for Nan {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        surface.with_pending_state(|s| s.decoration_mode = Some(DecoMode::ServerSide));
        let window = Window::new_wayland_window(surface);
        let ws = self.ws_mut();
        let at = if ws.windows.is_empty() { 0 } else { ws.focus + 1 };
        ws.windows.insert(at, window);
        ws.focus = at;
        self.relayout();
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some((_, w)) = self.find_window(surface.wl_surface()) {
            self.minimize(&w);
        }
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.minimized.retain(|w| w.toplevel().is_some_and(|t| t.wl_surface() != surface.wl_surface()));
        self.fit_pending.retain(|w| w.toplevel().is_some_and(|t| t.wl_surface() != surface.wl_surface()));
        if self.scratch.as_ref().and_then(|w| w.toplevel()).is_some_and(|t| t.wl_surface() == surface.wl_surface()) {
            self.scratch = None;
        }
        // a float's place is remembered when moved by hand, not here: an
        // untouched one would keep a size it never chose
        if let Some((i, window)) = self.find_window(surface.wl_surface()) {
            self.workspaces[i].remove(&window);
            self.space.unmap_elem(&window);
            self.relayout();
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        let _ = self.popups.track_popup(PopupKind::Xdg(surface));
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    // a client title-bar drag floats and moves the window, while the button is held
    fn move_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, _serial: Serial) {
        self.client_drag(&surface, false);
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        _seat: wl_seat::WlSeat,
        _serial: Serial,
        _edges: smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::ResizeEdge,
    ) {
        self.client_drag(&surface, true);
    }

    fn grab(&mut self, _surface: PopupSurface, _seat: wl_seat::WlSeat, _serial: Serial) {}

    // video players, games, browsers (F11)
    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<smithay::reexports::wayland_server::protocol::wl_output::WlOutput>) {
        match self.find_window(surface.wl_surface()) {
            Some((_, w)) => self.set_fullscreen(Some(w), Some(true)),
            // before the first commit: remember it, the window will be placed fullscreen
            None => {
                surface.with_pending_state(|s| s.states.set(smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State::Fullscreen));
            }
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some((_, w)) = self.find_window(surface.wl_surface()) {
            self.set_fullscreen(Some(w), Some(false));
        }
    }

    // the client's square button: monocle with it in front (and back);
    // always answered, so the client is not stuck
    fn maximize_request(&mut self, surface: ToplevelSurface) {
        match self.find_window(surface.wl_surface()) {
            Some((_, w)) => self.maximize(&w, true),
            None if surface.is_initial_configure_sent() => {
                surface.send_configure();
            }
            None => {}
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        match self.find_window(surface.wl_surface()) {
            Some((_, w)) => self.maximize(&w, false),
            None if surface.is_initial_configure_sent() => {
                surface.send_configure();
            }
            None => {}
        }
    }
}
delegate_xdg_shell!(Nan);

impl Nan {
    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        let Some((_, window)) = self.find_window(&root) else {
            return;
        };
        let (Some(output), Some(window_geo)) = (self.space.outputs().next(), self.space.element_geometry(&window))
        else {
            return;
        };
        let Some(mut target) = self.space.output_geometry(output) else {
            return;
        };
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= window_geo.loc;
        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}

// ── server-side decorations: our frames are the decorations ──

impl XdgDecorationHandler for Nan {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|s| s.decoration_mode = Some(DecoMode::ServerSide));
    }
    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecoMode) {
        self.new_decoration(toplevel.clone());
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }
    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.request_mode(toplevel, DecoMode::ServerSide);
    }
}
delegate_xdg_decoration!(Nan);

// ── linux-dmabuf: buffers are imported lazily at render time ──

impl DmabufHandler for Nan {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }
    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, _dmabuf: Dmabuf, notifier: ImportNotifier) {
        let _ = notifier.successful::<Nan>();
    }
}
delegate_dmabuf!(Nan);

delegate_viewporter!(Nan);

// ── primary selection (middle-click paste) ──

impl PrimarySelectionHandler for Nan {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}
delegate_primary_selection!(Nan);

// ── xdg-activation: apps asking for focus (e.g. a link opened in the browser) ──

impl XdgActivationHandler for Nan {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation_state
    }

    fn request_activation(&mut self, token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        // stale tokens would be focus stealing: mark the window urgent instead
        if data.timestamp.elapsed() >= std::time::Duration::from_secs(10) {
            if let Some((_, window)) = self.find_window(&surface) {
                self.set_urgent(&window);
            }
        } else {
            if let Some((ws, window)) = self.find_window(&surface) {
                match self.screens.iter().position(|s| s.workspace == ws) {
                    Some(si) => self.active = si,
                    None => self.view(ws),
                }
                let w = &mut self.workspaces[ws];
                if let Some(i) = w.windows.iter().position(|x| *x == window) {
                    w.focus = i;
                }
                self.relayout();
            }
        }
        self.activation_state.remove_token(&token);
    }
}
delegate_xdg_activation!(Nan);

impl Nan {
    fn client_drag(&mut self, surface: &ToplevelSurface, resize: bool) {
        let pointer = self.seat.get_pointer().unwrap();
        // only while a button is down (implicit grab), or the drag would never end
        if self.drag.is_some() || !pointer.is_grabbed() {
            return;
        }
        if let Some((i, w)) = self.find_window(surface.wl_surface()) {
            if i == self.current_ws() {
                self.begin_drag(w, resize);
            }
        }
    }
}
