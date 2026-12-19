//! `nandm --set-pattern`: draw the unlock pattern twice, store its hash.

use std::io;
use std::time::Duration;

use ratatui::{
    crossterm::event::{self, Event, KeyCode, KeyEventKind},
    prelude::*,
    widgets::Paragraph,
};

use crate::guard;
use crate::pattern::{Pattern, MIN_LEN};
use crate::theme::Theme;
use crate::ui::draw_pattern;

pub fn run() -> io::Result<()> {
    if !rustix_is_root() {
        eprintln!("nandm: --set-pattern writes {} - run it with sudo", guard::PATTERN_FILE);
        std::process::exit(1);
    }
    let theme = Theme::by_name("green").unwrap();
    let mut terminal = ratatui::init();
    let mut p = Pattern::new();
    let mut first: Option<Vec<u8>> = None;
    let mut msg = String::from("draw your unlock pattern");
    let result: io::Result<Option<Vec<u8>>> = loop {
        let title = if first.is_none() { "set unlock pattern (1/2)" } else { "confirm unlock pattern (2/2)" };
        if let Err(e) = terminal.draw(|f| {
            let a = f.area();
            let y = a.y + a.height.saturating_sub(20) / 2;
            let lines = [
                Line::styled(title, Style::new().fg(theme.accent).bold()).centered(),
                Line::styled(msg.as_str(), Style::new().fg(theme.fg)).centered(),
            ];
            f.render_widget(Paragraph::new(lines.to_vec()), Rect::new(a.x, y, a.width, 2));
            draw_pattern(f, &p, a, y + 3, 0, theme);
            let help = Line::styled(
                "1-9 or arrows+space draw  backspace undo  esc clear  enter next  q quit",
                Style::new().fg(theme.dim),
            )
            .centered();
            f.render_widget(Paragraph::new(help), Rect::new(a.x, y + 17, a.width, 1));
        }) {
            break Err(e);
        }
        if !event::poll(Duration::from_millis(200))? {
            continue;
        }
        let Event::Key(k) = event::read()? else { continue };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        match k.code {
            KeyCode::Char(c @ '1'..='9') => p.visit(c as u8 - b'1'),
            KeyCode::Up => p.move_cursor(-1, 0),
            KeyCode::Down => p.move_cursor(1, 0),
            KeyCode::Left => p.move_cursor(0, -1),
            KeyCode::Right => p.move_cursor(0, 1),
            KeyCode::Char(' ') => {
                let c = p.cursor;
                p.visit(c);
            }
            KeyCode::Backspace => p.undo(),
            KeyCode::Esc => p.clear(),
            KeyCode::Char('q') => break Ok(None),
            KeyCode::Enter if !p.complete() => msg = format!("connect at least {MIN_LEN} dots"),
            KeyCode::Enter => match &first {
                None => {
                    first = Some(p.path.clone());
                    p = Pattern::new();
                    msg = "draw it again".into();
                }
                Some(f) if *f == p.path => break Ok(Some(p.path.clone())),
                Some(_) => {
                    first = None;
                    p = Pattern::new();
                    msg = "patterns did not match - start over".into();
                }
            },
            _ => {}
        }
    };
    ratatui::restore();
    match result? {
        Some(path) => {
            guard::store_pattern(&path)?;
            println!("nandm: unlock pattern saved to {} ({} dots)", guard::PATTERN_FILE, path.len());
        }
        None => println!("nandm: unchanged"),
    }
    Ok(())
}

fn rustix_is_root() -> bool {
    // effective uid from /proc avoids a libc dependency
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(2).map(|u| u == "0"))
        })
        .unwrap_or(false)
}
