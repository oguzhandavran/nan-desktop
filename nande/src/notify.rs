//! org.freedesktop.Notifications server. zbus runs the bus side on its own
//! thread and hands notifications to the compositor over a calloop channel.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use smithay::reexports::calloop::channel::Sender;
use zbus::zvariant::{OwnedValue, Value};

const PATH: &str = "/org/freedesktop/Notifications";
const IFACE: &str = "org.freedesktop.Notifications";
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Clone, Debug)]
pub struct Notification {
    pub id: u32,
    pub app: String,
    pub summary: String,
    pub body: String,
    pub critical: bool,
    pub created: Instant,
    /// None: stays until dismissed.
    pub expires: Option<Instant>,
    /// (key, label) pairs; "default" is what a click does.
    pub actions: Vec<(String, String)>,
    /// desktop-entry hint: which app to bring forward on click.
    pub desktop_entry: Option<String>,
    /// "value" hint: progress 0..100, drawn as a bar.
    pub value: Option<u8>,
}

pub enum Msg {
    Show(Notification),
    Close(u32),
}

/// Why a notification went away (spec values).
#[derive(Clone, Copy)]
pub enum Reason {
    Expired = 1,
    Dismissed = 2,
    Closed = 3,
}

struct Server {
    tx: Sender<Msg>,
    next: Arc<AtomicU32>,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    fn get_capabilities(&self) -> Vec<String> {
        vec!["body".into(), "persistence".into(), "actions".into(), "inline-reply".into()]
        // "value" (progress) is a hint, not a capability: drawn when sent
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        _app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let id = if replaces_id != 0 {
            replaces_id
        } else {
            self.next.fetch_add(1, Ordering::Relaxed)
        };
        let critical = hints.get("urgency").is_some_and(|v| matches!(**v, Value::U8(2)));
        let desktop_entry = hints.get("desktop-entry").and_then(|v| match &**v {
            Value::Str(s) => Some(s.to_string()),
            _ => None,
        });
        let actions = actions.chunks_exact(2).map(|p| (p[0].clone(), p[1].clone())).collect();
        let value = hints.get("value").and_then(|v| match &**v {
            Value::I32(n) => Some(*n as i64),
            Value::U32(n) => Some(*n as i64),
            Value::I64(n) => Some(*n),
            Value::U8(n) => Some(*n as i64),
            _ => None,
        });
        let value = value.map(|n| n.clamp(0, 100) as u8);
        let now = Instant::now();
        let expires = match expire_timeout {
            0 => None,
            t if t > 0 => Some(now + Duration::from_millis(t as u64)),
            _ if critical => None,
            _ => Some(now + DEFAULT_TIMEOUT),
        };
        let _ = self.tx.send(Msg::Show(Notification {
            id,
            app: app_name,
            summary: strip_markup(&summary),
            body: strip_markup(&body),
            critical,
            created: now,
            expires,
            actions,
            desktop_entry,
            value,
        }));
        id
    }

    fn close_notification(&self, id: u32) {
        let _ = self.tx.send(Msg::Close(id));
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        ("nande".into(), "NaN".into(), env!("CARGO_PKG_VERSION").into(), "1.2".into())
    }
}

/// Claim the notification name on the session bus. Fails if another daemon
/// (e.g. the parent session's) already owns it.
pub fn start(tx: Sender<Msg>) -> zbus::Result<zbus::blocking::Connection> {
    let server = Server {
        tx,
        next: Arc::new(AtomicU32::new(1)),
    };
    let conn = zbus::blocking::connection::Builder::session()?.serve_at(PATH, server)?.build()?;
    claim(&conn, IFACE);
    // D-Bus starts mako or dunst by itself when a notification comes while
    // nobody has the name (say, between two NaNDE runs); they never let go.
    // In our own session they are only stand-ins: stop them so we get it.
    if let Some(pid) = owner_pid(&conn, IFACE).filter(|&p| p != std::process::id()) {
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        if matches!(comm.trim(), "mako" | "dunst") {
            tracing::warn!("{IFACE}: held by {} (pid {pid}), started by D-Bus; stopping it", comm.trim());
            let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
        }
    }
    Ok(conn)
}

fn owner_pid(conn: &zbus::blocking::Connection, name: &'static str) -> Option<u32> {
    let dbus = zbus::blocking::fdo::DBusProxy::new(conn).ok()?;
    let name = zbus::names::BusName::try_from(name).ok()?;
    dbus.get_connection_unix_process_id(name).ok()
}

pub fn emit_closed(conn: &zbus::blocking::Connection, id: u32, reason: Reason) {
    if let Err(e) = conn.emit_signal(None::<()>, PATH, IFACE, "NotificationClosed", &(id, reason as u32)) {
        tracing::debug!("NotificationClosed signal: {e}");
    }
}

pub fn emit_action(conn: &zbus::blocking::Connection, id: u32, key: &str) {
    if let Err(e) = conn.emit_signal(None::<()>, PATH, IFACE, "ActionInvoked", &(id, key)) {
        tracing::debug!("ActionInvoked signal: {e}");
    }
}

/// The answer typed into a notification's reply field (inline-reply).
pub fn emit_replied(conn: &zbus::blocking::Connection, id: u32, text: &str) {
    if let Err(e) = conn.emit_signal(None::<()>, PATH, IFACE, "NotificationReplied", &(id, text)) {
        tracing::debug!("NotificationReplied signal: {e}");
    }
}

/// Bodies may carry a small HTML subset; we show plain text.
fn strip_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// Ask the bus for a well-known name, queueing behind another owner: if one
/// holds it (another daemon, or a test session that was running when this
/// one started), the bus hands it over the moment that owner leaves.
/// zbus's builder would ask with DoNotQueue, and a taken name then fails silently.
pub fn claim(conn: &zbus::blocking::Connection, name: &'static str) {
    use zbus::fdo::RequestNameReply;
    // empty flags, not Default: zbus's default is AllowReplacement | ReplaceExisting | DoNotQueue,
    // which let any later instance (a nested test session) take the name and drop it
    match conn.request_name_with_flags(name, enumflags2::BitFlags::empty()) {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => tracing::info!("{name}: ours"),
        Ok(RequestNameReply::InQueue) => tracing::warn!("{name}: taken by another program; ours when it leaves"),
        Ok(RequestNameReply::Exists) => tracing::warn!("{name}: taken"),
        Err(e) => tracing::warn!("{name}: {e}"),
    }
}
