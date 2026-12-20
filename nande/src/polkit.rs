//! Polkit authentication agent: when an app asks for a privileged action
//! (pkexec, GParted, mounting, NetworkManager system connections ...), polkit
//! asks us; we show a password dialog and check the password with polkit's
//! own helper, which then tells polkitd the answer.
//!
//! The helper is socket-activated (`/run/polkit/agent-helper.socket`, polkit
//! 126+) or, on older systems, the setuid `polkit-agent-helper-1`.

use std::collections::HashMap;
use std::future::Future;
use std::io::{BufRead, BufReader, Write};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use smithay::reexports::calloop::channel::Sender;
use zbus::zvariant::{OwnedValue, Value};

const AGENT_PATH: &str = "/org/nande/PolicyKit1/AuthenticationAgent";

/// A one-shot answer the D-Bus method waits on.
#[derive(Clone, Default)]
pub struct Answer(Arc<Mutex<(Option<bool>, Option<Waker>)>>);

impl Answer {
    pub fn send(&self, ok: bool) {
        let mut g = self.0.lock().unwrap();
        if g.0.is_none() {
            g.0 = Some(ok);
            if let Some(w) = g.1.take() {
                w.wake();
            }
        }
    }
}

impl Future for Answer {
    type Output = bool;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<bool> {
        let mut g = self.0.lock().unwrap();
        match g.0 {
            Some(v) => Poll::Ready(v),
            None => {
                g.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

/// What the compositor hears from the agent and the helper.
pub enum Event {
    Begin { cookie: String, message: String, user: String, answer: Answer },
    Cancel { cookie: String },
    /// A password check finished: Ok(()) or the reason it failed.
    Checked { cookie: String, result: Result<(), String> },
}

/// The open dialog.
pub struct Dialog {
    pub cookie: String,
    pub message: String,
    pub user: String,
    pub password: String,
    pub busy: bool,
    pub error: Option<String>,
    answer: Answer,
}

struct Agent {
    tx: Sender<Event>,
}

fn user_name(uid: u32) -> Option<String> {
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    passwd.lines().find_map(|l| {
        let f: Vec<&str> = l.split(':').collect();
        (f.len() > 2 && f[2].parse::<u32>().ok() == Some(uid)).then(|| f[0].to_string())
    })
}

fn my_uid() -> u32 {
    std::fs::metadata("/proc/self").map(|m| std::os::unix::fs::MetadataExt::uid(&m)).unwrap_or(0)
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    async fn begin_authentication(
        &self,
        _action_id: String,
        message: String,
        _icon_name: String,
        _details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
    ) -> zbus::fdo::Result<()> {
        // prefer authenticating as ourselves, else the first user offered (root)
        let uids: Vec<u32> = identities
            .iter()
            .filter(|(kind, _)| kind == "unix-user")
            .filter_map(|(_, d)| d.get("uid").and_then(|v| u32::try_from(v).ok()))
            .collect();
        let me = my_uid();
        let uid = if uids.contains(&me) { me } else { uids.first().copied().unwrap_or(me) };
        let user = user_name(uid).unwrap_or_else(|| "root".into());
        let answer = Answer::default();
        let _ = self.tx.send(Event::Begin { cookie, message, user, answer: answer.clone() });
        if answer.await {
            Ok(())
        } else {
            Err(zbus::fdo::Error::Failed("cancelled".into()))
        }
    }

    async fn cancel_authentication(&self, cookie: String) {
        let _ = self.tx.send(Event::Cancel { cookie });
    }
}

/// Serve the agent on the system bus and register it for our session.
pub fn start(tx: Sender<Event>) {
    std::thread::Builder::new()
        .name("nande-polkit".into())
        .spawn(move || {
            if let Err(e) = run(tx) {
                tracing::warn!("polkit agent: {e}");
            }
        })
        .ok();
}

fn run(tx: Sender<Event>) -> zbus::Result<()> {
    let conn = zbus::blocking::connection::Builder::system()?.serve_at(AGENT_PATH, Agent { tx })?.build()?;
    let subject: (&str, HashMap<&str, Value>) = match std::env::var("XDG_SESSION_ID") {
        Ok(id) => ("unix-session", HashMap::from([("session-id", Value::from(id))])),
        Err(_) => {
            let pid = std::process::id();
            // start time: field 22 of /proc/self/stat
            let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
            let after = stat.rsplit_once(')').map(|(_, r)| r).unwrap_or("");
            let start: u64 = after.split_whitespace().nth(19).and_then(|s| s.parse().ok()).unwrap_or(0);
            ("unix-process", HashMap::from([("pid", Value::from(pid)), ("start-time", Value::from(start))]))
        }
    };
    let locale = std::env::var("LANG").unwrap_or_else(|_| "C".into());
    conn.call_method(
        Some("org.freedesktop.PolicyKit1"),
        "/org/freedesktop/PolicyKit1/Authority",
        Some("org.freedesktop.PolicyKit1.Authority"),
        "RegisterAuthenticationAgent",
        &(subject, locale, AGENT_PATH),
    )?;
    tracing::info!("polkit agent registered");
    // the connection serves calls on its own threads; keep it alive
    loop {
        std::thread::park();
    }
}

/// Talk to polkit's helper: user and cookie in, PAM prompts answered with
/// the password, SUCCESS or FAILURE out.
pub fn check(user: String, cookie: String, password: String, tx: Sender<Event>) {
    std::thread::spawn(move || {
        let result = helper(&user, &cookie, &password);
        let _ = tx.send(Event::Checked { cookie, result });
    });
}

fn helper(user: &str, cookie: &str, password: &str) -> Result<(), String> {
    use std::os::unix::net::UnixStream;
    let sock = "/run/polkit/agent-helper.socket";
    let (mut w, r): (Box<dyn Write>, Box<dyn std::io::Read>) = match UnixStream::connect(sock) {
        Ok(s) => {
            let mut s2 = s.try_clone().map_err(|e| e.to_string())?;
            writeln!(s2, "{user}").map_err(|e| e.to_string())?;
            writeln!(s2, "{cookie}").map_err(|e| e.to_string())?;
            (Box::new(s2), Box::new(s))
        }
        Err(_) => {
            let mut child = std::process::Command::new("/usr/lib/polkit-1/polkit-agent-helper-1")
                .arg(user)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .map_err(|e| format!("polkit helper: {e}"))?;
            let mut stdin = child.stdin.take().unwrap();
            writeln!(stdin, "{cookie}").map_err(|e| e.to_string())?;
            let stdout = child.stdout.take().unwrap();
            std::thread::spawn(move || child.wait());
            (Box::new(stdin), Box::new(stdout))
        }
    };
    let mut lines = BufReader::new(r).lines();
    let mut info = String::new();
    while let Some(Ok(line)) = lines.next() {
        if line.starts_with("PAM_PROMPT_ECHO_OFF") || line.starts_with("PAM_PROMPT_ECHO_ON") {
            writeln!(w, "{password}").map_err(|e| e.to_string())?;
            w.flush().ok();
        } else if let Some(m) = line.strip_prefix("PAM_ERROR_MSG ").or(line.strip_prefix("PAM_TEXT_INFO ")) {
            info = m.to_string();
        } else if line == "SUCCESS" {
            return Ok(());
        } else if line == "FAILURE" {
            break;
        }
    }
    Err(if info.is_empty() { "wrong password".into() } else { info })
}

impl Dialog {
    pub fn new(cookie: String, message: String, user: String, answer: Answer) -> Self {
        Dialog { cookie, message, user, password: String::new(), busy: false, error: None, answer }
    }

    pub fn finish(&self, ok: bool) {
        self.answer.send(ok);
    }
}

impl crate::state::Nan {
    pub fn polkit_event(&mut self, e: Event) {
        match e {
            Event::Begin { cookie, message, user, answer } => {
                tracing::info!("polkit: authentication asked ({user})");
                self.polkit.push(Dialog::new(cookie, message, user, answer));
            }
            Event::Cancel { cookie } => {
                if let Some(i) = self.polkit.iter().position(|d| d.cookie == cookie) {
                    self.polkit.remove(i).finish(false);
                }
            }
            Event::Checked { cookie, result } => {
                let Some(i) = self.polkit.iter().position(|d| d.cookie == cookie) else { return };
                match result {
                    Ok(()) => self.polkit.remove(i).finish(true),
                    Err(m) => {
                        let d = &mut self.polkit[i];
                        d.busy = false;
                        d.password.clear();
                        d.error = Some(m);
                    }
                }
            }
        }
    }

    pub fn polkit_key(&mut self, sym: smithay::input::keyboard::Keysym, ch: Option<char>) {
        use smithay::input::keyboard::Keysym;
        let Some(d) = self.polkit.first_mut() else { return };
        if d.busy {
            return;
        }
        match sym {
            Keysym::Escape => {
                let d = self.polkit.remove(0);
                d.finish(false);
            }
            Keysym::Return | Keysym::KP_Enter => {
                if d.password.is_empty() {
                    return;
                }
                d.busy = true;
                d.error = None;
                if let Some(tx) = self.polkit_tx.clone() {
                    check(d.user.clone(), d.cookie.clone(), std::mem::take(&mut d.password), tx);
                }
            }
            Keysym::BackSpace => {
                d.password.pop();
            }
            _ => {
                if let Some(c) = ch.filter(|c| !c.is_control()) {
                    d.password.push(c);
                }
            }
        }
    }
}
