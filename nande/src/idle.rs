//! Idle: screen off, lock, suspend; low battery; lock before sleep.
//!
//! Screen off dims the backlight to 0 with `brightnessctl -s` and restores it
//! on the next input. logind's PrepareForSleep locks the session before any
//! suspend (lid, power menu, idle), and its Lock signal (`loginctl lock-session`)
//! locks too.

use std::time::{Duration, Instant};

use smithay::reexports::calloop::channel::Sender;

use crate::state::Nan;

#[derive(Default)]
pub struct Idle {
    pub last_input: Option<Instant>,
    pub screen_off: bool,
    pub locked_by_idle: bool,
    pub suspended: bool,
    pub battery_warned: bool,
    pub battery_critical: bool,
}

pub enum Logind {
    /// About to sleep (true) / woke up (false).
    Sleep(bool),
    Lock,
}

impl Nan {
    /// Any key, click, motion or touch.
    pub fn activity(&mut self) {
        self.idle.last_input = Some(Instant::now());
        self.idle.suspended = false;
        if self.idle.screen_off {
            self.idle.screen_off = false;
            self.spawn(&["brightnessctl".into(), "-q".into(), "-r".into()]);
        }
        let seat = self.seat.clone();
        self.protocols.idle_notifier.notify_activity(&seat);
    }

    /// Once a second.
    pub fn idle_tick(&mut self) {
        // nested sessions leave idle to the host
        if self.session.is_none() {
            return;
        }
        self.update_inhibit();
        let now = Instant::now();
        let last = *self.idle.last_input.get_or_insert(now);
        if !self.inhibitors.is_empty() {
            self.idle.last_input = Some(now);
            return;
        }
        let idle = now.duration_since(last);
        let cfg = self.config.idle.clone();
        let step = |secs: u64| secs > 0 && idle >= Duration::from_secs(secs);

        if step(cfg.screen_off) && !self.idle.screen_off {
            self.idle.screen_off = true;
            self.spawn(&["brightnessctl".into(), "-q".into(), "-s".into(), "set".into(), "0".into()]);
        }
        if step(cfg.lock) && self.lock.is_none() {
            self.idle.locked_by_idle = true;
            self.run(crate::input::Action::Lock);
        }
        let on_battery = self.stats.battery.as_ref().is_some_and(|(_, s)| s == "discharging");
        if step(cfg.suspend) && !self.idle.suspended && (on_battery || cfg.suspend_on_ac) {
            self.idle.suspended = true;
            self.spawn(&["systemctl".into(), "suspend".into()]);
        }
    }

    /// Once a second: warn at battery.warn, suspend at battery.critical.
    pub fn battery_tick(&mut self) {
        let Some((cap, status)) = self.stats.battery.clone() else { return };
        if status != "discharging" {
            self.idle.battery_warned = false;
            self.idle.battery_critical = false;
            return;
        }
        let b = self.config.battery.clone();
        if b.warn > 0 && cap <= b.warn && !self.idle.battery_warned {
            self.idle.battery_warned = true;
            self.toast("battery low", &format!("{cap}% left, plug in the charger"), true);
        }
        if b.critical > 0 && cap <= b.critical && !self.idle.battery_critical && self.session.is_some() {
            self.idle.battery_critical = true;
            self.toast("battery critical", &format!("{cap}%: suspending"), true);
            self.spawn(&["systemctl".into(), "suspend".into()]);
        }
    }

    pub fn logind_event(&mut self, e: Logind) {
        match e {
            Logind::Sleep(true) | Logind::Lock => {
                if self.lock.is_none() {
                    self.run(crate::input::Action::Lock);
                }
            }
            Logind::Sleep(false) => {
                // waking up counts as activity: screen back on, idle timers restart
                self.activity();
            }
        }
    }
}

/// Listen to logind on the system bus (a thread; events come back on `tx`).
pub fn watch_logind(tx: Sender<Logind>) {
    std::thread::spawn(move || {
        let run = || -> zbus::Result<()> {
            let conn = zbus::blocking::Connection::system()?;
            let manager = zbus::blocking::Proxy::new(
                &conn,
                "org.freedesktop.login1",
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
            )?;
            // our session object, for its Lock signal
            let session_path: zbus::zvariant::OwnedObjectPath = match std::env::var("XDG_SESSION_ID") {
                Ok(id) => manager.call("GetSession", &(id,))?,
                Err(_) => manager.call("GetSessionByPID", &(std::process::id(),))?,
            };
            let session = zbus::blocking::Proxy::new(
                &conn,
                "org.freedesktop.login1",
                session_path,
                "org.freedesktop.login1.Session",
            )?;
            let tx2 = tx.clone();
            let locks = session.receive_signal("Lock")?;
            std::thread::spawn(move || {
                for _ in locks {
                    let _ = tx2.send(Logind::Lock);
                }
            });
            // a delay lock gives us time to draw the lock screen before the machine sleeps
            let inhibit = || -> Option<zbus::zvariant::OwnedFd> {
                manager
                    .call("Inhibit", &("sleep", "NaNDE", "lock the screen before sleeping", "delay"))
                    .map_err(|e| tracing::warn!("logind inhibit: {e}"))
                    .ok()
            };
            let mut delay = inhibit();
            for msg in manager.receive_signal("PrepareForSleep")? {
                let Ok(start) = msg.body().deserialize::<bool>() else { continue };
                if tx.send(Logind::Sleep(start)).is_err() {
                    break;
                }
                if start {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    delay = None; // closing the fd lets the suspend go on
                } else if delay.is_none() {
                    delay = inhibit();
                }
            }
            drop(delay);
            Ok(())
        };
        if let Err(e) = run() {
            tracing::warn!("logind: {e}");
        }
    });
}
