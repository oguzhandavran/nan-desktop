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
use std::path::PathBuf;
use std::sync::mpsc;

use serde_json::{json, Value};
use smithay::reexports::calloop::channel::Sender;

use crate::state::{window_app_id, window_title, Nan};

pub struct Request {
    pub line: String,
    pub reply: mpsc::Sender<String>,
}

pub fn socket_path(display: &str) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    dir.join(format!("nande-{display}.sock"))
}

/// Listen on the socket; every request goes through `tx` to the event loop.
pub fn serve(path: PathBuf, tx: Sender<Request>) -> std::io::Result<()> {
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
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
    if BufReader::new(&stream).read_line(&mut line).is_err() {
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
            "workspaces" => pretty(self.ipc_workspaces()),
            "windows" => pretty(self.ipc_windows()),
            "outputs" => pretty(self.ipc_outputs()),
            "focused" => pretty(self.ipc_windows().as_array().and_then(|a| a.iter().find(|w| w["focused"] == true).cloned()).unwrap_or(Value::Null)),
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
                let ctrl = it.next() == Some("ctrl");
                let sym = xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS);
                if sym.raw() == 0 {
                    return format!("error: unknown key '{name}'");
                }
                if self.reply.is_some() {
                    self.reply_key(sym, sym.key_char());
                } else if self.center.is_some() {
                    self.center_key(sym);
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
                } else {
                    return "error: no panel takes keys (files, clocks, kanban, reminders, settings)".into();
                }
                "ok".into()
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

queries (JSON):  workspaces  windows  outputs  focused  version
actions:         any [[bind]] action from the config, for example
                 workspace 3 | move_to 2 | cycle_layout | terminal | launcher
                 lock | scratchpad | caffeine | focus_left | close | fullscreen
                 files [path] | view <picture> | edit [file]
keys:            press <keysym> [ctrl]   (a reply being written, the notification center, or the open files,
                                   clocks, kanban, reminders or settings panel)
                  reply                   (write a reply to the newest notification offering one)
";
