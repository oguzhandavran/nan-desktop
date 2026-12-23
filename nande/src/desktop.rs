//! Composes the ASCII desktop (background, bar, frames, hints) into a Grid.

use chrono::Datelike;
use crate::grid::{CellRect, Grid, Line, Rgb};
use crate::layout::WORKSPACES;
use crate::state::{window_title, Nan, BarHit};
use smithay::desktop::Window;

// ── the one palette: dark green and white. Every colour on screen comes from here.
// (BLUE is the accent slot; it holds green.) ──
pub const BG: Rgb = [0x00, 0x00, 0x00];
pub const TEXT: Rgb = [0xe8, 0xf0, 0xea];
pub const SUBTLE: Rgb = [0x6f, 0x9a, 0x7d];
pub const FAINT: Rgb = [0x2f, 0x55, 0x3b];
pub const LINE: Rgb = [0x1d, 0x3a, 0x27];
pub const BLUE: Rgb = [0x33, 0xdd, 0x66];
pub const GREEN: Rgb = [0x5f, 0xc9, 0x7e];
pub const ORANGE: Rgb = [0xff, 0xa6, 0x57];
pub const RED: Rgb = [0xff, 0x6b, 0x6b];
pub const PURPLE: Rgb = [0x9f, 0xe0, 0xb0];
pub const YELLOW: Rgb = [0xe8, 0xd8, 0x6a];
pub const ICE: Rgb = [0xc8, 0xf5, 0xd4];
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

    // background: a faint dot lattice (NANDE_BG=brain for the automaton)
    if let Some(w) = &screen.wall {
        w.draw(&mut g, 2, rows - 1);
    } else if state.config.brain {
        screen.brain.draw(&mut g, 2, rows - 1);
    } else {
        for y in (3..rows - 1).step_by(2) {
            for x in (2..cols - 1).step_by(4) {
                g.put(x, y, '·', LINE);
            }
        }
    }

    // the desktop folder at the left edge (under the windows unless pinned)
    let desk = state.desk_rect(si);
    if let (Some((r, view)), Some(d)) = (desk, state.desk.as_ref()) {
        // the pointer's cell, for the graph's hover light
        let pointer = (state.screen_at(state.pointer_loc) == Some(si)).then(|| {
            let local = state.pointer_loc - screen.origin.to_f64();
            ((local.x / state.cell_w as f64) as i32, (local.y / state.cell_h as f64) as i32)
        });
        d.draw(&mut g, r, view, pointer);
    }

    bar(&mut g, state, si);

    // the clock panel steps aside while a centered panel is open; it centres
    // in the room right of the desktop folder
    if screen.tiles.is_empty() && !(si == state.active && state.modal_open()) {
        empty_workspace(&mut g, state, screen.workspace, clock_left(state, si), cols - state.drawer_widths(si).1);
    }

    // sticky notes, on the first screen's desktop (windows cover them)
    if si == 0 {
        state.notes.draw(&mut g);
    }
    // the side drawers, in the room the windows leave them
    crate::drawers::draw(&mut g, state, si);

    for t in screen.tiles.iter().filter(|t| !t.floating && !t.fullscreen) {
        let f = t.frame;
        g.fill(f.inner(), ' ', BG, BG);
        let line = state.config.border();
        // the drop place of a window being dragged
        let target = state.drag.as_ref().is_some_and(|d| d.target.as_ref() == Some(&t.window));
        let color = if target {
            YELLOW
        } else if t.focused {
            ACCENT
        } else if state.urgent.contains(&t.window) {
            ORANGE
        } else {
            LINE
        };
        g.fill(CellRect::new(f.x, f.y, f.w, 1), ' ', BG, BG);
        g.frame(f, if target { Line::Double } else { line }, color);
        let ws = &state.workspaces[screen.workspace];
        let tabbed: Vec<(usize, &Window)> =
            ws.windows.iter().enumerate().filter(|(_, w)| ws.monocle && ws.float_rect(w).is_none()).collect();
        if tabbed.len() > 1 {
            tabs(&mut g, state, si, f, &tabbed, &t.window, color);
            continue;
        }
        let title = window_title(&t.window);
        let title = if title.is_empty() { "untitled".to_string() } else { title };
        let label = format!(" {title} ");
        let end = g.text(f.x + 2, f.y, &label, if t.focused { TEXT } else { SUBTLE }, None, f.x + f.w - 2);
        let _ = end;
    }
    // the bar, desktop folder or drawer item that has the keyboard (mod+F6)
    if let Some(r) = state.region_rect(si) {
        crate::keynav::invert(&mut g, r);
    }
    g
}

/// Monocle with several windows: their titles as tabs on the top border,
/// the shown one highlighted. A click on a tab shows that window.
fn tabs(g: &mut Grid, state: &Nan, si: usize, f: CellRect, windows: &[(usize, &Window)], shown: &Window, frame: Rgb) {
    let mut hits = state.tab_hits.borrow_mut();
    hits.retain(|h| h.0 != si);
    let (x0, x1) = (f.x + 1, f.x + f.w - 1);
    let n = windows.len() as i32;
    let width = ((x1 - x0) / n).max(4);
    for (k, (idx, w)) in windows.iter().enumerate() {
        let tx = x0 + k as i32 * width;
        if tx >= x1 {
            break;
        }
        let end = if k as i32 == n - 1 { x1 } else { (tx + width).min(x1) };
        let on = *w == shown;
        let title = window_title(w);
        let title = if title.is_empty() { "untitled".to_string() } else { title };
        let label = format!(" {}:{title} ", k + 1);
        if on {
            g.fill(CellRect::new(tx, f.y, end - tx, 1), ' ', BG, frame);
            g.text(tx, f.y, &label, BG, Some(frame), end);
        } else {
            g.text(tx, f.y, &label, SUBTLE, None, end - 1);
            if end < x1 {
                g.put(end - 1, f.y, '│', frame);
            }
        }
        hits.push((si, f.y, tx, end, *idx));
    }
}

/// Top bar: text only, thin separators, one accent.
///  nan │ 1 [2] 3 _1 │ window title ......  cpu 2%  mem 4.2G  bat 81%  ≈ 6° │ sat 19 dec  06:32
fn bar(g: &mut Grid, state: &Nan, si: usize) {
    let cols = g.cols;
    let screen = &state.screens[si];
    let active = si == state.active;
    g.fill(CellRect::new(0, 0, cols, 1), ' ', FG, BG);
    let mut hits = state.bar_hits.borrow_mut();
    hits.retain(|h| h.0 != si);

    // the side drawers' switches at the two ends of the first screen's bar
    let drawers = si == 0;
    let mut x = 1;
    if drawers {
        let on = state.config.general.drawer_left == Some(true);
        g.put(1, 0, '◧', if on { ACCENT } else { SUBTLE });
        hits.push((si, 0, 3, BarHit::Drawer(0)));
        x = 3;
    }
    let x0 = x;
    let mut x = g.text(x, 0, "nan", if active { ACCENT } else { SUBTLE }, None, cols);
    hits.push((si, x0, x + 1, BarHit::Power));
    x = g.text(x + 1, 0, "│", LINE, None, cols);
    for i in 0..WORKSPACES {
        let x0 = x;
        let occupied = !state.workspaces[i].windows.is_empty();
        let elsewhere = state.screens.iter().enumerate().any(|(j, s)| j != si && s.workspace == i);
        let urgent = state.ws_urgent(i);
        // "3" or "3:web" when the workspace has a name
        let n = crate::extworkspace::label(&state.config.general.workspace_names, i);
        let (label, color) = if urgent && i != screen.workspace {
            (format!("!{n}!"), ORANGE)
        } else if i == screen.workspace {
            (format!("[{n}]"), if active { ACCENT } else { TEXT })
        } else if elsewhere {
            (format!("<{n}>"), SUBTLE)
        } else if occupied {
            (format!(" {n} "), TEXT)
        } else {
            (format!(" {n} "), FAINT)
        };
        x = g.text(x, 0, &label, color, None, cols);
        hits.push((si, x0, x, BarHit::Workspace(i)));
    }
    // layout symbol, dwm style; a click steps to the next layout
    {
        let ws = &state.workspaces[screen.workspace];
        let x0 = x + 1;
        if ws.monocle {
            x = g.text(x0, 0, &format!("[{}]", ws.windows.len()), ACCENT, None, cols);
        } else {
            let sym = match ws.layout {
                crate::layout::Layout::Tile => "[]=",
                crate::layout::Layout::BStack => "TTT",
                crate::layout::Layout::Grid => "###",
                crate::layout::Layout::Columns => "|||",
                crate::layout::Layout::Scroll => "",
            };
            let sym = if ws.layout == crate::layout::Layout::Scroll {
                // columns off screen on each side: "2<>1"
                let n = ws.windows.iter().filter(|w| ws.float_rect(w).is_none()).count();
                let v = ws.scroll_visible().min(n.max(1));
                let right = n.saturating_sub(ws.scroll + v);
                let side = |k: usize| if k > 0 { k.to_string() } else { String::new() };
                format!("{}<>{}", side(ws.scroll), side(right))
            } else {
                sym.to_string()
            };
            x = g.text(x0, 0, &sym, FAINT, None, cols);
        }
        hits.push((si, x0, x, BarHit::LayoutCycle));
    }
    if !state.minimized.is_empty() {
        let x0 = x + 1;
        x = g.text(x0, 0, &format!("_{}", state.minimized.len()), SUBTLE, None, cols);
        hits.push((si, x0, x, BarHit::Minimized));
    }
    x = g.text(x + 1, 0, "│", LINE, None, cols);

    // right side, built from the edge inwards
    let clock = crate::i18n::date(&crate::clock::now().format("%a %d %b  %H:%M").to_string()).to_lowercase();
    let edge = if drawers { cols - 3 } else { cols - 1 };
    let cx = edge - clock.chars().count() as i32;
    g.text(cx, 0, &clock, TEXT, None, edge);
    hits.push((si, cx - 1, edge, BarHit::Clock));
    if drawers {
        let on = state.config.general.drawer_right == Some(true);
        g.put(cols - 2, 0, '◨', if on { ACCENT } else { SUBTLE });
        hits.push((si, edge, cols, BarHit::Drawer(1)));
    }
    g.text(cx - 2, 0, "│", LINE, None, cols);

    let st = &state.stats;
    // (text, color, priority, click): when the bar is too narrow the lowest
    // priority parts go first
    let mut parts: Vec<(String, Rgb, u8, Option<BarHit>)> = Vec::new();
    // tray items first (leftmost), passive ones hidden
    {
        let t = state.tray.lock().unwrap();
        let mut keys = state.tray_hits.borrow_mut();
        keys.clear();
        for it in t.items.iter().filter(|i| i.status != "Passive") {
            let open = state.tray_menu.as_ref().is_some_and(|m| m.key == it.key);
            let col = if open {
                ACCENT
            } else if it.status == "NeedsAttention" {
                ORANGE
            } else {
                SUBTLE
            };
            parts.push((it.label(), col, 3, Some(BarHit::Tray(keys.len()))));
            keys.push(it.key.clone());
        }
    }
    // now playing: "> title · artist", "|| ..." when paused
    {
        let m = state.mpris.lock().unwrap();
        if let Some(p) = m.current().filter(|p| !p.stopped) {
            let open = state.drop == Some(crate::dropdown::Drop::Media);
            let mark = if p.playing { ">" } else { "||" };
            let line: String = p.line().chars().take(32).collect();
            let col = if open { ACCENT } else if p.playing { TEXT } else { FAINT };
            parts.push((format!("{mark} {line}"), col, 3, Some(BarHit::Media)));
        }
    }
    // Claude Code quota: the window closest to running out
    if let Some(q) = &state.claude {
        let used = q.worst();
        let open = state.drop == Some(crate::dropdown::Drop::Claude);
        let col = if open {
            ACCENT
        } else if used >= 95.0 {
            RED
        } else if used >= 80.0 {
            ORANGE
        } else {
            SUBTLE
        };
        parts.push((format!("claude {used:.0}%"), col, if used >= 80.0 { 4 } else { 2 }, Some(BarHit::Claude)));
    }
    if state.caffeine {
        parts.push(("awake".into(), ACCENT, 5, Some(BarHit::Caffeine)));
    }
    {
        let n = state.updates.lock().unwrap().total();
        if n > 0 {
            parts.push((format!("upd {n}"), SUBTLE, 3, Some(BarHit::Updates)));
        }
    }
    {
        let jobs = state.printing.lock().unwrap().jobs;
        if jobs > 0 {
            parts.push((format!("print {jobs}"), SUBTLE, 3, None));
        }
    }
    if let Some(rec) = state.recording_label() {
        parts.push((rec, RED, 6, Some(BarHit::Record)));
    }
    // a microphone is recording: always shown, never dropped
    {
        let n = state.net.lock().unwrap();
        if let Some(app) = n.mic_users.first() {
            let more = if n.mic_users.len() > 1 { format!(" +{}", n.mic_users.len() - 1) } else { String::new() };
            let app: String = app.to_lowercase().chars().take(12).collect();
            parts.push((format!("mic {app}{more}"), RED, 6, Some(BarHit::Net(2))));
        }
    }
    if state.gamma.night {
        parts.push(("night".into(), ORANGE, 5, Some(BarHit::NightLight)));
    }
    if state.quiet() {
        parts.push(("dnd".into(), ORANGE, 5, None));
    }
    if !state.notifications.is_empty() {
        parts.push((format!("!{}", state.notifications.len()), ORANGE, 5, None));
    }
    // wifi, bluetooth, volume: each opens its own panel
    {
        let n = state.net.lock().unwrap();
        if n.has_nm {
            let (t, c) = match (n.wifi_on, n.active_ap()) {
                (false, _) => ("wifi off".into(), FAINT),
                (true, None) => ("wifi --".into(), SUBTLE),
                (true, Some(a)) => {
                    let name: String = a.ssid.chars().take(14).collect();
                    (format!("wifi {name}"), if a.signal < 30 { ORANGE } else { SUBTLE })
                }
            };
            parts.push((t, c, 4, Some(BarHit::Net(0))));
        }
        if let Some((name, _)) = n.vpns.iter().find(|v| v.1) {
            let name: String = name.chars().take(14).collect();
            parts.push((format!("vpn {name}"), GREEN, 4, Some(BarHit::Net(0))));
        }
        if n.has_bt {
            let conn: Vec<&str> = n.bt_connected().map(|d| d.name.as_str()).collect();
            let (t, c) = match (n.bt_on, conn.as_slice()) {
                (false, _) => ("bluetooth off".into(), FAINT),
                (true, []) => ("bluetooth on".into(), SUBTLE),
                (true, [one]) => (format!("bluetooth {}", one.chars().take(14).collect::<String>()), TEXT),
                (true, many) => (format!("bluetooth {} devices", many.len()), TEXT),
            };
            parts.push((t, c, 4, Some(BarHit::Net(1))));
        }
    }
    if let Some(l) = state.layout_label() {
        parts.push((l, SUBTLE, 4, Some(BarHit::Layout)));
    }
    // output volume; clicking opens the sound section
    let snd = {
        let n = state.net.lock().unwrap();
        n.default_output().map(|o| {
            if o.mute {
                ("vol mute".to_string(), ORANGE)
            } else {
                (format!("vol {}%", o.volume), SUBTLE)
            }
        })
    };
    if let Some((t, c)) = snd {
        parts.push((t, c, 4, Some(BarHit::Net(2))));
    }
    if let Some(w) = &state.weather.lock().unwrap().data {
        let sky = crate::weather::Sky::from_code(w.code);
        parts.push((format!("{} {:.0}°", sky.mini(), w.temp), SUBTLE, 1, Some(BarHit::Weather)));
    }
    let hot = st.cpu > 0.85;
    parts.push((format!("cpu {:.0}%", st.cpu * 100.0), if hot { RED } else { SUBTLE }, if hot { 4 } else { 2 }, None));
    parts.push((format!("mem {}", crate::stats::human(st.mem_used)), SUBTLE, 0, None));
    if let Some((cap, status)) = &st.battery {
        let mark = if status == "charging" { "+" } else { "" };
        let low = status != "charging" && *cap <= 15;
        parts.push((format!("bat {cap}%{mark}"), if low { RED } else { SUBTLE }, if low { 5 } else { 3 }, None));
    }
    // leave at least 12 columns for the window title
    let room = cx - 3 - (x + 14);
    let width = |p: &[(String, Rgb, u8, Option<BarHit>)]| p.iter().map(|(t, ..)| t.chars().count() as i32 + 2).sum::<i32>();
    while !parts.is_empty() && width(&parts) > room {
        let lowest = parts.iter().map(|p| p.2).min().unwrap_or(0);
        // drop the rightmost part of the lowest priority
        let i = parts.iter().rposition(|p| p.2 == lowest).unwrap_or(0);
        parts.remove(i);
    }
    let mut ix = cx - 3 - width(&parts);
    let title_end = ix - 1;
    for (t, c, _, hit) in &parts {
        let x0 = ix + 2;
        ix = g.text(x0, 0, t, *c, None, cx - 2);
        if let Some(h) = hit {
            hits.push((si, x0, ix, *h));
        }
    }
    if let Some(w) = state.workspaces[screen.workspace].focused() {
        g.text(x + 2, 0, &window_title(w), if active { TEXT } else { SUBTLE }, None, title_end.max(x + 2));
    }
    // rule under the bar
    for x in 0..cols {
        g.put(x, 1, '─', LINE);
    }
}

// ── empty workspace: a big ASCII clock in a panel ──

fn clock_hint(state: &Nan) -> String {
    format!("{m}+enter terminal   {m}+d run   {m}+F1 keys", m = state.config.modkey.label())
}

/// The time shown: with seconds when they fit.
fn clock_time(cols: i32) -> String {
    let mut time = crate::clock::now().format("%H:%M:%S").to_string();
    if crate::segclock::SMALL.width(&time) + 10 > cols - 4 {
        time.truncate(5);
    }
    time
}

/// Is the clock panel open (else folded to one line)?
pub fn clock_open(state: &Nan) -> bool {
    state.config.general.desk_clock != Some(false)
}

/// The folded clock's line.
fn clock_line() -> String {
    let now = crate::clock::now();
    let date = crate::i18n::date(&now.format("%a %d %b").to_string()).to_lowercase();
    format!("{}  ·  {date}", now.format("%H:%M"))
}

/// Left edge of the room for the clock on screen `si` (right of the tree).
pub fn clock_left(state: &Nan, si: usize) -> i32 {
    state.desk_rect(si).filter(|(_, v)| *v == crate::desk::View::Tree).map(|(r, _)| r.x + r.w + 1).unwrap_or(state.drawer_widths(si).0)
}

/// Where the empty workspace's clock goes on a `cols` x `rows` screen,
/// right of `left` (the desktop folder), if it fits: the panel, or its
/// folded line at the panel's middle.
pub fn clock_rect(state: &Nan, cols: i32, rows: i32, left: i32) -> Option<CellRect> {
    let r = clock_panel_rect(state, cols, rows, left)?;
    if clock_open(state) {
        return Some(r);
    }
    let w = clock_line().chars().count() as i32 + 4;
    Some(CellRect::new(r.x + (r.w - w) / 2, r.y + r.h / 2, w, 1))
}

/// Rows of the day's passage card under the clock.
const CARD_H: i32 = 8;

/// Is the passage card open (else folded to its heading line)?
pub fn card_open(state: &Nan) -> bool {
    state.config.general.daily_card != Some(false)
}

/// Rows the card takes: all of it, or the heading alone.
fn card_h(state: &Nan) -> i32 {
    if card_open(state) { CARD_H } else { 1 }
}

/// The day's passage, when it shows on the desktop.
fn daily_today(state: &Nan) -> Option<&'static crate::daily::Entry> {
    if state.config.general.daily == Some(false) {
        return None;
    }
    let d = crate::clock::now().date_naive();
    crate::daily::entry(d.month(), d.day())
}

/// Where the day's passage card goes: under the clock, as wide as its panel.
pub fn daily_rect(state: &Nan, cols: i32, rows: i32, left: i32) -> Option<CellRect> {
    daily_today(state)?;
    let c = clock_rect(state, cols, rows, left)?;
    let p = clock_panel_rect(state, cols, rows, left)?;
    let w = p.w.max(56).min(cols - left - 4);
    let x = (p.x + (p.w - w) / 2).max(left + 1);
    let y = c.y + c.h + 1;
    let h = card_h(state);
    (y + h < rows && w >= 30).then(|| CellRect::new(x, y, w, h))
}

/// The clock and the passage card together (for the graph to keep clear of).
pub fn clock_area(state: &Nan, cols: i32, rows: i32, left: i32) -> Option<CellRect> {
    let c = clock_rect(state, cols, rows, left)?;
    Some(match daily_rect(state, cols, rows, left) {
        Some(d) => {
            let (x0, y0) = (c.x.min(d.x), c.y.min(d.y));
            let (x1, y1) = ((c.x + c.w).max(d.x + d.w), (c.y + c.h).max(d.y + d.h));
            CellRect::new(x0, y0, x1 - x0, y1 - y0)
        }
        None => c,
    })
}

/// The card: a ruled heading, the title, the quote (cut to fit) and its source.
fn daily_card(g: &mut Grid, r: CellRect, e: &crate::daily::Entry) {
    g.fill(r, ' ', FG, BG);
    let end = r.x + r.w;
    let label = format!(" {} ", crate::i18n::t("daily passage"));
    for x in r.x..end {
        g.put(x, r.y, '─', LINE);
    }
    let x = g.text(r.x + 2, r.y, &label, SUBTLE, Some(BG), end);
    // a click on the heading folds the card: − open, + folded (the title shows)
    if r.h == 1 {
        let room = (end - 6 - x).max(0) as usize;
        let title: String = e.title.chars().take(room).collect();
        if room > 4 {
            g.text(x, r.y, &format!("{} ", title.to_lowercase()), ACCENT, Some(BG), end - 5);
        }
        g.text(end - 5, r.y, " + ", FAINT, Some(BG), end);
        return;
    }
    g.text(end - 5, r.y, " − ", FAINT, Some(BG), end);
    let tw = (r.w - 4) as usize;
    let title: String = e.title.chars().take(tw).collect();
    g.text(r.x + 2, r.y + 1, &title, ACCENT, None, end);
    let text = if e.quote.is_empty() { e.body.first().cloned().unwrap_or_default() } else { e.quote.clone() };
    let mut lines = crate::daily::wrap(&text, tw);
    let room = (r.h - 4) as usize;
    if lines.len() > room {
        lines.truncate(room);
        if let Some(l) = lines.last_mut() {
            let keep: String = l.chars().take(tw.saturating_sub(2)).collect();
            *l = format!("{keep} …");
        }
    }
    for (k, l) in lines.iter().enumerate() {
        g.text(r.x + 2, r.y + 2 + k as i32, l, TEXT, None, end);
    }
    if !e.source.is_empty() {
        let src: String = format!("— {}", e.source).chars().take(tw).collect();
        g.text(end - 2 - src.chars().count() as i32, r.y + r.h - 1, &src, FAINT, None, end);
    }
}

fn clock_panel_rect(state: &Nan, cols: i32, rows: i32, left: i32) -> Option<CellRect> {
    let clock = crate::segclock::SMALL;
    let tw = clock.width(&clock_time(cols));
    let (w, h) = ((tw + 10).max(clock_hint(state).chars().count() as i32 + 6), clock.height() + 9);
    // beside the desktop folder, or not at all when it does not fit there
    if left > 0 && cols - left < w + 2 {
        return None;
    }
    let x0 = if left > 0 { left + (cols - left - w) / 2 } else { (cols - w) / 2 };
    // with the passage card under it, the two are centred together
    let below = if daily_today(state).is_some() {
        if clock_open(state) { card_h(state) + 1 } else { card_h(state) + 1 - h / 2 }
    } else {
        0
    };
    let y0 = ((rows - h - below) / 2).max(3);
    (x0 >= 1 && y0 >= 3).then(|| CellRect::new(x0, y0, w, h))
}

/// `cols`: the room's right edge (the right drawer is past it).
/// The widgets in the empty workspace's lower right corner: the month, and
/// the system's state (cpu, memory, disk, battery, uptime). Only where they
/// keep clear of the clock and the passage card.
fn desk_widgets(g: &mut Grid, state: &Nan, left: i32, cols: i32) {
    if state.config.general.desk_widgets == Some(false) {
        return;
    }
    const W: i32 = 26;
    let x = cols - W - 2;
    let clear = clock_area(state, cols, g.rows, left).is_none_or(|a| x > a.x + a.w + 1);
    if !clear || x <= left + 1 {
        return;
    }
    let t = crate::i18n::t;
    let s = &state.stats;
    let gib = |b: u64| b as f64 / 1_073_741_824.0;
    let mut lines: Vec<(String, String)> = vec![
        (t("cpu").into(), format!("{:>3.0}%", s.cpu * 100.0)),
        (t("memory").into(), format!("{:.1}/{:.0}G", gib(s.mem_used), gib(s.mem_total))),
        (t("disk").into(), format!("{:.0}/{:.0}G", gib(s.disk_used), gib(s.disk_total))),
    ];
    if let Some((pct, st)) = &s.battery {
        lines.push((t("battery").into(), format!("{pct}% {}", t(st.as_str()))));
    }
    if let Some(c) = s.temp_c {
        lines.push((t("temperature").into(), format!("{c:.0}°C")));
    }
    lines.push((t("uptime").into(), format!("{}h {:02}m", s.uptime_s / 3600, s.uptime_s / 60 % 60)));
    let sh = lines.len() as i32 + 2;
    let month = crate::drawers::month(crate::clock::now().date_naive());
    let mh = month.len() as i32 + 2;
    let mut y = g.rows - 2 - sh;
    if y < 3 {
        return;
    }
    let r = CellRect::new(x, y, W, sh);
    g.fill(r, ' ', FG, BG);
    g.frame(r, Line::Single, LINE);
    g.text(x + 2, y, &format!(" {} ", t("system")), SUBTLE, None, x + W - 2);
    for (k, (label, value)) in lines.iter().enumerate() {
        let ly = y + 1 + k as i32;
        g.text(x + 2, ly, label, FAINT, None, x + W - 2);
        let vx = x + W - 2 - value.chars().count() as i32;
        g.text(vx, ly, value, TEXT, None, x + W - 1);
    }
    y -= mh + 1;
    if y < 3 {
        return;
    }
    let r = CellRect::new(x, y, W, mh);
    g.fill(r, ' ', FG, BG);
    g.frame(r, Line::Single, LINE);
    for (k, row) in month.iter().enumerate() {
        let mut cx = x + 3;
        for (text, fg, bg) in row {
            cx = g.text(cx, y + 1 + k as i32, text, *fg, *bg, x + W - 1);
        }
    }
}

fn empty_workspace(g: &mut Grid, state: &Nan, ws: usize, left: i32, cols: i32) {
    desk_widgets(g, state, left, cols);
    if let (Some(r), Some(e)) = (daily_rect(state, cols, g.rows, left), daily_today(state)) {
        daily_card(g, r, e);
    }
    let clock = crate::segclock::SMALL;
    let now = crate::clock::now();
    let blink = now.timestamp_subsec_millis() < 500;
    let hint = clock_hint(state);
    let time = clock_time(cols);
    let tw = clock.width(&time);
    let Some(r) = clock_rect(state, cols, g.rows, left) else { return };
    let (x0, y0, w) = (r.x, r.y, r.w);
    if !clock_open(state) {
        // folded: one line, ─ 21:40 · pzt 21 ara ─
        g.fill(r, ' ', FG, BG);
        g.put(x0, y0, '─', LINE);
        g.put(x0 + w - 1, y0, '─', LINE);
        let line = clock_line();
        let x = g.text(x0 + 2, y0, &line[..5], ACCENT, None, x0 + w - 1);
        g.text(x, y0, &line[5..], SUBTLE, None, x0 + w - 1);
        return;
    }
    g.fill(r, ' ', FG, BG);
    g.frame(r, Line::Single, LINE);
    g.text(x0 + 2, y0, &format!(" workspace {} ", ws + 1), SUBTLE, None, x0 + w - 2);
    // a click on the panel folds it
    g.text(x0 + w - 5, y0, " − ", FAINT, None, x0 + w - 1);
    let cx = x0 + (w - tw) / 2;
    clock.draw(g, cx, y0 + 2, &time, ACCENT, FAINT, blink);
    // dotted rule, then date · 24h · week, as on the clock face
    let ry = y0 + clock.height() + 3;
    for xx in cx..cx + tw {
        g.put(xx, ry, '·', FAINT);
    }
    let date = crate::i18n::date(&now.format("%a  %d %b %Y").to_string()).to_lowercase();
    g.text(cx, ry + 1, &date, TEXT, None, cx + tw);
    let week = now.format("week %V").to_string();
    g.text(cx + tw - week.chars().count() as i32, ry + 1, &week, SUBTLE, None, cx + tw);
    let mid = cx + (tw - 3) / 2;
    if mid > cx + date.chars().count() as i32 + 1 {
        g.text(mid, ry + 1, "24h", FAINT, None, cx + tw);
    }
    g.text(x0 + (w - hint.chars().count() as i32) / 2, ry + 3, &hint, FAINT, None, x0 + w - 1);
}
