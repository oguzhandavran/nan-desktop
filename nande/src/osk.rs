//! On-screen keyboard (mod+ctrl+k, `nande msg osk`, or the bar's ⌨ button):
//! a keyboard drawn along the bottom of the screen for touch screens. Windows
//! make room for it. A tap sends the key through the same path as a real
//! keyboard, so the compositor's panels and shortcuts see it too. Shift, ctrl
//! and alt latch for the next key; a second tap on shift locks it. Keys show
//! what the active keyboard layout types (ç ş ğ on a Turkish one), read from
//! xkb for that layout.
//!
//! Holding a letter (450 ms) opens a strip of its accented forms above it
//! (a → à á â ä ã å æ); letting go on one, or a tap on it, types it. A form
//! the active layout has on some key goes through that key; one it lacks is
//! typed through a keymap swapped in for the one key and swapped back right
//! after, as wtype does, so GTK, Qt and every other wl_keyboard client get it.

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
    /// a letter with accented forms, pressed and not yet let go:
    /// (row, index, press number); its tap waits for the release
    pub held: Option<(usize, usize, u64)>,
    /// presses so far, so a hold timer knows its press is still down
    pub presses: u64,
    /// the accented forms of a held letter, shown above it
    pub strip: Option<Strip>,
    /// where each form of the strip was drawn: (rect, index)
    pub strip_hits: std::cell::RefCell<Vec<(CellRect, usize)>>,
    /// where the last press landed, for a touch's release (it has no position)
    pub last_press: Option<smithay::utils::Point<f64, smithay::utils::Logical>>,
}

pub struct Strip {
    /// the key it belongs to
    pub row: usize,
    pub i: usize,
    pub forms: Vec<String>,
}

/// How long a letter is held before its accented forms show.
pub const HOLD_MS: u64 = 450;

/// The accented forms of a lower-case letter, most common first.
pub fn accents(base: &str) -> &'static [&'static str] {
    match base {
        "a" => &["à", "á", "â", "ä", "ã", "å", "æ"],
        "e" => &["è", "é", "ê", "ë"],
        "c" => &["ç"],
        "s" => &["ş", "ß"],
        "g" => &["ğ"],
        "i" => &["ı", "î", "ï", "í"],
        "ı" => &["i", "î", "ï", "í"],
        "o" => &["ö", "ò", "ó", "ô", "õ", "ø"],
        "u" => &["ü", "ù", "ú", "û"],
        "n" => &["ñ"],
        "y" => &["ý", "ÿ"],
        _ => &[],
    }
}

/// A form in capitals; Turkish i keeps its dot (i → İ), and ß stays itself.
fn upper(form: &str) -> String {
    match form {
        "i" => "İ".into(),
        "ß" => "ß".into(),
        _ => form.to_uppercase(),
    }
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

    /// The accented forms a key offers now (in capitals with shift latched),
    /// none with ctrl or alt latched: those make shortcuts, not letters.
    pub fn forms(&self, row: usize, i: usize) -> Vec<String> {
        let key = &ROWS[row][i];
        if key.kind != Kind::Key || self.ctrl || self.alt {
            return Vec::new();
        }
        let base = self.names.get(&key.code).map(|n| n.0.clone()).unwrap_or_else(|| key.label.to_string());
        let caps = self.shift || self.caps;
        accents(&base).iter().map(|f| if caps { upper(f) } else { f.to_string() }).collect()
    }

    /// A press on a key: true when it is a letter whose tap waits for the
    /// release (a hold opens its accented forms instead).
    pub fn press(&mut self, row: usize, i: usize) -> bool {
        self.presses += 1;
        if self.forms(row, i).is_empty() {
            return false;
        }
        self.lit = Some((row, i, std::time::Instant::now()));
        self.held = Some((row, i, self.presses));
        true
    }

    /// The hold timer of press `n` ran out: open the strip if that press is
    /// still down. True when it opened.
    pub fn hold_elapsed(&mut self, n: u64) -> bool {
        match self.held {
            Some((row, i, p)) if p == n && self.strip.is_none() => {
                self.strip = Some(Strip { row, i, forms: self.forms(row, i) });
                true
            }
            _ => false,
        }
    }

    /// A form of the open strip was picked: its text. Shift was for one key.
    pub fn pick(&mut self, n: usize) -> Option<String> {
        let form = self.strip.take()?.forms.get(n).cloned();
        self.held = None;
        self.shift = false;
        form
    }

    /// The strip form under a cell.
    pub fn strip_hit(&self, col: i32, row: i32) -> Option<usize> {
        self.strip.as_ref()?;
        self.strip_hits.borrow().iter().find(|(r, _)| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h).map(|h| h.1)
    }

    /// The modifiers and key that type `ch` in this layout, if a key has it.
    pub fn key_for(&self, ch: &str) -> Option<(Vec<u32>, u32)> {
        let mut found: Vec<(&u32, &(String, String))> = self.names.iter().collect();
        found.sort_by_key(|(c, _)| **c);
        found.iter().find(|(_, n)| n.0 == ch).map(|(c, _)| (vec![], **c)).or_else(|| found.iter().find(|(_, n)| n.1 == ch).map(|(c, _)| (vec![SHIFT], **c)))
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

    /// The cell under a point on the keyboard's screen.
    fn osk_cell(&self, pos: smithay::utils::Point<f64, smithay::utils::Logical>) -> Option<(i32, i32)> {
        let o = self.osk.as_ref()?;
        let s = self.screens.get(o.screen)?;
        if self.screen_at(pos) != Some(o.screen) {
            return None;
        }
        let local = pos - s.origin.to_f64();
        Some(((local.x / self.cell_w.max(1) as f64) as i32, (local.y / self.cell_h.max(1) as f64) as i32))
    }

    /// The strip form under a point.
    fn osk_strip_at(&self, pos: smithay::utils::Point<f64, smithay::utils::Logical>) -> Option<usize> {
        let (col, row) = self.osk_cell(pos)?;
        self.osk.as_ref()?.strip_hit(col, row)
    }

    /// A press at `pos`: true if it landed on the keyboard.
    pub fn osk_press(&mut self, pos: smithay::utils::Point<f64, smithay::utils::Logical>) -> bool {
        if self.osk.is_none() {
            return false;
        }
        // an open strip: a tap on a form types it, anywhere else closes it
        if let Some(n) = self.osk_strip_at(pos) {
            if let Some(form) = self.osk.as_mut().and_then(|o| o.pick(n)) {
                self.osk_type(&form);
            }
            return true;
        }
        if let Some(o) = self.osk.as_mut() {
            o.last_press = Some(pos);
            if o.strip.take().is_some() {
                o.held = None;
            }
        }
        // a letter still held from another finger types now
        self.osk_flush_held();
        let Some((row, i)) = self.osk_key_at(pos) else {
            // the keyboard's frame swallows presses too
            return self.osk.as_ref().is_some_and(|o| {
                let local_row = self.screens.get(o.screen).map(|s| ((pos.y - s.origin.y as f64) / self.cell_h.max(1) as f64) as i32);
                self.screen_at(pos) == Some(o.screen) && local_row.is_some_and(|r| r >= self.screens[o.screen].rows - HEIGHT)
            });
        };
        // a letter with accented forms: wait, a hold shows them
        if self.osk.as_mut().is_some_and(|o| o.press(row, i)) {
            let n = self.osk.as_ref().map(|o| o.presses).unwrap_or(0);
            let timer = smithay::reexports::calloop::timer::Timer::from_duration(std::time::Duration::from_millis(HOLD_MS));
            let _ = self.loop_handle.insert_source(timer, move |_, _, state: &mut Nan| {
                if let Some(o) = state.osk.as_mut() {
                    o.hold_elapsed(n);
                }
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            });
            return true;
        }
        let tap = self.osk.as_mut().map(|o| o.tap(row, i)).unwrap_or(Tap::None);
        self.osk_run(tap);
        true
    }

    /// A release (pointer or touch; `pos` None for a touch: where it was
    /// pressed). True if the keyboard took it.
    pub fn osk_release(&mut self, pos: Option<smithay::utils::Point<f64, smithay::utils::Logical>>) -> bool {
        let Some(o) = self.osk.as_ref() else { return false };
        if o.held.is_none() {
            return false;
        }
        if o.strip.is_some() {
            // let go on a form after a hold: that one; elsewhere the strip stays for a tap
            let pos = pos.or(o.last_press);
            if let Some(n) = pos.and_then(|p| self.osk_strip_at(p)) {
                if let Some(form) = self.osk.as_mut().and_then(|o| o.pick(n)) {
                    self.osk_type(&form);
                }
            } else if let Some(o) = self.osk.as_mut() {
                o.held = None;
            }
            return true;
        }
        self.osk_flush_held();
        true
    }

    /// A held letter whose strip never opened: its plain tap.
    fn osk_flush_held(&mut self) {
        let Some(o) = self.osk.as_mut() else { return };
        if o.strip.is_some() {
            return;
        }
        if let Some((row, i, _)) = o.held.take() {
            let tap = o.tap(row, i);
            self.osk_run(tap);
        }
    }

    fn osk_run(&mut self, tap: Tap) {
        match tap {
            Tap::None => {}
            Tap::Hide => self.toggle_osk(),
            Tap::Send(mods, code) => self.osk_send(&mods, code),
        }
    }

    /// Press and release `code` with `mods` held, as a keyboard would.
    fn osk_send(&mut self, mods: &[u32], code: u32) {
        let time = self.start_time.elapsed().as_millis() as u32;
        let send = |state: &mut Nan, c: u32, ks: KeyState| state.key(Keycode::new(c + 8), ks, time);
        for &m in mods {
            send(self, m, KeyState::Pressed);
        }
        send(self, code, KeyState::Pressed);
        send(self, code, KeyState::Released);
        for &m in mods.iter().rev() {
            send(self, m, KeyState::Released);
        }
    }

    /// Type text: through the layout's own key where it has one, else
    /// through a keymap made for that one character.
    pub fn osk_type(&mut self, text: &str) {
        for ch in text.chars() {
            let s = ch.to_string();
            match self.osk.as_ref().and_then(|o| o.key_for(&s)) {
                Some((mods, code)) => self.osk_send(&mods, code),
                None => {
                    if let Err(e) = self.type_by_keymap(ch) {
                        tracing::warn!("osk: cannot type {ch:?}: {e}");
                    }
                }
            }
        }
    }

    /// Type a character the layout has no key for: send every client a
    /// keymap whose one key is that character, press it, and put the old
    /// keymap back with its layout and lock keys. Clients read wl_keyboard
    /// events in order, so the key is read with the keymap it came with.
    pub fn type_by_keymap(&mut self, ch: char) -> Result<(), String> {
        use smithay::input::keyboard::{xkb, Layout};
        let keyboard = self.seat.get_keyboard().ok_or("no keyboard")?;
        let sym = xkb::utf32_to_keysym(ch as u32);
        if sym.raw() == 0 {
            return Err("no keysym".into());
        }
        let (saved, layout) = keyboard.with_xkb_state(self, |ctx| {
            let x = ctx.xkb().lock().unwrap();
            // SAFETY: the string is a copy; no reference to the keymap is kept
            (unsafe { x.keymap() }.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1), x.active_layout())
        });
        let mods = keyboard.modifier_state();
        keyboard.set_keymap_from_string(self, one_key_keymap(sym)).map_err(|e| format!("{e:?}"))?;
        let time = self.start_time.elapsed().as_millis() as u32;
        // keycode 9 (evdev 1) is the one key
        self.key(Keycode::new(9), KeyState::Pressed, time);
        self.key(Keycode::new(9), KeyState::Released, time);
        keyboard.set_keymap_from_string(self, saved).map_err(|e| format!("{e:?}"))?;
        keyboard.set_modifier_state(mods);
        keyboard.with_xkb_state(self, |mut ctx| ctx.set_layout(Layout(layout.0)));
        // the restored keymap went out with plain modifiers: send the real ones
        if let Some(focus) = keyboard.current_focus() {
            use smithay::input::keyboard::KeyboardTarget;
            let seat = self.seat.clone();
            focus.modifiers(&seat, self, keyboard.modifier_state(), smithay::utils::SERIAL_COUNTER.next_serial());
        }
        self.sync_layout();
        Ok(())
    }

    /// Where a key or strip form showing `label` was drawn, as a point at
    /// its middle (for `nande msg osk_down`).
    pub fn osk_point(&self, label: &str) -> Option<smithay::utils::Point<f64, smithay::utils::Logical>> {
        let o = self.osk.as_ref()?;
        let s = self.screens.get(o.screen)?;
        let rect = o
            .strip
            .as_ref()
            .and_then(|st| st.forms.iter().position(|f| f == label))
            .and_then(|n| o.strip_hits.borrow().iter().find(|h| h.1 == n).map(|h| h.0))
            .or_else(|| o.hits.borrow().iter().find(|(_, r, i)| o.label(&ROWS[*r][*i]) == label).map(|h| h.0))?;
        let (cw, ch) = (self.cell_w.max(1) as f64, self.cell_h.max(1) as f64);
        Some(smithay::utils::Point::from((s.origin.x as f64 + (rect.x as f64 + rect.w as f64 / 2.0) * cw, s.origin.y as f64 + (rect.y as f64 + 0.5) * ch)))
    }
}

/// A keymap with one key, keycode 9, that types `sym`.
pub fn one_key_keymap(sym: smithay::input::keyboard::Keysym) -> String {
    format!(
        "xkb_keymap {{\n\
         xkb_keycodes \"nan\" {{ minimum = 8; maximum = 255; <K1> = 9; }};\n\
         xkb_types \"nan\" {{ include \"complete\" }};\n\
         xkb_compatibility \"nan\" {{ include \"complete\" }};\n\
         xkb_symbols \"nan\" {{ key <K1> {{ [ {} ] }}; }};\n\
         }};\n",
        smithay::input::keyboard::xkb::keysym_get_name(sym)
    )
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
    fn one_key_keymaps_compile() {
        use smithay::input::keyboard::xkb;
        let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        for ch in ['à', 'ş', 'ø', 'ẞ', 'İ'] {
            let text = one_key_keymap(xkb::utf32_to_keysym(ch as u32));
            let Some(map) = xkb::Keymap::new_from_string(&ctx, text.clone(), xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS) else {
                // no xkb data here (include "complete" needs it)
                if xkb::Keymap::new_from_names(&ctx, "", "", "us", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS).is_none() {
                    return;
                }
                panic!("{ch}: {text}");
            };
            let state = xkb::State::new(&map);
            assert_eq!(state.key_get_utf8(xkb::Keycode::new(9)), ch.to_string());
        }
    }

    #[test]
    fn hold_shows_forms() {
        let mut o = Osk::default();
        let a = ROWS[2].iter().position(|k| k.label == "a").unwrap();
        let d = ROWS[2].iter().position(|k| k.label == "d").unwrap();
        // no forms: types at once
        assert!(!o.press(2, d));
        // a letter waits; a timer of an older press does nothing
        assert!(o.press(2, a));
        assert!(!o.hold_elapsed(o.presses - 1));
        assert!(o.hold_elapsed(o.presses));
        assert_eq!(o.strip.as_ref().unwrap().forms[0], "à");
        assert_eq!(o.pick(1).as_deref(), Some("á"));
        assert!(o.strip.is_none() && o.held.is_none());
        // shift: capitals, and shift is spent by the pick
        o.shift = true;
        assert_eq!(o.forms(2, a)[0], "À");
        let i = ROWS[1].iter().position(|k| k.label == "i").unwrap();
        assert_eq!(o.forms(1, i)[0], "I", "ı in capitals");
        o.press(2, a);
        o.hold_elapsed(o.presses);
        assert_eq!(o.pick(0).as_deref(), Some("À"));
        assert!(!o.shift);
        // ctrl latched: a shortcut, no forms
        o.ctrl = true;
        assert!(!o.press(2, a));
    }

    #[test]
    fn layout_keys_first() {
        let mut o = Osk::default();
        o.names = layout_names("tr", "", 0);
        if o.names.is_empty() {
            return;
        }
        assert_eq!(o.key_for("ş"), Some((vec![], 39)));
        assert_eq!(o.key_for("Ç"), Some((vec![SHIFT], 52)));
        assert_eq!(o.key_for("à"), None);
        // on Turkish the i key gives ı, so its forms start with i
        assert_eq!(o.forms(1, ROWS[1].iter().position(|k| k.code == 23).unwrap())[0], "i");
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
