//! Keys to the bytes a program in the terminal expects (xterm conventions).

use smithay_client_toolkit::seat::keyboard::{Keysym, Modifiers};

/// xterm's modifier parameter: 1 + shift + 2*alt + 4*ctrl.
fn param(m: &Modifiers) -> u8 {
    1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8
}

/// CSI sequences with a final letter: arrows, home, end. `app` is DECCKM.
fn letter(fin: char, m: &Modifiers, app: bool) -> Vec<u8> {
    let p = param(m);
    if p > 1 {
        format!("\x1b[1;{p}{fin}").into_bytes()
    } else if app {
        format!("\x1bO{fin}").into_bytes()
    } else {
        format!("\x1b[{fin}").into_bytes()
    }
}

/// CSI n ~ sequences: insert, delete, page keys, F5 and up.
fn tilde(n: u8, m: &Modifiers) -> Vec<u8> {
    let p = param(m);
    if p > 1 {
        format!("\x1b[{n};{p}~").into_bytes()
    } else {
        format!("\x1b[{n}~").into_bytes()
    }
}

/// F1-F4 use SS3 without modifiers.
fn ss3(fin: char, m: &Modifiers) -> Vec<u8> {
    let p = param(m);
    if p > 1 {
        format!("\x1b[1;{p}{fin}").into_bytes()
    } else {
        format!("\x1bO{fin}").into_bytes()
    }
}

/// The bytes for a key, or None when it sends nothing.
pub fn encode(sym: Keysym, text: Option<&str>, m: &Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    let seq = match sym {
        Keysym::Up => letter('A', m, app_cursor),
        Keysym::Down => letter('B', m, app_cursor),
        Keysym::Right => letter('C', m, app_cursor),
        Keysym::Left => letter('D', m, app_cursor),
        Keysym::Home | Keysym::KP_Home => letter('H', m, app_cursor),
        Keysym::End | Keysym::KP_End => letter('F', m, app_cursor),
        Keysym::Insert | Keysym::KP_Insert => tilde(2, m),
        Keysym::Delete | Keysym::KP_Delete => tilde(3, m),
        Keysym::Page_Up | Keysym::KP_Page_Up => tilde(5, m),
        Keysym::Page_Down | Keysym::KP_Page_Down => tilde(6, m),
        Keysym::F1 => ss3('P', m),
        Keysym::F2 => ss3('Q', m),
        Keysym::F3 => ss3('R', m),
        Keysym::F4 => ss3('S', m),
        Keysym::F5 => tilde(15, m),
        Keysym::F6 => tilde(17, m),
        Keysym::F7 => tilde(18, m),
        Keysym::F8 => tilde(19, m),
        Keysym::F9 => tilde(20, m),
        Keysym::F10 => tilde(21, m),
        Keysym::F11 => tilde(23, m),
        Keysym::F12 => tilde(24, m),
        Keysym::BackSpace => match (m.ctrl, m.alt) {
            (true, _) => vec![0x08],
            (false, true) => vec![0x1b, 0x7f],
            _ => vec![0x7f],
        },
        Keysym::ISO_Left_Tab => b"\x1b[Z".to_vec(),
        Keysym::Tab if m.shift => b"\x1b[Z".to_vec(),
        Keysym::Tab => b"\t".to_vec(),
        Keysym::Return | Keysym::KP_Enter => {
            if m.alt {
                b"\x1b\r".to_vec()
            } else {
                b"\r".to_vec()
            }
        }
        Keysym::Escape => b"\x1b".to_vec(),
        _ => {
            let t = text.filter(|t| !t.is_empty())?;
            let mut bytes = t.as_bytes().to_vec();
            // ctrl+space and ctrl+@ send NUL; xkb gives a plain space
            if m.ctrl && (sym == Keysym::space || sym == Keysym::at) {
                bytes = vec![0];
            }
            if m.alt {
                bytes.insert(0, 0x1b);
            }
            bytes
        }
    };
    Some(seq)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(shift: bool, alt: bool, ctrl: bool) -> Modifiers {
        Modifiers { ctrl, alt, shift, ..Default::default() }
    }

    #[test]
    fn arrows() {
        let none = mods(false, false, false);
        assert_eq!(encode(Keysym::Up, None, &none, false).unwrap(), b"\x1b[A");
        assert_eq!(encode(Keysym::Up, None, &none, true).unwrap(), b"\x1bOA");
        assert_eq!(encode(Keysym::Left, None, &mods(false, false, true), false).unwrap(), b"\x1b[1;5D");
    }

    #[test]
    fn text_and_alt() {
        let alt = mods(false, true, false);
        assert_eq!(encode(Keysym::x, Some("x"), &alt, false).unwrap(), b"\x1bx");
        assert_eq!(encode(Keysym::F5, None, &mods(true, false, false), false).unwrap(), b"\x1b[15;2~");
        assert!(encode(Keysym::Shift_L, None, &mods(true, false, false), false).is_none());
    }
}
