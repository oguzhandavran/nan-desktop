//! Applying the configuration: live reload, input devices, keyboard layouts,
//! window rules.

use smithay::{
    desktop::Window,
    input::keyboard::XkbConfig,
    reexports::input::{AccelProfile, Device as InputDevice, DeviceCapability},
    wayland::{compositor::with_states, shell::xdg::XdgToplevelSurfaceData},
};

use crate::config::{self, Config};
use crate::notify;
use crate::state::Nan;

impl Nan {
    /// Re-read config.toml if it changed. Called once a second.
    pub fn check_config(&mut self) {
        let now = config::mtime();
        if now == self.config_mtime {
            return;
        }
        self.config_mtime = now;
        let nested = self.session.is_none();
        let result = config::read_file().and_then(|f| {
            // the background comes through NANDE_BG, set once at start: follow the file
            if f.general.background != self.config.general.background {
                match &f.general.background {
                    Some(b) => std::env::set_var("NANDE_BG", config::expand(b)),
                    None => std::env::remove_var("NANDE_BG"),
                }
            }
            Config::build(&f, nested)
        });
        match result {
            Ok(new) => {
                let needs_restart = new.general.font != self.config.general.font || new.general.font_size != self.config.general.font_size;
                let new_background = new.general.background != self.config.general.background;
                let old = std::mem::replace(&mut self.config, new);
                self.apply_config(Some(&old));
                if new_background {
                    self.reload_background();
                }
                let body = if needs_restart {
                    format!("font change: {}+shift+r to apply", self.config.modkey.label())
                } else {
                    "settings applied".to_string()
                };
                self.toast("config reloaded", &body, false);
                self.announce_migration();
            }
            Err(e) => {
                tracing::warn!("config: {e}");
                self.toast("config error", &format!("{e}\nprevious settings kept"), true);
            }
        }
    }

    /// Old setting names found in config.toml: say what they are called now.
    pub fn announce_migration(&mut self) {
        let notes = config::take_migration_notes();
        if !notes.is_empty() {
            self.toast("old setting names in config.toml", &notes.join("\n"), false);
        }
    }

    /// Push settings into the seat and devices. `old` = previous config (None at start).
    pub fn apply_config(&mut self, old: Option<&Config>) {
        crate::i18n::set(&crate::i18n::detect(self.config.general.language.as_deref()));
        self.apply_access(old);
        let theme_changed = old.is_some_and(|o| o.general.theme != self.config.general.theme);
        if theme_changed {
            if let Err(e) = crate::theme::set(self.config.general.theme.as_deref()) {
                self.toast("theme", &e, true);
            }
        }
        let font_changed = old.is_some_and(|o| o.general.font != self.config.general.font || o.general.font_size != self.config.general.font_size);
        if old.is_some_and(|o| o.general.theme_apps != self.config.general.theme_apps) || ((theme_changed || font_changed) && self.config.general.theme_apps) {
            let px = self.config.font_px();
            crate::apptheme::apply(self.config.general.theme_apps, self.config.general.font.as_deref().map(|f| (f, px * 0.75)));
        }
        if old.is_some_and(|o| o.general.xwayland != self.config.general.xwayland) {
            // X11 on or off while running: new children see the new DISPLAY
            match crate::xwayland::set(crate::xwayland::Mode::parse(self.config.general.xwayland.as_deref())) {
                Some(d) => std::env::set_var("DISPLAY", d),
                None => std::env::remove_var("DISPLAY"),
            }
            if !crate::NESTED.load(std::sync::atomic::Ordering::Relaxed) {
                self.spawn(&["sh".into(), "-c".into(), "dbus-update-activation-environment --systemd DISPLAY".into()]);
            }
        }
        if old.is_some_and(|o| o.outputs != self.config.outputs) {
            self.outputs_changed = true;
        }
        // workspace defaults: at start, and on every workspace when they change
        let g = &self.config.general;
        let ws_changed = old.is_none_or(|o| o.general.layout != g.layout || o.general.master != g.master || o.general.ratio != g.ratio);
        if ws_changed {
            let (layout, master, ratio) = (self.config.layout(), g.master.unwrap_or(1).max(1), g.ratio.map(|r| r.clamp(0.2, 0.8)));
            for ws in &mut self.workspaces {
                ws.layout = layout;
                ws.nmaster = master;
                if let Some(r) = ratio {
                    ws.ratio = r;
                }
            }
            self.relayout();
        }
        let keyboard = self.seat.get_keyboard().unwrap();
        let c = &self.config;
        let xkb_changed = old.is_none_or(|o| {
            o.xkb_layout != c.xkb_layout || o.xkb_variant != c.xkb_variant || o.xkb_options != c.xkb_options
        });
        if xkb_changed && old.is_some() {
            let (layout, variant, options) = (c.xkb_layout.clone(), c.xkb_variant.clone(), c.xkb_options.clone());
            let xkb = XkbConfig { layout: &layout, variant: &variant, options, ..Default::default() };
            if let Err(e) = keyboard.set_xkb_config(self, xkb) {
                self.toast("keyboard", &format!("layout {layout:?} failed: {e:?}"), true);
            }
        }
        let c = &self.config;
        keyboard.change_repeat_info(c.keyboard.repeat_rate.max(1), c.keyboard.repeat_delay.max(100));
        let mut devices = std::mem::take(&mut self.input_devices);
        for d in &mut devices {
            self.configure_input_device(d);
        }
        self.input_devices = devices;
        self.access_config_changed();
    }

    /// libinput settings for a touchpad or mouse, from [touchpad].
    pub fn configure_input_device(&self, device: &mut InputDevice) {
        let t = &self.config.touchpad;
        if !device.has_capability(DeviceCapability::Pointer) {
            return;
        }
        let touchpad = device.config_tap_finger_count() > 0;
        if touchpad {
            let _ = device.config_tap_set_enabled(t.tap);
            let _ = device.config_tap_set_drag_enabled(t.tap);
            let _ = device.config_dwt_set_enabled(t.disable_while_typing);
            if device.config_scroll_has_natural_scroll() {
                let _ = device.config_scroll_set_natural_scroll_enabled(t.natural_scroll);
            }
        }
        if device.config_accel_is_available() {
            let speed = if touchpad { t.speed } else { t.mouse_speed };
            let _ = device.config_accel_set_speed(speed.clamp(-1.0, 1.0));
            if !touchpad {
                let _ = device.config_accel_set_profile(AccelProfile::Adaptive);
            }
        }
    }

    /// A device appeared: configure it and remember it for later reloads.
    pub fn add_input_device(&mut self, device: &mut InputDevice) {
        self.configure_input_device(device);
        if device.has_capability(DeviceCapability::Pointer) {
            tracing::info!("pointer device {}", device.name());
            self.input_devices.push(device.clone());
        }
    }

    pub fn remove_input_device(&mut self, device: &InputDevice) {
        self.input_devices.retain(|d| d != device);
    }

    // ── keyboard layouts ──

    /// Short name of the active layout, when there is more than one ("tr", "us").
    pub fn layout_label(&self) -> Option<String> {
        let layouts: Vec<&str> = self.config.xkb_layout.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
        if layouts.len() < 2 {
            return None;
        }
        layouts.get(self.layout_idx).map(|s| s.to_string())
    }

    /// Read the active layout back from xkb (after keys, which may switch it via grp: options).
    pub fn sync_layout(&mut self) {
        let keyboard = self.seat.get_keyboard().unwrap();
        self.layout_idx = keyboard.with_xkb_state(self, |ctx| ctx.xkb().lock().unwrap().active_layout().0 as usize);
        self.osk_names();
    }

    pub fn next_layout(&mut self) {
        let keyboard = self.seat.get_keyboard().unwrap();
        keyboard.with_xkb_state(self, |mut ctx| ctx.cycle_next_layout());
        self.sync_layout();
    }

    // ── window rules ──

    /// First commit of a new toplevel: app_id and title are known now.
    pub fn apply_rules(&mut self, w: &Window) {
        let Some(tl) = w.toplevel() else { return };
        let (app_id, title) = with_states(tl.wl_surface(), |s| {
            s.data_map
                .get::<XdgToplevelSurfaceData>()
                .map(|d| {
                    let d = d.lock().unwrap();
                    (d.app_id.clone().unwrap_or_default(), d.title.clone().unwrap_or_default())
                })
                .unwrap_or_default()
        });
        tracing::debug!("new window {app_id:?} / {title:?}");
        if app_id == crate::windows::SCRATCH_ID {
            for ws in &mut self.workspaces {
                ws.remove(w);
            }
            self.scratch = Some(w.clone());
            self.place_scratch(w);
            return;
        }
        let rules: Vec<config::Rule> =
            self.config.rules.iter().filter(|r| r.matches(&app_id, &title)).cloned().collect();
        if rules.is_empty() {
            return;
        }
        tracing::info!("rules for {app_id:?} / {title:?}: {}", rules.len());
        for r in rules {
            if let Some(ws) = r.workspace.map(|n| n - 1) {
                let from = self.workspaces.iter().position(|x| x.windows.contains(w));
                if let Some(from) = from.filter(|f| *f != ws) {
                    self.workspaces[from].remove(w);
                    let target = &mut self.workspaces[ws];
                    target.windows.push(w.clone());
                    target.focus = target.windows.len() - 1;
                }
            }
            let Some(wsi) = self.workspaces.iter().position(|x| x.windows.contains(w)) else { continue };
            let size = r.size.as_deref().and_then(config::parse_size);
            let float = if r.sticky == Some(true) || size.is_some() { Some(true) } else { r.float };
            match float {
                Some(true) => {
                    let area = self.screens.get(self.active).map(|s| s.work_area());
                    if let Some(area) = area {
                        self.float_new(wsi, w, area);
                        // the rule's size, in the middle, instead of the window's own
                        if let Some((cols, rows)) = size {
                            let (cols, rows) = (cols.min(area.w), rows.min(area.h));
                            let r = crate::grid::CellRect::new(area.x + (area.w - cols) / 2, area.y + (area.h - rows) / 2, cols, rows);
                            self.workspaces[wsi].set_float(w, r);
                            self.fit_pending.retain(|x| x != w);
                        }
                    }
                }
                Some(false) => self.workspaces[wsi].unfloat(w),
                None => {}
            }
            if r.fullscreen == Some(true) {
                self.workspaces[wsi].fullscreen = Some(w.clone());
            }
            if r.sticky == Some(true) && !self.sticky.contains(w) {
                self.sticky.push(w.clone());
            }
        }
        self.relayout();
    }

    // ── small helpers ──

    /// A notification from NaNDE itself.
    pub fn toast(&mut self, summary: &str, body: &str, critical: bool) {
        self.toast_with(summary, body, critical, Vec::new());
    }

    /// A toast with buttons. Keys are NaNDE's own: "open:PATH" opens the
    /// file, "files:PATH" shows it in the file manager,
    /// "edit:PATH" opens it in the built-in editor.
    pub fn toast_with(&mut self, summary: &str, body: &str, critical: bool, actions: Vec<(String, String)>) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX - 100);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.notification(notify::Msg::Show(notify::Notification {
            id,
            app: "nande".into(),
            summary: crate::i18n::t(summary).into(),
            body: crate::i18n::t(body).into(),
            critical,
            created: std::time::Instant::now(),
            expires: Some(std::time::Instant::now() + std::time::Duration::from_secs(if critical || !actions.is_empty() { 12 } else { 5 })),
            actions,
            desktop_entry: None,
            value: None,
        }));
    }
}
