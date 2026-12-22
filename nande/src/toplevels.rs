//! wlr-foreign-toplevel-management: task bars and docks (waybar's taskbar,
//! nwg-panel, nwg-dock) list every window with its title, app id, state and
//! screens, and can focus, close, minimize, maximize or fullscreen it.
//!
//! Each window gets an id; every bound manager holds one handle per window.
//! `sync_toplevels` compares what each window looks like now with what was
//! last sent and sends only the changes.

use smithay::{
    desktop::Window,
    output::Output,
    reexports::{
        wayland_protocols_wlr::foreign_toplevel::v1::server::{
            zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
            zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
        },
        wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource},
    },
    utils::IsAlive,
};

use crate::state::Nan;

const VERSION: u32 = 3;

/// What a client is told about a window.
#[derive(Clone, PartialEq, Default)]
struct Info {
    title: String,
    app_id: String,
    /// zwlr_foreign_toplevel_handle_v1.state values, ascending.
    states: Vec<u32>,
    outputs: Vec<Output>,
}

struct Entry {
    id: u64,
    window: Window,
    info: Info,
    handles: Vec<ZwlrForeignToplevelHandleV1>,
}

pub struct Toplevels {
    managers: Vec<ZwlrForeignToplevelManagerV1>,
    entries: Vec<Entry>,
    next_id: u64,
}

/// A handle's window, by entry id.
pub struct HandleData(u64);

impl Toplevels {
    pub fn new(dh: &DisplayHandle) -> Self {
        dh.create_global::<Nan, ZwlrForeignToplevelManagerV1, _>(VERSION, ());
        Toplevels { managers: Vec::new(), entries: Vec::new(), next_id: 1 }
    }

    fn window(&self, id: u64) -> Option<Window> {
        self.entries.iter().find(|e| e.id == id).map(|e| e.window.clone())
    }
}

/// Send a handle what differs from `old` (everything for a new handle).
fn send_info(dh: &DisplayHandle, h: &ZwlrForeignToplevelHandleV1, old: Option<&Info>, new: &Info) {
    let fresh = old.is_none();
    let old = old.cloned().unwrap_or_default();
    if fresh || old.title != new.title {
        h.title(new.title.clone());
    }
    if fresh || old.app_id != new.app_id {
        h.app_id(new.app_id.clone());
    }
    if let Ok(client) = dh.get_client(h.id()) {
        for o in old.outputs.iter().filter(|o| !new.outputs.contains(o)) {
            for wo in o.client_outputs(&client) {
                h.output_leave(&wo);
            }
        }
        for o in new.outputs.iter().filter(|o| !old.outputs.contains(o)) {
            for wo in o.client_outputs(&client) {
                h.output_enter(&wo);
            }
        }
    }
    if fresh || old.states != new.states {
        let bytes: Vec<u8> = new.states.iter().flat_map(|s| s.to_ne_bytes()).collect();
        h.state(bytes);
    }
    h.done();
}

/// A new handle for `entry` on `manager`, sent in full.
fn announce(dh: &DisplayHandle, manager: &ZwlrForeignToplevelManagerV1, entry: &mut Entry) {
    let Ok(client) = dh.get_client(manager.id()) else { return };
    let Ok(h) = client.create_resource::<ZwlrForeignToplevelHandleV1, HandleData, Nan>(dh, manager.version(), HandleData(entry.id)) else {
        return;
    };
    manager.toplevel(&h);
    send_info(dh, &h, None, &entry.info);
    entry.handles.push(h);
}

impl Nan {
    /// The window as task bars should see it now.
    fn toplevel_info(&self, w: &Window, focus: Option<&Window>) -> Info {
        use zwlr_foreign_toplevel_handle_v1::State;
        let mut states = Vec::new();
        let ws = self.workspaces.iter().position(|ws| ws.windows.contains(w));
        if let Some(i) = ws {
            let ws = &self.workspaces[i];
            if ws.monocle && ws.focused() == Some(w) && ws.float_rect(w).is_none() {
                states.push(State::Maximized as u32);
            }
            if focus == Some(w) {
                states.push(State::Activated as u32);
            }
            if ws.fullscreen.as_ref() == Some(w) {
                states.push(State::Fullscreen as u32);
            }
        } else if self.minimized.contains(w) {
            states.push(State::Minimized as u32);
        }
        states.sort_unstable();
        let outputs = ws
            .map(|i| self.screens.iter().filter(|s| s.workspace == i).map(|s| s.output.clone()).collect())
            .unwrap_or_default();
        Info { title: crate::state::window_title(w), app_id: crate::state::window_app_id(w), states, outputs }
    }

    /// Every window there is: on workspaces, minimized, the hidden scratchpad.
    pub fn all_windows(&self) -> Vec<Window> {
        let mut all: Vec<Window> = self.workspaces.iter().flat_map(|w| w.windows.iter().cloned()).collect();
        all.extend(self.minimized.iter().cloned());
        if let Some(s) = self.scratch.as_ref().filter(|s| !all.contains(s)) {
            all.push(s.clone());
        }
        all.retain(|w| w.alive());
        all
    }

    /// Keep the task bars' window lists in step with the windows.
    pub fn sync_toplevels(&mut self) {
        let dh = self.display_handle.clone();
        let focus = self.keyboard_focus_surface().and_then(|s| self.find_window(&s)).map(|(_, w)| w);
        let all = self.all_windows();
        let infos: Vec<(Window, Info)> = all.into_iter().map(|w| {
            let info = self.toplevel_info(&w, focus.as_ref());
            (w, info)
        }).collect();
        let t = &mut self.protocols.wlr_toplevels;
        t.managers.retain(|m| m.is_alive());
        // gone windows: their handles are closed
        t.entries.retain(|e| {
            let keep = infos.iter().any(|(w, _)| *w == e.window);
            if !keep {
                for h in e.handles.iter().filter(|h| h.is_alive()) {
                    h.closed();
                }
            }
            keep
        });
        for (w, info) in infos {
            match t.entries.iter_mut().find(|e| e.window == w) {
                Some(e) => {
                    e.handles.retain(|h| h.is_alive());
                    if e.info != info {
                        for h in &e.handles {
                            send_info(&dh, h, Some(&e.info), &info);
                        }
                        e.info = info;
                    }
                }
                None => {
                    let mut e = Entry { id: t.next_id, window: w, info, handles: Vec::new() };
                    t.next_id += 1;
                    for m in &t.managers {
                        announce(&dh, m, &mut e);
                    }
                    t.entries.push(e);
                }
            }
        }
    }

    /// Bring a minimized window back onto the current workspace.
    pub fn restore_window(&mut self, w: &Window) {
        if let Some(i) = self.minimized.iter().position(|x| x == w) {
            let w = self.minimized.remove(i);
            self.minimized.push(w);
            self.restore();
        }
    }
}

impl GlobalDispatch<ZwlrForeignToplevelManagerV1, ()> for Nan {
    fn bind(
        state: &mut Nan,
        dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrForeignToplevelManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Nan>,
    ) {
        let manager = init.init(resource, ());
        let t = &mut state.protocols.wlr_toplevels;
        for e in &mut t.entries {
            announce(dh, &manager, e);
        }
        t.managers.push(manager);
    }

    /// Sandboxed clients do not see other apps' windows.
    fn can_view(client: Client, _data: &()) -> bool {
        crate::security::privileged(&client)
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        manager: &ZwlrForeignToplevelManagerV1,
        request: zwlr_foreign_toplevel_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Nan>,
    ) {
        if let zwlr_foreign_toplevel_manager_v1::Request::Stop = request {
            state.protocols.wlr_toplevels.managers.retain(|m| m != manager);
            manager.finished();
        }
    }
}

impl Dispatch<ZwlrForeignToplevelHandleV1, HandleData> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        _handle: &ZwlrForeignToplevelHandleV1,
        request: zwlr_foreign_toplevel_handle_v1::Request,
        data: &HandleData,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Nan>,
    ) {
        use zwlr_foreign_toplevel_handle_v1::Request;
        // the window may be gone already; then the request does nothing
        let Some(w) = state.protocols.wlr_toplevels.window(data.0) else { return };
        let minimized = state.minimized.contains(&w);
        match request {
            Request::Activate { .. } => {
                if minimized {
                    state.restore_window(&w);
                } else if state.scratch.as_ref() == Some(&w) && !state.workspaces.iter().any(|ws| ws.windows.contains(&w)) {
                    state.toggle_scratch();
                } else {
                    state.focus_window(&w);
                }
            }
            Request::Close => {
                if let Some(tl) = w.toplevel() {
                    tl.send_close();
                }
            }
            Request::SetMinimized => {
                if !minimized {
                    state.minimize(&w);
                }
            }
            Request::UnsetMinimized => state.restore_window(&w),
            Request::SetMaximized => {
                state.restore_window(&w);
                state.maximize(&w, true);
            }
            Request::UnsetMaximized => state.maximize(&w, false),
            Request::SetFullscreen { .. } => {
                state.restore_window(&w);
                state.set_fullscreen(Some(w), Some(true));
            }
            Request::UnsetFullscreen => state.set_fullscreen(Some(w), Some(false)),
            // where the bar shows the window: minimize animations only, none here
            Request::SetRectangle { .. } | Request::Destroy => return,
            _ => return,
        }
        state.sync_toplevels();
    }
}
