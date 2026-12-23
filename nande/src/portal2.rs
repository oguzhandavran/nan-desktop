//! Two more portal interfaces beside portal.rs: Settings (apps read the
//! dark preference, accent colour and contrast: org.freedesktop.appearance)
//! and GlobalShortcuts (an app asks for keys that reach it from anywhere;
//! the user allows or denies each request, and the compositor's own binds
//! always win).

use std::collections::HashMap;
use std::sync::Mutex;

use smithay::input::keyboard::{xkb, Keysym, ModifiersState};
use smithay::reexports::calloop::channel::Sender;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::portal::{oneshot, Msg};

const APPEARANCE: &str = "org.freedesktop.appearance";

fn owned<'a>(v: impl Into<Value<'a>>) -> OwnedValue {
    OwnedValue::try_from(v.into()).expect("plain values convert")
}

/// The appearance keys: always dark, NaNDE's accent, normal contrast.
fn appearance() -> HashMap<String, OwnedValue> {
    let a = crate::theme::map(crate::desktop::ACCENT);
    let accent = (a[0] as f64 / 255.0, a[1] as f64 / 255.0, a[2] as f64 / 255.0);
    HashMap::from([
        ("color-scheme".to_string(), owned(1u32)),
        ("accent-color".to_string(), owned(accent)),
        ("contrast".to_string(), owned(0u32)),
        ("reduced-motion".to_string(), owned(0u32)),
    ])
}

/// Does a requested namespace ("org.freedesktop.*" globs too) cover ours?
fn wanted(namespaces: &[String]) -> bool {
    namespaces.is_empty()
        || namespaces.iter().any(|n| n.is_empty() || n == APPEARANCE || n.strip_suffix('*').is_some_and(|p| APPEARANCE.starts_with(p)))
}

pub struct Settings;

#[zbus::interface(name = "org.freedesktop.impl.portal.Settings")]
impl Settings {
    async fn read_all(&self, namespaces: Vec<String>) -> HashMap<String, HashMap<String, OwnedValue>> {
        let mut out = HashMap::new();
        if wanted(&namespaces) {
            out.insert(APPEARANCE.to_string(), appearance());
        }
        out
    }

    async fn read(&self, namespace: String, key: String) -> zbus::fdo::Result<OwnedValue> {
        if namespace == APPEARANCE {
            if let Some(v) = appearance().remove(&key) {
                return Ok(v);
            }
        }
        Err(zbus::fdo::Error::Failed(format!("no setting {namespace} {key}")))
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

// ── global shortcuts ──

/// A key an app was given: pressing it sends Activated to that session.
#[derive(Clone, Debug, PartialEq)]
pub struct GlobalBind {
    pub session: String,
    pub id: String,
    pub description: String,
    pub logo: bool,
    pub alt: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub sym: Keysym,
}

pub static BINDS: Mutex<Vec<GlobalBind>> = Mutex::new(Vec::new());

/// "CTRL+SHIFT+a", "LOGO+F9" (the shortcuts spec) into modifiers and key.
pub fn parse_trigger(t: &str) -> Option<(bool, bool, bool, bool, Keysym)> {
    let parts: Vec<&str> = t.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    let (key, mods) = parts.split_last()?;
    let (mut logo, mut alt, mut ctrl, mut shift) = (false, false, false, false);
    for m in mods {
        match m.to_uppercase().as_str() {
            "LOGO" | "SUPER" | "META" => logo = true,
            "ALT" => alt = true,
            "CTRL" | "CONTROL" => ctrl = true,
            "SHIFT" => shift = true,
            _ => return None,
        }
    }
    let sym = xkb::keysym_from_name(key, xkb::KEYSYM_CASE_INSENSITIVE);
    (sym != Keysym::NoSymbol).then_some((logo, alt, ctrl, shift, sym))
}

fn trigger_text(b: &GlobalBind) -> String {
    let mut s = String::new();
    for (on, name) in [(b.logo, "super+"), (b.ctrl, "ctrl+"), (b.alt, "alt+"), (b.shift, "shift+")] {
        if on {
            s.push_str(name);
        }
    }
    s.push_str(&xkb::keysym_get_name(b.sym));
    s
}

/// The binds that a key press hits.
pub fn hits(mods: &ModifiersState, sym: Keysym) -> Vec<GlobalBind> {
    BINDS
        .lock()
        .unwrap()
        .iter()
        .filter(|b| b.sym == sym && b.logo == mods.logo && b.alt == mods.alt && b.ctrl == mods.ctrl && b.shift == mods.shift)
        .cloned()
        .collect()
}

/// Tell the app its key went down (and up: we do not track the release).
pub fn activate(conn: &zbus::blocking::Connection, b: &GlobalBind) {
    let Ok(session) = OwnedObjectPath::try_from(b.session.as_str()) else { return };
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let opts: HashMap<String, OwnedValue> = HashMap::new();
    for signal in ["Activated", "Deactivated"] {
        if let Err(e) = conn.emit_signal(
            None::<()>,
            crate::xdg::PORTAL_PATH,
            "org.freedesktop.impl.portal.GlobalShortcuts",
            signal,
            &(&session, &b.id, ms, &opts),
        ) {
            tracing::debug!("global shortcut {signal}: {e}");
        }
    }
}

/// The shortcuts a session holds, in the portal's a(sa{sv}) shape.
fn listed(session: &str) -> Vec<(String, HashMap<String, OwnedValue>)> {
    BINDS
        .lock()
        .unwrap()
        .iter()
        .filter(|b| b.session == session)
        .map(|b| {
            let d = HashMap::from([
                ("description".to_string(), owned(b.description.as_str())),
                ("trigger_description".to_string(), owned(trigger_text(b).as_str())),
            ]);
            (b.id.clone(), d)
        })
        .collect()
}

struct GsSession {
    path: String,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Session")]
impl GsSession {
    async fn close(&self, #[zbus(object_server)] server: &zbus::ObjectServer) {
        BINDS.lock().unwrap().retain(|b| b.session != self.path);
        let _ = server.remove::<GsSession, _>(self.path.as_str()).await;
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

pub struct GlobalShortcuts {
    pub tx: Sender<crate::xdg::Msg>,
    /// session → app id, for the question shown to the user
    apps: Mutex<HashMap<String, String>>,
}

impl GlobalShortcuts {
    pub fn new(tx: Sender<crate::xdg::Msg>) -> Self {
        Self { tx, apps: Mutex::default() }
    }
}

type Answer = (u32, HashMap<String, OwnedValue>);

#[zbus::interface(name = "org.freedesktop.impl.portal.GlobalShortcuts")]
impl GlobalShortcuts {
    async fn create_session(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: HashMap<String, OwnedValue>,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> Answer {
        let path = session_handle.as_str().to_string();
        if server.at(path.as_str(), GsSession { path: path.clone() }).await.is_err() {
            return (2, HashMap::new());
        }
        self.apps.lock().unwrap().insert(path.clone(), app_id);
        (0, HashMap::from([("session_id".to_string(), owned(path.as_str()))]))
    }

    async fn bind_shortcuts(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        shortcuts: Vec<(String, HashMap<String, OwnedValue>)>,
        _parent_window: String,
        _options: HashMap<String, OwnedValue>,
    ) -> Answer {
        let session = session_handle.as_str().to_string();
        let app = self.apps.lock().unwrap().get(&session).cloned().filter(|a| !a.is_empty()).unwrap_or_else(|| crate::i18n::t("an app").into());
        let mut wanted = Vec::new();
        let mut lines = Vec::new();
        for (id, opts) in shortcuts {
            let text = |k: &str| opts.get(k).and_then(|v| String::try_from(v.try_clone().ok()?).ok()).unwrap_or_default();
            let description = text("description");
            let parsed = parse_trigger(&text("preferred_trigger"));
            let Some((logo, alt, ctrl, shift, sym)) = parsed else {
                lines.push(format!("{}: {}", if description.is_empty() { &id } else { &description }, crate::i18n::t("no key given")));
                continue;
            };
            let b = GlobalBind { session: session.clone(), id, description, logo, alt, ctrl, shift, sym };
            lines.push(format!("{}  {}", trigger_text(&b), if b.description.is_empty() { &b.id } else { &b.description }));
            wanted.push(b);
        }
        let (tx, rx) = oneshot();
        let title = crate::i18n::tf("{} wants keys that work everywhere", &[&app]);
        let ask = Msg::Ask { title, text: lines, grant: crate::i18n::t("allow").into(), deny: crate::i18n::t("deny").into(), reply: tx };
        if self.tx.send(crate::xdg::Msg::Portal(ask)).is_err() {
            return (2, HashMap::new());
        }
        if rx.await != Some(true) {
            return (1, HashMap::new());
        }
        {
            let mut binds = BINDS.lock().unwrap();
            binds.retain(|b| b.session != session || !wanted.iter().any(|w| w.id == b.id));
            binds.extend(wanted);
        }
        (0, HashMap::from([("shortcuts".to_string(), owned(listed(&session)))]))
    }

    async fn list_shortcuts(&self, _handle: OwnedObjectPath, session_handle: OwnedObjectPath) -> Answer {
        (0, HashMap::from([("shortcuts".to_string(), owned(listed(session_handle.as_str())))]))
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triggers() {
        let (logo, alt, ctrl, shift, sym) = parse_trigger("CTRL+SHIFT+a").unwrap();
        assert!(!logo && !alt && ctrl && shift);
        assert_eq!(sym, Keysym::a);
        assert_eq!(parse_trigger("LOGO+F9").unwrap().4, Keysym::F9);
        assert!(parse_trigger("HYPER+x").is_none());
        assert!(parse_trigger("").is_none());
        assert!(parse_trigger("CTRL+nosuchkey").is_none());
    }

    #[test]
    fn appearance_is_dark() {
        let a = appearance();
        assert_eq!(u32::try_from(a["color-scheme"].try_clone().unwrap()).unwrap(), 1);
        assert!(wanted(&["org.freedesktop.*".into()]));
        assert!(!wanted(&["org.gnome.desktop.interface".into()]));
    }
}
