//! wp-drm-lease-v1: VR headsets (connectors marked "non-desktop") are not
//! made screens; they are offered to clients like Monado or SteamVR, which
//! lease the connector, a free CRTC and its primary plane and drive the
//! headset themselves.

use std::cell::RefCell;
use std::rc::Rc;

use smithay::backend::drm::{DrmDevice, DrmNode, NodeType};
use smithay::reexports::drm::control::{connector, crtc, Device as ControlDevice, ResourceHandles};
use smithay::wayland::drm_lease::{DrmLease, DrmLeaseBuilder, DrmLeaseHandler, DrmLeaseRequest, DrmLeaseState, LeaseRejected};

use crate::state::Nan;

/// What the lease handler needs from the TTY backend.
pub trait LeaseDevice {
    fn drm(&self) -> &DrmDevice;
    /// CRTCs NaNDE drives itself
    fn used_crtcs(&self) -> Vec<crtc::Handle>;
}

pub struct Lease {
    pub state: DrmLeaseState,
    pub device: Rc<RefCell<dyn LeaseDevice>>,
    pub active: Vec<DrmLease>,
    /// headsets offered now
    pub offered: Vec<connector::Handle>,
}

impl Lease {
    pub fn new(dh: &smithay::reexports::wayland_server::DisplayHandle, device: Rc<RefCell<dyn LeaseDevice>>) -> Option<Self> {
        let id = device.borrow().drm().device_id();
        let node = DrmNode::from_dev_id(id).ok()?.node_with_type(NodeType::Primary)?.ok()?;
        match DrmLeaseState::new::<Nan>(dh, &node) {
            Ok(state) => Some(Lease { state, device, active: Vec::new(), offered: Vec::new() }),
            Err(e) => {
                tracing::info!("drm lease unavailable: {e:?}");
                None
            }
        }
    }

    /// Offer the headsets plugged in now, withdraw the ones gone.
    pub fn sync(&mut self, headsets: &[(connector::Handle, String)]) {
        for (h, name) in headsets {
            if !self.offered.contains(h) {
                tracing::info!("offering {name} for lease (non-desktop)");
                self.state.add_connector::<Nan>(*h, name.clone(), "VR headset".into());
                self.offered.push(*h);
            }
        }
        let gone: Vec<connector::Handle> = self.offered.iter().filter(|h| !headsets.iter().any(|(x, _)| x == *h)).copied().collect();
        for h in gone {
            self.state.withdraw_connector(h);
            self.offered.retain(|x| *x != h);
        }
    }
}

/// Is the connector a VR headset ("non-desktop" property set)?
pub fn non_desktop(drm: &DrmDevice, conn: connector::Handle) -> bool {
    let Ok(props) = drm.get_properties(conn) else { return false };
    let (ids, values) = props.as_props_and_values();
    ids.iter().zip(values).any(|(id, v)| {
        drm.get_property(*id).is_ok_and(|p| p.name().to_str() == Ok("non-desktop")) && *v == 1
    })
}

/// A CRTC the connector can use that nobody holds.
fn free_crtc(drm: &DrmDevice, res: &ResourceHandles, conn: connector::Handle, taken: &[crtc::Handle]) -> Option<crtc::Handle> {
    let info = drm.get_connector(conn, false).ok()?;
    info.encoders()
        .iter()
        .filter_map(|e| drm.get_encoder(*e).ok())
        .flat_map(|enc| res.filter_crtcs(enc.possible_crtcs()))
        .find(|c| !taken.contains(c))
}

impl DrmLeaseHandler for Nan {
    fn drm_lease_state(&mut self, _node: DrmNode) -> &mut DrmLeaseState {
        &mut self.drm_lease.as_mut().expect("lease global without state").state
    }

    fn lease_request(&mut self, _node: DrmNode, request: DrmLeaseRequest) -> Result<DrmLeaseBuilder, LeaseRejected> {
        let lease = self.drm_lease.as_ref().ok_or_else(LeaseRejected::default)?;
        let dev = lease.device.borrow();
        let drm = dev.drm();
        let res = drm.resource_handles().map_err(LeaseRejected::with_cause)?;
        let mut taken = dev.used_crtcs();
        taken.extend(lease.active.iter().flat_map(|l| l.crtcs().copied().collect::<Vec<_>>()));
        let mut builder = DrmLeaseBuilder::new(drm);
        for conn in request.connectors {
            // only what was offered: never a screen in use
            if !lease.offered.contains(&conn) {
                return Err(LeaseRejected::default());
            }
            let crtc = free_crtc(drm, &res, conn, &taken).ok_or_else(LeaseRejected::default)?;
            let planes = drm.planes(&crtc).map_err(LeaseRejected::with_cause)?;
            let primary = planes.primary.first().ok_or_else(LeaseRejected::default)?;
            let claim = drm.claim_plane(primary.handle, crtc).ok_or_else(LeaseRejected::default)?;
            builder.add_connector(conn);
            builder.add_crtc(crtc);
            builder.add_plane(primary.handle, claim);
            taken.push(crtc);
        }
        Ok(builder)
    }

    fn new_active_lease(&mut self, _node: DrmNode, lease: DrmLease) {
        tracing::info!("drm lease {} granted", lease.id());
        if let Some(l) = self.drm_lease.as_mut() {
            l.active.push(lease);
        }
    }

    fn lease_destroyed(&mut self, _node: DrmNode, lease_id: u32) {
        tracing::info!("drm lease {lease_id} ended");
        if let Some(l) = self.drm_lease.as_mut() {
            l.active.retain(|x| x.id() != lease_id);
        }
    }
}
smithay::delegate_drm_lease!(Nan);
