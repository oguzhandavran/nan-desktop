//! What is playing: MPRIS players on the session bus (Spotify, browsers,
//! mpv, ...). A worker thread polls them once a second and runs commands;
//! the bar and the media panel read the shared slot.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const ROOT: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PATH: &str = "/org/mpris/MediaPlayer2";

#[derive(Clone, Debug, Default)]
pub struct Player {
    pub bus: String,
    /// "Spotify", "Firefox", ...
    pub identity: String,
    pub playing: bool,
    pub stopped: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track: Option<String>,
    pub length_us: i64,
    position_us: i64,
    /// When `position_us` was read.
    read_at: Option<Instant>,
    pub can_next: bool,
    pub can_prev: bool,
    pub can_seek: bool,
    pub volume: Option<f64>,
}

impl Player {
    /// Position now, moving on from the last read while playing.
    pub fn position_us(&self) -> i64 {
        let extra = match (self.playing, self.read_at) {
            (true, Some(t)) => t.elapsed().as_micros() as i64,
            _ => 0,
        };
        let p = self.position_us + extra;
        if self.length_us > 0 { p.min(self.length_us) } else { p }
    }

    /// "title · artist", or the player's name when it has no metadata.
    pub fn line(&self) -> String {
        match (self.title.is_empty(), self.artist.is_empty()) {
            (true, _) => self.identity.to_lowercase(),
            (false, true) => self.title.clone(),
            (false, false) => format!("{} · {}", self.title, self.artist),
        }
    }
}

#[derive(Default)]
pub struct Mpris {
    pub players: Vec<Player>,
    /// Bus name of the player the bar and panel follow.
    pub active: Option<String>,
    /// Set by the user (tab in the panel): follow this one even when another plays.
    pinned: Option<String>,
    tx: Option<Sender<Cmd>>,
}

impl Mpris {
    pub fn current(&self) -> Option<&Player> {
        let a = self.active.as_ref()?;
        self.players.iter().find(|p| &p.bus == a)
    }

    pub fn send(&self, c: Cmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(c);
        }
    }

    /// Follow the next player (tab).
    pub fn cycle(&mut self) {
        if self.players.is_empty() {
            return;
        }
        let i = self.active.as_ref().and_then(|a| self.players.iter().position(|p| &p.bus == a)).map_or(0, |i| i + 1);
        let next = self.players[i % self.players.len()].bus.clone();
        self.pinned = Some(next.clone());
        self.active = Some(next);
    }
}

pub type Slot = Arc<Mutex<Mpris>>;

pub enum Cmd {
    PlayPause,
    Next,
    Prev,
    /// Relative, microseconds.
    Seek(i64),
    /// Absolute, microseconds.
    SetPosition(i64),
    /// Relative, 0..1.
    Volume(f64),
}

pub fn start(slot: Slot) {
    let (tx, rx) = std::sync::mpsc::channel();
    slot.lock().unwrap().tx = Some(tx);
    std::thread::spawn(move || {
        let conn = match zbus::blocking::Connection::session() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("media: no session bus: {e}");
                return;
            }
        };
        run(&conn, &slot, rx);
    });
}

fn run(conn: &zbus::blocking::Connection, slot: &Slot, rx: Receiver<Cmd>) {
    loop {
        poll(conn, slot);
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(cmd) => {
                command(conn, slot, cmd);
                // let the player apply it before reading back
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn props(conn: &zbus::blocking::Connection, bus: &str, iface: &str) -> Option<HashMap<String, OwnedValue>> {
    let p = zbus::blocking::fdo::PropertiesProxy::builder(conn).destination(bus).ok()?.path(PATH).ok()?.build().ok()?;
    p.get_all(zbus::names::InterfaceName::try_from(iface).ok()?).ok()
}

fn s(v: &Value<'_>) -> Option<String> {
    match v {
        Value::Str(s) => Some(s.to_string()),
        Value::ObjectPath(p) => Some(p.to_string()),
        Value::Value(inner) => s(inner),
        Value::Array(a) => {
            let parts: Vec<String> = a.iter().filter_map(s).collect();
            (!parts.is_empty()).then(|| parts.join(", "))
        }
        _ => None,
    }
}

fn int(v: &Value<'_>) -> Option<i64> {
    match v {
        Value::I64(n) => Some(*n),
        Value::U64(n) => Some(*n as i64),
        Value::I32(n) => Some(*n as i64),
        Value::U32(n) => Some(*n as i64),
        Value::F64(n) => Some(*n as i64),
        Value::Value(inner) => int(inner),
        _ => None,
    }
}

fn read_player(conn: &zbus::blocking::Connection, bus: &str) -> Option<Player> {
    let p = props(conn, bus, PLAYER)?;
    let root = props(conn, bus, ROOT).unwrap_or_default();
    let get = |k: &str| p.get(k).map(|v| &**v);
    let b = |k: &str| matches!(get(k), Some(Value::Bool(true)));
    let status = get("PlaybackStatus").and_then(s).unwrap_or_default();
    let mut pl = Player {
        bus: bus.to_string(),
        identity: root.get("Identity").and_then(|v| s(v)).unwrap_or_else(|| bus.trim_start_matches("org.mpris.MediaPlayer2.").to_string()),
        playing: status == "Playing",
        stopped: status == "Stopped" || status.is_empty(),
        position_us: get("Position").and_then(int).unwrap_or(0),
        read_at: Some(Instant::now()),
        can_next: b("CanGoNext"),
        can_prev: b("CanGoPrevious"),
        can_seek: b("CanSeek"),
        volume: get("Volume").and_then(|v| match v {
            Value::F64(f) => Some(*f),
            _ => None,
        }),
        ..Default::default()
    };
    if let Some(Value::Dict(meta)) = get("Metadata") {
        for (k, v) in meta.iter() {
            let (Value::Str(k), v) = (k, v) else { continue };
            match k.as_str() {
                "xesam:title" => pl.title = s(v).unwrap_or_default(),
                "xesam:artist" => pl.artist = s(v).unwrap_or_default(),
                "xesam:album" => pl.album = s(v).unwrap_or_default(),
                "mpris:length" => pl.length_us = int(v).unwrap_or(0),
                "mpris:trackid" => pl.track = s(v),
                _ => {}
            }
        }
    }
    Some(pl)
}

fn poll(conn: &zbus::blocking::Connection, slot: &Slot) {
    let names: Vec<String> = zbus::blocking::fdo::DBusProxy::new(conn)
        .ok()
        .and_then(|d| d.list_names().ok())
        .map(|n| n.into_iter().map(|n| n.to_string()).filter(|n| n.starts_with("org.mpris.MediaPlayer2.")).collect::<Vec<_>>())
        .unwrap_or_default();
    let players: Vec<Player> = names.iter().filter_map(|n| read_player(conn, n)).collect();
    let mut m = slot.lock().unwrap();
    if m.pinned.as_ref().is_some_and(|p| !players.iter().any(|x| &x.bus == p)) {
        m.pinned = None;
    }
    let keep = |a: &Option<String>| a.as_ref().filter(|a| players.iter().any(|p| &p.bus == *a)).cloned();
    m.active = keep(&m.pinned)
        .or_else(|| players.iter().find(|p| p.playing).map(|p| p.bus.clone()))
        .or_else(|| keep(&m.active))
        .or_else(|| players.iter().find(|p| !p.stopped).map(|p| p.bus.clone()));
    m.players = players;
}

fn command(conn: &zbus::blocking::Connection, slot: &Slot, cmd: Cmd) {
    let Some(p) = slot.lock().unwrap().current().cloned() else { return };
    let Ok(proxy) = zbus::blocking::Proxy::new(conn, p.bus.as_str(), PATH, PLAYER) else { return };
    let r = match cmd {
        Cmd::PlayPause => proxy.call_method("PlayPause", &()).map(|_| ()),
        Cmd::Next => proxy.call_method("Next", &()).map(|_| ()),
        Cmd::Prev => proxy.call_method("Previous", &()).map(|_| ()),
        Cmd::Seek(d) => proxy.call_method("Seek", &(d,)).map(|_| ()),
        Cmd::SetPosition(at) => match p.track.as_deref().and_then(|t| OwnedObjectPath::try_from(t).ok()) {
            Some(track) => proxy.call_method("SetPosition", &(track, at)).map(|_| ()),
            None => proxy.call_method("Seek", &(at - p.position_us(),)).map(|_| ()),
        },
        Cmd::Volume(d) => {
            let v = (p.volume.unwrap_or(1.0) + d).clamp(0.0, 1.0);
            proxy.set_property("Volume", v).map_err(zbus::Error::from)
        }
    };
    if let Err(e) = r {
        tracing::debug!("media {}: {e}", p.bus);
    }
}

/// "3:07", "1:02:03".
pub fn clock(us: i64) -> String {
    let s = (us.max(0) / 1_000_000) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn clock() {
        assert_eq!(super::clock(187_000_000), "3:07");
        assert_eq!(super::clock(3_723_000_000), "1:02:03");
    }
}
