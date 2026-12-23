//! wp-color-management-v1, the honest SDR answer. NaNDE draws in plain
//! sRGB and does no color conversion, so it advertises exactly that: the
//! perceptual intent, parametric descriptions, sRGB primaries, and the sRGB
//! and gamma 2.2 transfer functions. Outputs and surface feedback report an
//! sRGB description (80 cd/m² reference). A client may tag its surfaces with
//! such a description; anything else (PQ/HLG, wide gamut, ICC) is refused as
//! the protocol says, so players and games keep sending SDR instead of HDR
//! pixels that would be shown wrong. No HDR output path exists yet.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use smithay::reexports::wayland_protocols::wp::color_management::v1::server::{
    wp_color_management_output_v1::{self, WpColorManagementOutputV1},
    wp_color_management_surface_feedback_v1::{self, WpColorManagementSurfaceFeedbackV1},
    wp_color_management_surface_v1::{self, WpColorManagementSurfaceV1},
    wp_color_manager_v1::{self, Feature, Primaries, RenderIntent, TransferFunction, WpColorManagerV1},
    wp_image_description_creator_icc_v1::{self, WpImageDescriptionCreatorIccV1},
    wp_image_description_creator_params_v1::{self, WpImageDescriptionCreatorParamsV1},
    wp_image_description_info_v1::WpImageDescriptionInfoV1,
    wp_image_description_v1::{self, WpImageDescriptionV1},
};
use smithay::reexports::wayland_server::{
    protocol::wl_surface::WlSurface, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum, Weak,
};
use smithay::wayland::compositor::with_states;

use crate::state::Nan;

/// The one description there is: sRGB. Clients compare identities.
const SRGB_ID: u32 = 1;
/// The transfer functions an sRGB display shows as they are.
const TFS: [TransferFunction; 2] = [TransferFunction::Srgb, TransferFunction::Gamma22];

pub fn init(dh: &DisplayHandle) {
    dh.create_global::<Nan, WpColorManagerV1, _>(1, ());
}

/// A surface has a color management object (one at most).
#[derive(Default)]
struct Managed(AtomicBool);

/// An image description: whether get_information may be asked.
pub struct Desc {
    info: bool,
}

/// What a parametric creator was given so far.
#[derive(Default)]
pub struct Params(Mutex<(Option<TransferFunction>, Option<Primaries>)>);

impl GlobalDispatch<WpColorManagerV1, ()> for Nan {
    fn bind(_: &mut Nan, _: &DisplayHandle, _: &Client, res: New<WpColorManagerV1>, _: &(), init: &mut DataInit<'_, Nan>) {
        let m = init.init(res, ());
        m.supported_intent(RenderIntent::Perceptual);
        m.supported_feature(Feature::Parametric);
        for tf in TFS {
            m.supported_tf_named(tf);
        }
        m.supported_primaries_named(Primaries::Srgb);
        m.done();
    }

    fn can_view(client: Client, _: &()) -> bool {
        crate::security::privileged(&client)
    }
}

/// A new sRGB description, ready at once.
fn srgb(init: &mut DataInit<'_, Nan>, id: New<WpImageDescriptionV1>, info: bool) {
    let d = init.init(id, Desc { info });
    d.ready(SRGB_ID);
}

impl Dispatch<WpColorManagerV1, ()> for Nan {
    fn request(
        _: &mut Nan,
        _: &Client,
        m: &WpColorManagerV1,
        req: wp_color_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        use wp_color_manager_v1::Request;
        match req {
            Request::GetOutput { id, .. } => {
                init.init(id, ());
            }
            Request::GetSurface { id, surface } => {
                let taken = with_states(&surface, |s| {
                    s.data_map.insert_if_missing_threadsafe(Managed::default);
                    s.data_map.get::<Managed>().is_some_and(|m| m.0.swap(true, Ordering::SeqCst))
                });
                if taken {
                    m.post_error(wp_color_manager_v1::Error::SurfaceExists, "the surface already has a color management object");
                    return;
                }
                init.init(id, surface.downgrade());
            }
            Request::GetSurfaceFeedback { id, surface } => {
                init.init(id, surface.downgrade());
            }
            Request::CreateParametricCreator { obj } => {
                init.init(obj, Params::default());
            }
            Request::CreateIccCreator { obj } => {
                init.init(obj, ());
                m.post_error(wp_color_manager_v1::Error::UnsupportedFeature, "ICC profiles are not supported");
            }
            Request::CreateWindowsScrgb { image_description } => {
                init.init(image_description, Desc { info: false });
                m.post_error(wp_color_manager_v1::Error::UnsupportedFeature, "scRGB is not supported");
            }
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagementOutputV1, ()> for Nan {
    fn request(
        _: &mut Nan,
        _: &Client,
        _: &WpColorManagementOutputV1,
        req: wp_color_management_output_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        if let wp_color_management_output_v1::Request::GetImageDescription { image_description } = req {
            srgb(init, image_description, true);
        }
    }
}

impl Dispatch<WpColorManagementSurfaceV1, Weak<WlSurface>> for Nan {
    fn request(
        _: &mut Nan,
        _: &Client,
        res: &WpColorManagementSurfaceV1,
        req: wp_color_management_surface_v1::Request,
        surface: &Weak<WlSurface>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Nan>,
    ) {
        use wp_color_management_surface_v1::{Error, Request};
        match req {
            Request::SetImageDescription { image_description, render_intent } => {
                if surface.upgrade().is_err() {
                    res.post_error(Error::Inert, "the surface is gone");
                    return;
                }
                if render_intent != WEnum::Value(RenderIntent::Perceptual) {
                    res.post_error(Error::RenderIntent, "only the perceptual intent is supported");
                    return;
                }
                // every description that can be made here is sRGB: drawn as it is
                if image_description.data::<Desc>().is_none() {
                    res.post_error(Error::ImageDescription, "the image description is not ready");
                }
            }
            Request::UnsetImageDescription => {}
            Request::Destroy => {
                if let Ok(s) = surface.upgrade() {
                    with_states(&s, |st| {
                        if let Some(m) = st.data_map.get::<Managed>() {
                            m.0.store(false, Ordering::SeqCst);
                        }
                    });
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagementSurfaceFeedbackV1, Weak<WlSurface>> for Nan {
    fn request(
        _: &mut Nan,
        _: &Client,
        res: &WpColorManagementSurfaceFeedbackV1,
        req: wp_color_management_surface_feedback_v1::Request,
        surface: &Weak<WlSurface>,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        use wp_color_management_surface_feedback_v1::{Error, Request};
        match req {
            Request::GetPreferred { image_description } | Request::GetPreferredParametric { image_description } => {
                if surface.upgrade().is_err() {
                    init.init(image_description, Desc { info: false });
                    res.post_error(Error::Inert, "the surface is gone");
                    return;
                }
                srgb(init, image_description, true);
            }
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionCreatorParamsV1, Params> for Nan {
    fn request(
        _: &mut Nan,
        _: &Client,
        res: &WpImageDescriptionCreatorParamsV1,
        req: wp_image_description_creator_params_v1::Request,
        params: &Params,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        use wp_image_description_creator_params_v1::{Error, Request};
        let mut p = params.0.lock().unwrap();
        match req {
            Request::SetTfNamed { tf } => {
                if p.0.is_some() {
                    res.post_error(Error::AlreadySet, "the transfer function is already set");
                    return;
                }
                match tf {
                    WEnum::Value(tf) if TFS.contains(&tf) => p.0 = Some(tf),
                    _ => res.post_error(Error::InvalidTf, "only the sRGB and gamma 2.2 transfer functions are supported"),
                }
            }
            Request::SetPrimariesNamed { primaries } => {
                if p.1.is_some() {
                    res.post_error(Error::AlreadySet, "the primaries are already set");
                    return;
                }
                match primaries {
                    WEnum::Value(Primaries::Srgb) => p.1 = Some(Primaries::Srgb),
                    _ => res.post_error(Error::InvalidPrimariesNamed, "only the sRGB primaries are supported"),
                }
            }
            Request::SetTfPower { .. }
            | Request::SetPrimaries { .. }
            | Request::SetLuminances { .. }
            | Request::SetMasteringDisplayPrimaries { .. }
            | Request::SetMasteringLuminance { .. } => {
                res.post_error(Error::UnsupportedFeature, "this display path is sRGB only");
            }
            // content light levels are hints: nothing to do with them on SDR
            Request::SetMaxCll { .. } | Request::SetMaxFall { .. } => {}
            Request::Create { image_description } => {
                if p.0.is_none() || p.1.is_none() {
                    init.init(image_description, Desc { info: false });
                    res.post_error(Error::IncompleteSet, "both the transfer function and the primaries are needed");
                    return;
                }
                // a client's own description: no get_information
                srgb(init, image_description, false);
            }
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionCreatorIccV1, ()> for Nan {
    fn request(
        _: &mut Nan,
        _: &Client,
        _: &WpImageDescriptionCreatorIccV1,
        req: wp_image_description_creator_icc_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        // never reached: making one is already a protocol error
        if let wp_image_description_creator_icc_v1::Request::Create { image_description } = req {
            init.init(image_description, Desc { info: false });
        }
    }
}

impl Dispatch<WpImageDescriptionV1, Desc> for Nan {
    fn request(
        state: &mut Nan,
        _: &Client,
        res: &WpImageDescriptionV1,
        req: wp_image_description_v1::Request,
        desc: &Desc,
        _: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        if let wp_image_description_v1::Request::GetInformation { information } = req {
            let info = init.init(information, ());
            if !desc.info {
                res.post_error(wp_image_description_v1::Error::NoInformation, "no information for this image description");
                return;
            }
            // `done` destroys the object: send it after this request is
            // through (destroying a new object inside its own request
            // corrupts libwayland's heap)
            state.loop_handle.insert_idle(move |_| describe_srgb(&info));
        }
    }
}

impl Dispatch<WpImageDescriptionInfoV1, ()> for Nan {
    fn request(
        _: &mut Nan,
        _: &Client,
        _: &WpImageDescriptionInfoV1,
        _: <WpImageDescriptionInfoV1 as Resource>::Request,
        _: &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Nan>,
    ) {
    }
}

/// sRGB (IEC 61966-2-1): BT.709 primaries, D65 white, 0.2..80 cd/m².
fn describe_srgb(info: &WpImageDescriptionInfoV1) {
    let p = SRGB_PRIMARIES;
    info.primaries_named(Primaries::Srgb);
    info.primaries(p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]);
    info.tf_named(TransferFunction::Srgb);
    info.luminances(2000, 80, 80);
    info.target_primaries(p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]);
    info.target_luminance(2000, 80);
    info.done();
}

/// x and y of red, green, blue and white, times a million.
const SRGB_PRIMARIES: [i32; 8] = [640_000, 330_000, 300_000, 600_000, 150_000, 60_000, 312_700, 329_000];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_primaries_are_bt709_d65() {
        assert_eq!(SRGB_PRIMARIES[6..], [312_700, 329_000]);
        assert!(TFS.contains(&TransferFunction::Srgb));
        assert!(!TFS.contains(&TransferFunction::St2084Pq));
    }
}
