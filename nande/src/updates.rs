//! Pending system updates: `checkupdates` (pacman-contrib) for the repos and
//! `paru -Qua` / `yay -Qua` for the AUR, checked now and then in a thread.
//! The bar shows "upd N"; a click opens a terminal that upgrades.

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default, Clone)]
pub struct Updates {
    pub repo: usize,
    pub aur: usize,
    /// Set by a click: check every minute until then (the upgrade is running).
    pub recheck_until: Option<std::time::Instant>,
}

impl Updates {
    pub fn total(&self) -> usize {
        self.repo + self.aur
    }
}

fn have(bin: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

/// Lines of output, None when the tool failed (exit 2 of checkupdates is "none").
fn count(cmd: &str, args: &[&str]) -> Option<usize> {
    let out = Command::new(cmd).args(args).output().ok()?;
    match out.status.code() {
        Some(0) => Some(parse_count(&String::from_utf8_lossy(&out.stdout))),
        // checkupdates: 2 = no updates; paru/yay -Qua: 1 = none
        Some(1) | Some(2) => Some(0),
        _ => None,
    }
}

/// Package lines in checkupdates / -Qua output ("name 1.0-1 -> 1.1-1").
pub fn parse_count(text: &str) -> usize {
    text.lines().filter(|l| l.contains("->")).count()
}

/// The AUR helper, if one is installed.
pub fn aur_helper() -> Option<&'static str> {
    ["paru", "yay"].into_iter().find(|h| have(h))
}

pub fn start(shared: Arc<Mutex<Updates>>) {
    if !have("checkupdates") {
        return;
    }
    std::thread::Builder::new()
        .name("nande-updates".into())
        .spawn(move || {
            // let the session settle before the first network check
            std::thread::sleep(Duration::from_secs(90));
            loop {
                let repo = count("checkupdates", &[]);
                let aur = aur_helper().and_then(|h| count(h, &["-Qua"]));
                {
                    let mut u = shared.lock().unwrap();
                    if let Some(n) = repo {
                        u.repo = n;
                    }
                    u.aur = aur.unwrap_or(0);
                }
                // hourly; every minute for twenty minutes after an upgrade was started
                for _ in 0..60 {
                    std::thread::sleep(Duration::from_secs(60));
                    if shared.lock().unwrap().recheck_until.is_some_and(|t| t > std::time::Instant::now()) {
                        break;
                    }
                }
            }
        })
        .ok();
}

impl crate::state::Nan {
    /// A click on "upd N": a terminal that upgrades, then holds until a key.
    pub fn run_updates(&mut self) {
        let upgrade = match aur_helper() {
            Some(h) => format!("{h} -Syu"),
            None => "sudo pacman -Syu".into(),
        };
        let script = format!("{upgrade}; echo; read -n 1 -s -r -p '{}'", crate::i18n::t("done: any key closes"));
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default());
        let cmd = crate::files::terminal_command(&self.config.terminal, &home, Some(vec!["bash".into(), "-c".into(), script]));
        self.spawn(&cmd);
        self.updates.lock().unwrap().recheck_until = Some(std::time::Instant::now() + Duration::from_secs(20 * 60));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_package_lines() {
        let out = "linux 6.12.1-1 -> 6.12.2-1\nfirefox 133.0-1 -> 133.0.3-1\n\n:: warning\n";
        assert_eq!(parse_count(out), 2);
        assert_eq!(parse_count(""), 0);
    }
}
