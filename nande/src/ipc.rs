//! `nande msg`: scripts talk to the running session over a Unix socket.
//!
//! One request per connection: a single line, the reply comes back and the
//! socket closes. Requests are any config action name ("workspace 3",
//! "cycle_layout", "terminal", ...) or a query that answers in JSON:
//! `workspaces`, `windows`, `outputs`, `focused`, `version`.
//!
//! The socket is `$XDG_RUNTIME_DIR/nande-<WAYLAND_DISPLAY>.sock`; children
//! find it in `NANDE_SOCKET`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use serde_json::{json, Value};
use smithay::reexports::calloop::channel::Sender;

use crate::state::{window_app_id, window_title, Nan};

pub struct Request {
    pub line: String,
    pub reply: mpsc::Sender<String>,
}

pub fn socket_path(display: &str) -> PathBuf {
    runtime_dir().join(format!("nande-{display}.sock"))
}

/// `$XDG_RUNTIME_DIR` (per-user, 0700, made by logind). Without it, a
/// private `/tmp/nande-<uid>` (0700, ours) instead of the shared temp dir,
/// where another user could pre-create or watch the socket.
fn runtime_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let uid = std::fs::metadata("/proc/self").map(|m| std::os::unix::fs::MetadataExt::uid(&m)).unwrap_or(0);
    std::env::temp_dir().join(format!("nande-{uid}"))
}

/// Make sure the socket's directory is ours: create it 0700 when missing,
/// refuse a symlink or one someone else owns (they could swap the socket).
/// A directory others can enter only warns: the socket itself is 0600.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    if !dir.exists() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let meta = std::fs::symlink_metadata(dir)?;
    let me = std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(u32::MAX);
    if !meta.is_dir() || meta.uid() != me {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{} is not a directory owned by uid {me}", dir.display()),
        ));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        tracing::warn!("{} is open to other users (want 0700); the ipc socket stays 0600", dir.display());
    }
    Ok(())
}

/// The longest request line read; anything longer is cut off.
const MAX_LINE: u64 = 64 * 1024;

/// Listen on the socket; every request goes through `tx` to the event loop.
pub fn serve(path: PathBuf, tx: Sender<Request>) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(dir) = path.parent() {
        private_dir(dir)?;
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    // only our user may connect (connect(2) needs write permission)
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    std::thread::Builder::new().name("nande-ipc".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || handle(stream, tx));
        }
    })?;
    Ok(())
}

fn handle(stream: UnixStream, tx: Sender<Request>) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let mut line = String::new();
    if BufReader::new(std::io::Read::take(&stream, MAX_LINE)).read_line(&mut line).is_err() {
        return;
    }
    let (reply, rx) = mpsc::channel();
    if tx.send(Request { line: line.trim().to_string(), reply }).is_err() {
        return;
    }
    let answer = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or_else(|_| "error: no answer".into());
    let mut stream = stream;
    let _ = writeln!(stream, "{answer}");
}

impl Nan {
    pub fn ipc(&mut self, line: &str) -> String {
        let pretty = |v: Value| serde_json::to_string_pretty(&v).unwrap_or_default();
        match line {
            "" | "help" => HELP.trim().to_string(),
            "version" => env!("CARGO_PKG_VERSION").to_string(),
            // frame times since the start or the last "perf reset" (tools/bench.py)
            "perf" => pretty(crate::perf::report()),
            "perf reset" => {
                crate::perf::reset();
                "ok".into()
            }
            "workspaces" => pretty(self.ipc_workspaces()),
            "windows" => pretty(self.ipc_windows()),
            "outputs" => pretty(self.ipc_outputs()),
            "focused" => pretty(self.ipc_windows().as_array().and_then(|a| a.iter().find(|w| w["focused"] == true).cloned()).unwrap_or(Value::Null)),
            // the launcher's search rows: a window, a settings item
            _ if line.starts_with("show_window ") => {
                let n: Vec<usize> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
                match n.as_slice() {
                    [ws, i] => match self.workspaces.get(*ws).and_then(|w| w.windows.get(*i)).cloned() {
                        Some(w) => {
                            self.focus_window(&w);
                            "ok".into()
                        }
                        None => "error: no such window".into(),
                    },
                    _ => "error: show_window WORKSPACE INDEX".into(),
                }
            }
            _ if line.starts_with("settings_at ") => {
                let n: usize = line.split_whitespace().nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
                let mut s = crate::settings::Settings::open();
                s.sel = n.min(crate::settings::ITEMS.len() - 1);
                self.settings = Some(s);
                "ok".into()
            }
            // start a reply to the newest notification that offers one (tests)
            "reply" => match self.notifications.iter().rev().find(|n| n.actions.iter().any(|a| a.0 == "inline-reply")).map(|n| n.id) {
                Some(id) => {
                    self.begin_reply(id);
                    "ok".into()
                }
                None => "error: no notification takes a reply".into(),
            },
            // a key for the open panel (scripts, tests): "press Return ctrl"
            _ if line.starts_with("press ") => {
                use smithay::input::keyboard::xkb;
                let mut it = line.split_whitespace().skip(1);
                let name = it.next().unwrap_or_default();
                let mods: Vec<&str> = it.collect();
                let (ctrl, shift) = (mods.contains(&"ctrl"), mods.contains(&"shift"));
                let sym = xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS);
                if sym.raw() == 0 {
                    return format!("error: unknown key '{name}'");
                }
                if self.tour.is_some() {
                    self.run(crate::input::Action::TourKey(sym));
                } else if !self.portal.picks.is_empty() {
                    self.portal_key(sym);
                } else if self.reply.is_some() {
                    self.reply_key(sym, sym.key_char());
                } else if self.center.is_some() {
                    self.center_key(sym);
                } else if self.app.is_some() {
                    self.app_key(sym, sym.key_char());
                } else if self.image_view.is_some() {
                    self.image_key(sym, sym.key_char());
                } else if self.editor.is_some() {
                    self.editor_key(sym, sym.key_char(), ctrl, shift);
                } else if self.files.is_some() {
                    self.files_key(sym, sym.key_char(), ctrl);
                } else if self.clock_panel.is_some() {
                    self.clocks_key(sym, sym.key_char());
                } else if self.kanban.is_some() {
                    self.kanban_key(sym, sym.key_char());
                } else if self.reminders.is_some() {
                    self.reminders_key(sym, sym.key_char());
                } else if self.settings.is_some() {
                    self.settings_key(sym, sym.key_char(), None);
                } else if self.tasks.is_some() {
                    self.tasks_key(sym, sym.key_char());
                } else {
                    return "error: no panel takes keys (picture, editor, files, clocks, kanban, reminders, settings, tasks, tool, notifications)".into();
                }
                "ok".into()
            }
            // the on-screen keyboard under a finger (scripts, tests): "osk_down a"
            // presses the key (or accented form) showing "a", "osk_up" lets go
            // there, "osk_up à" lets go over another
            _ if line.starts_with("osk_down ") || line == "osk_up" || line.starts_with("osk_up ") => {
                let mut it = line.split_whitespace();
                let down = it.next() == Some("osk_down");
                let label = it.next();
                let pos = match label {
                    Some(l) => match self.osk_point(l) {
                        Some(p) => p,
                        None => return format!("error: no key shows '{l}'"),
                    },
                    None => match self.osk.as_ref().and_then(|o| o.last_press) {
                        Some(p) => p,
                        None => return "error: nothing pressed".into(),
                    },
                };
                if down {
                    self.osk_press(pos);
                } else {
                    self.osk_release(Some(pos));
                }
                "ok".into()
            }
            // a real key press, through the same path as the keyboard:
            // "key Down", "key d alt", "key Return ctrl shift"
            _ if line.starts_with("key ") => {
                let mut it = line.split_whitespace().skip(1);
                let name = it.next().unwrap_or_default();
                let mods: Vec<&str> = it.collect();
                match self.synthetic_key(name, &mods) {
                    Ok(()) => "ok".into(),
                    Err(e) => format!("error: {e}"),
                }
            }
            _ => match crate::config::parse_action(line) {
                Some(action) => {
                    self.run(action);
                    "ok".into()
                }
                None => format!("error: unknown command '{line}' (nande msg help)"),
            },
        }
    }

    /// Press and release a key (with modifiers held) as the keyboard would.
    pub fn synthetic_key(&mut self, name: &str, mods: &[&str]) -> Result<(), String> {
        use smithay::backend::input::KeyState;
        use smithay::input::keyboard::{xkb, Keycode};
        let mut sym = xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS);
        if sym.raw() == 0 {
            sym = xkb::keysym_from_name(name, xkb::KEYSYM_CASE_INSENSITIVE);
        }
        if sym.raw() == 0 {
            return Err(format!("unknown key '{name}'"));
        }
        let keyboard = self.seat.get_keyboard().ok_or("no keyboard")?;
        // the key whose first level is this keysym (or its lower case: then shift)
        let lower = xkb::keysym_from_name(&xkb::keysym_get_name(sym).to_lowercase(), xkb::KEYSYM_NO_FLAGS);
        let found = keyboard.with_xkb_state(self, |ctx| {
            let xkb = ctx.xkb().lock().unwrap();
            let layout = xkb.active_layout();
            let find = |want: xkb::Keysym| (8..=255u32).map(Keycode::new).find(|c| xkb.raw_syms_for_key_in_layout(*c, layout).first() == Some(&want));
            find(sym).map(|c| (c, false)).or_else(|| (lower != sym).then(|| find(lower)).flatten().map(|c| (c, true)))
        });
        let (code, need_shift) = found.ok_or(format!("no key types '{name}' in this layout"))?;
        let mut held: Vec<u32> = Vec::new();
        for m in mods {
            held.push(match *m {
                "ctrl" => 37,
                "shift" => 50,
                "alt" => 64,
                "super" | "logo" => 133,
                "mod" => match self.config.modkey {
                    crate::state::ModKey::Super => 133,
                    crate::state::ModKey::Alt => 64,
                },
                other => return Err(format!("unknown modifier '{other}'")),
            });
        }
        if need_shift && !held.contains(&50) {
            held.push(50);
        }
        let t = self.start_time.elapsed().as_millis() as u32;
        for m in &held {
            self.key(Keycode::new(*m), KeyState::Pressed, t);
        }
        self.key(code, KeyState::Pressed, t);
        self.key(code, KeyState::Released, t);
        for m in held.iter().rev() {
            self.key(Keycode::new(*m), KeyState::Released, t);
        }
        Ok(())
    }

    fn ipc_workspaces(&self) -> Value {
        let current = self.current_ws();
        let names = &self.config.general.workspace_names;
        let list: Vec<Value> = self
            .workspaces
            .iter()
            .enumerate()
            .map(|(i, ws)| {
                json!({
                    "num": i + 1,
                    "name": names.get(i).cloned().unwrap_or_default(),
                    "focused": i == current,
                    "visible": self.screens.iter().any(|s| s.workspace == i),
                    "output": self.screens.iter().find(|s| s.workspace == i).map(|s| s.output.name()),
                    "urgent": self.ws_urgent(i),
                    "layout": ws.layout.name(),
                    "windows": ws.windows.len(),
                })
            })
            .collect();
        Value::Array(list)
    }

    fn ipc_windows(&self) -> Value {
        let current = self.current_ws();
        let mut list = Vec::new();
        for (i, ws) in self.workspaces.iter().enumerate() {
            for (j, w) in ws.windows.iter().enumerate() {
                let rect = self.space.element_geometry(w);
                list.push(json!({
                    "app_id": window_app_id(w),
                    "title": window_title(w),
                    "workspace": i + 1,
                    "focused": i == current && j == ws.focus,
                    "floating": ws.float_rect(w).is_some(),
                    "fullscreen": ws.fullscreen.as_ref() == Some(w),
                    "urgent": self.urgent.contains(w),
                    "geometry": rect.map(|r| json!({"x": r.loc.x, "y": r.loc.y, "w": r.size.w, "h": r.size.h})),
                }));
            }
        }
        Value::Array(list)
    }

    fn ipc_outputs(&self) -> Value {
        let list: Vec<Value> = self
            .screens
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let mode = s.output.current_mode();
                json!({
                    "name": s.output.name(),
                    "focused": i == self.active,
                    "x": s.origin.x, "y": s.origin.y,
                    "width": s.size.0, "height": s.size.1,
                    "refresh": mode.map(|m| m.refresh as f64 / 1000.0),
                    "workspace": s.workspace + 1,
                    "cols": s.cols, "rows": s.rows,
                })
            })
            .collect();
        Value::Array(list)
    }
}

/// The client side: `nande msg <request...>`.
pub fn client(args: Vec<String>) -> ! {
    let line = args.join(" ");
    let path = match std::env::var_os("NANDE_SOCKET") {
        Some(p) => PathBuf::from(p),
        None => match std::env::var("WAYLAND_DISPLAY") {
            Ok(d) => socket_path(&d),
            Err(_) => {
                eprintln!("nande msg: no session (NANDE_SOCKET and WAYLAND_DISPLAY are unset)");
                std::process::exit(1);
            }
        },
    };
    let mut stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("nande msg: {}: {e}", path.display());
            std::process::exit(1);
        }
    };
    let _ = writeln!(stream, "{line}");
    let mut out = String::new();
    let _ = std::io::Read::read_to_string(&mut stream, &mut out);
    print!("{out}");
    std::process::exit(if out.starts_with("error") { 1 } else { 0 });
}

const HELP: &str = "
nande msg <request>

queries (JSON):  workspaces  windows  outputs  focused  version  perf [reset]
actions:         any [[bind]] action from the config, for example
                 workspace 3 | move_to 2 | cycle_layout | terminal | launcher
                 lock | scratchpad | caffeine | focus_left | close | fullscreen
                 files [path] | view <picture> | edit [file] | tour
                 disks | archive <file> | font <file>
keys:            press <keysym> [ctrl] [shift]   (the open tour, picture, editor, files, clocks, kanban, reminders, tasks or tool panel)
                 key <keysym> [ctrl] [shift] [alt] [super]   (a key as if typed)
                 osk_down <label>, osk_up [label]   (a finger on the on-screen keyboard; hold for accents)
";

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn socket_is_private() {
        let dir = std::env::temp_dir().join(format!("nande-ipc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("run/nande-test.sock");
        let (tx, _rx) = smithay::reexports::calloop::channel::channel::<Request>();
        serve(path.clone(), tx).expect("serve");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600, "socket mode");
        assert_eq!(mode(&dir.join("run")), 0o700, "directory mode");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_a_symlinked_dir() {
        let dir = std::env::temp_dir().join(format!("nande-ipc-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("real")).unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
        assert!(private_dir(&dir.join("link")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
