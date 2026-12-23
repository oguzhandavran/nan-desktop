//! X11 apps via xwayland-satellite: it runs Xwayland rootless and presents
//! every X11 window to us as an ordinary xdg-toplevel. Because those are plain
//! Wayland windows, fractional and HiDPI scaling work for them like for any
//! other client: no blurry upscaled X11 buffers.
//!
//! `general.xwayland` picks the mode: "satellite" (default) or "off". NaNDE
//! has no built-in X11 window manager (smithay's `xwayland` feature is not
//! built), so "builtin" is read as "satellite" with a warning.
//!
//! Drag and drop between X11 and Wayland apps: neither xwayland-satellite
//! 0.8 nor smithay 0.7.1's X11Wm implement XDND, so it is not bridged.
//! Drag and drop inside one X11 app, and between X11 apps, works (that is
//! X server internal); the clipboard and primary selection are bridged.

use std::{
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Satellite,
    Off,
}

impl Mode {
    /// From `general.xwayland`; unset means satellite.
    pub fn parse(v: Option<&str>) -> Mode {
        match v.map(str::trim) {
            None | Some("") | Some("satellite") | Some("on") => Mode::Satellite,
            Some("off") | Some("none") => Mode::Off,
            Some("builtin") => {
                tracing::warn!("xwayland = \"builtin\": this build has no built-in X11 WM, using xwayland-satellite");
                Mode::Satellite
            }
            Some(other) => {
                tracing::warn!("xwayland = {other:?}: use satellite or off; using satellite");
                Mode::Satellite
            }
        }
    }
}

/// The running supervisor: its display and the way to stop it.
struct Supervisor {
    display: String,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

static RUNNING: Mutex<Option<Supervisor>> = Mutex::new(None);

/// The satellite binary: first on PATH, else /usr/bin.
pub fn find_binary(path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    path.into_iter()
        .flat_map(std::env::split_paths)
        .map(|d| d.join("xwayland-satellite"))
        .chain(std::iter::once(PathBuf::from("/usr/bin/xwayland-satellite")))
        .find(|p| p.is_file())
}

/// The first display number with neither a socket nor a lock file.
pub fn free_display(root: &Path) -> Option<u32> {
    (0..64).find(|n| !root.join(format!(".X11-unix/X{n}")).exists() && !root.join(format!(".X{n}-lock")).exists())
}

/// Wait before the next restart: 1 s, doubling after each quick exit, at most 30 s.
pub fn backoff(quick_exits: u32) -> Duration {
    Duration::from_secs(1u64 << quick_exits.min(5)).min(Duration::from_secs(30))
}

/// Exits within this time count as crashes.
const QUICK: Duration = Duration::from_secs(10);
/// After this many crashes in a row it is left off.
const GIVE_UP: u32 = 8;

/// Bring X11 support to `mode`. Returns the DISPLAY children should get
/// (None when off or unavailable). Starting twice keeps the running one.
pub fn set(mode: Mode) -> Option<String> {
    let mut running = RUNNING.lock().unwrap();
    if mode == Mode::Off {
        if let Some(s) = running.take() {
            shut(s);
        }
        return None;
    }
    if let Some(s) = running.as_ref() {
        return Some(s.display.clone());
    }
    let Some(bin) = find_binary(std::env::var_os("PATH").as_deref()) else {
        tracing::warn!("xwayland-satellite not found (install xwayland-satellite): X11 apps disabled");
        return None;
    };
    let Some(n) = free_display(Path::new("/tmp")) else {
        tracing::warn!("no free X11 display number: X11 apps disabled");
        return None;
    };
    let disp = format!(":{n}");
    let stop = Arc::new(AtomicBool::new(false));
    let child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    let thread = {
        let (d, stop, child) = (disp.clone(), stop.clone(), child.clone());
        std::thread::Builder::new().name("xwayland".into()).spawn(move || supervise(&bin, &d, &stop, &child)).ok()
    };
    tracing::info!("X11 via xwayland-satellite on {}", disp);
    *running = Some(Supervisor { display: disp.clone(), stop, child, thread });
    Some(disp)
}

/// Stop the satellite (at exit).
pub fn stop() {
    if let Some(s) = RUNNING.lock().unwrap().take() {
        shut(s);
    }
}

fn shut(mut s: Supervisor) {
    s.stop.store(true, Ordering::Relaxed);
    if let Some(c) = s.child.lock().unwrap().as_mut() {
        terminate(c);
    }
    if let Some(t) = s.thread.take() {
        let _ = t.join();
    }
    tracing::info!("xwayland-satellite on {} stopped", &s.display);
}

/// SIGTERM so it removes its socket and lock file; SIGKILL if it lingers.
fn terminate(c: &mut Child) {
    use smithay::reexports::rustix::process::{kill_process, Pid, Signal};
    if let Some(pid) = Pid::from_raw(c.id() as i32) {
        let _ = kill_process(pid, Signal::TERM);
    }
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        if matches!(c.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = c.kill();
    let _ = c.wait();
}

/// Sleep in small steps; false if asked to stop meanwhile.
fn nap(d: Duration, stop: &AtomicBool) -> bool {
    let until = Instant::now() + d;
    while Instant::now() < until {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    !stop.load(Ordering::Relaxed)
}

fn supervise(bin: &Path, display: &str, stop: &AtomicBool, slot: &Mutex<Option<Child>>) {
    let mut quick_exits = 0;
    while !stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        match Command::new(bin).arg(display).spawn() {
            Ok(c) => *slot.lock().unwrap() = Some(c),
            Err(e) => {
                tracing::error!("xwayland-satellite: {e}");
                return;
            }
        }
        // poll, so shut() can take the lock to signal it
        let status = loop {
            if stop.load(Ordering::Relaxed) {
                return; // shut() ends the child
            }
            let mut g = slot.lock().unwrap();
            if let Some(Ok(Some(st))) = g.as_mut().map(Child::try_wait) {
                *g = None;
                break st;
            }
            drop(g);
            std::thread::sleep(Duration::from_millis(200));
        };
        if stop.load(Ordering::Relaxed) {
            return;
        }
        tracing::warn!("xwayland-satellite exited: {status}");
        if started.elapsed() < QUICK {
            quick_exits += 1;
            if quick_exits >= GIVE_UP {
                tracing::error!("xwayland-satellite keeps crashing, giving up");
                return;
            }
        } else {
            quick_exits = 0;
        }
        if !nap(backoff(quick_exits), stop) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        assert_eq!(Mode::parse(None), Mode::Satellite);
        assert_eq!(Mode::parse(Some("satellite")), Mode::Satellite);
        assert_eq!(Mode::parse(Some("builtin")), Mode::Satellite);
        assert_eq!(Mode::parse(Some(" off ")), Mode::Off);
        assert_eq!(Mode::parse(Some("weird")), Mode::Satellite);
    }

    #[test]
    fn backoff_doubles_and_caps() {
        assert_eq!(backoff(0), Duration::from_secs(1));
        assert_eq!(backoff(1), Duration::from_secs(2));
        assert_eq!(backoff(3), Duration::from_secs(8));
        assert_eq!(backoff(5), Duration::from_secs(30));
        assert_eq!(backoff(40), Duration::from_secs(30));
    }

    #[test]
    fn free_display_skips_taken() {
        let dir = std::env::temp_dir().join(format!("nande-xw-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".X11-unix")).unwrap();
        assert_eq!(free_display(&dir), Some(0));
        std::fs::write(dir.join(".X11-unix/X0"), "").unwrap();
        std::fs::write(dir.join(".X1-lock"), "").unwrap();
        assert_eq!(free_display(&dir), Some(2));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn binary_on_path_first() {
        let dir = std::env::temp_dir().join(format!("nande-xwb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("xwayland-satellite"), "").unwrap();
        assert_eq!(find_binary(Some(dir.as_os_str())), Some(dir.join("xwayland-satellite")));
        std::fs::remove_dir_all(&dir).unwrap();
        // nothing on PATH: /usr/bin, if it is there
        let fallback = Path::new("/usr/bin/xwayland-satellite").is_file().then(|| PathBuf::from("/usr/bin/xwayland-satellite"));
        assert_eq!(find_binary(Some(std::ffi::OsStr::new("/nonexistent"))), fallback);
    }
}
