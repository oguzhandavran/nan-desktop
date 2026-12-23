//! The overlay layer: drawn above windows on a transparent grid.
//! Holds the launcher, the dashboard and notification toasts.

use chrono::{Datelike, Local, NaiveDate};

use crate::desktop::{ACCENT, BG, DIM, FG, MID, RED};
use crate::grid::{CellRect, Grid, Line, Rgb};
use crate::guard::{self, Panel};
use crate::layout::WORKSPACES;
use crate::state::{window_title, Nan};
use crate::stats::{human, uptime};

pub fn compose(state: &Nan, si: usize) -> Grid {
    let s = &state.screens[si];
    if state.lock.is_some() {
        return lock_screen(state, s.cols, s.rows);
    }
    let mut g = Grid::transparent(s.cols, s.rows);
    float_frames(&mut g, state, si);
    if si == state.active {
        osd(&mut g, state);
        if state.dashboard {
            guard::draw(Panel::Dashboard, || dashboard(&mut g, state));
        }
        toasts(&mut g, state);
        if state.weather_panel {
            guard::draw(Panel::Weather, || weather_panel(&mut g, state));
        }
        if let Some(p) = &state.clock_panel {
            guard::draw(Panel::Clocks, || crate::clocks::draw(&mut g, &state.clocks, p));
        }
        if let Some(b) = &state.kanban {
            guard::draw(Panel::Kanban, || crate::kanban::draw(&mut g, b));
        }
        if let Some(p) = &state.reminders {
            guard::draw(Panel::Reminders, || crate::reminders::draw(&mut g, p));
        }
        if let Some(c) = &state.calendar {
            guard::draw(Panel::Calendar, || calendar_panel(&mut g, c));
        }
        if state.launcher.is_some() {
            guard::draw(Panel::Launcher, || launcher(&mut g, state));
        }
        if state.help {
            guard::draw(Panel::Help, || help(&mut g, state));
        }
        if let Some(t) = &state.tour {
            crate::tour::draw(&mut g, t, state.config.modkey.label());
        }
        if let Some(p) = &state.net_panel {
            guard::draw(Panel::Net, || net_panel(&mut g, state, p));
        }
        if let Some(sel) = state.center {
            guard::draw(Panel::Center, || notification_center(&mut g, state, sel));
        }
        if let Some(sel) = state.clip_panel {
            guard::draw(Panel::Clipboard, || clipboard_panel(&mut g, state, sel));
        }
        if let Some(sel) = state.power {
            guard::draw(Panel::Power, || power_menu(&mut g, sel, state));
        }
        if let Some(sw) = &state.switcher {
            guard::draw(Panel::Switcher, || switcher(&mut g, state, sw));
        }
        if let Some(f) = &state.files {
            guard::draw(Panel::Files, || files_panel(&mut g, f));
        }
        if let Some(t) = &state.tasks {
            guard::draw(Panel::Tasks, || tasks_panel(&mut g, t));
        }
        if let Some(a) = &state.app {
            guard::draw(Panel::App, || a.draw(&mut g));
        }
        if let Some(d) = &state.displays {
            guard::draw(Panel::Displays, || displays_panel(&mut g, d));
        }
        if let Some(o) = &state.overview {
            guard::draw(Panel::Overview, || overview(&mut g, state, o));
        }
        if let Some(s) = &state.settings {
            guard::draw(Panel::Settings, || settings_panel(&mut g, state, s));
        }
        if let Some(e) = &state.editor {
            guard::draw(Panel::Editor, || editor_panel(&mut g, e, &state.editor_tab_names()));
        }
        if let Some(v) = &state.image_view {
            guard::draw(Panel::ImageView, || image_caption(&mut g, state, v));
        }
        if let Some(d) = state.polkit.first() {
            polkit_dialog(&mut g, d);
        } else if let Some(p) = state.portal.picks.first() {
            portal_picker(&mut g, p);
        }
        if let Some(m) = &state.tray_menu {
            guard::draw(Panel::Tray, || tray_menu(&mut g, state, si, m));
        }
        match state.drop {
            Some(crate::dropdown::Drop::Media) => guard::draw(Panel::Drop, || media_panel(&mut g, state, si)),
            Some(crate::dropdown::Drop::Claude) => guard::draw(Panel::Drop, || claude_panel(&mut g, state, si)),
            None => {}
        }
    }
    if state.color_pick && !state.captures_pending_pick() {
        let hint = crate::i18n::t(" click a pixel to copy its color   esc: cancel ");
        let w = hint.chars().count() as i32;
        let x = (g.cols - w) / 2;
        let r = CellRect::new(x - 1, 2, w + 2, 3);
        g.fill(r, ' ', FG, BG);
        g.frame(r, Line::Single, ACCENT);
        g.text(x, 3, hint, FG, None, x + w);
    }
    if let Some(o) = state.osk.as_ref().filter(|o| o.screen == si) {
        guard::draw(Panel::Osk, || osk(&mut g, o));
    }
    if state.shot_select.as_ref().is_some_and(|s| s.screen == si) {
        shot_select(&mut g, state, si);
    }
    if let (Some(sel), true) = (state.record_menu, si == state.active) {
        record_menu(&mut g, state, sel);
    }
    // files being dragged: their name beside the pointer
    if let (Some(label), Some(s)) = (state.drag_label(), state.screens.get(si)) {
        let p = state.pointer_loc - s.origin.to_f64();
        if p.x >= 0.0 && p.y >= 0.0 && p.x < s.size.0 as f64 && p.y < s.size.1 as f64 {
            let (x, y) = ((p.x / state.cell_w as f64) as i32 + 2, (p.y / state.cell_h as f64) as i32 + 1);
            let text = format!(" {label} ");
            g.text(x, y, &text, BG, Some(ACCENT), g.cols);
        }
    }
    if let Some((t0, dir, screen)) = state.transition {
        if screen == si {
            wipe(&mut g, t0.elapsed().as_secs_f32(), dir);
        }
    }
    g
}

/// Workspace switch: a soft band of shade characters sweeps across, 0.2s.
const WIPE_SECS: f32 = 0.2;

fn wipe(g: &mut Grid, t: f32, dir: i32) {
    if t >= WIPE_SECS {
        return;
    }
    let (cols, rows) = (g.cols, g.rows);
    // ease out: fast start, gentle stop
    let p = 1.0 - (1.0 - t / WIPE_SECS).powi(2);
    let head = (p * (cols + 6) as f32) as i32;
    let band = ['█', '▓', '▒', '░'];
    for (k, ch) in band.iter().enumerate() {
        let x = if dir > 0 { head - k as i32 } else { cols - 1 - head + k as i32 };
        if !(0..cols).contains(&x) {
            continue;
        }
        let shade = [ACCENT, ACCENT, MID, DIM][k];
        for y in 2..rows {
            g.put_bg(x, y, *ch, shade, BG);
        }
    }
}

/// A picture in cells: each cell is two pixels, the top one as the "▀" and the
/// bottom one as the background. Fitted inside `area`, aspect kept (cells are
/// about twice as tall as wide, so a cell row holds two pixel rows).
fn half_blocks(g: &mut Grid, area: CellRect, pic: &(u32, u32, Vec<[u8; 3]>)) {
    let (pw, ph, px) = (pic.0 as f32, pic.1 as f32, &pic.2);
    if area.w < 2 || area.h < 1 || pw < 1.0 || ph < 1.0 {
        return;
    }
    let scale = (area.w as f32 / pw).min(area.h as f32 * 2.0 / ph);
    let (cols, rows2) = ((pw * scale).max(1.0) as i32, (ph * scale).max(2.0) as i32);
    let sample = |x: i32, y: i32| -> Rgb {
        let sx = ((x as f32 + 0.5) / scale).min(pw - 1.0) as u32;
        let sy = ((y as f32 + 0.5) / scale).min(ph - 1.0) as u32;
        px[(sy * pic.0 + sx) as usize]
    };
    for cy in 0..rows2 / 2 {
        for cx in 0..cols {
            let top = sample(cx, cy * 2);
            let bottom = sample(cx, cy * 2 + 1);
            g.put_bg(area.x + cx, area.y + cy, '▀', top, bottom);
        }
    }
}

fn viewer(g: &mut Grid, r: CellRect, v: &crate::files::Viewer) {
    let right = r.x + r.w - 2;
    let top = r.y + 3;
    let bottom = r.y + r.h - 3;
    let rows = (bottom - top).max(1) as usize;
    let digits = v.lines.len().max(1).to_string().len() as i32;
    let q = v.search.as_deref().unwrap_or("").to_lowercase();
    for (i, line) in v.lines.iter().enumerate().skip(v.top).take(rows) {
        let y = top + (i - v.top) as i32;
        let hit = v.hits.binary_search(&i).is_ok();
        g.text(r.x + 2, y, &format!("{:>w$}", i + 1, w = digits as usize), if hit { ACCENT } else { DIM_TEXT }, None, right);
        let x0 = r.x + 3 + digits;
        g.text(x0, y, line, FG, None, right);
        // mark the matches in the line
        if hit && !q.is_empty() {
            let lower = line.to_lowercase();
            let mut from = 0;
            while let Some(p) = lower[from..].find(&q) {
                let start = lower[..from + p].chars().count() as i32;
                let len = q.chars().count() as i32;
                let text: String = line.chars().skip(start as usize).take(len as usize).collect();
                g.text(x0 + start, y, &text, BG, Some(ACCENT), right);
                from += p + q.len().max(1);
                if from >= lower.len() {
                    break;
                }
            }
        }
    }
    crate::ui::rule(g, r, bottom);
    let y = bottom + 1;
    if v.typing {
        let x = g.text(r.x + 3, y, crate::i18n::t("search: "), FG, None, right);
        let x = g.text(x, y, v.search.as_deref().unwrap_or(""), ACCENT, None, right);
        g.put_bg(x, y, ' ', BG, ACCENT);
    } else {
        let name = v.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let pct = if v.lines.len() <= rows { 100 } else { ((v.top + rows).min(v.lines.len()) * 100 / v.lines.len()) as i32 };
        let found = if v.search.is_some() { crate::i18n::tf("   {} matches", &[&v.hits.len().to_string()]) } else { String::new() };
        g.text(r.x + 3, y, &crate::i18n::tf("{}   {} lines   {}%{}", &[&name.to_string(), &v.lines.len().to_string(), &pct.to_string(), &found]), MID, None, right);
    }
    crate::ui::hint(g, r, "j/k scroll  space/b page  g/G ends  / search  n/N next  e edit  E $EDITOR  esc back");
}

// ── displays (mod+p) ──

fn displays_panel(g: &mut Grid, d: &crate::displays::Displays) {
    use crate::displays::{mode_label, FIELDS, PLACES, REVERT_SECS, ROTATIONS, SCALES};
    let want = d.rows.len() as i32 * (FIELDS.len() as i32 + 3) + 6;
    let Some(r) = crate::ui::open(g, 62, want, 44, 10, "displays", LINE_C) else {
        return;
    };
    let (left, right) = (r.x + 3, r.x + r.w - 3);
    let mut y = r.y + 2;
    for (ri, row) in d.rows.iter().enumerate() {
        let head = if row.desc.is_empty() { row.name.clone() } else { format!("{}  {}", row.name, row.desc) };
        g.text(left, y, &head, if row.on { ACCENT } else { MID }, None, right);
        y += 1;
        for (fi, field) in FIELDS.iter().enumerate() {
            let sel = d.sel == (ri, fi) && d.pending.is_none();
            let val = match fi {
                0 => row.modes.get(row.mode).map(|m| mode_label(*m)).unwrap_or_else(|| "-".into()),
                1 => format!("{}×", SCALES[row.scale]),
                2 => ROTATIONS[row.rotation].to_string(),
                3 => crate::i18n::t(PLACES[row.place]).to_string(),
                _ => crate::i18n::t(if row.on { "on" } else { "off" }).into(),
            };
            let x = g.text(left + 2, y, crate::i18n::t(field), if sel { FG } else { MID }, None, right);
            let _ = x;
            let vx = left + 14;
            if sel {
                let label = format!("< {val} >");
                g.text(vx, y, &label, BG, Some(ACCENT), right);
            } else {
                g.text(vx + 2, y, &val, FG, None, right);
            }
            y += 1;
        }
        y += 1;
    }
    let sy = r.y + r.h - 2;
    if let Some((t, _)) = &d.pending {
        let left_s = REVERT_SECS.saturating_sub(t.elapsed().as_secs());
        g.text(left, sy, &crate::i18n::tf("keep these settings?  enter keep  esc go back  ({})", &[&left_s.to_string()]), ORANGE_C, None, right);
    } else if let Some((m, err)) = &d.status {
        g.text(left, sy, crate::i18n::t(m), if *err { RED } else { MID }, None, right);
    }
    crate::ui::hint(g, r, "up/down field  left/right change  enter apply  esc close");
}

// ── tasks (ctrl+shift+escape) ──

fn tasks_panel(g: &mut Grid, t: &crate::tasks::Tasks) {
    use crate::tasks::View;
    let w = (g.cols - 6).min(120);
    let h = (g.rows - 4).min(44);
    let Some(r) = crate::ui::open(g, w, h, 50, 12, "tasks", LINE_C) else {
        return;
    };
    let right = r.x + r.w - 2;
    let (left, inner) = (r.x + 3, r.w - 6);
    // machine summary: cpu and memory bars
    let bar = |g: &mut Grid, x: i32, y: i32, label: &str, frac: f32, text: &str, width: i32| {
        let x = g.text(x, y, label, MID, None, right);
        let n = (width - 2).max(1);
        let on = ((frac.clamp(0.0, 1.0)) * n as f32).round() as i32;
        g.put(x, y, '[', DIM);
        for i in 0..n {
            let color = if frac > 0.85 { RED } else if frac > 0.6 { ORANGE_C } else { ACCENT };
            g.put(x + 1 + i, y, if i < on { '|' } else { ' ' }, color);
        }
        g.put(x + 1 + n, y, ']', DIM);
        g.text(x + n + 3, y, text, FG, None, right);
    };
    let half = inner / 2 - 14;
    bar(g, left, r.y + 1, "cpu ", t.cpu_total / 100.0, &format!("{:>3.0}%", t.cpu_total), half);
    let mem_frac = if t.mem_total > 0 { t.mem_used as f32 / t.mem_total as f32 } else { 0.0 };
    let gb = |b: u64| b as f64 / 1024.0 / 1024.0 / 1024.0;
    bar(g, left + inner / 2, r.y + 1, "mem ", mem_frac, &format!("{:.1}/{:.1}G", gb(t.mem_used), gb(t.mem_total)), half);
    // the last minutes as a sparkline under each bar, newest on the right
    let spark = |g: &mut Grid, x: i32, width: i32, pick: &dyn Fn(&(f32, f32)) -> f32| {
        const STEPS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        let n = width.max(1) as usize;
        let skip = t.history.len().saturating_sub(n);
        let pad = n.saturating_sub(t.history.len()) as i32;
        for (i, s) in t.history.iter().skip(skip).enumerate() {
            let v = pick(s).clamp(0.0, 1.0);
            let color = if v > 0.85 { RED } else if v > 0.6 { ORANGE_C } else { DIM_TEXT };
            g.put(x + pad + i as i32, r.y + 2, STEPS[((v * 7.0).round() as usize).min(7)], color);
        }
    };
    spark(g, left + 5, half, &|s| s.0);
    spark(g, left + inner / 2 + 5, half, &|s| s.1);
    crate::ui::rule(g, r, r.y + 3);
    // the views, on the rule: tab moves between them
    let mut x = left;
    for (i, v) in crate::tasks::View::ALL.iter().enumerate() {
        let label = format!(" {} {} ", i + 1, crate::i18n::t(v.label()));
        let on = *v == t.view;
        x = g.text(x, r.y + 3, &label, if on { BG } else { MID }, on.then_some(ACCENT), right) + 1;
    }

    let mut y0 = r.y + 4;
    let bottom = r.y + r.h - 3;
    match t.view {
        View::Gpu => y0 = gpu_view(g, t, left, inner, y0, right),
        View::Io => y0 = io_view(g, t, left, inner, y0, bottom),
        _ => {}
    }
    if y0 < bottom {
        process_rows(g, t, r, left, y0, bottom, right);
    } else {
        t.hits.borrow_mut().clear();
        t.hits.borrow_mut().push((r, usize::MAX));
    }

    // status line
    let y = r.y + r.h - 2;
    crate::ui::rule(g, r, y - 1);
    if let Some((pid, sig)) = t.confirm {
        let name = t.procs.iter().find(|p| p.pid == pid).map(|p| p.name.clone()).unwrap_or_default();
        let how = crate::i18n::t(if sig == 9 { "force end (KILL)" } else { "end" });
        g.text(left, y, &crate::i18n::tf("{} {} ({})? y/n", &[how, &name.to_string(), &pid.to_string()]), ORANGE_C, None, right);
    } else if t.typing || !t.filter.is_empty() {
        let x = g.text(left, y, crate::i18n::t("filter: "), FG, None, right);
        let x = g.text(x, y, &t.filter, ACCENT, None, right);
        if t.typing {
            g.put_bg(x, y, ' ', BG, ACCENT);
        }
    } else {
        let scope = crate::i18n::t(if t.mine_only { "mine" } else { "all users" });
        let msg = t.status.clone().unwrap_or_else(|| crate::i18n::tf("{} processes, {}", &[&t.shown().len().to_string(), scope]));
        g.text(left, y, &msg, MID, None, right);
    }
    crate::ui::hint(g, r, "tab view  t tree  x end  X kill  c/m/p/n sort  / filter  u mine/all  esc close");
}

/// The process list from `y0` (its header) to above `bottom`.
fn process_rows(g: &mut Grid, t: &crate::tasks::Tasks, r: CellRect, left: i32, y0: i32, bottom: i32, right: i32) {
    use crate::tasks::{Sort, View};
    let col_pid = left;
    let col_user = left + 8;
    let col_cpu = left + 19;
    let col_mem = left + 26;
    let col_name = left + 35;
    let gpu = t.view == View::Gpu;
    let head = |s: Sort, label: &str| -> (String, Rgb) { (label.to_string(), if t.sort == s { ACCENT } else { MID }) };
    for (x, (label, color)) in [
        (col_pid, head(Sort::Pid, "pid")),
        (col_user, (crate::i18n::t("user").to_string(), MID)),
        (col_cpu, if gpu { (" gpu%".to_string(), MID) } else { head(Sort::Cpu, " cpu%") }),
        (col_mem, head(Sort::Mem, "    mem")),
        (col_name, head(Sort::Name, "command")),
    ] {
        g.text(x, y0, &label, color, None, right);
    }
    let shown = t.rows();
    let rows = (bottom - y0 - 1).max(1) as usize;
    let first = t.sel.saturating_sub(rows.saturating_sub(1));
    let mut hits = t.hits.borrow_mut();
    hits.clear();
    hits.push((r, usize::MAX));
    for (i, (p, branch)) in shown.iter().enumerate().skip(first).take(rows) {
        let y = y0 + 1 + (i - first) as i32;
        hits.push((CellRect::new(r.x + 1, y, r.w - 2, 1), i));
        let sel = i == t.sel;
        let bg = sel.then_some(FG);
        if sel {
            g.fill(CellRect::new(r.x + 2, y, r.w - 4, 1), ' ', BG, FG);
        }
        let fg = if sel { BG } else { FG };
        let dim = if sel { BG } else { MID };
        let use_pct = if gpu { t.monitor.gpu_procs.get(&p.pid).copied().unwrap_or(0.0) as f32 * 100.0 } else { p.cpu };
        let hot = if sel { BG } else if use_pct >= 50.0 { RED } else if use_pct >= 10.0 { ORANGE_C } else { FG };
        g.text(col_pid, y, &format!("{:>6}", p.pid), dim, bg, right);
        g.text(col_user, y, &p.user, dim, bg, col_cpu - 1);
        g.text(col_cpu, y, &format!("{:>5.1}", use_pct), hot, bg, right);
        g.text(col_mem, y, &format!("{:>7}", crate::files::human(p.mem)), fg, bg, right);
        let x = g.text(col_name, y, branch, if sel { BG } else { DIM_TEXT }, bg, right);
        let x = g.text(x, y, &p.name, if sel { BG } else { ACCENT }, bg, right);
        // the full command line, dimmed, when it says more than the name
        if p.cmd != p.name {
            g.text(x + 1, y, &p.cmd, dim, bg, right);
        }
    }
}

/// A filled area chart of `data` (oldest first, newest at the right edge),
/// `h` rows tall, eight steps per row. Values are shares of `max`.
fn chart(g: &mut Grid, x: i32, y: i32, w: i32, h: i32, data: &std::collections::VecDeque<f64>, max: f64, color: Rgb) {
    const STEPS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    if w <= 0 || h <= 0 {
        return;
    }
    for row in 0..h {
        for col in 0..w {
            g.put(x + col, y + row, if row == h - 1 { '·' } else { ' ' }, W_LINE);
        }
    }
    let n = w as usize;
    let skip = data.len().saturating_sub(n);
    let pad = n.saturating_sub(data.len()) as i32;
    for (i, v) in data.iter().skip(skip).enumerate() {
        let eighths = ((v / max.max(1e-9)).clamp(0.0, 1.0) * (h * 8) as f64).round() as i32;
        let cx = x + pad + i as i32;
        for row in 0..h {
            let from_bottom = h - 1 - row;
            let fill = eighths - from_bottom * 8;
            if fill >= 8 {
                g.put(cx, y + row, '█', color);
            } else if fill > 0 {
                g.put(cx, y + row, STEPS[(fill - 1) as usize], color);
            }
        }
    }
}

/// The GPU view: the card, its engines and their history. Returns where the
/// process list (those using the GPU) starts.
fn gpu_view(g: &mut Grid, t: &crate::tasks::Tasks, left: i32, inner: i32, y: i32, right: i32) -> i32 {
    let m = &t.monitor;
    let card = match &m.card {
        Some((c, d)) => format!("{c}  {d}"),
        None => crate::i18n::t("no GPU found").to_string(),
    };
    let mut x = g.text(left, y, &card, FG, None, right);
    if let Some((cur, max)) = m.freq {
        x = g.text(x + 3, y, &format!("{cur}/{max} MHz"), MID, None, right);
    }
    let now = m.gpu.back().copied().unwrap_or(0.0);
    g.text(x + 3, y, &crate::i18n::tf("busy {}%", &[&format!("{:.0}", now * 100.0)]), ACCENT, None, right);
    // one bar per engine, two to a row
    let half = inner / 2;
    let mut ey = y + 1;
    if m.engines.is_empty() {
        g.text(left, ey, crate::i18n::t("no GPU clients of ours to measure yet"), DIM_TEXT, None, right);
        ey += 1;
    }
    for (i, (e, v)) in m.engines.iter().enumerate() {
        let ex = left + (i as i32 % 2) * half;
        let bar_w = (half - 22).max(4);
        g.text(ex, ey, &format!("{e:<10}"), MID, None, ex + 10);
        let on = (v * bar_w as f64).round() as i32;
        for k in 0..bar_w {
            g.put(ex + 11 + k, ey, if k < on { '|' } else { '·' }, if k < on { ACCENT } else { W_LINE });
        }
        g.text(ex + 12 + bar_w, ey, &format!("{:>3.0}%", v * 100.0), FG, None, right);
        if i % 2 == 1 || i + 1 == m.engines.len() {
            ey += 1;
        }
    }
    chart(g, left, ey, inner, 5, &m.gpu, 1.0, ACCENT);
    ey + 6
}

/// Disk and network throughput: two charts each, scaled to their peak.
fn io_view(g: &mut Grid, t: &crate::tasks::Tasks, left: i32, inner: i32, y: i32, bottom: i32) -> i32 {
    use crate::sysmon::rate;
    let m = &t.monitor;
    let right = left + inner;
    let half = inner / 2 - 1;
    let ch = ((bottom - y - 4) / 2).clamp(1, 8);
    let peak = |d: &std::collections::VecDeque<f64>| d.iter().copied().fold(1024.0, f64::max);
    let last = |d: &std::collections::VecDeque<f64>| d.back().copied().unwrap_or(0.0);
    let block = |g: &mut Grid, y: i32, title: &str, names: &[String], a: (&str, &std::collections::VecDeque<f64>), b: (&str, &std::collections::VecDeque<f64>)| {
        let x = g.text(left, y, crate::i18n::t(title), FG, None, right);
        g.text(x + 2, y, &names.join(" "), DIM_TEXT, None, right);
        for (k, (label, d)) in [a, b].into_iter().enumerate() {
            let cx = left + k as i32 * (half + 2);
            let top = peak(d);
            let x = g.text(cx, y + 1, crate::i18n::t(label), MID, None, cx + half);
            let x = g.text(x + 1, y + 1, &rate(last(d)), ACCENT, None, cx + half);
            g.text(x + 2, y + 1, &crate::i18n::tf("peak {}", &[&rate(top)]), DIM_TEXT, None, cx + half);
            chart(g, cx, y + 2, half, ch, d, top, if k == 0 { ACCENT } else { ORANGE_C });
        }
    };
    block(g, y, "disk", &m.disks, ("read", &m.disk_read), ("write", &m.disk_write));
    block(g, y + ch + 2, "network", &m.ifaces, ("received", &m.net_rx), ("sent", &m.net_tx));
    // the process list goes on below when there is room for a few rows
    let end = y + 2 * (ch + 2) + 1;
    if bottom - end >= 4 {
        end
    } else {
        bottom
    }
}

// ── files (mod+e) ──

/// The picture viewer's caption: the picture itself is a texture under the grid.
fn image_caption(g: &mut Grid, state: &Nan, v: &crate::imageview::ImageView) {
    // the grid is cleared over the screen so nothing else shows through
    g.clear(CellRect::new(0, 0, g.cols, g.rows));
    let y = g.rows - 1;
    let name = v.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut info = format!(" {}/{}  {name}", v.index + 1, v.files.len());
    let screen = state.screens.get(state.active).map(|s| s.size).unwrap_or((1920, 1080));
    if let Some(l) = &v.loaded {
        let pct = (v.zoom.unwrap_or_else(|| v.fit(screen)) * 100.0).round();
        info.push_str(&format!("  {}×{}  {pct}%", l.orig.0, l.orig.1));
    } else if let Some(e) = &v.error {
        info.push_str(&crate::i18n::tf("  cannot show it: {}", &[&e.to_string()]));
    } else {
        info.push_str(crate::i18n::t("  loading…"));
    }
    g.fill(CellRect::new(0, y, g.cols, 1), ' ', FG, BG);
    let x = g.text(0, y, &info, FG, Some(BG), g.cols);
    if v.slideshow.is_some() {
        info.push_str(crate::i18n::t("  slide show"));
    }
    if v.show_info {
        image_info(g, v);
    }
    if let Some(m) = &v.mark {
        mark_bar(g, state, m, x);
        return;
    }
    if let Some(e) = &v.edit {
        edit_bar(g, state, v, e, x);
        return;
    }
    let keys = crate::i18n::t("←/→ next  +/- zoom  0 fit  r turn  f mirror  i info  e edit  a mark  S save  w background  s slides  d trash  esc close ");
    let kx = (g.cols - keys.chars().count() as i32).max(x + 2);
    g.text(kx, y, keys, MID, Some(BG), g.cols);
}

/// The picture's details (i): file size, pixels and its EXIF fields, in a
/// box at the top right.
fn image_info(g: &mut Grid, v: &crate::imageview::ImageView) {
    let mut rows: Vec<(String, String)> = Vec::new();
    if let Ok(m) = std::fs::metadata(v.path()) {
        rows.push((crate::i18n::t("file size").into(), crate::files::human(m.len())));
    }
    if let Some(l) = &v.loaded {
        rows.push((crate::i18n::t("pixels").into(), format!("{}×{}", l.orig.0, l.orig.1)));
    }
    rows.extend(v.info.iter().map(|(k, val)| (crate::i18n::t(k).to_string(), val.clone())));
    if v.info.is_empty() {
        rows.push((String::new(), crate::i18n::t("no EXIF data").into()));
    }
    let kw = rows.iter().map(|(k, _)| k.chars().count()).max().unwrap_or(0) as i32;
    let vw = rows.iter().map(|(_, v)| v.chars().count()).max().unwrap_or(0) as i32;
    let w = (kw + vw + 5).min(g.cols - 2);
    let r = CellRect::new(g.cols - w - 1, 1, w, rows.len() as i32 + 2);
    g.fill(r, ' ', FG, BG);
    g.frame(r, Line::Single, ACCENT);
    let title = crate::i18n::t(" info ");
    g.text(r.x + 2, r.y, title, ACCENT, Some(BG), r.x + r.w - 1);
    for (i, (k, val)) in rows.iter().enumerate() {
        let y = r.y + 1 + i as i32;
        g.text(r.x + 2, y, k, MID, Some(BG), r.x + r.w - 1);
        g.text(r.x + 3 + kw, y, val, FG, Some(BG), r.x + r.w - 1);
    }
}

/// Editing (e): the settings on the caption line, the part kept as a frame
/// on the picture, and the name field when saving.
fn edit_bar(g: &mut Grid, state: &Nan, v: &crate::imageview::ImageView, e: &crate::imageview::Editing, x: i32) {
    let y = g.rows - 1;
    let (w, h) = e.out_size();
    let line = crate::i18n::tf("  → {}×{}  size {}%  brightness {}  contrast {}", &[&w.to_string(), &h.to_string(), &e.scale.to_string(), &e.bright.to_string(), &e.contrast.to_string()]);
    let x = g.text(x, y, &line, ACCENT, Some(BG), g.cols);
    if let Some(name) = &e.naming {
        let label = crate::i18n::t(" save as: ");
        let x = g.text(x + 2, y, label, FG, Some(BG), g.cols);
        let x = g.text(x, y, &format!("{name}█"), BG, Some(ACCENT), g.cols);
        let keys = crate::i18n::t("enter save  esc back ");
        let kx = (g.cols - keys.chars().count() as i32).max(x + 2);
        g.text(kx, y, keys, MID, Some(BG), g.cols);
    } else {
        let keys = crate::i18n::t("drag crop  x whole  [/] size  b/B bright  c/C contrast  0 reset  enter save as  esc stop ");
        let kx = (g.cols - keys.chars().count() as i32).max(x + 2);
        g.text(kx, y, keys, MID, Some(BG), g.cols);
    }
    let Some(s) = state.screens.get(state.active) else { return };
    let (cw, ch) = (state.cell_w as f64, state.cell_h as f64);
    // the corners on the screen: a drag under way, else the crop
    let corners = match e.drag {
        Some((_, start)) => Some((start, (state.pointer_loc.x - s.origin.x as f64, state.pointer_loc.y - s.origin.y as f64))),
        None => e.crop.and_then(|(a, b)| Some((v.to_screen(s.size, a)?, v.to_screen(s.size, b)?))),
    };
    let Some((a, b)) = corners else { return };
    let (x0, y0) = ((a.0.min(b.0) / cw) as i32, (a.1.min(b.1) / ch) as i32);
    let (x1, y1) = ((a.0.max(b.0) / cw).ceil() as i32, (a.1.max(b.1) / ch).ceil() as i32);
    g.frame(CellRect::new(x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)), Line::Double, ACCENT);
}

/// Drawing marks: the tools and colors on the caption line, and the drag
/// under way as a frame (or a dotted line for an arrow).
fn mark_bar(g: &mut Grid, state: &Nan, m: &crate::imageview::Marking, x: i32) {
    use crate::annotate::{Tool, COLORS};
    let y = g.rows - 1;
    let mut x = x + 2;
    for (i, tool) in Tool::ALL.iter().enumerate() {
        let label = format!(" {} {} ", i + 1, crate::i18n::t(tool.name()));
        x = if *tool == m.tool { g.text(x, y, &label, BG, Some(ACCENT), g.cols) } else { g.text(x, y, &label, FG, Some(BG), g.cols) };
    }
    x = g.text(x + 1, y, "c ", MID, Some(BG), g.cols);
    for (i, (r, gg, b)) in COLORS.iter().enumerate() {
        let c: Rgb = [*r, *gg, *b];
        g.put_bg(x, y, if i == m.color { '▣' } else { '■' }, c, BG);
        x += 2;
    }
    let keys = if m.typing.is_some() {
        crate::i18n::t("type  enter done  esc drop ")
    } else {
        crate::i18n::t("drag to draw  u undo  enter save a copy  esc stop ")
    };
    let kx = (g.cols - keys.chars().count() as i32).max(x + 2);
    g.text(kx, y, keys, MID, Some(BG), g.cols);
    // the drag, in cells
    let Some((_, start)) = m.drag else { return };
    let Some(s) = state.screens.get(state.active) else { return };
    let p = (state.pointer_loc.x - s.origin.x as f64, state.pointer_loc.y - s.origin.y as f64);
    let (cw, ch) = (state.cell_w as f64, state.cell_h as f64);
    let color: Rgb = [COLORS[m.color].0, COLORS[m.color].1, COLORS[m.color].2];
    if m.tool == Tool::Arrow {
        let steps = (((p.0 - start.0) / cw).abs().max(((p.1 - start.1) / ch).abs()) as i32).max(1);
        for k in 0..=steps {
            let t = k as f64 / steps as f64;
            let (px, py) = (start.0 + (p.0 - start.0) * t, start.1 + (p.1 - start.1) * t);
            g.put((px / cw) as i32, (py / ch) as i32, if k == steps { '●' } else { '·' }, color);
        }
    } else {
        let (x0, y0) = ((start.0.min(p.0) / cw) as i32, (start.1.min(p.1) / ch) as i32);
        let (x1, y1) = ((start.0.max(p.0) / cw).ceil() as i32, (start.1.max(p.1) / ch).ceil() as i32);
        let c = if m.tool == Tool::Blur { MID } else { color };
        g.frame(CellRect::new(x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)), Line::Single, c);
    }
}

fn editor_panel(g: &mut Grid, e: &crate::editor::Editor, tabs: &(Vec<(String, bool)>, usize)) {
    use crate::editor::{disp, Prompt};
    let w = (g.cols - 4).min(160);
    let h = (g.rows - 2).min(60);
    let Some(r) = crate::ui::open(g, w, h, 40, 10, "edit", LINE_C) else {
        return;
    };
    let right = r.x + r.w - 2;
    // header: the file, a dot when changed, where the cursor is
    let home = crate::files::home();
    let path = match e.path.strip_prefix(&home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => e.path.display().to_string(),
    };
    let x = g.text(r.x + 3, r.y + 1, &path, ACCENT, None, right - 20);
    if e.dirty {
        g.text(x + 1, r.y + 1, "●", FG, None, right);
    }
    // more than one file: their names on the frame, the shown one lit
    if tabs.0.len() > 1 {
        let mut tx = r.x + 10;
        for (i, (name, dirty)) in tabs.0.iter().enumerate() {
            let label = format!(" {}{} ", name, if *dirty { " ●" } else { "" });
            let w = label.chars().count() as i32;
            if tx + w >= right - 2 {
                g.text(tx, r.y, " … ", MID, Some(BG), right);
                break;
            }
            if i == tabs.1 {
                g.text(tx, r.y, &label, BG, Some(ACCENT), right);
            } else {
                g.text(tx, r.y, &label, MID, Some(BG), right);
            }
            tx += w + 1;
        }
    }
    let mut pos = crate::i18n::tf("ln {}, col {}  {} lines", &[&(e.cur.0 + 1).to_string(), &(disp(&e.lines[e.cur.0], e.cur.1) + 1).to_string(), &e.lines.len().to_string()]);
    if !e.extra.is_empty() {
        pos = format!("{}  {pos}", crate::i18n::tf("{} cursors", &[&(e.extra.len() + 1).to_string()]));
    }
    g.text(right - pos.chars().count() as i32, r.y + 1, &pos, MID, None, right);
    crate::ui::rule(g, r, r.y + 2);

    // the text, with line numbers
    let top = r.y + 3;
    let rows = (r.h - 5).max(1) as usize;
    let digits = e.lines.len().to_string().len().max(3) as i32;
    let gutter = digits + 1;
    let tx = r.x + 2;
    let cols = (right - tx - gutter).max(4) as usize;
    e.area.set((CellRect::new(tx, top, right - tx, rows as i32), gutter));
    e.rows.set(rows);
    e.cols.set(cols);
    // the editor keeps its own scroll (keys follow the cursor, the wheel does not)
    let (view_top, left) = (e.top, e.left);
    let cx = disp(&e.lines[e.cur.0], e.cur.1);
    // every cursor's selection; the other cursors' places
    let sels: Vec<_> = e.carets().iter().filter_map(|c| c.selection()).collect();
    let in_sel = |p: (usize, usize)| sels.iter().any(|&(a, b)| p >= a && p < b);
    let past_end = |ln: usize| sels.iter().any(|&((r0, _), (r1, _))| ln >= r0 && ln < r1);
    let find = (!e.find.is_empty()).then(|| e.find.to_lowercase());
    let lang = crate::syntax::detect(&e.path, e.lines.first().map(String::as_str).unwrap_or(""));
    // Rust and Python: tree-sitter; the rest: the line scanner
    let parsed = crate::treesit::cached(&e.path, &e.lines);
    let mut carry = if parsed.is_some() { Default::default() } else { lang.map(|l| crate::syntax::carry_at(l, &e.lines, view_top)).unwrap_or_default() };
    // a display column of a line to (screen row within the line, x), if shown
    let place = |col: usize| -> Option<(usize, usize)> {
        if e.wrap {
            Some((col / cols, col % cols))
        } else {
            (col >= left && col < left + cols).then(|| (0, col - left))
        }
    };
    let mut y = top;
    let bottom = top + rows as i32;
    let mut cursor_at: Option<(i32, i32)> = None;
    let mut others: Vec<(i32, i32)> = Vec::new();
    let mut ln = view_top;
    while y < bottom {
        let Some(line) = e.lines.get(ln) else { break };
        let num = format!("{:>w$}", ln + 1, w = digits as usize);
        g.text(tx, y, &num, if ln == e.cur.0 { ACCENT } else { DIM }, None, tx + digits);
        // find matches in this line, as char ranges
        let mut marks: Vec<(usize, usize)> = Vec::new();
        if let Some(q) = &find {
            let low = line.to_lowercase();
            if low.len() == line.len() {
                for (b, _) in low.match_indices(q.as_str()) {
                    let c = line[..b].chars().count();
                    marks.push((c, c + q.chars().count()));
                }
            }
        }
        let kinds = match (&parsed, lang) {
            (Some(t), _) => t.get(ln).cloned().unwrap_or_default(),
            (None, Some(l)) => {
                let (k, c) = crate::syntax::line(l, line, carry);
                carry = c;
                k
            }
            (None, None) => Vec::new(),
        };
        // what the language server marks on this line
        let line_diags: Vec<&crate::editor::lsp::Diag> = e.diags.iter().filter(|d| d.line <= ln && d.end_line >= ln).collect();
        if let Some(worst) = line_diags.iter().map(|d| d.severity).min().filter(|s| *s <= 2) {
            g.put(tx + gutter - 1, y, '●', if worst == 1 { RED } else { ORANGE_C });
        }
        // trailing blanks, shown when whitespace is
        let trail = line.trim_end_matches([' ', '\t']).chars().count();
        let mut d = 0usize;
        let put = |g: &mut Grid, col: usize, glyph: char, fg: Rgb, bg: Option<Rgb>| {
            if let Some((ro, x)) = place(col) {
                let yy = y + ro as i32;
                if yy < bottom {
                    let x = tx + gutter + x as i32;
                    match bg {
                        Some(b) => g.put_bg(x, yy, glyph, fg, b),
                        None => g.put(x, yy, glyph, fg),
                    }
                }
            }
        };
        for (ci, ch) in line.chars().enumerate() {
            let w = if ch == '\t' { 4 - d % 4 } else { 1 };
            let fg = match kinds.get(ci) {
                Some(crate::syntax::Kind::Keyword) => crate::desktop::BLUE,
                Some(crate::syntax::Kind::Str) => crate::desktop::YELLOW,
                Some(crate::syntax::Kind::Comment) => crate::desktop::SUBTLE,
                Some(crate::syntax::Kind::Number) => crate::desktop::ORANGE,
                Some(crate::syntax::Kind::Type) => crate::desktop::PURPLE,
                _ => FG,
            };
            let selected = in_sel((ln, ci));
            let marked = marks.iter().any(|(a, b)| ci >= *a && ci < *b);
            let flagged = line_diags.iter().filter(|d| d.covers(ln, ci)).map(|d| d.severity).min();
            for k in 0..w {
                let ws = e.show_ws && (ch == ' ' || ch == '\t');
                let glyph = match ch {
                    '\t' if ws && k == 0 => '→',
                    ' ' if ws => '·',
                    '\t' => ' ',
                    c => c,
                };
                let fg = if ws { DIM } else { fg };
                if selected {
                    put(g, d + k, glyph, FG, Some(LINE_C));
                } else if marked {
                    put(g, d + k, glyph, BG, Some(crate::desktop::YELLOW));
                } else if e.show_ws && ci >= trail {
                    put(g, d + k, glyph, BG, Some(RED));
                } else if let Some(sev) = flagged.filter(|s| *s <= 2) {
                    // errors and warnings: the text on a dark red or amber ground
                    put(g, d + k, glyph, fg, Some(if sev == 1 { [0x5a, 0x14, 0x14] } else { [0x4a, 0x38, 0x08] }));
                } else {
                    put(g, d + k, glyph, fg, None);
                }
            }
            d += w;
        }
        // a selection over the line's end shows as one cell
        if past_end(ln) {
            put(g, d, ' ', FG, Some(LINE_C));
        }
        // a folded block: its size after the line, a mark in the gutter
        if let Some(n) = e.folded_at(ln) {
            let tag = crate::i18n::tf(" ⋯ {} lines ", &[&n.to_string()]);
            for (k, c) in tag.chars().enumerate() {
                put(g, d + 1 + k, c, BG, Some(DIM));
            }
            g.put(tx + gutter - 1, y, '▸', ACCENT);
        }
        if e.show_ws && ln + 1 < e.lines.len() {
            put(g, d, '¶', DIM, None);
        }
        if !e.wrap && left > 0 {
            g.put(tx + gutter - 1, y, '‹', DIM);
        }
        let h = if e.wrap { d / cols + 1 } else { 1 };
        // wrapped rows get a mark in the gutter
        for k in 1..h as i32 {
            if y + k < bottom {
                g.put(tx + gutter - 1, y + k, '↪', DIM);
            }
        }
        if ln == e.cur.0 {
            cursor_at = place(cx).map(|(ro, x)| (y + ro as i32, tx + gutter + x as i32));
        }
        for c in e.extra.iter().filter(|c| c.cur.0 == ln) {
            if let Some((ro, x)) = place(disp(line, c.cur.1)) {
                others.push((y + ro as i32, tx + gutter + x as i32));
            }
        }
        y += h as i32;
        // hidden lines of a fold are skipped (still read for open comments and strings)
        ln = match e.folds.iter().find(|f| f.0 == ln) {
            Some(f) => {
                if let Some(l) = lang {
                    for hidden in e.lines.get(ln + 1..=f.1).unwrap_or_default() {
                        carry = crate::syntax::line(l, hidden, carry).1;
                    }
                }
                f.1 + 1
            }
            None => ln + 1,
        };
    }
    // the cursors: the main one solid, the others in the selection color
    for (cy, x) in others.into_iter().filter(|(cy, _)| *cy < bottom) {
        let under = g.at(x, cy);
        g.put_bg(x, cy, if under == '\0' { ' ' } else { under }, BG, MID);
    }
    if let Some((cy, x)) = cursor_at.filter(|(cy, _)| *cy < bottom) {
        let under = g.at(x, cy);
        g.put_bg(x, cy, if under == '\0' { ' ' } else { under }, BG, ACCENT);
        // the completion list under the cursor (above it near the bottom)
        if let Some(c) = &e.completion {
            let n = c.items.len().min(8) as i32;
            let first = crate::ui::scroll(c.items.len(), n as usize, c.sel);
            let w = c.items.iter().map(|i| i.0.chars().count() + if i.2.is_empty() { 0 } else { i.2.chars().count() + 2 }).max().unwrap_or(10).clamp(12, 60) as i32 + 2;
            let px = x.min(right - w).max(r.x + 1);
            let py = if cy + 1 + n < bottom { cy + 1 } else { (cy - n).max(top) };
            for (k, item) in c.items.iter().enumerate().skip(first).take(n as usize) {
                let yy = py + (k - first) as i32;
                let sel = k == c.sel;
                let (fg, bg) = if sel { (BG, ACCENT) } else { (FG, LINE_C) };
                g.fill(CellRect::new(px, yy, w, 1), ' ', fg, bg);
                let ex = g.text(px + 1, yy, &item.0, fg, Some(bg), px + w - 1);
                if !item.2.is_empty() {
                    g.text(ex + 2, yy, &item.2, if sel { BG } else { MID }, Some(bg), px + w - 1);
                }
            }
        }
    }

    // the bottom line: a prompt, a message, or the keys
    let by = r.y + r.h - 2;
    match &e.prompt {
        Some(p) => {
            let recent;
            let (label, text) = match p {
                Prompt::Find(t) => (crate::i18n::t("find: "), t),
                Prompt::Replace(t) => (crate::i18n::t("replace: "), t),
                Prompt::With(_, t) => (crate::i18n::t("with: "), t),
                Prompt::Goto(t) => (crate::i18n::t("go to line: "), t),
                Prompt::SaveAs(t) => (crate::i18n::t("save as: "), t),
                Prompt::Recover(when) => (crate::i18n::t("unsaved text from "), when),
                Prompt::Open(t) => (crate::i18n::t("open: "), t),
                Prompt::Recent(list) => {
                    recent = list
                        .iter()
                        .enumerate()
                        .map(|(i, p)| format!("{} {}", i + 1, p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
                        .collect::<Vec<_>>()
                        .join("  ");
                    (crate::i18n::t("recent: "), &recent)
                }
            };
            let x = g.text(r.x + 3, by, label, ACCENT, None, right);
            let x = g.text(x, by, text, FG, None, right);
            if !matches!(p, Prompt::Recent(_)) {
                g.put_bg(x, by, ' ', BG, ACCENT);
            }
            let tip = match p {
                Prompt::Find(_) => "enter next  shift+enter back  esc done",
                Prompt::Recover(_) => "enter restore  esc discard",
                Prompt::Replace(_) => "enter next field  esc cancel",
                Prompt::With(..) => "enter replace one  tab replace all  esc done",
                Prompt::Open(_) => "tab complete  enter open  esc cancel",
                Prompt::Recent(_) => "1-9 open  esc cancel",
                _ => "enter ok  esc cancel",
            };
            let tip = crate::i18n::t(tip);
            g.text(right - tip.chars().count() as i32, by, tip, MID, None, right);
        }
        None => match &e.message {
            Some((m, bad)) => {
                g.text(r.x + 3, by, crate::i18n::t(m), if *bad { RED } else { ACCENT }, None, right);
            }
            // the cursor on a marked line: what the server says about it
            None if e.diags.iter().any(|d| d.line == e.cur.0) => {
                let d = e.diags.iter().filter(|d| d.line == e.cur.0).min_by_key(|d| d.severity).unwrap();
                g.text(r.x + 3, by, &d.message, if d.severity == 1 { RED } else { ORANGE_C }, None, right);
            }
            None => {
                g.text(r.x + 3, by, crate::i18n::t("ctrl+s save  ctrl+z/y undo/redo  ctrl+f find  ctrl+h replace  ctrl+d next match  F9 fold  ctrl+g line  ctrl+o open  ctrl+r recent  ctrl+space complete  F12 definition  esc close"), MID, None, right);
            }
        },
    }
}

/// The thumbnail grid (z): a tile per entry, the picture in half blocks
/// and the name below; folders and files without a picture get a glyph.
fn thumb_grid(g: &mut Grid, f: &crate::files::Files, area: CellRect, hits: &mut Vec<(CellRect, crate::files::Hit)>) {
    const TW: i32 = 16;
    const TH: i32 = 9;
    let cols = (area.w / TW).max(1);
    let rows = (area.h / TH).max(1);
    f.grid_cols.set(cols as usize);
    // whole rows scroll so the selection shows
    let sel_row = f.sel as i32 / cols;
    let first_row = (sel_row - rows + 1).max(0);
    let focus = f.pane == crate::files::Pane::List;
    for (i, &ei) in f.shown.iter().enumerate().skip((first_row * cols) as usize).take((rows * cols) as usize) {
        let e = &f.entries[ei];
        let k = i as i32 - first_row * cols;
        let (x, y) = (area.x + (k % cols) * TW, area.y + (k / cols) * TH);
        let tile = CellRect::new(x, y, TW - 1, TH - 1);
        hits.push((tile, crate::files::Hit::Row(i)));
        let sel = i == f.sel;
        let marked = f.marked.iter().any(|m| *m == f.dir.join(&e.name));
        if sel {
            g.frame(tile, Line::Single, if focus { ACCENT } else { MID });
        }
        let inner = CellRect::new(x + 1, y + 1, TW - 3, TH - 4);
        match f.thumb(e) {
            Some(pic) => half_blocks(g, inner, &pic),
            None => {
                let ext = std::path::Path::new(&e.name).extension().map(|x| x.to_string_lossy().to_uppercase()).unwrap_or_default();
                let (glyph, color) = if e.dir { ("▄▄▄▄▄▄▄\n███████\n███████".to_string(), ACCENT) } else { (format!("┌────┐\n│{:^4.4}│\n└────┘", ext), MID) };
                for (dy, line) in glyph.lines().enumerate() {
                    let w = line.chars().count() as i32;
                    g.text(inner.x + (inner.w - w) / 2, inner.y + 1 + dy as i32, line, color, None, inner.x + inner.w);
                }
            }
        }
        let mut name: String = e.name.chars().take((TW - 3) as usize).collect();
        if e.name.chars().count() > (TW - 3) as usize {
            name.pop();
            name.push('…');
        }
        let fg = if sel && focus { ACCENT } else if marked { ORANGE_C } else if e.dir { ACCENT } else { FG };
        let w = name.chars().count() as i32;
        g.text(x + 1 + (TW - 3 - w) / 2, y + TH - 3, &name, fg, None, x + TW - 2);
    }
}

/// The other pane in two-pane mode: its folder's name and entries, dimmed.
fn other_pane(g: &mut Grid, f: &crate::files::Files, area: CellRect) {
    let Some((dir, list)) = f.other_listing() else { return };
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
    g.text(area.x, area.y, &format!(" {name}/ "), MID, None, area.x + area.w);
    let picked = f.other_tab().and_then(|o| f.tabs.get(o)).map(|t| t.1.clone()).unwrap_or_default();
    for (row, e) in list.iter().take((area.h - 1).max(0) as usize).enumerate() {
        let y = area.y + 1 + row as i32;
        let label = if e.dir { format!(" {}/", e.name) } else { format!(" {}", e.name) };
        if e.name == picked {
            g.fill(CellRect::new(area.x, y, area.w, 1), ' ', FG, DIM);
        }
        g.text(area.x, y, &label, if e.dir { ACCENT } else { MID }, None, area.x + area.w);
    }
    if list.is_empty() {
        g.text(area.x + 1, area.y + 1, crate::i18n::t("empty folder"), DIM, None, area.x + area.w);
    }
}

fn files_panel(g: &mut Grid, f: &crate::files::Files) {
    use crate::files::{human, places, when, Input, Pane};
    let w = (g.cols - 6).min(140);
    let h = (g.rows - 4).min(46);
    // an app's dialog: its own title
    let title = match &f.pick {
        Some((p, _)) if !p.title.is_empty() => p.title.clone(),
        Some((p, _)) => crate::i18n::t(if p.save { "save" } else if p.directory { "choose a folder" } else { "open" }).to_string(),
        None => "files".to_string(),
    };
    let Some(r) = crate::ui::open(g, w, h, 50, 12, &title, LINE_C) else {
        return;
    };
    let right_edge = r.x + r.w - 2;
    // tabs on the top border, right of the title
    if f.tabs.len() > 1 {
        let mut x = r.x + 4 + crate::i18n::t("files").chars().count() as i32 + 2;
        for (i, (dir, _)) in f.tabs.iter().enumerate() {
            let dir = if i == f.tab { &f.dir } else { dir };
            let name: String = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()).chars().take(16).collect();
            let label = format!(" {} {name} ", i + 1);
            x = if i == f.tab { g.text(x, r.y, &label, BG, Some(ACCENT), right_edge) } else { g.text(x, r.y, &label, MID, Some(BG), right_edge) } + 1;
        }
    }
    // path line
    let home = crate::files::home();
    let path = match f.dir.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => f.dir.display().to_string(),
    };
    g.text(r.x + 3, r.y + 1, &path, ACCENT, None, right_edge);
    if let Some(text) = f.find.as_ref().filter(|_| f.filter.is_empty()) {
        let tag = crate::i18n::tf(" find: {} ", &[&text.to_string()]);
        let x = right_edge - tag.chars().count() as i32;
        g.text(x, r.y + 1, &tag, BG, Some(ACCENT), right_edge);
    }
    if let Some((label, _)) = f.pick.as_ref().filter(|_| f.filter.is_empty()).and_then(|(p, _)| p.filters.get(p.filter)) {
        let tag = format!(" {label} ");
        let x = right_edge - tag.chars().count() as i32;
        g.text(x, r.y + 1, &tag, BG, Some(ACCENT), right_edge);
    }
    if !f.filter.is_empty() {
        let tag = crate::i18n::tf(" filter: {} ", &[&f.filter]);
        let x = right_edge - tag.chars().count() as i32;
        g.text(x, r.y + 1, &tag, BG, Some(ACCENT), right_edge);
    }
    crate::ui::rule(g, r, r.y + 2);

    // the text viewer takes the whole panel below the path
    if let Some(v) = &f.viewer {
        viewer(g, r, v);
        return;
    }
    // columns: places | list | preview
    let top = r.y + 3;
    let bottom = r.y + r.h - 3;
    let rows = (bottom - top).max(1) as usize;
    let pw = 16;
    // two panes take the preview's room
    let show_preview = r.w >= 90 && !f.dual;
    let prev_w = if show_preview { (r.w / 3).min(48) } else { 0 };
    let mut lx = r.x + 2 + pw + 1;
    let mut lw = r.w - pw - prev_w - 5;
    for y in top..bottom {
        g.put(lx - 1, y, '│', DIM);
        if show_preview {
            g.put(lx + lw, y, '│', DIM);
        }
    }
    // two panes: the shown tab on its side, the other tab's folder beside it
    if f.other_tab().is_some() {
        let half = (lw - 1) / 2;
        let (mine, theirs) = if f.tab == 0 { (lx, lx + half + 1) } else { (lx + half + 1, lx) };
        for y in top..bottom {
            g.put(lx + half, y, '│', DIM);
        }
        other_pane(g, f, CellRect::new(theirs, top - 1, half, rows as i32 + 1));
        lx = mine;
        lw = half;
        // the shown pane's folder over its column
        let name = f.dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into());
        g.text(lx, top - 1, &format!(" {name}/ "), BG, Some(ACCENT), lx + lw);
    }

    // places (read once: each read looks at the disk)
    let mut hits = f.hits.borrow_mut();
    hits.clear();
    hits.push((r, crate::files::Hit::Panel));
    let all_places = places();
    for (i, (name, path)) in all_places.iter().enumerate().take(rows) {
        let y = top + i as i32;
        hits.push((CellRect::new(r.x + 2, y, pw, 1), crate::files::Hit::Place(i)));
        let sel = f.pane == Pane::Places && i == f.place;
        let recent = f.find.as_deref() == Some("recent files");
        let starred = f.find.as_deref() == Some("#starred");
        let here = if name == crate::files::RECENT { recent } else if name == crate::files::STARRED { starred } else { *path == f.dir && !recent && !starred };
        let color = if sel { BG } else if here { ACCENT } else { MID };
        if sel {
            g.fill(CellRect::new(r.x + 2, y, pw, 1), ' ', BG, FG);
        }
        g.text(r.x + 3, y, crate::i18n::t(name), color, if sel { Some(FG) } else { None }, r.x + 2 + pw);
    }

    // the folder
    let usage = f.usage.as_ref().map(|u| {
        let u = u.lock().unwrap();
        // shares are of what is listed (hidden entries count only when shown)
        let total: u64 = f.shown.iter().filter_map(|i| u.sizes.get(&f.entries[*i].name)).sum();
        (u.sizes.clone(), total)
    });
    let first = if f.grid { usize::MAX } else { f.sel.saturating_sub(rows.saturating_sub(1)) };
    if f.grid {
        thumb_grid(g, f, CellRect::new(lx, top, lw, rows as i32), &mut hits);
    }
    let name_w = (lw - 22).max(8);
    let tags = crate::tags::load();
    for (row, &ei) in f.shown.iter().skip(first).take(rows).enumerate() {
        let e = &f.entries[ei];
        let y = top + row as i32;
        let i = first + row;
        hits.push((CellRect::new(lx, y, lw, 1), crate::files::Hit::Row(i)));
        let sel = i == f.sel;
        let marked = f.marked.iter().any(|m| *m == f.dir.join(&e.name));
        let focus = f.pane == Pane::List;
        let bg = if sel && focus { Some(FG) } else if sel { Some(DIM) } else { None };
        if let Some(b) = bg {
            g.fill(CellRect::new(lx, y, lw, 1), ' ', BG, b);
        }
        let fg = if sel && focus { BG } else if marked { ORANGE_C } else if e.dir { ACCENT } else { FG };
        let full = f.dir.join(&e.name);
        let tags = tags.of(&full);
        let star = tags.iter().any(|t| t == crate::tags::STAR);
        let mark = if marked { "*" } else if star { "★" } else { " " };
        // whole paths (recent files) read shorter from ~
        let shown_name = match e.name.strip_prefix(home.to_string_lossy().as_ref()) {
            Some(rest) if e.name.starts_with('/') => format!("~{rest}"),
            _ => e.name.clone(),
        };
        let name = if e.dir { format!("{mark}{shown_name}/") } else if e.link { format!("{mark}{shown_name}@") } else { format!("{mark}{shown_name}") };
        let x = g.text(lx, y, &name, fg, bg, lx + name_w);
        let dim = if sel && focus { BG } else { MID };
        let words: Vec<String> = tags.iter().filter(|t| *t != crate::tags::STAR).map(|t| format!("#{t}")).collect();
        if !words.is_empty() {
            g.text(x + 1, y, &words.join(" "), if sel && focus { BG } else { DIM_TEXT }, bg, lx + name_w);
        }
        match &usage {
            Some((sizes, total)) => {
                // disk usage: what it holds, and a bar of its share
                let n = sizes.get(&e.name).copied();
                let size = n.map(human).unwrap_or_else(|| "..".into());
                g.text(lx + name_w + 1, y, &format!("{size:>7}"), dim, bg, lx + lw);
                let share = match (n, total) {
                    (Some(n), t) if *t > 0 => n as f64 / *t as f64,
                    _ => 0.0,
                };
                let w = 8;
                let k = (share * w as f64).round() as i32;
                for t in 0..w {
                    let full = t < k;
                    let c = if sel && focus { BG } else if full { ACCENT } else { DIM };
                    match bg {
                        Some(b) => g.put_bg(lx + lw - 13 + t, y, if full { '█' } else { '░' }, c, b),
                        None => g.put(lx + lw - 13 + t, y, if full { '█' } else { '░' }, c),
                    }
                }
                g.text(lx + lw - 4, y, &format!("{:>3.0}%", share * 100.0), dim, bg, lx + lw);
            }
            None => {
                let size = if e.dir { String::new() } else { human(e.size) };
                g.text(lx + name_w + 1, y, &format!("{size:>7}"), dim, bg, lx + lw);
                g.text(lx + lw - 13, y, &when(e.modified), dim, bg, lx + lw);
            }
        }
    }
    if f.shown.is_empty() {
        let msg = crate::i18n::t(if f.filter.is_empty() { "empty folder" } else { "nothing matches" });
        g.text(lx + 1, top, msg, MID, None, lx + lw);
    }

    // preview
    if show_preview {
        let px = lx + lw + 2;
        if let Some(e) = f.selected() {
            g.text(px, top, &e.name, FG, None, right_edge);
        }
        if let Some(o) = &f.open_with {
            g.text(px, top + 1, &crate::i18n::tf("open with ({})", &[&o.mime]), MID, None, right_edge);
            let first = o.sel.saturating_sub(rows.saturating_sub(5));
            for (i, app) in o.apps.iter().enumerate().skip(first).take(rows.saturating_sub(4)) {
                let y = top + 3 + (i - first) as i32;
                let sel = i == o.sel;
                if sel {
                    g.fill(CellRect::new(px, y, right_edge - px, 1), ' ', BG, FG);
                }
                let label = if app.default { crate::i18n::tf("{}  (default)", &[&app.name]) } else { app.name.clone() };
                g.text(px + 1, y, &label, if sel { BG } else { FG }, if sel { Some(FG) } else { None }, right_edge);
            }
        }
        let is_pic = f.open_with.is_none() && f.selected_path().is_some_and(|p| crate::files::is_picture(&p));
        if is_pic {
            match f.picture() {
                Some(pic) => half_blocks(g, CellRect::new(px, top + 2, right_edge - px, rows as i32 - 2), &pic),
                None => {
                    let failed = f.picture.lock().unwrap().failed;
                    g.text(px, top + 2, crate::i18n::t(if failed { "cannot read this picture" } else { "loading.." }), MID, None, right_edge);
                }
            }
        }
        let lines = if is_pic || f.open_with.is_some() { Vec::new() } else { f.preview_lines(rows) };
        for (i, l) in lines.iter().enumerate().take(rows.saturating_sub(2)) {
            let color = if i < 2 { MID } else { DIM_TEXT };
            g.text(px, top + 2 + i as i32, l, color, None, right_edge);
        }
    }

    // status / input line
    crate::ui::rule(g, r, bottom);
    let y = bottom + 1;
    if let Some((kind, text)) = &f.input {
        let label = match kind {
            Input::Filter => crate::i18n::t("filter: ").to_string(),
            Input::Find => crate::i18n::t("find below this folder: ").to_string(),
            Input::Purge => crate::i18n::tf("delete {} for good? y/n ", &[&(if f.marked.is_empty() { 1 } else { f.marked.len() }).to_string()]),
            Input::Rename => crate::i18n::t("rename to: ").to_string(),
            Input::BatchRename => crate::i18n::tf("rename {} as ({name} {ext} ## number): ", &[&f.marked.len().to_string()]),
            Input::NewFolder => crate::i18n::t("new folder: ").to_string(),
            Input::Confirm => crate::i18n::tf("move {} to the trash? y/n ", &[&(if f.marked.is_empty() { 1 } else { f.marked.len() }).to_string()]),
            Input::Connect => crate::i18n::t("server (sftp://, smb://, ftp://, user@host): ").to_string(),
            Input::Password(uri) => crate::i18n::tf("password for {} (empty for key or guest): ", &[uri]),
            Input::SaveName => crate::i18n::t("save as: ").to_string(),
            Input::Overwrite(p) => crate::i18n::tf("replace {}? y/n ", &[&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()]),
            Input::Tags => crate::i18n::tf("tags for {} (words, empty removes): ", &[&(if f.marked.is_empty() { 1 } else { f.marked.len() }).to_string()]),
        };
        let shown = if matches!(kind, Input::Password(_)) { "•".repeat(text.chars().count()) } else { text.clone() };
        let x = g.text(r.x + 3, y, &label, FG, None, right_edge);
        let x = g.text(x, y, &shown, ACCENT, None, right_edge);
        g.put_bg(x, y, ' ', BG, ACCENT);
    } else if let Some(p) = f.progress.lock().unwrap().clone() {
        // a copy: bar, share, amounts, speed, the file, how to stop it
        let frac = if p.total == 0 { 0.0 } else { p.done as f64 / p.total as f64 };
        let w = 20;
        let k = (frac * w as f64).round() as i32;
        for t in 0..w {
            g.put(r.x + 3 + t, y, if t < k { '█' } else { '░' }, if t < k { ACCENT } else { DIM });
        }
        let secs = p.started.map(|s| s.elapsed().as_secs_f64()).unwrap_or(0.0).max(0.1);
        let text = format!(
            "{:>3.0}%  {} / {}  {}/s  {}   {}",
            frac * 100.0,
            crate::files::human(p.done),
            crate::files::human(p.total),
            crate::files::human((p.done as f64 / secs) as u64),
            p.file,
            crate::i18n::t(if p.cancel { "stopping…" } else { "esc stops" })
        );
        g.text(r.x + 4 + w, y, &text, MID, None, right_edge);
    } else if let Some((m, err)) = f.status.lock().unwrap().clone() {
        g.text(r.x + 3, y, &m, if err { RED } else { MID }, None, right_edge);
    } else if let Some((p, _)) = &f.pick {
        let filters = if p.filters.len() > 1 { crate::i18n::t("   ctrl+f file type") } else { "" };
        let keys = if p.save {
            crate::i18n::t("enter on a file: replace   ctrl+s: name   esc: cancel")
        } else if p.directory {
            crate::i18n::t("enter: go in   ctrl+enter: choose this folder   esc: cancel")
        } else if p.multiple {
            crate::i18n::t("enter: choose   space: mark several   esc: cancel")
        } else {
            crate::i18n::t("enter: choose   esc: cancel")
        };
        let x = g.text(r.x + 3, y, keys, MID, None, right_edge);
        g.text(x, y, filters, MID, None, right_edge);
        // the app's own word for the button ("Upload", "Attach")
        if let Some(a) = p.accept.as_ref().filter(|a| !a.is_empty()) {
            let tag = format!(" ⏎ {a} ");
            g.text(right_edge - tag.chars().count() as i32, y, &tag, BG, Some(ACCENT), right_edge);
        }
    } else {
        let n = f.shown.len();
        let info = match (&f.clip, f.marked.len()) {
            (_, m) if m > 0 => crate::i18n::tf("{} items, {} marked", &[&n.to_string(), &m.to_string()]),
            (Some((c, cut)), _) => crate::i18n::tf("{} items   {} {} (v pastes)", &[&n.to_string(), &c.len().to_string(), crate::i18n::t(if *cut { "cut" } else { "copied" })]),
            _ => crate::i18n::tf("{} items", &[&n.to_string()]),
        };
        let info = match &usage {
            Some((_, total)) => {
                let done = f.usage.as_ref().is_some_and(|u| u.lock().unwrap().done);
                let key = if done { "{}   {} in all (s closes)" } else { "{}   {} so far, measuring.." };
                crate::i18n::tf(key, &[&info, &human(*total)])
            }
            None => info,
        };
        g.text(r.x + 3, y, &info, MID, None, right_edge);
    }
    if let Some(p) = &f.props {
        props_box(g, p);
    }
    if f.open_with.is_some() {
        crate::ui::hint(g, r, "enter open  d open and make default  esc back");
    } else if f.pane == Pane::List && crate::files::in_trash(&f.dir) {
        crate::ui::hint(g, r, "r restore  d delete for good  space mark  enter open  ← up  esc close");
    } else if f.pick.is_some() && f.pane == Pane::List {
        // a dialog: moving around only (the line above has its keys)
        crate::ui::hint(g, r, "← up  n folder  / filter  f find  . hidden  tab places");
    } else if f.pane == Pane::Places {
        crate::ui::hint(g, r, "enter open  c connect to server  u eject / disconnect  tab back to the folder  esc close");
    } else if f.dual {
        crate::ui::hint(g, r, "tab other pane  F5 copy across  F6 move across  space mark  enter open  ← up  z thumbnails  ctrl+d one pane  esc close");
    } else {
        crate::ui::hint(g, r, "enter open  ← up  space mark  c/x/v copy cut paste  Y copy path  d trash  r rename (marked: all)  = compare two  n folder  i view  P properties  e edit  E $EDITOR  o open with  a pack/extract  b bookmark  * star  # tags  / filter  f find (#tag, \"text)  s sizes  . hidden  z thumbnails  ctrl+d two panes  t terminal  ctrl+t/w tabs  tab places");
    }
}

/// The file manager's properties box: facts, then the permission grid.
fn props_box(g: &mut Grid, p: &crate::files::Props) {
    let t = crate::i18n::t;
    let Some(r) = crate::ui::open(g, 56, 16, 40, 14, "properties", ACCENT) else { return };
    let (l, right) = (r.x + 3, r.x + r.w - 3);
    let vx = l + 12;
    let name = p.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.path.display().to_string());
    g.text(l, r.y + 2, &name, FG, None, right);
    let size = match *p.size.lock().unwrap() {
        Some((b, n)) if p.dir => crate::i18n::tf("{} in {} files", &[&crate::files::human(b), &n.to_string()]),
        Some((b, _)) => crate::files::human(b),
        None => t("counting…").to_string(),
    };
    let rows: [(&str, String); 4] = [
        ("kind", t(if p.dir { "folder" } else { "file" }).to_string()),
        ("size", size),
        ("modified", p.modified.clone()),
        ("owner", format!("{}:{}", p.owner, p.group)),
    ];
    for (i, (k, v)) in rows.iter().enumerate() {
        let y = r.y + 4 + i as i32;
        g.text(l, y, t(k), MID, None, vx);
        g.text(vx, y, v, FG, None, right);
    }
    // the grid: who down, what across
    let gy = r.y + 9;
    let cols = [t("read"), t("write"), t(if p.dir { "enter" } else { "execute" })];
    for (c, name) in cols.iter().enumerate() {
        g.text(vx + c as i32 * 8, gy, name, MID, None, right);
    }
    for (w, who) in ["owner", "group", "others"].iter().enumerate() {
        let y = gy + 1 + w as i32;
        g.text(l, y, t(who), MID, None, vx);
        for c in 0..3 {
            let bit = w * 3 + c;
            let on = p.mode & (0o400 >> bit) != 0;
            let x = vx + c as i32 * 8;
            let mark = if on { "[x]" } else { "[ ]" };
            if bit == p.bit {
                g.text(x, y, mark, BG, Some(ACCENT), right);
            } else {
                g.text(x, y, mark, if on { ACCENT } else { DIM }, None, right);
            }
        }
    }
    g.text(vx + 26, gy + 1, &format!("{:04o}", p.mode), DIM, None, right);
    if let Some(text) = &p.input {
        let y = r.y + r.h - 2;
        let x = g.text(l, y, t("new owner: "), ACCENT, None, right);
        let x = g.text(x, y, text, FG, None, right);
        g.put_bg(x, y, ' ', BG, ACCENT);
        crate::ui::hint(g, r, "enter change  esc cancel");
    } else {
        crate::ui::hint(g, r, "arrows pick  space on/off  o owner  esc close");
    }
}

// ── settings (mod+s) ──

fn settings_panel(g: &mut Grid, state: &Nan, s: &crate::settings::Settings) {
    use crate::settings::{sections, Kind, ITEMS};
    let secs = sections();
    let most = secs.iter().enumerate().map(|(k, (_, first))| secs.get(k + 1).map(|n| n.1).unwrap_or(ITEMS.len()) - first).max().unwrap_or(1);
    let want = (secs.len().max(most + 2) as i32) + 6;
    let Some(r) = crate::ui::open(g, 84, want, 56, 12, "settings", LINE_C) else {
        return;
    };
    let mut hits = s.hits.borrow_mut();
    hits.clear();
    hits.push((r, usize::MAX, false));
    let current = ITEMS[s.sel].section;

    // the sections down the left
    let side_w = 20;
    let sx = r.x + 2;
    for y in r.y + 1..r.y + r.h - 1 {
        g.put(sx + side_w, y, '│', DIM);
    }
    for (k, (name, first)) in secs.iter().enumerate() {
        let y = r.y + 2 + k as i32;
        if y >= r.y + r.h - 2 {
            break;
        }
        let on = *name == current;
        if on {
            g.fill(CellRect::new(sx, y, side_w, 1), ' ', BG, ACCENT);
        }
        g.text(sx + 1, y, crate::i18n::t(name), if on { BG } else { FG }, on.then_some(ACCENT), sx + side_w);
        hits.push((CellRect::new(sx, y, side_w, 1), *first, false));
    }

    // the section's items on the right
    let left = sx + side_w + 2;
    let right = r.x + r.w - 3;
    if let Some(sub) = &s.sub {
        settings_sub(g, r, left, right, sub, &mut hits);
        if let Some(e) = s.problem() {
            g.text(left, r.y + r.h - 2, &e, RED, None, right);
        }
        return;
    }
    g.text(left, r.y + 2, crate::i18n::t(current), ACCENT, None, right);
    let label_w = 22;
    let vx = left + label_w + 1;
    let first = secs.iter().find(|x| x.0 == current).map(|x| x.1).unwrap_or(0);
    let mut y = r.y + 4;
    for (i, item) in ITEMS.iter().enumerate().skip(first).take_while(|(_, it)| it.section == current) {
        if y >= r.y + r.h - 2 {
            break;
        }
        let sel = i == s.sel;
        let info = matches!(item.kind, Kind::Info(_));
        hits.push((CellRect::new(left - 1, y, label_w + 1, 1), i, false));
        hits.push((CellRect::new(vx, y, right - vx, 1), i, !info));
        let (fg, bg) = if sel { (BG, Some(FG)) } else { (if info { MID } else { FG }, None) };
        if sel {
            g.fill(CellRect::new(left - 1, y, right - left + 2, 1), ' ', BG, FG);
        }
        g.text(left, y, crate::i18n::t(item.label), fg, bg, vx);
        let editing = sel && s.input.is_some();
        let (shown, frac) = match item.kind {
            Kind::Live(name) => state.live_value(name),
            Kind::Info(name) => (state.info_value(name), None),
            _ => (if editing { s.input.clone().unwrap_or_default() } else { s.shown(item) }, s.fraction(item)),
        };
        let slider = |g: &mut Grid, f: f64, shown: &str| {
            let w = 16;
            let k = (f.clamp(0.0, 1.0) * (w - 1) as f64).round() as i32;
            for t in 0..w {
                let ch = if t == k { '●' } else { '─' };
                g.put_bg(vx + t, y, ch, if sel { BG } else if t <= k { ACCENT } else { DIM }, bg.unwrap_or(BG));
            }
            g.text(vx + w + 2, y, crate::i18n::t(shown), if sel { BG } else { MID }, bg, right);
        };
        match (item.kind, frac) {
            (Kind::Int(..) | Kind::Float(..) | Kind::Live(_), Some(f)) if !editing => slider(g, f, &shown),
            (Kind::Bool(_), _) | (Kind::Live(_) | Kind::Sys(_), None) if shown == "on" || shown == "off" => {
                let on = shown == "on";
                let c = if sel { BG } else if on { ACCENT } else { MID };
                g.text(vx, y, crate::i18n::t(if on { "[x] on" } else { "[ ] off" }), c, bg, right);
            }
            (Kind::Choice(..) | Kind::App(_) | Kind::Background, _) => {
                g.text(vx, y, &format!("< {} >", crate::i18n::t(&shown)), if sel { BG } else { ACCENT }, bg, right);
            }
            (Kind::Info(_), _) => {
                g.text(vx, y, &shown, if sel { BG } else { FG }, bg, right);
            }
            _ => {
                let x = g.text(vx, y, if editing { &shown } else { crate::i18n::t(&shown) }, if sel { BG } else { ACCENT }, bg, right);
                if editing {
                    g.put_bg(x, y, ' ', BG, ACCENT);
                }
            }
        }
        y += 1;
    }
    if let Some(e) = s.problem() {
        g.text(left, r.y + r.h - 2, &e, RED, None, right);
    }
    let hint = if s.input.is_some() {
        " enter save  esc cancel  (empty = default) "
    } else {
        " up/down pick  left/right change  tab section  enter edit  esc close "
    };
    crate::ui::hint(g, r, hint);
}

/// A list inside settings: the shortcut editor or the startup apps.
fn settings_sub(g: &mut Grid, r: CellRect, left: i32, right: i32, sub: &crate::settings::Sub, hits: &mut Vec<(CellRect, usize, bool)>) {
    use crate::settings::{AutoRow, Sub};
    let t = crate::i18n::t;
    let top = r.y + 4;
    let rows = (r.y + r.h - 3 - top).max(1) as usize;
    let keys_w = 24;
    match sub {
        Sub::Keys { sel, rows: list, capture, pending } => {
            g.text(left, r.y + 2, t("shortcuts"), ACCENT, None, right);
            let first = crate::ui::scroll(list.len(), rows, *sel);
            for (k, row) in list.iter().enumerate().skip(first).take(rows) {
                let y = top + (k - first) as i32;
                let on = k == *sel;
                hits.push((CellRect::new(left - 1, y, right - left + 2, 1), k, false));
                if on {
                    g.fill(CellRect::new(left - 1, y, right - left + 2, 1), ' ', BG, FG);
                }
                let (fg, bg) = if on { (BG, Some(FG)) } else { (FG, None) };
                let keys = if on && *capture { t("press keys...") } else { row.keys.as_str() };
                g.text(left, y, keys, if on { BG } else if row.user.is_some() { ACCENT } else { MID }, bg, left + keys_w);
                g.text(left + keys_w + 1, y, &row.what.replace('_', " "), fg, bg, right);
            }
            let hint = if *capture {
                "press the new keys  esc cancel"
            } else if let Some(p) = pending {
                let (keys, other) = p.split_once('\t').unwrap_or((p, ""));
                let msg = crate::i18n::tf("{} is taken by {}: enter takes it over, any other key cancels", &[keys, &other.replace('_', " ")]);
                g.text(left, r.y + r.h - 2, &msg, crate::desktop::ORANGE, None, right);
                "enter take over  esc cancel"
            } else {
                "enter new keys  d remove  r restore freed defaults  esc back"
            };
            crate::ui::hint(g, r, hint);
        }
        Sub::Sys { sel, page, input } => {
            use crate::syspage::Tone;
            let p = page.lock().unwrap();
            g.text(left, r.y + 2, t(p.kind.title()), ACCENT, None, right);
            let list = p.rows();
            if list.is_empty() {
                g.text(left, top, t(p.empty()), MID, None, right);
            }
            let label_w = 24;
            let sel = (*sel).min(list.len().saturating_sub(1));
            let first = crate::ui::scroll(list.len(), rows, sel);
            for (k, row) in list.iter().enumerate().skip(first).take(rows) {
                let y = top + (k - first) as i32;
                let on = k == sel;
                hits.push((CellRect::new(left - 1, y, right - left + 2, 1), k, false));
                if on {
                    g.fill(CellRect::new(left - 1, y, right - left + 2, 1), ' ', BG, FG);
                }
                let bg = if on { Some(FG) } else { None };
                g.text(left, y, t(&row.label), if on { BG } else { FG }, bg, left + label_w);
                let vx = if row.label.is_empty() { left } else { left + label_w + 1 };
                let c = match row.tone {
                    _ if on => BG,
                    Tone::Normal => FG,
                    Tone::Choice | Tone::On => ACCENT,
                    Tone::Off | Tone::Dim => MID,
                    Tone::Warn => crate::desktop::ORANGE,
                };
                let shown = match row.tone {
                    Tone::Choice => format!("< {} >", row.value),
                    Tone::On => format!("[x] {}", row.value),
                    Tone::Off => format!("[ ] {}", row.value),
                    _ => row.value.clone(),
                };
                g.text(vx, y, &shown, c, bg, right);
            }
            if let Some((msg, bad)) = &p.msg {
                g.text(left, r.y + r.h - 3, msg, if *bad { crate::desktop::ORANGE } else { ACCENT }, None, right);
            }
            if let Some(q) = input {
                let y = r.y + r.h - 2;
                let shown = if q.secret { "•".repeat(q.text.chars().count()) } else { q.text.clone() };
                let x = g.text(left, y, &q.label, ACCENT, None, right);
                let x = g.text(x, y, &shown, FG, None, right);
                g.put_bg(x.min(right), y, ' ', BG, ACCENT);
                crate::ui::hint(g, r, if q.path { "enter ok  tab complete  esc cancel" } else { "enter ok  esc cancel" });
            } else {
                crate::ui::hint(g, r, crate::syspage::hint(p.kind));
            }
        }
        Sub::Account { sel, page, input, parts } => {
            let p = page.lock().unwrap();
            g.text(left, r.y + 2, t("user account"), ACCENT, None, right);
            let real = if p.info.real.is_empty() { t("(none)").to_string() } else { p.info.real.clone() };
            let pic = match &p.info.picture {
                Some(f) => match f.strip_prefix(crate::files::home()) {
                    Ok(rel) => format!("~/{}", rel.display()),
                    Err(_) => f.display().to_string(),
                },
                None => t("(none)").to_string(),
            };
            let login = match &p.info.autologin {
                Some(u) if *u == p.info.user => t("automatic, no password at boot").to_string(),
                Some(u) => crate::i18n::tf("automatic login as {}", &[u]),
                None => t("asks for the password").to_string(),
            };
            let rows: [(&str, String); 4] = [("full name", real), ("password", "••••••••".into()), ("picture", pic), ("login screen", login)];
            for (k, (label, value)) in rows.iter().enumerate() {
                let y = top + k as i32;
                let on = k == *sel;
                hits.push((CellRect::new(left - 1, y, right - left + 2, 1), k, false));
                if on {
                    g.fill(CellRect::new(left - 1, y, right - left + 2, 1), ' ', BG, FG);
                }
                let bg = if on { Some(FG) } else { None };
                g.text(left, y, t(label), if on { BG } else { MID }, bg, left + 16);
                g.text(left + 16, y, value, if on { BG } else { FG }, bg, right);
            }
            g.text(left, top + 5, &crate::i18n::tf("login name: {}   uid {}", &[&p.info.user, &p.info.uid.to_string()]), DIM, None, right);
            if let Some(th) = &p.info.thumb {
                half_blocks(g, CellRect::new(left, top + 7, 16, 8), th);
            }
            if let Some((msg, bad)) = &p.msg {
                g.text(left, r.y + r.h - 3, msg, if *bad { crate::desktop::ORANGE } else { ACCENT }, None, right);
            }
            if let Some(text) = input {
                let y = r.y + r.h - 2;
                let label = match (*sel, parts.len()) {
                    (0, _) => "full name: ",
                    (1, 0) => "current password: ",
                    (1, 1) => "new password: ",
                    (1, _) => "new password again: ",
                    _ => "picture file: ",
                };
                let shown = if *sel == 1 { "•".repeat(text.chars().count()) } else { text.clone() };
                let x = g.text(left, y, t(label), ACCENT, None, right);
                let x = g.text(x, y, &shown, FG, None, right);
                g.put_bg(x, y, ' ', BG, ACCENT);
                crate::ui::hint(g, r, if *sel == 2 { "enter set  tab complete  esc cancel" } else { "enter next  esc cancel" });
            } else {
                crate::ui::hint(g, r, "enter change  esc back");
            }
        }
        Sub::Printers { sel, q, adding } => {
            let q = q.lock().unwrap();
            g.text(left, r.y + 2, t(if adding.is_some() { "add a printer" } else { "printers & jobs" }), ACCENT, None, right);
            if let Some((msg, bad)) = &q.note {
                g.text(left, r.y + r.h - 2, msg, if *bad { crate::desktop::ORANGE } else { MID }, None, right);
            }
            let line = |g: &mut Grid, hits: &mut Vec<(CellRect, usize, bool)>, k: usize, y: i32, on: bool| {
                hits.push((CellRect::new(left - 1, y, right - left + 2, 1), k, false));
                if on {
                    g.fill(CellRect::new(left - 1, y, right - left + 2, 1), ' ', BG, FG);
                }
            };
            if let Some(pick) = adding {
                match &q.devices {
                    None => {
                        g.text(left, top, t("looking for printers.."), MID, None, right);
                    }
                    Some(d) if d.is_empty() => {
                        g.text(left, top, t("no printers found (is it on, and on this network?)"), MID, None, right);
                    }
                    Some(d) => {
                        let first = crate::ui::scroll(d.len(), rows, *pick);
                        for (k, dev) in d.iter().enumerate().skip(first).take(rows) {
                            let y = top + (k - first) as i32;
                            let on = k == *pick;
                            line(g, hits, k, y, on);
                            let bg = if on { Some(FG) } else { None };
                            g.text(left, y, t(&dev.class), if on { BG } else { MID }, bg, left + 10);
                            g.text(left + 10, y, &dev.uri, if on { BG } else { FG }, bg, right);
                        }
                    }
                }
                crate::ui::hint(g, r, "enter add  esc back");
                return;
            }
            if q.missing {
                g.text(left, top, t("CUPS is not installed (install cups and start cups.service)"), crate::desktop::ORANGE, None, right);
            } else if !q.loaded {
                g.text(left, top, t("loading.."), MID, None, right);
            } else if q.printers.is_empty() {
                g.text(left, top, t("no printers yet: a adds one"), MID, None, right);
            }
            let mut y = top;
            for (k, p) in q.printers.iter().enumerate() {
                let on = k == *sel;
                line(g, hits, k, y, on);
                let bg = if on { Some(FG) } else { None };
                let mark = if p.default { "● " } else { "  " };
                let x = g.text(left, y, mark, if on { BG } else { ACCENT }, bg, right);
                let x = g.text(x, y, &p.name, if on { BG } else { FG }, bg, left + 26);
                let state_c = if on { BG } else if p.state == "stopped" { crate::desktop::ORANGE } else { MID };
                let x = g.text(x.max(left + 26), y, t(&p.state), state_c, bg, right);
                let extra = if p.reason.is_empty() { p.uri.clone() } else { p.reason.clone() };
                g.text(x + 2, y, &extra, if on { BG } else { DIM }, bg, right);
                y += 1;
            }
            if !q.jobs.is_empty() {
                y += 1;
                g.text(left, y, t("jobs"), MID, None, right);
                y += 1;
                for (j, job) in q.jobs.iter().enumerate() {
                    let k = q.printers.len() + j;
                    let on = k == *sel;
                    line(g, hits, k, y, on);
                    let bg = if on { Some(FG) } else { None };
                    let x = g.text(left + 2, y, &job.id, if on { BG } else { FG }, bg, left + 26);
                    g.text(x.max(left + 26), y, &format!("{}  {}", job.user, job.size), if on { BG } else { MID }, bg, right);
                    y += 1;
                }
            }
            crate::ui::hint(g, r, "enter default  t test page  e resume  d remove/cancel  a add  esc back");
        }
        Sub::Rules { sel, rows: list, input } => {
            g.text(left, r.y + 2, t("window rules: new windows that match go where you say"), ACCENT, None, right);
            if list.is_empty() && input.is_none() {
                g.text(left, top, t("no rules yet: a adds one for the focused app"), MID, None, right);
            }
            let first = crate::ui::scroll(list.len(), rows, *sel);
            for (k, rule) in list.iter().enumerate().skip(first).take(rows) {
                let y = top + (k - first) as i32;
                let on = k == *sel;
                hits.push((CellRect::new(left - 1, y, right - left + 2, 1), k, false));
                if on {
                    g.fill(CellRect::new(left - 1, y, right - left + 2, 1), ' ', BG, FG);
                }
                let (fg, bg) = if on { (BG, Some(FG)) } else { (FG, None) };
                let mut what = rule.app_id.clone().unwrap_or_else(|| "*".into());
                if let Some(title) = &rule.title {
                    what.push_str(&format!(" \"{title}\""));
                }
                let x = g.text(left, y, &what, fg, bg, left + 30);
                let mut parts = Vec::new();
                if let Some(ws) = rule.workspace {
                    parts.push(crate::i18n::tf("workspace {}", &[&ws.to_string()]));
                }
                for (on_, label) in [(rule.float, "floating"), (rule.fullscreen, "fullscreen"), (rule.sticky, "on every workspace")] {
                    if on_ == Some(true) {
                        parts.push(t(label).to_string());
                    }
                }
                if let Some(size) = &rule.size {
                    parts.push(size.clone());
                }
                let x = x.max(left + 31);
                g.text(x, y, "→ ", if on { BG } else { DIM }, bg, right);
                g.text(x + 2, y, &parts.join(" · "), if on { BG } else { MID }, bg, right);
            }
            if let Some((field, text)) = input {
                let y = r.y + r.h - 2;
                let label = match field {
                    crate::settings::RuleField::New | crate::settings::RuleField::App => t("app id (* wildcard): "),
                    crate::settings::RuleField::Title => t("title (* wildcard, empty = any): "),
                    crate::settings::RuleField::Size => t("size, columns x rows (empty = own): "),
                };
                let x = g.text(left, y, label, ACCENT, None, right);
                let x = g.text(x, y, text, FG, None, right);
                g.put_bg(x, y, ' ', BG, ACCENT);
                crate::ui::hint(g, r, "enter save  esc cancel");
            } else {
                crate::ui::hint(g, r, "a add  1-9 ws  0 none  f float  F full  s sticky  z size  t title  e app  d del  esc");
            }
        }
        Sub::Autostart { sel, rows: list, input, xdg } => {
            let x = g.text(left, r.y + 2, t("startup apps"), ACCENT, None, right);
            if xdg == "off" && list.iter().any(|r| matches!(r, AutoRow::Xdg(_))) {
                g.text(x + 3, r.y + 2, t("(xdg autostart is off: only commands start)"), crate::desktop::ORANGE, None, right);
            }
            if list.is_empty() && input.is_none() {
                g.text(left, top, t("nothing starts with the session yet: a adds a command"), MID, None, right);
            }
            let first = crate::ui::scroll(list.len(), rows, *sel);
            for (k, row) in list.iter().enumerate().skip(first).take(rows) {
                let y = top + (k - first) as i32;
                let on = k == *sel;
                hits.push((CellRect::new(left - 1, y, right - left + 2, 1), k, false));
                if on {
                    g.fill(CellRect::new(left - 1, y, right - left + 2, 1), ' ', BG, FG);
                }
                let (fg, bg) = if on { (BG, Some(FG)) } else { (FG, None) };
                match row {
                    AutoRow::Cmd(_, cmd) => {
                        g.text(left, y, t("[x] command"), if on { BG } else { ACCENT }, bg, left + 14);
                        g.text(left + 14, y, cmd, fg, bg, right);
                    }
                    AutoRow::Xdg(e) => {
                        let mark = if e.enabled { "[x] " } else { "[ ] " };
                        g.text(left, y, mark, if on { BG } else if e.enabled { ACCENT } else { MID }, bg, left + 4);
                        let x = g.text(left + 4, y, &e.name, fg, bg, right);
                        let note = if e.fits { e.file.clone() } else { format!("{}  {}", e.file, t("(will not start here)")) };
                        g.text(x + 2, y, &note, if on { BG } else { DIM }, bg, right);
                    }
                }
            }
            if let Some(text) = input {
                let y = r.y + r.h - 2;
                let x = g.text(left, y, t("command: "), ACCENT, None, right);
                let x = g.text(x, y, text, FG, None, right);
                g.put_bg(x, y, ' ', BG, ACCENT);
                crate::ui::hint(g, r, "enter add  esc cancel");
            } else {
                crate::ui::hint(g, r, "a add command  enter on/off  d remove command  esc back");
            }
        }
    }
}

// ── polkit password ──

fn polkit_dialog(g: &mut Grid, d: &crate::polkit::Dialog) {
    let lines = wrap(&d.message, 54, 4);
    let Some(r) = crate::ui::open(g, 60, lines.len() as i32 + 9, 40, 9, "authentication", crate::desktop::ORANGE) else {
        return;
    };
    let (left, right) = (r.x + 3, r.x + r.w - 3);
    for (i, l) in lines.iter().enumerate() {
        g.text(left, r.y + 2 + i as i32, l, FG, None, right);
    }
    let y = r.y + 3 + lines.len() as i32;
    g.text(left, y, &crate::i18n::tf("password for {}:", &[&d.user]), MID, None, right);
    let x = g.text(left, y + 1, &"*".repeat(d.password.chars().count().min(40)), ACCENT, None, right);
    if !d.busy {
        g.put_bg(x, y + 1, ' ', BG, ACCENT);
    }
    if d.busy {
        g.text(left, y + 3, crate::i18n::t("checking.."), MID, None, right);
    } else if let Some(e) = &d.error {
        g.text(left, y + 3, e, RED, None, right);
    }
    crate::ui::hint(g, r, " enter confirm  esc cancel ");
}

// ── portal: share a screen or window, allow or deny ──

fn portal_picker(g: &mut Grid, p: &crate::portal::Picker) {
    let rows = p.items.len().min(12) as i32;
    let text: Vec<String> = p.text.iter().flat_map(|t| wrap(t, 64, 4)).take(6).collect();
    let top = text.len() as i32 + 3;
    let Some(r) = crate::ui::open(g, 72, rows + top + 3, 40, 8, &p.title, crate::desktop::ORANGE) else {
        return;
    };
    let (left, right) = (r.x + 3, r.x + r.w - 3);
    for (i, l) in text.iter().enumerate() {
        g.text(left, r.y + 2 + i as i32, l, MID, None, right);
    }
    let first = p.sel.saturating_sub(rows as usize - 1);
    for (row, (i, (label, _))) in p.items.iter().enumerate().skip(first).take(rows as usize).enumerate() {
        let y = r.y + top + row as i32;
        let on = i == p.sel;
        if on {
            g.fill(CellRect::new(r.x + 1, y, r.w - 2, 1), ' ', BG, ACCENT);
        }
        let bg = on.then_some(ACCENT);
        let mark = if !p.multiple {
            ""
        } else if p.marked.get(i).copied().unwrap_or(false) {
            "[x] "
        } else {
            "[ ] "
        };
        g.text(left, y, &format!("{mark}{label}"), if on { BG } else { FG }, bg, right);
    }
    let hint = match (&p.then, p.multiple) {
        (crate::portal::Then::Ask(_), _) => "enter choose  esc cancel",
        (_, true) => "enter share  space mark  esc cancel",
        _ => "enter share  esc cancel",
    };
    crate::ui::hint(g, r, hint);
}

// ── alt+tab ──

fn switcher(g: &mut Grid, state: &Nan, sw: &crate::switcher::Switcher) {
    let rows = sw.items.len().min(14) as i32;
    // a live preview of the picked window sits right of the list when there is room
    let wide = g.cols >= 112 && g.rows >= 20;
    let (w, h) = if wide { (112, (rows + 4).max(16)) } else { (72, rows + 4) };
    let Some(r) = crate::ui::open(g, w, h, 36, 6, "windows", ACCENT) else {
        return;
    };
    let mut thumbs = state.overview_thumbs.borrow_mut();
    thumbs.clear();
    if wide {
        let p = CellRect::new(r.x + 71, r.y + 1, r.w - 72, r.h - 2);
        g.frame(p, Line::Single, MID);
        if let Some(w) = sw.items.get(sw.sel) {
            thumbs.push((CellRect::new(p.x + 1, p.y + 1, p.w - 2, p.h - 2), w.clone()));
        }
    }
    drop(thumbs);
    let r = CellRect::new(r.x, r.y, r.w.min(72), r.h);
    // keep the selection in view
    let first = sw.sel.saturating_sub(rows as usize - 1);
    for (row, (i, w)) in sw.items.iter().enumerate().skip(first).take(rows as usize).enumerate() {
        let y = r.y + 2 + row as i32;
        let ws = state.workspaces.iter().position(|x| x.windows.contains(w)).map(|n| n + 1).unwrap_or(0);
        let app = crate::state::window_app_id(w);
        let app: String = app.rsplit('.').next().unwrap_or("").chars().take(14).collect();
        let title = crate::state::window_title(w);
        let (fg, bg) = if i == sw.sel { (BG, Some(ACCENT)) } else { (FG, None) };
        if i == sw.sel {
            g.fill(CellRect::new(r.x + 1, y, r.w - 2, 1), ' ', BG, ACCENT);
        }
        g.text(r.x + 3, y, &format!("{ws}"), if i == sw.sel { BG } else { MID }, bg, r.x + 6);
        g.text(r.x + 6, y, &app, if i == sw.sel { BG } else { ACCENT }, bg, r.x + 22);
        g.text(r.x + 22, y, &title, fg, bg, r.x + r.w - 2);
    }
    crate::ui::hint(g, r, " tab next  shift+tab back  release alt to switch ");
}

// ── workspace overview (mod+g) ──

fn overview(g: &mut Grid, state: &Nan, o: &crate::overview::Overview) {
    let Some(r) = crate::ui::open(g, 120, 40, 60, 20, "workspaces", ACCENT) else {
        return;
    };
    let current = state.current_ws();
    let shown: Vec<usize> = state.screens.iter().map(|s| s.workspace).collect();
    let mut hits = state.overview_hits.borrow_mut();
    hits.clear();
    hits.push((r, usize::MAX, None));
    let mut thumbs = state.overview_thumbs.borrow_mut();
    thumbs.clear();
    let (bw, bh) = ((r.w - 4) / 3, (r.h - 4) / 3);
    for ws in 0..crate::layout::WORKSPACES {
        let bx = r.x + 2 + (ws % 3) as i32 * bw;
        let by = r.y + 1 + (ws / 3) as i32 * bh;
        let b = CellRect::new(bx, by, bw - 1, bh - 1);
        hits.push((b, ws, None));
        let picked = ws == o.ws;
        let color = if picked { ACCENT } else if ws == current { FG } else { DIM };
        g.frame(b, if picked { Line::Double } else { Line::Single }, color);
        let w = &state.workspaces[ws];
        let mut title = format!(" {} ", ws + 1);
        if shown.contains(&ws) {
            title.push_str(crate::i18n::t("· on screen "));
        }
        if !w.windows.is_empty() {
            title.push_str(&format!("· {} ", w.layout.name()));
        }
        g.text(bx + 2, by, &title, if picked { ACCENT } else { MID }, Some(BG), bx + bw - 2);
        if w.windows.is_empty() {
            g.text(bx + 3, by + 2, crate::i18n::t("empty"), DIM, None, bx + bw - 2);
            continue;
        }
        // up to three windows side by side, each live in its slot
        let per = w.windows.len().clamp(1, 3);
        let sw = (bw - 2) / per as i32;
        let first = if picked { o.win.saturating_sub(per - 1) } else { 0 };
        for (k, (i, win)) in w.windows.iter().enumerate().skip(first).take(per).enumerate() {
            let slot = CellRect::new(bx + 1 + k as i32 * sw, by + 1, sw - 1, bh - 3);
            let sel = picked && i == o.win;
            hits.push((slot, ws, Some(i)));
            g.frame(slot, Line::Single, if sel { ACCENT } else if i == w.focus { MID } else { DIM });
            let app = crate::state::window_app_id(win);
            let app: String = app.rsplit('.').next().unwrap_or("").to_string();
            let label = if app.is_empty() { crate::state::window_title(win) } else { app };
            g.text(slot.x + 1, slot.y, &format!(" {label} "), if sel { BG } else { FG }, Some(if sel { ACCENT } else { BG }), slot.x + slot.w - 1);
            let inner = CellRect::new(slot.x + 1, slot.y + 1, slot.w - 2, slot.h - 2);
            if state.minimized.contains(win) {
                g.text(inner.x + 1, inner.y, crate::i18n::t("(minimized)"), DIM, None, inner.x + inner.w);
            }
            if inner.w > 2 && inner.h > 1 {
                thumbs.push((inner, win.clone()));
            }
        }
        if w.windows.len() > first + per {
            g.text(bx + bw - 7, by + bh - 2, &format!(" +{} ", w.windows.len() - first - per), MID, Some(BG), bx + bw - 1);
        }
    }
    // a window dragged out of its box: its name follows the pointer
    if let Some((ws, win)) = state.overview_press {
        if let (Some(w), Some(s)) = (state.workspaces.get(ws).and_then(|w| w.windows.get(win)), state.screens.get(state.active)) {
            let p = state.pointer_loc - s.origin.to_f64();
            let (x, y) = ((p.x / state.cell_w as f64) as i32 + 2, (p.y / state.cell_h as f64) as i32 + 1);
            g.text(x, y, &format!(" {} ", crate::state::window_title(w)), BG, Some(ACCENT), g.cols);
        }
    }
    crate::ui::hint(g, r, " arrows pick  tab window  enter go  drag or shift+arrows carry window  1-9  esc ");
}

// ── screenshot region selection ──

/// What to record: screen, region, window; and the sound.
fn record_menu(g: &mut Grid, state: &Nan, sel: usize) {
    let t = crate::i18n::t;
    let Some(r) = crate::ui::open(g, 44, crate::record::MENU.len() as i32 + 7, 30, 8, "screen recording", RED) else {
        return;
    };
    let (left, right) = (r.x + 3, r.x + r.w - 3);
    let audio = state.record_audio();
    let sound = format!("{}: {}", t("sound"), t(match audio {
        "mic" => "microphone",
        "off" => "none",
        _ => "desktop",
    }));
    let rows: Vec<String> = crate::record::MENU.iter().enumerate().map(|(i, m)| format!("{}  {}", i + 1, t(m))).chain([format!("a  {sound}")]).collect();
    for (i, row) in rows.iter().enumerate() {
        let y = r.y + 2 + i as i32 + (i == crate::record::MENU.len()) as i32;
        let (fg, bg) = crate::ui::row(g, r, y, i == sel);
        g.text(left, y, row, fg, bg, right);
    }
    crate::ui::hint(g, r, " enter start  a sound  esc ");
}

fn shot_select(g: &mut Grid, state: &Nan, si: usize) {
    match state.shot_rect_cells(si) {
        Some(r) => {
            g.frame(r, Line::Single, ACCENT);
            let (w, h) = (r.w * state.cell_w, r.h * state.cell_h);
            g.text(r.x + 1, r.y, &format!(" {w}x{h} "), ACCENT, Some(BG), r.x + r.w);
        }
        None => {
            let hint = crate::i18n::t(" drag to select   click / enter: whole screen   w: window   esc: cancel ");
            let w = hint.chars().count() as i32;
            let x = (g.cols - w) / 2;
            let y = g.rows / 2;
            g.fill(CellRect::new(x - 1, y - 1, w + 2, 3), ' ', FG, BG);
            g.frame(CellRect::new(x - 1, y - 1, w + 2, 3), Line::Single, ACCENT);
            g.text(x, y, hint, FG, None, x + w);
        }
    }
}


// ── launcher ──

fn launcher(g: &mut Grid, state: &Nan) {
    let Some(l) = &state.launcher else { return };
    let Some(r) = crate::ui::open(g, 72, 18, 20, 6, "run", LINE_C) else {
        return;
    };
    let right = r.x + r.w - 2;
    let x = g.text(r.x + 2, r.y + 1, "> ", ACCENT, None, right);
    let x = g.text(x, r.y + 1, &l.query, ACCENT, None, right);
    g.put_bg(x, r.y + 1, ' ', BG, ACCENT); // block cursor
    for cx in r.x + 1..r.x + r.w - 1 {
        g.put(cx, r.y + 2, '─', DIM);
    }

    let rows = (r.h - 5).max(0) as usize;
    // extra rows (sum, files, command) first, then apps
    let lines: Vec<(String, String, bool)> = l
        .extra
        .iter()
        .map(|e| (crate::i18n::t(&e.label).to_string(), crate::i18n::t(&e.detail).to_string(), true))
        .chain(l.results.iter().map(|&ai| {
            let a = l.app(ai);
            (a.name.clone(), a.comment.clone(), false)
        }))
        .collect();
    // keep the selection visible
    let first = l.selected.saturating_sub(rows.saturating_sub(1));
    for (row, (name, detail, extra)) in lines.iter().skip(first).take(rows).enumerate() {
        let y = r.y + 3 + row as i32;
        let sel = first + row == l.selected;
        let (fg, bg) = if sel { (BG, FG) } else if *extra { (ACCENT, BG) } else { (FG, BG) };
        if sel {
            g.fill(CellRect::new(r.x + 1, y, r.w - 2, 1), ' ', BG, FG);
        }
        let nx = g.text(r.x + 2, y, name, fg, Some(bg), right);
        let cx = (r.x + 2 + 26).max(nx + 2);
        g.text(cx, y, detail, if sel { BG } else { MID }, Some(bg), right);
    }
    if lines.is_empty() {
        let msg = crate::i18n::t(if l.query.trim().is_empty() { "no applications found" } else { "no match: enter runs it as a command" });
        g.text(r.x + 2, r.y + 3, msg, MID, None, right);
    }
    let foot = if l.query.is_empty() {
        crate::i18n::tf(" {} apps   = sums   ~/ files   > command   :emoji   esc close ", &[&l.results.len().to_string()])
    } else {
        crate::i18n::tf(" {} apps  enter run  tab into folder  esc close ", &[&l.results.len().to_string()])
    };
    crate::ui::hint(g, r, &foot);
}

// ── notifications ──

fn wrap(text: &str, width: usize, max_lines: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for para in text.lines() {
        let mut cur = String::new();
        for word in para.split_whitespace() {
            let wl = word.chars().count();
            let cl = cur.chars().count();
            if cl > 0 && cl + 1 + wl > width {
                lines.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push(' ');
            }
            cur.push_str(word);
            while cur.chars().count() > width {
                let head: String = cur.chars().take(width).collect();
                cur = cur.chars().skip(width).collect();
                lines.push(head);
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
        if let Some(last) = lines.last_mut() {
            last.push_str(" ...");
        }
    }
    lines
}

fn toasts(g: &mut Grid, state: &Nan) {
    let mut hits = state.toast_hits.borrow_mut();
    hits.clear();
    let mut buttons = state.toast_buttons.borrow_mut();
    buttons.clear();
    let w = 46.min(g.cols - 4);
    if w < 16 {
        return;
    }
    // left of the right side drawer
    let x = (g.cols - w - 1 - state.drawer_widths(state.active).1).max(1);
    let mut y = 2;
    for n in state.notifications.iter().rev().take(5) {
        let body = wrap(&n.body, (w - 4) as usize, 4);
        // the actions besides the click-anywhere default become buttons
        let extra: Vec<&(String, String)> = n.actions.iter().filter(|a| a.0 != "default" && !a.1.is_empty()).take(3).collect();
        // the reply being written to this one gets a line of its own
        let replying = state.reply.as_ref().filter(|r| r.0 == n.id).map(|r| r.1.as_str());
        let h = 3 + body.len() as i32 + n.value.is_some() as i32 + !extra.is_empty() as i32 + replying.is_some() as i32;
        if y + h > g.rows - 1 {
            break;
        }
        let r = CellRect::new(x, y, w, h);
        hits.push((state.active, r, n.id));
        let color = if n.critical { RED } else { FG };
        g.fill(r, ' ', FG, BG);
        g.frame(r, Line::Single, color);
        let app = if n.app.is_empty() { crate::i18n::t("notification") } else { &n.app };
        g.text(x + 2, y, &format!(" {app} "), color, None, x + w - 2);
        let age = n.created.elapsed().as_secs();
        let age = if age < 60 { crate::i18n::t("now").to_string() } else { crate::i18n::tf("{}m", &[&(age / 60).to_string()]) };
        let ax = x + w - 3 - age.chars().count() as i32;
        g.text(ax, y, &format!(" {age} "), MID, None, x + w - 1);
        g.text(x + 2, y + 1, &n.summary, ACCENT, None, x + w - 2);
        for (i, l) in body.iter().enumerate() {
            g.text(x + 2, y + 2 + i as i32, l, FG, None, x + w - 2);
        }
        let mut ly = y + 2 + body.len() as i32;
        if let Some(v) = n.value {
            let bw = w - 10;
            let on = (v as i32 * bw + 50) / 100;
            for i in 0..bw {
                g.put(x + 2 + i, ly, if i < on { '█' } else { '░' }, if i < on { ACCENT } else { DIM });
            }
            g.text(x + 3 + bw, ly, &format!("{v:>3}%"), MID, None, x + w - 1);
            ly += 1;
        }
        if !extra.is_empty() {
            let mut bx = x + 2;
            for (key, label) in extra {
                let text = format!("[ {label} ]");
                let bw = text.chars().count() as i32;
                if bx + bw > x + w - 2 {
                    break;
                }
                g.text(bx, ly, &text, ACCENT, None, x + w - 2);
                buttons.push((state.active, CellRect::new(bx, ly, bw, 1), n.id, key.clone()));
                bx += bw + 1;
            }
            ly += 1;
        }
        // "› the reply so far▏"; enter sends, esc gives up
        if let Some(text) = replying {
            let room = (w - 6).max(1) as usize;
            let shown: String = text.chars().rev().take(room).collect::<Vec<_>>().into_iter().rev().collect();
            let ex = g.text(x + 2, ly, "› ", ACCENT, None, x + w - 2);
            let ex = g.text(ex, ly, &shown, FG, None, x + w - 2);
            g.put_bg(ex.min(x + w - 3), ly, ' ', BG, ACCENT);
        }
        y += h;
    }
}

// ── dashboard ──


/// Big text in figlet-style ASCII (lock screen, weather). Returns width.
fn big_clock(g: &mut Grid, x: i32, y: i32, text: &str, color: Rgb) -> i32 {
    crate::figlet::draw(g, x, y, text, color, DIM, true)
}

#[derive(Clone, Copy)]
enum Alarm {
    /// red above 90% (cpu, memory, disk)
    High,
    /// red below 15% (battery)
    Low,
    None,
}

#[allow(clippy::too_many_arguments)]
fn meter(g: &mut Grid, x: i32, y: i32, label: &str, frac: f32, text: &str, width: i32, alarm: Alarm) {
    let bar_w = (width - 8 - 2 - text.chars().count() as i32 - 1).max(4);
    g.text(x, y, crate::i18n::t(label), MID, None, x + 8);
    let filled = ((frac.clamp(0.0, 1.0) * bar_w as f32).round()) as i32;
    let alert = match alarm {
        Alarm::High => frac > 0.9,
        Alarm::Low => frac < 0.15,
        Alarm::None => false,
    };
    let color = if alert { RED } else { FG };
    g.put(x + 8, y, '[', DIM);
    for i in 0..bar_w {
        let (ch, c) = if i < filled { ('=', color) } else { ('·', DIM) };
        g.put(x + 9 + i, y, ch, c);
    }
    g.put(x + 9 + bar_w, y, ']', DIM);
    g.text(x + 11 + bar_w, y, text, FG, None, x + width);
}

fn dashboard(g: &mut Grid, state: &Nan) {
    let Some(r) = crate::ui::open(g, 78, 31, 40, 16, "dashboard", LINE_C) else {
        return;
    };
    let st = &state.stats;
    let now = crate::clock::now();
    let (x0, right) = (r.x + 3, r.x + r.w - 3);

    // clock + identity
    let blink = now.timestamp_subsec_millis() < 500;
    let cw = crate::segclock::SMALL.draw(g, x0, r.y + 2, &now.format("%H:%M").to_string(), ACCENT, DIM, blink);
    let ix = x0 + cw + 3;
    g.text(ix, r.y + 2, &crate::i18n::date(&now.format("%A").to_string()), ACCENT, None, right);
    g.text(ix, r.y + 3, &crate::i18n::date(&now.format("%d %B %Y").to_string()), FG, None, right);
    g.text(ix, r.y + 4, &crate::i18n::tf("up {}", &[&uptime(st.uptime_s)]), MID, None, right);
    g.text(ix, r.y + 5, &st.user_host, MID, None, right);
    g.text(ix, r.y + 6, &format!("linux {}", st.kernel), MID, None, right);

    // meters
    let mw = r.w - 6;
    let mut y = r.y + 2 + crate::segclock::SMALL.height() + 1;
    let temp = st.temp_c.map(|t| format!("  {t:.0}C")).unwrap_or_default();
    meter(g, x0, y, "cpu", st.cpu, &format!("{:>3.0}%{temp}", st.cpu * 100.0), mw, Alarm::High);
    y += 1;
    let frac = |a: u64, b: u64| if b == 0 { 0.0 } else { a as f32 / b as f32 };
    meter(g, x0, y, "mem", frac(st.mem_used, st.mem_total), &format!("{}/{}", human(st.mem_used), human(st.mem_total)), mw, Alarm::High);
    y += 1;
    meter(g, x0, y, "swap", frac(st.swap_used, st.swap_total), &format!("{}/{}", human(st.swap_used), human(st.swap_total)), mw, Alarm::High);
    y += 1;
    meter(g, x0, y, "disk /", frac(st.disk_used, st.disk_total), &format!("{}/{}", human(st.disk_used), human(st.disk_total)), mw, Alarm::High);
    y += 1;
    if let Some((cap, status)) = &st.battery {
        meter(g, x0, y, "battery", *cap as f32 / 100.0, &format!("{cap}% {status}"), mw, Alarm::Low);
        y += 1;
    }
    if let Some(b) = st.brightness {
        meter(g, x0, y, "light", b as f32 / 100.0, &format!("{b}%"), mw, Alarm::None);
        y += 1;
    }
    if let Some((iface, q)) = &st.wifi {
        meter(g, x0, y, "wifi", *q as f32 / 100.0, &format!("{q}% {iface}"), mw, Alarm::None);
        y += 1;
    }
    g.text(x0, y, &crate::i18n::tf("load {}", &[&st.load.to_string()]), MID, None, right);
    y += 2;

    // quick toggles: a click or 1-5
    let mut hits = state.dash_hits.borrow_mut();
    hits.clear();
    let mut tx = x0;
    for (i, (label, on)) in state.quick_toggles().iter().enumerate() {
        let text = format!("{} {}", if *on { "[x]" } else { "[ ]" }, crate::i18n::t(label));
        let w = text.chars().count() as i32;
        if tx + w > right {
            break;
        }
        g.text(tx, y, &text, if *on { ACCENT } else { MID }, None, right);
        hits.push((CellRect::new(tx, y, w, 1), i));
        tx += w + 2;
    }
    y += 2;

    // calendar | workspaces
    let split = x0 + 24;
    for cy in y..r.y + r.h - 1 {
        g.put(split - 2, cy, '│', DIM);
    }
    calendar(g, x0, y, now.date_naive());
    g.text(split, y, crate::i18n::t("workspaces"), ACCENT, None, right);
    let mut wy = y + 1;
    for i in 0..WORKSPACES {
        if wy >= r.y + r.h - 1 {
            break;
        }
        let ws = &state.workspaces[i];
        if ws.windows.is_empty() {
            continue;
        }
        let names: Vec<String> = ws.windows.iter().map(window_title).collect();
        let shown = state.screens.iter().any(|s| s.workspace == i);
        let x = g.text(split, wy, &format!("{} ", i + 1), if shown { ACCENT } else { MID }, None, right);
        g.text(x, wy, &names.join(", "), FG, None, right);
        wy += 1;
    }
    if wy == y + 1 {
        g.text(split, wy, crate::i18n::t("no windows"), MID, None, right);
    }
    // what window rules match against
    if let Some(w) = state.ws().focused() {
        let app = crate::state::window_app_id(w);
        if wy + 2 < r.y + r.h - 1 {
            let x = g.text(split, wy + 1, crate::i18n::t("app_id "), MID, None, right);
            g.text(x, wy + 1, if app.is_empty() { "-" } else { &app }, FG, None, right);
        }
    }
    crate::ui::hint(g, r, " 1-5 or a click: toggles   esc close ");
}

fn calendar(g: &mut Grid, x: i32, y: i32, today: NaiveDate) {
    if let Some(first) = today.with_day(1) {
        month(g, x, y, first, today, false);
    }
}

/// One month, Monday first. With `weeks`, ISO week numbers in a left column.
fn month(g: &mut Grid, x: i32, y: i32, first: NaiveDate, today: NaiveDate, weeks: bool) {
    let x0 = x;
    let x = if weeks { x + 3 } else { x };
    let title = crate::i18n::date(&crate::i18n::date(&first.format("%B %Y").to_string()));
    let tx = x + (20 - title.chars().count() as i32) / 2;
    g.text(tx, y, &title, if first.month() == today.month() && first.year() == today.year() { ACCENT } else { FG }, None, x + 21);
    g.text(x, y + 1, crate::i18n::t("Mo Tu We Th Fr "), MID, None, x + 21);
    g.text(x + 15, y + 1, crate::i18n::t("Sa Su"), DIM, None, x + 21);
    if weeks {
        g.text(x0, y + 1, crate::i18n::t("wk"), DIM, None, x0 + 2);
    }
    let next = if first.month() == 12 {
        NaiveDate::from_ymd_opt(first.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(first.year(), first.month() + 1, 1)
    };
    let days = next.map(|n| (n - first).num_days()).unwrap_or(30) as u32;
    let offset = first.weekday().num_days_from_monday();
    for d in 1..=days {
        let slot = offset + d - 1;
        let (cx, cy) = (x + (slot % 7) as i32 * 3, y + 2 + (slot / 7) as i32);
        let label = format!("{d:>2}");
        let date = first.with_day(d).unwrap_or(first);
        if weeks && (slot.is_multiple_of(7) || d == 1) {
            g.text(x0, cy, &format!("{:>2}", date.iso_week().week()), DIM, None, x0 + 2);
        }
        if date == today {
            g.text(cx, cy, &label, BG, Some(ACCENT), x + 21);
        } else if slot % 7 >= 5 {
            g.text(cx, cy, &label, MID, None, x + 21);
        } else {
            g.text(cx, cy, &label, FG, None, x + 21);
        }
    }
}

/// Event colours, picked by a hash of the title so an event keeps its colour.
const EV_COLORS: [Rgb; 6] = [W_BLUE, crate::desktop::GREEN, W_ORANGE, RED, W_PURPLE, W_YELLOW];

fn ev_color(e: &crate::calendar::Event) -> Rgb {
    if e.title.starts_with("holiday:") {
        return RED;
    }
    let h = e.title.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    EV_COLORS[h as usize % EV_COLORS.len()]
}

/// The day's passage, in the calendar: title, quote, source, then the
/// text, scrolled by `scroll` lines.
fn daily_column(g: &mut Grid, r: CellRect, e: &crate::daily::Entry, scroll: usize) {
    for yy in r.y + 2..r.y + r.h {
        g.put(r.x - 1, yy, '│', W_LINE);
    }
    let (x, end) = (r.x + 1, r.x + r.w);
    let tw = (r.w - 1).max(10) as usize;
    g.text(x, r.y, crate::i18n::t("daily passage"), W_DIM, None, end);
    let mut lines: Vec<(String, Rgb)> = Vec::new();
    for l in crate::daily::wrap(&e.title, tw) {
        lines.push((l, W_ORANGE));
    }
    lines.push((String::new(), W_DIM));
    for l in crate::daily::wrap(&e.quote, tw) {
        lines.push((l, W_TEXT));
    }
    if !e.source.is_empty() {
        for l in crate::daily::wrap(&format!("— {}", e.source), tw) {
            lines.push((format!("{l:>tw$}"), W_GRAY));
        }
    }
    for p in &e.body {
        lines.push((String::new(), W_DIM));
        for l in crate::daily::wrap(p, tw) {
            lines.push((l, W_DIM));
        }
    }
    let room = (r.h - 3).max(1) as usize;
    let first = scroll.min(lines.len().saturating_sub(room));
    for (k, (l, col)) in lines.iter().skip(first).take(room).enumerate() {
        g.text(x, r.y + 2 + k as i32, l, *col, None, end);
    }
    // where we are, and how to go on
    let more = first + room < lines.len();
    let hint = if more { crate::i18n::t("space / wheel: more") } else { "" };
    g.text(x, r.y + r.h - 1, hint, W_GRAY, None, end);
    if lines.len() > room {
        let pct = format!("{}%", ((first + room).min(lines.len()) * 100 / lines.len()));
        g.text(end - pct.len() as i32, r.y, &pct, W_GRAY, None, end);
    }
}

/// mod+c: month grid with event dots, selected day and an agenda (after "calendar-month").
fn calendar_panel(g: &mut Grid, c: &crate::calendar::Calendar) {
    let today = crate::clock::now().date_naive();
    let first = c.first();
    let start = first.weekday().num_days_from_monday() as i32;
    let days = {
        let m0 = first.year() * 12 + first.month0() as i32 + 1;
        let next = NaiveDate::from_ymd_opt(m0.div_euclid(12), m0.rem_euclid(12) as u32 + 1, 1);
        next.map(|n| (n - first).num_days() as i32).unwrap_or(30)
    };
    let weeks = (start + days + 6) / 7;
    // narrow screens get slimmer day cells and a shorter agenda
    let cw = if g.cols >= 86 { 7 } else { 5 };
    let (ch, gx, gy) = (3, 1, 4);
    let w = (gx + 7 * cw + 3 + 30).min(g.cols - 2);
    let h = gy + weeks * ch + 3;
    if w < gx + 7 * cw + 3 + 14 || g.rows < h + 2 {
        return;
    }
    // the selected day's passage in a third column, when there is room
    let passage = crate::daily::entry(c.sel.month(), c.sel.day()).filter(|_| g.cols - 2 >= w + 40);
    let read_w = if passage.is_some() { (g.cols - 2 - w).min(56) } else { 0 };
    let base_w = w;
    let w = w + read_w;
    let r = CellRect::new((g.cols - w) / 2, (g.rows - h) / 2, w, h);
    g.fill(r, ' ', W_TEXT, BG);
    g.frame(r, Line::Single, W_GRAY);
    let (ox, oy, right) = (r.x, r.y, r.x + base_w - 2);
    if let Some(e) = passage {
        daily_column(g, CellRect::new(ox + base_w, oy + 1, read_w - 2, h - 2), e, c.read_offset());
    }
    let x = g.text(ox + 2, oy + 1, &first.format("%B %Y").to_string(), W_TEXT, None, right);
    g.text(x + 2, oy + 1, "<  >", W_DIM, None, right);
    g.text(ox + gx + 7 * cw - 9, oy + 1, &crate::i18n::tf("week {}", &[&c.sel.iso_week().week().to_string()]), W_BLUE, None, right);
    for cx in ox + 1..ox + w - 1 {
        g.put(cx, oy + 2, '─', W_LINE);
    }
    for (i, d) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].iter().enumerate() {
        let d = crate::i18n::t(d);
        let d: String = if cw >= 7 { d.to_string() } else { d.chars().take(2).collect() };
        g.text(ox + gx + i as i32 * cw + 2, oy + 3, &d, if i > 4 { W_GRAY } else { W_DIM }, None, right);
    }
    // grid lines
    for row in 0..=weeks {
        for xx in 0..=7 * cw {
            let c = if xx % cw == 0 { '┼' } else { '─' };
            g.put(ox + gx + xx, oy + gy + row * ch, c, W_LINE);
        }
    }
    for row in 0..weeks {
        for col in 0..=7 {
            for k in 1..ch {
                g.put(ox + gx + col * cw, oy + gy + row * ch + k, '│', W_LINE);
            }
        }
    }
    let pos = |d: i32| {
        let i = d - 1 + start;
        (ox + gx + (i % 7) * cw, oy + gy + (i / 7) * ch)
    };
    for d in 1..=days {
        let (x, y) = pos(d);
        let date = first.with_day(d as u32).unwrap_or(first);
        let weekend = (d - 1 + start) % 7 > 4;
        let is_today = date == today;
        let is_sel = date == c.sel;
        if is_today {
            g.put(x + 1, y + 1, '*', W_ORANGE);
        }
        let col = if is_today { W_ORANGE } else if is_sel { W_TEXT } else if weekend { W_GRAY } else { W_DIM };
        let nx = if cw >= 7 { x + 2 } else { x + 1 };
        g.text(nx + if d < 10 { 1 } else { 0 }, y + 1, &d.to_string(), col, None, right);
        let step = if cw >= 7 { 2 } else { 1 };
        for (j, e) in c.on(date).iter().take(3).enumerate() {
            g.put(nx + j as i32 * step, y + 2, 'o', ev_color(e));
        }
    }
    // selection box, heavy lines
    if c.sel.year() == first.year() && c.sel.month() == first.month() {
        let (sx, sy) = pos(c.sel.day() as i32);
        g.frame(CellRect::new(sx, sy, cw + 1, ch + 1), Line::Single, W_BLUE);
    }

    // agenda
    let ax = ox + gx + 7 * cw + 3;
    for yy in oy + 3..oy + h - 1 {
        g.put(ax - 2, yy, '│', W_LINE);
    }
    g.text(ax, oy + 4, &crate::i18n::date(&c.sel.format("%a %d %B").to_string()), W_TEXT, None, right);
    let delta = (c.sel - today).num_days();
    let (rel, rc) = match delta {
        0 => (crate::i18n::t("Today").to_string(), W_ORANGE),
        1 => (crate::i18n::t("Tomorrow").to_string(), W_DIM),
        -1 => (crate::i18n::t("Yesterday").to_string(), W_DIM),
        n if n < 0 => (crate::i18n::tf("{} days ago", &[&(-n).to_string()]), W_DIM),
        n => (crate::i18n::tf("in {} days", &[&n.to_string()]), W_DIM),
    };
    g.text(ax, oy + 5, &rel, rc, None, right);
    let evs = c.on(c.sel);
    let mut y = oy + 7;
    if evs.is_empty() && c.input.is_none() && !c.reminders.iter().any(|r| r.on(c.sel).is_some()) {
        g.text(ax, y, crate::i18n::t("No events"), W_GRAY, None, right);
    }
    for e in &evs {
        if y + 1 >= oy + h - 4 {
            break;
        }
        let col = ev_color(e);
        g.put(ax, y, '│', col);
        g.put(ax, y + 1, '│', col);
        let holiday = e.title.starts_with("holiday: ");
        let (title, lead) = crate::reminders::mark(e.title.trim_start_matches("holiday: "));
        g.text(ax + 2, y, if holiday { crate::i18n::t(title) } else { title }, W_TEXT, None, right);
        let when = match (&e.time, e.title.starts_with("holiday:")) {
            (_, true) => crate::i18n::t("Public holiday"),
            (Some(t), _) => t.as_str(),
            (None, _) => crate::i18n::t("All day"),
        };
        let x = g.text(ax + 2, y + 1, when, W_DIM, None, right);
        // its reminder: !30m at the end of the title
        if let Some(m) = lead {
            let ahead = if m == 0 { crate::i18n::t("at the time").to_string() } else if m % 60 == 0 { crate::i18n::tf("{} h before", &[&(m / 60).to_string()]) } else { crate::i18n::tf("{} min before", &[&m.to_string()]) };
            g.text(x + 2, y + 1, &format!("⏰ {ahead}"), W_ORANGE, None, right);
        }
        y += 3;
    }
    // the reminder list's reminders on this day
    let mut rems: Vec<(chrono::NaiveTime, &str)> = c.reminders.iter().filter_map(|r| r.on(c.sel).map(|t| (t, r.title.as_str()))).collect();
    rems.sort();
    for (t, title) in rems {
        if y >= oy + h - 4 {
            break;
        }
        let x = g.text(ax, y, "⏰ ", W_ORANGE, None, right);
        let x = g.text(x, y, &t.format("%H:%M").to_string(), W_DIM, None, right);
        g.text(x + 1, y, title, W_TEXT, None, right);
        y += 1;
    }
    if let Some(text) = &c.input {
        let iy = oy + h - 5;
        g.text(ax, iy, crate::i18n::t("new event  [HH:MM] title"), W_DIM, None, right);
        let end = g.text(ax, iy + 1, &format!("> {text}"), W_TEXT, None, right);
        g.put_bg(end, iy + 1, ' ', BG, W_BLUE);
        g.text(ax, iy + 2, crate::i18n::t("enter save  esc cancel"), W_GRAY, None, right);
    } else {
        g.text(ax, oy + h - 3, crate::i18n::t("+ New event (n)"), W_BLUE, None, right);
    }
    crate::ui::hint(g, CellRect::new(ox, oy, right - ox + 3, h), "arrows day  </> month  t today  n new  x delete  esc close");
}

// ── volume / brightness OSD ──

const OSD_MS: u128 = 1500;

fn osd(g: &mut Grid, state: &Nan) {
    let Some(o) = state.osd.lock().unwrap().clone() else { return };
    if o.at.elapsed().as_millis() > OSD_MS {
        return;
    }
    let w = 44.min(g.cols - 4);
    if w < 20 {
        return;
    }
    let r = CellRect::new((g.cols - w) / 2, g.rows - 6, w, 3);
    let color = if o.muted { RED } else { FG };
    g.fill(r, ' ', FG, BG);
    g.frame(r, Line::Single, color);
    let title = if o.muted { crate::i18n::tf(" {} muted ", &[crate::i18n::t(&o.label)]) } else { format!(" {} ", crate::i18n::t(&o.label)) };
    g.text(r.x + 2, r.y, &title, ACCENT, None, r.x + w - 2);
    let right = r.x + w - 2;
    match o.value {
        Some(v) => {
            let num = format!(" {v:>3}%");
            let bar_w = (w - 4 - num.len() as i32).max(1);
            let filled = ((v.min(100) as i32 * bar_w) + 50) / 100;
            for i in 0..bar_w {
                let (c, col) = if i < filled { ('=', color) } else { ('·', DIM) };
                g.put(r.x + 2 + i, r.y + 1, c, col);
            }
            g.text(r.x + 2 + bar_w, r.y + 1, &num, color, None, right + 1);
        }
        None => {
            g.text(r.x + 2, r.y + 1, &o.label, FG, None, right);
        }
    }
}

// ── lock screen ──

fn lock_screen(state: &Nan, cols: i32, rows: i32) -> Grid {
    let mut g = Grid::new(cols, rows, BG);
    let Some(l) = &state.lock else { return g };
    let now = crate::clock::now();
    let shake = match &l.error {
        Some((_, t)) if t.elapsed().as_millis() < 480 => [2, -2, 2, -1, 1, 0][(t.elapsed().as_millis() / 80) as usize % 6],
        _ => 0,
    };
    let failed = l.error.is_some();
    let tone = if failed { RED } else { FG };

    let clock = now.format("%H:%M").to_string();
    let cw = 7 * clock.chars().count() as i32 - 1;
    let top = (rows / 2 - 9).max(1);
    big_clock(&mut g, (cols - cw) / 2, top, &clock, tone);
    let date = crate::i18n::date(&now.format("%A  %d %B %Y").to_string()).to_lowercase();
    g.text((cols - date.chars().count() as i32) / 2, top + 6, &date, MID, None, cols);

    let user = std::env::var("USER").unwrap_or_default();
    let w = 40.min(cols - 4);
    let r = CellRect::new((cols - w) / 2 + shake, top + 9, w, 5);
    g.frame(r, Line::Single, tone);
    g.text(r.x + 2, r.y, &crate::i18n::tf(" locked - {} ", &[&user.to_string()]), ACCENT, None, r.x + w - 2);
    let field_x = g.text(r.x + 2, r.y + 2, crate::i18n::t("password "), FG, None, r.x + w - 2);
    let dots: String = "*".repeat(l.input.chars().count().min((r.x + w - 4 - field_x).max(0) as usize));
    let end = g.text(field_x, r.y + 2, &dots, ACCENT, None, r.x + w - 2);
    if !l.busy && (state.start_time.elapsed().as_millis() / 500).is_multiple_of(2) {
        g.put_bg(end, r.y + 2, ' ', BG, ACCENT);
    }
    // caps lock, or else the keyboard layout, at the right of the field: the
    // two usual reasons a right password fails
    let caps = state.seat.get_keyboard().is_some_and(|k| k.modifier_state().caps_lock);
    let tag = if caps { Some((crate::i18n::t(" CAPS LOCK ").to_string(), BG, Some(RED))) } else { state.layout_label().or_else(|| state.config.xkb_layout.split(',').next().map(str::trim).filter(|l| !l.is_empty()).map(String::from)).map(|l| (format!(" {l} "), MID, None)) };
    if let Some((tag, fg, bg)) = tag {
        let tx = r.x + w - 2 - tag.chars().count() as i32;
        if tx > end + 1 {
            g.text(tx, r.y + 2, &tag, fg, bg, r.x + w - 1);
        }
    }

    let (msg, col) = if l.busy {
        (crate::i18n::t("checking...").to_string(), MID)
    } else if let Some((e, _)) = &l.error {
        let n = l.fails;
        (crate::i18n::tf("{} - {} failed", &[&e.to_lowercase(), &n.to_string()]), RED)
    } else {
        use crate::fingerprint::State;
        match l.finger.as_ref().map(|f| f.state()) {
            Some(State::Ready) => (crate::i18n::t("type your password, or touch the fingerprint reader").to_string(), DIM),
            Some(State::Retry(why)) => (why, crate::desktop::ORANGE),
            Some(State::Failed(why)) => (crate::i18n::tf("fingerprint: {} - type your password", &[&why]), DIM),
            _ => (crate::i18n::t("type your password, enter to unlock").to_string(), DIM),
        }
    };
    g.text((cols - msg.chars().count() as i32) / 2 + shake, r.y + 6, &msg, col, None, cols);

    // what plays, and how to steer it without unlocking
    let playing = state.mpris.lock().unwrap().current().map(|p| (p.playing, p.line()));
    if let Some((on, line)) = playing {
        let y = r.y + 9;
        let icon = if on { "▶ " } else { "❚❚ " };
        let max = (cols - 8).max(10) as usize;
        let line: String = line.chars().take(max).collect();
        let w = (icon.chars().count() + line.chars().count()) as i32;
        let x = g.text((cols - w) / 2, y, icon, ACCENT, None, cols);
        g.text(x, y, &line, FG, None, cols);
        let keys = crate::i18n::t("ctrl+space play/pause   ctrl+← →  previous/next");
        g.text((cols - keys.chars().count() as i32) / 2, y + 1, keys, DIM, None, cols);
    }
    // notifications that came while locked: how many, never what
    let unread = state.history.iter().filter(|n| n.created >= l.since && n.value.is_none()).count();
    if unread > 0 {
        let msg = if unread == 1 { crate::i18n::t("1 new notification").to_string() } else { crate::i18n::tf("{} new notifications", &[&unread.to_string()]) };
        g.text(2, rows - 2, &format!("● {msg}"), ACCENT, None, cols / 2);
    }
    let since = l.since.elapsed().as_secs();
    let info = crate::i18n::tf("locked {}m ago", &[&(since / 60).to_string()]);
    g.text(cols - info.len() as i32 - 2, rows - 2, &info, DIM, None, cols);
    g
}

// ── on-screen keyboard ──

fn osk(g: &mut Grid, o: &crate::osk::Osk) {
    use crate::osk::{Kind, HEIGHT, ROWS};
    const KEY: Rgb = [34, 40, 36];
    let r = CellRect::new(0, g.rows - HEIGHT, g.cols, HEIGHT);
    g.fill(r, ' ', FG, BG);
    g.frame(r, Line::Single, LINE_C);
    let mut hits = o.hits.borrow_mut();
    hits.clear();
    let inner = (r.w - 4) as f64;
    for (ri, row) in ROWS.iter().enumerate() {
        let y = r.y + 1 + ri as i32 * 2;
        let mut acc = 0;
        for (i, key) in row.iter().enumerate() {
            let x0 = r.x + 2 + (acc as f64 * inner / 60.0).round() as i32;
            acc += key.w;
            let x1 = r.x + 2 + (acc as f64 * inner / 60.0).round() as i32 - 1;
            let w = (x1 - x0).max(1);
            let on = match key.kind {
                Kind::Shift => o.shift || o.caps,
                Kind::Ctrl => o.ctrl,
                Kind::Alt => o.alt,
                _ => false,
            };
            let bg = if on { ACCENT } else { KEY };
            let fg = if on { BG } else { FG };
            g.fill(CellRect::new(x0, y, w, 1), ' ', fg, bg);
            // the lower half row gives the key some depth and a gap below
            for x in x0..x0 + w {
                g.put_bg(x, y + 1, '▀', bg, BG);
            }
            // only words are translated: a letter is what the key types ("h" is not the hour)
            let label = match (key.kind == Kind::Shift && o.caps, o.label(key)) {
                (true, _) => crate::i18n::t("caps").to_string(),
                (false, l) if l.chars().count() > 1 => crate::i18n::t(&l).to_string(),
                (false, l) => l,
            };
            let lw = label.chars().count() as i32;
            g.text(x0 + ((w - lw) / 2).max(0), y, &label, fg, Some(bg), x0 + w);
            hits.push((CellRect::new(x0, y, w, 2), ri, i));
        }
    }
    // a held letter's accented forms, in a strip over its key
    let mut strip_hits = o.strip_hits.borrow_mut();
    strip_hits.clear();
    if let Some(st) = o.strip.as_ref() {
        let Some(key) = hits.iter().find(|h| h.1 == st.row && h.2 == st.i).map(|h| h.0) else { return };
        const CELL: i32 = 4;
        let w = st.forms.len() as i32 * CELL + 2;
        let x = key.x.min(g.cols - w).max(0);
        let y = (key.y - 3).max(0);
        let frame = CellRect::new(x, y, w, 3);
        g.fill(frame, ' ', FG, BG);
        g.frame(frame, Line::Single, ACCENT);
        for (n, form) in st.forms.iter().enumerate() {
            let cx = x + 1 + n as i32 * CELL;
            g.fill(CellRect::new(cx, y + 1, CELL - 1, 1), ' ', BG, ACCENT);
            g.text(cx + 1, y + 1, form, BG, Some(ACCENT), cx + CELL - 1);
            strip_hits.push((CellRect::new(cx, y, CELL, 3), n));
        }
    }
}

// ── floating window frames ──

/// Drawn above all windows; each float clears its interior so frames of
/// floats below do not cut through it.
fn float_frames(g: &mut Grid, state: &Nan, si: usize) {
    let s = &state.screens[si];
    for t in s.tiles.iter().rev().filter(|t| t.floating) {
        let f = t.frame;
        g.clear(f.inner());
        let (line, color) = if t.focused { (Line::Single, ACCENT) } else { (Line::Single, MID) };
        g.fill(CellRect::new(f.x, f.y, f.w, 1), ' ', BG, BG);
        g.frame(f, line, color);
        for y in f.y + 1..f.y + f.h - 1 {
            g.put_bg(f.x, y, g.at(f.x, y), color, BG);
            g.put_bg(f.x + f.w - 1, y, g.at(f.x + f.w - 1, y), color, BG);
        }
        g.put_bg(f.x, f.y + f.h - 1, g.at(f.x, f.y + f.h - 1), color, BG);
        let title = window_title(&t.window);
        let title = if title.is_empty() { "untitled".to_string() } else { title };
        g.text(f.x + 2, f.y, &format!(" {title} "), if t.focused { ACCENT } else { FG }, None, f.x + f.w - 6);
        // pinned windows show it in the corner
        let corner = if state.sticky.contains(&t.window) { " pin " } else { " ~ " };
        g.text(f.x + f.w - 1 - corner.chars().count() as i32, f.y, corner, if corner == " ~ " { MID } else { ACCENT }, None, f.x + f.w - 1);
    }
}

// ── weather (layout after ascii-magic-art "weather-city-widget", MIT) ──

const ORANGE_C: Rgb = crate::desktop::ORANGE;
const DIM_TEXT: Rgb = crate::desktop::SUBTLE;
const W_TEXT: Rgb = crate::desktop::TEXT;
const W_DIM: Rgb = crate::desktop::SUBTLE;
const W_BLUE: Rgb = crate::desktop::BLUE;
const W_ORANGE: Rgb = crate::desktop::ORANGE;
const W_GRAY: Rgb = crate::desktop::FAINT;
const W_LINE: Rgb = crate::desktop::LINE;
const W_YELLOW: Rgb = crate::desktop::YELLOW;
const W_ICE: Rgb = crate::desktop::ICE;
const W_PURPLE: Rgb = crate::desktop::PURPLE;

fn temp_color(t: f64) -> Rgb {
    if t >= 25.0 {
        W_ORANGE
    } else if t <= 0.0 {
        W_ICE
    } else {
        W_TEXT
    }
}

fn sky_icon(g: &mut Grid, x: i32, y: i32, sky: crate::weather::Sky, day: bool, t: f32) {
    use crate::weather::Sky;
    if sky == Sky::Sun {
        if day {
            let rows = ["  \\  |  /  ", "   .---.   ", "-- (   ) --", "   '---'   ", "  /  |  \\  "];
            for (i, r) in rows.iter().enumerate() {
                g.text(x, y + i as i32, r, if i % 4 == 0 || i == 2 { W_ORANGE } else { W_YELLOW }, None, x + 12);
            }
            if (t * 2.0) as i32 % 2 == 1 {
                g.put(x + 1, y + 2, ' ', W_ORANGE);
                g.put(x + 9, y + 2, ' ', W_ORANGE);
            }
        } else {
            let rows = ["    .--.  ", "   /  .'  ", "  |  (    ", "   \\  '.  ", "    '--'  "];
            for (i, r) in rows.iter().enumerate() {
                g.text(x, y + i as i32, r, W_ICE, None, x + 12);
            }
            // twinkling stars
            for (k, (sx, sy)) in [(9, 0), (1, 1), (10, 3)].iter().enumerate() {
                let on = ((t * 1.5) as i32 + k as i32) % 3 != 0;
                g.put(x + sx, y + sy, if on { '*' } else { '.' }, W_DIM);
            }
        }
        return;
    }
    let dx = ((t * 0.8).sin() * 1.5).round() as i32;
    if sky == Sky::Cloud && day {
        g.text(x + 7, y, "\\ | /", W_YELLOW, None, x + 13);
        g.text(x + 8, y + 1, ".-.", W_YELLOW, None, x + 13);
    }
    let cloud = if sky == Sky::Storm { W_GRAY } else { W_TEXT };
    g.text(x + 1 + dx, y + 1, "  .--.", cloud, None, x + 13);
    g.text(x + 1 + dx, y + 2, ".(    ).", cloud, None, x + 13);
    g.text(x + 1 + dx, y + 3, "(___.__)_)", if sky == Sky::Storm { W_GRAY } else { W_DIM }, None, x + 13);
    match sky {
        Sky::Rain | Sky::Snow => {
            for i in 0..4 {
                let yy = y + 4 + ((t * 6.0 + i as f32 * 1.7) % 2.0) as i32;
                let (c, col) = if sky == Sky::Rain { ('/', W_BLUE) } else { ('*', W_TEXT) };
                g.put(x + 2 + i * 2 + dx, yy, c, col);
            }
        }
        Sky::Fog => {
            let s = (t * 2.0) as i32 % 2;
            g.text(x + s, y + 4, "- - - - - -", W_DIM, None, x + 13);
        }
        Sky::Storm
            if (t * 3.0) as i32 % 4 != 0 => {
                g.text(x + 4 + dx, y + 4, "/_", W_YELLOW, None, x + 13);
                g.text(x + 5 + dx, y + 5, "/", W_YELLOW, None, x + 13);
            }
        _ => {}
    }
}

fn weather_panel(g: &mut Grid, state: &Nan) {
    let (w, h) = (66, 22);
    if g.cols < w + 2 || g.rows < h + 2 {
        return;
    }
    let r = CellRect::new((g.cols - w) / 2, (g.rows - h) / 2, w, h);
    g.fill(r, ' ', W_TEXT, BG);
    g.frame(r, Line::Single, W_GRAY);
    g.text(r.x + 2, r.y, crate::i18n::t(" Weather "), W_TEXT, None, r.x + w);
    let clock = crate::i18n::tf(" {} local ", &[&crate::clock::now().format("%H:%M").to_string()]);
    g.text(r.x + w - 14, r.y, &clock, W_DIM, None, r.x + w - 1);
    let (x0, y0, right) = (r.x + 3, r.y, r.x + w - 2);

    let st = state.weather.lock().unwrap();
    let Some(d) = &st.data else {
        let msg = match (&st.error, st.busy) {
            (_, true) => crate::i18n::t("fetching weather...").to_string(),
            (Some(e), _) => crate::i18n::tf("no weather: {}", &[&e.to_string()]),
            _ => crate::i18n::t("waiting for data...").to_string(),
        };
        g.text(r.x + (w - msg.chars().count() as i32) / 2, r.y + h / 2, &msg, W_DIM, None, right);
        return;
    };
    let t = state.start_time.elapsed().as_secs_f32();
    let sky = crate::weather::Sky::from_code(d.code);

    let x = g.text(x0, y0 + 2, &d.city, W_TEXT, None, right);
    g.text(x + 1, y0 + 2, &format!("· {}", d.country), W_DIM, None, right);
    sky_icon(g, x0, y0 + 4, sky, d.is_day, t);

    let tc = temp_color(d.temp);
    let tx = x0 + 15;
    let deg = d.temp.round() as i64;
    let bw = big_clock(g, tx, y0 + 4, &deg.to_string(), tc);
    g.text(tx + bw, y0 + 4, "°C", tc, None, right);
    g.text(tx, y0 + 10, crate::weather::describe(d.code), W_TEXT, None, right);
    g.text(tx, y0 + 11, &format!("H {:.0}°  L {:.0}°", d.hi, d.lo), W_DIM, None, right);

    let rx = r.x + w - 21;
    for (i, (k, v)) in [
        ("Humidity", format!("{:.0}%", d.humidity)),
        ("Wind", format!("{:.0} km/h", d.wind)),
        ("UV", format!("{:.0}", d.uv)),
        ("Feels", format!("{:.0}°", d.feels)),
    ]
    .iter()
    .enumerate()
    {
        g.text(rx, y0 + 4 + i as i32, &format!("{:<10}{v}", crate::i18n::t(k)), W_DIM, None, right);
    }

    // hourly
    for cx in r.x + 1..r.x + w - 1 {
        g.put(cx, y0 + 13, '─', W_LINE);
        g.put(cx, y0 + 16, '─', W_LINE);
    }
    let (mn, mx): (f64, f64) = d.hourly.iter().fold((f64::MAX, f64::MIN), |(a, b), h| (a.min(h.1), b.max(h.1)));
    for (i, (hour, temp, _)) in d.hourly.iter().enumerate() {
        let x = x0 + i as i32 * 8;
        g.text(x, y0 + 14, &format!("{hour:02}:00"), W_GRAY, None, right);
        // warmest hours brightest
        let warm = if mx - mn < 0.5 { 0.5 } else { (temp - mn) / (mx - mn) };
        let col = if *temp >= 25.0 { W_ORANGE } else if *temp <= 0.0 { W_ICE } else if warm > 0.66 { W_TEXT } else { W_DIM };
        g.text(x + 1, y0 + 15, &format!("{temp:.0}°"), col, None, right);
    }
    // five days
    for (i, (day, code, hi, lo)) in d.daily.iter().enumerate() {
        let x = x0 + i as i32 * 12;
        let s = crate::weather::Sky::from_code(*code);
        let sc = match s {
            crate::weather::Sky::Sun => W_YELLOW,
            crate::weather::Sky::Rain => W_BLUE,
            crate::weather::Sky::Snow => W_ICE,
            crate::weather::Sky::Storm => W_PURPLE,
            _ => W_DIM,
        };
        let nx = g.text(x, y0 + 17, day, W_DIM, None, right);
        g.put(nx + 1, y0 + 17, s.mini(), sc);
        g.text(nx + 3, y0 + 17, &format!("{hi:.0}°"), W_TEXT, None, right);
        g.text(x, y0 + 19, &format!("{lo:.0}°"), W_GRAY, None, right);
        let bar = ((hi + 6.0) / 5.0).round().clamp(1.0, 8.0) as i32;
        let bc = if *hi > 25.0 { W_ORANGE } else if *hi < 3.0 { W_ICE } else { W_BLUE };
        for b in 0..bar {
            g.put(x + b, y0 + 18, '─', bc);
        }
    }
    let mins = d.fetched.elapsed().as_secs() / 60;
    let upd = if mins == 0 { crate::i18n::t("Updated just now").to_string() } else { crate::i18n::tf("Updated {} min ago", &[&mins.to_string()]) };
    g.text(x0, r.y + h - 2, &upd, W_GRAY, None, right);
    g.text(r.x + w - 17, r.y + h - 2, crate::i18n::t("open-meteo.com"), W_GRAY, None, right);
    crate::ui::hint(g, CellRect::new(r.x, r.y, w, h), "esc close");
}

// ── power menu ──

/// (label, hotkey, action)
pub const POWER_ITEMS: [(&str, char, &str); 8] = [
    ("keep awake", 'a', "caffeine"),
    ("night light", 'n', "night"),
    ("power mode", 'm', "profile"),
    ("lock screen", 'l', "lock"),
    ("log out", 'e', "logout"),
    ("suspend", 's', "suspend"),
    ("reboot", 'r', "reboot"),
    ("power off", 'p', "poweroff"),
];

fn power_menu(g: &mut Grid, sel: usize, state: &Nan) {
    let profile = state.profiles.lock().unwrap().active.clone();
    let Some(r) = crate::ui::open(g, 40, POWER_ITEMS.len() as i32 + 4, 24, 7, "power", RED) else {
        return;
    };
    for (i, (label, key, verb)) in POWER_ITEMS.iter().enumerate() {
        let y = r.y + 2 + i as i32;
        let danger = matches!(*verb, "reboot" | "poweroff");
        let onoff = |b: bool| crate::i18n::t(if b { "on" } else { "off" });
        let label = crate::i18n::t(label);
        let shown = match *verb {
            "caffeine" => format!("{label}: {}", onoff(state.caffeine)),
            "night" => format!("{label}: {}", onoff(state.gamma.night)),
            "profile" if !profile.is_empty() => format!("{label}: {profile}"),
            _ => label.to_string(),
        };
        let label = &shown;
        let color = if danger { RED } else { FG };
        if i == sel {
            g.fill(CellRect::new(r.x + 1, y, r.w - 2, 1), ' ', BG, color);
            g.text(r.x + 3, y, &format!("> {label}"), BG, Some(color), r.x + r.w - 6);
            g.text(r.x + r.w - 6, y, &format!("[{key}]"), BG, Some(color), r.x + r.w - 1);
        } else {
            g.text(r.x + 5, y, label, color, None, r.x + r.w - 6);
            g.text(r.x + r.w - 6, y, &format!("[{key}]"), MID, None, r.x + r.w - 1);
        }
    }
    crate::ui::hint(g, r, " enter pick  esc cancel ");
}

// ── key help (mod+F1) ──

fn help(g: &mut Grid, state: &Nan) {
    let m = state.config.modkey.label();
    // a key written "!ctrl+..." is pressed without the mod key
    let groups: [(&str, &[(&str, &str)]); 7] = [
        ("windows", &[
            ("enter", "terminal"), ("d", "launcher"), ("q", "close"), ("j / k", "focus"),
            ("arrows", "focus that way"), ("shift+arrows", "swap that way"),
            ("shift+j / k", "swap"), ("h / l", "master size"), ("shift+h / l", "window size"),
            ("space", "promote"), ("f", "float"), ("shift+f", "fullscreen"), ("t", "tabbed"),
            ("tab", "next layout"), (", / .", "fewer, more masters"),
            ("drag", "move / resize"), ("drag › window", "swap places"), ("m / shift+m", "minimize, restore"),
            ("u", "urgent window"),
        ]),
        ("workspaces", &[
            ("1..9", "view"), ("shift+1..9", "move window"), ("shift+s", "pin to all workspaces"), ("o", "next screen"), ("shift+o", "send to screen"),
            ("backspace", "previous workspace"), ("`", "scratchpad terminal"), ("!alt+tab", "switch windows"),
        ]),
        ("apps", &[
            ("e", "files"), ("s", "settings"), ("p", "displays"), ("g", "workspace overview"), ("!ctrl+shift+esc", "tasks"),
            ("shift+x", "color picker"), ("d  :name", "emoji"), ("shift+b", "night light"),
            ("- / = / 0", "font size"), ("!ctrl+print", "record screen"),
        ]),
        ("planner", &[
            ("c", "calendar"), ("r", "reminders"), ("shift+t", "kanban"), ("y", "sticky note"), ("z", "clocks"),
            ("shift+a / d", "side drawers"),
        ]),
        ("panels", &[
            ("a", "dashboard"), ("w", "weather"), ("i / b / v", "wifi, bluetooth, sound"),
            ("n", "dismiss toast"), ("shift+n", "notifications"),
            ("shift+v", "clipboard"), ("F1", "this help"),
        ]),
        ("session", &[
            ("esc", "lock"), ("shift+p", "power menu"), ("shift+c", "keep awake"), ("print", "screenshot"), ("!print", "screenshot area"), ("!shift+print", "screenshot window"),
            ("shift+space", "keyboard layout"), ("shift+r", "restart nande"), ("shift+e", "quit"),
        ]),
        ("accessibility", &[
            ("ctrl+= / -", "zoom"), ("ctrl+k", "on-screen keyboard"), ("ctrl+c", "color filter"),
            ("ctrl+i", "invert colors"), ("ctrl+r", "speak panels"), ("F6", "keys to bar, drawers"),
        ]),
    ];
    let label = |k: &str| match k.strip_prefix('!') {
        Some(raw) => raw.to_string(),
        None => format!("{m}+{k}"),
    };
    // the key column fits the longest key; three columns on a wide screen,
    // two otherwise, the groups shared out so the columns come out even
    let keyw = groups.iter().flat_map(|(_, ks)| ks.iter()).map(|(k, _)| label(k).chars().count() as i32).max().unwrap_or(10) + 2;
    let ncols: usize = if g.cols >= 170 { 3 } else { 2 };
    let heights: Vec<i32> = groups.iter().map(|(_, k)| k.len() as i32 + 2).collect();
    let total: i32 = heights.iter().sum();
    let target = (total + ncols as i32 - 1) / ncols as i32;
    let mut col_of = Vec::new();
    let (mut col, mut used) = (0usize, 0);
    for (i, h) in heights.iter().enumerate() {
        // start the next column when this group would pass the even share
        // (and there are columns left for the rest)
        if used > 0 && used + h > target + 2 && col + 1 < ncols && heights.len() - i >= ncols - col - 1 {
            col += 1;
            used = 0;
        }
        col_of.push(col);
        used += h;
    }
    let tallest = (0..ncols).map(|c| heights.iter().zip(&col_of).filter(|(_, k)| **k == c).map(|(h, _)| *h).sum::<i32>()).max().unwrap_or(0);
    let Some(r) = crate::ui::open(g, ncols as i32 * 58 + 6, tallest + 4, 50, 8, "keys", LINE_C) else {
        return;
    };
    let colw = (r.w - 6) / ncols as i32;
    let bottom = r.y + r.h - 2;
    let mut ys = vec![r.y + 2; ncols];
    for ((title, keys), c) in groups.iter().zip(&col_of) {
        let cx = r.x + 3 + *c as i32 * (colw + 1);
        let cy = &mut ys[*c];
        g.text(cx, *cy, crate::i18n::t(title), ACCENT, None, cx + colw);
        *cy += 1;
        for (k, what) in keys.iter() {
            if *cy >= bottom {
                break;
            }
            g.text(cx, *cy, &label(k), FG, None, cx + colw);
            g.text(cx + keyw, *cy, crate::i18n::t(what), MID, None, cx + colw);
            *cy += 1;
        }
        *cy += 1;
    }
    crate::ui::hint(g, r, " esc close ");
}

const LINE_C: Rgb = crate::desktop::LINE;

// ── wifi (mod+i), bluetooth (mod+b), sound (mod+v): one small panel each ──

fn net_panel(g: &mut Grid, state: &Nan, p: &crate::net::Panel) {
    use crate::desktop::{GREEN, ORANGE};
    let n = state.net.lock().unwrap();
    let title = ["wifi", "bluetooth", "sound"][p.section.min(2)];
    // grow with the list: 3..=10 rows
    let len = [n.aps.len(), n.bt.len(), n.audio.len()][p.section.min(2)];
    // smallest panel is 3 rows + 8 lines of chrome
    let Some(r) = crate::ui::open(g, 66, len.clamp(3, 10) as i32 + 8, 44, 11, title, LINE_C) else {
        return;
    };
    let (left, right) = (r.x + 3, r.x + r.w - 3);
    let rows = (r.h - 8).max(1) as usize;
    let first = |len: usize| crate::ui::scroll(len, rows, p.sel);
    let row_style = |g: &mut Grid, y: i32, selected: bool| -> Option<Rgb> {
        if selected {
            g.fill(CellRect::new(r.x + 1, y, r.w - 2, 1), ' ', BG, FG);
            Some(FG)
        } else {
            None
        }
    };
    let on_off = |g: &mut Grid, have: bool, on: bool, missing: &str| -> i32 {
        let (t, c) = match (have, on) {
            (false, _) => (missing, RED),
            (true, true) => (crate::i18n::t("on"), GREEN),
            (true, false) => (crate::i18n::t("off"), MID),
        };
        g.text(left, r.y + 2, t, c, None, right)
    };
    let scanning = |g: &mut Grid| {
        g.text(right - 10, r.y + 2, crate::i18n::t("scanning.."), MID, None, right + 1);
    };
    // header line (state + summary), a rule, then the list
    let y0 = r.y + 4;
    crate::ui::rule(g, r, r.y + 3);

    let hint = match p.section {
        0 => {
            let x = on_off(g, n.has_nm, n.wifi_on, "nmcli missing");
            if let Some(a) = n.active_ap() {
                g.text(x + 3, r.y + 2, &a.ssid, ACCENT, None, right - 11);
            }
            if n.wifi_scanning {
                scanning(g);
            }
            if n.wifi_on {
                let f = first(n.aps.len());
                for (i, a) in n.aps.iter().enumerate().skip(f).take(rows) {
                    let y = y0 + (i - f) as i32;
                    let selected = i == p.sel;
                    let bg = row_style(g, y, selected);
                    let on = |c: Rgb| if selected { BG } else { c };
                    if a.active {
                        g.text(left - 1, y, "*", on(ACCENT), bg, left);
                    }
                    g.text(left + 1, y, &a.ssid, on(if a.active { ACCENT } else { FG }), bg, right - 28);
                    let lvl = crate::net::level(a.signal);
                    for b in 0..4 {
                        let (ch, c) = if b < lvl { ('|', on(if a.signal < 30 { ORANGE } else { FG })) } else { ('·', on(DIM)) };
                        g.put_bg(right - 26 + b as i32, y, ch, c, bg.unwrap_or(BG));
                    }
                    g.text(right - 20, y, &format!("{:>3}%", a.signal), on(MID), bg, right + 1);
                    if a.secure {
                        g.text(right - 14, y, crate::i18n::t("lock"), on(MID), bg, right + 1);
                    }
                    if a.known {
                        g.text(right - 8, y, crate::i18n::t("saved"), on(MID), bg, right + 1);
                    }
                }
                if n.aps.is_empty() {
                    g.text(left + 1, y0, crate::i18n::t(if n.polled.is_some() { "no networks — r to scan" } else { "reading.." }), MID, None, right);
                }
            } else if n.has_nm {
                g.text(left + 1, y0, crate::i18n::t("wifi is off — space turns it on"), MID, None, right);
            }
            " enter join  d drop  x forget  r scan  space on/off "
        }
        1 => {
            let x = on_off(g, n.has_bt, n.bt_on, "bluetoothctl missing");
            let conn = n.bt_connected().count();
            if conn > 0 {
                g.text(x + 3, r.y + 2, &crate::i18n::tf("{} connected", &[&conn.to_string()]), FG, None, right - 11);
            }
            if n.bt_scanning {
                scanning(g);
            }
            if n.bt_on {
                let f = first(n.bt.len());
                for (i, d) in n.bt.iter().enumerate().skip(f).take(rows) {
                    let y = y0 + (i - f) as i32;
                    let selected = i == p.sel;
                    let bg = row_style(g, y, selected);
                    let on = |c: Rgb| if selected { BG } else { c };
                    if d.connected {
                        g.text(left - 1, y, "*", on(ACCENT), bg, left);
                    }
                    g.text(left + 1, y, &d.name, on(if d.connected { ACCENT } else { FG }), bg, right - 12);
                    let (what, c) = match (d.connected, d.paired) {
                        (true, _) => (crate::i18n::t("connected"), ACCENT),
                        (false, true) => (crate::i18n::t("paired"), MID),
                        (false, false) => (crate::i18n::t("new"), DIM),
                    };
                    g.text(right - 10, y, what, on(c), bg, right + 1);
                }
                if n.bt.is_empty() {
                    g.text(left + 1, y0, crate::i18n::t("no devices — r to search"), MID, None, right);
                }
            } else if n.has_bt {
                g.text(left + 1, y0, crate::i18n::t("bluetooth is off — space turns it on"), MID, None, right);
            }
            " enter connect/pair  d drop  x remove  r search  space on/off "
        }
        _ => {
            if let Some(o) = n.default_output() {
                let t = if o.mute { crate::i18n::t("muted").to_string() } else { format!("{}%", o.volume) };
                let x = g.text(left, r.y + 2, &t, if o.mute { ORANGE } else { GREEN }, None, right);
                g.text(x + 3, r.y + 2, &o.label(), FG, None, right);
            } else if n.polled.is_some() && !n.has_audio {
                g.text(left, r.y + 2, crate::i18n::t("pactl missing / no sound server"), RED, None, right);
            }
            let f = first(n.audio.len());
            for (i, d) in n.audio.iter().enumerate().skip(f).take(rows) {
                let y = y0 + (i - f) as i32;
                let selected = i == p.sel;
                let bg = row_style(g, y, selected);
                let on = |c: Rgb| if selected { BG } else { c };
                if d.default {
                    g.text(left - 1, y, "*", on(ACCENT), bg, left);
                }
                g.text(left + 1, y, crate::i18n::t(if d.app { "app" } else if d.input { "in " } else { "out" }), on(MID), bg, right);
                let label = if d.app {
                    // which output it plays on, when there is a choice
                    let outs: Vec<&crate::net::AudioDev> = n.audio.iter().filter(|o| !o.app && !o.input).collect();
                    match outs.iter().find(|o| Some(&o.name) == d.port.as_ref()) {
                        Some(o) if outs.len() > 1 => format!("{} → {}", d.desc, o.label()),
                        _ => d.desc.clone(),
                    }
                } else {
                    d.label()
                };
                g.text(left + 5, y, &label, on(if d.default { ACCENT } else { FG }), bg, right - 25);
                let ticks = ((d.volume.min(100) + 5) / 10) as i32;
                for t in 0..10 {
                    let (ch, c) = if t < ticks && !d.mute { ('=', on(FG)) } else { ('·', on(DIM)) };
                    g.put_bg(right - 23 + t, y, ch, c, bg.unwrap_or(BG));
                }
                if d.mute {
                    g.text(right - 12, y, crate::i18n::t("mute"), on(ORANGE), bg, right + 1);
                } else {
                    g.text(right - 12, y, &format!("{:>3}%", d.volume), on(MID), bg, right + 1);
                }
                if d.default {
                    g.text(right - 5, y, crate::i18n::t("used"), on(ACCENT), bg, right + 1);
                }
            }
            if n.audio.is_empty() && n.polled.is_some() {
                g.text(left + 1, y0, crate::i18n::t("no audio devices"), MID, None, right);
            }
            if n.audio.get(p.sel).is_some_and(|d| d.app) {
                " enter next output  ←/→ volume  space mute "
            } else {
                " enter use  ←/→ volume  space mute  p port "
            }
        }
    };

    // status / password line
    let y = r.y + r.h - 3;
    crate::ui::rule(g, r, y);
    if let Some(e) = &p.eap {
        let method = if e.ttls { "TTLS" } else { "PEAP" };
        let (label, shown) = match &e.identity {
            None => (crate::i18n::tf("{} user name for {}: ", &[method, &e.ssid]), e.text.clone()),
            Some(id) => (crate::i18n::tf("password for {} at {}: ", &[id, &e.ssid]), "*".repeat(e.text.chars().count())),
        };
        let x = g.text(left, y + 1, &label, FG, None, right);
        let x = g.text(x, y + 1, &shown, ACCENT, None, right);
        g.put_bg(x, y + 1, ' ', BG, ACCENT);
    } else if let Some((ssid, text)) = &p.input {
        let x = g.text(left, y + 1, &crate::i18n::tf("password for {}: ", &[&ssid.to_string()]), FG, None, right);
        let x = g.text(x, y + 1, &"*".repeat(text.chars().count()), ACCENT, None, right);
        g.put_bg(x, y + 1, ' ', BG, ACCENT);
    } else if let Some(b) = &n.busy {
        g.text(left, y + 1, &format!("{b}.."), MID, None, right);
    } else if let Some((m, ok, at)) = n.msg.as_ref().filter(|m| m.2.elapsed().as_secs() < 8) {
        let _ = at;
        g.text(left, y + 1, m, if *ok { GREEN } else { RED }, None, right);
    } else if p.section == 0 && !n.vpns.is_empty() {
        let (name, on) = n.vpns.iter().find(|v| v.1).or(n.vpns.first()).cloned().unwrap_or_default();
        let x = g.text(left, y + 1, &format!("vpn {name} "), FG, None, right);
        let x = g.text(x, y + 1, crate::i18n::t(if on { "on" } else { "off" }), if on { GREEN } else { MID }, None, right);
        g.text(x, y + 1, crate::i18n::t("   v toggle"), MID, None, right);
    }
    let hint = if p.eap.is_some() {
        " enter next  tab PEAP/TTLS  esc cancel "
    } else if p.input.is_some() {
        " enter connect  esc cancel "
    } else {
        hint
    };
    crate::ui::hint(g, r, hint);
}

// ── notification center (mod+shift+n) and clipboard history (mod+shift+v) ──

fn notification_center(g: &mut Grid, state: &Nan, sel: usize) {
    let list = state.center_rows();
    let rows = list.len().clamp(3, 14) as i32;
    let title = if state.quiet() { "notifications · do not disturb" } else { "notifications" };
    let Some(r) = crate::ui::open(g, 76, rows + 6, 40, 9, title, LINE_C) else {
        return;
    };
    let (left, right) = (r.x + 3, r.x + r.w - 3);
    let visible = (r.h - 5).max(1) as usize;
    let sel = sel.min(list.len().saturating_sub(1));
    let first = crate::ui::scroll(list.len(), visible, sel);
    if list.is_empty() {
        g.text(left, r.y + 2, crate::i18n::t("nothing yet"), MID, None, right);
    }
    let age_of = |n: &crate::notify::Notification| {
        let age = n.created.elapsed().as_secs();
        match age {
            0..=59 => crate::i18n::t("now").to_string(),
            60..=3599 => format!("{}m", age / 60),
            _ => format!("{}h", age / 3600),
        }
    };
    for (row, item) in list.iter().enumerate().skip(first).take(visible) {
        let y = r.y + 2 + (row - first) as i32;
        let selected = row == sel;
        let (fg, bg) = crate::ui::row(g, r, y, selected);
        let on = |c: Rgb| if selected { BG } else { c };
        match item {
            // an app with several: "▸ firefox · 4", its newest summary beside it
            crate::center::CenterRow::Group(app, count, open) => {
                let newest = state.history.iter().rev().find(|n| n.app.to_lowercase() == *app);
                let mark = if *open { "▾ " } else { "▸ " };
                let x = g.text(left, y, mark, on(ACCENT), bg, right);
                let name = if app.is_empty() { "?" } else { app.as_str() };
                let x = g.text(x, y, &format!("{name} · {count}"), on(MID), bg, right);
                if let (Some(n), false) = (newest, *open) {
                    g.text(x + 2, y, &n.summary, fg, bg, right - 6);
                    g.text(right - 4, y, &format!("{:>4}", age_of(n)), on(DIM), bg, right + 1);
                }
            }
            crate::center::CenterRow::Item(id, inside) => {
                let Some(n) = state.history.iter().find(|n| n.id == *id) else { continue };
                let app = if n.app.is_empty() { "?" } else { &n.app };
                let x = if *inside {
                    g.text(left + 2, y, "· ", on(DIM), bg, right)
                } else {
                    g.text(left, y, &format!("{:<12}", app.chars().take(12).collect::<String>()), on(if n.critical { RED } else { MID }), bg, right) + 1
                };
                let x = g.text(x, y, &n.summary, fg, bg, right - 6);
                if !n.body.is_empty() {
                    let body = n.body.replace('\n', " ");
                    g.text(x + 2, y, &body, on(MID), bg, right - 6);
                }
                g.text(right - 4, y, &format!("{:>4}", age_of(n)), on(DIM), bg, right + 1);
            }
        }
    }
    // the selected one's buttons, by number
    if let Some(n) = state.history.iter().rev().nth(sel).filter(|n| !n.actions.is_empty()) {
        let line: Vec<String> = n.actions.iter().take(9).enumerate().map(|(i, (_, label))| format!("{} {}", i + 1, crate::i18n::t(label))).collect();
        g.text(left, r.y + r.h - 2, &line.join("   "), ACCENT, None, right);
    }
    let dnd = crate::i18n::t(if state.dnd { "d dnd off" } else { "d dnd on" });
    crate::ui::hint(g, r, &format!(" {}  {dnd}  esc ", crate::i18n::t("enter open  x delete  c clear")));
}

fn clipboard_panel(g: &mut Grid, state: &Nan, sel: usize) {
    let rows = state.clips.len().clamp(3, 14) as i32;
    let Some(r) = crate::ui::open(g, 76, rows + 6, 40, 9, "clipboard", LINE_C) else {
        return;
    };
    let (left, right) = (r.x + 3, r.x + r.w - 3);
    let visible = (r.h - 5).max(1) as usize;
    let first = crate::ui::scroll(state.clips.len(), visible, sel);
    if state.clips.is_empty() {
        g.text(left, r.y + 2, crate::i18n::t("nothing copied yet"), MID, None, right);
    }
    for (row, c) in state.clips.iter().rev().enumerate().skip(first).take(visible) {
        let y = r.y + 2 + (row - first) as i32;
        let selected = row == sel;
        let (fg, bg) = crate::ui::row(g, r, y, selected);
        let one: String = c.split_whitespace().collect::<Vec<_>>().join(" ");
        let lines = c.lines().count();
        g.text(left, y, &one, fg, bg, right - 8);
        if lines > 1 {
            g.text(right - 6, y, &format!("{lines:>3} ln"), if selected { BG } else { DIM }, bg, right + 1);
        }
    }
    crate::ui::hint(g, r, " enter paste-ready  x delete  c clear  esc ");
}

// ── tray item menu: hangs from the bar under its item ──

fn tray_menu(g: &mut Grid, state: &Nan, si: usize, m: &crate::tray::Menu) {
    let node = m.current();
    let rows = node.shown();
    let title = if m.path.is_empty() {
        state.tray.lock().unwrap().items.iter().find(|i| i.key == m.key).map(|i| i.label()).unwrap_or_default()
    } else {
        node.label.to_lowercase()
    };
    let label_w = rows.iter().map(|n| n.label.chars().count()).max().unwrap_or(0) as i32;
    let w = (label_w + 12).clamp(24, 56).min(g.cols - 2);
    let h = (rows.len() as i32 + 4).min(g.rows - 3);
    let x = (m.x - 2).clamp(1, (g.cols - w - 1).max(1));
    let r = CellRect::new(x, 2, w, h);
    crate::ui::draw(g, r, &title, crate::desktop::LINE);
    let visible = (h - 4).max(0) as usize;
    let top = crate::ui::scroll(rows.len(), visible, m.sel);
    for (vi, n) in rows.iter().enumerate().skip(top).take(visible) {
        let y = r.y + 2 + (vi - top) as i32;
        if n.separator {
            crate::ui::rule(g, r, y);
            continue;
        }
        let (fg, bg) = crate::ui::row(g, r, y, vi == m.sel);
        let fg = if n.enabled { fg } else { DIM };
        let mark = match n.toggle {
            Some((false, on)) => if on { "[x] " } else { "[ ] " },
            Some((true, on)) => if on { "(*) " } else { "( ) " },
            None => "",
        };
        let end = r.x + r.w - 2;
        let tx = g.text(r.x + 3, y, mark, fg, bg, end);
        g.text(tx, y, &n.label, fg, bg, end - 2);
        if !n.shown().is_empty() {
            g.text(end - 1, y, ">", fg, bg, end);
        }
    }
    let hint = if m.path.is_empty() { "enter pick  esc close" } else { "enter pick  h back  esc close" };
    crate::ui::hint(g, r, hint);
    state.tray_menu_rect.set(Some((si, r)));
}

// ── bar dropdowns: media player, claude quota ──

/// A dropdown box under the bar, hanging from column `anchor`.
fn drop_rect(g: &Grid, anchor: i32, w: i32, h: i32) -> CellRect {
    let w = w.min(g.cols - 2);
    let h = h.min(g.rows - 3);
    let x = (anchor - 2).clamp(1, (g.cols - w - 1).max(1));
    CellRect::new(x, 2, w, h)
}

fn media_panel(g: &mut Grid, state: &Nan, si: usize) {
    use crate::dropdown::Hit;
    use crate::mpris::clock;
    let m = state.mpris.lock().unwrap();
    let mut hits = state.drop_hits.borrow_mut();
    hits.clear();
    let Some(p) = m.current() else {
        let r = drop_rect(g, state.drop_x, 40, 5);
        crate::ui::draw(g, r, "media", LINE_C);
        g.text(r.x + 3, r.y + 2, crate::i18n::t("nothing playing"), MID, None, r.x + r.w - 2);
        crate::ui::hint(g, r, "esc close");
        state.drop_rect.set(Some((si, r)));
        return;
    };
    const VIZ_H: i32 = 8;
    let r = drop_rect(g, state.drop_x, 70, VIZ_H + 14);
    let title = if m.players.len() > 1 {
        let i = m.players.iter().position(|x| x.bus == p.bus).unwrap_or(0);
        format!("{} · {} {}/{}", crate::i18n::t("media"), p.identity.to_lowercase(), i + 1, m.players.len())
    } else {
        format!("{} · {}", crate::i18n::t("media"), p.identity.to_lowercase())
    };
    crate::ui::draw(g, r, &title, LINE_C);
    if m.players.len() > 1 {
        hits.push((r.x + 2, r.x + 4 + title.chars().count() as i32, r.y, Hit::Player));
    }
    let (x0, right) = (r.x + 3, r.x + r.w - 3);
    let w = right - x0;

    // visualizer: dotted bars like the big clock, ghosted when quiet
    crate::viz::touch(&state.viz);
    let bands = state.viz.lock().unwrap().bands;
    let cols = ((w + 1) / 3).max(1) as usize;
    let vx = x0 + (w - (cols as i32 * 3 - 1)) / 2;
    let vy = r.y + 2;
    for c in 0..cols {
        // average the bands that fall in this column
        let (lo, hi) = (c * crate::viz::BANDS / cols, ((c + 1) * crate::viz::BANDS / cols).max(c * crate::viz::BANDS / cols + 1));
        let level = bands[lo..hi.min(crate::viz::BANDS)].iter().sum::<f32>() / (hi - lo) as f32;
        let lit = if p.playing { (level * VIZ_H as f32).round() as i32 } else { 0 };
        for row in 0..VIZ_H {
            let y = vy + VIZ_H - 1 - row;
            let (ch, col) = if row < lit {
                ('●', if row >= VIZ_H - 2 { FG } else { ACCENT })
            } else {
                ('·', DIM)
            };
            g.put(vx + c as i32 * 3, y, ch, col);
            g.put(vx + c as i32 * 3 + 1, y, ch, col);
        }
    }

    // time: 1:23 [=====·····] 3:45
    let py = vy + VIZ_H + 1;
    let pos = p.position_us();
    let (a, b) = (clock(pos), if p.length_us > 0 { clock(p.length_us) } else { "--:--".into() });
    let bx = x0 + a.chars().count() as i32 + 1;
    let bw = (right - bx - b.chars().count() as i32 - 3).max(4);
    g.text(x0, py, &a, FG, None, right);
    g.put(bx, py, '[', DIM);
    let frac = if p.length_us > 0 { pos as f32 / p.length_us as f32 } else { 0.0 };
    let filled = (frac.clamp(0.0, 1.0) * bw as f32).round() as i32;
    for i in 0..bw {
        let (ch, c) = if i < filled { ('=', if p.playing { ACCENT } else { FG }) } else { ('·', DIM) };
        g.put(bx + 1 + i, py, ch, c);
    }
    g.put(bx + 1 + bw, py, ']', DIM);
    g.text(bx + bw + 3, py, &b, MID, None, right + 1);
    if p.can_seek && p.length_us > 0 {
        hits.push((bx + 1, bx + 1 + bw, py, Hit::Seek));
    }

    // title, then artist
    let ty = py + 2;
    let t = if p.title.is_empty() { p.identity.as_str() } else { p.title.as_str() };
    let mut t: String = t.chars().take(w as usize).collect();
    if p.title.chars().count() > w as usize {
        t.pop();
        t.push('…');
    }
    g.text(x0, ty, &t, FG, None, right);
    let artist = match (p.artist.is_empty(), p.album.is_empty()) {
        (false, false) => format!("{} · {}", p.artist, p.album),
        (false, true) => p.artist.clone(),
        (true, false) => p.album.clone(),
        (true, true) => String::new(),
    };
    g.text(x0, ty + 1, &artist, MID, None, right);

    // controls, centered
    let cy = ty + 3;
    let play = if p.playing { "[ || ]" } else { "[ >  ]" };
    let buttons = [("[ |< ]", Hit::Prev, p.can_prev), (play, Hit::PlayPause, true), ("[ >| ]", Hit::Next, p.can_next)];
    let total: i32 = buttons.iter().map(|b| b.0.chars().count() as i32).sum::<i32>() + 4;
    let mut cx = x0 + (w - total) / 2;
    for (label, hit, enabled) in buttons {
        let bw = label.chars().count() as i32;
        let col = if !enabled {
            DIM
        } else if hit == Hit::PlayPause {
            ACCENT
        } else {
            FG
        };
        g.text(cx, cy, label, col, None, right + 1);
        if enabled {
            hits.push((cx, cx + bw, cy, hit));
        }
        cx += bw + 2;
    }

    // player volume, when it has one
    if let Some(v) = p.volume {
        let vy = cy + 2;
        g.text(x0, vy, crate::i18n::t("vol"), MID, None, right);
        let vw = (w - 11).max(4);
        g.put(x0 + 4, vy, '[', DIM);
        let f = (v.clamp(0.0, 1.0) * vw as f64).round() as i32;
        for i in 0..vw {
            let (ch, c) = if i < f { ('=', FG) } else { ('·', DIM) };
            g.put(x0 + 5 + i, vy, ch, c);
        }
        g.put(x0 + 5 + vw, vy, ']', DIM);
        g.text(x0 + 7 + vw, vy, &format!("{:>3.0}%", v * 100.0), FG, None, right + 1);
    }

    let hint = if m.players.len() > 1 {
        "space play  h l prev next  left right seek  j k vol  tab player  esc"
    } else {
        "space play  h l prev next  left right seek  j k vol  esc"
    };
    crate::ui::hint(g, r, hint);
    state.drop_rect.set(Some((si, r)));
}

fn claude_panel(g: &mut Grid, state: &Nan, si: usize) {
    state.drop_hits.borrow_mut().clear();
    let r = drop_rect(g, state.drop_x, 56, 13);
    crate::ui::draw(g, r, "claude code", LINE_C);
    state.drop_rect.set(Some((si, r)));
    let (x0, right) = (r.x + 3, r.x + r.w - 3);
    let Some(q) = &state.claude else {
        g.text(x0, r.y + 2, crate::i18n::t("no data yet: use claude code once"), MID, None, right);
        crate::ui::hint(g, r, "esc close");
        return;
    };
    let mw = r.w - 6;
    let mut y = r.y + 2;
    for (label, limit) in [("5 hours", &q.five_hour), ("7 days", &q.seven_day)] {
        let Some(l) = limit else { continue };
        let used = l.now();
        meter(g, x0, y, label, (used / 100.0) as f32, &format!("{used:>3.0}%"), mw, Alarm::High);
        let when = if l.reset_passed() {
            crate::i18n::t("reset since last update").to_string()
        } else if l.resets_at > 0 {
            let at = chrono::DateTime::from_timestamp(l.resets_at, 0)
                .map(|t| t.with_timezone(&Local))
                .map(|t| if t.date_naive() == crate::clock::now().date_naive() { t.format("%H:%M") } else { t.format("%a %H:%M") }.to_string()).map(|s| crate::i18n::date(&s).to_lowercase())
                .unwrap_or_default();
            crate::i18n::tf("resets in {} · {}", &[&crate::claude::until(l.resets_at), &at])
        } else {
            String::new()
        };
        g.text(x0 + 9, y + 1, &when, DIM, None, right);
        y += 3;
    }
    let mut info: Vec<String> = Vec::new();
    if !q.model.is_empty() {
        info.push(q.model.to_lowercase());
    }
    if let Some(c) = q.context {
        info.push(format!("context {c:.0}%"));
    }
    if let Some(c) = q.cost {
        info.push(format!("session ${c:.2}"));
    }
    g.text(x0, y, &info.join(" · "), MID, None, right);
    if let Some(t) = q.updated.and_then(|t| t.elapsed().ok()) {
        let m = t.as_secs() / 60;
        let ago = match m {
            0 => crate::i18n::t("updated just now").to_string(),
            1..=59 => crate::i18n::tf("updated {}m ago", &[&m.to_string()]),
            _ => crate::i18n::tf("updated {}h ago", &[&(m / 60).to_string()]),
        };
        g.text(x0, y + 1, &ago, DIM, None, right);
    }
    crate::ui::hint(g, r, "esc close");
}
