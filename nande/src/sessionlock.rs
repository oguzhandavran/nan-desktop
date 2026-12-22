//! ext-session-lock-v1: outside lock screens (swaylock, hyprlock, gtklock).
//!
//! While a client holds the lock nothing else is drawn or gets input: each
//! screen shows that client's lock surface (black until it has one), and
//! keys and the pointer go to it. `locked` is only sent once every screen
//! has been drawn blank. If the locking client goes away without unlocking
//! (it crashed, or was killed) the session does not open: NaNDE's own PAM
//! lock takes over.

use smithay::reexports::wayland_protocols::ext::session_lock::v1::server::ext_session_lock_v1::ExtSessionLockV1;
use smithay::reexports::wayland_server::protocol::wl_output::WlOutput;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource;
use smithay::utils::{Logical, Point};
use smithay::wayland::session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker};

use crate::state::Nan;

pub struct ExtLock {
    /// The client's lock object: gone without an unlock means it died.
    pub resource: ExtSessionLockV1,
    /// Sent `locked` once every screen has been drawn without windows.
    pub confirm: Option<SessionLocker>,
    /// Screens drawn blank since the lock began.
    pub blanked: Vec<usize>,
    pub surfaces: Vec<(LockSurface, WlOutput)>,
}

impl ExtLock {
    /// The lock surface for `output`, if the client made one.
    pub fn surface_for(&self, output: &smithay::output::Output) -> Option<&LockSurface> {
        self.surfaces.iter().find(|(s, o)| s.alive() && output.owns(o)).map(|(s, _)| s)
    }
}

impl SessionLockHandler for Nan {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        tracing::info!("session locked by a client");
        let resource = confirmation.ext_session_lock().clone();
        // NaNDE's own lock steps aside for the client's; it comes back if that one dies
        self.lock = None;
        self.ext_lock = Some(ExtLock { resource, confirm: Some(confirmation), blanked: Vec::new(), surfaces: Vec::new() });
        self.relayout();
    }

    fn unlock(&mut self) {
        tracing::info!("session unlocked by the lock client");
        self.ext_lock = None;
        self.relayout();
    }

    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        let Some(screen) = self.screens.iter().find(|s| s.output.owns(&output)) else { return };
        let (w, h) = screen.size;
        surface.with_pending_state(|s| s.size = Some((w.max(1) as u32, h.max(1) as u32).into()));
        surface.send_configure();
        if let Some(l) = self.ext_lock.as_mut() {
            l.surfaces.push((surface, output));
        }
        self.relayout();
    }
}
smithay::delegate_session_lock!(Nan);

impl Nan {
    /// Locked by NaNDE or by a lock client: no windows, no input for them.
    pub fn locked(&self) -> bool {
        self.lock.is_some() || self.ext_lock.is_some()
    }

    /// The lock client's surface under `pos`, while it holds the lock.
    pub fn lock_surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        let l = self.ext_lock.as_ref()?;
        let si = self.screen_at(pos)?;
        let s = &self.screens[si];
        let surf = l.surface_for(&s.output)?;
        Some((surf.wl_surface().clone(), s.origin.to_f64()))
    }

    /// The lock surface that gets keys: the one on the active screen.
    pub fn lock_keyboard_focus(&self) -> Option<WlSurface> {
        let l = self.ext_lock.as_ref()?;
        let s = self.screens.get(self.active)?;
        l.surface_for(&s.output).or_else(|| l.surfaces.iter().map(|(s, _)| s).find(|s| s.alive())).map(|s| s.wl_surface().clone())
    }

    /// After a frame on screen `si`: once all screens are blank, tell the
    /// client it holds the lock.
    pub fn lock_blanked(&mut self, si: usize) {
        let n = self.screens.len();
        let Some(l) = self.ext_lock.as_mut() else { return };
        if l.confirm.is_none() {
            return;
        }
        if !l.blanked.contains(&si) {
            l.blanked.push(si);
        }
        if (0..n).all(|i| l.blanked.contains(&i)) {
            if let Some(c) = l.confirm.take() {
                c.lock();
                tracing::info!("session lock confirmed");
            }
        }
    }

    /// A lock client that died while holding the lock: keep the session
    /// locked with NaNDE's own lock.
    pub fn lock_watch(&mut self) {
        let dead = self.ext_lock.as_ref().is_some_and(|l| !l.resource.is_alive());
        if dead {
            tracing::warn!("the lock client went away without unlocking: NaNDE's lock takes over");
            self.ext_lock = None;
            self.lock = Some(crate::lock::Lock::with_finger(self.lock_tx.clone()));
            self.relayout();
        }
    }
}
