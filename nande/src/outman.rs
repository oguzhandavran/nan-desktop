//! wlr-output-management (v2): wlr-randr, kanshi, nwg-displays and friends
//! read the monitors and change mode, position, transform or turn them off.
//! Applied settings are runtime overrides on top of `[[output]]` in the
//! config; the backend applies both the same way.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use smithay::reexports::{
    wayland_protocols_wlr::output_management::v1::server::{
        zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
        zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
        zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
        zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
        zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
    },
    wayland_server::{
        protocol::wl_output::Transform as WlTransform, Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New,
        Resource,
    },
};
use smithay::utils::Transform;

use crate::config::OutputConf;
use crate::state::Nan;

/// A connected monitor, on or off, and what it can do.
#[derive(Clone, Debug, Default)]
pub struct OutputInfo {
    pub name: String,
    pub make: String,
    pub model: String,
    /// millimeters
    pub physical: (i32, i32),
    /// (width, height, refresh mHz, preferred)
    pub modes: Vec<(i32, i32, i32, bool)>,
}

#[derive(Default)]
pub struct OutputManagement {
    /// Every monitor plugged in, enabled or not (the backend keeps it current).
    pub known: Vec<OutputInfo>,
    /// Settings applied through the protocol, by output name.
    pub overrides: HashMap<String, OutputConf>,
    managers: Vec<ZwlrOutputManagerV1>,
    /// Live heads and their modes, to finish them on the next refresh.
    heads: Vec<(ZwlrOutputHeadV1, Vec<ZwlrOutputModeV1>)>,
    serial: u32,
    /// Something changed; send the new state at the next chance.
    pub dirty: bool,
}

pub struct HeadData {
    name: String,
}

pub struct ModeData {
    size: (i32, i32),
    refresh: i32,
}

#[derive(Default, Clone)]
struct HeadConf {
    mode: Option<(i32, i32, i32)>,
    position: Option<(i32, i32)>,
    transform: Option<Transform>,
    scale: Option<f64>,
}

#[derive(Default)]
pub struct ConfData {
    inner: Mutex<ConfInner>,
}

#[derive(Default)]
struct ConfInner {
    serial: u32,
    used: bool,
    /// name -> Some(settings) to enable, None to disable
    heads: Vec<(String, Option<Arc<Mutex<HeadConf>>>)>,
}

pub struct ConfHeadData(Arc<Mutex<HeadConf>>);

pub fn init(dh: &DisplayHandle) {
    dh.create_global::<Nan, ZwlrOutputManagerV1, _>(2, ());
}

fn wl_transform(t: Transform) -> WlTransform {
    match t {
        Transform::Normal => WlTransform::Normal,
        Transform::_90 => WlTransform::_90,
        Transform::_180 => WlTransform::_180,
        Transform::_270 => WlTransform::_270,
        Transform::Flipped => WlTransform::Flipped,
        Transform::Flipped90 => WlTransform::Flipped90,
        Transform::Flipped180 => WlTransform::Flipped180,
        Transform::Flipped270 => WlTransform::Flipped270,
    }
}

fn from_wl(t: WlTransform) -> Transform {
    match t {
        WlTransform::_90 => Transform::_90,
        WlTransform::_180 => Transform::_180,
        WlTransform::_270 => Transform::_270,
        WlTransform::Flipped => Transform::Flipped,
        WlTransform::Flipped90 => Transform::Flipped90,
        WlTransform::Flipped180 => Transform::Flipped180,
        WlTransform::Flipped270 => Transform::Flipped270,
        _ => Transform::Normal,
    }
}

fn transform_name(t: Transform) -> &'static str {
    match t {
        Transform::Normal => "normal",
        Transform::_90 => "90",
        Transform::_180 => "180",
        Transform::_270 => "270",
        Transform::Flipped => "flipped",
        Transform::Flipped90 => "flipped-90",
        Transform::Flipped180 => "flipped-180",
        Transform::Flipped270 => "flipped-270",
    }
}

impl Nan {
    /// Settings for an output: a protocol override wins over the config.
    pub fn output_conf(&self, name: &str) -> Option<OutputConf> {
        self.outman.overrides.get(name).cloned().or_else(|| self.config.output(name).cloned())
    }

    /// Send every manager the current heads (old ones are finished).
    pub fn outman_refresh(&mut self) {
        self.outman.dirty = false;
        self.outman.managers.retain(|m| m.is_alive());
        for (head, modes) in self.outman.heads.drain(..) {
            for m in modes {
                if m.is_alive() {
                    m.finished();
                }
            }
            if head.is_alive() {
                head.finished();
            }
        }
        self.outman.serial = self.outman.serial.wrapping_add(1);
        let managers = self.outman.managers.clone();
        for m in managers {
            self.send_heads(&m);
        }
    }

    fn send_heads(&mut self, manager: &ZwlrOutputManagerV1) {
        let Some(client) = manager.client() else { return };
        let dh = self.display_handle.clone();
        let known = self.outman.known.clone();
        for info in known {
            let Ok(head) = client.create_resource::<ZwlrOutputHeadV1, _, Nan>(&dh, manager.version(), HeadData { name: info.name.clone() }) else {
                continue;
            };
            manager.head(&head);
            head.name(info.name.clone());
            head.description(format!("{} {} ({})", info.make, info.model, info.name));
            if info.physical.0 > 0 {
                head.physical_size(info.physical.0, info.physical.1);
            }
            let screen = self.screens.iter().find(|s| s.output.name() == info.name);
            let current = screen.and_then(|s| s.output.current_mode());
            let mut modes = Vec::new();
            for &(w, h, r, preferred) in &info.modes {
                let Ok(mode) = client.create_resource::<ZwlrOutputModeV1, _, Nan>(&dh, manager.version(), ModeData { size: (w, h), refresh: r }) else {
                    continue;
                };
                head.mode(&mode);
                mode.size(w, h);
                mode.refresh(r);
                if preferred {
                    mode.preferred();
                }
                if current.is_some_and(|c| c.size.w == w && c.size.h == h && (c.refresh - r).abs() < 500) {
                    head.current_mode(&mode);
                }
                modes.push(mode);
            }
            head.enabled(screen.is_some() as i32);
            if let Some(s) = screen {
                head.position(s.origin.x, s.origin.y);
                head.transform(wl_transform(s.output.current_transform()));
                head.scale(s.scale);
            }
            if head.version() >= 2 {
                head.make(info.make.clone());
                head.model(info.model.clone());
            }
            self.outman.heads.push((head, modes));
        }
        manager.done(self.outman.serial);
    }

    /// Turn a configuration's requests into overrides and apply them.
    fn outman_apply(&mut self, conf: &ZwlrOutputConfigurationV1, data: &ConfData, test_only: bool) {
        let inner = std::mem::take(&mut *data.inner.lock().unwrap());
        if inner.serial != self.outman.serial {
            conf.cancelled();
            return;
        }
        let mut changes = Vec::new();
        for (name, settings) in inner.heads {
            let Some(info) = self.outman.known.iter().find(|i| i.name == name) else {
                conf.failed();
                return;
            };
            let mut o = self.output_conf(&name).unwrap_or_default();
            o.name = name.clone();
            match settings {
                None => o.enabled = Some(false),
                Some(s) => {
                    let s = s.lock().unwrap().clone();
                    o.enabled = Some(true);
                    if let Some((w, h, r)) = s.mode {
                        let offered = info.modes.iter().any(|m| m.0 == w && m.1 == h && (r == 0 || (m.2 - r).abs() < 1000));
                        if !offered {
                            conf.failed();
                            return;
                        }
                        o.mode = Some(if r > 0 { format!("{w}x{h}@{:.3}", r as f32 / 1000.0) } else { format!("{w}x{h}") });
                    }
                    if let Some((x, y)) = s.position {
                        o.position = Some([x, y]);
                    }
                    if let Some(t) = s.transform {
                        o.transform = Some(transform_name(t).to_string());
                    }
                    if let Some(sc) = s.scale {
                        if !(0.5..=4.0).contains(&sc) {
                            conf.failed();
                            return;
                        }
                        o.scale = Some(sc);
                    }
                }
            }
            changes.push((name, o));
        }
        if test_only {
            conf.succeeded();
            return;
        }
        for (name, o) in changes {
            tracing::info!("output {name}: set by a client: {o:?}");
            self.outman.overrides.insert(name, o);
        }
        self.outputs_changed = true;
        self.outman.dirty = true;
        conf.succeeded();
    }
}

impl GlobalDispatch<ZwlrOutputManagerV1, ()> for Nan {
    fn bind(state: &mut Nan, _dh: &DisplayHandle, _client: &Client, resource: New<ZwlrOutputManagerV1>, _data: &(), init: &mut DataInit<'_, Nan>) {
        let m = init.init(resource, ());
        state.send_heads(&m);
        state.outman.managers.push(m);
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        resource: &ZwlrOutputManagerV1,
        request: zwlr_output_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        match request {
            zwlr_output_manager_v1::Request::CreateConfiguration { id, serial } => {
                let data = ConfData::default();
                data.inner.lock().unwrap().serial = serial;
                init.init(id, data);
            }
            zwlr_output_manager_v1::Request::Stop => {
                state.outman.managers.retain(|m| m != resource);
                resource.finished();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputHeadV1, HeadData> for Nan {
    fn request(_: &mut Nan, _: &Client, _: &ZwlrOutputHeadV1, _: zwlr_output_head_v1::Request, _: &HeadData, _: &DisplayHandle, _: &mut DataInit<'_, Nan>) {}
}

impl Dispatch<ZwlrOutputModeV1, ModeData> for Nan {
    fn request(_: &mut Nan, _: &Client, _: &ZwlrOutputModeV1, _: zwlr_output_mode_v1::Request, _: &ModeData, _: &DisplayHandle, _: &mut DataInit<'_, Nan>) {}
}

impl Dispatch<ZwlrOutputConfigurationV1, ConfData> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        resource: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        data: &ConfData,
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        use zwlr_output_configuration_v1::Request as R;
        match request {
            R::EnableHead { id, head } => {
                let settings = Arc::new(Mutex::new(HeadConf::default()));
                init.init(id, ConfHeadData(settings.clone()));
                if let Some(h) = head.data::<HeadData>() {
                    data.inner.lock().unwrap().heads.push((h.name.clone(), Some(settings)));
                }
            }
            R::DisableHead { head } => {
                if let Some(h) = head.data::<HeadData>() {
                    data.inner.lock().unwrap().heads.push((h.name.clone(), None));
                }
            }
            R::Apply | R::Test => {
                let test = matches!(request, R::Test);
                if std::mem::replace(&mut data.inner.lock().unwrap().used, true) {
                    resource.post_error(zwlr_output_configuration_v1::Error::AlreadyUsed, "configuration already used");
                    return;
                }
                state.outman_apply(resource, data, test);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationHeadV1, ConfHeadData> for Nan {
    fn request(
        _state: &mut Nan,
        _client: &Client,
        _resource: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        data: &ConfHeadData,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Nan>,
    ) {
        use zwlr_output_configuration_head_v1::Request as R;
        let mut s = data.0.lock().unwrap();
        match request {
            R::SetMode { mode } => {
                if let Some(m) = mode.data::<ModeData>() {
                    s.mode = Some((m.size.0, m.size.1, m.refresh));
                }
            }
            R::SetCustomMode { width, height, refresh } => s.mode = Some((width, height, refresh)),
            R::SetPosition { x, y } => s.position = Some((x, y)),
            R::SetTransform { transform } => {
                if let Ok(t) = transform.into_result() {
                    s.transform = Some(from_wl(t));
                }
            }
            R::SetScale { scale } => s.scale = Some(scale),
            _ => {}
        }
    }
}
