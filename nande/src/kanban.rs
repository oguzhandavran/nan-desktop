//! A kanban to-do board (mod+shift+t): columns of cards, kept as markdown
//! in ~/.config/nande/kanban.md (a "## heading" per column, "- " per card),
//! so any editor can change it too.
//!
//! Keys: ←→/h l column, ↑↓/j k card, H L (or [ ]) move the card to the
//! column beside, J K move it down/up, space sends it on to the next
//! column, n adds a card, enter edits, x deletes, esc closes. The mouse
//! picks a card and drags it to another column.

use std::cell::RefCell;

use smithay::input::keyboard::Keysym;

use crate::desktop::{ACCENT, BG, FAINT, FG, LINE, SUBTLE, YELLOW};
use crate::grid::{CellRect, Grid, Line};
use crate::state::Nan;

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub name: String,
    pub cards: Vec<String>,
}

pub struct Board {
    pub cols: Vec<Column>,
    pub col: usize,
    pub card: usize,
    /// typing: (text, the card being edited or None for a new one)
    pub input: Option<(String, Option<usize>)>,
    /// a card held by the mouse: (column, card)
    pub held: Option<(usize, usize)>,
    /// click targets of the last frame: (rect, column, card or None for the column)
    pub hits: RefCell<Vec<(CellRect, usize, Option<usize>)>>,
}

pub fn path() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config/nande/kanban.md"))
}

pub fn parse(text: &str) -> Vec<Column> {
    let mut cols: Vec<Column> = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if let Some(h) = l.strip_prefix("## ") {
            cols.push(Column { name: h.trim().to_string(), cards: Vec::new() });
        } else if let Some(c) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
            let c = c.trim_start_matches("[ ] ").trim_start_matches("[x] ").trim();
            if c.is_empty() {
                continue;
            }
            if cols.is_empty() {
                cols.push(Column { name: crate::i18n::t("To do").into(), cards: Vec::new() });
            }
            cols.last_mut().unwrap().cards.push(c.to_string());
        }
    }
    if cols.is_empty() {
        cols = ["To do", "Doing", "Done"].iter().map(|n| Column { name: crate::i18n::t(n).into(), cards: Vec::new() }).collect();
    }
    cols
}

pub fn write(cols: &[Column]) -> String {
    let mut out = String::from("# NaNDE kanban\n");
    for c in cols {
        out.push_str(&format!("\n## {}\n", c.name));
        for card in &c.cards {
            out.push_str(&format!("- {card}\n"));
        }
    }
    out
}

impl Board {
    pub fn open() -> Self {
        let text = path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        Board { cols: parse(&text), col: 0, card: 0, input: None, held: None, hits: RefCell::default() }
    }

    fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(&p, write(&self.cols)) {
            tracing::warn!("kanban: {}: {e}", p.display());
        }
    }

    fn clamp(&mut self) {
        self.col = self.col.min(self.cols.len().saturating_sub(1));
        let n = self.cols.get(self.col).map(|c| c.cards.len()).unwrap_or(0);
        self.card = self.card.min(n.saturating_sub(1));
    }

    /// Move card (col, i) to column `to`, at `at` (None: the end); it stays picked.
    pub fn move_card(&mut self, col: usize, i: usize, to: usize, at: Option<usize>) {
        if col >= self.cols.len() || to >= self.cols.len() || i >= self.cols[col].cards.len() {
            return;
        }
        let c = self.cols[col].cards.remove(i);
        let at = at.unwrap_or(self.cols[to].cards.len()).min(self.cols[to].cards.len());
        self.cols[to].cards.insert(at, c);
        self.col = to;
        self.card = at;
        self.save();
    }

    pub fn hit(&self, col: i32, row: i32) -> Option<(usize, Option<usize>)> {
        self.hits.borrow().iter().rev().find(|(r, _, _)| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h).map(|h| (h.1, h.2))
    }
}

pub fn draw(g: &mut Grid, b: &Board) {
    let n = b.cols.len().max(1) as i32;
    let w = (n * 34 + 2).min(g.cols - 4);
    let h = (g.rows - 6).min(34);
    if w < 40 || h < 12 {
        return;
    }
    let r = CellRect::new((g.cols - w) / 2, (g.rows - h) / 2, w, h);
    g.fill(r, ' ', FG, BG);
    g.frame(r, Line::Single, LINE);
    g.text(r.x + 2, r.y, &format!(" {} ", crate::i18n::t("to-do")), SUBTLE, None, r.x + w - 2);
    let mut hits = b.hits.borrow_mut();
    hits.clear();
    let cw = (w - 2) / n;
    let last = b.cols.len().saturating_sub(1);
    for (ci, col) in b.cols.iter().enumerate() {
        let x0 = r.x + 1 + ci as i32 * cw;
        let inner = CellRect::new(x0 + 1, r.y + 1, cw - 2, h - 4);
        hits.push((CellRect::new(x0, r.y + 1, cw, h - 2), ci, None));
        if ci > 0 {
            for y in r.y + 1..r.y + h - 2 {
                g.put(x0, y, '│', LINE);
            }
        }
        let here = ci == b.col;
        let head = format!("{} · {}", col.name, col.cards.len());
        g.text(inner.x + 1, inner.y, &head, if here { ACCENT } else { SUBTLE }, None, inner.x + inner.w);
        for x in inner.x..inner.x + inner.w {
            g.put(x, inner.y + 1, if here { '━' } else { '─' }, if here { ACCENT } else { LINE });
        }
        // cards: wrapped, a bar on the left; the last column's look done
        let tw = (inner.w - 3).max(4) as usize;
        let mut y = inner.y + 3;
        let bottom = inner.y + inner.h;
        let first = if here && b.card > 0 {
            // keep the picked card on screen
            let mut need = 0;
            let mut skip = 0;
            for (k, c) in col.cards.iter().enumerate().take(b.card + 1).collect::<Vec<_>>().into_iter().rev() {
                need += crate::daily::wrap(c, tw).len() as i32 + 1;
                if need > inner.h - 3 {
                    skip = k + 1;
                    break;
                }
            }
            skip
        } else {
            0
        };
        if first > 0 {
            g.text(inner.x + inner.w - 2, inner.y + 2, "↑", FAINT, None, inner.x + inner.w);
        }
        for (k, card) in col.cards.iter().enumerate().skip(first) {
            let lines = crate::daily::wrap(card, tw);
            if y + lines.len() as i32 > bottom {
                g.text(inner.x + inner.w - 2, bottom, "↓", FAINT, None, inner.x + inner.w);
                break;
            }
            let picked = here && k == b.card && b.input.as_ref().is_none_or(|i| i.1 != Some(k));
            let held = b.held == Some((ci, k));
            let done = ci == last && b.cols.len() > 1;
            let (fg, bg) = if held {
                (BG, YELLOW)
            } else if picked {
                (FG, LINE)
            } else {
                (if done { FAINT } else { FG }, BG)
            };
            if picked || held {
                g.fill(CellRect::new(inner.x, y, inner.w, lines.len() as i32), ' ', fg, bg);
            }
            for (j, l) in lines.iter().enumerate() {
                g.put_bg(inner.x, y + j as i32, '▌', if held { YELLOW } else if picked { ACCENT } else if done { FAINT } else { SUBTLE }, bg);
                g.text(inner.x + 2, y + j as i32, l, fg, Some(bg), inner.x + inner.w);
            }
            hits.push((CellRect::new(inner.x, y, inner.w, lines.len() as i32), ci, Some(k)));
            y += lines.len() as i32 + 1;
        }
        if col.cards.is_empty() {
            g.text(inner.x + 1, inner.y + 3, crate::i18n::t("empty"), FAINT, None, inner.x + inner.w);
        }
        // a new card typed into this column, or the edited one
        if let Some((text, None)) = &b.input {
            if here && y < bottom {
                let x = g.text(inner.x, y, "› ", ACCENT, None, inner.x + inner.w);
                let x = g.text(x, y, text, FG, None, inner.x + inner.w);
                g.put_bg(x.min(inner.x + inner.w - 1), y, ' ', BG, FG);
            }
        }
    }
    let hint = match &b.input {
        Some((text, Some(_))) => format!("{}: {text}█", crate::i18n::t("edit")),
        Some(_) => crate::i18n::t("enter add   esc cancel").to_string(),
        None => crate::i18n::t("n new  enter edit  x delete  H/L move  space next column  J/K order  drag with the mouse  esc close").to_string(),
    };
    for x in r.x + 1..r.x + w - 1 {
        g.put(x, r.y + h - 3, '─', LINE);
    }
    g.text(r.x + 2, r.y + h - 2, &hint, SUBTLE, None, r.x + w - 2);
}

impl Nan {
    pub fn toggle_kanban(&mut self) {
        self.kanban = match self.kanban.take() {
            Some(_) => None,
            None => Some(Board::open()),
        };
    }

    pub fn kanban_key(&mut self, sym: Keysym, ch: Option<char>) {
        let Some(b) = self.kanban.as_mut() else { return };
        if let Some((text, editing)) = b.input.as_mut() {
            match sym {
                Keysym::Escape => b.input = None,
                Keysym::Return | Keysym::KP_Enter => {
                    let t = text.trim().to_string();
                    let editing = *editing;
                    b.input = None;
                    match editing {
                        Some(i) if t.is_empty() => {
                            b.cols[b.col].cards.remove(i);
                        }
                        Some(i) => b.cols[b.col].cards[i] = t,
                        None if !t.is_empty() => {
                            b.cols[b.col].cards.push(t);
                            b.card = b.cols[b.col].cards.len() - 1;
                        }
                        None => {}
                    }
                    b.clamp();
                    b.save();
                }
                Keysym::BackSpace => {
                    text.pop();
                }
                _ => {
                    if let Some(c) = ch.filter(|c| !c.is_control()) {
                        text.push(c);
                    }
                }
            }
            return;
        }
        let (col, card) = (b.col, b.card);
        let has = b.cols.get(col).is_some_and(|c| card < c.cards.len());
        let ncols = b.cols.len();
        match sym {
            Keysym::Escape | Keysym::q => self.kanban = None,
            Keysym::Left | Keysym::h => {
                b.col = col.saturating_sub(1);
                b.clamp();
            }
            Keysym::Right | Keysym::l => {
                b.col = (col + 1).min(ncols - 1);
                b.clamp();
            }
            Keysym::Up | Keysym::k => b.card = card.saturating_sub(1),
            Keysym::Down | Keysym::j => {
                b.card += 1;
                b.clamp();
            }
            Keysym::H | Keysym::bracketleft if has && col > 0 => b.move_card(col, card, col - 1, None),
            Keysym::L | Keysym::bracketright if has && col + 1 < ncols => b.move_card(col, card, col + 1, None),
            Keysym::space if has && col + 1 < ncols => {
                b.move_card(col, card, col + 1, None);
                // stay in this column, on the next card
                b.col = col;
                b.clamp();
            }
            Keysym::K if has && card > 0 => b.move_card(col, card, col, Some(card - 1)),
            Keysym::J if has => b.move_card(col, card, col, Some(card + 1)),
            Keysym::n | Keysym::a | Keysym::plus => b.input = Some((String::new(), None)),
            Keysym::Return | Keysym::e if has => b.input = Some((b.cols[col].cards[card].clone(), Some(card))),
            Keysym::x | Keysym::Delete if has => {
                b.cols[col].cards.remove(card);
                b.clamp();
                b.save();
            }
            _ => {}
        }
    }

    fn kanban_cell(&self) -> Option<(i32, i32)> {
        let s = self.screens.get(self.active)?;
        let local = self.pointer_loc - s.origin.to_f64();
        Some(((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32))
    }

    /// A press while the board is open: pick (and hold) a card; outside
    /// the board closes it.
    pub fn kanban_press(&mut self) -> bool {
        let Some(cell) = self.kanban_cell() else { return false };
        let Some(b) = self.kanban.as_mut() else { return false };
        match b.hit(cell.0, cell.1) {
            Some((col, Some(card))) => {
                b.col = col;
                b.card = card;
                b.held = Some((col, card));
            }
            Some((col, None)) => {
                b.col = col;
                b.clamp();
            }
            None => self.kanban = None,
        }
        true
    }

    /// The release: a held card dropped on another column (or card) moves there.
    pub fn kanban_release(&mut self) {
        let Some(cell) = self.kanban_cell() else { return };
        let Some(b) = self.kanban.as_mut() else { return };
        let Some((col, card)) = b.held.take() else { return };
        match b.hit(cell.0, cell.1) {
            Some((to, Some(at))) if (to, at) != (col, card) => b.move_card(col, card, to, Some(at)),
            Some((to, None)) if to != col => b.move_card(col, card, to, None),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn board_round_trips_and_moves() {
        let text = "# x\n\n## To do\n- a\n- [ ] b\n\n## Doing\n\n## Done\n- c\n";
        let cols = parse(text);
        assert_eq!(cols.len(), 3);
        assert_eq!(cols[0].cards, ["a", "b"]);
        assert_eq!(parse(&write(&cols)), cols);
        let mut b = Board { cols, col: 0, card: 0, input: None, held: None, hits: RefCell::default() };
        // not saved in tests: HOME may be real, so keep the move in memory
        let c = b.cols[0].cards.remove(1);
        b.cols[1].cards.push(c);
        assert_eq!(b.cols[1].cards, ["b"]);
        assert_eq!(parse("- loose\n")[0].cards, ["loose"]);
    }
}
