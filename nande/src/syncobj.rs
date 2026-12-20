//! Explicit sync (linux-drm-syncobj-v1) and waiting for client buffers:
//! a commit whose buffer the GPU is still writing is held back until it is
//! ready (the acquire point, or the dmabuf's implicit fence), so a frame
//! never shows half drawn. NVIDIA and newer Mesa need this to not flicker.
//! Release points are signalled by smithay when the buffer is let go.

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::reexports::calloop::Interest;
use smithay::reexports::wayland_server::{protocol::wl_surface::WlSurface, Resource};
use smithay::wayland::compositor::{add_blocker, add_pre_commit_hook, with_states, BufferAssignment, CompositorHandler, SurfaceAttributes};
use smithay::wayland::dmabuf::get_dmabuf;
use smithay::wayland::drm_syncobj::{DrmSyncobjCachedState, DrmSyncobjHandler, DrmSyncobjState};

use crate::state::Nan;

impl DrmSyncobjHandler for Nan {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.syncobj_state.as_mut()
    }
}
smithay::delegate_drm_syncobj!(Nan);

/// Hold a new surface's commits until their buffers are ready.
pub fn watch(surface: &WlSurface) {
    add_pre_commit_hook::<Nan, _>(surface, |state, _dh, surface| {
        let mut acquire = None;
        let dmabuf: Option<Dmabuf> = with_states(surface, |data| {
            acquire.clone_from(&data.cached_state.get::<DrmSyncobjCachedState>().pending().acquire_point);
            data.cached_state.get::<SurfaceAttributes>().pending().buffer.as_ref().and_then(|b| match b {
                BufferAssignment::NewBuffer(buffer) => get_dmabuf(buffer).cloned().ok(),
                _ => None,
            })
        });
        let Some(dmabuf) = dmabuf else { return };
        let Some(client) = surface.client() else { return };
        // explicit sync first: the client said which point to wait for
        if let Some(point) = acquire {
            if let Ok((blocker, source)) = point.generate_blocker() {
                let c = client.clone();
                let ok = state.loop_handle.insert_source(source, move |_, _, state: &mut Nan| {
                    let dh = state.display_handle.clone();
                    state.client_compositor_state(&c).blocker_cleared(state, &dh);
                    Ok(())
                });
                if ok.is_ok() {
                    add_blocker(surface, blocker);
                    return;
                }
            }
        }
        // else the buffer's own (implicit) fence
        if let Ok((blocker, source)) = dmabuf.generate_blocker(Interest::READ) {
            let ok = state.loop_handle.insert_source(source, move |_, _, state: &mut Nan| {
                let dh = state.display_handle.clone();
                state.client_compositor_state(&client).blocker_cleared(state, &dh);
                Ok(())
            });
            if ok.is_ok() {
                add_blocker(surface, blocker);
            }
        }
    });
}
