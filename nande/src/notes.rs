//! Sticky notes on the desktop of the first screen, under the windows.
//!
//! mod+y makes one. Click a note to write in it (esc or a click elsewhere
//! stops); drag its top strip to move it, its corner (◢) to size it; ● on
//! the strip changes its colour, × deletes it. Kept in
//! ~/.config/nande/notes.txt:
//!   @note 10 6 30 9 yellow
//!   the text, as many lines as it has

use std::cell::RefCell;

use smithay::input::keyboard::Keysym;

use crate::desktop::{BG, ICE, ORANGE, PURPLE, RED, TEXT, YELLOW, BLUE};
use crate::grid::{CellRect, Grid, Rgb};
use crate::state::Nan;

pub const COLORS: [(&str, Rgb); 6] = [("yellow", YELLOW), ("green", BLUE), ("orange", ORANGE), ("pink", RED), ("mint", PURPLE), ("ice", ICE)];

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub rect: CellRect,
    pub color: usize,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Strip,
    Color,
    Close,
    Corner,
    Body,
}

pub struct Drag {
    note: usize,
    resize: bool,
    from: (i32, i32),
    start: CellRect,
}

#[derive(Default)]
pub struct Notes {
    pub list: Vec<Note>,
    /// the note being written in
    pub edit: Option<usize>,
    pub drag: Option<Drag>,
    hits: RefCell<Vec<(CellRect, usize, Part)>>,
}

fn path() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config/nande/notes.txt"))
}

pub fn parse(text: &str) -> Vec<Note> {
    let mut out: Vec<Note> = Vec::new();
    for line in text.lines() {
        if let Some(head) = line.strip_prefix("@note ") {
            let f: Vec<&str> = head.split_whitespace().collect();
            let n = |i: usize, d: i32| f.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
            let color = f.get(4).and_then(|c| COLORS.iter().position(|(name, _)| name == c)).unwrap_or(0);
            out.push(Note { rect: CellRect::new(n(0, 4), n(1, 4), n(2, 28).max(14), n(3, 8).max(4)), color, text: String::new() });
        } else if let Some(note) = out.last_mut() {
            if !note.text.is_empty() {
                note.text.push('\n');
            }
            note.text.push_str(line);
        }
    }
    out
}

pub fn write(list: &[Note]) -> String {
    let mut out = String::new();
    for n in list {
        let r = n.rect;
        out.push_str(&format!("@note {} {} {} {} {}\n", r.x, r.y, r.w, r.h, COLORS[n.color].0));
        if !n.text.is_empty() {
            out.push_str(&n.text);
            out.push('\n');
        }
    }
    out
}

/// Text lines to fit a width: the note's own lines, each wrapped.
fn lines(text: &str, w: usize) -> Vec<String> {
    let mut out = Vec::new();
    for l in text.split('\n') {
        if l.is_empty() {
            out.push(String::new());
            continue;
        }
        // keep spaces as typed; break long words too
        let mut cur = String::new();
        for c in l.chars() {
            if cur.chars().count() >= w {
                // back to the last space when there is one
                match cur.rfind(' ') {
                    Some(i) if i > 0 => {
                        let rest = cur[i + 1..].to_string();
                        cur.truncate(i);
                        out.push(std::mem::replace(&mut cur, rest));
                    }
                    _ => out.push(std::mem::take(&mut cur)),
                }
            }
            cur.push(c);
        }
        out.push(cur);
    }
    out
}

fn tint(c: Rgb, k: f32) -> Rgb {
    [(c[0] as f32 * k) as u8, (c[1] as f32 * k) as u8, (c[2] as f32 * k) as u8]
}

impl Notes {
    pub fn load() -> Self {
        let text = path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        Notes { list: parse(&text), ..Default::default() }
    }

    fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&p, write(&self.list)) {
            tracing::warn!("notes: {}: {e}", p.display());
        }
    }

    pub fn hit(&self, col: i32, row: i32) -> Option<(usize, Part)> {
        self.hits.borrow().iter().rev().find(|(r, _, _)| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h).map(|h| (h.1, h.2))
    }

    /// Draw the notes into a screen `cols` x `rows` (kept on it).
    pub fn draw(&self, g: &mut Grid) {
        let mut hits = self.hits.borrow_mut();
        hits.clear();
        for (i, n) in self.list.iter().enumerate() {
            let r = clamp(n.rect, g.cols, g.rows);
            let c = COLORS[n.color].1;
            let (paper, strip) = (tint(c, 0.13), tint(c, 0.30));
            g.fill(r, ' ', TEXT, paper);
            let end = r.x + r.w;
            // the strip: ● colour, a grip, × close
            g.fill(CellRect::new(r.x, r.y, r.w, 1), ' ', c, strip);
            g.put_bg(r.x + 1, r.y, '●', c, strip);
            for x in r.x + 3..end - 3 {
                g.put_bg(x, r.y, '┄', tint(c, 0.6), strip);
            }
            g.put_bg(end - 2, r.y, '×', c, strip);
            let editing = self.edit == Some(i);
            let tw = (r.w - 2).max(4) as usize;
            let ls = lines(&n.text, tw);
            let room = (r.h - 2).max(1) as usize;
            // while writing, the end stays in view
            let first = if editing { ls.len().saturating_sub(room) } else { 0 };
            for (k, l) in ls.iter().skip(first).take(room).enumerate() {
                g.text(r.x + 1, r.y + 1 + k as i32, l, if editing { TEXT } else { tint(TEXT, 0.85) }, Some(paper), end - 1);
            }
            if editing {
                let k = (ls.len() - first).min(room).saturating_sub(1);
                let x = r.x + 1 + ls.last().map(|l| l.chars().count()).unwrap_or(0) as i32;
                g.put_bg(x.min(end - 2), r.y + 1 + k as i32, ' ', BG, c);
            } else if ls.len() > room {
                g.put_bg(end - 3, r.y + r.h - 1, '…', c, paper);
            }
            g.put_bg(end - 1, r.y + r.h - 1, '◢', if editing { c } else { strip }, paper);
            hits.push((r, i, Part::Body));
            hits.push((CellRect::new(r.x, r.y, r.w, 1), i, Part::Strip));
            hits.push((CellRect::new(r.x, r.y, 3, 1), i, Part::Color));
            hits.push((CellRect::new(end - 3, r.y, 3, 1), i, Part::Close));
            hits.push((CellRect::new(end - 2, r.y + r.h - 1, 2, 1), i, Part::Corner));
        }
    }
}

/// Keep a note on a screen `cols` x `rows`, below the bar.
fn clamp(r: CellRect, cols: i32, rows: i32) -> CellRect {
    let w = r.w.min(cols - 2).max(14);
    let h = r.h.min(rows - 4).max(4);
    CellRect::new(r.x.clamp(1, (cols - w - 1).max(1)), r.y.clamp(2, (rows - h - 1).max(2)), w, h)
}

impl Nan {
    /// mod+y: a new note, to write in at once.
    pub fn new_note(&mut self) {
        let (cols, rows) = self.screens.first().map(|s| (s.cols, s.rows)).unwrap_or((120, 40));
        let k = self.notes.list.len() as i32 % 6;
        let rect = clamp(CellRect::new(cols - 36 - k * 3, 3 + k * 2, 30, 9), cols, rows);
        let color = self.notes.list.len() % COLORS.len();
        self.notes.list.push(Note { rect, color, text: String::new() });
        self.notes.edit = Some(self.notes.list.len() - 1);
        self.notes.save();
    }

    fn note_cell(&self) -> Option<(i32, i32)> {
        let s = self.screens.first()?;
        if self.screen_at(self.pointer_loc) != Some(0) || self.space.element_under(self.pointer_loc).is_some() {
            return None;
        }
        use smithay::wayland::shell::wlr_layer::Layer;
        if self.layer_surface_under(self.pointer_loc, &[Layer::Overlay, Layer::Top]).is_some() {
            return None;
        }
        let local = self.pointer_loc - s.origin.to_f64();
        Some(((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32))
    }

    /// A press: on a note it writes, moves, sizes, recolours or deletes;
    /// elsewhere writing stops. True when it was on a note.
    pub fn notes_press(&mut self, button: u32) -> bool {
        if self.modal_open() || self.notes.list.is_empty() {
            return false;
        }
        let Some((col, row)) = self.note_cell() else {
            self.notes.edit = None;
            return false;
        };
        let Some((i, part)) = self.notes.hit(col, row) else {
            if self.notes.edit.take().is_some() {
                self.notes.save();
            }
            return false;
        };
        if button != 0x110 {
            return true;
        }
        let n = &mut self.notes;
        match part {
            Part::Close => {
                n.list.remove(i);
                n.edit = None;
                n.save();
            }
            Part::Color => {
                n.list[i].color = (n.list[i].color + 1) % COLORS.len();
                n.save();
            }
            Part::Strip | Part::Corner => {
                // to the top, and held
                let note = n.list.remove(i);
                n.list.push(note);
                let j = n.list.len() - 1;
                n.edit = n.edit.map(|e| if e == i { j } else if e > i { e - 1 } else { e });
                n.drag = Some(Drag { note: j, resize: part == Part::Corner, from: (col, row), start: n.list[j].rect });
            }
            Part::Body => n.edit = Some(i),
        }
        true
    }

    pub fn notes_motion(&mut self) {
        let Some(s) = self.screens.first() else { return };
        let (cols, rows) = (s.cols, s.rows);
        let local = self.pointer_loc - s.origin.to_f64();
        let (col, row) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        let n = &mut self.notes;
        let Some(d) = &n.drag else { return };
        let (dx, dy) = (col - d.from.0, row - d.from.1);
        let r = d.start;
        let r = if d.resize { CellRect::new(r.x, r.y, r.w + dx, r.h + dy) } else { CellRect::new(r.x + dx, r.y + dy, r.w, r.h) };
        let i = d.note;
        n.list[i].rect = clamp(r, cols, rows);
    }

    pub fn notes_release(&mut self) {
        if self.notes.drag.take().is_some() {
            self.notes.save();
        }
    }

    /// A key while writing in a note.
    /// ctrl+arrows move the note, ctrl+shift+arrows size it, ctrl+space
    /// gives it the next colour, ctrl+Delete throws it away.
    pub fn note_key(&mut self, sym: Keysym, ch: Option<char>, ctrl: bool, shift: bool) {
        let (cols, rows) = self.screens.first().map_or((80, 24), |s| (s.cols, s.rows));
        let n = &mut self.notes;
        let Some(i) = n.edit.filter(|&i| i < n.list.len()) else {
            n.edit = None;
            return;
        };
        if ctrl {
            let (dx, dy) = match sym {
                Keysym::Left => (-2, 0),
                Keysym::Right => (2, 0),
                Keysym::Up => (0, -1),
                Keysym::Down => (0, 1),
                _ => (0, 0),
            };
            let r = n.list[i].rect;
            match sym {
                Keysym::Delete => {
                    n.list.remove(i);
                    n.edit = None;
                }
                Keysym::space => n.list[i].color = (n.list[i].color + 1) % COLORS.len(),
                _ if (dx, dy) != (0, 0) && shift => n.list[i].rect = clamp(CellRect::new(r.x, r.y, r.w + dx, r.h + dy), cols, rows),
                _ if (dx, dy) != (0, 0) => n.list[i].rect = clamp(CellRect::new(r.x + dx, r.y + dy, r.w, r.h), cols, rows),
                _ => return,
            }
            n.save();
            return;
        }
        match sym {
            Keysym::Escape => {
                n.edit = None;
                n.save();
                return;
            }
            Keysym::Return | Keysym::KP_Enter => n.list[i].text.push('\n'),
            Keysym::BackSpace => {
                n.list[i].text.pop();
            }
            _ => match ch.filter(|c| !c.is_control()) {
                Some(c) => n.list[i].text.push(c),
                None => return,
            },
        }
        n.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_round_trip_and_wrap() {
        let list = vec![
            Note { rect: CellRect::new(10, 6, 30, 9), color: 2, text: "süt al\n\nsonra ara".into() },
            Note { rect: CellRect::new(50, 4, 20, 5), color: 0, text: String::new() },
        ];
        assert_eq!(parse(&write(&list)), list);
        assert_eq!(lines("bir iki üç dört", 8), ["bir iki", "üç dört"]);
        assert_eq!(lines("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(clamp(CellRect::new(-5, 0, 300, 2), 100, 40), CellRect::new(1, 2, 98, 4));
    }
}
