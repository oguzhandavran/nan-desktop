//! xdg-toplevel-drag-v1: a browser tab torn off its window. The app starts
//! an ordinary drag and attaches a toplevel (the new window holding the tab)
//! to it; while the drag lasts NaNDE floats that window under the pointer,
//! at the offset the app asked for. The window takes no part in choosing the
//! drop target, so the tab can be dropped back onto a tab bar. When the drag
//! ends the window stays floating where it was let go.

use std::sync::Mutex;

use smithay::desktop::Window;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::XdgToplevel;
use smithay::reexports::wayland_protocols::xdg::toplevel_drag::v1::server::{
    xdg_toplevel_drag_manager_v1::{self, XdgToplevelDragManagerV1},
    xdg_toplevel_drag_v1::{self, XdgToplevelDragV1},
};
use smithay::reexports::wayland_server::{
    protocol::{wl_data_source::WlDataSource, wl_surface::WlSurface},
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use smithay::utils::{Logical, Point};

use crate::grid::CellRect;
use crate::state::Nan;

pub fn init(dh: &DisplayHandle) {
    dh.create_global::<Nan, XdgToplevelDragManagerV1, _>(1, ());
}

/// One drag object: its data source and the window attached to it.
pub struct DragData {
    source: WlDataSource,
    attached: Mutex<Option<(XdgToplevel, Point<i32, Logical>)>>,
}

/// The toplevel drags clients made, and the one whose drag runs now.
#[derive(Default)]
pub struct ToplevelDrags {
    all: Vec<XdgToplevelDragV1>,
    pub active: Option<XdgToplevelDragV1>,
}

impl GlobalDispatch<XdgToplevelDragManagerV1, ()> for Nan {
    fn bind(_: &mut Nan, _: &DisplayHandle, _: &Client, res: New<XdgToplevelDragManagerV1>, _: &(), init: &mut DataInit<'_, Nan>) {
        init.init(res, ());
    }

    fn can_view(client: Client, _: &()) -> bool {
        crate::security::privileged(&client)
    }
}

impl Dispatch<XdgToplevelDragManagerV1, ()> for Nan {
    fn request(
        state: &mut Nan,
        _: &Client,
        manager: &XdgToplevelDragManagerV1,
        req: xdg_toplevel_drag_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        if let xdg_toplevel_drag_manager_v1::Request::GetXdgToplevelDrag { id, data_source } = req {
            state.toplevel_drags.all.retain(|d| d.is_alive());
            if state.toplevel_drags.all.iter().any(|d| d.data::<DragData>().is_some_and(|x| x.source == data_source)) {
                manager.post_error(xdg_toplevel_drag_manager_v1::Error::InvalidSource, "data_source already has a toplevel drag");
                return;
            }
            let d = init.init(id, DragData { source: data_source, attached: Mutex::new(None) });
            state.toplevel_drags.all.push(d);
        }
    }
}

impl Dispatch<XdgToplevelDragV1, DragData> for Nan {
    fn request(
        state: &mut Nan,
        _: &Client,
        drag: &XdgToplevelDragV1,
        req: xdg_toplevel_drag_v1::Request,
        data: &DragData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Nan>,
    ) {
        match req {
            xdg_toplevel_drag_v1::Request::Attach { toplevel, x_offset, y_offset } => {
                let mut a = data.attached.lock().unwrap();
                let busy = a.as_ref().is_some_and(|(t, _)| t.is_alive() && state.window_of_toplevel(t).is_some());
                if busy {
                    drag.post_error(xdg_toplevel_drag_v1::Error::ToplevelAttached, "a mapped toplevel is already attached");
                    return;
                }
                *a = Some((toplevel, (x_offset, y_offset).into()));
            }
            xdg_toplevel_drag_v1::Request::Destroy => {
                if state.toplevel_drags.active.as_ref() == Some(drag) {
                    drag.post_error(xdg_toplevel_drag_v1::Error::OngoingDrag, "the drag has not ended");
                }
                state.toplevel_drags.all.retain(|d| d != drag);
            }
            _ => {}
        }
    }
}

impl Nan {
    fn window_of_toplevel(&self, t: &XdgToplevel) -> Option<Window> {
        self.all_windows().into_iter().find(|w| w.toplevel().is_some_and(|x| x.xdg_toplevel() == t))
    }

    /// The window being dragged along, if any.
    pub fn toplevel_drag_window(&self) -> Option<(Window, Point<i32, Logical>)> {
        let d = self.toplevel_drags.active.as_ref()?;
        let data = d.data::<DragData>()?;
        let (t, offset) = data.attached.lock().unwrap().clone()?;
        Some((self.window_of_toplevel(&t)?, offset))
    }

    /// A client drag started (wl_data_device.start_drag): does a toplevel go with it?
    pub fn toplevel_drag_started(&mut self, source: Option<&WlDataSource>) {
        self.toplevel_drags.all.retain(|d| d.is_alive());
        self.toplevel_drags.active =
            source.and_then(|s| self.toplevel_drags.all.iter().find(|d| d.data::<DragData>().is_some_and(|x| x.source == *s)).cloned());
    }

    /// The drag ended (dropped or cancelled): the window stays where it is.
    pub fn toplevel_drag_ended(&mut self) {
        if let Some((w, _)) = self.toplevel_drag_window() {
            self.remember_float(&w);
        }
        self.toplevel_drags.active = None;
    }

    /// Pointer motion during the drag: float the attached window under it.
    pub fn toplevel_drag_motion(&mut self) {
        let Some((w, offset)) = self.toplevel_drag_window() else { return };
        let Some(wsi) = self.workspaces.iter().position(|ws| ws.windows.contains(&w)) else { return };
        let Some(si) = self.screens.iter().position(|s| s.workspace == wsi) else { return };
        let (cw, ch) = (self.cell_w.max(1), self.cell_h.max(1));
        let s = &self.screens[si];
        // where the window's own corner sits inside its frame (the border)
        let border = s
            .tiles
            .iter()
            .find(|t| t.window == w)
            .map(|t| (t.area.loc.x - s.origin.x - t.frame.x * cw, t.area.loc.y - s.origin.y - t.frame.y * ch))
            .unwrap_or((cw, ch));
        let corner = self.pointer_loc - s.origin.to_f64() - offset.to_f64();
        let x = ((corner.x - border.0 as f64) / cw as f64).round() as i32;
        let y = ((corner.y - border.1 as f64) / ch as f64).round() as i32;
        let area = s.work_area();
        let ws = &self.workspaces[wsi];
        let size = ws.float_rect(&w).map(|r| (r.w, r.h)).unwrap_or_else(|| {
            let r = self.float_frame(&w, area);
            (r.w, r.h)
        });
        let r = CellRect::new(x, y, size.0, size.1);
        if self.workspaces[wsi].float_rect(&w) != Some(r) {
            self.workspaces[wsi].set_float(&w, r);
            self.relayout();
        }
    }

    /// surface_under for a running toplevel drag: the dragged window is
    /// looked through.
    pub fn surface_under_but(&self, pos: Point<f64, Logical>, but: &Window) -> Option<(WlSurface, Point<f64, Logical>)> {
        use smithay::desktop::WindowSurfaceType;
        use smithay::wayland::shell::wlr_layer::Layer;
        self.layer_surface_under(pos, &[Layer::Overlay, Layer::Top])
            .or_else(|| {
                // front to back
                self.space.elements().rev().filter(|w| *w != but).find_map(|w| {
                    let loc = self.space.element_location(w)? - w.geometry().loc;
                    w.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL).map(|(s, p)| (s, (p + loc).to_f64()))
                })
            })
            .or_else(|| self.layer_surface_under(pos, &[Layer::Bottom, Layer::Background]))
    }
}
