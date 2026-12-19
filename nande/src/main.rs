//! NaNDE: a Wayland desktop where everything but the apps is ASCII.

mod brain;
mod calendar;
mod desktop;
mod figlet;
mod weather;
mod wallpaper;
mod grid;
mod handlers;
mod input;
mod launcher;
mod layout;
mod lock;
mod media;
mod net;
mod pam;
mod notify;
mod overlay;
mod render;
mod state;
mod stats;
mod udev;
mod winit;
mod xwayland;

use std::time::Duration;

use smithay::reexports::{
    calloop::{
        channel,
        timer::{TimeoutAction, Timer},
        EventLoop,
    },
    wayland_server::Display,
};

use state::{Config, ModKey, Nan};

const HELP: &str = "\
nande - NaN desktop environment

usage: nande [-c COMMAND]...

  -c COMMAND   run COMMAND at startup (repeatable)
  -h, --help   show this help

env:
  NANDE_MOD        super | alt    (default: alt when nested, super on tty)
  NANDE_TERMINAL   terminal command (default: kitty, then alacritty, foot)
  NANDE_FONT       path to a monospace .ttf
  NANDE_FONT_SIZE  pixels (default 24 for VT323, else 16)
  NANDE_XKB_LAYOUT keyboard layout (default: XKBLAYOUT from /etc/vconsole.conf)
  NANDE_DRM_DEVICE GPU to use on the TTY, e.g. /dev/dri/card1";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let mut autostart = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-c" | "--command" => autostart.extend(args.next()),
            // nande --preview-wallpaper out.ppm [WxH]: render the ASCII wallpaper without a session
            "--preview-wallpaper" => {
                let out = args.next().ok_or("--preview-wallpaper needs an output path")?;
                let (w, h) = args
                    .next()
                    .and_then(|s| s.split_once('x').map(|(a, b)| (a.parse().ok(), b.parse().ok())))
                    .and_then(|(a, b)| Some((a?, b?)))
                    .unwrap_or((1920, 1080));
                return preview_wallpaper(&out, w, h);
            }
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(());
            }
            other => {
                eprintln!("nande: unknown argument '{other}'\n\n{HELP}");
                std::process::exit(2);
            }
        }
    }

    let nested = std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
    let modkey = match std::env::var("NANDE_MOD").as_deref() {
        Ok("super") => ModKey::Super,
        Ok("alt") => ModKey::Alt,
        _ if nested => ModKey::Alt,
        _ => ModKey::Super,
    };
    let font_px = std::env::var("NANDE_FONT_SIZE")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(grid::default_px);
    let (xkb_layout, xkb_variant, xkb_options) = keyboard_layout();
    let config = Config {
        modkey,
        terminal: terminal_command(),
        xkb_layout,
        xkb_variant,
        xkb_options,
        brain: std::env::var("NANDE_BG").is_ok_and(|v| v == "brain"),
    };

    let mut event_loop: EventLoop<Nan> = EventLoop::try_new()?;
    let display: Display<Nan> = Display::new()?;
    let mut state = Nan::new(&mut event_loop, display, config);

    if nested {
        winit::init(&mut event_loop, &mut state, font_px)?;
    } else {
        udev::init(&mut event_loop, &mut state, font_px)?;
    }

    // children talk to us, not to the parent session
    std::env::set_var("WAYLAND_DISPLAY", &state.socket_name);
    std::env::remove_var("DISPLAY");
    std::env::set_var("XDG_SESSION_TYPE", "wayland");
    if let Some(x) = xwayland::start() {
        std::env::set_var("DISPLAY", x);
    }
    std::env::set_var("XDG_CURRENT_DESKTOP", "NaNDE");
    std::env::set_var("XDG_SESSION_DESKTOP", "nande");
    tracing::info!("listening on {:?}", state.socket_name);

    if !nested {
        // let D-Bus/systemd-activated services (portals, notifications) find us
        let vars = ["WAYLAND_DISPLAY", "DISPLAY", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE", "XDG_SESSION_DESKTOP"];
        state.spawn(&std::iter::once("dbus-update-activation-environment".to_string())
            .chain(std::iter::once("--systemd".to_string()))
            .chain(vars.iter().map(|v| v.to_string()))
            .collect::<Vec<_>>());
    }

    // notifications
    let (tx, rx) = channel::channel();
    event_loop.handle().insert_source(rx, |event, _, state: &mut Nan| {
        if let channel::Event::Msg(m) = event {
            state.notification(m);
        }
    })?;
    match notify::start(tx) {
        Ok(conn) => {
            tracing::info!("notification daemon on the session bus");
            state.notify_conn = Some(conn);
        }
        Err(e) => tracing::warn!("notifications disabled: {e}"),
    }

    // lock screen: PAM results from the worker thread
    let (lock_tx, lock_rx) = channel::channel();
    event_loop.handle().insert_source(lock_rx, |event, _, state: &mut Nan| {
        if let channel::Event::Msg(r) = event {
            state.lock_result(r);
        }
    })?;
    state.lock_tx = Some(lock_tx);

    // background automaton: ~8 generations a second, only while unlocked
    event_loop.handle().insert_source(Timer::immediate(), |_, _, state: &mut Nan| {
        if state.config.brain && state.wallpaper.is_none() && state.lock.is_none() {
            for s in &mut state.screens {
                s.brain.step();
            }
        }
        TimeoutAction::ToDuration(Duration::from_millis(120))
    })?;

    // a new build installed over our binary: restart at once if nothing is open,
    // otherwise say so (mod+shift+r restarts; open windows close)
    let exe = std::env::current_exe().ok();
    let built = exe.as_ref().and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    let mut announced = false;

    // once a second: stats; four times a second: notification expiry
    let mut tick = 0u32;
    event_loop.handle().insert_source(Timer::immediate(), move |_, _, state: &mut Nan| {
        if tick % 4 == 0 {
            state.stats.sample();
            let due = {
                let w = state.weather.lock().unwrap();
                !w.busy && w.data.as_ref().is_none_or(|d| d.fetched.elapsed() > weather::REFRESH)
                    // after an error, retry every minute
                    && (w.error.is_none() || tick % 240 == 0)
            };
            if due {
                weather::refresh(state.weather.clone());
            }
            let every = Duration::from_secs(if state.net_panel.is_some() { 2 } else { 5 });
            if state.lock.is_none() && net::due(&state.net, every) {
                net::poll(state.net.clone());
            }
            let now = exe.as_ref().and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
            if !announced && built.is_some() && now.is_some() && now != built {
                let empty = state.workspaces.iter().all(|w| w.windows.is_empty()) && state.minimized.is_empty();
                if empty && state.lock.is_none() {
                    state.restart = true;
                    state.loop_signal.stop();
                } else {
                    announced = true;
                    let m = state.config.modkey.label();
                    state.notification(notify::Msg::Show(notify::Notification {
                        id: u32::MAX - 1,
                        app: "nande".into(),
                        summary: "new build installed".into(),
                        body: format!("{m}+shift+r restarts NaNDE (open windows will close)"),
                        critical: false,
                        created: std::time::Instant::now(),
                        expires: None,
                    }));
                }
            }
        }
        tick = tick.wrapping_add(1);
        state.expire_notifications();
        TimeoutAction::ToDuration(Duration::from_millis(250))
    })?;

    // dev aid: open overlays at startup for screenshots
    if let Ok(v) = std::env::var("NANDE_DEBUG_OVERLAY") {
        state.dashboard = v.contains("dashboard");
        if v.contains("lock") {
            state.lock = Some(lock::Lock::new());
            if let Some(l) = state.lock.as_mut() {
                l.input = "secret".into();
                if v.contains("lockfail") {
                    l.fails = 2;
                    l.error = Some(("Authentication failure".into(), std::time::Instant::now() - Duration::from_secs(2)));
                }
            }
        }
        state.help = v.contains("help");
        if v.contains("power") {
            state.power = Some(4);
        }
        if v.contains("net") {
            let section = if v.contains("netsound") { 2 } else if v.contains("netbt") { 1 } else { 0 };
            state.net_panel = Some(net::Panel { section, ..Default::default() });
            net::poll(state.net.clone());
        }
        if v.contains("weather") {
            state.weather_panel = true;
        }
        if v.contains("calendar") {
            let mut c = calendar::Calendar::open();
            if v.contains("calinput") {
                c.input = Some("19:30 dinner with fr".into());
            }
            state.calendar = Some(c);
        }
        if v.contains("osd") {
            *state.osd.lock().unwrap() = Some(media::Osd { label: "volume".into(), value: Some(73), muted: false, at: std::time::Instant::now() + Duration::from_secs(30) });
        }
        if v.contains("launcher") {
            let mut l = launcher::Launcher::open();
            l.query = v.split("query=").nth(1).unwrap_or("").to_string();
            l.refilter();
            state.launcher = Some(l);
        }
    }

    for cmd in autostart {
        state.spawn(&["/bin/sh".into(), "-c".into(), cmd]);
    }

    event_loop.run(None, &mut state, |_| {})?;
    if state.restart {
        tracing::info!("restarting into the installed binary");
        std::process::exit(75);
    }
    Ok(())
}

fn terminal_command() -> Vec<String> {
    if let Ok(t) = std::env::var("NANDE_TERMINAL") {
        return t.split_whitespace().map(String::from).collect();
    }
    for t in ["kitty", "alacritty", "foot"] {
        let found = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).any(|d| d.join(t).is_file()))
            .unwrap_or(false);
        if found {
            return vec![t.into()];
        }
    }
    vec!["kitty".into()]
}

/// Keyboard layout: NANDE_XKB_* env, else what localectl wrote to /etc/vconsole.conf.
fn keyboard_layout() -> (String, String, Option<String>) {
    let conf = std::fs::read_to_string("/etc/vconsole.conf").unwrap_or_default();
    let get = |key: &str, env: &str| {
        std::env::var(env).ok().or_else(|| {
            conf.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .map(|v| v.trim().trim_matches('"').to_string())
        })
    };
    (
        get("XKBLAYOUT", "NANDE_XKB_LAYOUT").unwrap_or_default(),
        get("XKBVARIANT", "NANDE_XKB_VARIANT").unwrap_or_default(),
        get("XKBOPTIONS", "NANDE_XKB_OPTIONS").filter(|s| !s.is_empty()),
    )
}

fn preview_wallpaper(out: &str, w: i32, h: i32) -> Result<(), Box<dyn std::error::Error>> {
    let path = wallpaper::find().ok_or("no wallpaper (NANDE_BG or ~/.config/nande/wallpaper.jpg)")?;
    let wp = wallpaper::Wallpaper::load(&path)?;
    let mut raster = grid::Raster::load(grid::default_px())?;
    let (cols, rows) = (w / raster.cell_w, h / raster.cell_h);
    let cells = wp.render(cols, rows, raster.cell_w, raster.cell_h);
    let mut g = grid::Grid::new(cols, rows, desktop::BG);
    cells.draw(&mut g, 0, rows);
    let (pw, ph) = (cols * raster.cell_w, rows * raster.cell_h);
    let mut buf = vec![0u8; (pw * ph * 4) as usize];
    raster.draw(&g, None, &mut buf);
    let mut ppm = format!("P6\n{pw} {ph}\n255\n").into_bytes();
    for px in buf.chunks(4) {
        ppm.extend_from_slice(&[px[2], px[1], px[0]]); // ARGB8888 little endian: B G R A
    }
    std::fs::write(out, ppm)?;
    println!("{out}: {cols}x{rows} cells from {}", path.display());
    Ok(())
}
