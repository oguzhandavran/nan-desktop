//! Panels that drop down from a bar item: the media player and the Claude
//! quota. Drawn by overlay.rs; keys and clicks land here.

use smithay::input::keyboard::Keysym;

use crate::mpris::Cmd;
use crate::state::Nan;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drop {
    Media,
    Claude,
}

/// Clickable things inside a dropdown, recorded while drawing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Prev,
    PlayPause,
    Next,
    /// The progress bar; the click column picks the position.
    Seek,
    Player,
}

impl Nan {
    /// A bar item was clicked: open its dropdown, or close it if it is open.
    pub fn toggle_drop(&mut self, d: Drop, col: i32) {
        if self.drop == Some(d) {
            self.drop = None;
        } else {
            self.tray_menu = None;
            self.drop = Some(d);
            self.drop_x = col;
        }
    }

    pub fn media(&self, c: Cmd) {
        self.mpris.lock().unwrap().send(c);
    }

    pub fn drop_key(&mut self, sym: Keysym) {
        if sym == Keysym::Escape || sym == Keysym::q {
            self.drop = None;
            return;
        }
        if self.drop != Some(Drop::Media) {
            return;
        }
        match sym {
            Keysym::space | Keysym::p | Keysym::Return => self.media(Cmd::PlayPause),
            Keysym::n | Keysym::l | Keysym::period => self.media(Cmd::Next),
            Keysym::b | Keysym::h | Keysym::comma => self.media(Cmd::Prev),
            Keysym::Right => self.media(Cmd::Seek(5_000_000)),
            Keysym::Left => self.media(Cmd::Seek(-5_000_000)),
            Keysym::plus | Keysym::equal | Keysym::k | Keysym::Up => self.media(Cmd::Volume(0.05)),
            Keysym::minus | Keysym::j | Keysym::Down => self.media(Cmd::Volume(-0.05)),
            Keysym::Tab => self.mpris.lock().unwrap().cycle(),
            _ => {}
        }
    }

    /// A press while a dropdown is open. Outside it closes the dropdown
    /// (presses on the bar still go on to the bar).
    pub fn drop_click(&mut self) -> bool {
        if self.drop.is_none() {
            return false;
        }
        let Some((si, r)) = self.drop_rect.get() else { return false };
        let s = &self.screens[si];
        let local = self.pointer_loc - s.origin.to_f64();
        let col = (local.x / self.cell_w as f64) as i32;
        let row = (local.y / self.cell_h as f64) as i32;
        if !(col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h) {
            self.drop = None;
            return row > 0;
        }
        let hit = self.drop_hits.borrow().iter().find(|h| h.2 == row && col >= h.0 && col < h.1).copied();
        match hit.map(|h| (h.3, h.0, h.1)) {
            Some((Hit::Prev, ..)) => self.media(Cmd::Prev),
            Some((Hit::PlayPause, ..)) => self.media(Cmd::PlayPause),
            Some((Hit::Next, ..)) => self.media(Cmd::Next),
            Some((Hit::Player, ..)) => self.mpris.lock().unwrap().cycle(),
            Some((Hit::Seek, x0, x1)) => {
                let len = self.mpris.lock().unwrap().current().map(|p| p.length_us).unwrap_or(0);
                if len > 0 {
                    let frac = (col - x0) as f64 / (x1 - x0 - 1).max(1) as f64;
                    self.media(Cmd::SetPosition((frac.clamp(0.0, 1.0) * len as f64) as i64));
                }
            }
            None => {}
        }
        true
    }

    /// Re-read the Claude status file when it changes (once a second).
    pub fn claude_tick(&mut self) {
        let m = crate::claude::mtime();
        if m != self.claude_mtime {
            self.claude_mtime = m;
            self.claude = crate::claude::read();
        }
    }
}
