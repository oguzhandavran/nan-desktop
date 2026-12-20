//! org.freedesktop.ScreenSaver and org.freedesktop.PowerManagement.Inhibit
//! on the session bus. Browsers (Chromium, Electron apps), VLC, Steam and
//! others ask these to keep the screen on while a video plays; the Wayland
//! idle-inhibit protocol alone misses them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Default)]
pub struct Inhibits {
    /// cookie -> (sender bus name, app, reason)
    pub active: HashMap<u32, (String, String, String)>,
    next: u32,
    /// Last SimulateUserActivity call.
    pub poked: Option<Instant>,
}

impl Inhibits {
    fn add(&mut self, sender: String, app: String, reason: String) -> u32 {
        self.next = self.next.wrapping_add(1).max(1);
        let cookie = self.next;
        tracing::info!("idle inhibited by {app} ({reason})");
        self.active.insert(cookie, (sender, app, reason));
        cookie
    }

    fn remove(&mut self, cookie: u32) {
        if let Some((_, app, _)) = self.active.remove(&cookie) {
            tracing::info!("idle inhibit released by {app}");
        }
    }
}

pub type Slot = Arc<Mutex<Inhibits>>;

struct ScreenSaver {
    slot: Slot,
}

fn sender(hdr: &zbus::message::Header<'_>) -> String {
    hdr.sender().map(|s| s.to_string()).unwrap_or_default()
}

#[zbus::interface(name = "org.freedesktop.ScreenSaver")]
impl ScreenSaver {
    fn inhibit(&self, application_name: String, reason_for_inhibit: String, #[zbus(header)] hdr: zbus::message::Header<'_>) -> u32 {
        self.slot.lock().unwrap().add(sender(&hdr), application_name, reason_for_inhibit)
    }

    fn un_inhibit(&self, cookie: u32) {
        self.slot.lock().unwrap().remove(cookie);
    }

    fn simulate_user_activity(&self) {
        self.slot.lock().unwrap().poked = Some(Instant::now());
    }

    fn get_active(&self) -> bool {
        false
    }

    fn get_active_time(&self) -> u32 {
        0
    }

    fn get_session_idle_time(&self) -> u32 {
        0
    }

    fn set_active(&self, _active: bool) -> bool {
        false
    }
}

struct PowerManagement {
    slot: Slot,
}

#[zbus::interface(name = "org.freedesktop.PowerManagement.Inhibit")]
impl PowerManagement {
    fn inhibit(&self, application: String, reason: String, #[zbus(header)] hdr: zbus::message::Header<'_>) -> u32 {
        self.slot.lock().unwrap().add(sender(&hdr), application, reason)
    }

    fn un_inhibit(&self, cookie: u32) {
        self.slot.lock().unwrap().remove(cookie);
    }

    fn has_inhibit(&self) -> bool {
        !self.slot.lock().unwrap().active.is_empty()
    }
}

/// Serve both interfaces on a thread; inhibits die with their client.
pub fn start(slot: Slot) {
    std::thread::spawn(move || {
        let build = || -> zbus::Result<zbus::blocking::Connection> {
            zbus::blocking::connection::Builder::session()?
                .serve_at("/org/freedesktop/ScreenSaver", ScreenSaver { slot: slot.clone() })?
                .serve_at("/ScreenSaver", ScreenSaver { slot: slot.clone() })?
                .build()
        };
        let conn = match build() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("screensaver inhibit service disabled: {e}");
                return;
            }
        };
        crate::notify::claim(&conn, "org.freedesktop.ScreenSaver");
        // PowerManagement is a second name on the same connection
        crate::notify::claim(&conn, "org.freedesktop.PowerManagement");
        let pm_ok = conn
                .object_server()
                .at("/org/freedesktop/PowerManagement/Inhibit", PowerManagement { slot: slot.clone() })
                .is_ok();
        tracing::info!("screensaver inhibit service up (power management: {pm_ok})");
        let Ok(dbus) = zbus::blocking::fdo::DBusProxy::new(&conn) else { return };
        let Ok(changes) = dbus.receive_name_owner_changed() else { return };
        for c in changes {
            let Ok(args) = c.args() else { continue };
            if args.new_owner().is_some() {
                continue;
            }
            let name = args.name().to_string();
            let mut s = slot.lock().unwrap();
            let gone: Vec<u32> = s.active.iter().filter(|(_, v)| v.0 == name).map(|(k, _)| *k).collect();
            for k in gone {
                s.remove(k);
            }
        }
    });
}
