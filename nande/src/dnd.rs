//! Dragging files out of the file manager into apps: a drag that starts on
//! a row becomes a Wayland drag-and-drop offering `text/uri-list`. The panel
//! steps aside while it lasts, so the windows under it take the drop.

use std::path::PathBuf;

use smithay::input::pointer::GrabStartData;
use smithay::input::Seat;
use smithay::reexports::wayland_server::protocol::wl_data_device_manager::DndAction;
use smithay::utils::{Logical, Point, SERIAL_COUNTER};
use smithay::reexports::wayland_server::protocol::wl_data_source::WlDataSource;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::selection::data_device::{start_dnd, with_source_metadata, ClientDndGrabHandler, ServerDndGrabHandler, SourceMetadata};

use crate::state::Nan;

/// How far (px) the pointer moves with the button down before it is a drag.
const THRESHOLD: f64 = 10.0;

/// Bytes a path may hold in a URI: the unreserved set and '/'.
fn keep(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-._~/".contains(&b)
}

/// "file:///a%20b\r\n..." (RFC 2483), each path percent-encoded.
pub fn uri_list(paths: &[PathBuf]) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for p in paths {
        out.push_str("file://");
        for &b in p.as_os_str().as_bytes() {
            if keep(b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out.push_str("\r\n");
    }
    out
}

/// The paths of a uri-list's file:// lines, percent-decoded.
pub fn parse_uri_list(text: &str) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.strip_prefix("file://"))
        .map(|rest| {
            // "file://host/path": a host part (rare) is dropped
            let path = if rest.starts_with('/') { rest } else { rest.find('/').map_or("", |i| &rest[i..]) };
            let b = path.as_bytes();
            let mut out = Vec::with_capacity(b.len());
            let mut i = 0;
            while i < b.len() {
                if b[i] == b'%' && i + 2 < b.len() {
                    // bytes, not a str slice: what follows '%' may be any byte
                    let hex = |c: u8| (c as char).to_digit(16);
                    if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                        let v = (h * 16 + l) as u8;
                        out.push(v);
                        i += 3;
                        continue;
                    }
                }
                out.push(b[i]);
                i += 1;
            }
            PathBuf::from(std::ffi::OsString::from_vec(out))
        })
        .filter(|p| p.is_absolute())
        .collect()
}

/// A drag under way: what it carries and the panel set aside for it.
pub struct FileDrag {
    pub paths: Vec<PathBuf>,
    pub parked: Option<crate::files::Files>,
    pub dropped: bool,
}

impl Nan {
    /// The pointer moved: a press on a file manager row that went far
    /// enough starts the drag.
    pub fn files_drag_motion(&mut self, pos: Point<f64, Logical>) {
        let Some((start, _)) = &self.files_press else { return };
        let d = pos - *start;
        if (d.x * d.x + d.y * d.y).sqrt() < THRESHOLD {
            return;
        }
        let Some((start, paths)) = self.files_press.take() else { return };
        if paths.is_empty() {
            return;
        }
        let parked = self.files.take();
        self.file_drag = Some(FileDrag { paths, parked, dropped: false });
        let seat = self.seat.clone();
        let dh = self.display_handle.clone();
        let metadata = SourceMetadata {
            mime_types: vec!["text/uri-list".into(), "text/plain;charset=utf-8".into(), "text/plain".into()],
            dnd_action: DndAction::Copy | DndAction::Move,
        };
        let grab = GrabStartData { focus: None, button: 0x110, location: start };
        start_dnd(&dh, &seat, self, SERIAL_COUNTER.next_serial(), Some(grab), None, metadata);
    }

    /// What the drag label near the pointer says.
    pub fn drag_label(&self) -> Option<String> {
        let d = self.file_drag.as_ref().filter(|d| !d.dropped)?;
        let first = d.paths.first()?.file_name()?.to_string_lossy().into_owned();
        Some(match d.paths.len() {
            1 => first,
            n => crate::i18n::tf("{} and {} more", &[&first, &(n - 1).to_string()]),
        })
    }

    fn end_file_drag(&mut self, restore: bool) {
        if let Some(mut d) = self.file_drag.take() {
            if restore {
                if let Some(mut f) = d.parked.take() {
                    f.reload();
                    self.files = Some(f);
                }
            }
        }
    }
}

impl ClientDndGrabHandler for Nan {
    /// An app started a drag: with the file manager open, ask for its file
    /// list at once, so a drop on the panel (which is no surface) can copy.
    fn started(&mut self, source: Option<WlDataSource>, _icon: Option<WlSurface>, _seat: Seat<Self>) {
        self.app_drag = None;
        self.toplevel_drag_started(source.as_ref());
        let Some(src) = source.filter(|_| self.files.is_some()) else { return };
        let uris = with_source_metadata(&src, |m| m.mime_types.iter().any(|t| t == "text/uri-list")).unwrap_or(false);
        if !uris {
            return;
        }
        let Ok((read, write)) = smithay::reexports::rustix::pipe::pipe() else { return };
        src.send("text/uri-list".into(), std::os::fd::AsFd::as_fd(&write));
        drop(write);
        let slot: std::sync::Arc<std::sync::Mutex<Option<String>>> = Default::default();
        self.app_drag = Some(slot.clone());
        std::thread::spawn(move || {
            use std::io::Read;
            let mut text = String::new();
            let mut f = std::fs::File::from(read);
            if f.by_ref().take(1 << 20).read_to_string(&mut text).is_ok() {
                *slot.lock().unwrap() = Some(text);
            }
        });
    }

    fn dropped(&mut self, target: Option<WlSurface>, _validated: bool, _seat: Seat<Self>) {
        self.toplevel_drag_ended();
        let Some(slot) = self.app_drag.take() else { return };
        if target.is_some() || !self.over_files_panel(self.pointer_loc) {
            return;
        }
        // the app answers on its own time: wait a moment for the list
        let mut text = None;
        for _ in 0..50 {
            if let Some(t) = slot.lock().unwrap().take() {
                text = Some(t);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let paths = text.map(|t| parse_uri_list(&t)).unwrap_or_default();
        self.files_drop(paths);
    }
}

impl ServerDndGrabHandler for Nan {
    fn send(&mut self, mime_type: String, fd: std::os::fd::OwnedFd, _seat: Seat<Self>) {
        let Some(d) = &self.file_drag else { return };
        let text = if mime_type == "text/uri-list" {
            uri_list(&d.paths)
        } else {
            d.paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n")
        };
        // a thread: the app may read slowly
        std::thread::spawn(move || {
            use std::io::Write;
            let mut f = std::fs::File::from(fd);
            let _ = f.write_all(text.as_bytes());
        });
    }

    fn dropped(&mut self, _seat: Seat<Self>) {
        // the app asks for the data after the drop: keep it until finished
        if let Some(d) = self.file_drag.as_mut() {
            d.dropped = true;
        }
    }

    fn cancelled(&mut self, _seat: Seat<Self>) {
        // dropped on nothing: the file manager comes back as it was
        self.end_file_drag(true);
    }

    fn finished(&mut self, _seat: Seat<Self>) {
        self.end_file_drag(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_lists_parse() {
        let paths = parse_uri_list("# comment\r\nfile:///home/ali/a%20b.txt\r\nhttps://x.org/y\r\nfile://host/tmp/%C3%A7%231\r\n");
        assert_eq!(paths, [PathBuf::from("/home/ali/a b.txt"), PathBuf::from("/tmp/ç#1")]);
        // round trip
        let list = uri_list(&paths);
        assert_eq!(parse_uri_list(&list), paths);
    }

    #[test]
    fn uris_are_escaped() {
        let list = uri_list(&[PathBuf::from("/home/ali/a b.txt"), PathBuf::from("/tmp/ç#1")]);
        assert_eq!(list, "file:///home/ali/a%20b.txt\r\nfile:///tmp/%C3%A7%231\r\n");
    }
}
