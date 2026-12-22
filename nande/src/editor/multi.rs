//! More than one cursor: ctrl+d adds the next match of the selection,
//! alt+click adds a cursor, alt+shift+up/down add one in the same column
//! (shift+arrows then select a block). Typing, deleting, enter, tab and
//! paste happen at every cursor; moves move them all.

use super::{byte, disp, len, EditKind, Editor, Pos};

/// One cursor besides the main one, with its selection start and the
/// column vertical moves aim for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Caret {
    pub cur: Pos,
    pub anchor: Option<Pos>,
    pub want: usize,
}

impl Caret {
    /// Its selection, start before end.
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        (a != self.cur).then(|| if a < self.cur { (a, self.cur) } else { (self.cur, a) })
    }
}

/// Where `p` (at or after `b`) ends up once the text up to `b` became text up to `e`.
fn shift(p: Pos, b: Pos, e: Pos) -> Pos {
    if p.0 == b.0 {
        (e.0, e.1 + p.1.saturating_sub(b.1))
    } else {
        ((p.0 as isize + e.0 as isize - b.0 as isize).max(0) as usize, p.1)
    }
}

impl Editor {
    pub(super) fn primary(&self) -> Caret {
        Caret { cur: self.cur, anchor: self.anchor, want: self.want }
    }

    fn set_primary(&mut self, c: Caret) {
        self.cur = c.cur;
        self.anchor = c.anchor;
        self.want = c.want;
    }

    /// Every cursor, the main one first.
    pub fn carets(&self) -> Vec<Caret> {
        let mut all = vec![self.primary()];
        all.extend(self.extra.iter().copied());
        all
    }

    /// Cursors on the same spot become one; the main one stays.
    fn merge_carets(&mut self) {
        let main = self.cur;
        let mut seen = vec![main];
        self.extra.retain(|c| {
            if seen.contains(&c.cur) {
                false
            } else {
                seen.push(c.cur);
                true
            }
        });
        self.extra.sort_by_key(|c| c.cur);
    }

    /// Run a move (or any cursor-only change) for each cursor in turn.
    pub(super) fn each_caret(&mut self, f: impl Fn(&mut Self)) {
        let main = self.primary();
        let mut extra = std::mem::take(&mut self.extra);
        for c in extra.iter_mut() {
            self.set_primary(*c);
            f(self);
            *c = self.primary();
        }
        self.set_primary(main);
        f(self);
        self.extra = extra;
        self.merge_carets();
    }

    /// Replace the text from `a` to `b` with `s`; where `s` ends.
    fn splice(&mut self, a: Pos, b: Pos, s: &str) -> Pos {
        let tail = self.lines[b.0][byte(&self.lines[b.0], b.1)..].to_string();
        let ba = byte(&self.lines[a.0], a.1);
        self.lines[a.0].truncate(ba);
        self.lines.drain(a.0 + 1..=b.0);
        let mut parts = s.split('\n');
        self.lines[a.0].push_str(parts.next().unwrap_or(""));
        let mut r = a.0;
        for p in parts {
            r += 1;
            self.lines.insert(r, p.to_string());
        }
        let c = len(&self.lines[r]);
        self.lines[r].push_str(&tail);
        (r, c)
    }

    /// One edit at every cursor. `f` gives, from the text as it was, the
    /// range to replace and what goes there (None: nothing at this one).
    /// Later edits go first, so earlier ranges stay where they were.
    pub(super) fn edit_all(&mut self, kind: EditKind, f: impl Fn(&Self, usize, &Caret) -> Option<(Pos, Pos, String)>) {
        let carets = self.carets();
        let mut plans: Vec<(usize, Pos, Pos, String)> =
            carets.iter().enumerate().map(|(i, c)| f(self, i, c).map(|(a, b, s)| (i, a, b, s)).unwrap_or((i, c.cur, c.cur, String::new()))).collect();
        if plans.iter().all(|(_, a, b, s)| a == b && s.is_empty()) {
            return;
        }
        self.checkpoint(kind);
        plans.sort_by_key(|p| std::cmp::Reverse((p.1, p.2)));
        let mut done: Vec<(usize, Pos)> = Vec::new();
        let mut floor: Option<Pos> = None;
        for (i, a, mut b, s) in plans {
            // ranges that run into the next one are cut short; swallowed ones merge
            if let Some(fl) = floor {
                b = b.min(fl);
                if a > b {
                    continue;
                }
            }
            let e = self.splice(a, b, &s);
            for d in done.iter_mut() {
                d.1 = shift(d.1, b, e);
            }
            done.push((i, e));
            floor = Some(a);
        }
        done.sort_by_key(|d| d.0);
        let caret = |p: Pos, lines: &[String]| Caret { cur: p, anchor: None, want: disp(&lines[p.0], p.1) };
        let main = done.iter().find(|d| d.0 == 0).or(done.first()).map(|d| d.1).unwrap_or(self.cur);
        self.extra = done.iter().filter(|d| d.0 != 0).map(|d| caret(d.1, &self.lines)).collect();
        self.set_primary(caret(main, &self.lines));
        self.merge_carets();
    }

    /// Text typed (or pasted) at every cursor. A paste with as many lines as
    /// there are cursors gives each cursor its own line.
    pub(super) fn insert_all(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let parts: Vec<&str> = text.split('\n').collect();
        let carets = self.carets();
        let spread = carets.len() > 1 && parts.len() == carets.len();
        // the lines go to the cursors top to bottom
        let rank = |i: usize| carets.iter().filter(|c| c.cur < carets[i].cur).count();
        let kind = if text.contains('\n') || carets.iter().any(|c| c.selection().is_some()) { EditKind::Other } else { EditKind::Insert };
        self.edit_all(kind, |_, i, c| {
            let (a, b) = c.selection().unwrap_or((c.cur, c.cur));
            Some((a, b, if spread { parts[rank(i)].to_string() } else { text.clone() }))
        });
    }

    pub(super) fn backspace_all(&mut self, word: bool) {
        self.edit_all(EditKind::Delete, |e, _, c| match c.selection() {
            Some((a, b)) => Some((a, b, String::new())),
            None if c.cur == (0, 0) => None,
            None => Some((if word { e.word_left(c.cur) } else { e.step_left(c.cur) }, c.cur, String::new())),
        });
    }

    pub(super) fn delete_all(&mut self, word: bool) {
        self.edit_all(EditKind::Delete, |e, _, c| match c.selection() {
            Some((a, b)) => Some((a, b, String::new())),
            None => Some((c.cur, if word { e.word_right(c.cur) } else { e.step_right(c.cur) }, String::new())),
        });
    }

    pub(super) fn newline_all(&mut self) {
        self.edit_all(EditKind::Other, |e, _, c| {
            let (a, b) = c.selection().unwrap_or((c.cur, c.cur));
            let indent: String = e.lines[a.0].chars().take_while(|ch| *ch == ' ' || *ch == '\t').take(a.1).collect();
            Some((a, b, format!("\n{indent}")))
        });
    }

    pub(super) fn tab_all(&mut self) {
        self.edit_all(EditKind::Insert, |e, _, c| {
            let (a, b) = c.selection().unwrap_or((c.cur, c.cur));
            let s = if e.hard_tabs { "\t".to_string() } else { " ".repeat(super::TAB - disp(&e.lines[a.0], a.1) % super::TAB) };
            Some((a, b, s))
        });
    }

    /// Every selection's text, one per line, for ctrl+c / ctrl+x.
    pub(super) fn selected_all(&self) -> Option<String> {
        let mut sels: Vec<(Pos, Pos)> = self.carets().iter().filter_map(|c| c.selection()).collect();
        sels.sort();
        let parts: Vec<String> = sels.into_iter().map(|(a, b)| self.text_between(a, b)).collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    }

    fn text_between(&self, (r0, c0): Pos, (r1, c1): Pos) -> String {
        if r0 == r1 {
            let l = &self.lines[r0];
            return l[byte(l, c0)..byte(l, c1)].to_string();
        }
        let mut out = self.lines[r0][byte(&self.lines[r0], c0)..].to_string();
        for l in &self.lines[r0 + 1..r1] {
            out.push('\n');
            out.push_str(l);
        }
        out.push('\n');
        out.push_str(&self.lines[r1][..byte(&self.lines[r1], c1)]);
        out
    }

    /// The word around the cursor, as (start, end) columns, if it is on one.
    fn word_at(&self, (r, c): Pos) -> Option<(usize, usize)> {
        let chars: Vec<char> = self.lines[r].chars().collect();
        let is_word = |i: usize| chars.get(i).is_some_and(|ch| super::is_word(*ch));
        let at = if is_word(c) { c } else if c > 0 && is_word(c - 1) { c - 1 } else { return None };
        let mut a = at;
        while a > 0 && is_word(a - 1) {
            a -= 1;
        }
        let mut b = at;
        while is_word(b) {
            b += 1;
        }
        Some((a, b))
    }

    /// ctrl+d: select the word under the cursor; with a selection, add a
    /// cursor at its next match (after the last cursor, wrapping).
    pub fn add_next_match(&mut self) {
        let Some((a, b)) = self.selection() else {
            if let Some((s, e)) = self.word_at(self.cur) {
                self.anchor = Some((self.cur.0, s));
                self.cur = (self.cur.0, e);
                self.want = disp(&self.lines[self.cur.0], e);
            }
            return;
        };
        let needle = self.text_between(a, b);
        if needle.is_empty() {
            return;
        }
        let taken: Vec<Pos> = self.carets().iter().filter_map(|c| c.selection()).map(|s| s.0).collect();
        let from = self.carets().iter().map(|c| c.selection().map(|s| s.1).unwrap_or(c.cur)).max().unwrap_or(self.cur);
        let Some(start) = self.find_from(&needle, from, &taken) else {
            self.message = Some(("no more matches".into(), false));
            return;
        };
        let end = self.end_of(start, &needle);
        // the new match is the main cursor, so the view follows it
        self.extra.push(self.primary());
        self.set_primary(Caret { cur: end, anchor: Some(start), want: disp(&self.lines[end.0], end.1) });
        self.merge_carets();
    }

    /// Where `needle` (from a selection) ends when it starts at `p`.
    fn end_of(&self, p: Pos, needle: &str) -> Pos {
        let parts: Vec<&str> = needle.split('\n').collect();
        let last = parts.last().map(|s| len(s)).unwrap_or(0);
        if parts.len() == 1 {
            (p.0, p.1 + last)
        } else {
            (p.0 + parts.len() - 1, last)
        }
    }

    /// The next exact match of `needle` at or after `from`, wrapping, that
    /// no cursor holds yet.
    fn find_from(&self, needle: &str, from: Pos, taken: &[Pos]) -> Option<Pos> {
        let first = needle.split('\n').next().unwrap_or("");
        let n = self.lines.len();
        for k in 0..=n {
            let r = (from.0 + k) % n;
            let line = &self.lines[r];
            for (bi, _) in line.match_indices(first) {
                let c = line[..bi].chars().count();
                let p = (r, c);
                if (k == 0 && c < from.1) || taken.contains(&p) {
                    continue;
                }
                let end = self.end_of(p, needle);
                if end.0 < n && end.1 <= len(&self.lines[end.0]) && self.text_between(p, end) == needle {
                    return Some(p);
                }
            }
        }
        None
    }

    /// alt+click: a cursor more at `p`, or one fewer if there is one there.
    pub(super) fn toggle_caret(&mut self, p: Pos) {
        if let Some(i) = self.extra.iter().position(|c| c.cur == p) {
            self.extra.remove(i);
            return;
        }
        if p == self.cur {
            if let Some(c) = self.extra.pop() {
                self.set_primary(c);
            }
            return;
        }
        self.extra.push(self.primary());
        self.set_primary(Caret { cur: p, anchor: None, want: disp(&self.lines[p.0], p.1) });
        self.merge_carets();
    }

    /// alt+shift+up/down: a cursor more on the line above or below the
    /// outermost one, in the same column.
    pub(super) fn add_caret_vertical(&mut self, down: bool) {
        let carets = self.carets();
        let edge = if down { carets.iter().max_by_key(|c| c.cur) } else { carets.iter().min_by_key(|c| c.cur) };
        let Some(edge) = edge.copied() else { return };
        let r = if down { edge.cur.0 + 1 } else { edge.cur.0.wrapping_sub(1) };
        if r >= self.lines.len() {
            return;
        }
        let c = super::col_at(&self.lines[r], edge.want);
        self.extra.push(self.primary());
        self.set_primary(Caret { cur: (r, c), anchor: None, want: edge.want });
        self.merge_carets();
    }
}

#[cfg(test)]
mod tests {
    use super::super::Editor;
    use std::path::PathBuf;

    fn ed(text: &str) -> Editor {
        Editor::from_text(PathBuf::from("/tmp/x"), text, None)
    }

    #[test]
    fn ctrl_d_selects_then_adds_matches() {
        let mut e = ed("foo bar\nfoo baz foo\n");
        e.cur = (0, 1);
        e.add_next_match();
        assert_eq!(e.selected_text().as_deref(), Some("foo"));
        e.add_next_match();
        e.add_next_match();
        assert_eq!(e.extra.len(), 2);
        e.insert_all("qux");
        assert_eq!(e.text(), "qux bar\nqux baz qux\n");
        // a fourth press wraps around and finds nothing new
        e.anchor = Some((0, 0));
        e.cur = (0, 3);
        e.extra.clear();
        e.add_next_match();
        e.add_next_match();
        e.add_next_match();
        assert_eq!(e.extra.len(), 2);
    }

    #[test]
    fn typing_and_deleting_at_many_cursors() {
        let mut e = ed("ab\ncd\nef\n");
        e.go((0, 1), false, false);
        e.add_caret_vertical(true);
        e.add_caret_vertical(true);
        assert_eq!(e.carets().len(), 3);
        e.insert_all("X");
        assert_eq!(e.text(), "aXb\ncXd\neXf\n");
        e.backspace_all(false);
        e.backspace_all(false);
        assert_eq!(e.text(), "b\nd\nf\n");
        // backspace at a line start joins lines at every cursor
        e.backspace_all(false);
        assert_eq!(e.text(), "bdf\n");
        // a run of deleting is one undo step, at every cursor
        e.undo();
        assert_eq!(e.text(), "aXb\ncXd\neXf\n");
        assert!(e.extra.is_empty());
    }

    #[test]
    fn enter_and_column_selection() {
        let mut e = ed("one\ntwo\n");
        e.cur = (0, 0);
        e.add_caret_vertical(true);
        // shift+right twice at both: a two-column block
        e.each_caret(|e| {
            let to = e.step_right(e.cur);
            e.go(to, true, false);
        });
        e.each_caret(|e| {
            let to = e.step_right(e.cur);
            e.go(to, true, false);
        });
        assert_eq!(e.selected_all().as_deref(), Some("on\ntw"));
        e.newline_all();
        assert_eq!(e.text(), "\ne\n\no\n");
        assert_eq!(e.carets().len(), 2);
    }

    #[test]
    fn paste_spreads_lines_over_cursors() {
        let mut e = ed("a\nb\n");
        e.cur = (0, 1);
        e.toggle_caret((1, 1));
        e.insert_all("1\n2");
        assert_eq!(e.text(), "a1\nb2\n");
        // alt+click on a cursor takes it away
        e.toggle_caret((1, 2));
        assert_eq!(e.carets().len(), 1);
    }
}
