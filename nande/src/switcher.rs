//! alt+tab: every window on every workspace, most recently focused first.
//! Hold alt and press tab to walk the list, let go to switch. A title list
//! with a live preview of the picked window beside it when the screen is wide.

use smithay::desktop::Window;
use smithay::input::keyboard::Keysym;
use smithay::utils::IsAlive;

use crate::state::Nan;

pub struct Switcher {
    pub items: Vec<Window>,
    pub sel: usize,
}

impl Nan {
    /// Move the focused window to the front of the recent list.
    pub fn note_focus(&mut self) {
        self.mru.retain(|w| w.alive());
        if let Some(w) = self.workspaces[self.current_ws()].focused().cloned() {
            if self.mru.first() != Some(&w) {
                self.mru.retain(|x| *x != w);
                self.mru.insert(0, w);
            }
        }
    }

    /// Windows in switcher order: recent first, then the rest by workspace.
    fn switch_list(&self) -> Vec<Window> {
        let all: Vec<Window> = self.workspaces.iter().flat_map(|ws| ws.windows.iter().cloned()).collect();
        let mut list: Vec<Window> = self.mru.iter().filter(|w| all.contains(w)).cloned().collect();
        for w in all {
            if !list.contains(&w) {
                list.push(w);
            }
        }
        list
    }

    /// alt+tab: open on the previous window, or step on if already open.
    pub fn switcher_step(&mut self, back: bool) {
        match &mut self.switcher {
            Some(s) => {
                let n = s.items.len().max(1);
                s.sel = if back { (s.sel + n - 1) % n } else { (s.sel + 1) % n };
            }
            None => {
                let items = self.switch_list();
                if items.len() < 2 {
                    return;
                }
                let sel = if back { items.len() - 1 } else { 1 };
                self.switcher = Some(Switcher { items, sel });
            }
        }
    }

    /// A key while the switcher is open; true when it took the key.
    pub fn switcher_key(&mut self, sym: Keysym) {
        match sym {
            Keysym::Escape => self.switcher = None,
            Keysym::Return | Keysym::KP_Enter => self.switcher_commit(),
            Keysym::Down | Keysym::Right | Keysym::j | Keysym::l => self.switcher_step(false),
            Keysym::Up | Keysym::Left | Keysym::k | Keysym::h => self.switcher_step(true),
            _ => {}
        }
    }

    pub fn switcher_commit(&mut self) {
        if let Some(s) = self.switcher.take() {
            if let Some(w) = s.items.get(s.sel).filter(|w| w.alive()).cloned() {
                if let Some(i) = self.minimized.iter().position(|m| *m == w) {
                    self.minimized.remove(i);
                }
                self.focus_window(&w);
            }
        }
    }
}
