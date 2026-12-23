//! Notification center (history, do-not-disturb, actions) and clipboard history.

use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::sync::Arc;

use smithay::{
    input::{keyboard::Keysym, Seat},
    wayland::selection::data_device::{request_data_device_client_selection, set_data_device_selection},
};

use crate::notify::{self, Reason};
use crate::state::Nan;

pub const HISTORY: usize = 50;

/// A row of the notification center.
#[derive(Clone, Debug, PartialEq)]
pub enum CenterRow {
    /// app, how many, opened up
    Group(String, usize, bool),
    /// a notification; true when it sits inside an opened group
    Item(u32, bool),
}

/// Is `now` within the quiet hours from..to ("22:00".."07:00" wraps midnight)?
pub fn in_quiet_hours(from: Option<&str>, to: Option<&str>, now: chrono::NaiveTime) -> bool {
    let parse = |s: Option<&str>| s.and_then(|s| chrono::NaiveTime::parse_from_str(s.trim(), "%H:%M").ok());
    let (Some(a), Some(b)) = (parse(from), parse(to)) else { return false };
    if a <= b {
        now >= a && now < b
    } else {
        now >= a || now < b
    }
}
const CLIPS: usize = 30;
/// Bigger copies are not kept in the history.
const CLIP_MAX: usize = 64 * 1024;

const TEXT_MIMES: [&str; 4] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"];

impl Nan {
    // ── notifications ──

    pub fn toggle_notification_center(&mut self) {
        self.center = match self.center {
            Some(_) => None,
            None => Some(0),
        };
    }

    /// Do not disturb: switched on, or the clock is in the quiet hours.
    pub fn quiet(&self) -> bool {
        self.dnd || in_quiet_hours(self.config.general.dnd_from.as_deref(), self.config.general.dnd_to.as_deref(), crate::clock::now().time())
    }

    /// The center's rows, newest first: an app with several notifications
    /// is one group row, opened up to its notifications when chosen.
    pub fn center_rows(&self) -> Vec<CenterRow> {
        let mut rows = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for n in self.history.iter().rev() {
            let app = n.app.to_lowercase();
            if seen.contains(&app) {
                continue;
            }
            seen.push(app.clone());
            let ids: Vec<u32> = self.history.iter().rev().filter(|x| x.app.to_lowercase() == app).map(|x| x.id).collect();
            if ids.len() == 1 {
                rows.push(CenterRow::Item(ids[0], false));
                continue;
            }
            let open = self.center_open.contains(&app);
            rows.push(CenterRow::Group(app, ids.len(), open));
            if open {
                rows.extend(ids.into_iter().map(|id| CenterRow::Item(id, true)));
            }
        }
        rows
    }

    pub fn center_key(&mut self, sym: Keysym) {
        let Some(sel) = self.center else { return };
        let rows = self.center_rows();
        let n = rows.len();
        let sel = sel.min(n.saturating_sub(1));
        match sym {
            Keysym::Escape | Keysym::q => self.center = None,
            Keysym::Up | Keysym::k => self.center = Some(sel.saturating_sub(1)),
            Keysym::Down | Keysym::j => self.center = Some((sel + 1).min(n.saturating_sub(1))),
            Keysym::Return | Keysym::KP_Enter => match rows.get(sel) {
                Some(CenterRow::Group(app, _, open)) => {
                    if *open {
                        self.center_open.retain(|a| a != app);
                    } else {
                        self.center_open.push(app.clone());
                    }
                }
                Some(CenterRow::Item(id, _)) => {
                    let id = *id;
                    self.center = None;
                    self.invoke_notification(id);
                }
                None => {}
            },
            Keysym::x | Keysym::Delete => {
                // a group row deletes all of that app's
                let ids: Vec<u32> = match rows.get(sel) {
                    Some(CenterRow::Group(app, ..)) => self.history.iter().filter(|x| x.app.to_lowercase() == *app).map(|x| x.id).collect(),
                    Some(CenterRow::Item(id, _)) => vec![*id],
                    None => Vec::new(),
                };
                self.history.retain(|x| !ids.contains(&x.id));
                for id in ids {
                    self.drop_notification(id, Reason::Dismissed);
                }
                let left = self.center_rows().len();
                self.center = Some(sel.min(left.saturating_sub(1)));
            }
            Keysym::c => {
                let ids: Vec<u32> = self.notifications.iter().map(|x| x.id).collect();
                for id in ids {
                    self.drop_notification(id, Reason::Dismissed);
                }
                self.history.clear();
                self.center = Some(0);
            }
            Keysym::d => self.dnd = !self.dnd,
            // 1..9: the selected notification's buttons, as a click on them
            s if (Keysym::_1.raw()..=Keysym::_9.raw()).contains(&s.raw()) => {
                let k = (s.raw() - Keysym::_1.raw()) as usize;
                let Some(CenterRow::Item(id, _)) = rows.get(sel) else { return };
                let Some(n) = self.history.iter().find(|x| x.id == *id).cloned() else { return };
                let Some((key, _)) = n.actions.get(k).cloned() else { return };
                self.center = None;
                self.notification_action(&n, &key);
            }
            _ => {}
        }
    }

    // ── replies (inline-reply) ──

    /// Start writing a reply to notification `id`.
    pub fn begin_reply(&mut self, id: u32) {
        self.reply = Some((id, String::new()));
    }

    /// A key while writing a reply: enter sends it, esc gives up.
    pub fn reply_key(&mut self, sym: Keysym, ch: Option<char>) {
        let Some((id, text)) = self.reply.as_mut() else { return };
        match sym {
            Keysym::Escape => self.reply = None,
            Keysym::Return | Keysym::KP_Enter => {
                let (id, text) = (*id, std::mem::take(text));
                self.reply = None;
                if !text.trim().is_empty() {
                    if let Some(conn) = &self.notify_conn {
                        notify::emit_replied(conn, id, &text);
                    }
                }
                self.drop_notification(id, Reason::Dismissed);
            }
            Keysym::BackSpace => {
                text.pop();
            }
            _ => {
                if let Some(c) = ch.filter(|c| !c.is_control()) {
                    text.push(c);
                }
            }
        }
    }

    /// Run one of a notification's actions (a toast button, or 1..9 in the
    /// notification center), then it goes.
    pub fn notification_action(&mut self, n: &crate::notify::Notification, key: &str) {
        if n.app == "nande" {
            self.own_toast_action(key);
        } else if let Some(conn) = &self.notify_conn {
            notify::emit_action(conn, n.id, key);
        }
        self.drop_notification(n.id, Reason::Dismissed);
    }

    /// Click / enter on a notification: its default action, then the app comes forward.
    pub fn invoke_notification(&mut self, id: u32) {
        let n = self.history.iter().chain(self.notifications.iter()).find(|x| x.id == id).cloned();
        let Some(n) = n else { return };
        let key = n
            .actions
            .iter()
            .find(|a| a.0 == "default")
            .or_else(|| n.actions.first())
            .map(|a| a.0.clone());
        // NaNDE's own toasts have no D-Bus client to tell
        if let (Some(key), Some(conn), false) = (key, &self.notify_conn, n.app == "nande") {
            notify::emit_action(conn, id, &key);
        }
        self.drop_notification(id, Reason::Dismissed);
        // bring the app's window forward
        let wanted: Vec<String> = [n.desktop_entry.clone(), Some(n.app.clone())]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_lowercase())
            .collect();
        let hit = self.workspaces.iter().enumerate().find_map(|(wi, ws)| {
            ws.windows.iter().find_map(|w| {
                let app = crate::state::window_app_id(w).to_lowercase();
                (!app.is_empty() && wanted.iter().any(|x| app.contains(x.as_str()) || x.contains(app.as_str())))
                    .then(|| (wi, w.clone()))
            })
        });
        if let Some((wi, w)) = hit {
            match self.screens.iter().position(|s| s.workspace == wi) {
                Some(si) => self.active = si,
                None => self.view(wi),
            }
            let ws = &mut self.workspaces[wi];
            if let Some(i) = ws.windows.iter().position(|x| *x == w) {
                ws.focus = i;
            }
            self.relayout();
        }
    }

    /// A press on a toast. Returns true if one was hit.
    pub fn toast_click(&mut self) -> bool {
        let pos = self.pointer_loc;
        let Some(si) = self.screen_at(pos) else { return false };
        let local = pos - self.screens[si].origin.to_f64();
        let (cx, cy) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        // an action button: that action, then the toast goes
        let button = self
            .toast_buttons
            .borrow()
            .iter()
            .find(|(s, r, ..)| *s == si && cx >= r.x && cx < r.x + r.w && cy == r.y)
            .map(|b| (b.2, b.3.clone()));
        if let Some((id, key)) = button {
            let ours = self.notifications.iter().any(|n| n.id == id && n.app == "nande");
            // a reply button opens the reply field instead
            if key == "inline-reply" {
                self.begin_reply(id);
                return true;
            }
            if ours {
                self.own_toast_action(&key);
            } else if let Some(conn) = &self.notify_conn {
                notify::emit_action(conn, id, &key);
            }
            self.drop_notification(id, Reason::Dismissed);
            return true;
        }
        let hit = self
            .toast_hits
            .borrow()
            .iter()
            .find(|(s, r, _)| *s == si && cx >= r.x && cx < r.x + r.w && cy >= r.y && cy < r.y + r.h)
            .map(|h| h.2);
        match hit {
            Some(id) => {
                self.invoke_notification(id);
                true
            }
            None => false,
        }
    }

    /// A button on one of NaNDE's own toasts.
    fn own_toast_action(&mut self, key: &str) {
        if let Some(path) = key.strip_prefix("edit:") {
            self.open_editor(Some(std::path::PathBuf::from(path)));
        } else if let Some(path) = key.strip_prefix("annotate:") {
            self.annotate_image(std::path::Path::new(path));
        } else if let Some(path) = key.strip_prefix("open:") {
            if crate::imageview::is_image(std::path::Path::new(path)) {
                self.open_image(std::path::Path::new(path));
            } else {
                self.spawn(&["xdg-open".into(), path.into()]);
            }
        } else if let Some(path) = key.strip_prefix("files:") {
            self.files = Some(crate::files::Files::showing(std::path::Path::new(path)));
        }
    }

    // ── clipboard ──

    pub fn toggle_clipboard(&mut self) {
        self.clip_panel = match self.clip_panel {
            Some(_) => None,
            None => Some(0),
        };
    }

    pub fn clip_key(&mut self, sym: Keysym) {
        let Some(sel) = self.clip_panel else { return };
        let n = self.clips.len();
        match sym {
            Keysym::Escape | Keysym::q => self.clip_panel = None,
            Keysym::Up | Keysym::k => self.clip_panel = Some(sel.saturating_sub(1)),
            Keysym::Down | Keysym::j => self.clip_panel = Some((sel + 1).min(n.saturating_sub(1))),
            Keysym::Return | Keysym::KP_Enter => {
                if n > 0 {
                    let text = self.clips.remove(n - 1 - sel.min(n - 1));
                    self.clip_panel = None;
                    self.set_clipboard(text);
                }
            }
            Keysym::x | Keysym::Delete => {
                if n > 0 {
                    self.clips.remove(n - 1 - sel.min(n - 1));
                    self.clip_panel = Some(sel.min(self.clips.len().saturating_sub(1)));
                }
            }
            Keysym::c => {
                self.clips.clear();
                self.clip_panel = Some(0);
            }
            _ => {}
        }
    }

    /// Put `text` on the clipboard (served by NaNDE) and at the top of the history.
    pub fn set_clipboard(&mut self, text: String) {
        self.remember_clip(text.clone());
        let mimes = TEXT_MIMES.iter().map(|s| s.to_string()).collect();
        set_data_device_selection(&self.display_handle, &self.seat, mimes, Arc::new(text));
    }

    pub fn remember_clip(&mut self, text: String) {
        if text.trim().is_empty() || text.len() > CLIP_MAX {
            return;
        }
        self.clips.retain(|c| *c != text);
        self.clips.push(text);
        if self.clips.len() > CLIPS {
            self.clips.remove(0);
        }
    }

    /// A client set the clipboard: read its text for the history.
    pub fn capture_selection(&mut self, mimes: Vec<String>, _seat: &Seat<Nan>) {
        // password managers mark secrets; never keep those
        if mimes.iter().any(|m| m == "x-kde-passwordManagerHint") {
            return;
        }
        tracing::debug!("new selection: {mimes:?}");
        let Some(mime) = TEXT_MIMES.iter().find(|t| mimes.iter().any(|m| m == *t)) else { return };
        // smithay records the new selection after this handler returns: read it a moment later
        let mime = mime.to_string();
        self.loop_handle.insert_idle(move |state| state.read_clipboard(mime));
    }

    fn read_clipboard(&mut self, mime: String) {
        let seat = self.seat.clone();
        let seat = &seat;
        let Some(tx) = self.clip_tx.clone() else { return };
        let Ok((read, write)) = std::io::pipe() else { return };
        if let Err(e) = request_data_device_client_selection(seat, mime, OwnedFd::from(write)) {
            tracing::debug!("clipboard read: {e:?}");
            return;
        }
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut r = read.take(CLIP_MAX as u64 + 1);
            if r.read_to_end(&mut buf).is_ok() && buf.len() <= CLIP_MAX {
                if let Ok(s) = String::from_utf8(buf) {
                    let _ = tx.send(s);
                }
            }
        });
    }
}

/// Write our clipboard text to a client (on a thread: the reader may be slow).
pub fn serve(text: Arc<String>, fd: OwnedFd) {
    std::thread::spawn(move || {
        let mut f = std::fs::File::from(fd);
        let _ = f.write_all(text.as_bytes());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_hours_wrap_midnight() {
        let at = |s: &str| chrono::NaiveTime::parse_from_str(s, "%H:%M").unwrap();
        assert!(in_quiet_hours(Some("22:00"), Some("07:00"), at("23:30")));
        assert!(in_quiet_hours(Some("22:00"), Some("07:00"), at("06:59")));
        assert!(!in_quiet_hours(Some("22:00"), Some("07:00"), at("07:00")));
        assert!(!in_quiet_hours(Some("22:00"), Some("07:00"), at("12:00")));
        assert!(in_quiet_hours(Some("13:00"), Some("14:00"), at("13:30")));
        assert!(!in_quiet_hours(Some("13:00"), None, at("13:30")));
        assert!(!in_quiet_hours(Some("bad"), Some("14:00"), at("13:30")));
    }
}
