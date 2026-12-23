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
            // a key for the open files panel (scripts, tests): "press Return ctrl"
            _ if line.starts_with("press ") => {
                use smithay::input::keyboard::xkb;
                let mut it = line.split_whitespace().skip(1);
                let name = it.next().unwrap_or_default();
                let ctrl = it.next() == Some("ctrl");
                let sym = xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS);
                if sym.raw() == 0 {
                    return format!("error: unknown key '{name}'");
                }
                if self.files.is_some() {
                    self.files_key(sym, sym.key_char(), ctrl);
                } else if self.clock_panel.is_some() {
                    self.clocks_key(sym, sym.key_char());
                } else if self.kanban.is_some() {
                    self.kanban_key(sym, sym.key_char());
                } else if self.reminders.is_some() {
                    self.reminders_key(sym, sym.key_char());
                } else {
                    return "error: no panel takes keys (files, clocks, kanban, reminders)".into();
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

queries (JSON):  workspaces  windows  outputs  focused  version
actions:         any [[bind]] action from the config, for example
                 workspace 3 | move_to 2 | cycle_layout | terminal | launcher
                 lock | scratchpad | caffeine | focus_left | close | fullscreen
                 files [path] | view <picture> | edit [file]
keys:            press <keysym> [ctrl]   (the open files, clocks, kanban or reminders panel)
                 key <keysym> [ctrl] [shift] [alt] [super]   (a key as if typed)
";
