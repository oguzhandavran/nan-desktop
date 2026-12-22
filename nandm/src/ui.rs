//! Rendering. Glyphs are limited to ASCII, box drawing and block chars,
//! which the default Linux console font has.

use std::time::Duration;

use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Clear, Paragraph},
};

use crate::app::{App, Focus, Mode, StatusKind, DEMO_PATTERN};
use crate::pam::PromptKind;
use crate::art::block_text;
use crate::guard;
use crate::ipc::DEMO_PASSWORD;
use crate::pattern::Pattern;
use crate::theme::Theme;

const LABEL_W: usize = 9;
const GLITCH: &[char] = &['█', '▓', '▒', '░', '#', '%', '@', '&', '$', '!', '?', '/', '\\'];

// ── alarm effects ──

/// Theme for this frame: red while an alarm is up.
fn theme(app: &App) -> Theme {
    if app.high_contrast {
        return Theme::high_contrast();
    }
    if !app.effects() {
        return app.theme;
    }
    if !matches!(app.mode, Mode::Login) {
        return Theme::alarm();
    }
    match app.alarm {
        // first failure: a 1.2s red flash
        Some((1, t)) if t.elapsed() < Duration::from_millis(1200) => Theme::alarm(),
        // last chance: stays red until a success
        Some((2.., _)) => Theme::alarm(),
        _ => app.theme,
    }
}

/// Horizontal shake right after a failure.
fn shake(app: &App) -> i32 {
    if !app.effects() {
        return 0;
    }
    let Some((level, t)) = app.alarm else { return 0 };
    const SEQ: [i32; 8] = [3, -3, 2, -2, 2, -1, 1, 0];
    let i = (t.elapsed().as_millis() / 60) as usize;
    SEQ.get(i).map(|d| d * level as i32).unwrap_or(0)
}

/// How many cells to corrupt this frame.
fn glitch_amount(app: &App) -> usize {
    if !app.effects() {
        return 0;
    }
    let Some((level, t)) = app.alarm else { return 0 };
    let ms = t.elapsed().as_millis() as usize;
    let burst = (level as usize * 60).saturating_sub(ms / 10);
    let ambient = match (level, &app.mode) {
        (_, Mode::Lockdown(_) | Mode::Locked) => 6,
        (2.., _) => 2,
        _ => 0,
    };
    // occasional heavy frame
    let spike = if level >= 2 && app.frame.is_multiple_of(37) { 40 } else { 0 };
    burst + ambient + spike
}

fn hash(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51afd7ed558ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ceb9fe1a85ec53);
    x ^ (x >> 33)
}

fn glitch(f: &mut Frame, app: &App, area: Rect) {
    let n = glitch_amount(app);
    if n == 0 || area.width == 0 || area.height == 0 {
        return;
    }
    let buf = f.buffer_mut();
    for i in 0..n as u64 {
        let h = hash(app.frame.wrapping_mul(7919) ^ i.wrapping_mul(104729));
        let x = area.x + (h % area.width as u64) as u16;
        let y = area.y + ((h >> 16) % area.height as u64) as u16;
        let g = GLITCH[((h >> 32) % GLITCH.len() as u64) as usize];
        let color = if (h >> 40) & 1 == 0 { Color::Red } else { Color::LightRed };
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.set_char(g).set_style(Style::new().fg(color));
        }
    }
}

// ── frame ──

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    let t = theme(app);

    draw_rain(f, app, area, t);

    // header
    let header = Rect { height: 1, ..area };
    rule(f, header, t.line);
    let left = Line::from(vec![
        Span::styled(" NaNDM ", Style::new().fg(t.accent).bold()),
        Span::styled(format!(" {} ", app.hostname), Style::new().fg(t.fg)),
        Span::styled(app.seat.as_deref().map(|s| format!(" {s} ")).unwrap_or_default(), Style::new().fg(t.dim)),
    ]);
    let clock = chrono::Local::now().format(" %a %d %b  %H:%M:%S ").to_string();
    overlay(f, header, left, Alignment::Left);
    overlay(f, header, Line::styled(clock, Style::new().fg(t.fg)), Alignment::Right);

    // footer
    let footer = Rect {
        y: area.bottom().saturating_sub(1),
        height: 1,
        ..area
    };
    rule(f, footer, t.line);
    let key = |k: &str, d: &str| {
        vec![
            Span::styled(format!(" {k} "), Style::new().fg(Color::Black).bg(t.fg)),
            Span::styled(format!(" {d}  "), Style::new().fg(t.fg)),
        ]
    };
    let mut keys = vec![Span::raw(" ")];
    if matches!(app.mode, Mode::Login) {
        keys.extend(key("F2", "session"));
        if area.width >= 100 {
            keys.extend(key("F3", "keyboard"));
            keys.extend(key("F4", "language"));
        }
    }
    if area.width >= 130 {
        keys.extend(key("F5", "contrast"));
        keys.extend(key("F6", "large"));
    }
    keys.extend(key("F10", "suspend"));
    keys.extend(key("F11", "reboot"));
    keys.extend(key("F12", "poweroff"));
    overlay(f, footer, Line::from(keys), Alignment::Left);
    let hint = match (&app.mode, app.is_demo()) {
        (Mode::Lockdown(_), true) => format!(" demo pattern: {} ", guard::encode(&DEMO_PATTERN)),
        (Mode::Lockdown(_), false) => " 1-9 or arrows+space  backspace undo  enter unlock ".to_string(),
        (Mode::Locked, _) => " input disabled ".to_string(),
        (Mode::Login, true) => format!(" demo - password: {DEMO_PASSWORD} - ctrl+c quits "),
        (Mode::Login, false) => " tab move  </> change  enter login ".to_string(),
    };
    overlay(f, footer, Line::styled(hint, Style::new().fg(t.dim)), Alignment::Right);

    let body = Rect {
        y: area.y + 1,
        height: area.height.saturating_sub(2),
        ..area
    };
    match &app.mode {
        Mode::Login => login(f, app, body, t),
        Mode::Lockdown(p) => lockdown(f, app, body, t, Some(p)),
        Mode::Locked => lockdown(f, app, body, t, None),
    }
    glitch(f, app, body);
}

/// Centered block of lines; returns the rect used.
fn art_block(f: &mut Frame, lines: &[String], y: u16, area: Rect, dx: i32, style: Style) -> u16 {
    let w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) as u16;
    let w = w.min(area.width);
    let x = (area.x as i32 + (area.width.saturating_sub(w) / 2) as i32 + dx).max(0) as u16;
    let r = Rect::new(x, y, w, lines.len() as u16);
    let r = r.intersection(area);
    f.render_widget(Clear, r);
    let text: Vec<Line> = lines.iter().map(|l| Line::styled(l.clone(), style)).collect();
    f.render_widget(Paragraph::new(text), r);
    lines.len() as u16
}

fn expand(app: &App, s: &str) -> String {
    let now = chrono::Local::now();
    s.replace("{hostname}", &app.hostname)
        .replace("{user}", app.username.trim())
        .replace("{date}", &now.format("%d %B %Y").to_string())
        .replace("{time}", &now.format("%H:%M").to_string())
}

fn border(app: &App) -> BorderType {
    match app.config.border.as_str() {
        "single" | "plain" => BorderType::Plain,
        "rounded" => BorderType::Rounded,
        "thick" => BorderType::Thick,
        _ => BorderType::Double,
    }
}

fn login(f: &mut Frame, app: &App, body: Rect, t: Theme) {
    let dx = shake(app);
    let mut art = app.art.lines();
    let greeting = expand(app, &app.config.greeting);
    let box_h: u16 = if app.prompt.is_some() { 11 } else { 9 };
    let box_w: u16 = 48.min(body.width);
    let art_h = art.len() as u16 + if greeting.is_empty() { 0 } else { 2 } + 1;
    let show_art = !art.is_empty() && body.height >= art_h + box_h + 3;
    let total = box_h + 2 + if show_art { art_h } else { 0 };
    let mut y = body.y + body.height.saturating_sub(total) / 2;

    if show_art {
        y += art_block(f, &art, y, body, dx, Style::new().fg(t.accent)) + 1;
        if !greeting.is_empty() {
            art_block(f, &[greeting], y, body, dx, Style::new().fg(t.fg));
            y += 2;
        }
    } else if !greeting.is_empty() && body.height >= box_h + 5 {
        art.clear();
        art_block(f, &[greeting], y, body, dx, Style::new().fg(t.fg));
        y += 2;
    }

    let x = (body.x as i32 + (body.width.saturating_sub(box_w) / 2) as i32 + dx).max(0) as u16;
    let r = Rect::new(x, y, box_w, box_h.min(body.bottom().saturating_sub(y))).intersection(body);
    f.render_widget(Clear, r);
    let block = Block::bordered()
        .border_type(border(app))
        .border_style(Style::new().fg(t.line))
        .title(Line::styled(format!(" {} ", app.config.box_title), Style::new().fg(t.accent).bold()).centered());
    let inner = block.inner(r);
    f.render_widget(block, r);

    let editing = app.prompt.is_none();
    // rows past a clipped box (tiny terminals) come out empty
    let row = |i: u16| Rect::new(inner.x, inner.y + i, inner.width, 1).intersection(inner);
    let mut cursor = None;

    let c = field(f, t, row(1), "user", &app.username, editing && app.focus == Focus::User);
    cursor = cursor.or(c);
    // the full name, dim at the right of the user row
    if let Some(real) = app.real_names.get(app.username.trim()) {
        let rr = row(1);
        let shown = format!(" {real} ");
        let w = shown.chars().count() as u16;
        let used = (LABEL_W + 4 + app.username.chars().count()) as u16;
        if rr.width > used + w + 1 {
            f.render_widget(Paragraph::new(Span::styled(shown, Style::new().fg(t.line))), Rect::new(rr.right() - w - 1, rr.y, w, 1));
        }
    }
    let masked = "*".repeat(app.password.chars().count());
    let c = field(f, t, row(2), "password", &masked, editing && app.focus == Focus::Pass);
    cursor = cursor.or(c);
    // caps lock warning, and the keyboard layout, at the right of the password row
    let tag = if app.caps { " CAPS ".to_string() } else { app.keymap.as_deref().map(|k| format!(" {k} ")).unwrap_or_default() };
    if !tag.is_empty() {
        let w = tag.chars().count() as u16;
        let rr = row(2);
        if rr.width > w + 20 {
            let style = if app.caps { Style::new().fg(Color::Black).bg(t.error) } else { Style::new().fg(t.line) };
            f.render_widget(Paragraph::new(Span::styled(tag, style)), Rect::new(rr.right() - w - 1, rr.y, w, 1));
        }
    }
    let sel = editing && app.focus == Focus::Session;
    let name = &app.session().name;
    let sess = if sel { format!("< {name} >") } else { format!("  {name}") };
    field(f, t, row(3), "session", &sess, false);
    if sel {
        marker(f, t, row(3));
    }
    // keyboard layout and language for the session
    let choice = |picked: &str, system: Option<&str>| -> String {
        match (picked, system) {
            ("", Some(s)) => format!("default ({s})"),
            ("", None) => "default".to_string(),
            (p, _) => p.to_string(),
        }
    };
    for (i, focus, label, value) in [
        (4, Focus::Layout, "keyboard", choice(app.layout(), app.sys_layout.as_deref())),
        (5, Focus::Lang, "language", choice(app.lang(), app.sys_lang.as_deref())),
    ] {
        let on = editing && app.focus == focus;
        let shown = if on { format!("< {value} >") } else { format!("  {value}") };
        field(f, t, row(i), label, &shown, false);
        if on {
            marker(f, t, row(i));
        }
    }
    if let Some(p) = &app.prompt {
        // PAM's own words on one row, the answer on the next
        let text = format!("  {}", p.text);
        f.render_widget(Paragraph::new(Span::styled(text, Style::new().fg(t.accent).bold())), row(7));
        let shown = if p.secret { "*".repeat(p.input.chars().count()) } else { p.input.clone() };
        let c = field(f, t, row(8), prompt_label(p.kind), &shown, true);
        cursor = cursor.or(c);
    }
    if let Some(pos) = cursor {
        f.set_cursor_position(pos);
    }

    let sy = r.bottom() + 1;
    status(f, app, body, sy, t, dx);
    pam_messages(f, app, body, sy + 1, t, dx);
}

fn prompt_label(kind: PromptKind) -> &'static str {
    match kind {
        PromptKind::Current => "current",
        PromptKind::New => "new",
        PromptKind::Confirm => "again",
        PromptKind::Pin => "pin",
        PromptKind::Code => "code",
        PromptKind::Password => "password",
        PromptKind::Other => "answer",
    }
}

/// PAM's info and error lines, under the status line.
fn pam_messages(f: &mut Frame, app: &App, body: Rect, mut y: u16, t: Theme, dx: i32) {
    for (msg, kind) in &app.pam_log {
        if y >= body.bottom() {
            return;
        }
        let color = if *kind == StatusKind::Error { t.error } else { t.fg };
        let max = body.width.saturating_sub(4) as usize;
        let line: String = msg.chars().take(max).collect();
        art_block(f, &[line], y, body, dx, Style::new().fg(color));
        y += 1;
    }
}

fn status(f: &mut Frame, app: &App, body: Rect, sy: u16, t: Theme, dx: i32) {
    let Some((msg, kind)) = &app.status else { return };
    if sy >= body.bottom() {
        return;
    }
    let color = match kind {
        StatusKind::Info => t.fg,
        StatusKind::Error => t.error,
        StatusKind::Ok => t.ok,
    };
    // the alarm message blinks; waiting on a security key stands out
    let mut style = Style::new().fg(color).bold();
    if app.device_wait {
        style = Style::new().fg(Color::Black).bg(t.accent).bold();
    }
    if matches!(app.alarm, Some((2.., _))) && (app.frame / 5).is_multiple_of(2) {
        style = Style::new().fg(Color::Black).bg(Color::Red).bold();
    }
    art_block(f, &[format!(" {msg} ")], sy, body, dx, style);
}

fn lockdown(f: &mut Frame, app: &App, body: Rect, t: Theme, pattern: Option<&Pattern>) {
    let dx = shake(app);
    // flicker between red shades
    let banner = if (app.frame / 3).is_multiple_of(7) { Color::Red } else { Color::LightRed };
    let mut y = body.y + 1;
    let title = match pattern {
        Some(_) => block_text("LOCKDOWN"),
        None => {
            let left = app.guard.lock_remaining().map(|d| d.as_secs()).unwrap_or(0);
            block_text(&format!("{:02}:{:02}", left / 60, left % 60))
        }
    };
    let pattern_h: u16 = if pattern.is_some() { 13 } else { 0 };
    let total = title.len() as u16 + 6 + pattern_h;
    y = y.max(body.y + body.height.saturating_sub(total) / 2);

    y += art_block(f, &title, y, body, dx, Style::new().fg(banner).bold()) + 1;
    let fails = app.guard.failures.max(app.config.security.lock_after);
    let logged = match (&app.incident, app.is_demo()) {
        (_, true) => "demo: nothing logged".to_string(),
        (Some(s), false) => format!("incident logged {s}"),
        (None, false) => "incident logged".to_string(),
    };
    let line1 = match pattern {
        Some(_) => format!("INTRUSION DETECTED  -  {fails} failed attempts  -  {logged}"),
        None => "TERMINAL LOCKED".to_string(),
    };
    art_block(f, &[line1], y, body, dx, Style::new().fg(Color::LightRed).bold());
    y += 1;
    let line2 = match pattern {
        Some(_) => "password entry is disabled. draw the unlock pattern.".to_string(),
        None => format!("wrong unlock attempts: {}", app.guard.pattern_failures),
    };
    art_block(f, &[line2], y, body, dx, Style::new().fg(t.fg));
    y += 2;

    if let Some(p) = pattern {
        draw_pattern(f, p, body, y, dx, t);
        y += pattern_h;
    }
    status(f, app, body, y, t, dx);
}

/// 3x3 nodes, 8 columns x 4 rows apart, with the drawn path traced between them.
pub fn draw_pattern(f: &mut Frame, p: &Pattern, body: Rect, y: u16, dx: i32, t: Theme) {
    let (sx, sy) = (8i32, 4i32);
    let w = sx * 2 + 3;
    let x0 = body.x as i32 + (body.width as i32 - w) / 2 + dx;
    let y0 = y as i32 + 1;
    let node = |n: u8| (x0 + (n % 3) as i32 * sx + 1, y0 + (n / 3) as i32 * sy);
    let frame = Rect::new((x0 - 3).max(0) as u16, y, (w + 6) as u16, (sy * 2 + 3) as u16).intersection(body);
    f.render_widget(Clear, frame);
    f.render_widget(
        Block::bordered().border_type(BorderType::Double).border_style(Style::new().fg(t.fg)),
        frame,
    );
    let buf = f.buffer_mut();
    let mut put = |x: i32, y: i32, c: char, s: Style| {
        if x >= 0 && y >= 0 {
            if let Some(cell) = buf.cell_mut((x as u16, y as u16)) {
                cell.set_char(c).set_style(s);
            }
        }
    };
    let line_style = Style::new().fg(t.accent);
    for pair in p.path.windows(2) {
        let (ax, ay) = node(pair[0]);
        let (bx, by) = node(pair[1]);
        let steps = (bx - ax).abs().max((by - ay).abs());
        let (ddx, ddy) = ((bx - ax).signum(), (by - ay).signum());
        let c = match (ddx, ddy) {
            (_, 0) => '─',
            (0, _) => '│',
            (1, 1) | (-1, -1) if (bx - ax).abs() == (by - ay).abs() * 2 => '\\',
            (1, -1) | (-1, 1) if (bx - ax).abs() == (by - ay).abs() * 2 => '/',
            _ => '.',
        };
        for i in 1..steps {
            let x = ax + (bx - ax) * i / steps;
            let y = ay + (by - ay) * i / steps;
            put(x, y, c, line_style);
        }
    }
    for n in 0..9u8 {
        let (x, y) = node(n);
        let visited = p.path.contains(&n);
        let s = if visited { Style::new().fg(t.accent).bold() } else { Style::new().fg(t.dim) };
        let (l, m, r) = if p.cursor == n { ('>', if visited { '█' } else { ' ' }, '<') } else { ('(', if visited { '█' } else { ' ' }, ')') };
        let cs = if p.cursor == n { Style::new().fg(t.accent).bold() } else { s };
        put(x - 1, y, l, cs);
        put(x, y, m, s);
        put(x + 1, y, r, cs);
    }
}

/// One "> label   value" row. Returns the cursor position when focused.
fn field(f: &mut Frame, t: Theme, r: Rect, label: &str, value: &str, focused: bool) -> Option<Position> {
    if r.is_empty() {
        return None;
    }
    let prefix = format!("  {label:<LABEL_W$} ");
    let avail = (r.width as usize).saturating_sub(prefix.chars().count() + 2);
    let n = value.chars().count();
    let shown: String = value.chars().skip(n.saturating_sub(avail)).collect();
    let label_style = if focused { Style::new().fg(t.accent).bold() } else { Style::new().fg(t.fg) };
    let line = Line::from(vec![
        Span::styled(prefix.clone(), label_style),
        Span::styled(shown.clone(), Style::new().fg(t.accent)),
    ]);
    f.render_widget(Paragraph::new(line), r);
    if focused {
        marker(f, t, r);
        let x = r.x + (prefix.chars().count() + shown.chars().count()) as u16;
        return Some(Position::new(x.min(r.right().saturating_sub(1)), r.y));
    }
    None
}

fn marker(f: &mut Frame, t: Theme, r: Rect) {
    if let Some(cell) = f.buffer_mut().cell_mut((r.x, r.y)) {
        cell.set_char('>').set_style(Style::new().fg(t.accent).bold());
    }
}

fn rule(f: &mut Frame, r: Rect, color: Color) {
    f.render_widget(Clear, r);
    f.render_widget(Paragraph::new(Line::styled("─".repeat(r.width as usize), Style::new().fg(color))), r);
}

/// Render a line on top of a rule without blanking the rest of the row.
fn overlay(f: &mut Frame, r: Rect, line: Line, align: Alignment) {
    let w = (line.width() as u16).min(r.width);
    let x = match align {
        Alignment::Right => r.right().saturating_sub(w),
        Alignment::Center => r.x + (r.width - w) / 2,
        Alignment::Left => r.x + 1.min(r.width.saturating_sub(w)),
    };
    f.render_widget(Paragraph::new(line), Rect::new(x, r.y, w, 1));
}

fn draw_rain(f: &mut Frame, app: &App, area: Rect, t: Theme) {
    let glyphs: Vec<char> = app.config.rain_glyphs.chars().collect();
    if glyphs.is_empty() || !app.rain_on() {
        return;
    }
    let dim = Style::new().fg(t.dim);
    let head = Style::new().fg(t.fg);
    let buf = f.buffer_mut();
    for d in &app.rain {
        let x = area.x + (d.x * area.width as f32) as u16;
        let hy = (d.y * area.height as f32) as i32;
        for i in 0..d.len as i32 {
            let y = hy - i;
            if y < 0 || y >= area.height as i32 {
                continue;
            }
            // glyphs flicker slowly as the drop falls
            let g = glyphs[((d.seed as u64 + i as u64 * 7 + app.frame / 6) % glyphs.len() as u64) as usize];
            if let Some(cell) = buf.cell_mut((x, area.y + y as u16)) {
                cell.set_char(g).set_style(if i == 0 { head } else { dim });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{app, login};
    use ratatui::{backend::TestBackend, Terminal};

    fn screen(a: &App, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, a)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>() + "\n").collect()
    }

    #[test]
    fn draws_at_any_size() {
        let states = [app(), login("expired", "nan"), login("otp", "nan"), login("key", "")];
        for a in &states {
            for (w, h) in [(80, 24), (120, 40), (40, 12), (20, 5), (1, 1)] {
                screen(a, w, h);
            }
        }
    }

    #[test]
    fn prompt_text_and_pam_lines_are_shown() {
        let mut a = login("expired", "nan");
        let s = screen(&a, 100, 40);
        assert!(s.contains("password expired"), "{s}");
        a.pump();
        let s = screen(&a, 100, 40);
        assert!(s.contains("Current password:"), "{s}");
        assert!(s.contains("keyboard") && s.contains("language"), "{s}");
    }
}
