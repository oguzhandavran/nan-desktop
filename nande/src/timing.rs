//! Frame pacing for games and video: wp-fifo-v1 (a commit waits for the
//! previous one to have been shown) and wp-commit-timing-v1 (a commit waits
//! for its target time). smithay places the blockers on commit; after each
//! frame on a screen the barriers of what it shows are let go here.

use std::time::Duration;

use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource;
use smithay::utils::{Clock, Monotonic, Time};
use smithay::wayland::commit_timing::{CommitTimerBarrierStateUserData, CommitTimingManagerState, Timestamp};
use smithay::wayland::compositor::{with_surface_tree_downward, CompositorHandler, TraversalAction};
use smithay::wayland::fifo::{FifoBarrierCachedState, FifoManagerState};

use crate::state::Nan;

smithay::delegate_fifo!(Nan);
smithay::delegate_commit_timing!(Nan);

pub struct Timing {
    #[allow(dead_code)] // the globals live as long as these
    pub fifo: FifoManagerState,
    #[allow(dead_code)]
    pub commit_timing: CommitTimingManagerState,
}

impl Timing {
    pub fn new(dh: &smithay::reexports::wayland_server::DisplayHandle) -> Self {
        Self { fifo: FifoManagerState::new::<Nan>(dh), commit_timing: CommitTimingManagerState::new::<Nan>(dh) }
    }
}

/// Let go the barriers in `root`'s tree that this frame passes; true when
/// one was let go (its client's blocked commits can go on).
fn release(root: &WlSurface, target: Timestamp) -> bool {
    let mut cleared = false;
    with_surface_tree_downward(
        root,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, states, _| {
            if let Some(b) = states.cached_state.get::<FifoBarrierCachedState>().current().barrier.take() {
                b.signal();
                cleared = true;
            }
            if let Some(timer) = states.data_map.get::<CommitTimerBarrierStateUserData>() {
                if timer.lock().unwrap().signal_until(target) {
                    cleared = true;
                }
            }
        },
        |_, _, _| true,
    );
    cleared
}

impl Nan {
    /// Windows nobody sees (other workspaces, minimized) move on about once
    /// a second instead of waiting forever for a frame that never comes.
    pub fn release_hidden(&mut self) {
        let shown: Vec<_> = self.screens.iter().flat_map(|s| s.tiles.iter().map(|t| t.window.clone())).collect();
        let far: Timestamp = (Clock::<Monotonic>::new().now() + Duration::from_secs(1)).into();
        let mut clients = Vec::new();
        for w in self.workspaces.iter().flat_map(|ws| ws.windows.iter()).chain(self.minimized.iter()) {
            if shown.contains(w) {
                continue;
            }
            let Some(tl) = w.toplevel() else { continue };
            let root = tl.wl_surface();
            if release(root, far) {
                if let Some(c) = root.client() {
                    if !clients.contains(&c) {
                        clients.push(c);
                    }
                }
            }
        }
        let dh = self.display_handle.clone();
        for c in clients {
            self.client_compositor_state(&c).blocker_cleared(self, &dh);
        }
    }

    /// After a frame on screen `si`: the next one is about a refresh away.
    pub fn release_barriers(&mut self, si: usize) {
        let Some(screen) = self.screens.get(si) else { return };
        let refresh = screen
            .output
            .current_mode()
            .map(|m| Duration::from_micros(1_000_000_000 / m.refresh.max(1) as u64))
            .unwrap_or(Duration::from_micros(16_667));
        let now: Time<Monotonic> = Clock::<Monotonic>::new().now();
        let target: Timestamp = (now + refresh).into();
        let mut roots: Vec<WlSurface> = screen.tiles.iter().filter_map(|t| t.window.toplevel().map(|tl| tl.wl_surface().clone())).collect();
        roots.extend(crate::layers::layer_surfaces(&screen.output));
        let mut clients = Vec::new();
        for r in &roots {
            if release(r, target) {
                if let Some(c) = r.client() {
                    if !clients.contains(&c) {
                        clients.push(c);
                    }
                }
            }
        }
        let dh = self.display_handle.clone();
        for c in clients {
            self.client_compositor_state(&c).blocker_cleared(self, &dh);
        }
    }
}
