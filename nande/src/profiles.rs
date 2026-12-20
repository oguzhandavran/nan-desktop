//! Power profiles through power-profiles-daemon (`powerprofilesctl`):
//! performance, balanced, power-saver. Read and set on a thread so the
//! compositor never waits on D-Bus.

use std::process::Command;
use std::sync::{Arc, Mutex};

#[derive(Default, Clone)]
pub struct Profiles {
    /// The active profile, "" when unknown or no daemon.
    pub active: String,
    /// Offered profiles, in the daemon's order.
    pub all: Vec<String>,
}

pub type Slot = Arc<Mutex<Profiles>>;

fn read() -> Option<Profiles> {
    let out = Command::new("powerprofilesctl").arg("list").output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(parse(&String::from_utf8_lossy(&out.stdout)))
}

/// `powerprofilesctl list`: "* performance:" marks the active one.
pub fn parse(text: &str) -> Profiles {
    let mut p = Profiles::default();
    for line in text.lines() {
        let active = line.starts_with('*');
        let name = line.trim_start_matches('*').trim();
        if line.starts_with("    ") || !name.ends_with(':') {
            continue;
        }
        let name = name.trim_end_matches(':').to_string();
        if active {
            p.active = name.clone();
        }
        p.all.push(name);
    }
    p
}

/// Refresh in the background.
pub fn refresh(slot: Slot) {
    std::thread::spawn(move || {
        if let Some(p) = read() {
            *slot.lock().unwrap() = p;
        }
    });
}

/// Switch to the profile after the active one, then refresh.
pub fn cycle(slot: Slot) {
    std::thread::spawn(move || {
        let Some(p) = read() else { return };
        let i = p.all.iter().position(|n| *n == p.active).map(|i| (i + 1) % p.all.len().max(1)).unwrap_or(0);
        if let Some(next) = p.all.get(i) {
            let _ = Command::new("powerprofilesctl").args(["set", next]).status();
        }
        if let Some(p) = read() {
            *slot.lock().unwrap() = p;
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_list() {
        let p = super::parse("* performance:\n    CpuDriver:\tintel_pstate\n\n  balanced:\n    CpuDriver:\tx\n\n  power-saver:\n");
        assert_eq!(p.active, "performance");
        assert_eq!(p.all, ["performance", "balanced", "power-saver"]);
    }
}
