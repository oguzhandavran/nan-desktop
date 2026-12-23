//! NaNDM: an ASCII display manager, implemented as a greetd greeter.

mod a11y;
mod app;
mod art;
mod autologin;
mod config;
#[cfg(any(test, fuzzing))]
mod fuzz;
mod guard;
mod ipc;
mod locale;
mod pam;
mod pattern;
mod sessions;
mod setpattern;
mod system;
mod theme;
mod ui;

use std::io;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event, KeyEventKind};

const HELP: &str = "\
nandm - NaN display manager (greetd greeter)

usage: nandm [--demo] [--theme NAME] [--config PATH]
       sudo nandm --set-pattern
       sudo nandm --unlock
       pkexec nandm --autologin on SESSION | off | status

  --demo          run without greetd (password: nan, pattern: 12369)
  --theme NAME    nan, green, amber, cyan, red, magenta, blue, mono
  --config PATH   default /etc/nandm/config.toml
  --set-pattern   draw the unlock pattern for the lockdown screen
  --unlock        clear a lockdown (failure counters and timers)
  --autologin     greetd initial_session for your own account at boot
                  (on SESSION: a wayland-sessions id such as nande; off; status)
  -h, --help      show this help

keys:
  F2 session  F3 keyboard layout  F4 language  (for the session)
  F5 high contrast  F6 large text  (remembered)
  F10 suspend  F11 reboot  F12 power off  (press twice)

greetd config (/etc/greetd/config.toml):
  [default_session]
  command = \"nandm\"
  user = \"greeter\"";

fn main() -> io::Result<()> {
    let mut demo = false;
    let mut theme_arg: Option<String> = None;
    let mut config_path = config::DEFAULT_PATH.to_string();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--demo" => demo = true,
            "--theme" => theme_arg = args.next(),
            "--config" => config_path = args.next().unwrap_or_default(),
            "--set-pattern" => return setpattern::run(),
            "--autologin" => {
                let rest: Vec<String> = args.collect();
                std::process::exit(autologin::run(&rest));
            }
            "--unlock" => {
                guard::Guard::default().save();
                println!("nandm: lockdown cleared");
                return Ok(());
            }
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(());
            }
            other => {
                eprintln!("nandm: unknown argument '{other}'\n\n{HELP}");
                std::process::exit(2);
            }
        }
    }
    let (config, config_err) = config::Config::load(&config_path);
    let mut notes: Vec<String> = config_err.into_iter().collect();
    let theme_name = theme_arg.unwrap_or_else(|| config.theme.clone());
    let mut theme = theme::Theme::by_name(&theme_name).unwrap_or_else(|| {
        notes.push(format!("unknown theme '{theme_name}' (have: {})", theme::NAMES.join(", ")));
        theme::Theme::by_name("nan").unwrap()
    });
    for (slot, value) in [(&mut theme.fg, &config.fg), (&mut theme.accent, &config.accent)] {
        if let Some(v) = value {
            match theme::color(v) {
                Some(c) => *slot = c,
                None => notes.push(format!("unknown color '{v}'")),
            }
        }
    }

    let backend: Box<dyn ipc::Backend> = if demo {
        Box::new(ipc::Demo::default())
    } else {
        Box::new(ipc::Greetd::connect()?)
    };

    let mut app = app::App::new(backend, theme, config, notes);
    let vt = theme_name == "nan" && theme::load_vt_palette();
    let mut terminal = ratatui::init();
    let result = run(&mut terminal, &mut app);
    ratatui::restore();
    if vt {
        theme::reset_vt_palette();
    }
    result?;

    if let Some(msg) = app.exit_message() {
        println!("{msg}");
    }
    Ok(())
}

fn run(terminal: &mut ratatui::DefaultTerminal, app: &mut app::App) -> io::Result<()> {
    let tick = Duration::from_millis(80);
    let mut last = Instant::now();
    while !app.should_quit() {
        terminal.draw(|f| ui::draw(f, app))?;
        // a PAM message is on screen now: acknowledge it (this may block
        // while PAM waits, e.g. for a security key touch)
        app.pump();
        if app.should_quit() {
            break;
        }
        if event::poll(tick.saturating_sub(last.elapsed()))? {
            if let Event::Key(k) = event::read()? {
                if k.kind == KeyEventKind::Press {
                    app.on_key(k);
                }
            }
        }
        if last.elapsed() >= tick {
            app.on_tick();
            last = Instant::now();
        }
    }
    Ok(())
}
