//! Crash reports: a panic writes a local report to
//! `~/.local/state/nande/crashes/<time>.txt` with the panic, a backtrace,
//! the version, kernel, GPU and the last log lines. Nothing is sent
//! anywhere; stderr only says where the file is and how to share it.
//!
//! The log lines come from [`LogTee`]: the tracing subscriber writes through
//! it, so the last [`LOG_LINES`] lines are kept in memory whatever stderr is
//! redirected to.

use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Log lines kept for a report.
pub const LOG_LINES: usize = 200;
/// Reports kept on disk; older ones are deleted.
const KEEP: usize = 20;

static RING: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
/// A partial line (tracing writes a line in pieces).
static PARTIAL: Mutex<String> = Mutex::new(String::new());

/// A `MakeWriter` for tracing: writes to stderr and keeps the last lines.
#[derive(Clone, Copy, Default)]
pub struct LogTee;

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogTee {
    type Writer = LogTee;
    fn make_writer(&'a self) -> Self::Writer {
        LogTee
    }
}

impl Write for LogTee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = std::io::stderr().write(buf)?;
        remember(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stderr().flush()
    }
}

fn remember(bytes: &[u8]) {
    // try_lock: never block (or deadlock in a panic hook) for the ring
    let (Ok(mut partial), Ok(mut ring)) = (PARTIAL.try_lock(), RING.try_lock()) else {
        return;
    };
    partial.push_str(&String::from_utf8_lossy(bytes));
    while let Some(i) = partial.find('\n') {
        let line: String = partial.drain(..=i).collect();
        if ring.len() == LOG_LINES {
            ring.pop_front();
        }
        ring.push_back(strip_ansi(line.trim_end()));
    }
    if partial.len() > 64 * 1024 {
        partial.clear();
    }
}

/// Drop terminal colour codes (tracing colours its output on a tty).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // CSI: ESC [ ... final byte in @..~
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn last_log_lines() -> Vec<String> {
    match RING.try_lock() {
        Ok(r) => r.iter().cloned().collect(),
        Err(_) => vec!["(log buffer busy)".into()],
    }
}

fn read_trim(p: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Kernel release and build line.
fn kernel() -> String {
    let release = read_trim("/proc/sys/kernel/osrelease").unwrap_or_else(|| "unknown".into());
    let version = read_trim("/proc/sys/kernel/version").unwrap_or_default();
    format!("{release} {version}").trim().to_string()
}

/// Each DRM card: driver and PCI id, from sysfs (no GPU call in a panic).
fn gpus() -> Vec<String> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir("/sys/class/drm") else {
        return out;
    };
    let mut cards: Vec<PathBuf> = dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("card") && !n.contains('-'))
        })
        .collect();
    cards.sort();
    for card in cards {
        let uevent = read_trim(card.join("device/uevent")).unwrap_or_default();
        let field = |k: &str| {
            uevent
                .lines()
                .find_map(|l| l.strip_prefix(k))
                .unwrap_or("?")
                .to_string()
        };
        let name = card
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        out.push(format!(
            "{name}: driver {} pci {}",
            field("DRIVER="),
            field("PCI_ID=")
        ));
    }
    out
}

fn os_name() -> String {
    read_trim("/etc/os-release")
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("PRETTY_NAME=")
                    .map(|v| v.trim_matches('"').to_string())
            })
        })
        .unwrap_or_else(|| "unknown".into())
}

/// The report text. Split from the hook so tests can build one.
pub fn report(
    when: &str,
    panic: &str,
    thread: &str,
    caught: bool,
    backtrace: &str,
    log: &[String],
) -> String {
    let mut s = String::new();
    s += "NaNDE crash report\n";
    s += "==================\n";
    s += &format!("time:     {when}\n");
    s += &format!("version:  nande {}\n", env!("CARGO_PKG_VERSION"));
    s += &format!("os:       {}\n", os_name());
    s += &format!("kernel:   {}\n", kernel());
    for g in gpus() {
        s += &format!("gpu:      {g}\n");
    }
    s += &format!("thread:   {thread}\n");
    s += &format!(
        "outcome:  {}\n",
        if caught {
            "caught: the panel was closed, the session kept running"
        } else {
            "the compositor stopped"
        }
    );
    s += &format!("\npanic\n-----\n{panic}\n");
    s += &format!("\nbacktrace\n---------\n{backtrace}\n");
    s += &format!("\nlast {} log lines\n----------------\n", log.len());
    for l in log {
        s += l;
        s.push('\n');
    }
    s
}

/// Write the report under `dir` and keep only the newest [`KEEP`].
pub fn write_report(dir: &Path, stamp: &str, text: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let mut path = dir.join(format!("{stamp}.txt"));
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = dir.join(format!("{stamp}-{n}.txt"));
    }
    // the log can name files and windows: readable by us only
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    f.write_all(text.as_bytes())?;
    prune(dir);
    Ok(path)
}

fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut reports: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .collect();
    if reports.len() <= KEEP {
        return;
    }
    // names start with the time, so name order is age order
    reports.sort();
    for old in &reports[..reports.len() - KEEP] {
        let _ = std::fs::remove_file(old);
    }
}

/// Install the panic hook: crash report, crash.log line, and the "crashed
/// last time" marker unless a guarded panel caught the panic.
pub fn install() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let dir = crate::state_dir();
        let _ = std::fs::create_dir_all(&dir);
        let now = chrono::Local::now();
        let when = now.format("%F %T").to_string();
        let bt = std::backtrace::Backtrace::force_capture().to_string();
        let caught = crate::guard::catching();
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        let text = report(
            &when,
            &info.to_string(),
            &thread,
            caught,
            &bt,
            &last_log_lines(),
        );
        let saved = write_report(
            &dir.join("crashes"),
            &now.format("%Y%m%d-%H%M%S").to_string(),
            &text,
        );
        let mut line = format!("--- {when} ---\n{info}\n{bt}\n");
        if let Ok(p) = &saved {
            line += &format!("report: {}\n", p.display());
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("crash.log"))
        {
            let _ = f.write_all(line.as_bytes());
        }
        // a caught panel panic leaves the session up: no "crashed last time"
        if !caught {
            let _ = std::fs::write(dir.join("crashed"), info.to_string());
        }
        default(info);
        match saved {
            Ok(p) => eprintln!(
                "nande: crash report written to {}\n\
                 nande: nothing was sent. To help fix it, read the report (it holds recent log\n\
                 nande: lines) and attach it to an issue at https://github.com/oguzhandavran/nan-desktop/issues",
                p.display()
            ),
            Err(e) => eprintln!("nande: could not write a crash report: {e}"),
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_has_every_section() {
        let log = vec!["INFO nande: started".to_string()];
        let r = report(
            "2026-12-23 10:00:00",
            "panicked at x.rs:1:1:\nboom",
            "main",
            false,
            "0: nande::main",
            &log,
        );
        for want in [
            "version:  nande ",
            "kernel:   ",
            "thread:   main",
            "boom",
            "0: nande::main",
            "last 1 log lines",
            "INFO nande: started",
        ] {
            assert!(r.contains(want), "missing {want:?} in\n{r}");
        }
    }

    #[test]
    fn tee_keeps_the_last_lines_without_colours() {
        for i in 0..LOG_LINES + 5 {
            // in two pieces, as tracing writes (remember is LogTee's copy, minus stderr)
            remember(format!("\x1b[32mINFO\x1b[0m line {i}").as_bytes());
            remember(b"\n");
        }
        let lines = last_log_lines();
        assert_eq!(lines.len(), LOG_LINES);
        assert_eq!(
            lines.last().unwrap(),
            &format!("INFO line {}", LOG_LINES + 4)
        );
    }

    #[test]
    fn reports_are_private_and_pruned() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("nande-crash-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut last = PathBuf::new();
        for i in 0..KEEP + 3 {
            last = write_report(&dir, &format!("20261223-1000{i:02}"), "x").unwrap();
        }
        assert_eq!(
            std::fs::metadata(&last).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), KEEP);
        assert!(!dir.join("20261223-100000.txt").exists(), "oldest pruned");
        // same second twice: a second file, not an overwrite
        let again = write_report(&dir, "20261223-100099", "y").unwrap();
        let again2 = write_report(&dir, "20261223-100099", "z").unwrap();
        assert_ne!(again, again2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
