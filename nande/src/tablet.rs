//! zwp_tablet_v2: drawing tablets. Pen position, pressure, tilt, distance,
//! rotation, slider, wheel and pen buttons go to apps that understand
//! tablets (Krita, GIMP, Inkscape, Xournal++). Over everything else, over
//! NaNDE's own panels and while the session is locked, the pen works as a
//! mouse: the tip is the left button, the pen buttons right and middle.

use smithay::{
    backend::input::{
        AbsolutePositionEvent, ButtonState, Device, DeviceCapability, Event, InputBackend, ProximityState,
        TabletToolButtonEvent, TabletToolDescriptor, TabletToolEvent, TabletToolProximityEvent, TabletToolTipEvent,
        TabletToolTipState,
    },
    input::pointer::CursorImageStatus,
    reexports::{
        wayland_protocols::wp::tablet::zv2::server::zwp_tablet_manager_v2::{self, ZwpTabletManagerV2},
        wayland_server::{backend::ClientId, protocol::wl_surface::WlSurface, Client, DataInit, Dispatch, DisplayHandle, Resource},
    },
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::tablet_manager::{TabletDescriptor, TabletManagerState, TabletSeatHandler, TabletSeatTrait},
};

use crate::state::Nan;

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
const BTN_STYLUS: u32 = 0x14b;
const BTN_STYLUS2: u32 = 0x14c;

pub struct Tablets {
    #[allow(dead_code)]
    state: TabletManagerState,
    /// Clients that asked for a tablet seat: they take pen events.
    clients: Vec<ClientId>,
    /// The pen is over such a client (else it works as a mouse).
    native: bool,
    /// Mouse buttons the pen holds down while it works as a mouse.
    held: Vec<u32>,
}

impl Tablets {
    pub fn new(dh: &DisplayHandle) -> Self {
        Self { state: TabletManagerState::new::<Nan>(dh), clients: Vec::new(), native: false, held: Vec::new() }
    }
}

/// Pen buttons as mouse buttons: the lower one is right click, the upper middle.
fn as_mouse_button(button: u32) -> Option<u32> {
    match button {
        BTN_STYLUS => Some(BTN_RIGHT),
        BTN_STYLUS2 => Some(BTN_MIDDLE),
        _ => None,
    }
}

impl Nan {
    pub fn tablet_added<D: Device>(&mut self, device: &D) {
        if device.has_capability(DeviceCapability::TabletTool) {
            tracing::info!("tablet {}", device.name());
            self.seat.tablet_seat().add_tablet::<Nan>(&self.display_handle, &TabletDescriptor::from(device));
        }
    }

    pub fn tablet_removed<D: Device>(&mut self, device: &D) {
        if device.has_capability(DeviceCapability::TabletTool) {
            let seat = self.seat.tablet_seat();
            seat.remove_tablet(&TabletDescriptor::from(device));
            if seat.count_tablets() == 0 {
                seat.clear_tools();
            }
        }
    }

    /// Where the pen points: the tablet maps onto the first screen, as touch screens do.
    fn tablet_pos<I: InputBackend, E: AbsolutePositionEvent<I>>(&self, event: &E) -> Option<Point<f64, Logical>> {
        let output = self.space.outputs().next()?;
        let geo = self.space.output_geometry(output)?;
        Some(event.position_transformed(geo.size) + geo.loc.to_f64())
    }

    /// The surface under the pen, when its app takes tablet events and
    /// nothing of NaNDE's is in the way.
    fn tablet_target(&mut self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.locked()
            || self.modal_open()
            || self.drag.is_some()
            || self.color_pick
            || self.shot_select.is_some()
            || self.over_files_panel(pos)
        {
            return None;
        }
        let (surface, origin) = self.surface_under(pos)?;
        let id = surface.client()?.id();
        let dh = self.display_handle.clone();
        self.tablets.clients.retain(|c| dh.backend_handle().get_client_data(c.clone()).is_ok());
        self.tablets.clients.contains(&id).then_some((surface, origin))
    }

    /// Move the pen: tablet events to a tablet app, pointer motion otherwise.
    fn tablet_move<I: InputBackend, E: TabletToolEvent<I> + Event<I>>(&mut self, event: &E) {
        let Some(pos) = self.tablet_pos(event) else { return };
        let seat = self.seat.tablet_seat();
        let tablet = seat.add_tablet::<Nan>(&self.display_handle, &TabletDescriptor::from(&event.device()));
        let Some(tool) = seat.get_tool(&event.tool()) else { return };
        let time = event.time_msec();
        let target = self.tablet_target(pos);
        let native = target.is_some();
        if native && !self.tablets.held.is_empty() {
            self.tablet_release_buttons(time);
        }
        // leaving a tablet app sends it proximity out
        tool.motion(pos, target, &tablet, SERIAL_COUNTER.next_serial(), time);
        self.tablets.native = native;
        if native {
            // the cursor follows the pen; the app sees only the pen
            self.pointer_loc = pos;
        } else {
            self.pointer_to(pos, time);
        }
    }

    fn tablet_release_buttons(&mut self, time: u32) {
        for b in std::mem::take(&mut self.tablets.held) {
            self.pointer_button(b, ButtonState::Released, time);
        }
    }

    /// The pen as a mouse button.
    fn tablet_mouse_button(&mut self, button: u32, state: ButtonState, time: u32) {
        match state {
            ButtonState::Pressed if !self.tablets.held.contains(&button) => self.tablets.held.push(button),
            ButtonState::Released if self.tablets.held.contains(&button) => self.tablets.held.retain(|b| *b != button),
            // a release whose press went to the tablet app
            _ => return,
        }
        self.pointer_button(button, state, time);
    }

    pub fn tablet_proximity<I: InputBackend>(&mut self, event: &I::TabletToolProximityEvent) {
        let desc: TabletToolDescriptor = event.tool();
        let dh = self.display_handle.clone();
        let tool = self.seat.tablet_seat().add_tool::<Nan>(self, &dh, &desc);
        match event.state() {
            ProximityState::In => self.tablet_move(event),
            ProximityState::Out => {
                let time = event.time_msec();
                tool.proximity_out(time);
                self.tablet_release_buttons(time);
                if self.tablets.native {
                    // the pen's own cursor goes; the mouse's comes back
                    self.cursor_status = CursorImageStatus::default_named();
                }
                self.tablets.native = false;
            }
        }
    }

    pub fn tablet_axis<I: InputBackend>(&mut self, event: &I::TabletToolAxisEvent) {
        if let Some(tool) = self.seat.tablet_seat().get_tool(&event.tool()) {
            // queued; they go out with the motion
            if event.pressure_has_changed() {
                tool.pressure(event.pressure());
            }
            if event.distance_has_changed() {
                tool.distance(event.distance());
            }
            if event.tilt_has_changed() {
                tool.tilt(event.tilt());
            }
            if event.slider_has_changed() {
                tool.slider_position(event.slider_position());
            }
            if event.rotation_has_changed() {
                tool.rotation(event.rotation());
            }
            if event.wheel_has_changed() {
                tool.wheel(event.wheel_delta(), event.wheel_delta_discrete());
            }
        }
        self.tablet_move(event);
    }

    pub fn tablet_tip<I: InputBackend>(&mut self, event: &I::TabletToolTipEvent) {
        // a tip event can carry new axes too
        self.tablet_move(event);
        let time = event.time_msec();
        let state = match event.tip_state() {
            TabletToolTipState::Down => ButtonState::Pressed,
            TabletToolTipState::Up => ButtonState::Released,
        };
        if !self.tablets.native {
            self.tablet_mouse_button(BTN_LEFT, state, time);
            return;
        }
        let Some(tool) = self.seat.tablet_seat().get_tool(&event.tool()) else { return };
        match state {
            ButtonState::Pressed => {
                tool.tip_down(SERIAL_COUNTER.next_serial(), time);
                // touching a window focuses it, as a click does
                self.focus_window_at(self.pointer_loc);
            }
            ButtonState::Released => {
                tool.tip_up(time);
                // the press may have been a mouse press over a panel
                self.tablet_mouse_button(BTN_LEFT, state, time);
            }
        }
    }

    pub fn tablet_button<I: InputBackend>(&mut self, event: &I::TabletToolButtonEvent) {
        let time = event.time_msec();
        let (button, state) = (event.button(), event.button_state());
        if self.tablets.native {
            if let Some(tool) = self.seat.tablet_seat().get_tool(&event.tool()) {
                tool.button(button, state, SERIAL_COUNTER.next_serial(), time);
            }
            if let Some(b) = as_mouse_button(button).filter(|_| state == ButtonState::Released) {
                self.tablet_mouse_button(b, state, time);
            }
        } else if let Some(b) = as_mouse_button(button) {
            self.tablet_mouse_button(b, state, time);
        }
    }

    /// Focus the tiled or floating window under `pos`.
    fn focus_window_at(&mut self, pos: Point<f64, Logical>) {
        let Some(w) = self.space.element_under(pos).map(|(w, _)| w.clone()) else { return };
        let ws = self.current_ws();
        if let Some(i) = self.workspaces[ws].windows.iter().position(|x| *x == w) {
            if self.workspaces[ws].focus != i {
                self.workspaces[ws].focus = i;
                self.relayout();
            }
        }
    }
}

impl TabletSeatHandler for Nan {
    /// The app over which the pen hovers picks its cursor.
    fn tablet_tool_image(&mut self, _tool: &TabletToolDescriptor, image: CursorImageStatus) {
        self.cursor_status = image;
    }
}

// The manager's requests pass through here so NaNDE learns which clients
// take tablet events; smithay does the rest.
impl Dispatch<ZwpTabletManagerV2, ()> for Nan {
    fn request(
        state: &mut Nan,
        client: &Client,
        resource: &ZwpTabletManagerV2,
        request: zwp_tablet_manager_v2::Request,
        data: &(),
        dh: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        if matches!(request, zwp_tablet_manager_v2::Request::GetTabletSeat { .. }) && !state.tablets.clients.contains(&client.id()) {
            state.tablets.clients.push(client.id());
        }
        <TabletManagerState as Dispatch<ZwpTabletManagerV2, (), Nan>>::request(state, client, resource, request, data, dh, init);
    }
}

smithay::reexports::wayland_server::delegate_global_dispatch!(Nan: [ZwpTabletManagerV2: ()] => TabletManagerState);
smithay::reexports::wayland_server::delegate_dispatch!(Nan: [
    smithay::reexports::wayland_protocols::wp::tablet::zv2::server::zwp_tablet_seat_v2::ZwpTabletSeatV2: smithay::wayland::tablet_manager::TabletSeatUserData
] => TabletManagerState);
smithay::reexports::wayland_server::delegate_dispatch!(Nan: [
    smithay::reexports::wayland_protocols::wp::tablet::zv2::server::zwp_tablet_tool_v2::ZwpTabletToolV2: smithay::wayland::tablet_manager::TabletToolUserData
] => TabletManagerState);
smithay::reexports::wayland_server::delegate_dispatch!(Nan: [
    smithay::reexports::wayland_protocols::wp::tablet::zv2::server::zwp_tablet_v2::ZwpTabletV2: smithay::wayland::tablet_manager::TabletUserData
] => TabletManagerState);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pen_buttons_map_to_right_and_middle() {
        assert_eq!(as_mouse_button(BTN_STYLUS), Some(BTN_RIGHT));
        assert_eq!(as_mouse_button(BTN_STYLUS2), Some(BTN_MIDDLE));
        assert_eq!(as_mouse_button(BTN_LEFT), None);
    }
}
