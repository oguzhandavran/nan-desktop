//! Keyboard focus for the parts of the desktop that are not panels: the bar,
//! the desktop folder and the side drawers. mod+F6 moves the focus from one
//! region to the next (and out again); arrows walk the items, enter does what
//! a click does, shift+enter what a right click does (ctrl+enter: middle),
//! space folds a drawer section, page up / down scroll, tab goes to the next
//! region and escape gives the keys back to the window.
//!
//! The focused item is drawn inverted, like a selected list row, so the
//! screen reader and the magnifier find it as they find panel rows.

use std::path::PathBuf;

use smithay::input::keyboard::Keysym;

use crate::grid::{CellRect, Grid};
use crate::state::{BarHit, Nan};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    Bar,
    /// The desktop folder (tree view) at the left edge.
    Desk,
    /// A side drawer: 0 left, 1 right.
    Drawer(usize),
}

impl Region {
    pub fn name(self) -> &'static str {
        match self {
            Region::Bar => "bar",
            Region::Desk => "desktop folder",
            Region::Drawer(0) => "left drawer",
            Region::Drawer(_) => "right drawer",
        }
    }
}

/// The region with the keyboard focus and the item in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Focus {
    pub region: Region,
    pub item: usize,
}

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

/// What a bar item is, for the screen reader (its text may be a symbol).
pub fn bar_label(hit: BarHit) -> String {
    let t = crate::i18n::t;
    match hit {
        BarHit::Power => t("power menu").into(),
        BarHit::Workspace(i) => crate::i18n::tf("workspace {}", &[&(i + 1).to_string()]),
        BarHit::Minimized => t("minimized windows").into(),
        BarHit::Clock => t("calendar").into(),
        BarHit::Net(0) => t("wifi").into(),
        BarHit::Net(1) => t("bluetooth").into(),
        BarHit::Net(_) => t("sound").into(),
        BarHit::Layout => t("keyboard layout").into(),
        BarHit::Tray(_) => t("tray icon").into(),
        BarHit::Media => t("media player").into(),
        BarHit::Claude => "Claude".into(),
        BarHit::LayoutCycle => t("next layout").into(),
        BarHit::Caffeine => t("keep awake").into(),
        BarHit::NightLight => t("night light").into(),
        BarHit::Record => t("record screen").into(),
        BarHit::Weather => t("weather").into(),
        BarHit::Updates => t("updates").into(),
        BarHit::Drawer(0) => t("left drawer").into(),
        BarHit::Drawer(_) => t("right drawer").into(),
    }
}

/// Invert a row of cells: how the focused item shows.
pub fn invert(g: &mut Grid, r: CellRect) {
    let bg = crate::desktop::BG;
    let fg = crate::desktop::FG;
    for y in r.y.max(0)..(r.y + r.h).min(g.rows) {
        for x in r.x.max(0)..(r.x + r.w).min(g.cols) {
            let c = &mut g.cells[(y * g.cols + x) as usize];
            c.fg = bg;
            c.bg = fg;
            c.clear = false;
        }
    }
}

impl Nan {
    /// The regions that are there now, in mod+F6 order.
    fn regions(&self) -> Vec<Region> {
        let mut out = vec![Region::Bar];
        let tree = self.desk_rect(self.active).is_some_and(|(_, v)| v == crate::desk::View::Tree);
        let items = self.desk.as_ref().is_some_and(|d| !d.hits.borrow().is_empty());
        if tree && items && self.active == 0 {
            out.push(Region::Desk);
        }
        if self.active == 0 {
            let (l, r) = self.drawer_widths(0);
            if l > 0 {
                out.push(Region::Drawer(0));
            }
            if r > 0 {
                out.push(Region::Drawer(1));
            }
        }
        out
    }

    /// mod+F6: focus the next region, or none after the last.
    pub fn focus_next_region(&mut self) {
        let regions = self.regions();
        let next = match self.access.region {
            None => regions.first().copied(),
            Some(f) => regions.iter().position(|r| *r == f.region).and_then(|i| regions.get(i + 1)).copied(),
        };
        self.access.region = next.map(|region| Focus { region, item: 0 });
        if let Some(f) = self.access.region {
            // start on the bar at the active workspace
            if f.region == Region::Bar {
                let hits = self.bar_items();
                let ws = self.screens[self.active].workspace;
                if let Some(i) = hits.iter().position(|h| h.2 == BarHit::Workspace(ws)) {
                    self.access.region = Some(Focus { region: Region::Bar, item: i });
                }
            }
        } else {
            self.osd_text(crate::i18n::t("keys back to the window"));
        }
    }

    /// The active screen's bar items, left to right: (x0, x1, hit).
    pub fn bar_items(&self) -> Vec<(i32, i32, BarHit)> {
        let mut v: Vec<(i32, i32, BarHit)> =
            self.bar_hits.borrow().iter().filter(|h| h.0 == self.active).map(|h| (h.1, h.2, h.3)).collect();
        v.sort_by_key(|h| h.0);
        v
    }

    /// The focused item's cells on screen `si`, for drawing it inverted.
    pub fn region_rect(&self, si: usize) -> Option<CellRect> {
        let f = self.access.region?;
        if si != self.active || self.modal_open() {
            return None;
        }
        match f.region {
            Region::Bar => self.bar_items().get(f.item).map(|h| CellRect::new(h.0, 0, h.1 - h.0, 1)),
            Region::Desk => self.desk.as_ref()?.hits.borrow().get(f.item).map(|h| h.0),
            Region::Drawer(side) => self.drawer_items(side).get(f.item).map(|h| h.0),
        }
    }

    /// A key while a region has the focus.
    pub fn region_key(&mut self, sym: Keysym, shift: bool, ctrl: bool) {
        let Some(f) = self.access.region else { return };
        let len = match f.region {
            Region::Bar => self.bar_items().len(),
            Region::Desk => self.desk.as_ref().map_or(0, |d| d.hits.borrow().len()),
            Region::Drawer(side) => self.drawer_items(side).len(),
        };
        let horizontal = f.region == Region::Bar;
        let (back, fwd) = if horizontal { (Keysym::Left, Keysym::Right) } else { (Keysym::Up, Keysym::Down) };
        let mut item = f.item.min(len.saturating_sub(1));
        match sym {
            Keysym::Escape => {
                self.access.region = None;
                self.osd_text(crate::i18n::t("keys back to the window"));
                return;
            }
            Keysym::Tab | Keysym::ISO_Left_Tab => {
                self.focus_next_region();
                if self.access.region.is_none() {
                    self.focus_next_region();
                }
                return;
            }
            s if s == fwd => item = if len == 0 { 0 } else { (item + 1) % len },
            s if s == back => item = if len == 0 { 0 } else { (item + len - 1) % len },
            Keysym::Home => item = 0,
            Keysym::End => item = len.saturating_sub(1),
            Keysym::Page_Down | Keysym::Page_Up if !horizontal => {
                self.region_scroll(f.region, item, sym == Keysym::Page_Down);
            }
            // the tree: right opens a folder, left closes it
            Keysym::Right | Keysym::Left if !horizontal => {
                let open = sym == Keysym::Right;
                if let Some(p) = self.region_path(f.region, item).filter(|p| p.is_dir()) {
                    let tree = match f.region {
                        Region::Desk => self.desk.as_mut(),
                        _ => self.drawers.tree.as_mut(),
                    };
                    if let Some(t) = tree {
                        if t.open.contains(&p) != open {
                            t.toggle(&p);
                        }
                        t.sel = Some(p);
                    }
                }
            }
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                let button = if ctrl { BTN_MIDDLE } else if shift { BTN_RIGHT } else { BTN_LEFT };
                let stay = self.region_activate(f.region, item, button, sym == Keysym::space);
                if !stay {
                    self.access.region = None;
                }
                return;
            }
            _ => return,
        }
        self.access.region = Some(Focus { region: f.region, item });
    }

    fn region_path(&self, region: Region, item: usize) -> Option<PathBuf> {
        match region {
            Region::Desk => self.desk.as_ref()?.hits.borrow().get(item).map(|h| h.1.clone()),
            Region::Drawer(side) => match self.drawer_items(side).get(item)?.1.clone() {
                crate::drawers::Hit::File(p) => Some(p),
                _ => None,
            },
            Region::Bar => None,
        }
    }

    fn region_scroll(&mut self, region: Region, item: usize, down: bool) {
        match region {
            Region::Desk => {
                if let Some(d) = self.desk.as_mut() {
                    d.scroll = if down { d.scroll + 10 } else { d.scroll.saturating_sub(10) };
                }
            }
            Region::Drawer(side) => self.drawer_scroll(side, item, down),
            Region::Bar => {}
        }
    }

    /// Enter (or a button) on an item. True when the focus stays in the
    /// region (a folded section, a folder opened in the tree).
    fn region_activate(&mut self, region: Region, item: usize, button: u32, space: bool) -> bool {
        match region {
            Region::Bar => {
                let Some((x0, _, hit)) = self.bar_items().get(item).copied() else { return true };
                let si = self.active;
                self.bar_activate(si, hit, x0, button);
                // a dropdown or tray menu takes the keys; when it closes the
                // bar has them again
                matches!(hit, BarHit::Media | BarHit::Claude | BarHit::Tray(_) | BarHit::Caffeine | BarHit::NightLight | BarHit::Layout | BarHit::LayoutCycle | BarHit::Workspace(_))
            }
            Region::Desk => {
                let Some(path) = self.region_path(region, item) else { return true };
                self.open_tree_path(Region::Desk, path, button)
            }
            Region::Drawer(side) => {
                let Some(hit) = self.drawer_items(side).get(item).map(|h| h.1.clone()) else { return true };
                if let crate::drawers::Hit::File(path) = hit {
                    return self.open_tree_path(region, path, button);
                }
                let stay = matches!(hit, crate::drawers::Hit::Fold(_)) || space;
                self.drawer_activate(hit);
                stay
            }
        }
    }

    /// Enter on a tree row: a folder opens or closes in place, a file opens;
    /// shift+enter shows it in the file manager.
    fn open_tree_path(&mut self, region: Region, path: PathBuf, button: u32) -> bool {
        if button == BTN_RIGHT {
            self.files = Some(crate::files::Files::showing(&path));
            return false;
        }
        if path.is_dir() {
            let tree = match region {
                Region::Desk => self.desk.as_mut(),
                _ => self.drawers.tree.as_mut(),
            };
            if let Some(t) = tree {
                t.toggle(&path);
                t.sel = Some(path);
            }
            return true;
        }
        self.spawn(&["xdg-open".into(), path.to_string_lossy().into_owned()]);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invert_marks_a_row_the_screen_reader_finds() {
        let mut g = Grid::new(30, 3, crate::desktop::BG);
        g.text(2, 0, "1 2 [3] 4", crate::desktop::FG, None, 30);
        invert(&mut g, CellRect::new(5, 0, 5, 1));
        let (r, text) = crate::access::focused_row(&g).unwrap();
        assert_eq!(r, CellRect::new(5, 0, 5, 1));
        assert_eq!(text.trim(), "[3]");
    }
}
