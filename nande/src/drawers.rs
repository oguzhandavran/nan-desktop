//! Side drawers, like a notes app's sidebars: one at each side of the
//! first screen. Open windows are pushed in to make room for them.
//!
//! The left one holds the open windows, a file tree and the sticky notes;
//! the right one the month with today's events, the day's passage, the
//! coming reminders, the kanban's cards in progress and the notifications.
//! mod+shift+a and mod+shift+d, or ◧ and ◨ at the ends of the bar, open and
//! close them. A section's heading folds it; the wheel scrolls it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::Instant;

use chrono::{Datelike, NaiveDate, NaiveDateTime};

use crate::desktop::{ACCENT, BG, FAINT, FG, LINE, ORANGE, SUBTLE, TEXT};
use crate::grid::{CellRect, Grid, Rgb};
use crate::state::Nan;

/// The sections, left drawer first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Section {
    Windows,
    Files,
    Notes,
    Month,
    Passage,
    Reminders,
    Doing,
    Notifications,
}

const LEFT: [Section; 3] = [Section::Windows, Section::Files, Section::Notes];
const RIGHT: [Section; 5] = [Section::Month, Section::Passage, Section::Reminders, Section::Doing, Section::Notifications];

impl Section {
    fn index(self) -> usize {
        self as usize
    }

    fn title(self) -> &'static str {
        match self {
            Section::Windows => "windows",
            Section::Files => "files",
            Section::Notes => "notes",
            Section::Month => "calendar",
            Section::Passage => "daily passage",
            Section::Reminders => "reminders",
            Section::Doing => "in progress",
            Section::Notifications => "notifications",
        }
    }
}

/// What a click on a row does.
#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    Fold(Section),
    Window(usize, usize),
    File(PathBuf),
    Note(usize),
    NewNote,
    Calendar,
    Reminders,
    Kanban,
    Notifications,
    /// A minimized window, by its place in the list.
    Minimized(usize),
}

/// A row: coloured pieces (text, colour, background) and its click.
type Row = (Vec<(String, Rgb, Option<Rgb>)>, Option<Hit>);

/// What the right drawer shows, read again every few seconds.
#[derive(Default)]
struct Cache {
    /// today's events: (time, title)
    events: Vec<(Option<String>, String)>,
    /// the coming reminders: (when, title)
    upcoming: Vec<(NaiveDateTime, String)>,
    /// the in-progress column: name, cards; and how many wait before it
    doing: (String, Vec<String>, usize),
}

#[derive(Default)]
pub struct Drawers {
    pub tree: Option<crate::desk::Desk>,
    folded: [bool; 8],
    scroll: [usize; 8],
    wheel: f64,
    cache: Cache,
    read: Option<Instant>,
    last_click: Option<(Instant, PathBuf)>,
    /// The side whose edge is being dragged.
    resize: Option<usize>,
    /// Click targets drawn this frame, and each section's place.
    hits: RefCell<Vec<(CellRect, Hit)>>,
    places: RefCell<Vec<(CellRect, Section)>>,
}

/// Cells a drawer takes on a screen `cols` wide, its edge line included:
/// `want` (default 32), at most a third of the screen.
pub fn width(cols: i32, want: Option<i32>) -> i32 {
    want.unwrap_or(32).min(cols / 3).max(20)
}

impl Nan {
    /// Every window for the launcher's search: (workspace, index, app id, title).
    pub fn window_list(&self) -> Vec<(usize, usize, String, String)> {
        let mut out = Vec::new();
        for (wsi, ws) in self.workspaces.iter().enumerate() {
            for (i, w) in ws.windows.iter().enumerate() {
                out.push((wsi, i, crate::state::window_app_id(w), crate::state::window_title(w)));
            }
        }
        out
    }

    /// Cells the open drawers take on screen `si`: (left, right).
    pub fn drawer_widths(&self, si: usize) -> (i32, i32) {
        let Some(s) = self.screens.get(si).filter(|_| si == 0) else { return (0, 0) };
        let w = width(s.cols, self.config.general.drawer_width);
        let on = |v: Option<bool>| if v == Some(true) { w } else { 0 };
        (on(self.config.general.drawer_left), on(self.config.general.drawer_right))
    }

    /// Open or close a drawer (0 left, 1 right); remembered in the config.
    pub fn toggle_drawer(&mut self, side: usize) {
        let g = &mut self.config.general;
        let (slot, key) = if side == 0 { (&mut g.drawer_left, "general.drawer_left") } else { (&mut g.drawer_right, "general.drawer_right") };
        let open = *slot != Some(true);
        *slot = Some(open);
        if let Err(e) = crate::settings::set_bool(key, open) {
            tracing::warn!("{key}: {e}");
        }
        if open {
            self.drawers.read = None;
            self.drawer_tick();
        }
        self.relayout();
    }

    /// Read what the drawers show again (every 5 s while one is open).
    pub fn drawer_tick(&mut self) {
        let (left, right) = (self.config.general.drawer_left == Some(true), self.config.general.drawer_right == Some(true));
        if !left && !right {
            return;
        }
        if left {
            let root = self.config.general.drawer_root.as_deref().map(|p| match p.strip_prefix("~/") { Some(rest) => crate::files::home().join(rest), None => PathBuf::from(p) }).unwrap_or_else(crate::files::home);
            match self.drawers.tree.as_mut() {
                Some(t) if t.root == root => {
                    t.refresh();
                }
                _ => self.drawers.tree = Some(crate::desk::Desk::at(root)),
            }
        }
        if !right || self.drawers.read.is_some_and(|t| t.elapsed().as_secs() < 5) {
            return;
        }
        self.drawers.read = Some(Instant::now());
        let now = crate::clock::now().naive_local();
        let cal = crate::calendar::Calendar::open();
        let c = &mut self.drawers.cache;
        c.events = cal.on(now.date()).into_iter().map(|e| (e.time, e.title)).collect();
        let mut up: Vec<(NaiveDateTime, String)> =
            crate::reminders::load(now).into_iter().filter_map(|r| Some((r.next(now)?, r.title))).collect();
        up.sort();
        up.truncate(12);
        c.upcoming = up;
        let text = crate::kanban::path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let cols = crate::kanban::parse(&text);
        // the middle column of three is the one in progress; with two, the first
        let k = if cols.len() >= 3 { 1 } else { 0 };
        c.doing = match cols.get(k) {
            Some(col) => (col.name.clone(), col.cards.clone(), if k > 0 { cols[0].cards.len() } else { 0 }),
            None => (String::new(), Vec::new(), 0),
        };
    }

    /// The pointer's cell on screen 0 when it is over a drawer (no window there).
    fn drawer_cell(&self) -> Option<(i32, i32)> {
        let s = self.screens.first()?;
        if self.screen_at(self.pointer_loc) != Some(0) || self.space.element_under(self.pointer_loc).is_some() {
            return None;
        }
        use smithay::wayland::shell::wlr_layer::Layer;
        if self.layer_surface_under(self.pointer_loc, &[Layer::Overlay, Layer::Top]).is_some() {
            return None;
        }
        let local = self.pointer_loc - s.origin.to_f64();
        let (col, row) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        let (l, r) = self.drawer_widths(0);
        ((l > 0 && col < l) || (r > 0 && col >= s.cols - r)).then_some((col, row))
    }

    /// A click on a drawer. True when it was on one.
    pub fn drawer_press(&mut self, button: u32) -> bool {
        const LEFT_BTN: u32 = 0x110;
        const RIGHT_BTN: u32 = 0x111;
        if self.modal_open() {
            return false;
        }
        let Some((col, row)) = self.drawer_cell() else { return false };
        // the edge line: dragged, it sets the width
        let (l, r) = self.drawer_widths(0);
        let cols = self.screens.first().map(|s| s.cols).unwrap_or(0);
        if button == LEFT_BTN && ((l > 0 && col == l - 1) || (r > 0 && col == cols - r)) {
            self.drawers.resize = Some(if l > 0 && col == l - 1 { 0 } else { 1 });
            return true;
        }
        let hit = self.drawers.hits.borrow().iter().rev().find(|(r, _)| inside(r, col, row)).map(|(_, h)| h.clone());
        let Some(hit) = hit else { return true };
        match hit {
            Hit::Fold(s) => {
                let i = s.index();
                self.drawers.folded[i] = !self.drawers.folded[i];
            }
            Hit::Window(wsi, i) => {
                if let Some(w) = self.workspaces.get(wsi).and_then(|ws| ws.windows.get(i)).cloned() {
                    self.focus_window(&w);
                }
            }
            Hit::File(path) => {
                let dir = path.is_dir();
                if button == RIGHT_BTN {
                    self.files = Some(crate::files::Files::showing(&path));
                } else if button == LEFT_BTN {
                    let double = self.drawers.last_click.as_ref().is_some_and(|(t, p)| *p == path && t.elapsed().as_millis() < 450);
                    self.drawers.last_click = Some((Instant::now(), path.clone()));
                    let tree = self.drawers.tree.as_mut();
                    if dir {
                        if double {
                            // the first click opened it in the tree: undo that
                            if let Some(t) = tree {
                                t.toggle(&path);
                            }
                            self.files = Some(crate::files::Files::showing(&path));
                        } else if let Some(t) = tree {
                            t.sel = Some(path.clone());
                            t.toggle(&path);
                        }
                    } else {
                        if let Some(t) = tree {
                            t.sel = Some(path.clone());
                        }
                        if double {
                            self.spawn(&["xdg-open".into(), path.to_string_lossy().into_owned()]);
                        }
                    }
                    // a drag from here carries it into an app
                    self.files_press = Some((self.pointer_loc, vec![path]));
                }
            }
            other => self.drawer_activate(other),
        }
        true
    }

    /// What a click on a row does, files aside (they need the button).
    pub fn drawer_activate(&mut self, hit: Hit) {
        match hit {
            Hit::Fold(s) => {
                let i = s.index();
                self.drawers.folded[i] = !self.drawers.folded[i];
            }
            Hit::Window(wsi, i) => {
                if let Some(w) = self.workspaces.get(wsi).and_then(|ws| ws.windows.get(i)).cloned() {
                    self.focus_window(&w);
                }
            }
            Hit::File(path) => {
                self.files = Some(crate::files::Files::showing(&path));
            }
            Hit::Note(i) => {
                if i < self.notes.list.len() {
                    self.notes.edit = Some(i);
                }
            }
            Hit::NewNote => self.new_note(),
            Hit::Calendar => self.calendar = Some(crate::calendar::Calendar::open()),
            Hit::Reminders => self.toggle_reminders(),
            Hit::Kanban => self.toggle_kanban(),
            Hit::Notifications => self.toggle_notification_center(),
            Hit::Minimized(i) => {
                if i < self.minimized.len() {
                    let w = self.minimized.remove(i);
                    self.minimized.push(w);
                    self.restore();
                }
            }
        }
    }

    /// The rows of a drawer (0 left, 1 right) drawn this frame, top to bottom.
    pub fn drawer_items(&self, side: usize) -> Vec<(CellRect, Hit)> {
        let cols = self.screens.first().map_or(0, |s| s.cols);
        let (l, _) = self.drawer_widths(0);
        let mut v: Vec<(CellRect, Hit)> = self
            .drawers
            .hits
            .borrow()
            .iter()
            .filter(|(r, _)| if side == 0 { r.x < l } else { r.x >= cols / 2 && r.x >= l })
            .cloned()
            .collect();
        v.sort_by_key(|(r, _)| r.y);
        v
    }

    /// Page up / down in the section of a drawer's row `item`.
    pub fn drawer_scroll(&mut self, side: usize, item: usize, down: bool) {
        let Some((r, _)) = self.drawer_items(side).get(item).cloned() else { return };
        let sec = self.drawers.places.borrow().iter().find(|(p, _)| inside(p, r.x, r.y)).map(|p| p.1);
        if let Some(sec) = sec {
            let i = sec.index();
            let d = &mut self.drawers;
            d.scroll[i] = if down { d.scroll[i] + 5 } else { d.scroll[i].saturating_sub(5) };
        }
    }

    /// While an edge is dragged: the drawer follows the pointer.
    pub fn drawer_motion(&mut self) {
        let Some(side) = self.drawers.resize else { return };
        let Some(s) = self.screens.first() else { return };
        let col = ((self.pointer_loc.x - s.origin.x as f64) / self.cell_w as f64) as i32;
        let want = if side == 0 { col + 1 } else { s.cols - col };
        let w = width(s.cols, Some(want));
        if self.config.general.drawer_width != Some(w) {
            self.config.general.drawer_width = Some(w);
            self.relayout();
        }
    }

    /// The edge let go: the width is kept in the config.
    pub fn drawer_release(&mut self) {
        if self.drawers.resize.take().is_some() {
            if let Some(w) = self.config.general.drawer_width {
                if let Err(e) = crate::settings::set_int("general.drawer_width", w as i64) {
                    tracing::warn!("drawer_width: {e}");
                }
            }
        }
    }

    /// The wheel over a drawer section: three rows a click.
    pub fn drawer_wheel(&mut self, amount: f64) -> bool {
        if self.modal_open() {
            return false;
        }
        let Some((col, row)) = self.drawer_cell() else { return false };
        let Some(sec) = self.drawers.places.borrow().iter().find(|(r, _)| inside(r, col, row)).map(|p| p.1) else { return true };
        let d = &mut self.drawers;
        d.wheel += amount;
        while d.wheel.abs() >= 15.0 {
            let down = d.wheel > 0.0;
            d.wheel -= 15.0_f64.copysign(d.wheel);
            let i = sec.index();
            d.scroll[i] = if down { d.scroll[i] + 3 } else { d.scroll[i].saturating_sub(3) };
        }
        true
    }
}

fn inside(r: &CellRect, col: i32, row: i32) -> bool {
    col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h
}

/// Draw the open drawers of screen `si` (only the first screen has them).
pub fn draw(g: &mut Grid, state: &Nan, si: usize) {
    if si != 0 {
        return;
    }
    let d = &state.drawers;
    d.hits.borrow_mut().clear();
    d.places.borrow_mut().clear();
    let (l, r) = state.drawer_widths(si);
    let s = &state.screens[si];
    let [t, _, b, _] = s.reserved;
    let top = 2.max(t);
    let h = g.rows - top - 1.max(b) + 1;
    // the pointer's cell, for the row under it to light up
    let pointer = (state.screen_at(state.pointer_loc) == Some(si) && state.space.element_under(state.pointer_loc).is_none()).then(|| {
        let local = state.pointer_loc - s.origin.to_f64();
        ((local.x / state.cell_w as f64) as i32, (local.y / state.cell_h as f64) as i32)
    });
    // the edge being dragged is lit
    let edge = |side: usize| if d.resize == Some(side) { ACCENT } else { LINE };
    if l > 0 {
        let area = CellRect::new(0, top, l, h);
        g.fill(area, ' ', FG, BG);
        for y in top..top + h {
            g.put(l - 1, y, '│', edge(0));
        }
        let rows: Vec<(Section, Vec<Row>)> = LEFT.iter().map(|&sec| (sec, rows(state, sec, l - 3))).collect();
        sections(g, d, CellRect::new(1, top, l - 2, h), rows, pointer);
    }
    if r > 0 {
        let x = g.cols - r;
        let area = CellRect::new(x, top, r, h);
        g.fill(area, ' ', FG, BG);
        for y in top..top + h {
            g.put(x, y, '│', edge(1));
        }
        let rows: Vec<(Section, Vec<Row>)> = RIGHT.iter().map(|&sec| (sec, rows(state, sec, r - 3))).collect();
        sections(g, d, CellRect::new(x + 2, top, r - 3, h), rows, pointer);
    }
}

/// Lay the sections out top to bottom: a heading each, and the rows of the
/// open ones sharing the room (short ones get all they need first).
fn sections(g: &mut Grid, d: &Drawers, area: CellRect, list: Vec<(Section, Vec<Row>)>, pointer: Option<(i32, i32)>) {
    let n = list.len() as i32;
    // headings, and a blank line between sections
    let mut room = area.h - n * 2 + 1;
    let want: Vec<i32> = list.iter().map(|(s, rows)| if d.folded[s.index()] { 0 } else { (rows.len() as i32).max(1) }).collect();
    let mut give = vec![0; list.len()];
    let mut order: Vec<usize> = (0..list.len()).filter(|&i| want[i] > 0).collect();
    order.sort_by_key(|&i| want[i]);
    let mut left = order.len() as i32;
    for i in order {
        let share = (room / left.max(1)).max(0);
        give[i] = want[i].min(share);
        room -= give[i];
        left -= 1;
    }
    let end = area.x + area.w;
    let mut y = area.y;
    let mut hits = d.hits.borrow_mut();
    for (k, (sec, rows)) in list.into_iter().enumerate() {
        if y >= area.y + area.h {
            break;
        }
        let folded = d.folded[sec.index()];
        let mark = if folded { "▸ " } else { "▾ " };
        let x = g.text(area.x, y, mark, if folded { FAINT } else { ACCENT }, None, end);
        let x = g.text(x, y, crate::i18n::t(sec.title()), SUBTLE, None, end);
        if !rows.is_empty() && rows.iter().any(|r| r.1.is_some()) {
            let count = rows.iter().filter(|r| r.1.is_some() && !matches!(r.1, Some(Hit::NewNote))).count();
            if count > 0 && matches!(sec, Section::Windows | Section::Notes | Section::Reminders | Section::Doing | Section::Notifications) {
                g.text(x, y, &format!(" · {count}"), FAINT, None, end);
            }
        }
        hits.push((CellRect::new(area.x, y, area.w, 1), Hit::Fold(sec)));
        y += 1;
        let shown = give[k];
        if shown > 0 {
            let place = CellRect::new(area.x, y, area.w, shown);
            d.places.borrow_mut().push((place, sec));
            let first = d.scroll[sec.index()].min(rows.len().saturating_sub(shown as usize));
            if rows.is_empty() {
                g.text(area.x + 2, y, crate::i18n::t("nothing here"), FAINT, None, end);
            }
            for (j, (parts, hit)) in rows.iter().skip(first).take(shown as usize).enumerate() {
                let ry = y + j as i32;
                let lit = hit.is_some() && pointer.is_some_and(|(px, py)| py == ry && px >= area.x && px < end);
                if lit {
                    g.fill(CellRect::new(area.x, ry, area.w, 1), ' ', FG, LINE);
                }
                let mut x = area.x + 2;
                for (text, fg, bg) in parts {
                    x = g.text(x, ry, text, *fg, if lit { Some(bg.unwrap_or(LINE)) } else { *bg }, end);
                }
                if let Some(h) = hit {
                    hits.push((CellRect::new(area.x, ry, area.w, 1), h.clone()));
                }
            }
            // more above / below
            if first > 0 {
                g.put(end - 1, y, '↑', FAINT);
            }
            if first + (shown as usize) < rows.len() {
                g.put(end - 1, y + shown - 1, '↓', FAINT);
            }
            y += shown;
        }
        y += 1;
    }
}

fn plain(s: impl Into<String>, fg: Rgb) -> (String, Rgb, Option<Rgb>) {
    (s.into(), fg, None)
}

fn cut(s: &str, w: i32) -> String {
    let w = w.max(1) as usize;
    let one: String = s.lines().next().unwrap_or("").chars().collect();
    if one.chars().count() > w {
        format!("{}…", one.chars().take(w - 1).collect::<String>())
    } else {
        one
    }
}

/// A section's rows, `w` cells wide.
fn rows(state: &Nan, sec: Section, w: i32) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    match sec {
        Section::Windows => {
            let focused = state.screens.get(state.active).and_then(|s| state.workspaces[s.workspace].focused().cloned());
            for (wsi, ws) in state.workspaces.iter().enumerate() {
                for (i, win) in ws.windows.iter().enumerate() {
                    let title = crate::state::window_title(win);
                    let title = if title.is_empty() { crate::i18n::t("untitled").to_string() } else { title };
                    let on = focused.as_ref() == Some(win);
                    let tag = format!("{} ", wsi + 1);
                    out.push((
                        vec![plain(tag, if on { ACCENT } else { FAINT }), plain(cut(&title, w - 2), if on { TEXT } else { SUBTLE })],
                        Some(Hit::Window(wsi, i)),
                    ));
                }
            }
            // minimized ones: a click brings one back
            for (i, win) in state.minimized.iter().enumerate() {
                let title = crate::state::window_title(win);
                out.push((vec![plain("_ ", FAINT), plain(cut(&title, w - 2), FAINT)], Some(Hit::Minimized(i))));
            }
        }
        Section::Files => {
            if let Some(t) = &state.drawers.tree {
                for row in &t.rows {
                    let mark = if row.dir {
                        if t.open.contains(&row.path) { "▾ " } else { "▸ " }
                    } else {
                        "· "
                    };
                    let name = if row.dir { format!("{}/", row.name) } else { row.name.clone() };
                    let lead = "  ".repeat(row.depth);
                    let room = w - (lead.chars().count() as i32) - 2;
                    let sel = t.sel.as_ref() == Some(&row.path);
                    let color = crate::desk::kind_color(&row.name, row.dir);
                    out.push((
                        vec![
                            plain(lead, FAINT),
                            plain(mark, if row.dir { ACCENT } else { FAINT }),
                            (cut(&name, room), if sel { FG } else { color }, sel.then_some(LINE)),
                        ],
                        Some(Hit::File(row.path.clone())),
                    ));
                }
            }
        }
        Section::Notes => {
            for (i, n) in state.notes.list.iter().enumerate() {
                let c = crate::notes::COLORS[n.color % crate::notes::COLORS.len()].1;
                let text = n.text.trim();
                let text = if text.is_empty() { crate::i18n::t("empty note") } else { text };
                out.push((vec![plain("● ", c), plain(cut(text, w - 2), TEXT)], Some(Hit::Note(i))));
            }
            out.push((vec![plain("+ ", ACCENT), plain(crate::i18n::t("new note"), FAINT)], Some(Hit::NewNote)));
        }
        Section::Month => {
            let today = crate::clock::now().date_naive();
            for line in month(today) {
                out.push((line, Some(Hit::Calendar)));
            }
            let c = &state.drawers.cache;
            if !c.events.is_empty() {
                out.push((vec![], None));
            }
            for (time, title) in &c.events {
                let holiday = title.starts_with("holiday:");
                let title = title.strip_prefix("holiday:").map(str::trim).unwrap_or(title);
                let (title, _) = crate::reminders::mark(title);
                let t = time.clone().unwrap_or_else(|| "     ".into());
                out.push((
                    vec![plain(format!("{t} "), FAINT), plain(cut(title, w - 6), if holiday { ORANGE } else { TEXT })],
                    Some(Hit::Calendar),
                ));
            }
        }
        Section::Passage => {
            let d = crate::clock::now().date_naive();
            if let Some(e) = crate::daily::entry(d.month(), d.day()) {
                let tw = w.max(10) as usize;
                for l in crate::daily::wrap(&e.title, tw) {
                    out.push((vec![plain(l, ACCENT)], Some(Hit::Calendar)));
                }
                let text = if e.quote.is_empty() { e.body.first().cloned().unwrap_or_default() } else { e.quote.clone() };
                for l in crate::daily::wrap(&text, tw) {
                    out.push((vec![plain(l, TEXT)], Some(Hit::Calendar)));
                }
                if !e.source.is_empty() {
                    out.push((vec![plain(cut(&format!("— {}", e.source), w), FAINT)], Some(Hit::Calendar)));
                }
            }
        }
        Section::Reminders => {
            let now = crate::clock::now().naive_local();
            for (when, title) in &state.drawers.cache.upcoming {
                let day = day_label(when.date(), now.date());
                let at = format!("{day}{} ", when.format("%H:%M"));
                let alarm = title.starts_with("alarm:");
                out.push((
                    vec![plain(if alarm { "⏰ " } else { "· " }, if alarm { ORANGE } else { FAINT }), plain(at.clone(), SUBTLE), plain(cut(title, w - 2 - at.chars().count() as i32), TEXT)],
                    Some(Hit::Reminders),
                ));
            }
        }
        Section::Doing => {
            let (name, cards, waiting) = &state.drawers.cache.doing;
            for c in cards {
                out.push((vec![plain("▪ ", ACCENT), plain(cut(c, w - 2), TEXT)], Some(Hit::Kanban)));
            }
            if !name.is_empty() && *waiting > 0 {
                out.push((vec![plain(crate::i18n::tf("{} waiting", &[&waiting.to_string()]), FAINT)], None));
            }
        }
        Section::Notifications => {
            for n in state.history.iter().rev().take(40) {
                let ago = n.created.elapsed().as_secs() / 60;
                let ago = if ago < 60 { format!("{ago}m") } else { format!("{}h", ago / 60) };
                let app = cut(&n.app.to_lowercase(), (w - 6).max(4));
                out.push((vec![plain(app, if n.critical { ORANGE } else { FAINT }), plain(format!(" · {ago}"), FAINT)], Some(Hit::Notifications)));
                out.push((vec![plain(cut(&n.summary, w), TEXT)], Some(Hit::Notifications)));
                if !n.body.trim().is_empty() {
                    out.push((vec![plain(cut(n.body.trim(), w), SUBTLE)], Some(Hit::Notifications)));
                }
            }
        }
    }
    out
}

/// "" today, "yarın " tomorrow, else "pzt " for days this week, else the date.
fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    let n = (day - today).num_days();
    match n {
        0 => String::new(),
        1 => format!("{} ", crate::i18n::t("tomorrow")),
        2..=6 => format!("{} ", crate::i18n::date(&day.format("%a").to_string()).to_lowercase()),
        _ => format!("{} ", day.format("%d.%m")),
    }
}

/// The month of `today` as rows: its name, the weekdays, the weeks; today lit.
pub(crate) fn month(today: NaiveDate) -> Vec<Vec<(String, Rgb, Option<Rgb>)>> {
    let mut out = Vec::new();
    let Some(first) = today.with_day(1) else { return out };
    let title = crate::i18n::date(&first.format("%B %Y").to_string()).to_lowercase();
    out.push(vec![plain(format!("{:^20}", title), SUBTLE)]);
    out.push(vec![plain(crate::i18n::t("Mo Tu We Th Fr "), FAINT), plain(crate::i18n::t("Sa Su"), FAINT)]);
    let next = if first.month() == 12 { NaiveDate::from_ymd_opt(first.year() + 1, 1, 1) } else { NaiveDate::from_ymd_opt(first.year(), first.month() + 1, 1) };
    let days = next.map(|n| (n - first).num_days()).unwrap_or(30) as u32;
    let offset = first.weekday().num_days_from_monday();
    let mut line: Vec<(String, Rgb, Option<Rgb>)> = vec![plain("   ".repeat(offset as usize), FG)];
    for d in 1..=days {
        let slot = (offset + d - 1) % 7;
        let label = format!("{d:>2}");
        if d == today.day() {
            line.push((label, BG, Some(ACCENT)));
        } else {
            line.push(plain(label, if slot >= 5 { SUBTLE } else { FG }));
        }
        if slot == 6 {
            out.push(std::mem::take(&mut line));
        } else {
            line.push(plain(" ", FG));
        }
    }
    if !line.is_empty() {
        out.push(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_rows_and_labels() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 22).unwrap();
        let m = month(d);
        // name, weekdays, five weeks (1 Dec 2026 is a Tuesday)
        assert_eq!(m.len(), 7);
        let first: String = m[2].iter().map(|p| p.0.as_str()).collect();
        assert!(first.starts_with("    1  2"), "{first:?}");
        assert!(m.iter().flatten().any(|p| p.0 == "22" && p.2.is_some()));
        assert_eq!(day_label(d, d), "");
        assert_eq!(day_label(NaiveDate::from_ymd_opt(2027, 1, 5).unwrap(), d), "05.01 ");
        assert_eq!(cut("abcdef", 4), "abc…");
        assert_eq!(width(190, None), 32);
        assert_eq!(width(100, None), 33.min(100 / 3).max(20).min(32));
        assert_eq!(width(190, Some(80)), 63);
        assert_eq!(width(190, Some(5)), 20);
    }
}
