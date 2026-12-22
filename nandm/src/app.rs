//! Greeter state and the greetd authentication state machine.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::art::Art;
use crate::config::Config;
use crate::guard::{self, Guard};
use crate::ipc::{self, AuthMessageType, Backend, Request, Response};
use crate::pam::{self, Failure, PromptKind};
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
    Layout,
    Lang,
}

impl Focus {
    const ORDER: [Focus; 5] = [Focus::User, Focus::Pass, Focus::Session, Focus::Layout, Focus::Lang];
    fn step(self, by: isize) -> Self {
        let i = Self::ORDER.iter().position(|f| *f == self).unwrap_or(0) as isize;
        Self::ORDER[(i + by).rem_euclid(Self::ORDER.len() as isize) as usize]
    }
    fn next(self) -> Self {
        self.step(1)
    }
    fn prev(self) -> Self {
        self.step(-1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Error,
    Ok,
}

/// Extra PAM prompt after the password (OTP, "new password", PIN ...).
pub struct Prompt {
    /// what PAM asked, as it said it
    pub text: String,
    pub secret: bool,
    pub input: String,
    pub kind: PromptKind,
}

/// PAM info / error lines kept on screen (the newest few).
const PAM_LOG_MAX: usize = 4;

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
    /// PAM's info and error lines in this attempt ("account locked",
    /// "2 minutes left", "password expired" ...)
    pub pam_log: Vec<(String, StatusKind)>,
    /// PAM waits on hardware (touch the key, insert the card)
    pub device_wait: bool,
    /// An acknowledgement to send after the next frame is drawn, so a PAM
    /// message is on screen while greetd blocks (pam_u2f waits for a touch).
    pending: Option<Request>,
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

    /// Keyboard layouts and languages for the session; index 0 ("") is
    /// the system's own, shown with `sys_layout` / `sys_lang`.
    pub layouts: Vec<String>,
    pub layout_idx: usize,
    pub langs: Vec<String>,
    pub lang_idx: usize,
    pub sys_layout: Option<String>,
    pub sys_lang: Option<String>,
    /// The logind seat, when it is not seat0.
    pub seat: Option<String>,
    state_path: String,
    pub state: system::State,

    /// Accessibility: colors, a big console font, a still screen for speakup.
    pub high_contrast: bool,
    pub large_text: bool,
    pub screen_reader: bool,
    large_font: Option<String>,
}

impl App {
    pub fn new(backend: Box<dyn Backend>, theme: Theme, config: Config, mut notes: Vec<String>) -> Self {
        let (art, art_err) = Art::from_setting(&config.art);
        notes.extend(art_err);
        let demo = backend.is_demo();
        let guard = if demo { Guard { memory_only: true, ..Guard::default() } } else { Guard::load() };
        let users = system::users();
        let sessions = sessions::load();
        let seat = system::seat();
        let state_path = system::state_path(seat.as_deref());
        let state = system::load_state(&state_path);
        let username = state
            .user
            .clone()
            .or_else(|| users.first().cloned())
            .unwrap_or_default();
        let session_idx = state
            .session
            .as_ref()
            .and_then(|id| sessions.iter().position(|s| s.id == *id))
            .unwrap_or(0);
        let sys_layout = crate::locale::system_layout();
        let sys_lang = crate::locale::system_lang();
        let layouts = crate::locale::layouts(&config.layouts, sys_layout.as_deref());
        let langs = crate::locale::languages(&config.languages, &crate::locale::generated_locales());
        let find = |list: &[String], v: &Option<String>| v.as_ref().and_then(|v| list.iter().position(|x| x == v)).unwrap_or(0);
        let layout_idx = find(&layouts, &state.layout);
        let lang_idx = find(&langs, &state.lang);
        let focus = if username.is_empty() { Focus::User } else { Focus::Pass };
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            | 1;

        let rain_drops = if config.rain { config.rain_density } else { 0 };
        let high_contrast = config.accessibility.high_contrast || state.high_contrast;
        let large_text = config.accessibility.large_text || state.large_text;
        let screen_reader = crate::a11y::screen_reader(&config.accessibility.screen_reader);
        let large_font = crate::a11y::large_font(Some(config.accessibility.large_font.as_str()));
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
            pam_log: Vec::new(),
            device_wait: false,
            pending: None,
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
            layouts,
            layout_idx,
            langs,
            lang_idx,
            sys_layout,
            sys_lang,
            seat,
            state_path,
            state,
            high_contrast,
            large_text,
            screen_reader,
            large_font,
        };
        if app.large_text {
            if let Err(e) = app.apply_font() {
                notes.push(e);
            }
        }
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
            KeyCode::F(3) if matches!(self.mode, Mode::Login) => return self.cycle_layout(1),
            KeyCode::F(4) if matches!(self.mode, Mode::Login) => return self.cycle_lang(1),
            KeyCode::F(5) => return self.toggle_contrast(),
            KeyCode::F(6) => return self.toggle_large(),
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

        if self.pending.is_some() {
            return;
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
            Focus::Session | Focus::Layout | Focus::Lang => None,
        }
    }

    fn cycle(&mut self, step: isize) {
        match self.focus {
            Focus::User => self.cycle_user(step),
            Focus::Session => self.cycle_session(step),
            Focus::Layout => self.cycle_layout(step),
            Focus::Lang => self.cycle_lang(step),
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

    fn cycle_layout(&mut self, step: isize) {
        let n = self.layouts.len().max(1) as isize;
        self.layout_idx = (self.layout_idx as isize + step).rem_euclid(n) as usize;
    }

    fn cycle_lang(&mut self, step: isize) {
        let n = self.langs.len().max(1) as isize;
        self.lang_idx = (self.lang_idx as isize + step).rem_euclid(n) as usize;
    }

    /// Red flashes, shaking and glitches: off in high contrast and for a
    /// screen reader.
    pub fn effects(&self) -> bool {
        self.config.security.effects && !self.high_contrast && !self.screen_reader
    }

    /// Matrix rain in the background.
    pub fn rain_on(&self) -> bool {
        !self.high_contrast && !self.screen_reader
    }

    fn save_a11y(&mut self) {
        self.state.high_contrast = self.high_contrast;
        self.state.large_text = self.large_text;
        if !self.is_demo() {
            system::save_state(&self.state_path, &self.state);
        }
    }

    fn toggle_contrast(&mut self) {
        self.high_contrast = !self.high_contrast;
        self.save_a11y();
        self.set_status(if self.high_contrast { "high contrast on" } else { "high contrast off" }, StatusKind::Info);
    }

    fn apply_font(&self) -> Result<(), String> {
        if !self.large_text {
            return crate::a11y::set_large(None);
        }
        match &self.large_font {
            Some(f) => crate::a11y::set_large(Some(f)),
            None => Err("large text: no big console font found (install terminus-font)".into()),
        }
    }

    fn toggle_large(&mut self) {
        self.large_text = !self.large_text;
        match self.apply_font() {
            Ok(()) => {
                self.save_a11y();
                self.set_status(if self.large_text { "large text on" } else { "large text off" }, StatusKind::Info);
            }
            Err(e) => {
                self.large_text = !self.large_text;
                self.set_status(e, StatusKind::Error);
            }
        }
    }

    /// The picked layout ("" = the system's).
    pub fn layout(&self) -> &str {
        self.layouts.get(self.layout_idx).map(String::as_str).unwrap_or("")
    }

    pub fn lang(&self) -> &str {
        self.langs.get(self.lang_idx).map(String::as_str).unwrap_or("")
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
            let resp = self.send(Request::PostAuthMessageResponse { response: Some(p.input) });
            return self.handle(resp);
        }
        let user = self.username.trim().to_string();
        if user.is_empty() {
            self.focus = Focus::User;
            return self.set_status("enter a username", StatusKind::Error);
        }
        if self.auth_active {
            let _ = self.backend.send(&Request::CancelSession);
        }
        self.auth_active = true;
        self.password_sent = false;
        self.session_started = false;
        self.pam_log.clear();
        self.device_wait = false;
        self.set_status("authenticating...", StatusKind::Info);
        let resp = self.send(Request::CreateSession { username: user });
        self.handle(resp);
    }

    /// Send one request; a secret answer in it is wiped afterwards.
    fn send(&mut self, mut req: Request) -> Option<Response> {
        let r = self.backend.send(&req);
        req.wipe();
        match r {
            Ok(r) => Some(r),
            Err(e) => {
                self.auth_active = false;
                self.session_started = false;
                self.prompt = None;
                self.pending = None;
                self.device_wait = false;
                self.set_status(format!("greetd ipc error: {e}"), StatusKind::Error);
                None
            }
        }
    }

    /// Called by the main loop right after a frame is drawn: send the
    /// acknowledgement of a PAM message that is now on screen.
    pub fn pump(&mut self) {
        if let Some(req) = self.pending.take() {
            let resp = self.send(req);
            self.handle(resp);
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
                    self.device_wait = false;
                    let (cmd, env) = self.session_command();
                    self.set_status("starting session...", StatusKind::Ok);
                    self.send(Request::StartSession { cmd, env })
                }
                Response::Error { error_type, description } => {
                    self.auth_failed(&error_type, &description);
                    None
                }
                Response::AuthMessage { auth_message_type, auth_message } => match auth_message_type {
                    AuthMessageType::Secret | AuthMessageType::Visible => {
                        let text = auth_message.trim().to_string();
                        let kind = pam::classify(&text);
                        let secret = auth_message_type == AuthMessageType::Secret;
                        self.device_wait = false;
                        if secret && !self.password_sent && pam::takes_login_password(kind) && !self.password.is_empty() {
                            self.password_sent = true;
                            let pw = self.password.clone();
                            self.send(Request::PostAuthMessageResponse { response: Some(pw) })
                        } else {
                            if kind == PromptKind::Password {
                                self.password_sent = true;
                            }
                            self.prompt = Some(Prompt { text, secret, input: String::new(), kind });
                            self.set_status(prompt_hint(kind), StatusKind::Info);
                            None
                        }
                    }
                    AuthMessageType::Info | AuthMessageType::Error => {
                        let kind = if auth_message_type == AuthMessageType::Error { StatusKind::Error } else { StatusKind::Info };
                        let text = auth_message.trim().to_string();
                        self.device_wait = pam::is_device_cue(&text);
                        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
                            self.pam_log.push((line.to_string(), kind));
                        }
                        let over = self.pam_log.len().saturating_sub(PAM_LOG_MAX);
                        self.pam_log.drain(..over);
                        if self.device_wait {
                            self.set_status("waiting for your security device...", StatusKind::Info);
                        }
                        self.pending = Some(Request::PostAuthMessageResponse { response: None });
                        None
                    }
                },
            };
        }
    }

    /// greetd ended the attempt with an error: say why, as PAM told it.
    fn auth_failed(&mut self, error_type: &str, description: &str) {
        let said: Vec<String> = self.pam_log.iter().map(|(m, _)| m.clone()).collect();
        let (msg, counts) = match pam::failure(error_type, description, &said) {
            Failure::Denied => ("authentication failed".to_string(), true),
            Failure::Locked => ("account locked".to_string(), true),
            Failure::Expired => ("password expired - this greetd cannot change it: log in on a text console (ctrl+alt+f2) once to set a new one".to_string(), false),
            Failure::AccountExpired => ("this account has expired - ask an administrator".to_string(), false),
            Failure::NotAllowed => ("this account may not log in here".to_string(), false),
            Failure::Other if description.is_empty() => ("authentication failed".to_string(), false),
            Failure::Other => (description.to_string(), false),
        };
        self.fail(msg, counts);
    }

    /// `auth`: a wrong password (counts toward the lockdown), not an IPC error or cancel.
    fn fail(&mut self, msg: String, auth: bool) {
        if self.auth_active {
            let _ = self.backend.send(&Request::CancelSession);
        }
        self.auth_active = false;
        self.session_started = false;
        self.pending = None;
        self.device_wait = false;
        if let Some(mut p) = self.prompt.take() {
            ipc::wipe(&mut p.input);
        }
        ipc::wipe(&mut self.password);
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
        ipc::wipe(&mut self.password);
        let user = self.username.trim().to_string();
        let session = self.session().clone();
        if self.is_demo() {
            let (cmd, env) = self.session_command();
            self.exit_message = Some(format!(
                "nandm demo: would start '{}' for {user}\n  cmd: {:?}\n  env: {:?}",
                session.name, cmd, env
            ));
        } else {
            self.state.user = Some(user.clone());
            self.state.session = Some(session.id.clone());
            self.state.layout = Some(self.layout().to_string()).filter(|s| !s.is_empty());
            self.state.lang = Some(self.lang().to_string()).filter(|s| !s.is_empty());
            system::save_state(&self.state_path, &self.state);
            self.guard.reset();
        }
        // greetd launches the session once the greeter exits
        self.quit = true;
    }

    /// The chosen session's command and environment.
    fn session_command(&self) -> (Vec<String>, Vec<String>) {
        let (cmd, mut env) = self.session().command();
        env.extend(crate::locale::session_env(self.layout(), self.lang()));
        (cmd, env)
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

/// The status line while a prompt waits for input.
fn prompt_hint(kind: PromptKind) -> &'static str {
    match kind {
        PromptKind::Current => "password change: type your current password",
        PromptKind::New => "choose a new password",
        PromptKind::Confirm => "type the new password again",
        PromptKind::Pin => "security key PIN",
        PromptKind::Code => "enter the code from your authenticator",
        PromptKind::Password => "enter your password",
        PromptKind::Other => "more input needed",
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::ipc::Demo;

    pub fn app() -> App {
        let mut a = App::new(Box::new(Demo::default()), Theme::by_name("nan").unwrap(), Config::default(), Vec::new());
        a.status = None;
        a
    }

    fn key(a: &mut App, code: KeyCode) {
        a.on_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn typed(a: &mut App, s: &str) {
        for c in s.chars() {
            key(a, KeyCode::Char(c));
        }
        key(a, KeyCode::Enter);
    }

    pub fn login(user: &str, pw: &str) -> App {
        let mut a = app();
        a.username = user.into();
        a.password = pw.into();
        a.focus = Focus::Pass;
        key(&mut a, KeyCode::Enter);
        a
    }

    #[test]
    fn plain_password() {
        let a = login("ozi", "nan");
        assert!(a.should_quit());
        assert!(a.password.is_empty(), "password wiped after login");
    }

    #[test]
    fn wrong_password_counts() {
        let a = login("ozi", "bad");
        assert!(!a.should_quit());
        assert_eq!(a.guard.failures, 1);
        assert!(a.status.as_ref().unwrap().0.contains("ACCESS DENIED"));
    }

    #[test]
    fn expired_password_is_changed_at_login() {
        let mut a = login("expired", "nan");
        // PAM said why, before asking anything: shown, then acknowledged after a frame
        assert!(a.pam_log[0].0.contains("expired"));
        assert!(a.prompt.is_none());
        a.pump();
        assert_eq!(a.prompt.as_ref().unwrap().kind, PromptKind::Current);
        typed(&mut a, "nan");
        assert_eq!(a.prompt.as_ref().unwrap().kind, PromptKind::New);
        assert!(a.prompt.as_ref().unwrap().secret);
        typed(&mut a, "n3w-secret");
        assert_eq!(a.prompt.as_ref().unwrap().kind, PromptKind::Confirm);
        typed(&mut a, "n3w-secret");
        assert!(a.should_quit());
    }

    #[test]
    fn mismatched_new_passwords_ask_again() {
        let mut a = login("expired", "nan");
        a.pump();
        typed(&mut a, "nan");
        typed(&mut a, "one");
        typed(&mut a, "two");
        assert!(a.pam_log.iter().any(|(m, k)| m.contains("do not match") && *k == StatusKind::Error));
        a.pump();
        assert_eq!(a.prompt.as_ref().unwrap().kind, PromptKind::Current);
        assert!(!a.should_quit());
    }

    #[test]
    fn locked_account_keeps_pam_reason_on_screen() {
        let mut a = login("locked", "nan");
        a.pump();
        a.pump();
        assert!(!a.should_quit());
        let log: Vec<&str> = a.pam_log.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(log, ["The account is locked due to 3 failed logins.", "(2 minutes left to unlock)"]);
        assert!(a.status.as_ref().unwrap().1 == StatusKind::Error);
    }

    #[test]
    fn otp_second_prompt() {
        let mut a = login("otp", "nan");
        let p = a.prompt.as_ref().unwrap();
        assert_eq!(p.kind, PromptKind::Code);
        assert!(!p.secret);
        typed(&mut a, "123456");
        assert!(a.should_quit());
    }

    #[test]
    fn security_key_touch() {
        let mut a = login("key", "");
        assert!(a.device_wait);
        assert!(!a.should_quit());
        // input is held while the acknowledgement is pending
        key(&mut a, KeyCode::Char('x'));
        assert!(a.password.is_empty());
        a.pump();
        assert!(a.should_quit());
    }

    #[test]
    fn pin_prompt_never_gets_the_password() {
        let mut a = login("pin", "nan");
        let p = a.prompt.as_ref().unwrap();
        assert_eq!(p.kind, PromptKind::Pin);
        typed(&mut a, "1234");
        assert!(a.device_wait);
        a.pump();
        assert!(a.should_quit());
    }

    #[test]
    fn empty_password_asks_instead_of_sending_nothing() {
        let mut a = login("ozi", "");
        assert_eq!(a.prompt.as_ref().unwrap().kind, PromptKind::Password);
        typed(&mut a, "nan");
        assert!(a.should_quit());
    }

    #[test]
    fn layout_and_language_reach_the_session() {
        let mut a = app();
        a.layouts = vec!["".into(), "tr(f)".into(), "us".into()];
        a.langs = vec!["".into(), "de_DE.UTF-8".into()];
        a.layout_idx = 0;
        a.lang_idx = 0;
        let (_, env) = a.session_command();
        assert!(!env.iter().any(|e| e.starts_with("LANG=") || e.starts_with("XKB_")));
        key(&mut a, KeyCode::F(3));
        key(&mut a, KeyCode::F(4));
        let (_, env) = a.session_command();
        assert!(env.contains(&"XKB_DEFAULT_LAYOUT=tr".to_string()));
        assert!(env.contains(&"NANDE_XKB_VARIANT=f".to_string()));
        assert!(env.contains(&"LANG=de_DE.UTF-8".to_string()));
        // the rows cycle with left/right too
        a.focus = Focus::Layout;
        key(&mut a, KeyCode::Right);
        assert_eq!(a.layout(), "us");
        key(&mut a, KeyCode::Right);
        assert_eq!(a.layout(), "");
    }

    #[test]
    fn high_contrast_stills_the_screen() {
        let mut a = app();
        a.high_contrast = false;
        a.screen_reader = false;
        assert!(a.effects() && a.rain_on());
        key(&mut a, KeyCode::F(5));
        assert!(a.high_contrast);
        assert!(!a.effects() && !a.rain_on());
        assert!(a.state.high_contrast);
    }

    #[test]
    fn large_text_off_the_console_says_why() {
        let mut a = app();
        a.large_text = false;
        if !crate::a11y::on_console() {
            key(&mut a, KeyCode::F(6));
            assert!(!a.large_text);
            assert_eq!(a.status.as_ref().unwrap().1, StatusKind::Error);
        }
    }

    #[test]
    fn esc_cancels_a_prompt() {
        let mut a = login("otp", "nan");
        key(&mut a, KeyCode::Esc);
        assert!(a.prompt.is_none());
        assert_eq!(a.guard.failures, 0);
    }
}
