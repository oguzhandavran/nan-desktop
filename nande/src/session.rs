//! Session restore across a NaNDE restart (mod+shift+r, an update): which
//! programs were open, on which workspace, floating where. Saved just before
//! the restart, read once at the next start: the programs are started again
//! and each new window goes back to its place, matched by app id.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use smithay::desktop::Window;

use crate::grid::CellRect;
use crate::layout::Layout;
use crate::state::{window_app_id, Nan};

/// A saved session older than this is stale (a crash long ago, not a restart).
const MAX_AGE: Duration = Duration::from_secs(10 * 60);
/// Restored windows that have not appeared by then are forgotten.
const WAIT: Duration = Duration::from_secs(90);

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct Saved {
    /// Unix seconds when it was written.
    pub at: u64,
    pub workspaces: Vec<SavedWorkspace>,
    pub windows: Vec<SavedWindow>,
    /// The workspace shown on the first screen.
    pub active: usize,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
pub struct SavedWorkspace {
    pub layout: String,
    pub ratio: f32,
    pub nmaster: usize,
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq, Clone)]
pub struct SavedWindow {
    pub app_id: String,
    /// The program's command line; empty for a second window of the same process.
    pub cmd: Vec<String>,
    pub cwd: Option<String>,
    pub workspace: usize,
    /// Floating frame (x, y, w, h) in cells.
    pub float: Option<(i32, i32, i32, i32)>,
    #[serde(default)]
    pub minimized: bool,
}

/// A window still to come back, waiting for its app id to appear.
pub struct Pending {
    pub place: SavedWindow,
    pub since: Instant,
}

fn path() -> std::path::PathBuf {
    crate::state_dir().join("session.json")
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Programs that must not be started again from a session: they are part
/// of the session itself, or not a program the user opened.
fn skip(cmd: &[String]) -> bool {
    let Some(bin) = cmd.first().map(|b| b.rsplit('/').next().unwrap_or(b)) else { return true };
    matches!(bin, "xwayland-satellite" | "nande" | "Xwayland")
}

/// The command line and folder of process `pid`.
fn process(pid: u32) -> Option<(Vec<String>, Option<String>)> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let cmd: Vec<String> =
        raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    if cmd.is_empty() {
        return None;
    }
    let cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).ok().map(|p| p.to_string_lossy().into_owned());
    Some((cmd, cwd))
}

/// Read and remove the saved session, if it is fresh.
pub fn take() -> Option<Saved> {
    let p = path();
    let text = std::fs::read_to_string(&p).ok()?;
    let _ = std::fs::remove_file(&p);
    let saved: Saved = serde_json::from_str(&text).ok()?;
    (now_secs().saturating_sub(saved.at) <= MAX_AGE.as_secs()).then_some(saved)
}

/// Hand our environment to D-Bus-activated and systemd user services, then
/// start the session target (graphical-session.target follows it).
pub const SESSION_START: &str = "dbus-update-activation-environment --systemd WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE XDG_SESSION_DESKTOP; \
     command -v systemctl >/dev/null && systemctl --user start nande-session.target 2>/dev/null; true";

/// Tell systemd how we are (sd_notify: "READY=1", "STOPPING=1"), when it
/// started us as a Type=notify service.
pub fn notify(msg: &str) {
    let Some(path) = std::env::var_os("NOTIFY_SOCKET") else { return };
    let path = path.to_string_lossy().into_owned();
    let sock = match std::os::unix::net::UnixDatagram::unbound() {
        Ok(s) => s,
        Err(_) => return,
    };
    // "@name" is an abstract socket
    let res = if let Some(name) = path.strip_prefix('@') {
        use std::os::linux::net::SocketAddrExt;
        std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes()).and_then(|a| sock.send_to_addr(msg.as_bytes(), &a))
    } else {
        sock.send_to(msg.as_bytes(), &path)
    };
    if let Err(e) = res {
        tracing::warn!("sd_notify {msg}: {e}");
    }
}

impl Nan {
    /// Quit cleanly: ask every app to close (they may save or ask), and
    /// stop once they have gone or after 5 s. Asked again: stop now.
    pub fn begin_quit(&mut self) {
        if self.quitting.is_some() {
            self.loop_signal.stop();
            return;
        }
        notify("STOPPING=1");
        let windows = self.all_windows();
        if windows.is_empty() {
            self.loop_signal.stop();
            return;
        }
        for w in &windows {
            if let Some(tl) = w.toplevel() {
                tl.send_close();
            }
        }
        self.quitting = Some(Instant::now());
        self.toast(crate::i18n::t("closing apps"), &crate::i18n::tf("{} open; quitting again quits now", &[&windows.len().to_string()]), false);
    }

    /// While quitting: stop when the apps are gone or the time is up.
    pub fn quit_tick(&mut self) {
        let Some(t) = self.quitting else { return };
        if self.all_windows().is_empty() || t.elapsed() >= Duration::from_secs(5) {
            self.loop_signal.stop();
        }
    }

    fn window_pid(&self, w: &Window) -> Option<u32> {
        use smithay::reexports::wayland_server::Resource;
        let client = w.toplevel()?.wl_surface().client()?;
        Some(client.get_credentials(&self.display_handle).ok()?.pid as u32)
    }

    /// What to save: every window but the scratchpad, one start per process.
    pub fn session_snapshot(&self) -> Saved {
        let mut seen = Vec::new();
        let mut windows = Vec::new();
        let mut add = |w: &Window, workspace: usize, float: Option<CellRect>, minimized: bool| {
            let app_id = window_app_id(w);
            if app_id.is_empty() || app_id == crate::windows::SCRATCH_ID {
                return;
            }
            let Some(pid) = self.window_pid(w) else { return };
            let Some((cmd, cwd)) = process(pid) else { return };
            if skip(&cmd) {
                return;
            }
            // a second window of one process comes back with the first
            let cmd = if seen.contains(&pid) {
                Vec::new()
            } else {
                seen.push(pid);
                cmd
            };
            windows.push(SavedWindow { app_id, cmd, cwd, workspace, float: float.map(|r| (r.x, r.y, r.w, r.h)), minimized });
        };
        for (i, ws) in self.workspaces.iter().enumerate() {
            for w in &ws.windows {
                add(w, i, ws.float_rect(w), false);
            }
        }
        let current = self.current_ws();
        for w in &self.minimized {
            add(w, current, None, true);
        }
        Saved {
            at: now_secs(),
            workspaces: self
                .workspaces
                .iter()
                .map(|ws| SavedWorkspace { layout: ws.layout.name().to_string(), ratio: ws.ratio, nmaster: ws.nmaster })
                .collect(),
            windows,
            active: current,
        }
    }

    /// Before a restart: write what is open.
    pub fn save_session(&self) {
        let saved = self.session_snapshot();
        let p = path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        match serde_json::to_string_pretty(&saved) {
            Ok(s) => {
                if let Err(e) = std::fs::write(&p, s) {
                    tracing::warn!("session: {e}");
                } else {
                    tracing::info!("session: saved {} windows", saved.windows.len());
                }
            }
            Err(e) => tracing::warn!("session: {e}"),
        }
    }

    /// At start: lay the workspaces out as they were and start the programs again.
    pub fn restore_session(&mut self, saved: Saved) {
        for (ws, s) in self.workspaces.iter_mut().zip(&saved.workspaces) {
            if let Some(l) = Layout::parse(&s.layout) {
                ws.layout = l;
            }
            ws.ratio = s.ratio.clamp(0.2, 0.8);
            ws.nmaster = s.nmaster.max(1);
        }
        let count = saved.windows.len();
        for place in saved.windows {
            if !place.cmd.is_empty() {
                let dir = place.cwd.as_deref().map(std::path::Path::new);
                self.spawn_in(&place.cmd, dir);
            }
            self.session_pending.push(Pending { place, since: Instant::now() });
        }
        if saved.active < self.workspaces.len() && saved.active != self.current_ws() {
            self.view(saved.active);
        }
        if count > 0 {
            tracing::info!("session: restoring {count} windows");
        }
    }

    /// A new window: if a restored one was waiting for its app id, put it back.
    /// Returns true when it was placed.
    pub fn place_restored(&mut self, w: &Window) -> bool {
        self.session_pending.retain(|p| p.since.elapsed() < WAIT);
        let app_id = window_app_id(w);
        let Some(i) = self.session_pending.iter().position(|p| p.place.app_id == app_id) else { return false };
        let place = self.session_pending.remove(i).place;
        let target = place.workspace.min(self.workspaces.len().saturating_sub(1));
        if let Some(from) = self.workspaces.iter().position(|x| x.windows.contains(w)) {
            if from != target {
                self.workspaces[from].remove(w);
                let ws = &mut self.workspaces[target];
                ws.windows.push(w.clone());
                ws.focus = ws.windows.len() - 1;
            }
        }
        if let Some((x, y, cw, ch)) = place.float {
            self.workspaces[target].set_float(w, CellRect::new(x, y, cw, ch));
        }
        if place.minimized {
            self.minimize(w);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_round_trip() {
        let s = Saved {
            at: 5,
            active: 2,
            workspaces: vec![SavedWorkspace { layout: "tile".into(), ratio: 0.5, nmaster: 1 }],
            windows: vec![SavedWindow {
                app_id: "foot".into(),
                cmd: vec!["foot".into()],
                cwd: Some("/tmp".into()),
                workspace: 3,
                float: Some((1, 2, 30, 10)),
                minimized: false,
            }],
        };
        let back: Saved = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn session_parts_are_not_restarted() {
        assert!(skip(&["/usr/bin/xwayland-satellite".into(), ":1".into()]));
        assert!(skip(&[]));
        assert!(!skip(&["firefox".into()]));
    }
}
