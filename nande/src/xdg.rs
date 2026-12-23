//! The freedesktop file services NaNDE answers itself, both shown in the
//! files panel:
//! - org.freedesktop.FileManager1: "show in folder" from browsers and apps;
//! - org.freedesktop.impl.portal.FileChooser: the open / save dialogs apps
//!   get through xdg-desktop-portal (nande.portal + nande-portals.conf);
//!   the ScreenCast, Screenshot and Access portals (portal.rs) share its name.
//!
//! zbus runs each on its own connection; requests reach the compositor over
//! a calloop channel. A dialog's answer comes back through a [`Reply`]:
//! dropping it unanswered (the panel closed) cancels the dialog.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use smithay::reexports::calloop::channel::Sender;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

pub const PORTAL_NAME: &str = "org.freedesktop.impl.portal.desktop.nande";
pub const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const FM_NAME: &str = "org.freedesktop.FileManager1";
const FM_PATH: &str = "/org/freedesktop/FileManager1";

/// What an open / save dialog asks for.
#[derive(Clone, Debug, Default)]
pub struct PickRequest {
    pub title: String,
    pub save: bool,
    pub multiple: bool,
    pub directory: bool,
    /// (label, patterns): "*.png" globs, or mime types like "image/*"
    pub filters: Vec<(String, Vec<String>)>,
    pub filter: usize,
    /// save: the suggested file name
    pub name: String,
    pub folder: Option<PathBuf>,
    pub accept: Option<String>,
}

impl PickRequest {
    /// Whether a file (not a folder) passes the current filter.
    pub fn passes(&self, name: &str) -> bool {
        let Some((_, pats)) = self.filters.get(self.filter) else { return true };
        pats.iter().any(|p| pattern_matches(p, name))
    }
}

/// A glob (`*.png`, `photo-?.jpg`, `*`) or a mime type (`image/*`, `text/plain`).
pub fn pattern_matches(pat: &str, name: &str) -> bool {
    if let Some((major, minor)) = pat.split_once('/') {
        let path = Path::new(name);
        return match major {
            "image" => crate::imageview::is_image(path) || (minor == "svg+xml" && name.to_lowercase().ends_with(".svg")),
            "inode" | "application" if minor == "octet-stream" => true,
            "*" => true,
            _ => {
                // a few common ones by extension; anything else passes
                let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
                let known: &[(&str, &[&str])] = &[
                    ("text", &["txt", "md", "log", "csv", "rs", "py", "sh", "toml", "json", "html", "css", "js", "c", "h"]),
                    ("video", &["mp4", "mkv", "webm", "mov", "avi"]),
                    ("audio", &["mp3", "flac", "ogg", "opus", "wav", "m4a"]),
                ];
                match known.iter().find(|(m, _)| *m == major) {
                    Some((_, exts)) => exts.contains(&ext.as_str()),
                    None if pat == "application/pdf" => ext == "pdf",
                    None => true,
                }
            }
        };
    }
    glob(pat.to_lowercase().as_bytes(), name.to_lowercase().as_bytes())
}

fn glob(p: &[u8], s: &[u8]) -> bool {
    match (p.first(), s.first()) {
        (None, None) => true,
        (Some(b'*'), _) => glob(&p[1..], s) || (!s.is_empty() && glob(p, &s[1..])),
        (Some(b'?'), Some(_)) => glob(&p[1..], &s[1..]),
        (Some(a), Some(b)) if a == b => glob(&p[1..], &s[1..]),
        _ => false,
    }
}

#[derive(Default)]
struct Slot {
    value: Option<Option<Vec<PathBuf>>>,
    waker: Option<Waker>,
}

/// The answer to one dialog: `send` the paths, or drop it to cancel.
pub struct Reply(Arc<Mutex<Slot>>);

impl Reply {
    pub fn send(self, paths: Vec<PathBuf>) {
        self.0.lock().unwrap().value = Some(Some(paths));
        // Drop wakes the waiting call
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        let mut s = self.0.lock().unwrap();
        if s.value.is_none() {
            s.value = Some(None);
        }
        if let Some(w) = s.waker.take() {
            w.wake();
        }
    }
}

struct Wait(Arc<Mutex<Slot>>);

impl std::future::Future for Wait {
    type Output = Option<Vec<PathBuf>>;
    fn poll(self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut s = self.0.lock().unwrap();
        match s.value.take() {
            Some(v) => Poll::Ready(v),
            None => {
                s.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

pub enum Msg {
    /// Folders to open, or files to show selected in theirs.
    Show(Vec<PathBuf>),
    /// A file's properties box.
    Props(PathBuf),
    Pick(PickRequest, Reply),
    /// ScreenCast / Screenshot / Access (portal.rs).
    Portal(crate::portal::Msg),
}

/// file:///a%20b → /a b. Anything not file:// is left out.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    if uri.starts_with('/') {
        return Some(PathBuf::from(uri));
    }
    let rest = uri.strip_prefix("file://")?;
    // file://host/path: the path starts at the first slash
    let rest = &rest[rest.find('/')?..];
    let b = rest.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(n) = std::str::from_utf8(&b[i + 1..i + 3]).map_err(|_| ()).and_then(|h| u8::from_str_radix(h, 16).map_err(|_| ())) {
                out.push(n);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    use std::os::unix::ffi::OsStringExt;
    Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
}

/// /a b → file:///a%20b
pub fn path_to_uri(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::from("file://");
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

struct FileManager {
    tx: Sender<Msg>,
}

#[zbus::interface(name = "org.freedesktop.FileManager1")]
impl FileManager {
    fn show_folders(&self, uris: Vec<String>, _startup_id: String) {
        let _ = self.tx.send(Msg::Show(uris.iter().filter_map(|u| uri_to_path(u)).collect()));
    }

    fn show_items(&self, uris: Vec<String>, _startup_id: String) {
        let _ = self.tx.send(Msg::Show(uris.iter().filter_map(|u| uri_to_path(u)).collect()));
    }

    fn show_item_properties(&self, uris: Vec<String>, _startup_id: String) {
        if let Some(p) = uris.iter().find_map(|u| uri_to_path(u)) {
            let _ = self.tx.send(Msg::Props(p));
        }
    }
}

struct Chooser {
    tx: Sender<Msg>,
}

/// The options an open / save call may carry; others are left out.
/// (Typed: zvariant's `Value` path read `ay` options from the wrong offset.)
#[derive(zbus::zvariant::DeserializeDict, zbus::zvariant::Type, Default, Debug)]
#[zvariant(signature = "a{sv}")]
struct Options {
    accept_label: Option<String>,
    multiple: Option<bool>,
    directory: Option<bool>,
    filters: Option<Vec<(String, Vec<(u32, String)>)>>,
    current_filter: Option<(String, Vec<(u32, String)>)>,
    current_name: Option<String>,
    current_folder: Option<Vec<u8>>,
    current_file: Option<Vec<u8>>,
    /// SaveFiles: the names to save
    files: Option<Vec<Vec<u8>>>,
}

/// A NUL-terminated `ay` path.
fn bytes_path(b: &[u8]) -> Option<PathBuf> {
    let b: Vec<u8> = b.iter().copied().take_while(|c| *c != 0).collect();
    use std::os::unix::ffi::OsStringExt;
    (!b.is_empty()).then(|| PathBuf::from(std::ffi::OsString::from_vec(b)))
}

fn request(title: String, save: bool, o: &Options) -> PickRequest {
    tracing::debug!("FileChooser options: {o:?}");
    let label = |f: &(String, Vec<(u32, String)>)| (f.0.clone(), f.1.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>());
    let filters: Vec<_> = o.filters.iter().flatten().map(label).collect();
    let filter = o.current_filter.as_ref().map(label).and_then(|c| filters.iter().position(|f| *f == c)).unwrap_or(0);
    let file = o.current_file.as_deref().and_then(bytes_path);
    PickRequest {
        title,
        save,
        multiple: o.multiple.unwrap_or(false),
        directory: o.directory.unwrap_or(false),
        filters,
        filter,
        name: o
            .current_name
            .clone()
            .or_else(|| file.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default(),
        folder: o.current_folder.as_deref().and_then(bytes_path).or_else(|| file.as_ref().and_then(|f| f.parent()).map(Path::to_path_buf)),
        accept: o.accept_label.as_ref().map(|s| s.replace('_', "")),
    }
}

impl Chooser {
    async fn ask(&self, req: PickRequest) -> (u32, HashMap<String, OwnedValue>) {
        let slot = Arc::new(Mutex::new(Slot::default()));
        if self.tx.send(Msg::Pick(req, Reply(slot.clone()))).is_err() {
            return (2, HashMap::new());
        }
        match Wait(slot).await {
            Some(paths) if !paths.is_empty() => {
                let uris: Vec<String> = paths.iter().map(|p| path_to_uri(p)).collect();
                let mut out = HashMap::new();
                if let Ok(v) = OwnedValue::try_from(Value::from(uris)) {
                    out.insert("uris".to_string(), v);
                }
                (0, out)
            }
            _ => (1, HashMap::new()),
        }
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl Chooser {
    async fn open_file(
        &self,
        _handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        options: Options,
    ) -> (u32, HashMap<String, OwnedValue>) {
        self.ask(request(title, false, &options)).await
    }

    async fn save_file(
        &self,
        _handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        options: Options,
    ) -> (u32, HashMap<String, OwnedValue>) {
        self.ask(request(title, true, &options)).await
    }

    /// Several files into one folder: pick the folder, keep their names.
    async fn save_files(
        &self,
        _handle: OwnedObjectPath,
        _app_id: String,
        _parent_window: String,
        title: String,
        options: Options,
    ) -> (u32, HashMap<String, OwnedValue>) {
        let mut req = request(title, false, &options);
        req.directory = true;
        let names: Vec<PathBuf> = options.files.iter().flatten().filter_map(|b| bytes_path(b)).collect();
        let (code, out) = self.ask(req).await;
        let Some(dir) = out.get("uris").and_then(|v| match &**v {
            Value::Array(a) => a.iter().find_map(|u| if let Value::Str(s) = u { uri_to_path(s) } else { None }),
            _ => None,
        }) else {
            return (code, out);
        };
        let uris: Vec<String> = names.iter().map(|n| path_to_uri(&dir.join(n))).collect();
        let mut out = HashMap::new();
        if let Ok(v) = OwnedValue::try_from(Value::from(uris)) {
            out.insert("uris".to_string(), v);
        }
        (0, out)
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        4
    }
}

/// Serve both on the session bus. Each name is taken only when free.
pub fn start(tx: Sender<Msg>) -> Vec<zbus::blocking::Connection> {
    let mut conns = Vec::new();
    match zbus::blocking::connection::Builder::session().and_then(|b| b.serve_at(FM_PATH, FileManager { tx: tx.clone() })).and_then(|b| b.build()) {
        Ok(c) => {
            crate::notify::claim(&c, FM_NAME);
            conns.push(c);
        }
        Err(e) => tracing::warn!("{FM_NAME}: {e}"),
    }
    let (cast, shot, access) = crate::portal::interfaces(tx.clone());
    let gs_tx = tx.clone();
    let portal = zbus::blocking::connection::Builder::session()
        .and_then(|b| b.serve_at(PORTAL_PATH, Chooser { tx }))
        .and_then(|b| b.serve_at(PORTAL_PATH, cast))
        .and_then(|b| b.serve_at(PORTAL_PATH, shot))
        .and_then(|b| b.serve_at(PORTAL_PATH, access))
        .and_then(|b| b.serve_at(PORTAL_PATH, crate::portal2::Settings))
        .and_then(|b| b.serve_at(PORTAL_PATH, crate::portal2::GlobalShortcuts::new(gs_tx)))
        .and_then(|b| b.build());
    match portal {
        Ok(c) => {
            crate::notify::claim(&c, PORTAL_NAME);
            conns.push(c);
        }
        Err(e) => tracing::warn!("{PORTAL_NAME}: {e}"),
    }
    conns
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_round_trip() {
        let p = Path::new("/home/a b/çay%.txt");
        let u = path_to_uri(p);
        assert_eq!(u, "file:///home/a%20b/%C3%A7ay%25.txt");
        assert_eq!(uri_to_path(&u).unwrap(), p);
        assert_eq!(uri_to_path("file://localhost/tmp/x").unwrap(), Path::new("/tmp/x"));
        assert_eq!(uri_to_path("https://x/y"), None);
        assert_eq!(uri_to_path("file:///a%2"), Some(PathBuf::from("/a%2")));
    }

    #[test]
    fn filters_match() {
        assert!(pattern_matches("*.PNG", "a.png"));
        assert!(pattern_matches("photo-?.jpg", "photo-1.jpg"));
        assert!(!pattern_matches("*.png", "a.jpg"));
        assert!(pattern_matches("image/*", "x.webp"));
        assert!(!pattern_matches("image/png", "x.txt"));
        assert!(pattern_matches("application/x-whatever", "x.bin"));
        let mut r = PickRequest { filters: vec![("png".into(), vec!["*.png".into()])], ..Default::default() };
        assert!(!r.passes("a.txt"));
        r.filter = 5;
        assert!(r.passes("a.txt"));
    }

    #[test]
    fn cancel_on_drop() {
        let slot = Arc::new(Mutex::new(Slot::default()));
        drop(Reply(slot.clone()));
        assert_eq!(slot.lock().unwrap().value, Some(None));
        let slot = Arc::new(Mutex::new(Slot::default()));
        Reply(slot.clone()).send(vec![PathBuf::from("/x")]);
        assert_eq!(slot.lock().unwrap().value, Some(Some(vec![PathBuf::from("/x")])));
    }
}
