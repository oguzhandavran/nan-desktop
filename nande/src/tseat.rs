//! ext-transient-seat-v1: a remote desktop server (wayvnc and the like)
//! asks for a seat of its own for each remote user, then binds
//! wlr-virtual-pointer and zwp_virtual_keyboard on it. The seat is a real
//! wl_seat global with its own name, keyboard and pointer, and goes away
//! with the client's transient seat object.
//!
//! Focus: the seat's keyboard follows the main seat's focused window. A
//! click through the seat's virtual pointer focuses the window under it the
//! same way a local click does, so the keys then go there on both seats.
//! The seat's pointer has its own position (not drawn), and goes to the
//! surface under it; NaNDE's own panels only take the main pointer.
//! While NaNDE's lock screen is up the seat's pointer reaches nothing; a
//! lock client's surface gets it like the main pointer.
//! Sandboxed clients do not see the manager global.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use smithay::{
    backend::input::ButtonState,
    input::{
        keyboard::XkbConfig,
        pointer::{ButtonEvent, MotionEvent},
        Seat,
    },
    reexports::{
        wayland_protocols::ext::transient_seat::v1::server::{
            ext_transient_seat_manager_v1::{self, ExtTransientSeatManagerV1},
            ext_transient_seat_v1::{self, ExtTransientSeatV1},
        },
        wayland_server::{
            backend::{ClientId, GlobalId, ObjectId},
            protocol::wl_surface::WlSurface,
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
        },
    },
    utils::{Logical, Point, SERIAL_COUNTER},
};

use crate::input::Scroll;
use crate::state::Nan;

pub fn init(dh: &DisplayHandle) {
    dh.create_global::<Nan, ExtTransientSeatManagerV1, _>(1, ());
}

/// A seat made for a client, and where its pointer is.
pub struct Transient {
    pub seat: Seat<Nan>,
    pub loc: Point<f64, Logical>,
}

/// The transient seat object's data: its seat, None when it was denied.
pub struct Handle(Option<Seat<Nan>>);

/// Names for the seats: "transient-1", "transient-2", ...
fn next_name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    format!("transient-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

#[link(name = "wayland-server")]
extern "C" {
    fn wl_global_get_name(global: *const c_void, client: *const c_void) -> u32;
    fn wl_resource_get_client(resource: *mut c_void) -> *mut c_void;
}

/// The wl_global pointer in a GlobalId's debug form
/// (`InnerGlobalId { ptr: 0x..., alive: ... }`); wayland-backend gives no
/// other way to it.
fn global_ptr(debug: &str) -> Option<usize> {
    let rest = debug.split("ptr: 0x").nth(1)?;
    let hex: String = rest.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    usize::from_str_radix(&hex, 16).ok().filter(|p| *p != 0)
}

/// The registry name the client owning `resource` sees for a global (what
/// `ready` sends); None when the global is hidden from that client.
pub fn global_name(id: &GlobalId, resource: &ObjectId) -> Option<u32> {
    let global = global_ptr(&format!("{id:?}"))?;
    let res = resource.as_ptr();
    if res.is_null() {
        return None;
    }
    // SAFETY: res is a live wl_resource (checked above, and its request is
    // being handled), global a live wl_global of the same display (just
    // made, not removed). libwayland asks the global filter with the client.
    let name = unsafe {
        let client = wl_resource_get_client(res as *mut c_void);
        if client.is_null() {
            return None;
        }
        wl_global_get_name(global as *const c_void, client)
    };
    (name != 0).then_some(name)
}

impl GlobalDispatch<ExtTransientSeatManagerV1, ()> for Nan {
    fn bind(
        _state: &mut Nan,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ExtTransientSeatManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Nan>,
    ) {
        init.init(resource, ());
    }

    /// A sandboxed app does not make seats to type into the others.
    fn can_view(client: Client, _data: &()) -> bool {
        crate::security::privileged(&client)
    }
}

impl Dispatch<ExtTransientSeatManagerV1, ()> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        resource: &ExtTransientSeatManagerV1,
        request: ext_transient_seat_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        use ext_transient_seat_manager_v1::Request;
        match request {
            Request::Create { seat } => match state.transient_create(&resource.id()) {
                Some((s, name)) => {
                    let handle = init.init(seat, Handle(Some(s)));
                    handle.ready(name);
                }
                None => {
                    let handle = init.init(seat, Handle(None));
                    handle.denied();
                }
            },
            Request::Destroy => {}
            _ => {}
        }
    }
}

impl Dispatch<ExtTransientSeatV1, Handle> for Nan {
    fn request(
        _state: &mut Nan,
        _client: &Client,
        _resource: &ExtTransientSeatV1,
        _request: ext_transient_seat_v1::Request,
        _data: &Handle,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Nan>,
    ) {
        // destroy is the only request; `destroyed` removes the seat
    }

    fn destroyed(state: &mut Nan, _client: ClientId, _resource: &ExtTransientSeatV1, data: &Handle) {
        if let Some(seat) = &data.0 {
            state.transient_remove(seat);
        }
    }
}

impl Nan {
    /// A new seat with the configured keymap and a pointer, focused like the
    /// main seat. With it the registry name of its wl_seat global.
    fn transient_create(&mut self, manager: &ObjectId) -> Option<(Seat<Nan>, u32)> {
        let name = next_name();
        let dh = self.display_handle.clone();
        let mut seat: Seat<Nan> = self.seat_state.new_wl_seat(&dh, name.clone());
        let Some(global) = seat.global().and_then(|g| global_name(&g, manager)) else {
            tracing::warn!("transient seat {name}: no global name, denied");
            if let Some(g) = seat.global() {
                dh.remove_global::<Nan>(g);
            }
            return None;
        };
        let xkb = XkbConfig {
            layout: &self.config.xkb_layout,
            variant: &self.config.xkb_variant,
            options: self.config.xkb_options.clone(),
            ..Default::default()
        };
        if seat.add_keyboard(xkb, 300, 30).is_err() {
            let _ = seat.add_keyboard(Default::default(), 300, 30);
        }
        seat.add_pointer();
        let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        if let Some(k) = seat.get_keyboard() {
            k.set_focus(self, focus, SERIAL_COUNTER.next_serial());
        }
        tracing::info!("transient seat {name} created (global {global})");
        self.transient_seats.push(Transient { seat: seat.clone(), loc: self.pointer_loc });
        Some((seat, global))
    }

    /// The seat lets go of its focus and its global goes.
    fn transient_remove(&mut self, seat: &Seat<Nan>) {
        let Some(i) = self.transient_seats.iter().position(|t| &t.seat == seat) else {
            return;
        };
        let mut t = self.transient_seats.remove(i);
        if let Some(k) = t.seat.get_keyboard() {
            k.set_focus(self, None, SERIAL_COUNTER.next_serial());
        }
        if let Some(p) = t.seat.get_pointer() {
            let event = MotionEvent { location: t.loc, serial: SERIAL_COUNTER.next_serial(), time: 0 };
            p.motion(self, None, &event);
            p.frame(self);
        }
        t.seat.remove_keyboard();
        t.seat.remove_pointer();
        if let Some(g) = t.seat.global() {
            self.display_handle.remove_global::<Nan>(g);
        }
        tracing::info!("transient seat {} removed", t.seat.name());
    }

    /// Is `seat` one of the transient seats?
    pub fn is_transient(&self, seat: &Seat<Nan>) -> bool {
        self.transient_seats.iter().any(|t| &t.seat == seat)
    }

    /// The main seat's keyboard focus changed: the transient seats' follow.
    pub fn transient_follow(&mut self, focused: Option<&WlSurface>) {
        let keyboards: Vec<_> = self.transient_seats.iter().filter_map(|t| t.seat.get_keyboard()).collect();
        for k in keyboards {
            if k.current_focus().as_ref() != focused {
                k.set_focus(self, focused.cloned(), SERIAL_COUNTER.next_serial());
            }
        }
    }

    /// What a transient pointer at `pos` is over.
    fn transient_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.ext_lock.is_some() {
            self.lock_surface_under(pos)
        } else if self.lock.is_some() {
            None
        } else {
            self.surface_under(pos)
        }
    }

    /// Where a transient seat's pointer is.
    pub fn transient_loc(&self, seat: &Seat<Nan>) -> Option<Point<f64, Logical>> {
        self.transient_seats.iter().find(|t| &t.seat == seat).map(|t| t.loc)
    }

    /// Move a transient seat's pointer to `pos` (kept on the screens).
    pub fn transient_motion(&mut self, seat: &Seat<Nan>, pos: Point<f64, Logical>, time: u32) {
        let area = self.screens.iter().map(|s| s.rect()).reduce(|a, b| a.merge(b));
        let pos = match area {
            Some(r) => clamp(pos, r.loc.x as f64, r.loc.y as f64, r.size.w as f64, r.size.h as f64),
            None => pos,
        };
        let Some(t) = self.transient_seats.iter_mut().find(|t| &t.seat == seat) else {
            return;
        };
        t.loc = pos;
        let Some(pointer) = seat.get_pointer() else {
            return;
        };
        let under = self.transient_under(pos);
        pointer.motion(self, under, &MotionEvent { location: pos, serial: SERIAL_COUNTER.next_serial(), time });
        pointer.frame(self);
    }

    /// A transient seat's button: a press focuses what is under it.
    pub fn transient_button(&mut self, seat: &Seat<Nan>, button: u32, state: ButtonState, time: u32) {
        if self.lock.is_some() {
            return;
        }
        let (Some(pos), Some(pointer)) = (self.transient_loc(seat), seat.get_pointer()) else {
            return;
        };
        if state == ButtonState::Pressed && !pointer.is_grabbed() && !self.locked() {
            self.click_focus(pos);
        }
        let serial = SERIAL_COUNTER.next_serial();
        pointer.button(self, &ButtonEvent { button, state, serial, time });
        pointer.frame(self);
    }

    /// A transient seat's scrolling goes to the surface under its pointer.
    pub fn transient_axis(&mut self, seat: &Seat<Nan>, scroll: Scroll) {
        if self.lock.is_some() {
            return;
        }
        if let Some(pointer) = seat.get_pointer() {
            pointer.axis(self, scroll.frame());
            pointer.frame(self);
        }
    }
}

/// `pos` kept inside the w x h area at x, y.
fn clamp(pos: Point<f64, Logical>, x: f64, y: f64, w: f64, h: f64) -> Point<f64, Logical> {
    Point::from((pos.x.clamp(x, x + (w - 1.0).max(0.0)), pos.y.clamp(y, y + (h - 1.0).max(0.0))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::input::SeatState;
    use smithay::reexports::wayland_server::Display;

    #[test]
    fn pointer_from_debug_form() {
        assert_eq!(global_ptr("InnerGlobalId { ptr: 0x55aa10, alive: true }"), Some(0x55aa10));
        assert_eq!(global_ptr("InnerGlobalId { ptr: 0x0, alive: true }"), None);
        assert_eq!(global_ptr("GlobalId(3)"), None);
    }

    /// The names themselves are only given while a request is being
    /// handled (libwayland asks the global filter, which wayland-backend
    /// answers inside dispatch): the nested-session check (tools/bench
    /// nan-tseat) covers them. Here: the debug form still holds the pointer,
    /// and a dead resource gives no name.
    #[test]
    fn global_name_needs_a_live_resource() {
        let display: Display<Nan> = Display::new().expect("display");
        let dh = display.handle();
        let mut seats = SeatState::<Nan>::new();
        let a = seats.new_wl_seat(&dh, "a").global().expect("global a");
        assert!(global_ptr(&format!("{a:?}")).is_some(), "debug form changed: {a:?}");
        assert_eq!(global_name(&a, &ObjectId::null()), None);
    }

    #[test]
    fn names_differ() {
        assert_ne!(next_name(), next_name());
    }

    #[test]
    fn clamp_keeps_on_screen() {
        let p = clamp(Point::from((-5.0, 2000.0)), 0.0, 0.0, 1920.0, 1080.0);
        assert_eq!(p, Point::from((0.0, 1079.0)));
        let q = clamp(Point::from((10.0, 10.0)), 0.0, 0.0, 1920.0, 1080.0);
        assert_eq!(q, Point::from((10.0, 10.0)));
    }
}
