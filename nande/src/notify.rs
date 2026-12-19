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
        vec!["body".into(), "persistence".into(), "actions".into()]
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
    zbus::blocking::connection::Builder::session()?
        .name(IFACE)?
        .serve_at(PATH, server)?
        .build()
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
