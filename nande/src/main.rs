//! NaNDE: a Wayland desktop where everything but the apps is ASCII.

mod about;
mod account;
mod firewall;
mod power;
mod syspage;
mod users;
mod vpn;
mod annotate;
mod brain;
mod fingerprint;
mod calc;
mod units;
mod portal2;
mod clock;
mod calendar;
mod claude;
mod config;
mod crash;
#[cfg(any(test, fuzzing))]
mod fuzz;
mod dropdown;
mod editor;
mod imageview;
mod picfmt;
mod thumbs;
mod nameindex;
mod files;
mod disks;
mod displays;
mod dnd;
mod emoji;
mod gamma;
mod printers;
mod theme;
mod perf;
mod tasks;
mod sysmon;
mod tags;
mod treesit;
mod apps;
mod disktool;
mod archive;
mod fontview;
mod tour;
mod ipc;
mod polkit;
mod portal;
mod pwcast;
mod colormgmt;
mod toplevel_drag;
mod profiles;
mod record;
mod mpris;
mod outman;
mod screensaver;
mod viz;
mod windows;
mod cursors;
mod capture;
mod center;
mod idle;
mod protocols;
mod apply;
mod apptheme;
mod autostart;
mod overview;
mod shot;
mod desktop;
mod figlet;
mod segclock;
mod defaults;
mod session;
mod shortcuts;
mod syncobj;
mod syntax;
mod tearing;
mod settings;
mod switcher;
mod weather;
mod wallpaper;
mod grid;
mod guard;
mod i18n;
mod handlers;
mod input;
mod launcher;
mod layers;
mod layout;
mod lease;
mod lock;
mod media;
mod net;
mod netmount;
mod pam;
mod notify;
mod osk;
mod access;
mod keynav;
mod overlay;
mod tray;
mod ui;
mod render;
mod state;
mod stats;
mod udev;
mod updates;
mod winit;
mod xwayland;
mod xdg;
mod desk;
mod daily;
mod reminders;
mod kanban;
mod notes;
mod clocks;
mod drawers;
mod sessionlock;
mod security;
mod timing;
mod toplevels;
mod extworkspace;
mod imagecopy;
mod graph;
mod tablet;
mod vpointer;
mod tseat;
mod seat;
mod headless;
mod vnc;

use std::time::Duration;

use smithay::reexports::{
    calloop::{
        channel,
        timer::{TimeoutAction, Timer},
        EventLoop,
    },
    wayland_server::Display,
};

use state::{Config, Nan};

const HELP: &str = "\
nande - NaN desktop environment

usage: nande [-c COMMAND]...
       nande --headless [--size WxH] [--vnc SOCKET|none] [-c COMMAND]...
       nande msg REQUEST   (nande msg help)
       nande autostart [user|all]   list XDG autostart entries (starts nothing)
       nande check         check config.toml (and the theme it names)

  -c COMMAND   run COMMAND at startup (repeatable)
  --headless   no monitor: one virtual screen for remote viewers, drawn on a
               GPU render node; starts locked (see docs/REMOTE.md)
  --size WxH   the headless screen's size (default 1280x800)
  --vnc PATH   the headless VNC socket (default $XDG_RUNTIME_DIR/<display>-vnc.sock,
               mode 0600, never TCP); none: no VNC server
  -h, --help   show this help

env:
  NANDE_MOD        super | alt    (default: alt when nested, super on tty)
  NANDE_TERMINAL   terminal command (default: kitty, then alacritty, foot, nanterm)
  NANDE_FONT       path to a monospace .ttf
  NANDE_FONT_SIZE  pixels (default 24 for VT323, else 16)
  NANDE_XKB_LAYOUT keyboard layout (default: XKBLAYOUT from /etc/vconsole.conf)
  NANDE_DRM_DEVICE GPU to use on the TTY, e.g. /dev/dri/card1 (must be on the session's seat)
  NANDE_RENDER_NODE render node for --headless (default: the first /dev/dri/renderD*)";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        // stderr, plus the last lines in memory for a crash report
        .with_writer(crash::LogTee)
        .init();

    install_crash_hook();

    let mut autostart = Vec::new();
    let mut headless: Option<headless::Options> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            // nande msg <request>: talk to the running session
            "msg" => ipc::client(args.collect()),
            // nande check: read config.toml the way the session does and report
            "check" => {
                let path = config::path();
                let result = config::read_file().and_then(|f| {
                    if let Some(t) = &f.general.theme {
                        theme::load(Some(t))?;
                    }
                    Config::build(&f, false).map(|_| ())
                });
                return match result {
                    Ok(()) => {
                        for note in config::take_migration_notes() {
                            println!("note: {note}");
                        }
                        println!("{}: ok", path.display());
                        Ok(())
                    }
                    Err(e) => {
                        // TOML errors already name the file
                        let shown = path.display().to_string();
                        if e.starts_with(&shown) {
                            eprintln!("{e}");
                        } else {
                            eprintln!("{shown}: {e}");
                        }
                        std::process::exit(1);
                    }
                };
            }
            // nande autostart [user|all]: list what XDG autostart would start, start nothing
            "autostart" => {
                let mode = args.next().unwrap_or_else(|| "user".into());
                for (name, cmd) in autostart::commands(&mode) {
                    println!("{name:40} {cmd}");
                }
                return Ok(());
            }
            "-c" | "--command" => autostart.extend(args.next()),
            "--headless" => {
                headless.get_or_insert_with(Default::default);
            }
            "--size" => {
                let v = args.next().unwrap_or_default();
                let (w, h) = headless::parse_size(&v).ok_or_else(|| format!("--size: '{v}' is not WxH (64 to 8192)"))?;
                let o = headless.get_or_insert_with(Default::default);
                (o.width, o.height) = (w, h);
            }
            "--vnc" => {
                let v = args.next().ok_or("--vnc needs a socket path or none")?;
                let o = headless.get_or_insert_with(Default::default);
                o.vnc_default = false;
                o.vnc = (v != "none").then(|| v.into());
            }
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
    NESTED.store(nested, std::sync::atomic::Ordering::Relaxed);
    // a broken file must not keep the session from starting: fall back to defaults and say so
    let mut config_error = None;
    let file = config::read_file().unwrap_or_else(|e| {
        config_error = Some(e);
        config::File::default()
    });
    let config = Config::build(&file, nested).unwrap_or_else(|e| {
        config_error = Some(e);
        Config::build(&config::File::default(), nested).expect("default config")
    });
    config.export_env();
    // one cursor everywhere: the same pixel art as an Xcursor theme for apps
    // that draw their own (GTK3 reads gsettings, Qt and X11 the environment)
    match cursors::write_theme() {
        Ok(dir) => {
            tracing::info!("cursor theme {}", dir.display());
            // SAFETY: still single-threaded here: no other thread reads the environment yet
            unsafe {
                std::env::set_var("XCURSOR_THEME", cursors::THEME);
                std::env::set_var("XCURSOR_SIZE", cursors::NOMINAL.to_string());
            }
            if !nested {
                let size = cursors::NOMINAL.to_string();
                for (key, val) in [("cursor-theme", cursors::THEME), ("cursor-size", size.as_str())] {
                    let _ = std::process::Command::new("gsettings")
                        .args(["set", "org.gnome.desktop.interface", key, val])
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                        .map(|mut c| std::thread::spawn(move || c.wait()));
                }
            }
        }
        Err(e) => tracing::warn!("cursor theme not written: {e}"),
    }
    let font_px = config.font_px();
    // before any app starts, so they all pick it up
    if let Err(e) = theme::set(config.general.theme.as_deref()) {
        tracing::warn!("{e}");
    }
    apptheme::LIVE.store(!nested, std::sync::atomic::Ordering::Relaxed);
    apptheme::apply(config.general.theme_apps, config.general.font.as_deref().map(|f| (f, font_px * 0.75)));
    autostart.splice(0..0, config.autostart.iter().cloned());

    let mut event_loop: EventLoop<Nan> = EventLoop::try_new()?;
    let display: Display<Nan> = Display::new()?;
    let mut state = Nan::new(&mut event_loop, display, config);
    state.font_px = font_px;
    state.font_px_default = font_px;

    if let Some(opts) = &headless {
        headless::init(&mut event_loop, &mut state, font_px, opts)?;
    } else if nested {
        winit::init(&mut event_loop, &mut state, font_px)?;
    } else {
        udev::init(&mut event_loop, &mut state, font_px)?;
    }

    // children talk to us, not to the parent session
    std::env::set_var("WAYLAND_DISPLAY", &state.socket_name);
    std::env::remove_var("DISPLAY");
    std::env::set_var("XDG_SESSION_TYPE", "wayland");
    if let Some(x) = xwayland::set(xwayland::Mode::parse(state.config.general.xwayland.as_deref())) {
        std::env::set_var("DISPLAY", x);
    }
    std::env::set_var("XDG_CURRENT_DESKTOP", "NaNDE");
    std::env::set_var("XDG_SESSION_DESKTOP", "nande");
    tracing::info!("listening on {:?}", state.socket_name);

    // nande msg
    let (ipc_tx, ipc_rx) = channel::channel::<ipc::Request>();
    let ipc_path = ipc::socket_path(&state.socket_name.to_string_lossy());
    match ipc::serve(ipc_path.clone(), ipc_tx) {
        Ok(()) => std::env::set_var("NANDE_SOCKET", &ipc_path),
        Err(e) => tracing::warn!("ipc socket {}: {e}", ipc_path.display()),
    }
    event_loop.handle().insert_source(ipc_rx, |event, _, state: &mut Nan| {
        if let channel::Event::Msg(req) = event {
            let answer = state.ipc(&req.line);
            let _ = req.reply.send(answer);
        }
    })?;

    if !nested {
        // the keyring: PAM unlocked it at login (pam_gnome_keyring); join it,
        // or start it locked so apps can ask for its password
        if let Ok(out) = std::process::Command::new("gnome-keyring-daemon").args(["--start", "--components=secrets"]).output() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if let Some((k, v)) = line.split_once('=') {
                    std::env::set_var(k, v);
                }
            }
        }
        // let D-Bus/systemd-activated services (portals, notifications) find us
        // then start nande-session.target, which pulls in graphical-session.target
        // and whatever user units want it (bars, applets); a system without
        // systemd still gets the D-Bus part
        // a headless session leaves the user manager's environment and
        // targets alone: a session on the local screen may be using them
        if headless.is_none() {
            state.spawn(&["sh".into(), "-c".into(), session::SESSION_START.into()]);
        }
        // under systemd (nande.service, Type=notify): up and serving
        session::notify("READY=1");
    }

    // notifications
    let (tx, rx) = channel::channel();
    event_loop.handle().insert_source(rx, |event, _, state: &mut Nan| {
        if let channel::Event::Msg(m) = event {
            state.notification(m);
        }
    })?;
    // a nested session leaves the session bus names to the real one
    // (NANDE_DBUS=1 with dbus-run-session for tests)
    let own_bus = !nested || std::env::var_os("NANDE_DBUS").is_some();
    if own_bus {
        match notify::start(tx) {
            Ok(conn) => state.notify_conn = Some(conn),
            Err(e) => tracing::warn!("notifications disabled: {e}"),
        }
    }

    // "show in folder" and the portal's open / save dialogs, in the files panel
    {
        let (tx, rx) = channel::channel::<xdg::Msg>();
        event_loop.handle().insert_source(rx, |event, _, state: &mut Nan| {
            if let channel::Event::Msg(m) = event {
                state.xdg_msg(m);
            }
        })?;
        if own_bus {
            state.xdg_conns = xdg::start(tx);
        }
    }
    daily::start(state.config.general.daily_book.as_deref());

    // clipboard history: text read from clients on worker threads
    let (clip_tx, clip_rx) = channel::channel::<String>();
    event_loop.handle().insert_source(clip_rx, |event, _, state: &mut Nan| {
        if let channel::Event::Msg(text) = event {
            state.remember_clip(text);
        }
    })?;
    state.clip_tx = Some(clip_tx);

    // now playing
    mpris::start(state.mpris.clone());
    // video players and browsers ask to keep the screen on over D-Bus
    // polkit agent: password dialogs for pkexec and friends
    {
        let (tx, rx) = channel::channel::<polkit::Event>();
        state.polkit_tx = Some(tx.clone());
        if !nested || std::env::var_os("NANDE_POLKIT").is_some() {
            polkit::start(tx);
        }
        event_loop.handle().insert_source(rx, |event, _, state: &mut Nan| {
            if let channel::Event::Msg(e) = event {
                state.polkit_event(e);
            }
        })?;
    }
    printers::start(state.printing.clone());
    if !nested {
        updates::start(state.updates.clone());
    }
    // removable disks: mount and tell
    if state.config.general.automount.unwrap_or(true) && (!nested || std::env::var_os("NANDE_DISKS").is_some()) {
        let (tx, rx) = channel::channel::<disks::Event>();
        disks::start(tx);
        event_loop.handle().insert_source(rx, |event, _, state: &mut Nan| {
            if let channel::Event::Msg(e) = event {
                match e {
                    disks::Event::Mounted { label, path, size } => {
                        let size = if size > 0 { format!("  ({})", files::human(size)) } else { String::new() };
                        state.toast("disk", &format!("{label}{size}\nmounted at {path}\nmod+e to browse"), false);
                    }
                    disks::Event::Failed { label, error } => state.toast("disk", &format!("{label}: could not mount\n{error}"), true),
                    disks::Event::Removed { label } => state.toast("disk", &format!("{label} removed"), false),
                }
            }
        })?;
    }
    if !nested || std::env::var_os("NANDE_SCREENSAVER").is_some() {
        screensaver::start(state.dbus_inhibits.clone());
    }

    // system tray: StatusNotifierWatcher; menus come back over a channel
    let (tray_tx, tray_rx) = channel::channel::<(String, tray::MenuNode)>();
    event_loop.handle().insert_source(tray_rx, |event, _, state: &mut Nan| {
        if let channel::Event::Msg((key, root)) = event {
            state.tray_menu_loaded(key, root);
        }
    })?;
    if own_bus {
        let slot = state.tray.clone();
        std::thread::spawn(move || tray::start(slot, tray_tx));
    }

    // logind: lock before sleep, `loginctl lock-session`
    let (logind_tx, logind_rx) = channel::channel();
    event_loop.handle().insert_source(logind_rx, |event, _, state: &mut Nan| {
        if let channel::Event::Msg(e) = event {
            state.logind_event(e);
        }
    })?;
    if state.session.is_some() {
        idle::watch_logind(logind_tx);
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
    // otherwise say so (mod+shift+r restarts; programs start again where they were)
    let exe = std::env::current_exe().ok();
    let built = exe.as_ref().and_then(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    let mut announced = false;

    // once a second: stats; four times a second: notification expiry
    let mut tick = 0u32;
    event_loop.handle().insert_source(Timer::immediate(), move |_, _, state: &mut Nan| {
        if tick.is_multiple_of(4) {
            state.stats.sample();
            state.check_config();
            state.claude_tick();
            state.idle_tick();
            state.battery_tick();
            let due = {
                let w = state.weather.lock().unwrap();
                !w.busy && w.data.as_ref().is_none_or(|d| d.fetched.elapsed() > weather::REFRESH)
                    // after an error, retry every minute
                    && (w.error.is_none() || tick.is_multiple_of(240))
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
                // an open panel (the editor's unsaved text above all) waits:
                // the restart happens once it is closed
                let busy = state.modal_open() || state.editor.is_some();
                if empty && state.lock.is_none() {
                    if !busy {
                        state.restart = true;
                        state.loop_signal.stop();
                    }
                } else {
                    announced = true;
                    let m = state.config.modkey.label();
                    state.notification(notify::Msg::Show(notify::Notification {
                        id: u32::MAX - 1,
                        app: "nande".into(),
                        summary: "new build installed".into(),
                        body: format!("{m}+shift+r restarts NaNDE (programs reopen where they were; save your work first)"),
                        critical: false,
                        created: std::time::Instant::now(),
                        expires: None,
                        actions: Vec::new(),
                        desktop_entry: None,
                        value: None,
                    }));
                }
            }
        }
        tick = tick.wrapping_add(1);
        state.expire_notifications();
        if state.outman.dirty {
            state.outman_refresh();
        }
        state.sync_toplevel_list();
        state.sync_toplevels();
        state.sync_workspaces();
        state.image_copy_tick();
        state.night_light_tick();
        state.recording_tick();
        state.files_tick();
        state.drawer_tick();
        state.lock_watch();
        state.release_hidden();
        state.quit_tick();
        state.desk_tick();
        state.editor_tick();
        state.image_tick();
        if state.image_view.as_ref().is_some_and(|v| v.animating()) && !state.gif_timer {
            state.gif_timer = true;
            // a GIF plays on its own fast timer, gone with the animation
            let _ = state.loop_handle.insert_source(Timer::from_duration(Duration::from_millis(20)), |_, _, state: &mut Nan| {
                if state.image_view.as_ref().is_some_and(|v| v.animating()) {
                    state.image_tick();
                    TimeoutAction::ToDuration(Duration::from_millis(20))
                } else {
                    state.gif_timer = false;
                    TimeoutAction::Drop
                }
            });
        }
        state.tasks_tick();
        state.app_tick();
        state.printers_tick();
        state.displays_tick();
        TimeoutAction::ToDuration(Duration::from_millis(250))
    })?;

    // the timer and the alarm's ring
    event_loop.handle().insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, state: &mut Nan| {
        state.clocks_tick();
        TimeoutAction::ToDuration(Duration::from_secs(1))
    })?;

    // reminders: a look every 5 seconds
    event_loop.handle().insert_source(Timer::from_duration(Duration::from_secs(5)), |_, _, state: &mut Nan| {
        state.reminders_tick();
        TimeoutAction::ToDuration(Duration::from_secs(5))
    })?;

    // the desktop graph's simulation: 30 steps a second while it moves
    event_loop.handle().insert_source(Timer::from_duration(Duration::from_millis(33)), |_, _, state: &mut Nan| {
        state.graph_step();
        TimeoutAction::ToDuration(Duration::from_millis(33))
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
            if v.contains("lockmedia") {
                // a player and two notifications that came while locked
                let mut p = mpris::Player::default();
                p.bus = "demo".into();
                p.identity = "mpv".into();
                p.playing = true;
                p.title = "Gymnopédie No.1".into();
                p.artist = "Erik Satie".into();
                let mut m = state.mpris.lock().unwrap();
                m.players.push(p);
                m.active = Some("demo".into());
                drop(m);
                for id in [9001, 9002] {
                    state.history.push(notify::Notification {
                        id,
                        app: "mail".into(),
                        summary: "x".into(),
                        body: String::new(),
                        critical: false,
                        created: std::time::Instant::now(),
                        expires: None,
                        actions: Vec::new(),
                        desktop_entry: None,
                        value: None,
                    });
                }
            }
        }
        state.help = v.contains("help");
        if v.contains("zoom") {
            state.zoom = 2.0;
            state.pointer_loc = (640.0, 400.0).into();
        }
        if v.contains("shotnow") {
            event_loop.handle().insert_source(Timer::from_duration(Duration::from_secs(2)), |_, _, state: &mut Nan| {
                state.screenshot(shot::Kind::Screen);
                TimeoutAction::Drop
            })?;
        }
        if v.contains("switcher") {
            event_loop.handle().insert_source(Timer::from_duration(Duration::from_secs(4)), |_, _, state: &mut Nan| {
                state.switcher_step(false);
                TimeoutAction::Drop
            })?;
        }
        if v.contains("scratch") {
            event_loop.handle().insert_source(Timer::from_duration(Duration::from_secs(2)), |_, _, state: &mut Nan| {
                state.toggle_scratch();
                TimeoutAction::Drop
            })?;
        }
        if v.contains("mediapanel") {
            state.drop = Some(dropdown::Drop::Media);
            state.drop_x = state.screens[0].cols - 50;
        }
        if v.contains("claudepanel") {
            state.drop = Some(dropdown::Drop::Claude);
            state.drop_x = state.screens[0].cols - 30;
        }
        if v.contains("traymenu") {
            event_loop.handle().insert_source(Timer::from_duration(Duration::from_secs(4)), |_, _, state: &mut Nan| {
                let key = state.tray.lock().unwrap().items.first().map(|i| i.key.clone());
                if let Some(key) = key {
                    state.tray_anchor = state.screens[0].cols - 40;
                    tray::open_menu(state.tray.clone(), key, 0, 0);
                }
                TimeoutAction::Drop
            })?;
        }
        if v.contains("barscroll") {
            // after the bar is drawn: the pointer on a workspace number, two wheel steps down
            let t = smithay::reexports::calloop::timer::Timer::from_duration(std::time::Duration::from_secs(2));
            let _ = event_loop.handle().insert_source(t, |_, _, state: &mut Nan| {
                let hit = state.bar_hits.borrow().iter().find(|h| matches!(h.3, state::BarHit::Workspace(_))).map(|h| h.1);
                if let Some(col) = hit {
                    state.pointer_loc = ((col as f64 + 0.5) * state.cell_w as f64, 2.0).into();
                    state.bar_scroll(15.0);
                    state.bar_scroll(7.0);
                    state.bar_scroll(8.0);
                }
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            });
        }
        if v.contains("filesclick") {
            // double click the second row: into that folder
            let t = smithay::reexports::calloop::timer::Timer::from_duration(std::time::Duration::from_secs(3));
            let _ = event_loop.handle().insert_source(t, |_, _, state: &mut Nan| {
                let hit = state.files.as_ref().and_then(|f| f.hits.borrow().iter().find(|h| h.1 == files::Hit::Row(1)).map(|h| h.0));
                if let Some(r) = hit {
                    state.pointer_loc = ((r.x as f64 + 2.5) * state.cell_w as f64, (r.y as f64 + 0.5) * state.cell_h as f64).into();
                    state.files_click(0x110);
                    state.files_click(0x110);
                }
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            });
        }
        if v.contains("setclick") {
            // click the value of the first setting: tap to click flips
            let t = smithay::reexports::calloop::timer::Timer::from_duration(std::time::Duration::from_secs(3));
            let _ = event_loop.handle().insert_source(t, |_, _, state: &mut Nan| {
                let hit = state.settings.as_ref().and_then(|s| s.hits.borrow().iter().find(|h| h.1 == 0 && h.2).map(|h| h.0));
                if let Some(r) = hit {
                    state.pointer_loc = ((r.x as f64 + 1.5) * state.cell_w as f64, (r.y as f64 + 0.5) * state.cell_h as f64).into();
                    state.settings_click(0x110);
                }
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            });
        }
        if let Some(path) = v.split_whitespace().find_map(|w| w.strip_prefix("image=")) {
            state.open_image(std::path::Path::new(path));
            if v.contains("imark") {
                // draw one of each mark once the picture is in
                if let Some(iv) = state.image_view.as_mut() {
                    iv.mark_next = true;
                }
                let t = smithay::reexports::calloop::timer::Timer::from_duration(std::time::Duration::from_millis(1500));
                let _ = event_loop.handle().insert_source(t, |_, _, state: &mut Nan| {
                    use smithay::input::keyboard::Keysym as K;
                    let screen = state.screens.first().map(|s| s.size).unwrap_or((1600, 900));
                    let Some(v) = state.image_view.as_mut() else { return TimeoutAction::Drop };
                    let (w, h) = (screen.0 as f64, screen.1 as f64);
                    v.mark_button(true, screen, (w * 0.30, h * 0.25));
                    v.mark_button(false, screen, (w * 0.55, h * 0.45));
                    v.mark_key(K::NoSymbol, Some('2'));
                    v.mark_button(true, screen, (w * 0.56, h * 0.47));
                    v.mark_button(false, screen, (w * 0.80, h * 0.65));
                    v.mark_key(K::NoSymbol, Some('4'));
                    v.mark_button(true, screen, (w * 0.10, h * 0.60));
                    v.mark_button(false, screen, (w * 0.40, h * 0.80));
                    v.mark_key(K::NoSymbol, Some('3'));
                    v.mark_key(K::NoSymbol, Some('c'));
                    v.mark_button(true, screen, (w * 0.56, h * 0.70));
                    for c in "burası önemli".chars() {
                        v.mark_key(K::NoSymbol, Some(c));
                    }
                    v.mark_key(K::Return, None);
                    v.mark_key(K::NoSymbol, Some('2'));
                    v.mark_button(true, screen, (w * 0.2, h * 0.1));
                    TimeoutAction::Drop
                });
            }
        }
        if let Some(path) = v.split_whitespace().find_map(|w| w.strip_prefix("edit=")) {
            state.open_editor(Some(path.into()));
            if v.contains("edwrap") {
                use smithay::input::keyboard::Keysym as K;
                state.editor_key(K::l, None, true, false);
                state.editor_key(K::period, None, true, false);
            }
        }
        if v.contains("edtype") {
            // type into the editor, select a word, find, save
            let t = smithay::reexports::calloop::timer::Timer::from_duration(std::time::Duration::from_secs(2));
            let _ = event_loop.handle().insert_source(t, |_, _, state: &mut Nan| {
                use smithay::input::keyboard::Keysym as K;
                for c in "fn main() {".chars() {
                    state.editor_key(K::NoSymbol, Some(c), false, false);
                }
                state.editor_key(K::Return, None, false, false);
                for c in "println!(\"hello, world\");".chars() {
                    state.editor_key(K::NoSymbol, Some(c), false, false);
                }
                state.editor_key(K::Return, None, false, false);
                state.editor_key(K::NoSymbol, Some('}'), false, false);
                state.editor_key(K::Up, None, false, false);
                state.editor_key(K::Home, None, false, false);
                for _ in 0..8 {
                    state.editor_key(K::Right, None, false, true);
                }
                state.editor_key(K::s, None, true, false);
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            });
        }
        if v.contains("weatherclick") {
            // click the weather on the bar once it has loaded
            let t = smithay::reexports::calloop::timer::Timer::from_duration(std::time::Duration::from_secs(6));
            let _ = event_loop.handle().insert_source(t, |_, _, state: &mut Nan| {
                let hit = state.bar_hits.borrow().iter().find(|h| h.3 == state::BarHit::Weather).map(|h| h.1);
                if let Some(x) = hit {
                    state.pointer_loc = ((x as f64 + 0.5) * state.cell_w as f64, 0.5 * state.cell_h as f64).into();
                    state.bar_click(0x110);
                }
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            });
        }
        if v.contains("overclick") {
            // click the first window row of workspace 3 in the overview
            let t = smithay::reexports::calloop::timer::Timer::from_duration(std::time::Duration::from_secs(6));
            let _ = event_loop.handle().insert_source(t, |_, _, state: &mut Nan| {
                let hit = state.overview_hits.borrow().iter().find(|h| h.1 == 2 && h.2 == Some(0)).map(|h| h.0);
                if let Some(r) = hit {
                    state.pointer_loc = ((r.x as f64 + 2.5) * state.cell_w as f64, (r.y as f64 + 0.5) * state.cell_h as f64).into();
                    state.overview_click();
                }
                smithay::reexports::calloop::timer::TimeoutAction::Drop
            });
        }
        if v.contains("pick") {
            // a pixel of the bar frame (#1d3a27)
            state.pointer_loc = (55.0, 1.0).into();
            state.pick_click();
        }
        if v.contains("displays") {
            state.displays = Some(displays::Displays::open(&state));
            // "displays keep": apply what is there and keep it (writes [[output]])
            if v.contains("keep") {
                state.displays_key(smithay::input::keyboard::Keysym::Return);
                state.displays_key(smithay::input::keyboard::Keysym::Return);
            }
        }
        if v.contains("tasks") {
            state.tasks = Some(tasks::Tasks::open());
        }
        if v.contains("files") {
            let dir = v.split("dir=").nth(1).map(|d| std::path::PathBuf::from(d.split_whitespace().next().unwrap_or("")));
            let mut f = files::Files::open(dir);
            if v.contains("ftabs") {
                f.new_tab();
                f.go(files::home().join("Pictures"));
            }
            if v.contains("fsizes") {
                f.toggle_usage();
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            f.sel = v.split("sel=").nth(1).and_then(|n| n.split_whitespace().next()?.parse().ok()).unwrap_or(3);
            if let Some(name) = v.split("view=").nth(1).and_then(|n| n.split_whitespace().next()) {
                if let Ok(mut viewer) = files::Viewer::open(f.dir.join(name)) {
                    viewer.search = Some("pub fn".into());
                    viewer.top = 0;
                    viewer.hits = viewer.lines.iter().enumerate().filter(|(_, l)| l.contains("pub fn")).map(|(i, _)| i).collect();
                    f.viewer = Some(viewer);
                }
            }
            if v.contains("recent") {
                f.show_recent();
            }
                        if let Some(q) = v.split("find=").nth(1).and_then(|q| q.split_whitespace().next()) {
                f.start_find(q.to_string());
            }
                        if v.contains("openwith") {
                if let Some(path) = f.selected_path() {
                    let apps = launcher::handlers("image/png");
                    f.open_with = Some(files::OpenWith { path, mime: "image/png".into(), apps, sel: 1 });
                }
            }
            state.files = Some(f);
        }
        if v.contains("overview") {
            state.overview = Some(overview::Overview { ws: 0, win: 0 });
        }
        if v.contains("settings") {
            let mut s = settings::Settings::open();
            if let Some(n) = v.split("sel=").nth(1).and_then(|n| n.split_whitespace().next()?.parse().ok()) {
                s.sel = n;
            }
            if let Some(name) = v.split("sub=").nth(1).and_then(|n| n.split_whitespace().next()) {
                s.open_sub(name, state.config.modkey);
            }
            state.settings = Some(s);
            profiles::refresh(state.profiles.clone());
        }
        if v.contains("clip") {
            state.clip_panel = Some(0);
        }
        if v.contains("center") {
            state.center = Some(0);
        }
        if v.contains("power") {
            state.power = Some(2);
            profiles::refresh(state.profiles.clone());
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

    state.apply_config(None);
    if tour::at_start(nested) {
        state.tour = Some(tour::Tour::default());
    }
    if let Some(msg) = take_crash_marker() {
        state.toast("NaNDE crashed last time", &format!("{msg}\nlog: ~/.local/state/nande/crash.log"), true);
    }
    state.announce_recoverable();
    state.announce_migration();
    if let Some(e) = config_error {
        state.toast("config error", &format!("{e}\nusing defaults"), true);
    }

    for cmd in autostart {
        state.spawn(&["/bin/sh".into(), "-c".into(), cmd]);
    }
    // XDG autostart (~/.config/autostart, and /etc/xdg/autostart with "all")
    let mode = state.config.general.xdg_autostart.clone().unwrap_or_else(|| "off".into());
    if mode != "off" && !nested {
        for (name, cmd) in autostart::commands(&mode) {
            tracing::info!("autostart {name}: {cmd}");
            state.spawn(&["/bin/sh".into(), "-c".into(), cmd]);
        }
    }

    // after a restart: the programs that were open come back
    if let Some(saved) = session::take() {
        state.restore_session(saved);
    }

    event_loop.run(None, &mut state, |state| state.close_failed_panels())?;
    xwayland::stop();
    // quitting or restarting with unsaved editor text: keep it aside
    for e in state.editor.iter_mut().chain(state.editor_tabs.iter_mut()) {
        e.write_recovery();
    }
    if state.restart {
        state.save_session();
        tracing::info!("restarting into the installed binary");
        std::process::exit(75);
    }
    Ok(())
}

/// Set once a nested (test) session knows it is one: it keeps its state apart.
pub static NESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn state_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/state"));
    // a nested session must not touch the real one's float memory, history or crash marker
    if NESTED.load(std::sync::atomic::Ordering::Relaxed) {
        return base.join("nande/nested");
    }
    base.join("nande")
}

/// A panic writes a report to crashes/, a crash.log entry and a marker;
/// the next start shows what happened (see crash.rs).
fn install_crash_hook() {
    crash::install();
}

fn take_crash_marker() -> Option<String> {
    let p = state_dir().join("crashed");
    let msg = std::fs::read_to_string(&p).ok()?;
    let _ = std::fs::remove_file(&p);
    Some(msg.lines().next().unwrap_or("unknown error").chars().take(160).collect())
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
