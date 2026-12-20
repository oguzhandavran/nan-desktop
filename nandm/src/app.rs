//! Greeter state and the greetd authentication state machine.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::art::Art;
use crate::config::Config;
use crate::guard::{self, Guard};
use crate::ipc::{AuthMessageType, Backend, Request, Response};
use crate::pattern::Pattern;
use crate::sessions::{self, Session};
use crate::system;
use crate::theme::Theme;

/// What the greeter is doing.
pub enum Mode {
    Login,
    /// Too many wrong passwords: draw the unlock pattern.
    Lockdown(Pattern),
    /// Wrong pattern (or no pattern set): wait it out.
    Locked,
}

/// The demo has no /etc/nandm/pattern: this one is "1 2 3 6 9".
pub const DEMO_PATTERN: [u8; 5] = [0, 1, 2, 5, 8];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    User,
    Pass,
    Session,
}

impl Focus {
    fn next(self) -> Self {
        match self {
            Focus::User => Focus::Pass,
            Focus::Pass => Focus::Session,
            Focus::Session => Focus::User,
        }
    }
    fn prev(self) -> Self {
        match self {
            Focus::User => Focus::Session,
            Focus::Pass => Focus::User,
            Focus::Session => Focus::Pass,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Error,
    Ok,
}

/// Extra PAM prompt after the password (OTP, "new password", ...).
pub struct Prompt {
    pub text: String,
    pub secret: bool,
    pub input: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Power {
    Suspend,
    Reboot,
    Poweroff,
}

pub struct RainDrop {
    pub x: f32,
    pub y: f32,
    pub speed: f32,
    pub len: u8,
    pub seed: u32,
}

const ARM_WINDOW: Duration = Duration::from_secs(3);

pub struct App {
    backend: Box<dyn Backend>,
    pub theme: Theme,
    pub hostname: String,
    pub users: Vec<String>,
    /// full names by login name, shown beside the user field
    pub real_names: std::collections::HashMap<String, String>,
    pub sessions: Vec<Session>,
    pub session_idx: usize,
    pub username: String,
    pub password: String,
    pub focus: Focus,
    pub prompt: Option<Prompt>,
    pub status: Option<(String, StatusKind)>,
    pub rain: Vec<RainDrop>,
    pub frame: u64,
    auth_active: bool,
    password_sent: bool,
    session_started: bool,
    power_armed: Option<(Power, Instant)>,
    rng: u64,
    quit: bool,
    exit_message: Option<String>,

    pub config: Config,
    pub art: Art,
    pub guard: Guard,
    pub mode: Mode,
    /// Last failure: (severity 1..=3, when). Drives the red effects.
    pub alarm: Option<(u8, Instant)>,
    /// Timestamp of the logged lockdown incident, shown on the lockdown screen.
    pub incident: Option<String>,
    /// Caps Lock on (polled), and the console keymap.
    pub caps: bool,
    pub keymap: Option<String>,
}

impl App {
    pub fn new(backend: Box<dyn Backend>, theme: Theme, config: Config, mut notes: Vec<String>) -> Self {
        let (art, art_err) = Art::from_setting(&config.art);
        notes.extend(art_err);
        let demo = backend.is_demo();
        let guard = if demo { Guard::default() } else { Guard::load() };
        let users = system::users();
        let sessions = sessions::load();
        let remembered = system::load_remembered();
        let username = remembered
            .user
            .or_else(|| users.first().cloned())
            .unwrap_or_default();
        let session_idx = remembered
            .session
            .and_then(|id| sessions.iter().position(|s| s.id == id))
            .unwrap_or(0);
        let focus = if username.is_empty() { Focus::User } else { Focus::Pass };
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            | 1;

        let rain_drops = if config.rain { config.rain_density } else { 0 };
        let mut app = Self {
            backend,
            theme,
            hostname: system::hostname(),
            users,
            real_names: system::real_names(),
            sessions,
            session_idx,
            username,
            password: String::new(),
            focus,
            prompt: None,
            status: None,
            rain: Vec::with_capacity(rain_drops),
            frame: 0,
            auth_active: false,
            password_sent: false,
            session_started: false,
            power_armed: None,
            rng: seed,
            quit: false,
            exit_message: None,
            config,
            art,
            guard,
            mode: Mode::Login,
            alarm: None,
            incident: None,
            caps: crate::system::caps_lock(),
            keymap: crate::system::keymap(),
        };
        for _ in 0..rain_drops {
            let mut d = app.new_drop();
            d.y = app.randf();
            app.rain.push(d);
        }
        // a lockdown survives restarts and reboots
        if app.guard.lock_remaining().is_some() {
            app.mode = Mode::Locked;
            app.alarm = Some((3, Instant::now()));
        } else if app.lock_threshold_hit() {
            app.enter_lockdown();
        }
        if let Some(n) = notes.first() {
            app.set_status(n.clone(), StatusKind::Error);
        }
        app
    }

    fn lock_threshold_hit(&self) -> bool {
        let n = self.config.security.lock_after;
        n > 0 && self.guard.failures >= n
    }

    fn pattern_available(&self) -> bool {
        self.is_demo() || guard::pattern_configured()
    }

    fn enter_lockdown(&mut self) {
        if self.pattern_available() {
            self.mode = Mode::Lockdown(Pattern::new());
            self.set_status("draw the unlock pattern", StatusKind::Error);
        } else {
            // nothing to unlock with: a timed lock, then one more try
            let s = &self.config.security;
            let secs = self.guard.pattern_failed(s.lockout_secs, s.lockout_max_secs);
            self.mode = Mode::Locked;
            self.set_status(format!("no unlock pattern set - locked for {secs}s"), StatusKind::Error);
        }
        self.alarm = Some((3, Instant::now()));
    }

    fn beep(&self) {
        if self.config.security.beep {
            use std::io::Write;
            let mut out = std::io::stdout();
            let _ = out.write_all(b"\x07");
            let _ = out.flush();
        }
    }

    pub fn is_demo(&self) -> bool {
        self.backend.is_demo()
    }
    pub fn should_quit(&self) -> bool {
        self.quit
    }
    pub fn exit_message(&self) -> Option<&str> {
        self.exit_message.as_deref()
    }
    pub fn session(&self) -> &Session {
        &self.sessions[self.session_idx]
    }

    // ---------- input ----------

    pub fn on_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::F(2) => return self.cycle_session(1),
            KeyCode::F(10) => return self.power(Power::Suspend),
            KeyCode::F(11) => return self.power(Power::Reboot),
            KeyCode::F(12) => return self.power(Power::Poweroff),
            // quitting a real greeter only makes greetd restart it, so demo only
            KeyCode::Char('c') if ctrl && self.is_demo() => {
                self.quit = true;
                return;
            }
            _ => {}
        }

        match self.mode {
            Mode::Locked => return,
            Mode::Lockdown(_) => return self.pattern_key(k),
            Mode::Login => {}
        }

        if self.prompt.is_some() {
            match k.code {
                KeyCode::Enter => self.submit(),
                KeyCode::Esc => self.fail("cancelled".into(), false),
                KeyCode::Backspace => {
                    if let Some(p) = self.prompt.as_mut() {
                        p.input.pop();
                    }
                }
                KeyCode::Char('u') if ctrl => {
                    if let Some(p) = self.prompt.as_mut() {
                        p.input.clear();
                    }
                }
                KeyCode::Char(c) if !ctrl => {
                    if let Some(p) = self.prompt.as_mut() {
                        p.input.push(c);
                    }
                }
                _ => {}
            }
            return;
        }

        match k.code {
            KeyCode::Tab | KeyCode::Down => self.focus = self.focus.next(),
            KeyCode::BackTab | KeyCode::Up => self.focus = self.focus.prev(),
            KeyCode::Left => self.cycle(-1),
            KeyCode::Right => self.cycle(1),
            KeyCode::Enter => match self.focus {
                Focus::User if self.username.trim().is_empty() => {}
                Focus::User => self.focus = Focus::Pass,
                _ => self.submit(),
            },
            KeyCode::Esc => {
                self.status = None;
                self.power_armed = None;
            }
            KeyCode::Backspace => {
                if let Some(f) = self.field_mut() {
                    f.pop();
                }
            }
            KeyCode::Char('u') if ctrl => {
                if let Some(f) = self.field_mut() {
                    f.clear();
                }
            }
            KeyCode::Char(c) if !ctrl => {
                if let Some(f) = self.field_mut() {
                    f.push(c);
                }
            }
            _ => {}
        }
    }

    fn field_mut(&mut self) -> Option<&mut String> {
        match self.focus {
            Focus::User => Some(&mut self.username),
            Focus::Pass => Some(&mut self.password),
            Focus::Session => None,
        }
    }

    fn cycle(&mut self, step: isize) {
        match self.focus {
            Focus::User => self.cycle_user(step),
            Focus::Session => self.cycle_session(step),
            Focus::Pass => {}
        }
    }

    fn cycle_user(&mut self, step: isize) {
        if self.users.is_empty() {
            return;
        }
        let n = self.users.len() as isize;
        let cur = self.users.iter().position(|u| *u == self.username);
        let next = match cur {
            Some(i) => (i as isize + step).rem_euclid(n),
            None => 0,
        };
        self.username = self.users[next as usize].clone();
    }

    fn cycle_session(&mut self, step: isize) {
        let n = self.sessions.len() as isize;
        self.session_idx = (self.session_idx as isize + step).rem_euclid(n) as usize;
    }

    pub fn on_tick(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        // a few times a second is plenty for the caps lock LED
        if self.frame.is_multiple_of(8) {
            self.caps = crate::system::caps_lock();
        }
        for i in 0..self.rain.len() {
            self.rain[i].y += self.rain[i].speed;
            if self.rain[i].y > 1.2 {
                self.rain[i] = self.new_drop();
            }
        }
        if let Some((_, t)) = self.power_armed {
            if t.elapsed() > ARM_WINDOW {
                self.power_armed = None;
                self.status = None;
            }
        }
        if matches!(self.mode, Mode::Locked) && self.guard.lock_remaining().is_none() {
            if self.pattern_available() {
                self.mode = Mode::Lockdown(Pattern::new());
                self.set_status("draw the unlock pattern", StatusKind::Info);
            } else {
                // one more password attempt before the next, longer lock
                self.guard.failures = self.config.security.lock_after.saturating_sub(1);
                self.guard.save();
                self.mode = Mode::Login;
                self.alarm = None;
                self.set_status("one attempt", StatusKind::Error);
            }
        }
    }

    // ---------- lockdown ----------

    fn pattern_key(&mut self, k: KeyEvent) {
        let Mode::Lockdown(p) = &mut self.mode else { return };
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
            KeyCode::Enter => {
                if !p.complete() {
                    return self.set_status(format!("connect at least {} dots", crate::pattern::MIN_LEN), StatusKind::Error);
                }
                let path = p.path.clone();
                let ok = if self.is_demo() { path == DEMO_PATTERN } else { guard::check_pattern(&path) };
                if ok {
                    self.guard.failures = 0;
                    self.guard.pattern_failures = 0;
                    self.guard.save();
                    self.mode = Mode::Login;
                    self.alarm = None;
                    self.incident = None;
                    self.focus = Focus::Pass;
                    self.set_status("pattern accepted - enter your password", StatusKind::Ok);
                } else {
                    let s = &self.config.security;
                    let secs = self.guard.pattern_failed(s.lockout_secs, s.lockout_max_secs);
                    let user = self.username.clone();
                    if !self.is_demo() {
                        guard::log_incident(&user, &format!("wrong unlock pattern, locked {secs}s"));
                    }
                    self.mode = Mode::Locked;
                    self.alarm = Some((3, Instant::now()));
                    self.beep();
                    self.set_status(format!("WRONG PATTERN - terminal locked for {secs}s"), StatusKind::Error);
                }
            }
            _ => {}
        }
    }

    // ---------- auth ----------

    fn submit(&mut self) {
        if let Some(p) = self.prompt.take() {
            let resp = self.send(Request::PostAuthMessageResponse {
                response: Some(p.input),
            });
            return self.handle(resp);
        }
        let user = self.username.trim().to_string();
        if user.is_empty() {
            self.focus = Focus::User;
            return self.set_status("enter a username", StatusKind::Error);
        }
        if self.auth_active {
            let _ = self.backend.send(Request::CancelSession);
        }
        self.auth_active = true;
        self.password_sent = false;
        self.session_started = false;
        self.set_status("authenticating...", StatusKind::Info);
        let resp = self.send(Request::CreateSession { username: user });
        self.handle(resp);
    }

    fn send(&mut self, req: Request) -> Option<Response> {
        match self.backend.send(req) {
            Ok(r) => Some(r),
            Err(e) => {
                self.auth_active = false;
                self.session_started = false;
                self.prompt = None;
                self.set_status(format!("greetd ipc error: {e}"), StatusKind::Error);
                None
            }
        }
    }

    /// Drive greetd until it needs user input, fails, or the session starts.
    fn handle(&mut self, mut resp: Option<Response>) {
        while let Some(r) = resp.take() {
            resp = match r {
                Response::Success if self.session_started => {
                    self.finish();
                    None
                }
                Response::Success => {
                    self.session_started = true;
                    let (cmd, env) = self.session().command();
                    self.set_status("starting session...", StatusKind::Ok);
                    self.send(Request::StartSession { cmd, env })
                }
                Response::Error {
                    error_type,
                    description,
                } => {
                    let auth = error_type == "auth_error";
                    let msg = if auth || description.is_empty() {
                        "authentication failed".to_string()
                    } else {
                        description
                    };
                    self.fail(msg, auth);
                    None
                }
                Response::AuthMessage {
                    auth_message_type,
                    auth_message,
                } => match auth_message_type {
                    AuthMessageType::Secret if !self.password_sent => {
                        self.password_sent = true;
                        let pw = self.password.clone();
                        self.send(Request::PostAuthMessageResponse { response: Some(pw) })
                    }
                    AuthMessageType::Secret | AuthMessageType::Visible => {
                        self.prompt = Some(Prompt {
                            text: auth_message.trim().to_string(),
                            secret: auth_message_type == AuthMessageType::Secret,
                            input: String::new(),
                        });
                        self.set_status("more input needed", StatusKind::Info);
                        None
                    }
                    AuthMessageType::Info | AuthMessageType::Error => {
                        let kind = if auth_message_type == AuthMessageType::Error {
                            StatusKind::Error
                        } else {
                            StatusKind::Info
                        };
                        self.set_status(auth_message.trim().to_string(), kind);
                        self.send(Request::PostAuthMessageResponse { response: None })
                    }
                },
            };
        }
    }

    /// `auth`: a wrong password (counts toward the lockdown), not an IPC error or cancel.
    fn fail(&mut self, msg: String, auth: bool) {
        if self.auth_active {
            let _ = self.backend.send(Request::CancelSession);
        }
        self.auth_active = false;
        self.session_started = false;
        self.prompt = None;
        self.password.clear();
        self.focus = Focus::Pass;
        if !auth {
            return self.set_status(msg, StatusKind::Error);
        }

        self.guard.failures += 1;
        self.guard.save();
        let n = self.guard.failures;
        let limit = self.config.security.lock_after;
        let user = self.username.trim().to_string();
        let stamp = if self.is_demo() {
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
        } else {
            guard::log_incident(&user, &format!("failed password #{n}"))
        };
        self.beep();
        if limit > 0 && n >= limit {
            self.incident = Some(stamp);
            self.enter_lockdown();
            return;
        }
        let left = limit.saturating_sub(n);
        self.alarm = Some((if left <= 1 { 2 } else { 1 }, Instant::now()));
        let msg = match (limit, left) {
            (0, _) => "ACCESS DENIED".to_string(),
            (_, 1) => "ACCESS DENIED  -  ONE ATTEMPT LEFT BEFORE LOCKDOWN".to_string(),
            (_, l) => format!("ACCESS DENIED  -  {l} attempts left"),
        };
        self.set_status(msg, StatusKind::Error);
    }

    fn finish(&mut self) {
        let user = self.username.trim().to_string();
        let session = self.session().clone();
        if self.is_demo() {
            let (cmd, env) = session.command();
            self.exit_message = Some(format!(
                "nandm demo: would start '{}' for {user}\n  cmd: {:?}\n  env: {:?}",
                session.name, cmd, env
            ));
        } else {
            system::save_remembered(&user, &session.id);
            self.guard.reset();
        }
        // greetd launches the session once the greeter exits
        self.quit = true;
    }

    // ---------- power ----------

    fn power(&mut self, p: Power) {
        let (label, verb) = match p {
            Power::Suspend => ("suspend", "suspend"),
            Power::Reboot => ("reboot", "reboot"),
            Power::Poweroff => ("power off", "poweroff"),
        };
        let confirmed = matches!(self.power_armed, Some((a, t)) if a == p && t.elapsed() <= ARM_WINDOW);
        if !confirmed {
            self.power_armed = Some((p, Instant::now()));
            return self.set_status(format!("press again to {label}"), StatusKind::Info);
        }
        self.power_armed = None;
        if self.is_demo() {
            return self.set_status(format!("demo: would {label}"), StatusKind::Info);
        }
        let spawned = Command::new("systemctl")
            .arg(verb)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Ok(_) => self.set_status(format!("{label}..."), StatusKind::Info),
            Err(e) => self.set_status(format!("{label} failed: {e}"), StatusKind::Error),
        }
    }

    // ---------- misc ----------

    fn set_status(&mut self, msg: impl Into<String>, kind: StatusKind) {
        self.status = Some((msg.into(), kind));
    }

    fn rand(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    fn randf(&mut self) -> f32 {
        (self.rand() % 10_000) as f32 / 10_000.0
    }

    fn new_drop(&mut self) -> RainDrop {
        RainDrop {
            x: self.randf(),
            y: -0.2 * self.randf(),
            speed: 0.004 + 0.012 * self.randf(),
            len: 2 + (self.rand() % 6) as u8,
            seed: self.rand() as u32,
        }
    }
}
