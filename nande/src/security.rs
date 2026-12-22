//! wp-security-context-v1: sandboxed clients (Flatpak and the like) get no
//! privileged globals. A sandbox engine opens a socket for its app through
//! this protocol; clients that come in on that socket carry the context and
//! cannot read the clipboard in the background, type for others, read the
//! screen, list other apps' windows, lock the session or make contexts of
//! their own.

use std::sync::Arc;

use smithay::reexports::wayland_server::Client;
use smithay::wayland::security_context::{SecurityContext, SecurityContextHandler, SecurityContextListenerSource, SecurityContextState};

use crate::state::{ClientState, Nan};

smithay::delegate_security_context!(Nan);

/// Is `client` free of a sandbox (may it see privileged globals)?
pub fn privileged(client: &Client) -> bool {
    client.get_data::<ClientState>().is_none_or(|d| d.security_context.is_none())
}

pub fn global(dh: &smithay::reexports::wayland_server::DisplayHandle) -> SecurityContextState {
    SecurityContextState::new::<Nan, _>(dh, privileged)
}

impl SecurityContextHandler for Nan {
    fn context_created(&mut self, source: SecurityContextListenerSource, context: SecurityContext) {
        tracing::info!("security context: {:?} {:?}", context.sandbox_engine, context.app_id);
        let res = self.loop_handle.insert_source(source, move |stream, _, state: &mut Nan| {
            let data = ClientState { security_context: Some(context.clone()), ..Default::default() };
            if let Err(e) = state.display_handle.insert_client(stream, Arc::new(data)) {
                tracing::warn!("sandboxed client insert failed: {e}");
            }
        });
        if let Err(e) = res {
            tracing::warn!("security context listener: {e}");
        }
    }
}
