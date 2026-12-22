//! Failed-login escalation: count failures, lock down behind an unlock
//! pattern, time out wrong patterns. Survives greeter restarts and reboots
//! through /var/cache/nandm/guard.
//!
//! This guards the greeter only. It does not replace PAM: other ways in
//! (another TTY, ssh) still need just the password.

use std::fs;
use std::io::Write;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

const STATE: &str = "/var/cache/nandm/guard";
const INCIDENTS: &str = "/var/cache/nandm/incidents.log";
pub const PATTERN_FILE: &str = "/etc/nandm/pattern";

#[derive(Default)]
pub struct Guard {
    pub failures: u32,
    pub pattern_failures: u32,
    /// unix seconds
    pub locked_until: u64,
    /// --demo (and tests): keep it in memory only
    pub memory_only: bool,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Guard {
    pub fn load() -> Self {
        let mut g = Guard::default();
        if let Ok(t) = fs::read_to_string(STATE) {
            for l in t.lines() {
                match l.split_once('=') {
                    Some(("failures", v)) => g.failures = v.parse().unwrap_or(0),
                    Some(("pattern_failures", v)) => g.pattern_failures = v.parse().unwrap_or(0),
                    Some(("locked_until", v)) => g.locked_until = v.parse().unwrap_or(0),
                    _ => {}
                }
            }
        }
        g
    }

    pub fn save(&self) {
        if self.memory_only {
            return;
        }
        let _ = fs::write(
            STATE,
            format!(
                "failures={}\npattern_failures={}\nlocked_until={}\n",
                self.failures, self.pattern_failures, self.locked_until
            ),
        );
    }

    pub fn reset(&mut self) {
        *self = Guard { memory_only: self.memory_only, ..Guard::default() };
        self.save();
    }

    pub fn lock_remaining(&self) -> Option<Duration> {
        let n = now();
        (self.locked_until > n).then(|| Duration::from_secs(self.locked_until - n))
    }

    /// Wrong pattern: lock for base * 2^(n-1), capped.
    pub fn pattern_failed(&mut self, base: u64, max: u64) -> u64 {
        self.pattern_failures += 1;
        let secs = base.saturating_mul(1 << (self.pattern_failures - 1).min(20)).min(max);
        self.locked_until = now() + secs;
        self.save();
        secs
    }
}

pub fn log_incident(user: &str, what: &str) -> String {
    let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(INCIDENTS) {
        let _ = writeln!(f, "{stamp}  user={user}  {what}");
    }
    stamp
}

// ── pattern storage: "salt:sha256hex" ──

fn hash(salt: &str, pattern: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(salt.as_bytes());
    h.update(b":");
    h.update(encode(pattern).as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn encode(pattern: &[u8]) -> String {
    pattern.iter().map(|n| (b'1' + n) as char).collect()
}

pub fn pattern_configured() -> bool {
    fs::read_to_string(PATTERN_FILE).is_ok_and(|t| t.contains(':'))
}

pub fn check_pattern(pattern: &[u8]) -> bool {
    let Ok(t) = fs::read_to_string(PATTERN_FILE) else { return false };
    let Some((salt, want)) = t.trim().split_once(':') else { return false };
    hash(salt, pattern) == want
}

/// Write the pattern hash: root-owned, readable by the greeter group only.
pub fn store_pattern(pattern: &[u8]) -> std::io::Result<()> {
    let mut salt = [0u8; 16];
    fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut salt))?;
    let salt: String = salt.iter().map(|b| format!("{b:02x}")).collect();
    fs::create_dir_all("/etc/nandm")?;
    fs::write(PATTERN_FILE, format!("{salt}:{}\n", hash(&salt, pattern)))?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(PATTERN_FILE, fs::Permissions::from_mode(0o640))?;
    if let Some(gid) = group_id("greeter") {
        std::os::unix::fs::chown(PATTERN_FILE, Some(0), Some(gid))?;
    }
    Ok(())
}

fn group_id(name: &str) -> Option<u32> {
    fs::read_to_string("/etc/group").ok()?.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.first() == Some(&name)).then(|| f.get(2)?.parse().ok()).flatten()
    })
}
