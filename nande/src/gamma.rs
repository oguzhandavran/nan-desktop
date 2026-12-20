//! Night light and wlr-gamma-control.
//!
//! The built-in night light warms the screen by a colour temperature, by
//! hand (mod+shift+n, the bar, `nande msg night_light`) or on a schedule from
//! `[night_light]`. Clients such as wlsunset or gammastep can set their own
//! ramps with wlr-gamma-control; a client ramp wins while the client keeps it.
//! The udev backend writes the result to each CRTC.

use std::collections::HashMap;
use std::io::Read;
use std::os::fd::OwnedFd;

use smithay::output::Output;
use smithay::reexports::{
    wayland_protocols_wlr::gamma_control::v1::server::{
        zwlr_gamma_control_manager_v1::{self, ZwlrGammaControlManagerV1},
        zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
    },
    wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource},
};

use crate::state::Nan;

#[derive(Default)]
pub struct Gamma {
    /// Ramp length per output name (0 or missing: no gamma, e.g. nested).
    pub sizes: HashMap<String, u32>,
    /// Client ramps: output name -> (control, r ++ g ++ b).
    clients: HashMap<String, (ZwlrGammaControlV1, Vec<u16>)>,
    /// Night light on, and its colour temperature in kelvin.
    pub night: bool,
    /// The schedule's last verdict, so a manual toggle holds until the next edge.
    scheduled: Option<bool>,
    /// The ramps changed; the backend writes them out.
    pub dirty: bool,
}

pub struct ControlData {
    output: String,
}

pub fn init(dh: &DisplayHandle) {
    dh.create_global::<Nan, ZwlrGammaControlManagerV1, _>(1, ());
}

/// Red, green, blue multipliers for a colour temperature (Tanner Helland's
/// fit of the blackbody curve, good from 1000 K to 40000 K).
pub fn whitepoint(kelvin: u32) -> (f64, f64, f64) {
    let t = kelvin.clamp(1000, 40000) as f64 / 100.0;
    let r = if t <= 66.0 { 255.0 } else { 329.698_727_446 * (t - 60.0).powf(-0.133_204_759_2) };
    let g = if t <= 66.0 {
        99.470_802_586_1 * t.ln() - 161.119_568_166_1
    } else {
        288.122_169_528_3 * (t - 60.0).powf(-0.075_514_849_2)
    };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_731_223_1 * (t - 10.0).ln() - 305.044_792_730_7
    };
    let c = |v: f64| (v / 255.0).clamp(0.0, 1.0);
    (c(r), c(g), c(b))
}

/// A ramp of `size` entries per channel, r ++ g ++ b.
pub fn ramp(size: usize, kelvin: Option<u32>) -> Vec<u16> {
    let (r, g, b) = kelvin.map(whitepoint).unwrap_or((1.0, 1.0, 1.0));
    let mut out = Vec::with_capacity(size * 3);
    for k in [r, g, b] {
        for i in 0..size {
            let v = i as f64 / (size.max(2) - 1) as f64;
            out.push((v * k * 65535.0).round() as u16);
        }
    }
    out
}

/// "20:00" -> minutes since midnight.
fn minutes(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Inside [from, to), wrapping past midnight.
pub fn in_window(now: u32, from: u32, to: u32) -> bool {
    if from <= to {
        (from..to).contains(&now)
    } else {
        now >= from || now < to
    }
}

impl Nan {
    /// The ramp an output should show now, or None for "leave it alone".
    pub fn gamma_for(&self, name: &str) -> Option<Vec<u16>> {
        let size = *self.gamma.sizes.get(name)? as usize;
        if size == 0 {
            return None;
        }
        if let Some((_, r)) = self.gamma.clients.get(name) {
            return Some(r.clone());
        }
        Some(ramp(size, self.gamma.night.then_some(self.config.night_light.temperature)))
    }

    pub fn toggle_night_light(&mut self) {
        self.gamma.night = !self.gamma.night;
        self.gamma.dirty = true;
        let msg = if self.gamma.night {
            format!("night light on   {}K", self.config.night_light.temperature)
        } else {
            "night light off".into()
        };
        self.osd_text(&msg);
    }

    /// Follow `[night_light]` from/to; a manual toggle holds until the next edge.
    pub fn night_light_tick(&mut self) {
        let nl = &self.config.night_light;
        let (Some(from), Some(to)) = (nl.from.as_deref().and_then(minutes), nl.to.as_deref().and_then(minutes)) else {
            return;
        };
        let now = chrono_minutes();
        let want = in_window(now, from, to);
        if self.gamma.scheduled != Some(want) {
            self.gamma.scheduled = Some(want);
            if self.gamma.night != want {
                self.gamma.night = want;
                self.gamma.dirty = true;
            }
        }
    }

    pub fn gamma_output_gone(&mut self, output: &Output) {
        let name = output.name();
        self.gamma.sizes.remove(&name);
        if let Some((c, _)) = self.gamma.clients.remove(&name) {
            c.failed();
        }
    }
}

/// Local time, minutes since midnight.
fn chrono_minutes() -> u32 {
    use chrono::Timelike;
    let t = chrono::Local::now();
    t.hour() * 60 + t.minute()
}

impl GlobalDispatch<ZwlrGammaControlManagerV1, ()> for Nan {
    fn bind(_: &mut Nan, _: &DisplayHandle, _: &Client, resource: New<ZwlrGammaControlManagerV1>, _: &(), init: &mut DataInit<'_, Nan>) {
        init.init(resource, ());
    }
}

impl Dispatch<ZwlrGammaControlManagerV1, ()> for Nan {
    fn request(
        state: &mut Nan,
        _: &Client,
        _: &ZwlrGammaControlManagerV1,
        request: zwlr_gamma_control_manager_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        if let zwlr_gamma_control_manager_v1::Request::GetGammaControl { id, output } = request {
            let name = Output::from_resource(&output).map(|o| o.name()).unwrap_or_default();
            let control = init.init(id, ControlData { output: name.clone() });
            let size = state.gamma.sizes.get(&name).copied().unwrap_or(0);
            // one client per output, and only where the hardware has gamma
            if size == 0 || state.gamma.clients.contains_key(&name) {
                control.failed();
                return;
            }
            control.gamma_size(size);
        }
    }
}

impl Dispatch<ZwlrGammaControlV1, ControlData> for Nan {
    fn request(
        state: &mut Nan,
        _: &Client,
        resource: &ZwlrGammaControlV1,
        request: zwlr_gamma_control_v1::Request,
        data: &ControlData,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Nan>,
    ) {
        match request {
            zwlr_gamma_control_v1::Request::SetGamma { fd } => {
                let size = state.gamma.sizes.get(&data.output).copied().unwrap_or(0) as usize;
                match read_ramp(fd, size) {
                    Some(r) => {
                        state.gamma.clients.insert(data.output.clone(), (resource.clone(), r));
                        state.gamma.dirty = true;
                    }
                    None => {
                        resource.post_error(zwlr_gamma_control_v1::Error::InvalidGamma, "gamma table has the wrong size");
                    }
                }
            }
            zwlr_gamma_control_v1::Request::Destroy => {}
            _ => {}
        }
    }

    fn destroyed(state: &mut Nan, _: smithay::reexports::wayland_server::backend::ClientId, resource: &ZwlrGammaControlV1, data: &ControlData) {
        if state.gamma.clients.get(&data.output).is_some_and(|(c, _)| c == resource) {
            state.gamma.clients.remove(&data.output);
            state.gamma.dirty = true;
        }
    }
}

fn read_ramp(fd: OwnedFd, size: usize) -> Option<Vec<u16>> {
    let mut f = std::fs::File::from(fd);
    let mut bytes = vec![0u8; size * 3 * 2];
    f.read_exact(&mut bytes).ok()?;
    Some(bytes.chunks_exact(2).map(|c| u16::from_ne_bytes([c[0], c[1]])).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_is_red() {
        let (r, g, b) = whitepoint(6500);
        assert!(r > 0.99 && g > 0.95 && b > 0.9);
        let (r, g, b) = whitepoint(3500);
        assert!(r > 0.99 && g < 0.85 && b < 0.7 && g > b);
    }

    #[test]
    fn ramps() {
        let r = ramp(256, None);
        assert_eq!(r.len(), 768);
        assert_eq!((r[0], r[255], r[767]), (0, 65535, 65535));
    }

    #[test]
    fn windows() {
        assert!(in_window(23 * 60, 20 * 60, 7 * 60));
        assert!(in_window(6 * 60, 20 * 60, 7 * 60));
        assert!(!in_window(12 * 60, 20 * 60, 7 * 60));
        assert!(in_window(12 * 60, 9 * 60, 17 * 60));
    }
}
