//! Composes the ASCII desktop (background, bar, frames, hints) into a Grid.

use crate::grid::{CellRect, Grid, Line, Rgb};
use crate::layout::WORKSPACES;
use crate::state::{window_title, Nan, BarHit};

// ── the one palette (GitHub-dark style). Every colour on screen comes from here. ──
pub const BG: Rgb = [0x00, 0x00, 0x00];
pub const TEXT: Rgb = [0xe6, 0xed, 0xf3];
pub const SUBTLE: Rgb = [0x8b, 0x94, 0x9e];
pub const FAINT: Rgb = [0x48, 0x4f, 0x58];
pub const LINE: Rgb = [0x30, 0x36, 0x3d];
pub const BLUE: Rgb = [0x79, 0xc0, 0xff];
pub const GREEN: Rgb = [0x7e, 0xe7, 0x87];
pub const ORANGE: Rgb = [0xff, 0xa6, 0x57];
pub const RED: Rgb = [0xff, 0x7b, 0x72];
pub const PURPLE: Rgb = [0xd2, 0xa8, 0xff];
pub const YELLOW: Rgb = [0xf2, 0xcc, 0x60];
pub const ICE: Rgb = [0xa5, 0xd6, 0xff];
/// Roles
pub const FG: Rgb = TEXT;
pub const ACCENT: Rgb = BLUE;
pub const MID: Rgb = SUBTLE;
pub const DIM: Rgb = FAINT;
/// Accent colours in a fixed order, for things that need several (background, events).
pub const SPECTRUM: [Rgb; 7] = [BLUE, PURPLE, ICE, GREEN, YELLOW, ORANGE, RED];

pub fn compose(state: &Nan, si: usize) -> Grid {
    let screen = &state.screens[si];
    let (cols, rows) = (screen.cols, screen.rows);
    let mut g = Grid::new(cols, rows, BG);

    // background: Brian's Brain (NANDE_BG=dots for the old lattice)
    if let Some(w) = &screen.wall {
        w.draw(&mut g, 2, rows - 1);
    } else if state.config.brain {
        screen.brain.draw(&mut g, 2, rows - 1);
    } else {
        for y in (2..rows - 1).step_by(2) {
            for x in (1..cols).step_by(4) {
                g.put(x, y, '·', DIM);
            }
        }
    }

    bar(&mut g, state, si);
    hints(&mut g, state);

    if screen.tiles.is_empty() {
        empty_workspace(&mut g, state, screen.workspace);
    }

    for t in screen.tiles.iter().filter(|t| !t.floating) {
        let f = t.frame;
        g.fill(f.inner(), ' ', BG, BG);
        let (line, color) = if t.focused { (Line::Single, ACCENT) } else { (Line::Single, MID) };
        g.fill(CellRect::new(f.x, f.y, f.w, 1), ' ', BG, BG);
        g.frame(f, line, color);
        let title = window_title(&t.window);
        let title = if title.is_empty() { "untitled".to_string() } else { title };
        let label = format!(" {title} ");
        let end = g.text(f.x + 2, f.y, &label, if t.focused { ACCENT } else { FG }, None, f.x + f.w - 2);
        let _ = end;
    }
    g
}

fn bar(g: &mut Grid, state: &Nan, si: usize) {
    let cols = g.cols;
    let screen = &state.screens[si];
    let active = si == state.active;
    g.fill(CellRect::new(0, 0, cols, 1), ' ', FG, BG);
    let tag = if active { ACCENT } else { FAINT };
    let mut x = g.text(0, 0, " NaN ", BG, Some(tag), cols);
    let mut hits = state.bar_hits.borrow_mut();
    hits.retain(|h| h.0 != si);
    hits.push((si, 0, x, BarHit::Power));
    x += 1;
    for i in 0..WORKSPACES {
        let x0 = x;
        let occupied = !state.workspaces[i].windows.is_empty();
        let elsewhere = state.screens.iter().enumerate().any(|(j, s)| j != si && s.workspace == i);
        if i == screen.workspace {
            x = g.text(x, 0, &format!("[{}]", i + 1), if active { ACCENT } else { FG }, None, cols);
        } else if elsewhere {
            x = g.text(x, 0, &format!("<{}>", i + 1), MID, None, cols);
        } else if occupied {
            x = g.text(x, 0, &format!(" {} ", i + 1), FG, None, cols);
        } else {
            x = g.text(x, 0, &format!(" {} ", i + 1), DIM, None, cols);
        }
        hits.push((si, x0, x, BarHit::Workspace(i)));
    }
    if !state.minimized.is_empty() {
        let x0 = x + 1;
        x = g.text(x0, 0, &format!("_{}", state.minimized.len()), ACCENT, None, cols);
        hits.push((si, x0, x, BarHit::Minimized));
    }
    let clock = chrono::Local::now().format(" %a %d %b  %H:%M ").to_string();
    let cx = cols - clock.chars().count() as i32;
    // live readings, left of the clock
    let st = &state.stats;
    let mut info = format!("cpu {:>2.0}%  mem {}", st.cpu * 100.0, crate::stats::human(st.mem_used));
    if let Some((cap, status)) = &st.battery {
        let mark = if status == "charging" { "+" } else if status == "discharging" { "-" } else { "" };
        info.push_str(&format!("  bat {cap}%{mark}"));
    }
    if let Some(w) = &state.weather.lock().unwrap().data {
        let sky = crate::weather::Sky::from_code(w.code);
        info = format!("{} {:.0}°  {info}", sky.mini(), w.temp);
    }
    if !state.notifications.is_empty() {
        info = format!("!{}  {info}", state.notifications.len());
    }
    info.push(' ');
    let ix = cx - info.chars().count() as i32;
    let cx_title = ix;
    x = g.text(x + 1, 0, "│ ", MID, None, cx_title);
    if let Some(w) = state.workspaces[screen.workspace].focused() {
        g.text(x, 0, &window_title(w), FG, None, cx_title - 2);
    }
    if ix > x + 4 {
        g.text(ix, 0, &info, MID, None, cx);
    }
    g.text(cx, 0, &clock, BG, Some(tag), cols);
    hits.push((si, cx, cols, BarHit::Clock));
    // rule under the bar
    for x in 0..cols {
        g.put(x, 1, '─', LINE);
    }
}

fn hints(g: &mut Grid, state: &Nan) {
    let y = g.rows - 1;
    let m = state.config.modkey.label();
    let text = format!(
        " {m}+enter term  {m}+d run  {m}+a dash  {m}+q close  {m}+j/k focus  {m}+shift+j/k swap  {m}+h/l size  {m}+space master  {m}+1-9 ws  {m}+o screen  {m}+m min  {m}+shift+m restore  {m}+c cal  {m}+esc lock  {m}+shift+p power  {m}+n dismiss  {m}+shift+e exit"
    );
    g.text(0, y, &text, MID, None, g.cols);
}

// ── empty workspace: a big ASCII clock in a panel ──

fn empty_workspace(g: &mut Grid, state: &Nan, ws: usize) {
    let now = chrono::Local::now();
    let blink = now.timestamp_subsec_millis() < 500;
    let time = now.format("%H:%M").to_string();
    let tw = crate::figlet::width(&time);
    let (w, h) = (tw + 10, crate::figlet::HEIGHT + 8);
    let x0 = (g.cols - w) / 2;
    let y0 = (g.rows - h) / 2;
    if x0 < 1 || y0 < 3 {
        return;
    }
    let r = CellRect::new(x0, y0, w, h);
    g.fill(r, ' ', FG, BG);
    g.frame(r, Line::Single, LINE);
    g.text(x0 + 2, y0, &format!(" workspace {} ", ws + 1), SUBTLE, None, x0 + w - 2);
    let secs = now.format(" :%S ").to_string();
    g.text(x0 + w - 7, y0, &secs, FAINT, None, x0 + w - 1);
    crate::figlet::draw(g, x0 + 5, y0 + 2, &time, ACCENT, FAINT, blink);
    let date = now.format("%A, %d %B %Y").to_string().to_lowercase();
    g.text(x0 + (w - date.chars().count() as i32) / 2, y0 + crate::figlet::HEIGHT + 3, &date, TEXT, None, x0 + w - 1);
    let hint = format!("{}+enter terminal   {}+d run", state.config.modkey.label(), state.config.modkey.label());
    g.text(x0 + (w - hint.chars().count() as i32) / 2, y0 + crate::figlet::HEIGHT + 5, &hint, FAINT, None, x0 + w - 1);
}
