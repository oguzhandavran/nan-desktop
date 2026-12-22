//! One slot for the smaller built-in tools (the disk tool, the archive
//! browser, the font viewer): each is an `App`, drawn as a centered panel
//! that takes the keyboard while it is open. Only one shows at a time, so
//! they share the wiring (keys, clicks, the wheel, `nande msg`, the panic
//! guard) instead of each adding its own.

use smithay::input::keyboard::Keysym;

use crate::grid::{CellRect, Grid};
use crate::state::Nan;

pub trait App {
    /// Draw the panel on the overlay grid.
    fn draw(&self, g: &mut Grid);
    /// A key; false closes the app.
    fn key(&mut self, sym: Keysym, ch: Option<char>) -> bool;
    /// A left click on cell (col, row); false when it fell outside the panel.
    fn click(&mut self, col: i32, row: i32) -> bool {
        let _ = (col, row);
        true
    }
    /// One wheel step, down or up.
    fn wheel(&mut self, down: bool) {
        let _ = down;
    }
    /// Called four times a second: pick up work done on threads.
    fn tick(&mut self) {}
}

/// Open the app named by a `nande msg` / bind argument: "disks",
/// "archive <path>", "font <path>".
pub fn open(spec: &str) -> Result<Box<dyn App>, String> {
    let (name, arg) = spec.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((spec, ""));
    let path = || -> Result<std::path::PathBuf, String> {
        if arg.is_empty() {
            return Err(crate::i18n::tf("{} needs a file", &[name]));
        }
        Ok(std::path::PathBuf::from(arg))
    };
    match name {
        "disks" => Ok(Box::new(crate::disktool::DiskTool::open())),
        "archive" => Ok(Box::new(crate::archive::Archive::open(path()?)?)),
        "font" => Ok(Box::new(crate::fontview::FontView::open(path()?)?)),
        _ => Err(format!("unknown app '{name}'")),
    }
}

/// Whether (col, row) is inside `r`.
pub fn inside(r: &CellRect, col: i32, row: i32) -> bool {
    col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h
}

impl Nan {
    pub fn open_app(&mut self, spec: &str) {
        match open(spec) {
            Ok(a) => self.app = Some(a),
            Err(e) => self.toast(&e, "", true),
        }
    }

    pub fn app_key(&mut self, sym: Keysym, ch: Option<char>) {
        if let Some(a) = self.app.as_mut() {
            if !a.key(sym, ch) {
                self.app = None;
            }
        }
    }

    pub fn app_click(&mut self, button: u32) -> bool {
        if self.app.is_none() {
            return false;
        }
        const LEFT: u32 = 0x110;
        let Some(s) = self.screens.get(self.active) else { return false };
        let local = self.pointer_loc - s.origin.to_f64();
        let (col, row) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        let a = self.app.as_mut().unwrap();
        let inside = if button == LEFT { a.click(col, row) } else { true };
        if !inside {
            self.app = None;
        }
        true
    }

    pub fn app_wheel(&mut self, amount: f64) -> bool {
        let Some(a) = self.app.as_mut() else { return false };
        self.app_wheel_acc += amount;
        while self.app_wheel_acc.abs() >= 15.0 {
            let down = self.app_wheel_acc > 0.0;
            self.app_wheel_acc -= 15.0_f64.copysign(self.app_wheel_acc);
            a.wheel(down);
        }
        true
    }

    pub fn app_tick(&mut self) {
        if let Some(a) = self.app.as_mut() {
            a.tick();
        }
    }
}
