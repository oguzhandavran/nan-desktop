//! The first-run tour: a few pages over the desktop naming the keys to
//! start with. Shown once on the first real (not nested) session; a marker
//! in the state folder remembers it was seen. `nande msg tour` (or a bind
//! to `tour`) shows it again; NANDE_TOUR=1 forces it at start, for tests.

use smithay::input::keyboard::Keysym;

use crate::desktop::{ACCENT, FG, MID};
use crate::grid::Grid;

/// One page: its title, a line or two of text, then (key, what) rows. A
/// key written "!x" is shown as is, others after the mod key.
struct Page {
    title: &'static str,
    text: &'static [&'static str],
    keys: &'static [(&'static str, &'static str)],
}

const PAGES: &[Page] = &[
    Page { title: "welcome to NaNDE", text: &["windows tile themselves; panels open over them.", "these few keys are enough to start."], keys: &[] },
    Page { title: "windows", text: &[], keys: &[("enter", "terminal"), ("d", "launcher"), ("q", "close"), ("f", "float")] },
    Page { title: "workspaces", text: &[], keys: &[("1..9", "view"), ("shift+1..9", "move window"), ("tab", "next layout")] },
    Page { title: "panels", text: &[], keys: &[("a", "dashboard"), ("s", "settings"), ("e", "files"), ("shift+n", "notifications")] },
    Page {
        title: "when you are lost",
        text: &[],
        keys: &[("F1", "every key on one page"), ("esc", "lock"), ("shift+p", "power menu"), ("!nande msg tour", "this tour again")],
    },
];

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Tour {
    pub page: usize,
}

/// What a key did to the tour.
#[derive(Debug, PartialEq)]
pub enum Step {
    Stay,
    /// finished or skipped: close it and remember
    Done,
}

impl Tour {
    pub fn key(&mut self, sym: Keysym) -> Step {
        match sym {
            Keysym::Escape => return Step::Done,
            Keysym::Return | Keysym::KP_Enter | Keysym::space | Keysym::Right | Keysym::Down | Keysym::Tab => {
                if self.page + 1 >= PAGES.len() {
                    return Step::Done;
                }
                self.page += 1;
            }
            Keysym::Left | Keysym::Up | Keysym::BackSpace => self.page = self.page.saturating_sub(1),
            _ => {}
        }
        Step::Stay
    }
}

fn marker() -> std::path::PathBuf {
    crate::state_dir().join("tour-seen")
}

/// Show the tour at start: once, on a real session (nested ones are for
/// testing), unless NANDE_TOUR says otherwise.
pub fn at_start(nested: bool) -> bool {
    match std::env::var("NANDE_TOUR").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => !nested && !marker().exists(),
    }
}

/// Remember the tour was seen.
pub fn seen() {
    let p = marker();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, "");
}

pub fn draw(g: &mut Grid, tour: &Tour, modkey: &str) {
    use crate::i18n::{t, tf};
    let page = &PAGES[tour.page.min(PAGES.len() - 1)];
    let label = |k: &str| match k.strip_prefix('!') {
        Some(raw) => raw.to_string(),
        None => format!("{modkey}+{k}"),
    };
    let keyw = page.keys.iter().map(|(k, _)| label(k).chars().count() as i32).max().unwrap_or(0) + 3;
    let textw = page.text.iter().map(|l| t(l).chars().count() as i32).max().unwrap_or(0);
    let rowsw = page.keys.iter().map(|(_, w)| keyw + t(w).chars().count() as i32).max().unwrap_or(0);
    let w = textw.max(rowsw).max(44) + 6;
    let h = page.text.len() as i32 + page.keys.len() as i32 + 6 + (!page.text.is_empty() && !page.keys.is_empty()) as i32;
    let Some(r) = crate::ui::open(g, w, h, 30, 7, "tour", ACCENT) else {
        return;
    };
    let (x, right) = (r.x + 3, r.x + r.w - 3);
    let mut y = r.y + 2;
    g.text(x, y, t(page.title), ACCENT, None, right);
    let count = tf("{} of {}", &[&(tour.page + 1).to_string(), &PAGES.len().to_string()]);
    g.text(right - count.chars().count() as i32, y, &count, MID, None, right);
    y += 2;
    for line in page.text {
        g.text(x, y, t(line), FG, None, right);
        y += 1;
    }
    if !page.text.is_empty() && !page.keys.is_empty() {
        y += 1;
    }
    for (k, what) in page.keys {
        g.text(x, y, &label(k), FG, None, right);
        g.text(x + keyw, y, t(what), MID, None, right);
        y += 1;
    }
    let last = tour.page + 1 >= PAGES.len();
    crate::ui::hint(g, r, t(if last { " enter finish  ← back " } else { " enter next  ← back  esc skip " }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_step_and_finish() {
        let mut tour = Tour::default();
        assert_eq!(tour.key(Keysym::Left), Step::Stay);
        assert_eq!(tour.page, 0);
        for n in 1..PAGES.len() {
            assert_eq!(tour.key(Keysym::Return), Step::Stay);
            assert_eq!(tour.page, n);
        }
        assert_eq!(tour.key(Keysym::BackSpace), Step::Stay);
        assert_eq!(tour.page, PAGES.len() - 2);
        assert_eq!(tour.key(Keysym::Right), Step::Stay);
        assert_eq!(tour.key(Keysym::Return), Step::Done, "enter on the last page finishes");
        assert_eq!(Tour::default().key(Keysym::Escape), Step::Done);
    }

    #[test]
    fn every_page_draws_on_a_small_screen() {
        for page in 0..PAGES.len() {
            let mut g = Grid::transparent(80, 24);
            draw(&mut g, &Tour { page }, "super");
        }
    }
}
