//! ext-workspace-v1: bars (waybar's ext/workspaces, nwg-panel) see the nine
//! workspaces with their names and state, and switch between them.
//!
//! One workspace group per screen. A workspace shown on a screen is in that
//! screen's group; the hidden ones are in the active screen's group, where
//! activating them brings them up. Every manager remembers what it was last
//! told, and `sync_workspaces` sends it only the changes.

use std::sync::atomic::{AtomicBool, Ordering};

use smithay::{
    output::Output,
    reexports::{
        wayland_protocols::ext::workspace::v1::server::{
            ext_workspace_group_handle_v1::{self, ExtWorkspaceGroupHandleV1, GroupCapabilities},
            ext_workspace_handle_v1::{self, ExtWorkspaceHandleV1, State, WorkspaceCapabilities},
            ext_workspace_manager_v1::{self, ExtWorkspaceManagerV1},
        },
        wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource},
    },
};

use crate::layout::WORKSPACES;
use crate::state::Nan;

/// What the workspaces look like, as a client is told.
#[derive(Clone, PartialEq, Default)]
struct Snapshot {
    /// One group per screen, in screen order.
    outputs: Vec<Output>,
    /// Per workspace: name, state bits, its group's output.
    workspaces: Vec<(String, u32, Option<Output>)>,
}

struct Manager {
    resource: ExtWorkspaceManagerV1,
    sent: Snapshot,
    groups: Vec<(Output, ExtWorkspaceGroupHandleV1)>,
    /// One handle per workspace, made on the first sync.
    handles: Vec<ExtWorkspaceHandleV1>,
}

pub struct Workspaces {
    managers: Vec<Manager>,
}

/// A workspace handle: its index, and an activate waiting for commit.
pub struct HandleData {
    index: usize,
    activate: AtomicBool,
}

/// "3", or "3:web" when workspace 3 has a name: as the bar shows it.
pub fn label(names: &[String], i: usize) -> String {
    match names.get(i).filter(|s| !s.is_empty()) {
        Some(n) => format!("{}:{n}", i + 1),
        None => (i + 1).to_string(),
    }
}

impl Workspaces {
    pub fn new(dh: &DisplayHandle) -> Self {
        dh.create_global::<Nan, ExtWorkspaceManagerV1, _>(1, ());
        Workspaces { managers: Vec::new() }
    }
}

impl Manager {
    /// Send everything in `new` that differs from what this client has.
    fn update(&mut self, dh: &DisplayHandle, new: &Snapshot) {
        if self.sent == *new {
            return;
        }
        let Ok(client) = dh.get_client(self.resource.id()) else { return };
        let mgr = self.resource.clone();
        // groups of screens that left: their workspaces leave first
        let gone: Vec<(Output, ExtWorkspaceGroupHandleV1)> = {
            let (gone, kept) = std::mem::take(&mut self.groups).into_iter().partition(|(o, _)| !new.outputs.contains(o));
            self.groups = kept;
            gone
        };
        for (o, g) in gone {
            for (i, h) in self.handles.iter().enumerate() {
                if self.sent.workspaces.get(i).is_some_and(|w| w.2.as_ref() == Some(&o)) {
                    g.workspace_leave(h);
                }
            }
            g.removed();
            for w in self.sent.workspaces.iter_mut().filter(|w| w.2.as_ref() == Some(&o)) {
                w.2 = None;
            }
        }
        // new screens get a group
        let fresh: Vec<&Output> = new.outputs.iter().filter(|o| !self.groups.iter().any(|(x, _)| x == *o)).collect();
        for o in fresh {
            let Ok(g) = client.create_resource::<ExtWorkspaceGroupHandleV1, (), Nan>(dh, mgr.version(), ()) else { continue };
            mgr.workspace_group(&g);
            g.capabilities(GroupCapabilities::empty());
            for wo in o.client_outputs(&client) {
                g.output_enter(&wo);
            }
            self.groups.push((o.clone(), g));
        }
        // the nine workspaces, made once
        while self.handles.len() < new.workspaces.len() {
            let index = self.handles.len();
            let data = HandleData { index, activate: AtomicBool::new(false) };
            let Ok(h) = client.create_resource::<ExtWorkspaceHandleV1, HandleData, Nan>(dh, mgr.version(), data) else { return };
            mgr.workspace(&h);
            h.id(format!("nande-{}", index + 1));
            h.coordinates((index as u32).to_ne_bytes().to_vec());
            h.capabilities(WorkspaceCapabilities::Activate);
            self.handles.push(h);
        }
        let group = |groups: &[(Output, ExtWorkspaceGroupHandleV1)], o: &Option<Output>| {
            o.as_ref().and_then(|o| groups.iter().find(|(x, _)| x == o)).map(|(_, g)| g.clone())
        };
        for (i, (h, now)) in self.handles.iter().zip(&new.workspaces).enumerate() {
            let before = self.sent.workspaces.get(i);
            if before.is_none_or(|b| b.0 != now.0) {
                h.name(now.0.clone());
            }
            if before.is_none_or(|b| b.1 != now.1) {
                h.state(State::from_bits_truncate(now.1));
            }
            let was = before.and_then(|b| b.2.clone());
            if was != now.2 {
                if let Some(g) = group(&self.groups, &was) {
                    g.workspace_leave(h);
                }
                if let Some(g) = group(&self.groups, &now.2) {
                    g.workspace_enter(h);
                }
            }
        }
        mgr.done();
        self.sent = new.clone();
    }
}

impl Nan {
    fn workspace_snapshot(&self) -> Snapshot {
        let outputs: Vec<Output> = self.screens.iter().map(|s| s.output.clone()).collect();
        let active = self.screens.get(self.active).map(|s| s.output.clone());
        let workspaces = (0..WORKSPACES)
            .map(|i| {
                let name = label(&self.config.general.workspace_names, i);
                let shown = self.screens.iter().find(|s| s.workspace == i).map(|s| s.output.clone());
                let mut bits = State::empty();
                if shown.is_some() {
                    bits |= State::Active;
                }
                if self.ws_urgent(i) {
                    bits |= State::Urgent;
                }
                (name, bits.bits(), shown.or_else(|| active.clone()))
            })
            .collect();
        Snapshot { outputs, workspaces }
    }

    /// Keep the bars' workspace lists in step.
    pub fn sync_workspaces(&mut self) {
        let snap = self.workspace_snapshot();
        let dh = self.display_handle.clone();
        let ws = &mut self.protocols.ext_workspaces;
        ws.managers.retain(|m| m.resource.is_alive());
        for m in &mut ws.managers {
            m.update(&dh, &snap);
        }
    }
}

impl GlobalDispatch<ExtWorkspaceManagerV1, ()> for Nan {
    fn bind(
        state: &mut Nan,
        dh: &DisplayHandle,
        _client: &Client,
        resource: New<ExtWorkspaceManagerV1>,
        _data: &(),
        init: &mut DataInit<'_, Nan>,
    ) {
        let resource = init.init(resource, ());
        let mut m = Manager { resource, sent: Snapshot::default(), groups: Vec::new(), handles: Vec::new() };
        m.update(dh, &state.workspace_snapshot());
        state.protocols.ext_workspaces.managers.push(m);
    }

    /// Sandboxed clients do not switch workspaces.
    fn can_view(client: Client, _data: &()) -> bool {
        crate::security::privileged(&client)
    }
}

impl Dispatch<ExtWorkspaceManagerV1, ()> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        resource: &ExtWorkspaceManagerV1,
        request: ext_workspace_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Nan>,
    ) {
        use ext_workspace_manager_v1::Request;
        match request {
            Request::Commit => {
                let Some(m) = state.protocols.ext_workspaces.managers.iter().find(|m| m.resource == *resource) else { return };
                // the last workspace asked for wins
                let want = m
                    .handles
                    .iter()
                    .filter_map(|h| h.data::<HandleData>())
                    .filter(|d| d.activate.swap(false, Ordering::SeqCst))
                    .map(|d| d.index)
                    .last();
                if let Some(i) = want {
                    match state.screens.iter().position(|s| s.workspace == i) {
                        Some(si) => state.active = si,
                        None => state.view(i),
                    }
                    state.relayout();
                }
            }
            Request::Stop => {
                state.protocols.ext_workspaces.managers.retain(|m| m.resource != *resource);
                resource.finished();
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtWorkspaceGroupHandleV1, ()> for Nan {
    fn request(
        _state: &mut Nan,
        _client: &Client,
        _resource: &ExtWorkspaceGroupHandleV1,
        _request: ext_workspace_group_handle_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Nan>,
    ) {
        // the nine workspaces are fixed: create_workspace is not offered
    }
}

impl Dispatch<ExtWorkspaceHandleV1, HandleData> for Nan {
    fn request(
        _state: &mut Nan,
        _client: &Client,
        _resource: &ExtWorkspaceHandleV1,
        request: ext_workspace_handle_v1::Request,
        data: &HandleData,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Nan>,
    ) {
        // applied at the manager's commit; deactivate, assign and remove are not offered
        if let ext_workspace_handle_v1::Request::Activate = request {
            data.activate.store(true, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn labels() {
        let names = vec!["web".to_string(), String::new()];
        assert_eq!(super::label(&names, 0), "1:web");
        assert_eq!(super::label(&names, 1), "2");
        assert_eq!(super::label(&names, 8), "9");
    }
}
