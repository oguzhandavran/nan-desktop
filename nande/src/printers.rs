//! Printing: queued jobs from CUPS (`lpstat`), checked every few seconds on a
//! thread while the session runs. The bar shows "print N" while jobs wait, and
//! a toast says when a printer stops with an error.

use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default, Clone, PartialEq)]
pub struct Printing {
    /// Jobs waiting or printing.
    pub jobs: usize,
    /// Printers that stopped (disabled with a reason), with that reason.
    pub stopped: Vec<(String, String)>,
}

fn lpstat(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("lpstat").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// "printer X disabled since ... -\n\treason" blocks from `lpstat -p`.
fn stopped(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        let Some(rest) = l.strip_prefix("printer ") else { continue };
        let name = rest.split_whitespace().next().unwrap_or("").to_string();
        if rest.contains(" disabled") {
            let reason = lines.peek().filter(|n| n.starts_with(char::is_whitespace)).map(|n| n.trim().to_string()).unwrap_or_default();
            out.push((name, reason));
        }
    }
    out
}

impl crate::state::Nan {
    /// A toast for each printer that newly stopped.
    pub fn printers_tick(&mut self) {
        let stopped = self.printing.lock().unwrap().stopped.clone();
        for (name, reason) in &stopped {
            if !self.printers_told.contains(name) {
                self.printers_told.push(name.clone());
                let why = if reason.is_empty() { "stopped".to_string() } else { reason.clone() };
                self.toast("printer", &format!("{name}: {why}"), true);
            }
        }
        self.printers_told.retain(|n| stopped.iter().any(|(s, _)| s == n));
    }
}

pub fn start(shared: Arc<Mutex<Printing>>) {
    // no CUPS client, no thread
    if lpstat(&["-r"]).is_none() {
        return;
    }
    std::thread::spawn(move || loop {
        let jobs = lpstat(&["-o"]).map(|s| s.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(0);
        let stopped = lpstat(&["-p"]).map(|s| stopped(&s)).unwrap_or_default();
        *shared.lock().unwrap() = Printing { jobs, stopped };
        std::thread::sleep(Duration::from_secs(if jobs > 0 { 3 } else { 15 }));
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_stopped_printers() {
        let t = "printer office is idle.  enabled since Sat 19 Dec\nprinter lab disabled since Sat 19 Dec -\n\tPaper jam\n";
        assert_eq!(super::stopped(t), vec![("lab".to_string(), "Paper jam".to_string())]);
    }
}
