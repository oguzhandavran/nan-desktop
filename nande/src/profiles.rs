//! Power profiles through power-profiles-daemon over D-Bus: performance,
//! balanced, power-saver. Read and set on a thread so the compositor never
//! waits on D-Bus.

use std::sync::{Arc, Mutex};

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Profiles {
    /// The active profile, "" when unknown or no daemon.
    pub active: String,
    /// Offered profiles, in the daemon's order.
    pub all: Vec<String>,
    /// Why performance is held back ("lap-detected", "high-operating-temperature"), "" when it is not.
    pub degraded: String,
}

pub type Slot = Arc<Mutex<Profiles>>;

/// The daemon's object: the current name first, then the old one (before 0.20).
fn proxy(conn: &zbus::blocking::Connection) -> Option<zbus::blocking::Proxy<'static>> {
    [
        ("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles"),
        ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles"),
    ]
    .into_iter()
    .find_map(|(name, path)| {
        let p = zbus::blocking::Proxy::new(conn, name, path, name).ok()?;
        p.get_property::<String>("ActiveProfile").ok().map(|_| p)
    })
}

pub fn read() -> Option<Profiles> {
    let conn = zbus::blocking::Connection::system().ok()?;
    let p = proxy(&conn)?;
    let list: Vec<std::collections::HashMap<String, zbus::zvariant::OwnedValue>> = p.get_property("Profiles").ok()?;
    let all = list.iter().filter_map(|m| String::try_from(m.get("Profile")?.try_clone().ok()?).ok()).collect();
    Some(Profiles {
        active: p.get_property("ActiveProfile").ok()?,
        all,
        degraded: p.get_property("PerformanceDegraded").unwrap_or_default(),
    })
}

pub fn set(name: &str) -> Result<(), String> {
    let conn = zbus::blocking::Connection::system().map_err(|e| e.to_string())?;
    let p = proxy(&conn).ok_or_else(|| crate::i18n::t("needs power-profiles-daemon").to_string())?;
    p.set_property("ActiveProfile", name).map_err(|e| e.to_string())
}

/// The profile `dir` steps away from the active one, wrapping around.
pub fn next(p: &Profiles, dir: i64) -> Option<&String> {
    let n = p.all.len().max(1) as i64;
    let at = p.all.iter().position(|x| *x == p.active).unwrap_or(0) as i64;
    p.all.get((at + dir).rem_euclid(n) as usize)
}

/// Refresh in the background.
pub fn refresh(slot: Slot) {
    std::thread::spawn(move || {
        if let Some(p) = read() {
            *slot.lock().unwrap() = p;
        }
    });
}

/// Switch to the profile after (dir 1) or before (-1) the active one.
pub fn step(slot: Slot, dir: i64) {
    std::thread::spawn(move || {
        let Some(p) = read() else { return };
        if let Some(Err(e)) = next(&p, dir).map(|n| set(n)) {
            tracing::warn!("power profile: {e}");
        }
        if let Some(p) = read() {
            *slot.lock().unwrap() = p;
        }
    });
}

/// Switch to the profile after the active one, then refresh.
pub fn cycle(slot: Slot) {
    step(slot, 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_wrap() {
        let p = Profiles { active: "performance".into(), all: vec!["power-saver".into(), "balanced".into(), "performance".into()], degraded: String::new() };
        assert_eq!(next(&p, 1).unwrap(), "power-saver");
        assert_eq!(next(&p, -1).unwrap(), "balanced");
    }

    #[test]
    fn reads_the_daemon_when_there_is_one() {
        // read only; on a machine without the daemon this is None
        if let Some(p) = read() {
            assert!(p.all.contains(&p.active), "{p:?}");
        }
    }
}
