//! Code folding by indentation: a line followed by more deeply indented
//! lines can hide them (ctrl+shift+[ or F9), and show them again
//! (ctrl+shift+] or F9; shift+F9 opens every fold).

use super::{disp, Editor};

impl Editor {
    fn indent_of(&self, r: usize) -> Option<usize> {
        let line = &self.lines[r];
        let n = line.chars().take_while(|c| *c == ' ' || *c == '\t').count();
        (n < line.chars().count()).then(|| disp(line, n))
    }

    /// The lines a fold at `r` would hide: (r, last hidden line), if any.
    /// Blank lines inside belong to it; blank lines at its end do not.
    pub fn fold_range(&self, r: usize) -> Option<(usize, usize)> {
        let base = self.indent_of(r)?;
        let mut end = r;
        for k in r + 1..self.lines.len() {
            match self.indent_of(k) {
                Some(i) if i <= base => break,
                Some(_) => end = k,
                None => {}
            }
        }
        (end > r).then_some((r, end))
    }

    /// Whether line `r` is hidden in a fold.
    pub fn hidden(&self, r: usize) -> bool {
        self.folds.iter().any(|&(a, b)| a < r && r <= b)
    }

    /// The fold that starts at `r` and how many lines it hides.
    pub fn folded_at(&self, r: usize) -> Option<usize> {
        self.folds.iter().find(|f| f.0 == r).map(|f| f.1 - f.0)
    }

    /// Fold the block the cursor is in: its own line's, else the nearest
    /// one above that holds it. The cursor goes to the fold's first line.
    pub fn fold(&mut self) {
        let r = self.cur.0;
        let pick = (0..=r).rev().find_map(|h| self.fold_range(h).filter(|&(_, b)| b >= r && !self.folds.contains(&(h, b))));
        let Some((a, b)) = pick else {
            self.message = Some(("nothing to fold here".into(), false));
            return;
        };
        // folds inside it are kept, so they come back when it opens
        self.folds.push((a, b));
        self.folds.sort();
        self.extra.clear();
        self.anchor = None;
        self.cur = (a, self.cur.1.min(super::len(&self.lines[a])));
    }

    /// Open the fold on the cursor's line; true when there was one.
    pub fn unfold(&mut self) -> bool {
        let r = self.cur.0;
        let before = self.folds.len();
        self.folds.retain(|f| f.0 != r);
        before != self.folds.len()
    }

    pub fn toggle_fold(&mut self) {
        if !self.unfold() {
            self.fold();
        }
    }

    /// Keep folds in step with an edit that took the line count from
    /// `before` lines, at line `row`: folds below move, the one edited opens.
    pub(super) fn folds_after_edit(&mut self, row: usize, before: usize) {
        if self.folds.is_empty() {
            return;
        }
        let d = self.lines.len() as isize - before as isize;
        if d != 0 {
            self.folds.retain(|&(a, b)| b < row || a > row);
            for f in self.folds.iter_mut().filter(|f| f.0 > row) {
                f.0 = (f.0 as isize + d).max(0) as usize;
                f.1 = (f.1 as isize + d).max(0) as usize;
            }
        }
        // a fold whose lines no longer belong together opens
        let folds = std::mem::take(&mut self.folds);
        self.folds = folds.into_iter().filter(|&(a, b)| a < self.lines.len() && self.fold_range(a).is_some_and(|(_, e)| e >= b)).collect();
        self.reveal();
    }

    /// A cursor that ended up in a hidden line opens the folds around it.
    pub(super) fn reveal(&mut self) {
        let rows: Vec<usize> = self.carets().iter().map(|c| c.cur.0).collect();
        self.folds.retain(|&(a, b)| !rows.iter().any(|&r| a < r && r <= b));
    }

    /// The next line shown after `r` going down (or up), skipping folds.
    pub(super) fn visible_step(&self, r: usize, down: bool) -> Option<usize> {
        let mut k = r;
        loop {
            k = if down { k + 1 } else { k.checked_sub(1)? };
            if k >= self.lines.len() {
                return None;
            }
            if !self.hidden(k) {
                return Some(k);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::Editor;
    use std::path::PathBuf;

    fn ed(text: &str) -> Editor {
        Editor::from_text(PathBuf::from("/tmp/x"), text, None)
    }

    const CODE: &str = "fn a() {\n    one;\n\n    two;\n}\nfn b() {\n    three;\n}\n";

    #[test]
    fn folds_by_indent() {
        let e = ed(CODE);
        assert_eq!(e.fold_range(0), Some((0, 3)));
        assert_eq!(e.fold_range(1), None);
        assert_eq!(e.fold_range(4), None);
    }

    #[test]
    fn fold_hides_and_moves_skip() {
        let mut e = ed(CODE);
        e.cur = (3, 2);
        e.fold();
        assert_eq!(e.cur.0, 0);
        assert!(e.hidden(2) && !e.hidden(4));
        assert_eq!(e.folded_at(0), Some(3));
        assert_eq!(e.visible_step(0, true), Some(4));
        assert_eq!(e.visible_step(4, false), Some(0));
        e.toggle_fold();
        assert!(e.folds.is_empty());
    }

    #[test]
    fn edits_shift_or_open_folds() {
        let mut e = ed(CODE);
        e.cur = (5, 0);
        e.fold();
        assert_eq!(e.folds, vec![(5, 6)]);
        // a line added above moves the fold down
        e.cur = (0, 0);
        let before = e.lines.len();
        e.insert("// top\n");
        e.folds_after_edit(0, before);
        assert_eq!(e.folds, vec![(6, 7)]);
        // a cursor landing inside opens it
        e.cur = (7, 0);
        e.reveal();
        assert!(e.folds.is_empty());
    }
}
