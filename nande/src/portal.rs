//! NaNDE's own xdg-desktop-portal backend for the screen: ScreenCast,
//! Screenshot (with PickColor) and Access (the "allow this app?" question the
//! portal asks before a first screenshot), served next to the FileChooser
//! (xdg.rs) under org.freedesktop.impl.portal.desktop.nande.
//!
//! Nothing of the screen leaves without the user's say: ScreenCast always
//! asks in NaNDE's picker (which screen or window to share), Screenshot asks
//! unless xdg-desktop-portal's permission store already allowed the app and
//! the app wants no dialog. Picked screens and windows stream through
//! PipeWire (pwcast.rs); frames are read back like screencopy (capture.rs).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement;
use smithay::backend::renderer::element::AsRenderElements;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::Color32F;
use smithay::desktop::Window;
use smithay::output::Output;
use smithay::reexports::calloop::channel::Sender;
use smithay::utils::{Physical, Point, Rectangle, Scale, Transform};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::imagecopy::Source;
use crate::pwcast::{Cmd, Frame, Shared};
use crate::render::NanElement;
use crate::state::Nan;

// ── one-shot answers between threads ──

struct Slot<T> {
    value: Option<Option<T>>,
    waker: Option<Waker>,
}

/// The sending half: `send` a value, or drop it to say "no answer".
pub struct Tx<T>(Arc<Mutex<Slot<T>>>);
/// The receiving half: a future of `Some(value)`, or `None` when the sender was dropped.
pub struct Rx<T>(Arc<Mutex<Slot<T>>>);

pub fn oneshot<T>() -> (Tx<T>, Rx<T>) {
    let s = Arc::new(Mutex::new(Slot { value: None, waker: None }));
    (Tx(s.clone()), Rx(s))
}

impl<T> Tx<T> {
    pub fn send(self, v: T) {
        if let Ok(mut s) = self.0.lock() {
            s.value = Some(Some(v));
        }
        // Drop wakes the waiting side
    }
}

impl<T> Drop for Tx<T> {
    fn drop(&mut self) {
        if let Ok(mut s) = self.0.lock() {
            if s.value.is_none() {
                s.value = Some(None);
            }
            if let Some(w) = s.waker.take() {
                w.wake();
            }
        }
    }
}

impl<T> std::future::Future for Rx<T> {
    type Output = Option<T>;
    fn poll(self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let Ok(mut s) = self.0.lock() else {
            return Poll::Ready(None);
        };
        match s.value.take() {
            Some(v) => Poll::Ready(v),
            None => {
                s.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

// ── what the D-Bus side asks the compositor ──

/// Source types, as the portal counts them.
pub const MONITOR: u32 = 1;
pub const WINDOW: u32 = 2;
/// Cursor modes: only "embedded" (the pointer is in the picture where the screen shows one).
const CURSOR_EMBEDDED: u32 = 2;

/// One shared stream, as Start returns it.
pub struct StreamOut {
    pub node: Rx<u32>,
    /// Logical position on the desktop (screens only) and logical size.
    pub position: Option<(i32, i32)>,
    pub size: (i32, i32),
    pub source_type: u32,
}

pub enum Msg {
    /// ScreenCast.Start: ask which screens / windows to share.
    Cast { session: String, app: String, types: u32, multiple: bool, reply: Tx<Vec<StreamOut>> },
    /// The session was closed: stop its streams.
    Stop { session: String },
    /// Screenshot: `ask` shows the picker, else the active screen is taken.
    Shot { app: String, ask: bool, reply: Tx<Frame> },
    /// PickColor: the user clicks a pixel.
    Color { reply: Tx<[f64; 3]> },
    /// Access: allow or deny, with the portal's own words.
    Ask { title: String, text: Vec<String>, grant: String, deny: String, reply: Tx<bool> },
}

// ── D-Bus ──

/// What SelectSources chose for a session.
#[derive(Clone, Copy)]
struct Wanted {
    types: u32,
    multiple: bool,
}

type Sessions = Arc<Mutex<HashMap<String, Wanted>>>;

#[derive(zbus::zvariant::DeserializeDict, zbus::zvariant::Type, Default, Debug)]
#[zvariant(signature = "a{sv}")]
pub struct SelectOptions {
    types: Option<u32>,
    multiple: Option<bool>,
}

#[derive(zbus::zvariant::DeserializeDict, zbus::zvariant::Type, Default, Debug)]
#[zvariant(signature = "a{sv}")]
pub struct ShotOptions {
    interactive: Option<bool>,
    permission_store_checked: Option<bool>,
}

/// Any options; none are read.
pub type AnyOptions = HashMap<String, OwnedValue>;

fn result(code: u32) -> (u32, HashMap<String, OwnedValue>) {
    (code, HashMap::new())
}

fn owned<'a>(v: impl Into<Value<'a>>) -> Option<OwnedValue> {
    OwnedValue::try_from(v.into()).ok()
}

pub struct ScreenCast {
    tx: Sender<crate::xdg::Msg>,
    sessions: Sessions,
}

/// org.freedesktop.impl.portal.Session for one ScreenCast session.
struct Session {
    tx: Sender<crate::xdg::Msg>,
    sessions: Sessions,
    path: String,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Session")]
impl Session {
    async fn close(&self, #[zbus(object_server)] server: &zbus::ObjectServer) {
        self.sessions.lock().unwrap().remove(&self.path);
        let _ = self.tx.send(crate::xdg::Msg::Portal(Msg::Stop { session: self.path.clone() }));
        let _ = server.remove::<Session, _>(self.path.as_str()).await;
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.ScreenCast")]
impl ScreenCast {
    async fn create_session(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        _app_id: String,
        _options: AnyOptions,
        #[zbus(object_server)] server: &zbus::ObjectServer,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let path = session_handle.as_str().to_string();
        let s = Session { tx: self.tx.clone(), sessions: self.sessions.clone(), path: path.clone() };
        if let Err(e) = server.at(session_handle.as_str(), s).await {
            tracing::warn!("screencast session {path}: {e}");
            return result(2);
        }
        self.sessions.lock().unwrap().insert(path.clone(), Wanted { types: MONITOR, multiple: false });
        let mut out = HashMap::new();
        if let Some(v) = owned(path) {
            out.insert("session_id".to_string(), v);
        }
        (0, out)
    }

    async fn select_sources(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        _app_id: String,
        options: SelectOptions,
    ) -> (u32, HashMap<String, OwnedValue>) {
        tracing::debug!("SelectSources {options:?}");
        let mut map = self.sessions.lock().unwrap();
        let Some(w) = map.get_mut(session_handle.as_str()) else {
            return result(2);
        };
        w.types = options.types.filter(|t| t & (MONITOR | WINDOW) != 0).unwrap_or(MONITOR) & (MONITOR | WINDOW);
        w.multiple = options.multiple.unwrap_or(false);
        (0, HashMap::new())
    }

    async fn start(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _parent_window: String,
        _options: AnyOptions,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let session = session_handle.as_str().to_string();
        let Some(want) = self.sessions.lock().unwrap().get(&session).copied() else {
            return result(2);
        };
        let (tx, rx) = oneshot();
        let msg = Msg::Cast { session, app: app_id, types: want.types, multiple: want.multiple, reply: tx };
        if self.tx.send(crate::xdg::Msg::Portal(msg)).is_err() {
            return result(2);
        }
        let Some(list) = rx.await else {
            return result(1);
        };
        let mut streams: Vec<(u32, HashMap<String, OwnedValue>)> = Vec::new();
        for s in list {
            let Some(node) = s.node.await else {
                tracing::warn!("screencast: no PipeWire stream (is PipeWire running?)");
                return result(2);
            };
            let mut props = HashMap::new();
            if let Some((x, y)) = s.position {
                props.extend(owned((x, y)).map(|v| ("position".to_string(), v)));
            }
            props.extend(owned(s.size).map(|v| ("size".to_string(), v)));
            props.extend(owned(s.source_type).map(|v| ("source_type".to_string(), v)));
            streams.push((node, props));
        }
        let mut out = HashMap::new();
        if let Some(v) = owned(streams) {
            out.insert("streams".to_string(), v);
        }
        // nothing is remembered: every start asks again
        out.extend(owned(0u32).map(|v| ("persist_mode".to_string(), v)));
        (0, out)
    }

    #[zbus(property)]
    fn available_source_types(&self) -> u32 {
        MONITOR | WINDOW
    }

    #[zbus(property)]
    fn available_cursor_modes(&self) -> u32 {
        CURSOR_EMBEDDED
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        5
    }
}

pub struct Screenshot {
    tx: Sender<crate::xdg::Msg>,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Screenshot")]
impl Screenshot {
    async fn screenshot(
        &self,
        _handle: OwnedObjectPath,
        app_id: String,
        _parent_window: String,
        options: ShotOptions,
    ) -> (u32, HashMap<String, OwnedValue>) {
        tracing::debug!("Screenshot {options:?}");
        // without a dialog only when the permission store already said yes
        let ask = options.interactive.unwrap_or(false) || !options.permission_store_checked.unwrap_or(false);
        let (tx, rx) = oneshot();
        if self.tx.send(crate::xdg::Msg::Portal(Msg::Shot { app: app_id, ask, reply: tx })).is_err() {
            return result(2);
        }
        let Some(frame) = rx.await else {
            return result(1);
        };
        // encode off the D-Bus thread
        let (ptx, prx) = oneshot();
        std::thread::spawn(move || {
            if let Some(p) = write_png(&shot_dir(), frame) {
                ptx.send(p);
            }
        });
        let Some(path) = prx.await else {
            return result(2);
        };
        let mut out = HashMap::new();
        out.extend(owned(crate::xdg::path_to_uri(&path)).map(|v| ("uri".to_string(), v)));
        (0, out)
    }

    async fn pick_color(
        &self,
        _handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        _options: AnyOptions,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let (tx, rx) = oneshot();
        if self.tx.send(crate::xdg::Msg::Portal(Msg::Color { reply: tx })).is_err() {
            return result(2);
        }
        let Some([r, g, b]) = rx.await else {
            return result(1);
        };
        let mut out = HashMap::new();
        out.extend(owned((r, g, b)).map(|v| ("color".to_string(), v)));
        (0, out)
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

pub struct Access {
    tx: Sender<crate::xdg::Msg>,
}

#[derive(zbus::zvariant::DeserializeDict, zbus::zvariant::Type, Default, Debug)]
#[zvariant(signature = "a{sv}")]
pub struct AccessOptions {
    deny_label: Option<String>,
    grant_label: Option<String>,
}

#[zbus::interface(name = "org.freedesktop.impl.portal.Access")]
impl Access {
    #[allow(clippy::too_many_arguments)]
    async fn access_dialog(
        &self,
        _handle: OwnedObjectPath,
        app_id: String,
        _parent_window: String,
        title: String,
        subtitle: String,
        body: String,
        options: AccessOptions,
    ) -> (u32, HashMap<String, OwnedValue>) {
        tracing::info!("portal: access asked for {app_id:?}: {title}");
        let text: Vec<String> = [subtitle, body].into_iter().filter(|s| !s.is_empty()).collect();
        let grant = options.grant_label.map(|l| l.replace('_', "")).unwrap_or_else(|| crate::i18n::t("allow").to_string());
        let deny = options.deny_label.map(|l| l.replace('_', "")).unwrap_or_else(|| crate::i18n::t("deny").to_string());
        let (tx, rx) = oneshot();
        if self.tx.send(crate::xdg::Msg::Portal(Msg::Ask { title, text, grant, deny, reply: tx })).is_err() {
            return result(2);
        }
        match rx.await {
            Some(true) => (0, HashMap::new()),
            _ => result(1),
        }
    }
}

/// The interfaces, for xdg.rs to serve beside the FileChooser.
pub fn interfaces(tx: Sender<crate::xdg::Msg>) -> (ScreenCast, Screenshot, Access) {
    (ScreenCast { tx: tx.clone(), sessions: Arc::default() }, Screenshot { tx: tx.clone() }, Access { tx })
}

/// Where portal screenshots go: `$XDG_RUNTIME_DIR/nande-portal/`, private to
/// the user; the app gets the file's URI and copies what it wants.
fn shot_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("nande-portal")
}

fn write_png(dir: &std::path::Path, frame: Frame) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir);
    // older shots are only for the app that asked: keep the folder small
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let stale =
                e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|d| d > Duration::from_secs(600));
            if stale {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let name = chrono::Local::now().format("screenshot-%Y%m%d-%H%M%S%.3f.png").to_string();
    let path = dir.join(name);
    let mut rgba = frame.data;
    for px in rgba.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    match image::save_buffer(&path, &rgba, frame.w as u32, frame.h as u32, image::ExtendedColorType::Rgba8) {
        Ok(()) => Some(path),
        Err(e) => {
            tracing::warn!("portal screenshot {}: {e}", path.display());
            None
        }
    }
}

// ── the compositor's side ──

/// Something the picker offers.
#[derive(Clone)]
pub enum Choice {
    Output(Output),
    Window(Window),
    Answer(bool),
}

pub enum Then {
    Cast { session: String, reply: Tx<Vec<StreamOut>> },
    Shot(Tx<Frame>),
    Ask(Tx<bool>),
}

/// The "share your screen" dialog, also used for yes / no questions.
pub struct Picker {
    pub title: String,
    /// Lines above the list.
    pub text: Vec<String>,
    pub app: String,
    pub items: Vec<(String, Choice)>,
    pub sel: usize,
    pub marked: Vec<bool>,
    pub multiple: bool,
    pub then: Then,
}

/// One running stream.
pub struct Cast {
    key: u64,
    session: String,
    source: Source,
    shared: Arc<Shared>,
    last: Option<Instant>,
}

#[derive(Default)]
pub struct PortalState {
    /// Open pickers; the first one is shown.
    pub picks: Vec<Picker>,
    pub casts: Vec<Cast>,
    pw: Option<crate::pwcast::Handle>,
    next_key: u64,
    /// A PickColor waiting for the click.
    pub color: Option<Tx<[f64; 3]>>,
}

impl Nan {
    pub fn portal_msg(&mut self, m: Msg) {
        match m {
            Msg::Cast { session, app, types, multiple, reply } => {
                let items = self.portal_items(types);
                if items.is_empty() {
                    return; // reply dropped: cancelled
                }
                let n = items.len();
                self.portal.picks.push(Picker {
                    title: crate::i18n::t("share your screen").to_string(),
                    text: vec![asks(&app)],
                    app,
                    items,
                    sel: 0,
                    marked: vec![false; n],
                    multiple,
                    then: Then::Cast { session, reply },
                });
            }
            Msg::Stop { session } => self.stop_casts(|c| c.session == session),
            Msg::Shot { app, ask, reply } => {
                if !ask {
                    if let Some(o) = self.screens.get(self.active).map(|s| s.output.clone()) {
                        self.portal_shot(o, reply);
                    }
                    return;
                }
                let items = self.portal_items(MONITOR);
                let n = items.len();
                self.portal.picks.push(Picker {
                    title: crate::i18n::t("screenshot").to_string(),
                    text: vec![asks(&app)],
                    app,
                    items,
                    sel: 0,
                    marked: vec![false; n],
                    multiple: false,
                    then: Then::Shot(reply),
                });
            }
            Msg::Color { reply } => {
                self.portal.color = Some(reply);
                self.color_pick = true;
            }
            Msg::Ask { title, text, grant, deny, reply } => {
                self.portal.picks.push(Picker {
                    title,
                    text,
                    app: String::new(),
                    items: vec![(grant, Choice::Answer(true)), (deny, Choice::Answer(false))],
                    // the safe answer is the one Enter takes first
                    sel: 1,
                    marked: vec![false; 2],
                    multiple: false,
                    then: Then::Ask(reply),
                });
            }
        }
    }

    /// Screens (the active one first) and, for `WINDOW`, every window.
    fn portal_items(&self, types: u32) -> Vec<(String, Choice)> {
        let mut out = Vec::new();
        if types & MONITOR != 0 {
            let mut order: Vec<usize> = (0..self.screens.len()).collect();
            order.sort_by_key(|&i| i != self.active);
            for i in order {
                let s = &self.screens[i];
                let (w, h) = s.physical();
                let label = format!("{}  {}  {w}x{h}", crate::i18n::t("screen"), s.output.name());
                out.push((label, Choice::Output(s.output.clone())));
            }
        }
        if types & WINDOW != 0 {
            for w in self.mru.iter().chain(self.all_windows().iter()) {
                if out.iter().any(|(_, c)| matches!(c, Choice::Window(x) if x == w)) {
                    continue;
                }
                let app = crate::state::window_app_id(w);
                let app = app.rsplit('.').next().unwrap_or("").to_string();
                let label = format!("{}  {app}  {}", crate::i18n::t("window"), crate::state::window_title(w));
                out.push((label, Choice::Window(w.clone())));
            }
        }
        out
    }

    fn portal_shot(&mut self, output: Output, reply: Tx<Frame>) {
        let Some(si) = self.screen_of(&output) else {
            return;
        };
        let (w, h) = self.screens[si].physical();
        self.captures.queue.push(crate::capture::Capture {
            output,
            region: Rectangle::from_size((w, h).into()),
            target: crate::capture::Target::Portal(reply),
        });
    }

    pub fn portal_key(&mut self, sym: smithay::input::keyboard::Keysym) {
        use smithay::input::keyboard::Keysym;
        let Some(p) = self.portal.picks.first_mut() else {
            return;
        };
        let n = p.items.len();
        match sym {
            Keysym::Escape => {
                self.portal.picks.remove(0); // dropped reply: cancelled
            }
            Keysym::Up | Keysym::k | Keysym::ISO_Left_Tab => p.sel = (p.sel + n - 1) % n.max(1),
            Keysym::Down | Keysym::j | Keysym::Tab => p.sel = (p.sel + 1) % n.max(1),
            Keysym::space if p.multiple => {
                if let Some(m) = p.marked.get_mut(p.sel) {
                    *m = !*m;
                }
            }
            Keysym::Return | Keysym::KP_Enter => {
                let p = self.portal.picks.remove(0);
                let mut chosen: Vec<Choice> = p.items.iter().zip(&p.marked).filter(|(_, m)| **m).map(|((_, c), _)| c.clone()).collect();
                if chosen.is_empty() || !p.multiple {
                    chosen = p.items.get(p.sel).map(|(_, c)| c.clone()).into_iter().collect();
                }
                self.portal_chosen(chosen, p.app, p.then);
            }
            _ => {}
        }
    }

    fn portal_chosen(&mut self, chosen: Vec<Choice>, app: String, then: Then) {
        match then {
            Then::Ask(reply) => reply.send(matches!(chosen.first(), Some(Choice::Answer(true)))),
            Then::Shot(reply) => {
                if let Some(Choice::Output(o)) = chosen.into_iter().next() {
                    tracing::info!("portal: screenshot for {app:?}");
                    self.portal_shot(o, reply);
                }
            }
            Then::Cast { session, reply } => {
                if self.portal.pw.is_none() {
                    self.portal.pw = crate::pwcast::start();
                }
                let mut out = Vec::new();
                for c in chosen {
                    let source = match c {
                        Choice::Output(o) => Source::Output(o),
                        Choice::Window(w) => Source::Window(w),
                        Choice::Answer(_) => continue,
                    };
                    let Some((size, _)) = self.source_size(&source) else {
                        continue;
                    };
                    let (position, logical, source_type) = match &source {
                        Source::Output(o) => {
                            let si = self.screen_of(o).unwrap_or(0);
                            let s = &self.screens[si];
                            (Some((s.origin.x, s.origin.y)), (s.size.0, s.size.1), MONITOR)
                        }
                        Source::Window(w) => {
                            let g = w.geometry().size;
                            (None, (g.w, g.h), WINDOW)
                        }
                        Source::Gone => continue,
                    };
                    self.portal.next_key += 1;
                    let key = self.portal.next_key;
                    let shared = Arc::new(Shared::default());
                    let (ntx, nrx) = oneshot();
                    if let Some(pw) = &self.portal.pw {
                        pw.send(Cmd::Create { key, w: size.w, h: size.h, shared: shared.clone(), node: ntx });
                    }
                    self.portal.casts.push(Cast { key, session: session.clone(), source, shared, last: None });
                    out.push(StreamOut { node: nrx, position, size: logical, source_type });
                }
                tracing::info!("portal: sharing {} stream(s) with {app:?}", out.len());
                if !out.is_empty() {
                    reply.send(out);
                }
            }
        }
    }

    fn stop_casts(&mut self, which: impl Fn(&Cast) -> bool) {
        let (gone, keep): (Vec<Cast>, Vec<Cast>) = std::mem::take(&mut self.portal.casts).into_iter().partition(|c| which(c));
        self.portal.casts = keep;
        for c in gone {
            if let Some(pw) = &self.portal.pw {
                pw.send(Cmd::Destroy { key: c.key });
            }
        }
    }
}

/// "<app> asks to see:"
fn asks(app: &str) -> String {
    let app = if app.is_empty() { crate::i18n::t("an app") } else { app };
    crate::i18n::tf("{} asks to see:", &[app])
}

/// The picked pixel goes to a waiting PickColor; true when one took it.
pub fn color_picked(state: &mut Nan, r: u8, g: u8, b: u8) -> bool {
    match state.portal.color.take() {
        Some(tx) => {
            tx.send([r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0]);
            true
        }
        None => false,
    }
}

/// While screen `si` draws: new frames for the streams that show it, and
/// for shared windows (drawn alone, whichever screen draws first).
pub fn frames(state: &mut Nan, si: usize, renderer: &mut GlesRenderer, elements: &[NanElement]) {
    use std::sync::atomic::Ordering;
    if state.portal.casts.is_empty() {
        return;
    }
    // streams whose window or screen is gone end
    let gone: Vec<u64> = state.portal.casts.iter().filter(|c| state.source_size(&c.source).is_none()).map(|c| c.key).collect();
    if !gone.is_empty() {
        state.stop_casts(|c| gone.contains(&c.key));
    }
    let output = state.screens[si].output.clone();
    let now = Instant::now();
    let period = Duration::from_millis(1000 / crate::pwcast::MAX_FPS as u64);
    let clear: Color32F = crate::theme::clear_color().into();
    for i in 0..state.portal.casts.len() {
        let c = &state.portal.casts[i];
        if !c.shared.active.load(Ordering::SeqCst) {
            continue;
        }
        let due = c.last.is_none_or(|t| now - t >= period) || c.shared.want.load(Ordering::SeqCst);
        if !due {
            continue;
        }
        let Some((size, scale)) = state.source_size(&c.source) else {
            continue;
        };
        let pixels = match &c.source {
            Source::Output(o) if *o == output => crate::capture::read_elements(renderer, elements, size, Transform::Normal, scale, clear, true),
            Source::Window(w) => {
                let geo = w.geometry();
                let loc: Point<i32, Physical> = Point::from((-geo.loc.x, -geo.loc.y)).to_f64().to_physical(scale).to_i32_round();
                let els: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = w.render_elements(renderer, loc, Scale::from(scale), 1.0);
                crate::capture::read_elements(renderer, &els, size, Transform::Normal, scale, Color32F::TRANSPARENT, false)
            }
            _ => continue,
        };
        let c = &mut state.portal.casts[i];
        c.last = Some(now);
        c.shared.want.store(false, Ordering::SeqCst);
        match pixels {
            Ok(data) => {
                if let Ok(mut l) = c.shared.latest.lock() {
                    *l = Some(Frame { w: size.w, h: size.h, data });
                }
                if let Some(pw) = &state.portal.pw {
                    pw.send(Cmd::Frame { key: c.key });
                }
            }
            Err(e) => tracing::warn!("screencast frame: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block<F: std::future::Future>(f: F) -> F::Output {
        let mut cx = Context::from_waker(Waker::noop());
        let mut f = std::pin::pin!(f);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
        }
    }

    #[test]
    fn oneshot_sends_and_cancels() {
        let (tx, rx) = oneshot();
        tx.send(5u32);
        assert_eq!(block(rx), Some(5));
        let (tx, rx) = oneshot::<u32>();
        drop(tx);
        assert_eq!(block(rx), None);
    }

    #[test]
    fn png_lands_in_the_private_folder() {
        let dir = std::env::temp_dir().join(format!("nande-portal-test-{}", std::process::id()));
        let p = write_png(&dir, Frame { w: 2, h: 1, data: vec![0, 0, 255, 255, 255, 0, 0, 255] }).expect("written");
        assert!(p.starts_with(&dir));
        let img = image::open(&p).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
