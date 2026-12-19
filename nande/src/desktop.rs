//! Composes the ASCII desktop (background, bar, frames, hints) into a Grid.

use crate::grid::{CellRect, Grid, Line, Rgb};
use crate::layout::WORKSPACES;
use crate::state::{window_title, Nan, BarHit};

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

    bar(&mut g, state, si);

    // the clock panel steps aside while a centered panel is open
    if screen.tiles.is_empty() && !(si == state.active && state.modal_open()) {
        empty_workspace(&mut g, state, screen.workspace);
    }

    for t in screen.tiles.iter().filter(|t| !t.floating && !t.fullscreen) {
        let f = t.frame;
        g.fill(f.inner(), ' ', BG, BG);
        let (line, color) = if t.focused { (Line::Single, ACCENT) } else { (Line::Single, LINE) };
        g.fill(CellRect::new(f.x, f.y, f.w, 1), ' ', BG, BG);
        g.frame(f, line, color);
        let title = window_title(&t.window);
        let title = if title.is_empty() { "untitled".to_string() } else { title };
        let label = format!(" {title} ");
        let end = g.text(f.x + 2, f.y, &label, if t.focused { TEXT } else { SUBTLE }, None, f.x + f.w - 2);
        let _ = end;
    }
    g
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

    let mut x = g.text(1, 0, "nan", if active { ACCENT } else { SUBTLE }, None, cols);
    hits.push((si, 0, x + 1, BarHit::Power));
    x = g.text(x + 1, 0, "│", LINE, None, cols);
    for i in 0..WORKSPACES {
        let x0 = x;
        let occupied = !state.workspaces[i].windows.is_empty();
        let elsewhere = state.screens.iter().enumerate().any(|(j, s)| j != si && s.workspace == i);
        let (label, color) = if i == screen.workspace {
            (format!("[{}]", i + 1), if active { ACCENT } else { TEXT })
        } else if elsewhere {
            (format!("<{}>", i + 1), SUBTLE)
        } else if occupied {
            (format!(" {} ", i + 1), TEXT)
        } else {
            (format!(" {} ", i + 1), FAINT)
        };
        x = g.text(x, 0, &label, color, None, cols);
        hits.push((si, x0, x, BarHit::Workspace(i)));
    }
    if state.workspaces[screen.workspace].monocle {
        let n = state.workspaces[screen.workspace].windows.len();
        x = g.text(x + 1, 0, &format!("M{n}"), ACCENT, None, cols);
    }
    if !state.minimized.is_empty() {
        let x0 = x + 1;
        x = g.text(x0, 0, &format!("_{}", state.minimized.len()), SUBTLE, None, cols);
        hits.push((si, x0, x, BarHit::Minimized));
    }
    x = g.text(x + 1, 0, "│", LINE, None, cols);

    // right side, built from the edge inwards
    let clock = chrono::Local::now().format("%a %d %b  %H:%M").to_string().to_lowercase();
    let cx = cols - 1 - clock.chars().count() as i32;
    g.text(cx, 0, &clock, TEXT, None, cols);
    hits.push((si, cx - 1, cols, BarHit::Clock));
    g.text(cx - 2, 0, "│", LINE, None, cols);

    let st = &state.stats;
    let mut parts: Vec<(String, Rgb)> = Vec::new();
    if state.dnd {
        parts.push(("dnd".into(), ORANGE));
    }
    if !state.notifications.is_empty() {
        parts.push((format!("!{}", state.notifications.len()), ORANGE));
    }
    // wifi, bluetooth, volume: each opens its own panel
    // (index in parts, panel)
    let mut net_kinds: Vec<(usize, usize)> = Vec::new();
    {
        let n = state.net.lock().unwrap();
        if n.has_nm {
            net_kinds.push((parts.len(), 0));
            parts.push(match (n.wifi_on, n.active_ap()) {
                (false, _) => ("wifi off".into(), FAINT),
                (true, None) => ("wifi --".into(), SUBTLE),
                (true, Some(a)) => {
                    let name: String = a.ssid.chars().take(14).collect();
                    (format!("wifi {name}"), if a.signal < 30 { ORANGE } else { SUBTLE })
                }
            });
        }
        if n.has_bt {
            net_kinds.push((parts.len(), 1));
            let conn: Vec<&str> = n.bt_connected().map(|d| d.name.as_str()).collect();
            parts.push(match (n.bt_on, conn.as_slice()) {
                (false, _) => ("bluetooth off".into(), FAINT),
                (true, []) => ("bluetooth on".into(), SUBTLE),
                (true, [one]) => (format!("bluetooth {}", one.chars().take(14).collect::<String>()), TEXT),
                (true, many) => (format!("bluetooth {} devices", many.len()), TEXT),
            });
        }
    }
    if let Some(l) = state.layout_label() {
        net_kinds.push((parts.len(), 99));
        parts.push((l, SUBTLE));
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
    if snd.is_some() {
        net_kinds.push((parts.len(), 2));
    }
    parts.extend(snd);
    if let Some(w) = &state.weather.lock().unwrap().data {
        let sky = crate::weather::Sky::from_code(w.code);
        parts.push((format!("{} {:.0}°", sky.mini(), w.temp), SUBTLE));
    }
    parts.push((format!("cpu {:.0}%", st.cpu * 100.0), if st.cpu > 0.85 { RED } else { SUBTLE }));
    parts.push((format!("mem {}", crate::stats::human(st.mem_used)), SUBTLE));
    if let Some((cap, status)) = &st.battery {
        let mark = if status == "charging" { "+" } else { "" };
        let col = if status != "charging" && *cap <= 15 { RED } else { SUBTLE };
        parts.push((format!("bat {cap}%{mark}"), col));
    }
    let info_w: i32 = parts.iter().map(|(t, _)| t.chars().count() as i32 + 2).sum();
    let mut ix = cx - 3 - info_w;
    let title_end = ix - 1;
    if ix > x + 6 {
        for (i, (t, c)) in parts.iter().enumerate() {
            let x0 = ix + 2;
            ix = g.text(x0, 0, t, *c, None, cx - 2);
            if let Some(k) = net_kinds.iter().find(|k| k.0 == i) {
                hits.push((si, x0, ix, if k.1 == 99 { BarHit::Layout } else { BarHit::Net(k.1) }));
            }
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

fn empty_workspace(g: &mut Grid, state: &Nan, ws: usize) {
    let now = chrono::Local::now();
    let blink = now.timestamp_subsec_millis() < 500;
    let time = now.format("%H:%M").to_string();
    let tw = crate::figlet::width(&time);
    let hint = format!("{m}+enter terminal   {m}+d run   {m}+F1 keys", m = state.config.modkey.label());
    let (w, h) = ((tw + 10).max(hint.chars().count() as i32 + 6), crate::figlet::HEIGHT + 8);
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
    crate::figlet::draw(g, x0 + (w - tw) / 2, y0 + 2, &time, ACCENT, FAINT, blink);
    let date = now.format("%A, %d %B %Y").to_string().to_lowercase();
    g.text(x0 + (w - date.chars().count() as i32) / 2, y0 + crate::figlet::HEIGHT + 3, &date, TEXT, None, x0 + w - 1);
    g.text(x0 + (w - hint.chars().count() as i32) / 2, y0 + crate::figlet::HEIGHT + 5, &hint, FAINT, None, x0 + w - 1);
}
