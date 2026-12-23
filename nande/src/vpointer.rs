//! wlr-virtual-pointer-unstable-v1: remote desktop servers (wayvnc,
//! RustDesk) move and click the pointer. Their events take the same path as
//! a real mouse's, so NaNDE's panels, the lock screen and pointer locks all
//! treat them alike. Sandboxed clients do not get the global.
//! A pointer made on a transient seat (ext-transient-seat-v1, see tseat.rs)
//! drives that seat's own pointer instead.

use std::sync::Mutex;

use smithay::{
    backend::input::{AxisSource, ButtonState},
    input::Seat,
    output::Output,
    reexports::{
        wayland_protocols_wlr::virtual_pointer::v1::server::{
            zwlr_virtual_pointer_manager_v1::{self, ZwlrVirtualPointerManagerV1},
            zwlr_virtual_pointer_v1::{self, ZwlrVirtualPointerV1},
        },
        wayland_server::{
            protocol::{wl_pointer, wl_seat::WlSeat},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, WEnum,
        },
    },
    utils::{Logical, Point, Rectangle},
};

use crate::input::Scroll;
use crate::state::Nan;

pub fn init(dh: &DisplayHandle) {
    dh.create_global::<Nan, ZwlrVirtualPointerManagerV1, _>(2, ());
}

/// One virtual pointer: the screen it is bound to (absolute motion maps
/// onto it) and the scrolling gathered until the next frame.
pub struct Pointer {
    output: Option<Output>,
    /// A transient seat the pointer was made on; None for the main seat.
    seat: Option<Seat<Nan>>,
    scroll: Mutex<Option<Scroll>>,
}

impl GlobalDispatch<ZwlrVirtualPointerManagerV1, ()> for Nan {
    fn bind(
        _state: &mut Nan,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrVirtualPointerManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Nan>,
    ) {
        init.init(resource, ());
    }

    /// A sandboxed app does not drive the pointer of the others.
    fn can_view(client: Client, _data: &()) -> bool {
        crate::security::privileged(&client)
    }
}

impl Dispatch<ZwlrVirtualPointerManagerV1, ()> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        _resource: &ZwlrVirtualPointerManagerV1,
        request: zwlr_virtual_pointer_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        use zwlr_virtual_pointer_manager_v1::Request;
        match request {
            Request::CreateVirtualPointer { seat, id } => {
                let seat = transient(state, seat.as_ref());
                tracing::info!("virtual pointer created (seat {:?})", seat.as_ref().map(|s| s.name().to_string()));
                init.init(id, Pointer { output: None, seat, scroll: Mutex::new(None) });
            }
            Request::CreateVirtualPointerWithOutput { seat, output, id } => {
                let seat = transient(state, seat.as_ref());
                let output = output.as_ref().and_then(Output::from_resource);
                tracing::info!("virtual pointer created on {:?}", output.as_ref().map(|o| o.name()));
                init.init(id, Pointer { output, seat, scroll: Mutex::new(None) });
            }
            Request::Destroy => {}
            _ => {}
        }
    }
}

/// The transient seat behind a wl_seat; the main seat and unknown seats give None.
fn transient(state: &Nan, seat: Option<&WlSeat>) -> Option<Seat<Nan>> {
    let seat = Seat::<Nan>::from_resource(seat?)?;
    state.is_transient(&seat).then_some(seat)
}

fn button_state(s: WEnum<wl_pointer::ButtonState>) -> ButtonState {
    match s {
        WEnum::Value(wl_pointer::ButtonState::Pressed) => ButtonState::Pressed,
        _ => ButtonState::Released,
    }
}

/// 0 horizontal, 1 vertical; unknown axes are dropped.
fn axis_index(a: WEnum<wl_pointer::Axis>) -> Option<usize> {
    match a {
        WEnum::Value(wl_pointer::Axis::HorizontalScroll) => Some(0),
        WEnum::Value(wl_pointer::Axis::VerticalScroll) => Some(1),
        _ => None,
    }
}

fn axis_source(s: WEnum<wl_pointer::AxisSource>) -> AxisSource {
    match s {
        WEnum::Value(wl_pointer::AxisSource::Finger) => AxisSource::Finger,
        WEnum::Value(wl_pointer::AxisSource::Continuous) => AxisSource::Continuous,
        WEnum::Value(wl_pointer::AxisSource::WheelTilt) => AxisSource::WheelTilt,
        _ => AxisSource::Wheel,
    }
}

/// A position given as x of x_extent across `area`.
fn absolute(area: Rectangle<i32, Logical>, x: u32, y: u32, x_extent: u32, y_extent: u32) -> Option<Point<f64, Logical>> {
    if x_extent == 0 || y_extent == 0 {
        return None;
    }
    let fx = (x.min(x_extent) as f64 / x_extent as f64) * area.size.w as f64;
    let fy = (y.min(y_extent) as f64 / y_extent as f64) * area.size.h as f64;
    Some(Point::from((area.loc.x as f64 + fx, area.loc.y as f64 + fy)))
}

impl Nan {
    /// What absolute positions span: the pointer's screen, or all screens.
    fn virtual_area(&self, output: Option<&Output>) -> Option<Rectangle<i32, Logical>> {
        if let Some(o) = output {
            if let Some(s) = self.screens.iter().find(|s| &s.output == o) {
                return Some(s.rect());
            }
        }
        self.screens.iter().map(|s| s.rect()).reduce(|a, b| a.merge(b))
    }
}

impl Dispatch<ZwlrVirtualPointerV1, Pointer> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        _resource: &ZwlrVirtualPointerV1,
        request: zwlr_virtual_pointer_v1::Request,
        data: &Pointer,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Nan>,
    ) {
        use zwlr_virtual_pointer_v1::Request;
        // input from a remote desktop counts as activity, like a real mouse
        state.activity();
        let mut scroll = data.scroll.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(seat) = &data.seat {
            match request {
                Request::Frame => {
                    if let Some(s) = scroll.take() {
                        drop(scroll);
                        state.transient_axis(seat, s);
                    }
                }
                other => {
                    // scrolling gathers until the frame, like the main seat's
                    if gather(&mut scroll, &other) {
                        return;
                    }
                    drop(scroll);
                    transient_request(state, seat, data.output.as_ref(), other);
                }
            }
            return;
        }
        match request {
            Request::Motion { time, dx, dy } => {
                let d = Point::from((dx, dy));
                state.pointer_relative(d, d, time as u64 * 1000, time);
            }
            Request::MotionAbsolute { time, x, y, x_extent, y_extent } => {
                let area = state.virtual_area(data.output.as_ref());
                if let Some(pos) = area.and_then(|a| absolute(a, x, y, x_extent, y_extent)) {
                    state.pointer_to(pos, time);
                }
            }
            Request::Button { time, button, state: s } => state.pointer_button(button, button_state(s), time),
            Request::Axis { time, axis, value } => {
                if let Some(i) = axis_index(axis) {
                    let s = scroll.get_or_insert_with(|| Scroll::new(time, AxisSource::Wheel));
                    s.amount[i] += value;
                }
            }
            Request::AxisDiscrete { time, axis, value, discrete } => {
                if let Some(i) = axis_index(axis) {
                    let s = scroll.get_or_insert_with(|| Scroll::new(time, AxisSource::Wheel));
                    s.amount[i] += value;
                    s.v120[i] = Some(s.v120[i].unwrap_or(0.0) + discrete as f64 * 120.0);
                }
            }
            Request::AxisSource { axis_source: src } => {
                scroll.get_or_insert_with(|| Scroll::new(0, AxisSource::Wheel)).source = axis_source(src);
            }
            Request::AxisStop { time, axis } => {
                if let Some(i) = axis_index(axis) {
                    let s = scroll.get_or_insert_with(|| Scroll::new(time, AxisSource::Finger));
                    s.stop[i] = true;
                }
            }
            Request::Frame => {
                if let Some(s) = scroll.take() {
                    drop(scroll);
                    state.pointer_axis(s);
                }
            }
            Request::Destroy => {}
            _ => {}
        }
    }
}

/// Scrolling requests add to the frame's scroll; true when it was one.
fn gather(scroll: &mut Option<Scroll>, request: &zwlr_virtual_pointer_v1::Request) -> bool {
    use zwlr_virtual_pointer_v1::Request;
    match *request {
        Request::Axis { time, axis, value } => {
            if let Some(i) = axis_index(axis) {
                scroll.get_or_insert_with(|| Scroll::new(time, AxisSource::Wheel)).amount[i] += value;
            }
        }
        Request::AxisDiscrete { time, axis, value, discrete } => {
            if let Some(i) = axis_index(axis) {
                let s = scroll.get_or_insert_with(|| Scroll::new(time, AxisSource::Wheel));
                s.amount[i] += value;
                s.v120[i] = Some(s.v120[i].unwrap_or(0.0) + discrete as f64 * 120.0);
            }
        }
        Request::AxisSource { axis_source: src } => {
            scroll.get_or_insert_with(|| Scroll::new(0, AxisSource::Wheel)).source = axis_source(src);
        }
        Request::AxisStop { time, axis } => {
            if let Some(i) = axis_index(axis) {
                scroll.get_or_insert_with(|| Scroll::new(time, AxisSource::Finger)).stop[i] = true;
            }
        }
        _ => return false,
    }
    true
}

/// Motion and buttons of a pointer on a transient seat.
fn transient_request(state: &mut Nan, seat: &Seat<Nan>, output: Option<&Output>, request: zwlr_virtual_pointer_v1::Request) {
    use zwlr_virtual_pointer_v1::Request;
    match request {
        Request::Motion { time, dx, dy } => {
            if let Some(at) = state.transient_loc(seat) {
                state.transient_motion(seat, at + Point::from((dx, dy)), time);
            }
        }
        Request::MotionAbsolute { time, x, y, x_extent, y_extent } => {
            let area = state.virtual_area(output);
            if let Some(pos) = area.and_then(|a| absolute(a, x, y, x_extent, y_extent)) {
                state.transient_motion(seat, pos, time);
            }
        }
        Request::Button { time, button, state: s } => state.transient_button(seat, button, button_state(s), time),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_maps_onto_the_area() {
        let area = Rectangle::new((100, 0).into(), (1920, 1080).into());
        assert_eq!(absolute(area, 0, 0, 1000, 1000), Some(Point::from((100.0, 0.0))));
        assert_eq!(absolute(area, 500, 500, 1000, 1000), Some(Point::from((1060.0, 540.0))));
        // past the extent: the far edge, not outside
        assert_eq!(absolute(area, 2000, 1000, 1000, 1000), Some(Point::from((2020.0, 1080.0))));
        assert_eq!(absolute(area, 1, 1, 0, 10), None);
    }

    #[test]
    fn enums_from_the_wire() {
        assert_eq!(button_state(WEnum::Value(wl_pointer::ButtonState::Pressed)), ButtonState::Pressed);
        assert_eq!(button_state(WEnum::Unknown(7)), ButtonState::Released);
        assert_eq!(axis_index(WEnum::Value(wl_pointer::Axis::VerticalScroll)), Some(1));
        assert_eq!(axis_index(WEnum::Unknown(9)), None);
        assert_eq!(axis_source(WEnum::Value(wl_pointer::AxisSource::Finger)), AxisSource::Finger);
    }
}
