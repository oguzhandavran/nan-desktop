//! Keyboard accessibility, in the compositor's key path, before bindings
//! and apps see a key (config: `[accessibility]`):
//!
//! - bounce keys: a key pressed again soon after it was let go is ignored
//!   (hands that tremble, keyboards that chatter)
//! - slow keys: a key counts only once it has been held long enough
//! - sticky keys: ctrl, alt, shift or super tapped alone holds for the next
//!   key; tapping it again lets it go
//! - mouse keys: the keypad moves the pointer and clicks
//!
//! The timing logic is plain structs, tested below; `Nan` wires it to keys,
//! timers and the pointer.

use std::time::Duration;

use smithay::{
    backend::input::{ButtonState, KeyState},
    reexports::calloop::timer::{TimeoutAction, Timer},
    utils::{Clock, Monotonic},
};

use crate::state::Nan;

/// xkb keycodes are evdev codes + 8.
const XKB: u32 = 8;

/// Left and right ctrl, shift, alt and super (evdev codes).
const MODIFIERS: [u32; 8] = [29, 97, 42, 54, 56, 100, 125, 126];

fn is_modifier(code: u32) -> bool {
    code.checked_sub(XKB).is_some_and(|c| MODIFIERS.contains(&c))
}

/// Bounce keys: presses of a key within `ms` of its last release are dropped,
/// and so are their releases.
#[derive(Default)]
pub struct Bounce {
    last_up: Vec<(u32, u32)>,
    dropped: Vec<u32>,
}

impl Bounce {
    /// Does this key event go on?
    pub fn pass(&mut self, ms: u32, code: u32, pressed: bool, now: u32) -> bool {
        if pressed {
            let bounced = self.last_up.iter().any(|&(c, t)| c == code && now.wrapping_sub(t) < ms);
            if bounced && !self.dropped.contains(&code) {
                self.dropped.push(code);
            }
            return !bounced;
        }
        // a chattering key keeps being ignored: every release restarts the wait
        self.last_up.retain(|&(c, _)| c != code);
        self.last_up.push((code, now));
        match self.dropped.iter().position(|&c| c == code) {
            Some(i) => {
                self.dropped.remove(i);
                false
            }
            None => true,
        }
    }
}

/// Slow keys: a press is held back until the key has been down `ms`.
#[derive(Default)]
pub struct Slow {
    /// (key, pressed at, already counted)
    held: Vec<(u32, u32, bool)>,
}

impl Slow {
    pub fn press(&mut self, code: u32, now: u32) {
        if !self.held.iter().any(|h| h.0 == code) {
            self.held.push((code, now, false));
        }
    }

    /// Does the release go on? Not when the key went up before it counted.
    pub fn release(&mut self, code: u32) -> bool {
        match self.held.iter().position(|h| h.0 == code) {
            Some(i) => self.held.remove(i).2,
            // pressed before slow keys was turned on
            None => true,
        }
    }

    /// Keys held long enough by `now`: their presses go out now.
    pub fn due(&mut self, ms: u32, now: u32) -> Vec<u32> {
        let mut out = Vec::new();
        for h in self.held.iter_mut().filter(|h| !h.2 && now.wrapping_sub(h.1) >= ms) {
            h.2 = true;
            out.push(h.0);
        }
        out
    }
}

/// Sticky keys. A modifier let go with no other key in between is not
/// released (xkb keeps it down) until the next key has been let go.
#[derive(Default)]
pub struct Sticky {
    /// Modifiers physically down, and whether another key came meanwhile.
    down: Vec<(u32, bool)>,
    /// Modifiers held for the next key.
    pub latched: Vec<u32>,
    /// A latched modifier pressed again: its release lets it go.
    cancel: Vec<u32>,
    /// Keys pressed while modifiers were latched, still down.
    using: Vec<u32>,
}

impl Sticky {
    /// The key events to pass on for one physical key event.
    pub fn feed(&mut self, code: u32, pressed: bool) -> Vec<(u32, bool)> {
        if is_modifier(code) {
            return self.modifier(code, pressed);
        }
        if pressed {
            for d in &mut self.down {
                d.1 = true;
            }
            if !self.latched.is_empty() && !self.using.contains(&code) {
                self.using.push(code);
            }
            return vec![(code, true)];
        }
        let mut out = vec![(code, false)];
        if let Some(i) = self.using.iter().position(|&c| c == code) {
            self.using.remove(i);
            if self.using.is_empty() {
                out.extend(self.release_all());
            }
        }
        out
    }

    fn modifier(&mut self, code: u32, pressed: bool) -> Vec<(u32, bool)> {
        if pressed {
            if self.latched.contains(&code) {
                // xkb has it down already
                if !self.cancel.contains(&code) {
                    self.cancel.push(code);
                }
                return Vec::new();
            }
            if !self.down.iter().any(|d| d.0 == code) {
                self.down.push((code, false));
            }
            return vec![(code, true)];
        }
        if let Some(i) = self.cancel.iter().position(|&c| c == code) {
            self.cancel.remove(i);
            self.latched.retain(|&c| c != code);
            return vec![(code, false)];
        }
        let used = match self.down.iter().position(|d| d.0 == code) {
            Some(i) => self.down.remove(i).1,
            None => true,
        };
        if !used && self.using.is_empty() {
            self.latched.push(code);
            return Vec::new();
        }
        vec![(code, false)]
    }

    /// Let every latched modifier go (after a click, or when turned off).
    pub fn release_all(&mut self) -> Vec<(u32, bool)> {
        self.cancel.clear();
        self.latched.drain(..).map(|c| (c, false)).collect()
    }

    /// Nothing pressed is waiting for the latched modifiers.
    pub fn idle(&self) -> bool {
        self.using.is_empty()
    }
}

/// What a keypad key does with mouse keys on.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MouseKey {
    Move(i32, i32),
    Click,
    Double,
    Hold,
    LetGo,
    /// Pick the button the others use.
    Button(u32),
}

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

/// Keypad keys by evdev code, whatever num lock says.
pub fn mouse_key(code: u32) -> Option<MouseKey> {
    use MouseKey::*;
    Some(match code.checked_sub(XKB)? {
        71 => Move(-1, -1), // 7
        72 => Move(0, -1),  // 8
        73 => Move(1, -1),  // 9
        75 => Move(-1, 0),  // 4
        77 => Move(1, 0),   // 6
        79 => Move(-1, 1),  // 1
        80 => Move(0, 1),   // 2
        81 => Move(1, 1),   // 3
        76 => Click,        // 5
        78 => Double,       // +
        82 => Hold,         // 0
        83 => LetGo,        // .
        98 => Button(BTN_LEFT),   // /
        55 => Button(BTN_MIDDLE), // *
        74 => Button(BTN_RIGHT),  // -
        _ => return None,
    })
}

/// Pixels per step (60 a second) after a direction has been held `ms`:
/// one pixel at first for aiming, up to 16 after two seconds.
pub fn mouse_speed(ms: u32) -> f64 {
    let ramp = (ms.saturating_sub(300) as f64 / 1700.0).min(1.0);
    1.0 + 15.0 * ramp
}

const MOUSE_STEP: Duration = Duration::from_millis(16);

pub struct MouseKeys {
    /// Direction keys down.
    held: Vec<u32>,
    /// When the first of them went down.
    since: u32,
    /// The button clicks use.
    button: u32,
    /// The button held by 0 until "." lets it go.
    holding: Option<u32>,
    /// Fractions of pixels carried to the next step.
    rest: (f64, f64),
}

impl Default for MouseKeys {
    fn default() -> Self {
        Self { held: Vec::new(), since: 0, button: BTN_LEFT, holding: None, rest: (0.0, 0.0) }
    }
}

impl MouseKeys {
    /// The held directions added up, each axis -1, 0 or 1.
    pub fn direction(&self) -> (i32, i32) {
        let (mut x, mut y) = (0, 0);
        for c in &self.held {
            if let Some(MouseKey::Move(dx, dy)) = mouse_key(*c) {
                x += dx;
                y += dy;
            }
        }
        (x.signum(), y.signum())
    }

    /// Whole pixels to move this step; fractions carry over.
    pub fn step(&mut self, now: u32) -> (f64, f64) {
        let (dx, dy) = self.direction();
        let v = mouse_speed(now.wrapping_sub(self.since));
        let x = self.rest.0 + dx as f64 * v;
        let y = self.rest.1 + dy as f64 * v;
        self.rest = (x.fract(), y.fract());
        (x.trunc(), y.trunc())
    }
}

#[derive(Default)]
pub struct Access {
    pub bounce: Bounce,
    pub slow: Slow,
    pub sticky: Sticky,
    pub mouse: MouseKeys,
}

/// Milliseconds on CLOCK_MONOTONIC, the clock key event times use.
fn now_ms() -> u32 {
    let t: Duration = Clock::<Monotonic>::new().now().into();
    t.as_millis() as u32
}

impl Nan {
    /// A key from a real keyboard: bounce and slow keys first, then `accepted_key`.
    pub fn physical_key(&mut self, code: smithay::input::keyboard::Keycode, state: KeyState, time: u32) {
        let a = &self.config.accessibility;
        let (bounce_ms, slow_ms) = (a.bounce_keys, a.slow_keys);
        let raw = code.raw();
        let pressed = state == KeyState::Pressed;
        let now = now_ms();
        if bounce_ms > 0 && !self.access.bounce.pass(bounce_ms, raw, pressed, now) {
            return;
        }
        if slow_ms > 0 {
            if pressed {
                self.access.slow.press(raw, now);
                let timer = Timer::from_duration(Duration::from_millis(slow_ms as u64));
                let res = self.loop_handle.insert_source(timer, |_, _, state: &mut Nan| {
                    state.slow_keys_due();
                    TimeoutAction::Drop
                });
                if let Err(e) = res {
                    tracing::warn!("slow keys timer: {e}");
                }
                return;
            }
            if !self.access.slow.release(raw) {
                return;
            }
        }
        self.accepted_key(raw, pressed, time);
    }

    /// Slow keys: presses held long enough go out now.
    fn slow_keys_due(&mut self) {
        let ms = self.config.accessibility.slow_keys;
        let now = now_ms();
        for code in self.access.slow.due(ms, now) {
            self.accepted_key(code, true, now);
        }
    }

    /// A key that counts: mouse keys, then sticky keys, then `key`.
    fn accepted_key(&mut self, raw: u32, pressed: bool, time: u32) {
        if self.config.accessibility.mouse_keys && !self.locked() {
            if let Some(k) = mouse_key(raw) {
                self.mouse_keys(raw, k, pressed, time);
                return;
            }
        }
        let events = if self.config.accessibility.sticky_keys {
            let before = self.access.sticky.latched.len();
            let out = self.access.sticky.feed(raw, pressed);
            let after = self.access.sticky.latched.len();
            if after > before {
                self.osd_text("sticky key held");
            } else if after < before && after == 0 && is_modifier(raw) {
                self.osd_text("sticky key let go");
            }
            out
        } else {
            vec![(raw, pressed)]
        };
        for (code, down) in events {
            self.key(code.into(), if down { KeyState::Pressed } else { KeyState::Released }, time);
        }
    }

    /// After a click: latched modifiers have been used.
    pub fn sticky_after_click(&mut self, time: u32) {
        if self.access.sticky.latched.is_empty() || !self.access.sticky.idle() {
            return;
        }
        for (code, _) in self.access.sticky.release_all() {
            self.key(code.into(), KeyState::Released, time);
        }
    }

    /// The config changed: let go of what a turned-off filter holds.
    pub fn access_config_changed(&mut self) {
        if !self.config.accessibility.sticky_keys {
            let time = now_ms();
            for (code, _) in self.access.sticky.release_all() {
                self.key(code.into(), KeyState::Released, time);
            }
        }
        if !self.config.accessibility.mouse_keys {
            self.access.mouse.held.clear();
            if let Some(b) = self.access.mouse.holding.take() {
                self.pointer_button(b, ButtonState::Released, now_ms());
            }
        }
    }

    fn mouse_keys(&mut self, raw: u32, key: MouseKey, pressed: bool, time: u32) {
        let m = &mut self.access.mouse;
        match key {
            MouseKey::Move(..) if pressed => {
                if m.held.contains(&raw) {
                    return;
                }
                let first = m.held.is_empty();
                m.held.push(raw);
                if first {
                    m.since = now_ms();
                    m.rest = (0.0, 0.0);
                    self.mouse_keys_step();
                    let res = self.loop_handle.insert_source(Timer::from_duration(MOUSE_STEP), |_, _, state: &mut Nan| {
                        if state.access.mouse.held.is_empty() {
                            return TimeoutAction::Drop;
                        }
                        state.mouse_keys_step();
                        TimeoutAction::ToDuration(MOUSE_STEP)
                    });
                    if let Err(e) = res {
                        tracing::warn!("mouse keys timer: {e}");
                    }
                }
            }
            MouseKey::Move(..) => m.held.retain(|&c| c != raw),
            // the rest act on the press
            _ if !pressed => {}
            MouseKey::Click | MouseKey::Double => {
                let b = m.button;
                let n = if key == MouseKey::Double { 2 } else { 1 };
                for _ in 0..n {
                    self.pointer_button(b, ButtonState::Pressed, time);
                    self.pointer_button(b, ButtonState::Released, time);
                }
            }
            MouseKey::Hold => {
                if m.holding.is_none() {
                    let b = m.button;
                    m.holding = Some(b);
                    self.pointer_button(b, ButtonState::Pressed, time);
                }
            }
            MouseKey::LetGo => {
                if let Some(b) = m.holding.take() {
                    self.pointer_button(b, ButtonState::Released, time);
                }
            }
            MouseKey::Button(b) => {
                m.button = b;
                self.osd_text(match b {
                    BTN_RIGHT => "mouse keys: right button",
                    BTN_MIDDLE => "mouse keys: middle button",
                    _ => "mouse keys: left button",
                });
            }
        }
    }

    fn mouse_keys_step(&mut self) {
        let now = now_ms();
        let (dx, dy) = self.access.mouse.step(now);
        if dx != 0.0 || dy != 0.0 {
            self.activity();
            let pos = self.pointer_loc + smithay::utils::Point::from((dx, dy));
            self.pointer_to(pos, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: u32 = 30 + XKB;
    const B: u32 = 48 + XKB;
    const CTRL: u32 = 29 + XKB;
    const SHIFT: u32 = 42 + XKB;

    #[test]
    fn bounce_drops_quick_repeats_and_their_releases() {
        let mut b = Bounce::default();
        assert!(b.pass(100, A, true, 0));
        assert!(b.pass(100, A, false, 50));
        // 30 ms later: a bounce
        assert!(!b.pass(100, A, true, 80));
        assert!(!b.pass(100, A, false, 90));
        // the dropped release restarted the wait: 150 is only 60 after it
        assert!(!b.pass(100, A, true, 150));
        assert!(!b.pass(100, A, false, 160));
        // long enough now
        assert!(b.pass(100, A, true, 300));
        // another key is not affected
        assert!(b.pass(100, B, true, 301));
    }

    #[test]
    fn slow_keys_count_only_after_the_hold() {
        let mut s = Slow::default();
        s.press(A, 1000);
        assert!(s.due(300, 1200).is_empty());
        // let go early: neither press nor release goes out
        assert!(!s.release(A));
        assert!(s.due(300, 1400).is_empty());

        s.press(B, 2000);
        assert_eq!(s.due(300, 2300), vec![B]);
        // counted once
        assert!(s.due(300, 2600).is_empty());
        assert!(s.release(B));
        // a key that was down before slow keys came on is let go normally
        assert!(s.release(A));
    }

    #[test]
    fn sticky_modifier_holds_for_the_next_key() {
        let mut s = Sticky::default();
        assert_eq!(s.feed(CTRL, true), vec![(CTRL, true)]);
        // let go alone: held
        assert_eq!(s.feed(CTRL, false), vec![]);
        assert_eq!(s.latched, vec![CTRL]);
        assert_eq!(s.feed(A, true), vec![(A, true)]);
        // the key goes up, and ctrl with it
        assert_eq!(s.feed(A, false), vec![(A, false), (CTRL, false)]);
        assert!(s.latched.is_empty());
    }

    #[test]
    fn sticky_chord_is_not_latched() {
        let mut s = Sticky::default();
        s.feed(CTRL, true);
        s.feed(A, true);
        s.feed(A, false);
        assert_eq!(s.feed(CTRL, false), vec![(CTRL, false)]);
        assert!(s.latched.is_empty());
    }

    #[test]
    fn sticky_tap_again_lets_go_and_modifiers_add_up() {
        let mut s = Sticky::default();
        s.feed(CTRL, true);
        s.feed(CTRL, false);
        s.feed(SHIFT, true);
        s.feed(SHIFT, false);
        assert_eq!(s.latched, vec![CTRL, SHIFT]);
        // ctrl again: swallowed press, its release lets ctrl go
        assert_eq!(s.feed(CTRL, true), vec![]);
        assert_eq!(s.feed(CTRL, false), vec![(CTRL, false)]);
        assert_eq!(s.latched, vec![SHIFT]);
        assert_eq!(s.release_all(), vec![(SHIFT, false)]);
    }

    #[test]
    fn mouse_keys_keypad_and_speed() {
        assert_eq!(mouse_key(72 + XKB), Some(MouseKey::Move(0, -1)));
        assert_eq!(mouse_key(76 + XKB), Some(MouseKey::Click));
        assert_eq!(mouse_key(A), None);
        assert_eq!(mouse_speed(0), 1.0);
        assert_eq!(mouse_speed(300), 1.0);
        assert!(mouse_speed(1150) > 1.0 && mouse_speed(1150) < 16.0);
        assert_eq!(mouse_speed(5000), 16.0);

        let mut m = MouseKeys::default();
        m.held = vec![71 + XKB, 72 + XKB]; // 7 and 8: up-left, up
        assert_eq!(m.direction(), (-1, -1));
        m.since = 0;
        assert_eq!(m.step(0), (-1.0, -1.0));
        // opposite keys cancel
        m.held = vec![75 + XKB, 77 + XKB];
        assert_eq!(m.direction(), (0, 0));
    }
}
