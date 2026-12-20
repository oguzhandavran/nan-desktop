//! wp-tearing-control-v1: a game says it would rather tear than wait. The
//! hint is kept per surface; NaNDE turns variable refresh (VRR) on for a
//! fullscreen window that asks for it (`general.vrr = "games"`), the low
//! latency path smithay offers today (it has no async page flips yet).

use std::sync::Mutex;

use smithay::reexports::wayland_protocols::wp::tearing_control::v1::server::{
    wp_tearing_control_manager_v1::{self, WpTearingControlManagerV1},
    wp_tearing_control_v1::{self, PresentationHint, WpTearingControlV1},
};
use smithay::reexports::wayland_server::{
    backend::GlobalId, protocol::wl_surface::WlSurface, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, Weak,
};
use smithay::wayland::compositor::with_states;
use smithay::wayland::seat::WaylandFocus;

use crate::state::Nan;

/// The surface's wish: true for "async" (may tear).
#[derive(Default)]
struct Hint(Mutex<bool>);

pub fn wants_async(surface: &WlSurface) -> bool {
    with_states(surface, |s| s.data_map.get::<Hint>().is_some_and(|h| *h.0.lock().unwrap()))
}

fn set(surface: &WlSurface, on: bool) {
    with_states(surface, |s| {
        s.data_map.insert_if_missing_threadsafe(Hint::default);
        if let Some(h) = s.data_map.get::<Hint>() {
            *h.0.lock().unwrap() = on;
        }
    });
}

pub fn global(dh: &DisplayHandle) -> GlobalId {
    dh.create_global::<Nan, WpTearingControlManagerV1, ()>(1, ())
}

impl GlobalDispatch<WpTearingControlManagerV1, ()> for Nan {
    fn bind(_: &mut Self, _: &DisplayHandle, _: &Client, res: New<WpTearingControlManagerV1>, _: &(), init: &mut DataInit<'_, Self>) {
        init.init(res, ());
    }
}

impl Dispatch<WpTearingControlManagerV1, ()> for Nan {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WpTearingControlManagerV1,
        req: wp_tearing_control_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let wp_tearing_control_manager_v1::Request::GetTearingControl { id, surface } = req {
            init.init(id, surface.downgrade());
        }
    }
}

impl Dispatch<WpTearingControlV1, Weak<WlSurface>> for Nan {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WpTearingControlV1,
        req: wp_tearing_control_v1::Request,
        surface: &Weak<WlSurface>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        let Ok(surface) = surface.upgrade() else { return };
        match req {
            wp_tearing_control_v1::Request::SetPresentationHint { hint } => {
                set(&surface, matches!(hint.into_result(), Ok(PresentationHint::Async)));
            }
            // destroying it goes back to vsync
            wp_tearing_control_v1::Request::Destroy => set(&surface, false),
            _ => {}
        }
    }
}

impl Nan {
    /// Should this screen run with variable refresh now? `general.vrr`:
    /// "off" (default), "on" (always), "games" (a fullscreen window, or one
    /// that asked to tear).
    pub fn vrr_wanted(&self, si: usize) -> bool {
        let mode = self.config.general.vrr.as_deref().unwrap_or("off");
        match mode {
            "on" => true,
            "games" => {
                let Some(s) = self.screens.get(si) else { return false };
                let ws = &self.workspaces[s.workspace];
                // a fullscreen window, or the focused one asking to tear
                let focused_async = ws.windows.get(ws.focus).and_then(|w| w.wl_surface()).is_some_and(|surf| wants_async(&surf));
                ws.fullscreen.is_some() || focused_async
            }
            _ => false,
        }
    }
}
