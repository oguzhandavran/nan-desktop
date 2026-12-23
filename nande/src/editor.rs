//! The built-in text editor: opens from the file manager (e), from the
//! viewer, or with the `edit [PATH]` action. Plain keys as in most
//! editors: shift selects, ctrl+s saves, ctrl+z undoes, ctrl+f finds.

use std::path::{Path, PathBuf};
use std::time::Instant;

use smithay::input::keyboard::Keysym;

use crate::grid::CellRect;
use crate::state::Nan;

mod fold;
pub mod lsp;
mod multi;
pub use multi::Caret;

const TAB: usize = 4;
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const UNDO_MAX: usize = 300;

/// Where the cursor is: a line and a char index in it.
pub type Pos = (usize, usize);

#[derive(Clone, Copy, PartialEq)]
enum EditKind {
    Insert,
    Delete,
    Other,
}

struct Snapshot {
    lines: Vec<String>,
    cur: Pos,
}

pub enum Prompt {
    Find(String),
    /// ctrl+h, first step: what to replace
    Replace(String),
    /// ctrl+h, second step: (what, with what)
    With(String, String),
    Goto(String),
    SaveAs(String),
    /// Unsaved text of this file was found: restore it? (when it was written)
    Recover(String),
    /// ctrl+o: a file to open in a new tab
    Open(String),
    /// ctrl+r: the files edited lately, a digit opens one
    Recent(Vec<PathBuf>),
}

pub struct Editor {
    pub path: PathBuf,
    pub lines: Vec<String>,
    pub cur: Pos,
    /// the display column vertical moves aim for
    want: usize,
    pub top: usize,
    pub left: usize,
    /// where shift-selection started
    pub anchor: Option<Pos>,
    pub dirty: bool,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: Option<(EditKind, Instant)>,
    pub prompt: Option<Prompt>,
    pub find: String,
    pub message: Option<(String, bool)>,
    /// esc once more closes without saving
    pub quit_armed: bool,
    crlf: bool,
    /// the file had no newline at its end
    no_eol: bool,
    /// tab inserts a tab when the file is indented with tabs
    hard_tabs: bool,
    /// the text area and the gutter width, from the last frame (for clicks)
    pub area: std::cell::Cell<(CellRect, i32)>,
    /// rows and columns the text area shows, from the last frame
    pub rows: std::cell::Cell<usize>,
    pub cols: std::cell::Cell<usize>,
    /// edited since the recovery file was last written
    unsynced: bool,
    recovery_at: Option<Instant>,
    /// recovered text waiting for an answer to Prompt::Recover
    recovered: Option<String>,
    /// a file to open in a new tab (ctrl+o, ctrl+r), for NaNDE to pick up
    pub open_request: Option<PathBuf>,
    /// long lines go on below (ctrl+l) instead of off the right edge
    pub wrap: bool,
    /// spaces as ·, tabs as →, trailing blanks marked (ctrl+.)
    pub show_ws: bool,
    /// cursors besides the main one
    pub extra: Vec<Caret>,
    /// folded blocks: the line that stays and the last one hidden
    pub folds: Vec<(usize, usize)>,
    /// what the language server says is wrong
    pub diags: Vec<lsp::Diag>,
    /// the completion list (ctrl+space)
    pub completion: Option<lsp::Completion>,
}

/// Display width of the first `col` chars of a line (tabs to the next stop).
pub fn disp(line: &str, col: usize) -> usize {
    let mut x = 0;
    for c in line.chars().take(col) {
        x = if c == '\t' { (x / TAB + 1) * TAB } else { x + 1 };
    }
    x
}

/// The char index whose cell covers display column `x`.
pub fn col_at(line: &str, x: usize) -> usize {
    let mut d = 0;
    for (i, c) in line.chars().enumerate() {
        let next = if c == '\t' { (d / TAB + 1) * TAB } else { d + 1 };
        if x < next {
            return i;
        }
        d = next;
    }
    line.chars().count()
}

fn byte(line: &str, col: usize) -> usize {
    line.char_indices().nth(col).map(|(b, _)| b).unwrap_or(line.len())
}

fn len(line: &str) -> usize {
    line.chars().count()
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Editor {
    pub fn open(path: PathBuf) -> Result<Self, String> {
        let (text, message) = match std::fs::metadata(&path) {
            Ok(m) if m.is_dir() => return Err("a folder, not a file".into()),
            Ok(m) if m.len() > MAX_BYTES => return Err("over 8 MB: too big for the built-in editor".into()),
            Ok(_) => {
                let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                if bytes.iter().take(8192).any(|b| *b == 0) {
                    return Err("not a text file".into());
                }
                let text = String::from_utf8(bytes).map_err(|_| "not UTF-8 text".to_string())?;
                (text, None)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut e = Self::from_text(path, "", Some(("new file".to_string(), false)));
                // new files end with a newline, as editors write them
                e.no_eol = false;
                return Ok(e);
            }
            Err(e) => return Err(e.to_string()),
        };
        Ok(Self::from_text(path, &text, message))
    }

    fn from_text(path: PathBuf, text: &str, message: Option<(String, bool)>) -> Self {
        let crlf = text.contains("\r\n");
        // an empty file has no final newline either
        let no_eol = !text.ends_with('\n');
        let mut lines: Vec<String> = text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect();
        // "a\nb\n" splits into a trailing empty line that is only the final newline
        if lines.len() > 1 && !no_eol && lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        let hard_tabs = lines.iter().filter(|l| l.starts_with('\t')).count() > lines.iter().filter(|l| l.starts_with("    ")).count();
        Editor {
            path,
            lines,
            cur: (0, 0),
            want: 0,
            top: 0,
            left: 0,
            anchor: None,
            dirty: false,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
            prompt: None,
            find: String::new(),
            message,
            quit_armed: false,
            crlf,
            no_eol,
            hard_tabs,
            area: std::cell::Cell::new((CellRect::new(0, 0, 0, 0), 0)),
            rows: std::cell::Cell::new(20),
            cols: std::cell::Cell::new(80),
            unsynced: false,
            recovery_at: None,
            recovered: None,
            open_request: None,
            wrap: false,
            show_ws: false,
            extra: Vec::new(),
            folds: Vec::new(),
            diags: Vec::new(),
            completion: None,
        }
    }

    pub fn text(&self) -> String {
        let nl = if self.crlf { "\r\n" } else { "\n" };
        let mut s = self.lines.join(nl);
        if !self.no_eol {
            s.push_str(nl);
        }
        s
    }

    /// Write next to the file, then rename over it: a crash never leaves half a file.
    pub fn save(&mut self) -> Result<(), String> {
        let dir = self.path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let name = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
        let tmp = dir.join(format!(".{name}.nande-save"));
        std::fs::write(&tmp, self.text()).map_err(|e| e.to_string())?;
        if let Ok(m) = std::fs::metadata(&self.path) {
            let _ = std::fs::set_permissions(&tmp, m.permissions());
        }
        // follow a symlink: replace what it points at, keep the link
        let target = std::fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        std::fs::rename(&tmp, &target).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })?;
        self.dirty = false;
        self.quit_armed = false;
        self.drop_recovery();
        Ok(())
    }

    // ── undo ──

    /// Remember the text before an edit; runs of typing or deleting are one step.
    fn checkpoint(&mut self, kind: EditKind) {
        let now = Instant::now();
        let joins = matches!(self.last_edit, Some((k, t)) if k == kind && kind != EditKind::Other && now.duration_since(t).as_millis() < 1000);
        if !joins {
            self.undo.push(Snapshot { lines: self.lines.clone(), cur: self.cur });
            if self.undo.len() > UNDO_MAX {
                self.undo.remove(0);
            }
        }
        self.last_edit = Some((kind, now));
        self.redo.clear();
        self.dirty = true;
        self.quit_armed = false;
        self.unsynced = true;
    }

    pub fn undo(&mut self) {
        self.unsynced = true;
        if let Some(s) = self.undo.pop() {
            self.redo.push(Snapshot { lines: std::mem::replace(&mut self.lines, s.lines), cur: self.cur });
            self.cur = s.cur;
            self.after_jump();
        }
    }

    pub fn redo(&mut self) {
        self.unsynced = true;
        if let Some(s) = self.redo.pop() {
            self.undo.push(Snapshot { lines: std::mem::replace(&mut self.lines, s.lines), cur: self.cur });
            self.cur = s.cur;
            self.after_jump();
        }
    }

    fn after_jump(&mut self) {
        // other cursors and folds do not survive undo
        self.extra.clear();
        self.folds.clear();
        self.cur.0 = self.cur.0.min(self.lines.len() - 1);
        self.cur.1 = self.cur.1.min(len(&self.lines[self.cur.0]));
        self.anchor = None;
        self.last_edit = None;
        self.dirty = true;
        self.want = disp(&self.lines[self.cur.0], self.cur.1);
    }

    // ── selection ──

    /// The selection, start before end.
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        (a != self.cur).then(|| if a < self.cur { (a, self.cur) } else { (self.cur, a) })
    }

    pub fn selected_text(&self) -> Option<String> {
        let ((r0, c0), (r1, c1)) = self.selection()?;
        if r0 == r1 {
            let l = &self.lines[r0];
            return Some(l[byte(l, c0)..byte(l, c1)].to_string());
        }
        let mut out = self.lines[r0][byte(&self.lines[r0], c0)..].to_string();
        for l in &self.lines[r0 + 1..r1] {
            out.push('\n');
            out.push_str(l);
        }
        out.push('\n');
        out.push_str(&self.lines[r1][..byte(&self.lines[r1], c1)]);
        Some(out)
    }

    fn delete_selection(&mut self) -> bool {
        let Some(((r0, c0), (r1, c1))) = self.selection() else {
            self.anchor = None;
            return false;
        };
        let tail = self.lines[r1][byte(&self.lines[r1], c1)..].to_string();
        let b0 = byte(&self.lines[r0], c0);
        self.lines[r0].truncate(b0);
        self.lines[r0].push_str(&tail);
        self.lines.drain(r0 + 1..=r1);
        self.cur = (r0, c0);
        self.anchor = None;
        true
    }

    pub fn select_all(&mut self) {
        self.anchor = Some((0, 0));
        let last = self.lines.len() - 1;
        self.cur = (last, len(&self.lines[last]));
    }

    // ── edits ──

    pub fn insert(&mut self, text: &str) {
        self.checkpoint(if text.contains('\n') || self.selection().is_some() { EditKind::Other } else { EditKind::Insert });
        self.delete_selection();
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let (row, col) = self.cur;
        let b = byte(&self.lines[row], col);
        let tail = self.lines[row].split_off(b);
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        self.lines[row].push_str(first);
        let mut r = row;
        for p in parts {
            r += 1;
            self.lines.insert(r, p.to_string());
        }
        let c = len(&self.lines[r]);
        self.lines[r].push_str(&tail);
        self.cur = (r, c);
        self.want = disp(&self.lines[r], c);
    }

    /// Enter: a new line indented like this one.
    pub fn newline(&mut self) {
        let indent: String = self.lines[self.cur.0].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let indent: String = indent.chars().take(self.cur.1).collect();
        self.insert(&format!("\n{indent}"));
    }

    pub fn tab(&mut self) {
        if self.hard_tabs {
            self.insert("\t");
        } else {
            let n = TAB - disp(&self.lines[self.cur.0], self.cur.1) % TAB;
            self.insert(&" ".repeat(n));
        }
    }

    /// shift+tab: take one indent off the line.
    pub fn dedent(&mut self) {
        let line = &self.lines[self.cur.0];
        let n = if line.starts_with('\t') { 1 } else { line.chars().take(TAB).take_while(|c| *c == ' ').count() };
        if n == 0 {
            return;
        }
        self.checkpoint(EditKind::Other);
        let b = byte(&self.lines[self.cur.0], n);
        self.lines[self.cur.0].drain(..b);
        self.cur.1 = self.cur.1.saturating_sub(n);
        self.anchor = None;
    }

    pub fn backspace(&mut self, word: bool) {
        if self.selection().is_some() {
            self.checkpoint(EditKind::Other);
            self.delete_selection();
            return;
        }
        if self.cur == (0, 0) {
            return;
        }
        self.checkpoint(EditKind::Delete);
        let to = if word { self.word_left(self.cur) } else { self.step_left(self.cur) };
        self.anchor = Some(to);
        self.delete_selection();
        self.want = disp(&self.lines[self.cur.0], self.cur.1);
    }

    pub fn delete(&mut self, word: bool) {
        if self.selection().is_some() {
            self.checkpoint(EditKind::Other);
            self.delete_selection();
            return;
        }
        let to = if word { self.word_right(self.cur) } else { self.step_right(self.cur) };
        if to == self.cur {
            return;
        }
        self.checkpoint(EditKind::Delete);
        self.anchor = Some(to);
        self.delete_selection();
    }

    /// ctrl+k: the whole line goes (to the clipboard, returned).
    pub fn cut_line(&mut self) -> String {
        self.checkpoint(EditKind::Other);
        self.anchor = None;
        let row = self.cur.0;
        let text = if self.lines.len() == 1 {
            std::mem::take(&mut self.lines[0])
        } else {
            self.lines.remove(row)
        };
        self.cur.0 = row.min(self.lines.len() - 1);
        self.cur.1 = self.cur.1.min(len(&self.lines[self.cur.0]));
        text + "\n"
    }

    /// ctrl+shift+d: the line (or the selection) once more.
    pub fn duplicate(&mut self) {
        if let Some(t) = self.selected_text() {
            let end = self.selection().map(|s| s.1).unwrap_or(self.cur);
            self.anchor = None;
            self.cur = end;
            self.insert(&t);
            return;
        }
        self.checkpoint(EditKind::Other);
        let line = self.lines[self.cur.0].clone();
        self.lines.insert(self.cur.0 + 1, line);
        self.cur.0 += 1;
    }

    // ── moves ──

    fn step_left(&self, (r, c): Pos) -> Pos {
        if c > 0 {
            (r, c - 1)
        } else if r > 0 {
            (r - 1, len(&self.lines[r - 1]))
        } else {
            (r, c)
        }
    }

    fn step_right(&self, (r, c): Pos) -> Pos {
        if c < len(&self.lines[r]) {
            (r, c + 1)
        } else if r + 1 < self.lines.len() {
            (r + 1, 0)
        } else {
            (r, c)
        }
    }

    fn word_left(&self, p: Pos) -> Pos {
        let (r, c) = p;
        if c == 0 {
            return self.step_left(p);
        }
        let chars: Vec<char> = self.lines[r].chars().collect();
        let mut i = c;
        while i > 0 && !is_word(chars[i - 1]) {
            i -= 1;
        }
        while i > 0 && is_word(chars[i - 1]) {
            i -= 1;
        }
        (r, i)
    }

    fn word_right(&self, p: Pos) -> Pos {
        let (r, c) = p;
        let chars: Vec<char> = self.lines[r].chars().collect();
        if c >= chars.len() {
            return self.step_right(p);
        }
        let mut i = c;
        while i < chars.len() && !is_word(chars[i]) {
            i += 1;
        }
        while i < chars.len() && is_word(chars[i]) {
            i += 1;
        }
        (r, i)
    }

    /// Move the cursor; shift keeps a selection going.
    /// Put the cursor at (line, char column), clamped; no selection.
    pub fn jump(&mut self, (r, c): Pos) {
        let r = r.min(self.lines.len() - 1);
        let c = c.min(len(&self.lines[r]));
        self.extra.clear();
        self.go((r, c), false, false);
        self.reveal();
    }

    /// The word characters right before the cursor (what completion replaces).
    pub fn word_before(&self) -> String {
        let line = &self.lines[self.cur.0];
        let before: Vec<char> = line.chars().take(self.cur.1).collect();
        let start = before.iter().rposition(|c| !is_word(*c)).map_or(0, |i| i + 1);
        before[start..].iter().collect()
    }

    /// Put a completion in: the word before the cursor becomes `text`.
    pub fn complete_with(&mut self, text: &str) {
        let n = self.word_before().chars().count();
        self.anchor = Some((self.cur.0, self.cur.1 - n));
        self.insert(text);
    }

    fn go(&mut self, to: Pos, select: bool, keep_want: bool) {
        if select {
            self.anchor.get_or_insert(self.cur);
        } else {
            self.anchor = None;
        }
        self.cur = to;
        if !keep_want {
            self.want = disp(&self.lines[to.0], to.1);
        }
        self.last_edit = None;
    }

    fn vertical(&mut self, rows: isize, select: bool) {
        // one shown line at a time: folded lines are stepped over
        let mut r = self.cur.0;
        for _ in 0..rows.unsigned_abs() {
            match self.visible_step(r, rows > 0) {
                Some(k) => r = k,
                None => break,
            }
        }
        let c = col_at(&self.lines[r], self.want);
        self.go((r, c), select, true);
    }

    /// Put the cursor at a cell of the text area (a click).
    /// Screen rows line `r` takes: one, or more when wrapping.
    pub fn height(&self, r: usize, cols: usize) -> usize {
        if self.hidden(r) {
            return 0;
        }
        if !self.wrap {
            return 1;
        }
        let w = disp(&self.lines[r], len(&self.lines[r]));
        w / cols.max(1) + 1
    }

    /// The text position under a cell of the text area.
    fn at_cell(&self, row: usize, x: usize) -> Pos {
        let cols = self.cols.get().max(1);
        let mut row = row;
        let mut r = self.top;
        // hidden lines take no rows, wrapped ones take several
        while r + 1 < self.lines.len() && row >= self.height(r, cols) {
            row -= self.height(r, cols);
            r += 1;
        }
        let x = if self.wrap { row.min(self.height(r, cols).max(1) - 1) * cols + x } else { self.left + x };
        (r, col_at(&self.lines[r], x))
    }

    /// A click: the cursor goes there; with alt a cursor is added (or taken away).
    pub fn click(&mut self, row: usize, x: usize, select: bool, alt: bool) {
        let p = self.at_cell(row, x);
        if alt {
            self.toggle_caret(p);
            return;
        }
        self.extra.clear();
        self.go(p, select, false);
    }

    pub fn scroll(&mut self, by: isize) {
        let max = self.lines.len().saturating_sub(1) as isize;
        self.top = (self.top as isize + by).clamp(0, max) as usize;
    }

    /// Keep the cursor on screen.
    pub fn follow(&mut self, rows: usize, cols: usize) {
        let rows = rows.max(1);
        if self.wrap || !self.folds.is_empty() {
            let cols = cols.max(4);
            if self.cur.0 < self.top {
                self.top = self.cur.0;
            }
            // a top line inside a fold shows as its fold's first line
            while self.top > 0 && self.hidden(self.top) {
                self.top -= 1;
            }
            // rows down to the cursor's own row of its line
            let at = if self.wrap { disp(&self.lines[self.cur.0], self.cur.1) / cols } else { 0 };
            let mut used: usize = (self.top..self.cur.0).map(|r| self.height(r, cols)).sum::<usize>() + at + 1;
            while used > rows && self.top < self.cur.0 {
                used -= self.height(self.top, cols);
                self.top += 1;
            }
            if self.wrap {
                self.left = 0;
                return;
            }
        } else if self.cur.0 < self.top {
            self.top = self.cur.0;
        } else if self.cur.0 >= self.top + rows {
            self.top = self.cur.0 + 1 - rows;
        }
        let x = disp(&self.lines[self.cur.0], self.cur.1);
        let cols = cols.max(4);
        if x < self.left {
            self.left = x.saturating_sub(cols / 4);
        } else if x >= self.left + cols {
            self.left = x + 1 - cols + cols / 4;
        }
    }

    // ── find ──

    /// Char columns where `find` starts in line `r` (smart case:
    /// lowercase needle matches any case).
    fn matches_in(&self, r: usize) -> Vec<usize> {
        let smart = !self.find.chars().any(char::is_uppercase);
        let needle = if smart { self.find.to_lowercase() } else { self.find.clone() };
        let line = if smart { self.lines[r].to_lowercase() } else { self.lines[r].clone() };
        // lowercasing can change byte lengths; match on chars
        line.match_indices(&needle).map(|(b, _)| line[..b].chars().count()).collect()
    }

    /// The next match of `find` after (or before) the cursor, wrapping; selected.
    pub fn find_next(&mut self, forward: bool, include_here: bool) -> bool {
        if self.find.is_empty() {
            return false;
        }
        let flen = len(&self.find);
        let n = self.lines.len();
        let start = self.selection().map(|s| s.0).unwrap_or(self.cur);
        for k in 0..=n {
            let r = if forward { (start.0 + k) % n } else { (start.0 + n - k % n) % n };
            let found = self.matches_in(r);
            let pick = if forward {
                found.into_iter().find(|&c| k > 0 || if include_here { c >= start.1 } else { c > start.1 })
            } else {
                found.into_iter().rev().find(|&c| k > 0 || c < start.1)
            };
            if let Some(c) = pick {
                self.anchor = Some((r, c));
                self.cur = (r, c + flen);
                self.want = disp(&self.lines[r], self.cur.1);
                return true;
            }
        }
        false
    }

    /// Is the selection exactly a match of `find`?
    fn on_match(&self) -> bool {
        match self.selection() {
            Some((a, b)) if a.0 == b.0 => b.1 == a.1 + len(&self.find) && self.matches_in(a.0).contains(&a.1),
            _ => false,
        }
    }

    /// Replace the selected match with `with`, then select the next one.
    pub fn replace_one(&mut self, with: &str) -> bool {
        if self.find.is_empty() {
            return false;
        }
        if !self.on_match() && !self.find_next(true, true) {
            return false;
        }
        self.checkpoint(EditKind::Other);
        self.delete_selection();
        self.insert(with);
        self.last_edit = None;
        self.find_next(true, true);
        true
    }

    /// Replace every match; how many.
    pub fn replace_all(&mut self, with: &str) -> usize {
        if self.find.is_empty() {
            return 0;
        }
        let flen = len(&self.find);
        let mut count = 0;
        for r in 0..self.lines.len() {
            let found = self.matches_in(r);
            if found.is_empty() {
                continue;
            }
            if count == 0 {
                self.checkpoint(EditKind::Other);
            }
            let line = &mut self.lines[r];
            for &c in found.iter().rev() {
                let (a, b) = (byte(line, c), byte(line, c + flen));
                line.replace_range(a..b, with);
            }
            count += found.len();
        }
        if count > 0 {
            self.anchor = None;
            let r = self.cur.0.min(self.lines.len() - 1);
            self.cur = (r, self.cur.1.min(len(&self.lines[r])));
            self.dirty = true;
            self.unsynced = true;
            self.last_edit = None;
        }
        count
    }

    // ── keys ──

    /// A key. Returns false when the editor should close. Clipboard text
    /// to set comes back in `copy`; `paste` is the clipboard's text.
    #[allow(clippy::too_many_arguments)]
    pub fn key(&mut self, sym: Keysym, ch: Option<char>, ctrl: bool, shift: bool, alt: bool, paste: Option<&str>, copy: &mut Option<String>) -> bool {
        if self.prompt.is_some() {
            self.prompt_key(sym, ch, shift);
            self.reveal();
            return true;
        }
        let (row, before, many) = (self.cur.0, self.lines.len(), !self.extra.is_empty());
        let keep = self.edit_key(sym, ch, ctrl, shift, alt, paste, copy);
        if many && self.lines.len() != before {
            // edits at many places: line numbers of folds are not worth guessing
            self.folds.clear();
        }
        self.folds_after_edit(row, before);
        keep
    }

    /// Arrow keys, home and end (ctrl: by word, to the file's ends) for
    /// the main cursor. False for other keys.
    fn move_key(&mut self, sym: Keysym, ctrl: bool, shift: bool) -> bool {
        match (sym, ctrl) {
            (Keysym::Left, true) => self.go(self.word_left(self.cur), shift, false),
            (Keysym::Right, true) => self.go(self.word_right(self.cur), shift, false),
            (Keysym::Home, true) => self.go((0, 0), shift, false),
            (Keysym::End, true) => {
                let last = self.lines.len() - 1;
                self.go((last, len(&self.lines[last])), shift, false);
            }
            (Keysym::Left, false) => {
                let to = match self.selection() {
                    Some((a, _)) if !shift => a,
                    _ => self.step_left(self.cur),
                };
                self.go(to, shift, false);
            }
            (Keysym::Right, false) => {
                let to = match self.selection() {
                    Some((_, b)) if !shift => b,
                    _ => self.step_right(self.cur),
                };
                self.go(to, shift, false);
            }
            (Keysym::Up, false) => self.vertical(-1, shift),
            (Keysym::Down, false) => self.vertical(1, shift),
            (Keysym::Home, false) => {
                // first the indent's end, then the line's start
                let line = &self.lines[self.cur.0];
                let indent = line.chars().take_while(|c| c.is_whitespace()).count();
                let c = if self.cur.1 == indent { 0 } else { indent };
                self.go((self.cur.0, c), shift, false);
            }
            (Keysym::End, false) => self.go((self.cur.0, len(&self.lines[self.cur.0])), shift, false),
            _ => return false,
        }
        true
    }

    /// Keys that work with many cursors; true when handled here.
    fn multi_key(&mut self, sym: Keysym, ch: Option<char>, ctrl: bool, shift: bool, paste: Option<&str>, copy: &mut Option<String>) -> bool {
        if matches!(sym, Keysym::Left | Keysym::Right | Keysym::Up | Keysym::Down | Keysym::Home | Keysym::End) && !(ctrl && matches!(sym, Keysym::Up | Keysym::Down)) {
            self.each_caret(|e| {
                e.move_key(sym, ctrl, shift);
            });
            self.last_edit = None;
            return true;
        }
        if ctrl {
            match sym {
                Keysym::c => *copy = self.selected_all(),
                Keysym::x => {
                    *copy = self.selected_all();
                    self.edit_all(EditKind::Other, |_, _, c| c.selection().map(|(a, b)| (a, b, String::new())));
                }
                Keysym::v => {
                    if let Some(t) = paste.filter(|t| !t.is_empty()) {
                        self.insert_all(t);
                        self.last_edit = None;
                    }
                }
                Keysym::BackSpace => self.backspace_all(true),
                Keysym::Delete => self.delete_all(true),
                _ => return false,
            }
            return true;
        }
        match sym {
            Keysym::Escape => {
                self.extra.clear();
                self.anchor = None;
            }
            Keysym::Return | Keysym::KP_Enter => self.newline_all(),
            Keysym::BackSpace => self.backspace_all(false),
            Keysym::Delete => self.delete_all(false),
            Keysym::Tab => self.tab_all(),
            _ => match ch.filter(|c| !c.is_control()) {
                Some(c) => self.insert_all(&c.to_string()),
                None => return false,
            },
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn edit_key(&mut self, sym: Keysym, ch: Option<char>, ctrl: bool, shift: bool, alt: bool, paste: Option<&str>, copy: &mut Option<String>) -> bool {
        // folding: ctrl+shift+[ / ], F9 toggles, shift+F9 opens all
        let handled = match sym {
            Keysym::braceleft | Keysym::bracketleft if ctrl && shift => {
                self.fold();
                true
            }
            Keysym::braceright | Keysym::bracketright if ctrl && shift => self.unfold() || true,
            Keysym::F9 if shift => {
                self.folds.clear();
                true
            }
            Keysym::F9 => {
                self.toggle_fold();
                true
            }
            // alt+shift+up/down: a cursor more in the same column
            Keysym::Up | Keysym::Down if alt && shift && !ctrl => {
                self.add_caret_vertical(sym == Keysym::Down);
                true
            }
            Keysym::d | Keysym::D if ctrl && !shift => {
                self.add_next_match();
                true
            }
            _ => false,
        };
        if handled {
            return true;
        }
        if !self.extra.is_empty() {
            if self.multi_key(sym, ch, ctrl, shift, paste, copy) {
                return true;
            }
            // anything else is for one cursor; saving and undo keep them for now
            if !(ctrl && matches!(sym, Keysym::s | Keysym::S | Keysym::z | Keysym::Z | Keysym::y | Keysym::Up | Keysym::Down)) {
                self.extra.clear();
            }
        }
        let rows = self.rows.get().max(1) as isize;
        if ctrl {
            match sym {
                Keysym::s | Keysym::S if shift => {
                    self.prompt = Some(Prompt::SaveAs(self.path.to_string_lossy().into_owned()));
                }
                Keysym::s => {
                    self.message = Some(match self.save() {
                        Ok(()) => (crate::i18n::tf("saved {}", &[&self.path.display().to_string()]), false),
                        Err(e) => (crate::i18n::tf("cannot save: {}", &[&e.to_string()]), true),
                    });
                }
                Keysym::z | Keysym::Z if shift => self.redo(),
                Keysym::z => self.undo(),
                Keysym::y => self.redo(),
                Keysym::a => self.select_all(),
                Keysym::c => *copy = self.selected_text(),
                Keysym::x => {
                    if let Some(t) = self.selected_text() {
                        self.checkpoint(EditKind::Other);
                        self.delete_selection();
                        *copy = Some(t);
                    }
                }
                Keysym::v => {
                    if let Some(t) = paste.filter(|t| !t.is_empty()) {
                        self.insert(t);
                        self.last_edit = None;
                    }
                }
                Keysym::k => *copy = Some(self.cut_line()),
                Keysym::d | Keysym::D => self.duplicate(),
                Keysym::f => {
                    let seed = self.selected_text().filter(|t| !t.contains('\n')).unwrap_or_else(|| self.find.clone());
                    self.prompt = Some(Prompt::Find(seed));
                }
                Keysym::h => {
                    let seed = self.selected_text().filter(|t| !t.contains('\n')).unwrap_or_else(|| self.find.clone());
                    self.prompt = Some(Prompt::Replace(seed));
                }
                Keysym::g => self.prompt = Some(Prompt::Goto(String::new())),
                Keysym::l => {
                    self.wrap = !self.wrap;
                    self.message = Some((if self.wrap { "long lines wrap" } else { "long lines scroll" }.into(), false));
                }
                Keysym::period => self.show_ws = !self.show_ws,
                Keysym::o => {
                    let dir = self.path.parent().map(|d| format!("{}/", d.display())).unwrap_or_default();
                    self.prompt = Some(Prompt::Open(tilde(&dir)));
                }
                Keysym::r => {
                    let list: Vec<PathBuf> = recent().into_iter().filter(|p| *p != self.path).take(9).collect();
                    if list.is_empty() {
                        self.message = Some(("no other files edited lately".into(), false));
                    } else {
                        self.prompt = Some(Prompt::Recent(list));
                    }
                }
                Keysym::q | Keysym::w => return self.close_request(),
                Keysym::Home | Keysym::End | Keysym::Left | Keysym::Right => {
                    self.move_key(sym, true, shift);
                }
                Keysym::BackSpace => self.backspace(true),
                Keysym::Delete => self.delete(true),
                Keysym::Up => self.scroll(-1),
                Keysym::Down => self.scroll(1),
                _ => {}
            }
            return true;
        }
        match sym {
            Keysym::Escape => {
                if self.anchor.take().is_some() {
                    return true;
                }
                return self.close_request();
            }
            Keysym::Left | Keysym::Right | Keysym::Up | Keysym::Down | Keysym::Home | Keysym::End => {
                self.move_key(sym, false, shift);
            }
            Keysym::Page_Up => {
                self.scroll(-rows);
                self.vertical(-rows, shift);
            }
            Keysym::Page_Down => {
                self.scroll(rows);
                self.vertical(rows, shift);
            }
            Keysym::Return | Keysym::KP_Enter => self.newline(),
            Keysym::BackSpace => self.backspace(false),
            Keysym::Delete => self.delete(false),
            Keysym::Tab => self.tab(),
            Keysym::ISO_Left_Tab => self.dedent(),
            Keysym::F3 => {
                self.find_next(!shift, false);
            }
            _ => {
                if let Some(c) = ch.filter(|c| !c.is_control()) {
                    self.insert(&c.to_string());
                }
            }
        }
        true
    }

    fn close_request(&mut self) -> bool {
        if self.dirty && !self.quit_armed {
            self.quit_armed = true;
            self.message = Some(("unsaved changes: ctrl+s saves, esc again closes without saving".into(), true));
            return true;
        }
        false
    }

    fn prompt_key(&mut self, sym: Keysym, ch: Option<char>, shift: bool) {
        let Some(p) = self.prompt.as_mut() else { return };
        if matches!(p, Prompt::Recover(_)) {
            match sym {
                Keysym::Return | Keysym::KP_Enter | Keysym::y => self.accept_recovery(),
                Keysym::Escape | Keysym::n => {
                    self.prompt = None;
                    self.recovered = None;
                    self.drop_recovery();
                    self.message = Some(("recovered text discarded".into(), false));
                }
                _ => {}
            }
            return;
        }
        if let Prompt::Recent(list) = p {
            match (sym, ch.and_then(|c| c.to_digit(10))) {
                (_, Some(d)) if d >= 1 && (d as usize) <= list.len() => {
                    self.open_request = Some(list[d as usize - 1].clone());
                    self.prompt = None;
                }
                (Keysym::Escape, _) | (Keysym::Return, _) => self.prompt = None,
                _ => {}
            }
            return;
        }
        if let Prompt::Open(text) = p {
            match sym {
                Keysym::Tab => *text = complete_path(text),
                Keysym::Return | Keysym::KP_Enter => {
                    let path = PathBuf::from(crate::config::expand(text.trim()));
                    self.prompt = None;
                    if !path.as_os_str().is_empty() && !path.is_dir() {
                        self.open_request = Some(path);
                    }
                }
                Keysym::Escape => self.prompt = None,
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
        if let Prompt::With(_, with) = p {
            if sym == Keysym::Tab {
                let with = with.clone();
                let n = self.replace_all(&with);
                self.prompt = None;
                self.message = Some((crate::i18n::tf("replaced {}", &[&n.to_string()]), n == 0));
                return;
            }
        }
        let text = match p {
            Prompt::Find(t) | Prompt::Replace(t) | Prompt::With(_, t) | Prompt::Goto(t) | Prompt::SaveAs(t) => t,
            Prompt::Recover(_) | Prompt::Open(_) | Prompt::Recent(_) => return,
        };
        match sym {
            Keysym::Escape => {
                self.prompt = None;
                return;
            }
            Keysym::BackSpace => {
                text.pop();
            }
            Keysym::Return | Keysym::KP_Enter => {
                match self.prompt.take() {
                    Some(Prompt::Find(t)) => {
                        self.find = t.clone();
                        if !self.find_next(!shift, false) {
                            self.message = Some((crate::i18n::tf("no {}", &[&format!("{t:?}")]), true));
                        }
                        // stay in the prompt: enter again finds the next one
                        self.prompt = Some(Prompt::Find(t));
                    }
                    Some(Prompt::Replace(t)) => {
                        self.find = t.clone();
                        self.anchor = None;
                        self.find_next(true, true);
                        self.prompt = Some(Prompt::With(t, String::new()));
                    }
                    Some(Prompt::With(f, w)) => {
                        if !self.replace_one(&w) {
                            self.message = Some((crate::i18n::tf("no {}", &[&format!("{f:?}")]), true));
                        }
                        self.prompt = Some(Prompt::With(f, w));
                    }
                    Some(Prompt::Goto(t)) => match t.trim().parse::<usize>() {
                        Ok(n) if n > 0 => {
                            let r = (n - 1).min(self.lines.len() - 1);
                            self.go((r, 0), false, false);
                        }
                        _ => self.message = Some(("a line number".into(), true)),
                    },
                    Some(Prompt::SaveAs(t)) => {
                        let old = std::mem::replace(&mut self.path, PathBuf::from(crate::config::expand(t.trim())));
                        self.message = Some(match self.save() {
                            Ok(()) => (crate::i18n::tf("saved {}", &[&self.path.display().to_string()]), false),
                            Err(e) => {
                                self.path = old;
                                (format!("cannot save: {e}"), true)
                            }
                        });
                    }
                    Some(Prompt::Recover(_) | Prompt::Open(_) | Prompt::Recent(_)) | None => {}
                }
                return;
            }
            _ => {
                if let Some(c) = ch.filter(|c| !c.is_control()) {
                    text.push(c);
                }
            }
        }
        // finding as you type
        if let Some(Prompt::Find(t)) = &self.prompt {
            self.find = t.clone();
            if let Some((a, _)) = self.selection() {
                self.cur = a;
            }
            self.anchor = None;
            self.find_next(true, true);
        }
    }
}

// ── recovery: unsaved text survives a crash or a forced close ──

#[derive(serde::Serialize, serde::Deserialize)]
struct Recovery {
    path: PathBuf,
    text: String,
    /// Unix seconds
    at: u64,
}

pub fn recover_dir() -> PathBuf {
    crate::state_dir().join("recover")
}

/// One recovery file per edited file, named by a hash of its path.
fn recover_path(path: &Path) -> PathBuf {
    let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    // FNV-1a: stable across builds, unlike the std hasher
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.as_os_str().as_encoded_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    recover_dir().join(format!("{h:016x}.json"))
}

fn read_recovery(file: &Path) -> Option<Recovery> {
    serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()
}

/// Files with unsaved text left behind, newest first.
pub fn recoverable() -> Vec<PathBuf> {
    let mut found: Vec<(u64, PathBuf)> = std::fs::read_dir(recover_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| read_recovery(&e.path()))
        .map(|r| (r.at, r.path))
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.into_iter().map(|(_, p)| p).collect()
}

impl Editor {
    /// Write the unsaved text aside (or remove the file when nothing is unsaved).
    pub fn write_recovery(&mut self) {
        self.unsynced = false;
        self.recovery_at = Some(Instant::now());
        if !self.dirty {
            self.drop_recovery();
            return;
        }
        let rec = Recovery {
            path: self.path.clone(),
            text: self.text(),
            at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        };
        let file = recover_path(&self.path);
        let _ = std::fs::create_dir_all(recover_dir());
        if let Ok(s) = serde_json::to_string(&rec) {
            let tmp = file.with_extension("tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &file);
            }
        }
    }

    pub fn drop_recovery(&mut self) {
        self.unsynced = false;
        let _ = std::fs::remove_file(recover_path(&self.path));
    }

    /// Every couple of seconds while there are new edits.
    pub fn recovery_tick(&mut self) {
        if self.unsynced && self.recovery_at.is_none_or(|t| t.elapsed().as_secs() >= 2) {
            self.write_recovery();
        }
    }

    /// Text left from an earlier session that differs from the file: ask.
    fn offer_recovery(&mut self) {
        let Some(rec) = read_recovery(&recover_path(&self.path)) else { return };
        if rec.text == self.text() {
            self.drop_recovery();
            return;
        }
        let when = chrono::DateTime::from_timestamp(rec.at as i64, 0)
            .map(|t| t.with_timezone(&chrono::Local).format("%d %b %H:%M").to_string()).map(|s| crate::i18n::date(&s))
            .unwrap_or_default();
        self.recovered = Some(rec.text);
        self.prompt = Some(Prompt::Recover(when));
    }

    fn accept_recovery(&mut self) {
        self.prompt = None;
        let Some(text) = self.recovered.take() else { return };
        // undo goes back to the file as it is on disk
        self.checkpoint(EditKind::Other);
        let fresh = Self::from_text(self.path.clone(), &text, None);
        self.lines = fresh.lines;
        self.no_eol = fresh.no_eol;
        self.cur = (0, 0);
        self.anchor = None;
        self.message = Some(("recovered: ctrl+s saves it, ctrl+z goes back to the file".into(), false));
    }
}

/// "/home/me/x" → "~/x"
fn tilde(p: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match p.strip_prefix(&home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => p.to_string(),
    }
}

/// Tab in the open prompt: the longest name that all matches share.
pub fn complete_path(text: &str) -> String {
    let full = crate::config::expand(text);
    let (dir, prefix) = match full.rfind('/') {
        Some(i) => (&full[..=i], &full[i + 1..]),
        None => return text.to_string(),
    };
    let Ok(rd) = std::fs::read_dir(dir) else { return text.to_string() };
    let names: Vec<(String, bool)> = rd
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().is_dir()))
        .filter(|(n, _)| n.starts_with(prefix) && (prefix.starts_with('.') || !n.starts_with('.')))
        .collect();
    let Some((first, _)) = names.first() else { return text.to_string() };
    let mut common = first.clone();
    for (n, _) in &names[1..] {
        while !n.starts_with(&common) {
            common.pop();
        }
    }
    let slash = if names.len() == 1 && names[0].1 { "/" } else { "" };
    tilde(&format!("{dir}{common}{slash}"))
}

fn recent_path() -> PathBuf {
    crate::state_dir().join("edit-recent")
}

/// Files opened in the editor, newest first.
pub fn recent() -> Vec<PathBuf> {
    std::fs::read_to_string(recent_path()).unwrap_or_default().lines().map(PathBuf::from).filter(|p| p.is_file()).collect()
}

fn remember(path: &Path) {
    let mut list = recent();
    list.retain(|p| p != path);
    list.insert(0, path.to_path_buf());
    list.truncate(30);
    let text: String = list.iter().map(|p| format!("{}\n", p.display())).collect();
    if let Some(d) = recent_path().parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(recent_path(), text);
}

// ── NaNDE side ──

impl Nan {
    /// Open the built-in editor on a file; with none, the scratch notes file.
    pub fn open_editor(&mut self, path: Option<PathBuf>) {
        let path = path.unwrap_or_else(notes_file);
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        // open already: show that tab
        if self.editor.as_ref().is_some_and(|e| e.path == path) {
            return;
        }
        if let Some(i) = self.editor_tabs.iter().position(|e| e.path == path) {
            let total = self.editor_tabs.len() + 1;
            let target = if i < self.editor_pos { i } else { i + 1 };
            let by = (target + total - self.editor_pos) as isize;
            self.editor_switch(by);
            return;
        }
        match Editor::open(path.clone()) {
            Ok(mut e) => {
                e.offer_recovery();
                remember(&path);
                // the new file opens next to the shown one
                if let Some(old) = self.editor.replace(e) {
                    self.editor_tabs.insert(self.editor_pos, old);
                    self.editor_pos += 1;
                }
            }
            Err(e) => self.osd_text(&crate::i18n::tf("cannot edit: {}", &[crate::i18n::t(&e)])),
        }
    }

    /// Show the tab `by` places on (wrapping).
    pub fn editor_switch(&mut self, by: isize) {
        let n = self.editor_tabs.len();
        let Some(cur) = self.editor.take() else { return };
        if n == 0 {
            self.editor = Some(cur);
            return;
        }
        let total = n + 1;
        self.editor_tabs.insert(self.editor_pos, cur);
        let next = (self.editor_pos as isize + by).rem_euclid(total as isize) as usize;
        self.editor = Some(self.editor_tabs.remove(next));
        self.editor_pos = next;
    }

    /// The tabs' names in order and which one is shown, for the header.
    pub fn editor_tab_names(&self) -> (Vec<(String, bool)>, usize) {
        let name = |e: &Editor| (e.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), e.dirty);
        let mut out: Vec<(String, bool)> = self.editor_tabs.iter().map(name).collect();
        if let Some(e) = &self.editor {
            out.insert(self.editor_pos.min(out.len()), name(e));
        }
        (out, self.editor_pos)
    }

    pub fn editor_key(&mut self, sym: Keysym, ch: Option<char>, ctrl: bool, shift: bool) {
        let paste = self.clips.last().cloned();
        let mut copy = None;
        let Some(e) = self.editor.as_mut() else { return };
        // ctrl+tab, ctrl+page up/down: the other open files
        if ctrl && e.prompt.is_none() {
            let by = match sym {
                Keysym::Tab | Keysym::Page_Down => Some(1),
                Keysym::ISO_Left_Tab | Keysym::Page_Up => Some(-1),
                _ => None,
            };
            if let Some(by) = by {
                self.editor_switch(by);
                return;
            }
        }
        // the completion list takes the keys that pick from it
        if let Some(c) = e.completion.as_mut() {
            match sym {
                Keysym::Up => {
                    c.sel = c.sel.saturating_sub(1);
                    return;
                }
                Keysym::Down => {
                    c.sel = (c.sel + 1).min(c.items.len().saturating_sub(1));
                    return;
                }
                Keysym::Return | Keysym::KP_Enter | Keysym::Tab => {
                    let text = c.items.get(c.sel).map(|i| i.1.clone());
                    e.completion = None;
                    if let Some(t) = text {
                        e.complete_with(&t);
                        let (rows, cols) = (e.rows.get(), e.cols.get());
                        e.follow(rows, cols);
                    }
                    return;
                }
                Keysym::Escape => {
                    e.completion = None;
                    return;
                }
                _ => {}
            }
        }
        // ctrl+space: completion; F12: go to the definition
        if e.prompt.is_none() && ((ctrl && sym == Keysym::space) || sym == Keysym::F12) {
            let (path, line, col) = (e.path.clone(), e.cur.0, e.cur.1);
            let utf16 = lsp::to_utf16(&e.lines[line], col);
            let text = e.text();
            let dirty = e.dirty;
            let on = self.config.general.lsp != Some(false);
            match self.lsp.for_file(&path).filter(|_| on) {
                Some(c) => {
                    c.sync(&path, &text, dirty);
                    if sym == Keysym::F12 {
                        c.definition(&path, line, utf16);
                    } else {
                        c.complete(&path, line, utf16);
                    }
                }
                None => {
                    if let Some(e) = self.editor.as_mut() {
                        e.message = Some((crate::i18n::t("no language server for this file").into(), true));
                    }
                }
            }
            return;
        }
        if !(ctrl && matches!(sym, Keysym::s)) {
            e.message = None;
        }
        let alt = self.seat.get_keyboard().is_some_and(|k| k.modifier_state().alt);
        let keep = e.key(sym, ch, ctrl, shift, alt, paste.as_deref(), &mut copy);
        let (rows, cols) = (e.rows.get(), e.cols.get());
        // ctrl+up/down only scroll; every other key brings the cursor into view
        if !(ctrl && matches!(sym, Keysym::Up | Keysym::Down)) {
            e.follow(rows, cols);
        }
        let open = e.open_request.take();
        // typing on narrows the completion list; anything else closes it
        if e.completion.is_some() {
            let word = e.word_before();
            let typing = ch.is_some_and(|c| c.is_alphanumeric() || c == '_') || sym == Keysym::BackSpace;
            if typing && !word.is_empty() {
                let c = e.completion.as_mut().unwrap();
                let low = word.to_lowercase();
                c.items.retain(|i| i.0.to_lowercase().starts_with(&low));
                c.sel = 0;
                if c.items.is_empty() {
                    e.completion = None;
                }
            } else {
                e.completion = None;
            }
        }
        if !keep {
            // closed on purpose: unsaved text was thrown away by choice
            if let Some(mut e) = self.editor.take() {
                e.drop_recovery();
            }
            // the next tab shows, if there is one
            if !self.editor_tabs.is_empty() {
                let at = self.editor_pos.min(self.editor_tabs.len() - 1);
                self.editor = Some(self.editor_tabs.remove(at));
                self.editor_pos = at;
            }
            // the file manager underneath shows what was saved
            if let Some(f) = self.files.as_mut() {
                f.reload();
            }
        }
        if let Some(t) = copy.filter(|t| !t.is_empty()) {
            self.set_clipboard(t);
        }
        if let Some(p) = open {
            self.open_editor(Some(p));
        }
    }

    /// Clicks go to the editor while it is open: it never closes on one.
    pub fn editor_click(&mut self, button: u32, shift: bool) -> bool {
        let alt = self.seat.get_keyboard().is_some_and(|k| k.modifier_state().alt);
        let Some(e) = self.editor.as_mut() else { return false };
        let Some(s) = self.screens.get(self.active) else { return true };
        let local = self.pointer_loc - s.origin.to_f64();
        let (col, row) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        let (area, gutter) = e.area.get();
        if button == 0x110 && col >= area.x && col < area.x + area.w && row >= area.y && row < area.y + area.h {
            e.prompt = None;
            e.click((row - area.y) as usize, (col - area.x - gutter).max(0) as usize, shift, alt);
            e.reveal();
        }
        true
    }

    pub fn editor_tick(&mut self) {
        for e in self.editor.iter_mut().chain(self.editor_tabs.iter_mut()) {
            e.recovery_tick();
        }
        self.lsp_tick();
    }

    /// Keep the language servers up to date with the open files, and take
    /// in what they sent: diagnostics, completions, definitions.
    fn lsp_tick(&mut self) {
        if self.config.general.lsp == Some(false) {
            self.lsp.clients.clear();
            return;
        }
        let open: Vec<PathBuf> = self.editor.iter().chain(self.editor_tabs.iter()).map(|e| e.path.clone()).collect();
        // files closed in the editor; servers with nothing open end
        for c in self.lsp.clients.iter_mut() {
            let gone: Vec<PathBuf> = c.open_docs().into_iter().filter(|p| !open.contains(p)).collect();
            for p in gone {
                c.close(&p);
                c.diags.remove(&p);
            }
        }
        self.lsp.clients.retain(|c| c.has_docs() && !c.dead);
        if open.is_empty() {
            return;
        }
        let Self { editor, editor_tabs, lsp, .. } = self;
        let mut answers = Vec::new();
        for e in editor.iter_mut().chain(editor_tabs.iter_mut()) {
            let Some(c) = lsp.for_file(&e.path) else { continue };
            c.sync(&e.path, &e.text(), e.dirty);
            c.pump();
            e.diags = c.diagnostics(&e.path, &e.lines);
            answers.append(&mut c.answers);
        }
        for a in answers {
            match a {
                lsp::Answer::Completion(p, items) => {
                    let Some(e) = self.editor.as_mut().filter(|e| e.path == p) else { continue };
                    let low = e.word_before().to_lowercase();
                    let items: Vec<_> = items.into_iter().filter(|i| i.0.to_lowercase().starts_with(&low)).take(200).collect();
                    e.completion = (!items.is_empty()).then_some(lsp::Completion { items, sel: 0 });
                    if e.completion.is_none() {
                        e.message = Some((crate::i18n::t("no completions here").into(), false));
                    }
                }
                lsp::Answer::Definition(p, place) => {
                    if self.editor.as_ref().is_none_or(|e| e.path != p) {
                        continue;
                    }
                    match place {
                        Some((file, line, utf16)) => {
                            if file != p {
                                self.open_editor(Some(file.clone()));
                            }
                            if let Some(e) = self.editor.as_mut().filter(|e| e.path == file || std::fs::canonicalize(&file).is_ok_and(|f| f == e.path)) {
                                let col = e.lines.get(line).map(|l| lsp::from_utf16(l, utf16)).unwrap_or(0);
                                e.jump((line, col));
                                let (rows, cols) = (e.rows.get(), e.cols.get());
                                e.follow(rows, cols);
                            }
                        }
                        None => {
                            if let Some(e) = self.editor.as_mut() {
                                e.message = Some((crate::i18n::t("no definition found").into(), true));
                            }
                        }
                    }
                }
            }
        }
    }

    /// At start: say which files have unsaved text left from before.
    pub fn announce_recoverable(&mut self) {
        let files = recoverable();
        let Some(first) = files.first() else { return };
        let names: Vec<String> =
            files.iter().take(3).map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect();
        let more = if files.len() > 3 { format!(" and {} more", files.len() - 3) } else { String::new() };
        let p = first.to_string_lossy().into_owned();
        self.toast_with(
            "unsaved editor text was kept",
            &format!("{}{more}", names.join(", ")),
            false,
            vec![(format!("edit:{p}"), "open in editor".into())],
        );
    }

    pub fn editor_wheel(&mut self, amount: f64) -> bool {
        let Some(e) = self.editor.as_mut() else { return false };
        if amount != 0.0 {
            e.scroll(if amount > 0.0 { 3 } else { -3 });
        }
        true
    }
}

/// `$XDG_DATA_HOME/nande/notes.txt`: what `edit` with no file opens.
pub fn notes_file() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share"));
    let dir = base.join("nande");
    let _ = std::fs::create_dir_all(&dir);
    dir.join("notes.txt")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(text: &str) -> Editor {
        Editor::from_text(PathBuf::from("/tmp/x"), text, None)
    }

    #[test]
    fn round_trip() {
        for t in ["a\nb\n", "a\nb", "", "x\r\ny\r\n", "\n\n"] {
            assert_eq!(ed(t).text(), t, "{t:?}");
        }
    }

    #[test]
    fn typing_and_undo() {
        let mut e = ed("hello\n");
        e.cur = (0, 5);
        e.insert(" world");
        e.newline();
        e.insert("x");
        assert_eq!(e.text(), "hello world\nx\n");
        // typing, enter and typing again are three steps
        e.undo();
        assert_eq!(e.text(), "hello world\n\n");
        e.undo();
        assert_eq!(e.text(), "hello world\n");
        e.undo();
        assert_eq!(e.text(), "hello\n");
        e.redo();
        assert_eq!(e.text(), "hello world\n");
    }

    #[test]
    fn selection_and_delete() {
        let mut e = ed("one\ntwo\nthree\n");
        e.cur = (0, 1);
        e.go((2, 2), true, false);
        assert_eq!(e.selected_text().as_deref(), Some("ne\ntwo\nth"));
        e.backspace(false);
        assert_eq!(e.text(), "oree\n");
        e.cur = (0, 4);
        e.backspace(true);
        assert_eq!(e.text(), "\n");
    }

    #[test]
    fn indent_and_tabs() {
        let mut e = ed("    fn x() {\n");
        e.cur = (0, 12);
        e.newline();
        e.tab();
        e.insert("y");
        assert_eq!(e.lines[1], "        y");
        e.dedent();
        assert_eq!(e.lines[1], "    y");
        assert_eq!(disp("\tab", 1), 4);
        assert_eq!(col_at("\tab", 2), 0);
        assert_eq!(col_at("\tab", 4), 1);
    }

    #[test]
    fn find_wraps() {
        let mut e = ed("foo\nbar Foo\nfoo\n");
        e.find = "foo".into();
        assert!(e.find_next(true, false));
        assert_eq!(e.cur, (1, 7));
        assert!(e.find_next(true, false));
        assert_eq!(e.cur, (2, 3));
        assert!(e.find_next(true, false));
        assert_eq!(e.cur, (0, 3));
        e.find = "Foo".into();
        assert!(e.find_next(true, false));
        assert_eq!(e.selection(), Some(((1, 4), (1, 7))));
    }

    #[test]
    fn wrapped_rows_and_clicks() {
        let mut e = ed(&format!("{}\nshort\n", "x".repeat(25)));
        e.wrap = true;
        e.cols.set(10);
        assert_eq!((e.height(0, 10), e.height(1, 10)), (3, 1));
        // the third screen row is the long line's last part
        e.click(2, 3, false, false);
        assert_eq!(e.cur, (0, 23));
        e.click(3, 2, false, false);
        assert_eq!(e.cur, (1, 2));
        // a cursor at the end of the long line, two rows tall view: top moves on
        e.top = 0;
        e.cur = (1, 0);
        e.follow(2, 10);
        assert_eq!(e.top, 1);
    }

    #[test]
    fn completes_paths() {
        let d = std::env::temp_dir().join(format!("nande-complete-{}", std::process::id()));
        std::fs::create_dir_all(d.join("notes")).unwrap();
        std::fs::write(d.join("note-a.txt"), "").unwrap();
        std::fs::write(d.join("note-b.txt"), "").unwrap();
        let base = d.display().to_string();
        assert_eq!(complete_path(&format!("{base}/note-")), format!("{base}/note-"));
        assert_eq!(complete_path(&format!("{base}/note-a")), format!("{base}/note-a.txt"));
        assert_eq!(complete_path(&format!("{base}/notes")), format!("{base}/notes/"));
        assert_eq!(complete_path(&format!("{base}/noz")), format!("{base}/noz"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn replace_one_and_all() {
        let mut e = ed("foo bar Foo\nfoofoo\n");
        e.find = "foo".into();
        assert!(e.replace_one("x"));
        assert_eq!(e.lines[0], "x bar Foo");
        assert_eq!(e.selected_text().as_deref(), Some("Foo"));
        assert_eq!(e.replace_all("yy"), 3);
        assert_eq!(e.text(), "x bar yy\nyyyy\n");
        e.undo();
        assert_eq!(e.text(), "x bar Foo\nfoofoo\n");
    }

    #[test]
    fn recovery_offered_and_restored() {
        let dir = std::env::temp_dir().join(format!("nande-rec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.txt");
        std::fs::write(&p, "on disk\n").unwrap();
        let mut e = Editor::open(p.clone()).unwrap();
        e.insert("typed ");
        e.write_recovery();
        assert!(recover_path(&p).exists());
        // a fresh open asks; enter restores, undo goes back to the file
        let mut e = Editor::open(p.clone()).unwrap();
        e.offer_recovery();
        assert!(matches!(e.prompt, Some(Prompt::Recover(_))));
        e.prompt_key(Keysym::Return, None, false);
        assert_eq!(e.lines, vec!["typed on disk"]);
        assert!(e.dirty);
        e.undo();
        assert_eq!(e.lines, vec!["on disk"]);
        // saving removes the recovery file
        e.save().unwrap();
        assert!(!recover_path(&p).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_and_reopen() {
        let dir = std::env::temp_dir().join(format!("nande-ed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.txt");
        let mut e = Editor::open(p.clone()).unwrap();
        e.insert("hi\nthere");
        e.save().unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "hi\nthere\n");
        assert!(!e.dirty);
        let e = Editor::open(p).unwrap();
        assert_eq!(e.lines, vec!["hi", "there"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
