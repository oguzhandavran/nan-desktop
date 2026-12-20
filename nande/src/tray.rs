//! System tray: a StatusNotifierWatcher on the session bus (the protocol
//! Discord, Steam, Telegram, nm-applet, ... use), items shown as text in the
//! bar, their menus (com.canonical.dbusmenu) drawn as NaNDE panels.
//!
//! All D-Bus work happens on threads; the compositor reads the shared slot and
//! gets loaded menus over a calloop channel.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use smithay::reexports::calloop::channel::Sender;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const ITEM_IFACE: &str = "org.kde.StatusNotifierItem";
const MENU_IFACE: &str = "com.canonical.dbusmenu";

#[derive(Clone, Debug)]
pub struct Item {
    /// bus name + object path, unique per item
    pub key: String,
    pub bus: String,
    /// Unique name owning `bus` (signals come from it).
    pub owner: String,
    /// Process name of the owner, the last resort for a label.
    pub app: String,
    pub path: String,
    pub id: String,
    pub title: String,
    /// Passive, Active, NeedsAttention
    pub status: String,
    pub menu: Option<String>,
    /// Left click should open the menu (no Activate).
    pub item_is_menu: bool,
}

impl Item {
    /// What the bar shows: a short lowercase name.
    pub fn label(&self) -> String {
        let generic = |s: &str| s.trim().is_empty() || s.starts_with("chrome_status_icon") || s.starts_with("StatusNotifierItem");
        let src = if !generic(&self.title) {
            &self.title
        } else if !generic(&self.id) {
            &self.id
        } else {
            &self.app
        };
        let word = src.split(|c: char| c.is_whitespace() || c == '-' || c == '_').find(|w| !w.is_empty()).unwrap_or(src);
        word.to_lowercase().chars().take(12).collect()
    }
}

#[derive(Default)]
pub struct Tray {
    pub items: Vec<Item>,
    conn: Option<zbus::blocking::Connection>,
    menus: Option<Sender<(String, MenuNode)>>,
}

pub type Slot = Arc<Mutex<Tray>>;

// ── menus ──

#[derive(Clone, Debug, Default)]
pub struct MenuNode {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub visible: bool,
    pub separator: bool,
    /// (radio, checked)
    pub toggle: Option<(bool, bool)>,
    pub children: Vec<MenuNode>,
}

impl MenuNode {
    pub fn shown(&self) -> Vec<&MenuNode> {
        self.children.iter().filter(|c| c.visible).collect()
    }
}

/// An open tray menu in the compositor.
pub struct Menu {
    pub key: String,
    pub root: MenuNode,
    /// Indices into `shown()` lists, for open submenus.
    pub path: Vec<usize>,
    pub sel: usize,
    /// Bar column the menu hangs from.
    pub x: i32,
}

impl Menu {
    pub fn current(&self) -> &MenuNode {
        let mut n = &self.root;
        for &i in &self.path {
            match n.shown().get(i) {
                Some(c) => n = c,
                None => break,
            }
        }
        n
    }
}

fn unwrap_variant<'a>(v: &'a Value<'a>) -> &'a Value<'a> {
    match v {
        Value::Value(inner) => unwrap_variant(inner),
        other => other,
    }
}

fn node_from(id: i32, props: &HashMap<String, OwnedValue>, kids: &[Value<'_>]) -> MenuNode {
    let s = |k: &str| props.get(k).and_then(|v| <&str>::try_from(&**v).ok().map(String::from));
    let b = |k: &str, d: bool| props.get(k).and_then(|v| bool::try_from(&**v).ok()).unwrap_or(d);
    let toggle = match s("toggle-type").as_deref() {
        Some("checkmark") | Some("radio") => {
            let on = props.get("toggle-state").and_then(|v| i32::try_from(&**v).ok()).unwrap_or(0) == 1;
            Some((s("toggle-type").as_deref() == Some("radio"), on))
        }
        _ => None,
    };
    MenuNode {
        id,
        // "_File" mnemonics; "__" is a literal underscore
        label: s("label").unwrap_or_default().replace("__", "\u{1}").replace('_', "").replace('\u{1}', "_"),
        enabled: b("enabled", true),
        visible: b("visible", true),
        separator: s("type").as_deref() == Some("separator"),
        toggle,
        children: kids.iter().filter_map(|k| parse_node(unwrap_variant(k))).collect(),
    }
}

fn parse_node(v: &Value<'_>) -> Option<MenuNode> {
    let Value::Structure(st) = v else { return None };
    let f = st.fields();
    let (Value::I32(id), Value::Dict(d), Value::Array(a)) = (f.first()?, f.get(1)?, f.get(2)?) else {
        return None;
    };
    let mut props = HashMap::new();
    for (k, val) in d.iter() {
        if let (Value::Str(k), Ok(val)) = (k, OwnedValue::try_from(unwrap_variant(val).try_clone().ok()?)) {
            props.insert(k.to_string(), val);
        }
    }
    let kids: Vec<Value<'_>> = a.iter().cloned().collect();
    Some(node_from(*id, &props, &kids))
}

// ── the watcher ──

struct Watcher {
    slot: Slot,
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &self,
        service: String,
        #[zbus(header)] hdr: zbus::message::Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) {
        let sender = hdr.sender().map(|s| s.to_string()).unwrap_or_default();
        // either a bus name, or (Ayatana / Electron) an object path on the sender
        let (bus, path) = if service.starts_with('/') {
            (sender, service)
        } else {
            (service, "/StatusNotifierItem".to_string())
        };
        let key = format!("{bus}{path}");
        tracing::info!("tray: item {key}");
        let slot = self.slot.clone();
        std::thread::spawn(move || {
            if !refresh_item(&slot, &bus, &path) {
                tracing::warn!("tray: {bus}{path} has no properties");
            }
        });
        let _ = Self::status_notifier_item_registered(&emitter, &key).await;
    }

    async fn register_status_notifier_host(&self, _service: String) {}

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.slot.lock().unwrap().items.iter().map(|i| i.key.clone()).collect()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(emitter: &SignalEmitter<'_>, service: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(emitter: &SignalEmitter<'_>, service: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_registered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// Claim the watcher name and serve it. `menus` receives loaded menus.
pub fn start(slot: Slot, menus: Sender<(String, MenuNode)>) {
    let watcher = Watcher { slot: slot.clone() };
    let conn = zbus::blocking::connection::Builder::session()
        .and_then(|b| b.serve_at(WATCHER_PATH, watcher))
        .and_then(|b| b.build());
    let conn = match conn {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("tray disabled: {e}");
            return;
        }
    };
    crate::notify::claim(&conn, WATCHER);
    // we are the host too
    let host = format!("org.kde.StatusNotifierHost-{}", std::process::id());
    let _ = conn.request_name(host.as_str());
    {
        let mut t = slot.lock().unwrap();
        t.conn = Some(conn.clone());
        t.menus = Some(menus);
    }
    let _ = conn.emit_signal(None::<()>, WATCHER_PATH, WATCHER, "StatusNotifierHostRegistered", &());
    tracing::info!("tray: watching for status notifier items");

    // NewTitle, NewStatus, NewIcon, ...: one loop for every item
    {
        let (conn, slot) = (conn.clone(), slot.clone());
        std::thread::spawn(move || {
            let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(ITEM_IFACE).map(|b| b.build());
            let Ok(rule) = rule else { return };
            let Ok(iter) = zbus::blocking::MessageIterator::for_match_rule(rule, &conn, Some(64)) else { return };
            for msg in iter.flatten() {
                let hdr = msg.header();
                let Some(sender) = hdr.sender().map(|s| s.to_string()) else { continue };
                let targets: Vec<(String, String)> = slot
                    .lock()
                    .unwrap()
                    .items
                    .iter()
                    .filter(|i| i.owner == sender)
                    .map(|i| (i.bus.clone(), i.path.clone()))
                    .collect();
                for (bus, path) in targets {
                    refresh_item(&slot, &bus, &path);
                }
            }
        });
    }

    // items go away with their bus name
    std::thread::spawn(move || {
        let Ok(dbus) = zbus::blocking::fdo::DBusProxy::new(&conn) else { return };
        let Ok(changes) = dbus.receive_name_owner_changed() else { return };
        for c in changes {
            let Ok(args) = c.args() else { continue };
            if args.new_owner().is_some() {
                continue;
            }
            let name = args.name().to_string();
            let gone: Vec<String> = {
                let mut t = slot.lock().unwrap();
                let keys = t.items.iter().filter(|i| i.bus == name || i.owner == name).map(|i| i.key.clone()).collect();
                t.items.retain(|i| i.bus != name && i.owner != name);
                keys
            };
            for key in gone {
                tracing::info!("tray: item {key} gone");
                let _ = conn.emit_signal(None::<()>, WATCHER_PATH, WATCHER, "StatusNotifierItemUnregistered", &(key.as_str(),));
            }
        }
    });
}

fn conn(slot: &Slot) -> Option<zbus::blocking::Connection> {
    slot.lock().unwrap().conn.clone()
}

/// (Re)read an item's properties into the slot. False if it has none.
fn refresh_item(slot: &Slot, bus: &str, path: &str) -> bool {
    let Some(c) = conn(slot) else { return false };
    let Ok(proxy) = zbus::blocking::Proxy::new(&c, bus, path, ITEM_IFACE) else { return false };
    let get = |p: &str| proxy.get_property::<String>(p).unwrap_or_default();
    let id = get("Id");
    let status = get("Status");
    if id.is_empty() && status.is_empty() {
        return false;
    }
    let key = format!("{bus}{path}");
    let dbus = zbus::blocking::fdo::DBusProxy::new(&c).ok();
    let owner = if bus.starts_with(':') {
        bus.to_string()
    } else {
        dbus.as_ref()
            .and_then(|d| d.get_name_owner(zbus::names::BusName::try_from(bus).ok()?).ok())
            .map(|n| n.to_string())
            .unwrap_or_default()
    };
    let app = dbus
        .as_ref()
        .and_then(|d| d.get_connection_unix_process_id(zbus::names::BusName::try_from(bus).ok()?).ok())
        .and_then(|pid| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let menu = proxy
        .get_property::<zbus::zvariant::OwnedObjectPath>("Menu")
        .ok()
        .map(|p| p.to_string())
        .filter(|p| p != "/" && !p.is_empty());
    let item = Item {
        key: key.clone(),
        bus: bus.to_string(),
        owner,
        app,
        path: path.to_string(),
        id,
        title: get("Title"),
        status,
        menu,
        item_is_menu: proxy.get_property::<bool>("ItemIsMenu").unwrap_or(false),
    };
    let mut t = slot.lock().unwrap();
    match t.items.iter_mut().find(|i| i.key == key) {
        Some(old) => *old = item,
        None => t.items.push(item),
    }
    true
}

fn item(slot: &Slot, key: &str) -> Option<Item> {
    slot.lock().unwrap().items.iter().find(|i| i.key == key).cloned()
}

/// Left click: Activate, or the menu for menu-only items (and when Activate fails).
pub fn activate(slot: Slot, key: String, x: i32, y: i32) {
    std::thread::spawn(move || {
        let (Some(c), Some(it)) = (conn(&slot), item(&slot, &key)) else { return };
        if !it.item_is_menu {
            let ok = zbus::blocking::Proxy::new(&c, it.bus.as_str(), it.path.as_str(), ITEM_IFACE)
                .and_then(|p| p.call_method("Activate", &(x, y)).map(|_| ()))
                .is_ok();
            if ok {
                return;
            }
        }
        load_menu(&slot, &c, &it);
    });
}

/// Right click.
pub fn open_menu(slot: Slot, key: String, x: i32, y: i32) {
    std::thread::spawn(move || {
        let (Some(c), Some(it)) = (conn(&slot), item(&slot, &key)) else { return };
        if it.menu.is_some() {
            load_menu(&slot, &c, &it);
        } else {
            // no dbusmenu: let the app show its own
            let _ = zbus::blocking::Proxy::new(&c, it.bus.as_str(), it.path.as_str(), ITEM_IFACE)
                .and_then(|p| p.call_method("ContextMenu", &(x, y)).map(|_| ()));
        }
    });
}

/// Middle click.
pub fn secondary(slot: Slot, key: String, x: i32, y: i32) {
    std::thread::spawn(move || {
        let (Some(c), Some(it)) = (conn(&slot), item(&slot, &key)) else { return };
        let _ = zbus::blocking::Proxy::new(&c, it.bus.as_str(), it.path.as_str(), ITEM_IFACE)
            .and_then(|p| p.call_method("SecondaryActivate", &(x, y)).map(|_| ()));
    });
}

fn load_menu(slot: &Slot, c: &zbus::blocking::Connection, it: &Item) {
    let Some(path) = &it.menu else { return };
    let result = zbus::blocking::Proxy::new(c, it.bus.as_str(), path.as_str(), MENU_IFACE).and_then(|p| {
        let _ = p.call_method("AboutToShow", &(0i32,));
        let reply = p.call_method("GetLayout", &(0i32, -1i32, Vec::<String>::new()))?;
        type Layout = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));
        let (_rev, (id, props, kids)): Layout = reply.body().deserialize()?;
        let kids: Vec<Value<'_>> = kids.iter().map(|k| (**k).try_clone()).collect::<Result<_, _>>()?;
        Ok(node_from(id, &props, &kids))
    });
    match result {
        Ok(root) => {
            let tx = slot.lock().unwrap().menus.clone();
            if let Some(tx) = tx {
                let _ = tx.send((it.key.clone(), root));
            }
        }
        Err(e) => tracing::warn!("tray menu {}: {e}", it.key),
    }
}

/// A menu entry was picked.
pub fn menu_click(slot: Slot, key: String, id: i32) {
    std::thread::spawn(move || {
        let (Some(c), Some(it)) = (conn(&slot), item(&slot, &key)) else { return };
        let Some(path) = it.menu else { return };
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0);
        let _ = zbus::blocking::Proxy::new(&c, it.bus.as_str(), path.as_str(), MENU_IFACE).and_then(|p| {
            p.call_method("Event", &(id, "clicked", Value::I32(0), t)).map(|_| ())
        });
    });
}

// ── compositor side ──

use crate::state::Nan;
use smithay::input::keyboard::Keysym;

fn selectable(n: &MenuNode) -> bool {
    !n.separator && n.enabled
}

impl Menu {
    fn first(&self) -> usize {
        self.current().shown().iter().position(|n| selectable(n)).unwrap_or(0)
    }

    fn step(&mut self, down: bool) {
        let rows = self.current().shown();
        if rows.is_empty() {
            return;
        }
        let n = rows.len();
        let mut i = self.sel;
        for _ in 0..n {
            i = if down { (i + 1) % n } else { (i + n - 1) % n };
            if selectable(rows[i]) {
                self.sel = i;
                return;
            }
        }
    }
}

impl Nan {
    /// A click on a tray item in the bar.
    pub fn tray_click(&mut self, key: String, button: u32, col: i32) {
        const BTN_RIGHT: u32 = 0x111;
        const BTN_MIDDLE: u32 = 0x112;
        let (x, y) = (self.pointer_loc.x as i32, self.pointer_loc.y as i32);
        // a second click on the same item closes its menu
        if self.tray_menu.take().is_some_and(|m| m.key == key) {
            return;
        }
        self.tray_anchor = col;
        self.drop = None;
        let slot = self.tray.clone();
        match button {
            BTN_RIGHT => open_menu(slot, key, x, y),
            BTN_MIDDLE => secondary(slot, key, x, y),
            _ => activate(slot, key, x, y),
        }
    }

    /// A menu arrived from a D-Bus thread.
    pub fn tray_menu_loaded(&mut self, key: String, root: MenuNode) {
        if root.shown().is_empty() {
            return;
        }
        let mut m = Menu { key, root, path: Vec::new(), sel: 0, x: self.tray_anchor };
        m.sel = m.first();
        self.tray_menu = Some(m);
    }

    fn tray_pick(&mut self) {
        let Some(m) = self.tray_menu.as_mut() else { return };
        let (has_kids, id, ok) = {
            let rows = m.current().shown();
            let Some(n) = rows.get(m.sel) else { return };
            (!n.shown().is_empty(), n.id, selectable(n))
        };
        if !ok {
            return;
        }
        if has_kids {
            m.path.push(m.sel);
            m.sel = m.first();
            return;
        }
        let key = m.key.clone();
        self.tray_menu = None;
        menu_click(self.tray.clone(), key, id);
    }

    pub fn tray_key(&mut self, sym: Keysym) {
        let Some(m) = self.tray_menu.as_mut() else { return };
        match sym {
            Keysym::Escape | Keysym::q => self.tray_menu = None,
            Keysym::j | Keysym::Down | Keysym::Tab => m.step(true),
            Keysym::k | Keysym::Up | Keysym::ISO_Left_Tab => m.step(false),
            Keysym::h | Keysym::Left | Keysym::BackSpace => {
                if let Some(i) = m.path.pop() {
                    m.sel = i;
                } else {
                    self.tray_menu = None;
                }
            }
            Keysym::Return | Keysym::KP_Enter | Keysym::space | Keysym::l | Keysym::Right => self.tray_pick(),
            _ => {}
        }
    }

    /// A press while a tray menu is open: pick the row under the pointer, or
    /// close the menu when the press is outside (a bar press still goes on).
    pub fn tray_menu_click(&mut self) -> bool {
        if self.tray_menu.is_none() {
            return false;
        }
        let Some((si, r)) = self.tray_menu_rect.get() else { return false };
        let s = &self.screens[si];
        let local = self.pointer_loc - s.origin.to_f64();
        let col = (local.x / self.cell_w as f64) as i32;
        let row = (local.y / self.cell_h as f64) as i32;
        let inside = col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h;
        if !inside {
            self.tray_menu = None;
            // presses on the bar fall through to it
            return row > 0;
        }
        let i = row - r.y - 2;
        if let Some(m) = self.tray_menu.as_mut() {
            let len = m.current().shown().len() as i32;
            if i >= 0 && i < len {
                m.sel = i as usize;
                self.tray_pick();
            }
        }
        true
    }
}
