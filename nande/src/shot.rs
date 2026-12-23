//! Screenshots: whole screen, a dragged region, or the focused window.
//! Saved as PNG under the screenshot folder and copied to the clipboard.

use smithay::utils::{Logical, Physical, Point, Rectangle};

use crate::capture::{Capture, Target};
use crate::state::Nan;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Screen,
    Region,
    Window,
}

/// Region selection in progress.
pub struct Select {
    pub screen: usize,
    pub start: Option<Point<f64, Logical>>,
    /// choosing what to record, not a screenshot
    pub record: bool,
}

impl Nan {
    pub fn screenshot(&mut self, kind: Kind) {
        let si = self.active;
        let Some(s) = self.screens.get(si) else { return };
        let full = Rectangle::<i32, Physical>::from_size(s.size.into());
        match kind {
            Kind::Screen => self.queue_shot(si, full),
            Kind::Window => {
                let area = s.tiles.iter().find(|t| t.focused).map(|t| t.area);
                match area {
                    Some(a) => {
                        let local = Rectangle::<i32, Physical>::new(
                            (a.loc.x - s.origin.x, a.loc.y - s.origin.y).into(),
                            (a.size.w, a.size.h).into(),
                        );
                        self.queue_shot(si, local.intersection(full).unwrap_or(full));
                    }
                    None => self.queue_shot(si, full),
                }
            }
            Kind::Region => {
                self.shot_select = Some(Select { screen: si, start: None, record: false });
            }
        }
    }

    fn queue_shot(&mut self, si: usize, region: Rectangle<i32, Physical>) {
        if region.size.w < 2 || region.size.h < 2 {
            return;
        }
        let output = self.screens[si].output.clone();
        // captures are in physical pixels: a scaled screen saves at full resolution
        let region = self.screens[si].to_phys(region);
        self.captures.queue.push(Capture { output, region, target: Target::Save });
    }

    /// Pointer button during region selection. Returns true when handled.
    pub fn shot_button(&mut self, pressed: bool) -> bool {
        let Some(sel) = self.shot_select.as_mut() else { return false };
        if pressed {
            sel.start = Some(self.pointer_loc);
            return true;
        }
        let (si, start, record) = (sel.screen, sel.start, sel.record);
        self.shot_select = None;
        let Some(start) = start else { return true };
        let s = &self.screens[si];
        let o = s.origin.to_f64();
        let (a, b) = (start - o, self.pointer_loc - o);
        let (x0, y0) = (a.x.min(b.x).max(0.0) as i32, a.y.min(b.y).max(0.0) as i32);
        let (x1, y1) = (a.x.max(b.x).min(s.size.0 as f64) as i32, a.y.max(b.y).min(s.size.1 as f64) as i32);
        // a click without dragging takes the whole screen
        let region = if x1 - x0 < 4 || y1 - y0 < 4 {
            Rectangle::from_size(s.size.into())
        } else {
            Rectangle::<i32, Physical>::new((x0, y0).into(), (x1 - x0, y1 - y0).into())
        };
        if record {
            self.record_area(si, Some(region));
            return true;
        }
        self.queue_shot(si, region);
        true
    }

    pub fn shot_key(&mut self, sym: smithay::input::keyboard::Keysym) {
        use smithay::input::keyboard::Keysym;
        match sym {
            Keysym::Escape => self.shot_select = None,
            // from the keyboard: arrows move the pointer, space marks one
            // corner and then the other
            Keysym::Left | Keysym::Right | Keysym::Up | Keysym::Down => self.nudge_pointer(sym, 10.0),
            Keysym::space => {
                let started = self.shot_select.as_ref().is_some_and(|s| s.start.is_some());
                self.shot_button(!started);
            }
            Keysym::Return | Keysym::KP_Enter if self.shot_select.as_ref().is_some_and(|s| s.start.is_some()) => {
                self.shot_button(false);
            }
            Keysym::Return | Keysym::KP_Enter => {
                if let Some(sel) = self.shot_select.take() {
                    if sel.record {
                        self.record_area(sel.screen, None);
                        return;
                    }
                    let full = Rectangle::from_size(self.screens[sel.screen].size.into());
                    self.queue_shot(sel.screen, full);
                }
            }
            Keysym::w => {
                self.shot_select = None;
                self.screenshot(Kind::Window);
            }
            _ => {}
        }
    }

    /// Move the pointer by `step` pixels with an arrow key.
    pub fn nudge_pointer(&mut self, sym: smithay::input::keyboard::Keysym, step: f64) {
        use smithay::input::keyboard::Keysym;
        let (dx, dy) = match sym {
            Keysym::Left => (-step, 0.0),
            Keysym::Right => (step, 0.0),
            Keysym::Up => (0.0, -step),
            Keysym::Down => (0.0, step),
            _ => return,
        };
        let p = self.pointer_loc + smithay::utils::Point::from((dx, dy));
        let t = self.start_time.elapsed().as_millis() as u32;
        self.pointer_to(p, t);
    }

    /// A key while picking a color: arrows move a pixel (page keys ten),
    /// enter or space picks under the pointer.
    pub fn pick_key(&mut self, sym: smithay::input::keyboard::Keysym) {
        use smithay::input::keyboard::Keysym;
        match sym {
            Keysym::Return | Keysym::KP_Enter | Keysym::space => self.pick_click(),
            Keysym::Left | Keysym::Right | Keysym::Up | Keysym::Down => self.nudge_pointer(sym, 1.0),
            Keysym::Page_Up => self.nudge_pointer(Keysym::Up, 10.0),
            Keysym::Page_Down => self.nudge_pointer(Keysym::Down, 10.0),
            Keysym::Home => self.nudge_pointer(Keysym::Left, 10.0),
            Keysym::End => self.nudge_pointer(Keysym::Right, 10.0),
            _ => {}
        }
    }

    pub fn captures_pending_pick(&self) -> bool {
        self.captures.queue.iter().any(|c| matches!(c.target, Target::Pick))
    }

    pub fn color_picker(&mut self) {
        self.color_pick = !self.color_pick;
        if !self.color_pick {
            // a waiting PickColor is cancelled
            self.portal.color = None;
        }
    }

    /// The click while picking a color: read the pixel under the pointer.
    pub fn pick_click(&mut self) {
        self.color_pick = false;
        let p = self.pointer_loc;
        let si = self.screen_at(p).unwrap_or(self.active);
        let Some(s) = self.screens.get(si) else { return };
        let local = p - s.origin.to_f64();
        let (x, y) = ((local.x as i32).clamp(0, s.size.0 - 1), (local.y as i32).clamp(0, s.size.1 - 1));
        let output = s.output.clone();
        let at = self.screens[si].to_phys(Rectangle::new((x, y).into(), (1, 1).into()));
        let region = Rectangle::new(at.loc, (1, 1).into());
        self.captures.queue.push(Capture { output, region, target: Target::Pick });
    }

    /// Selection rectangle in cells, for the overlay.
    pub fn shot_rect_cells(&self, si: usize) -> Option<crate::grid::CellRect> {
        let sel = self.shot_select.as_ref().filter(|s| s.screen == si)?;
        let start = sel.start?;
        let o = self.screens[si].origin.to_f64();
        let (a, b) = (start - o, self.pointer_loc - o);
        let (cw, ch) = (self.cell_w as f64, self.cell_h as f64);
        let x0 = (a.x.min(b.x) / cw).floor() as i32;
        let y0 = (a.y.min(b.y) / ch).floor() as i32;
        let x1 = (a.x.max(b.x) / cw).ceil() as i32;
        let y1 = (a.y.max(b.y) / ch).ceil() as i32;
        Some(crate::grid::CellRect::new(x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)))
    }
}

/// The picked pixel (B,G,R,A): copy "#rrggbb" and say so.
pub fn picked(state: &mut Nan, bgra: &[u8]) {
    let [b, g, r, ..] = bgra else { return };
    if crate::portal::color_picked(state, *r, *g, *b) {
        return;
    }
    let hex = format!("#{r:02x}{g:02x}{b:02x}");
    if let Ok(mut c) = std::process::Command::new("wl-copy").arg(&hex).spawn() {
        std::thread::spawn(move || {
            let _ = c.wait();
        });
    }
    state.toast("color", &format!("{hex}   rgb({r}, {g}, {b})\ncopied to the clipboard"), false);
}

/// Encode and write on a worker thread, then copy to the clipboard.
pub fn save(state: &mut Nan, bgra: Vec<u8>, w: i32, h: i32) {
    let dir = state.config.screenshot_dir();
    let name = chrono::Local::now().format("Screenshot_%Y-%m-%d_%H-%M-%S.png").to_string();
    let path = dir.join(&name);
    let p = path.to_string_lossy().into_owned();
    state.toast_with(
        "screenshot",
        &format!("{name}\ncopied to the clipboard"),
        false,
        vec![(format!("annotate:{p}"), "edit".into()), (format!("open:{p}"), "open".into()), (format!("files:{p}"), "show in files".into())],
    );
    std::thread::spawn(move || {
        let mut rgba = bgra;
        for px in rgba.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        let result = std::fs::create_dir_all(&dir)
            .map_err(|e| e.to_string())
            .and_then(|_| image::save_buffer(&path, &rgba, w as u32, h as u32, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string()));
        match result {
            Ok(()) => {
                tracing::info!("screenshot {}", path.display());
                let copy = std::fs::File::open(&path).ok().and_then(|f| {
                    std::process::Command::new("wl-copy").args(["--type", "image/png"]).stdin(f).spawn().ok()
                });
                if let Some(mut c) = copy {
                    let _ = c.wait();
                }
            }
            Err(e) => tracing::warn!("screenshot {}: {e}", path.display()),
        }
    });
}
