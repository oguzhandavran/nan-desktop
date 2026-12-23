//! On-screen keyboard (mod+ctrl+k, `nande msg osk`, or the bar's ⌨ button):
//! a keyboard drawn along the bottom of the screen for touch screens. Windows
//! make room for it. A tap sends the key through the same path as a real
//! keyboard, so the compositor's panels and shortcuts see it too. Shift, ctrl
//! and alt latch for the next key; a second tap on shift locks it. Keys show
//! what the active keyboard layout types (ç ş ğ on a Turkish one), read from
//! xkb for that layout.

use smithay::backend::input::KeyState;
use smithay::input::keyboard::Keycode;

use crate::grid::CellRect;
use crate::state::Nan;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Key,
    Shift,
    Ctrl,
    Alt,
    Hide,
}

pub struct Key {
    pub label: &'static str,
    /// what it shows with shift latched ("" = the label in capitals)
    pub shifted: &'static str,
    /// evdev code
    pub code: u32,
    /// width in quarter keys
    pub w: i32,
    pub kind: Kind,
}

const fn k(label: &'static str, shifted: &'static str, code: u32) -> Key {
    Key { label, shifted, code, w: 4, kind: Kind::Key }
}
const fn wide(label: &'static str, code: u32, w: i32, kind: Kind) -> Key {
    Key { label, shifted: label, code, w, kind }
}

const SHIFT: u32 = 42;
const CTRL: u32 = 29;
const ALT: u32 = 56;

/// A US layout, 15 keys (60 quarters) to a row.
pub const ROWS: [&[Key]; 5] = [
    &[
        k("`", "~", 41),
        k("1", "!", 2),
        k("2", "@", 3),
        k("3", "#", 4),
        k("4", "$", 5),
        k("5", "%", 6),
        k("6", "^", 7),
        k("7", "&", 8),
        k("8", "*", 9),
        k("9", "(", 10),
        k("0", ")", 11),
        k("-", "_", 12),
        k("=", "+", 13),
        wide("⌫", 14, 8, Kind::Key),
    ],
    &[
        wide("tab", 15, 6, Kind::Key),
        k("q", "", 16),
        k("w", "", 17),
        k("e", "", 18),
        k("r", "", 19),
        k("t", "", 20),
        k("y", "", 21),
        k("u", "", 22),
        k("i", "", 23),
        k("o", "", 24),
        k("p", "", 25),
        k("[", "{", 26),
        k("]", "}", 27),
        Key { label: "\\", shifted: "|", code: 43, w: 6, kind: Kind::Key },
    ],
    &[
        wide("ctrl", CTRL, 7, Kind::Ctrl),
        k("a", "", 30),
        k("s", "", 31),
        k("d", "", 32),
        k("f", "", 33),
        k("g", "", 34),
        k("h", "", 35),
        k("j", "", 36),
        k("k", "", 37),
        k("l", "", 38),
        k(";", ":", 39),
        k("'", "\"", 40),
        wide("enter", 28, 9, Kind::Key),
    ],
    &[
        wide("shift", SHIFT, 9, Kind::Shift),
        k("z", "", 44),
        k("x", "", 45),
        k("c", "", 46),
        k("v", "", 47),
        k("b", "", 48),
        k("n", "", 49),
        k("m", "", 50),
        k(",", "<", 51),
        k(".", ">", 52),
        k("/", "?", 53),
        wide("↑", 103, 4, Kind::Key),
        wide("del", 111, 7, Kind::Key),
    ],
    &[
        wide("esc", 1, 6, Kind::Key),
        wide("alt", ALT, 6, Kind::Alt),
        wide("", 57, 28, Kind::Key),
        wide("←", 105, 4, Kind::Key),
        wide("↓", 108, 4, Kind::Key),
        wide("→", 106, 4, Kind::Key),
        wide("hide", 0, 8, Kind::Hide),
    ],
];

/// Cell rows the keyboard takes: two per key row and a frame.
pub const HEIGHT: i32 = ROWS.len() as i32 * 2 + 2;

#[derive(Default)]
pub struct Osk {
    pub shift: bool,
    /// shift tapped twice: stays on
    pub caps: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// screen it is on
    pub screen: usize,
    /// the key last pressed, lit for a moment
    pub lit: Option<(usize, usize, std::time::Instant)>,
    /// where each key was drawn: (rect, row, index)
    pub hits: std::cell::RefCell<Vec<(CellRect, usize, usize)>>,
    /// evdev code → (plain, shifted) in the active layout
    pub names: std::collections::HashMap<u32, (String, String)>,
    /// the layout the names are for: (layouts, variants, active index)
    pub names_for: (String, String, usize),
}

/// What each typing key gives in `layout`'s group `group`, plain and shifted.
pub fn layout_names(layout: &str, variant: &str, group: usize) -> std::collections::HashMap<u32, (String, String)> {
    use smithay::input::keyboard::xkb;
    let mut out = std::collections::HashMap::new();
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let Some(keymap) = xkb::Keymap::new_from_names(&ctx, "", "", layout, variant, None, xkb::KEYMAP_COMPILE_NO_FLAGS) else { return out };
    let shift = 1u32 << keymap.mod_get_index(xkb::MOD_NAME_SHIFT);
    let mut state = xkb::State::new(&keymap);
    for row in ROWS {
        for key in row.iter() {
            // only one-character keys: tab, arrows, space keep their words
            if key.kind != Kind::Key || key.label.chars().count() != 1 || key.code == 14 {
                continue;
            }
            let code = xkb::Keycode::new(key.code + 8);
            state.update_mask(0, 0, 0, 0, 0, group as u32);
            let plain = state.key_get_utf8(code);
            state.update_mask(shift, 0, 0, 0, 0, group as u32);
            let shifted = state.key_get_utf8(code);
            let ok = |s: &str| !s.is_empty() && !s.chars().any(char::is_control);
            if ok(&plain) {
                out.insert(key.code, (plain.clone(), if ok(&shifted) { shifted } else { plain }));
            }
        }
    }
    out
}

impl Osk {
    /// What a key shows now.
    pub fn label(&self, key: &Key) -> String {
        if let (Some((plain, shifted)), Kind::Key) = (self.names.get(&key.code), key.kind) {
            return if self.shift || self.caps { shifted.clone() } else { plain.clone() };
        }
        if !(self.shift || self.caps) || key.kind != Kind::Key {
            return key.label.to_string();
        }
        if key.shifted.is_empty() {
            key.label.to_uppercase()
        } else {
            key.shifted.to_string()
        }
    }

    pub fn hit(&self, col: i32, row: i32) -> Option<(usize, usize)> {
        self.hits.borrow().iter().find(|(r, _, _)| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h).map(|h| (h.1, h.2))
    }

    /// A tap on a key: the modifiers to hold and the key to send, if any.
    /// Updates the latches.
    pub fn tap(&mut self, row: usize, i: usize) -> Tap {
        let key = &ROWS[row][i];
        self.lit = Some((row, i, std::time::Instant::now()));
        match key.kind {
            Kind::Shift => {
                // off → once → locked → off
                (self.shift, self.caps) = match (self.shift, self.caps) {
                    (false, false) => (true, false),
                    (true, false) => (false, true),
                    _ => (false, false),
                };
                Tap::None
            }
            Kind::Ctrl => {
                self.ctrl = !self.ctrl;
                Tap::None
            }
            Kind::Alt => {
                self.alt = !self.alt;
                Tap::None
            }
            Kind::Hide => Tap::Hide,
            Kind::Key => {
                let mut mods = Vec::new();
                if self.shift || self.caps {
                    mods.push(SHIFT);
                }
                if self.ctrl {
                    mods.push(CTRL);
                }
                if self.alt {
                    mods.push(ALT);
                }
                self.shift = false;
                self.ctrl = false;
                self.alt = false;
                Tap::Send(mods, key.code)
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Tap {
    None,
    Hide,
    /// modifiers held around the key, evdev codes
    Send(Vec<u32>, u32),
}

impl Nan {
    pub fn toggle_osk(&mut self) {
        self.osk = match self.osk {
            Some(_) => None,
            None => Some(Osk { screen: self.active, ..Default::default() }),
        };
        self.osk_names();
        self.relayout();
    }

    /// Read the key names again when the layout changed (cheap when not).
    pub fn osk_names(&mut self) {
        let want = (self.config.xkb_layout.clone(), self.config.xkb_variant.clone(), self.layout_idx);
        let Some(o) = self.osk.as_mut() else { return };
        if o.names_for != want || o.names.is_empty() {
            o.names = layout_names(&want.0, &want.1, want.2);
            o.names_for = want;
        }
    }

    /// The keyboard under a point, as (row, index).
    pub fn osk_key_at(&self, pos: smithay::utils::Point<f64, smithay::utils::Logical>) -> Option<(usize, usize)> {
        let o = self.osk.as_ref()?;
        let s = self.screens.get(o.screen)?;
        if self.screen_at(pos) != Some(o.screen) {
            return None;
        }
        let local = pos - s.origin.to_f64();
        o.hit((local.x / self.cell_w.max(1) as f64) as i32, (local.y / self.cell_h.max(1) as f64) as i32)
    }

    /// A press at `pos`: true if it landed on the keyboard.
    pub fn osk_press(&mut self, pos: smithay::utils::Point<f64, smithay::utils::Logical>) -> bool {
        let Some((row, i)) = self.osk_key_at(pos) else {
            // the keyboard's frame swallows presses too
            return self.osk.as_ref().is_some_and(|o| {
                let local_row = self.screens.get(o.screen).map(|s| ((pos.y - s.origin.y as f64) / self.cell_h.max(1) as f64) as i32);
                self.screen_at(pos) == Some(o.screen) && local_row.is_some_and(|r| r >= self.screens[o.screen].rows - HEIGHT)
            });
        };
        let tap = self.osk.as_mut().map(|o| o.tap(row, i)).unwrap_or(Tap::None);
        match tap {
            Tap::None => {}
            Tap::Hide => self.toggle_osk(),
            Tap::Send(mods, code) => {
                let time = self.start_time.elapsed().as_millis() as u32;
                let send = |state: &mut Nan, c: u32, ks: KeyState| state.key(Keycode::new(c + 8), ks, time);
                for &m in &mods {
                    send(self, m, KeyState::Pressed);
                }
                send(self, code, KeyState::Pressed);
                send(self, code, KeyState::Released);
                for &m in mods.iter().rev() {
                    send(self, m, KeyState::Released);
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_even() {
        for (i, r) in ROWS.iter().enumerate() {
            assert_eq!(r.iter().map(|k| k.w).sum::<i32>(), 60, "row {i}");
        }
    }

    #[test]
    fn turkish_names() {
        let names = layout_names("tr", "", 0);
        if names.is_empty() {
            return; // no xkb data here
        }
        assert_eq!(names[&39], ("ş".to_string(), "Ş".to_string()));
        assert_eq!(names[&23], ("ı".to_string(), "I".to_string()));
        let two = layout_names("us,tr", ",", 1);
        assert_eq!(two[&26].0, "ğ");
        assert_eq!(layout_names("us", "", 0)[&26].0, "[");
    }

    #[test]
    fn latches() {
        let mut o = Osk::default();
        let a = ROWS[2].iter().position(|k| k.label == "a").unwrap();
        let shift = ROWS[3].iter().position(|k| k.kind == Kind::Shift).unwrap();
        let ctrl = ROWS[2].iter().position(|k| k.kind == Kind::Ctrl).unwrap();
        assert_eq!(o.tap(2, a), Tap::Send(vec![], 30));
        o.tap(3, shift);
        assert_eq!(o.label(&ROWS[2][a]), "A");
        assert_eq!(o.label(&ROWS[0][1]), "!");
        assert_eq!(o.tap(2, a), Tap::Send(vec![SHIFT], 30));
        assert_eq!(o.label(&ROWS[2][a]), "a", "shift is for one key");
        // twice: locked
        o.tap(3, shift);
        o.tap(3, shift);
        assert!(o.caps);
        assert_eq!(o.tap(2, a), Tap::Send(vec![SHIFT], 30));
        assert_eq!(o.tap(2, a), Tap::Send(vec![SHIFT], 30));
        o.tap(3, shift);
        o.tap(2, ctrl);
        assert_eq!(o.tap(2, a), Tap::Send(vec![CTRL], 30));
    }
}
