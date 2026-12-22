//! System pages inside settings: VPN, hotspot, proxy, power, users,
//! firewall and sharing. Each page reads its state on a thread and runs
//! changes on a thread (they may wait for a polkit password, which the
//! compositor itself draws), so the compositor never waits.

use smithay::input::keyboard::Keysym as K;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Vpn,
    Hotspot,
    Proxy,
    Power,
    Users,
    Firewall,
    Sharing,
}

impl Kind {
    pub fn from_name(name: &str) -> Option<Kind> {
        Some(match name {
            "vpn" => Kind::Vpn,
            "hotspot" => Kind::Hotspot,
            "proxy" => Kind::Proxy,
            "power" => Kind::Power,
            "users" => Kind::Users,
            "firewall" => Kind::Firewall,
            "sharing" => Kind::Sharing,
            _ => return None,
        })
    }

    pub fn title(self) -> &'static str {
        match self {
            Kind::Vpn => "vpn",
            Kind::Hotspot => "hotspot",
            Kind::Proxy => "proxy",
            Kind::Power => "battery & lid",
            Kind::Users => "other users",
            Kind::Firewall => "firewall",
            Kind::Sharing => "sharing",
        }
    }
}

/// How a row's value is coloured.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Normal,
    /// a choice to step with left/right
    Choice,
    On,
    Off,
    /// changed but not applied yet, or a problem
    Warn,
    /// read-only information
    Dim,
}

#[derive(Clone, Debug)]
pub struct Row {
    /// what the row is, for the key handlers: "vpn", "limit", "user"...
    pub id: &'static str,
    /// which one: a connection name, a battery, a user name
    pub arg: String,
    pub label: String,
    pub value: String,
    pub tone: Tone,
}

pub fn row(id: &'static str, arg: &str, label: &str, value: String, tone: Tone) -> Row {
    Row { id, arg: arg.into(), label: label.into(), value, tone }
}

/// A question asked on the bottom line. `tag` says what the answer is for;
/// `parts` holds the answers to the questions before it.
#[derive(Clone, Debug, Default)]
pub struct Prompt {
    pub label: String,
    pub text: String,
    pub secret: bool,
    /// tab completes a file path
    pub path: bool,
    pub tag: &'static str,
    pub parts: Vec<String>,
}

impl Prompt {
    pub fn new(tag: &'static str, label: &str) -> Prompt {
        Prompt { tag, label: crate::i18n::t(label).into(), ..Default::default() }
    }
    pub fn secret(mut self) -> Prompt {
        self.secret = true;
        self
    }
    pub fn path(mut self) -> Prompt {
        self.path = true;
        self
    }
    pub fn text(mut self, t: &str) -> Prompt {
        self.text = t.into();
        self
    }
    /// The next question, keeping the answers so far plus this one.
    pub fn then(&self, tag: &'static str, label: &str) -> Prompt {
        let mut parts = self.parts.clone();
        parts.push(self.text.clone());
        Prompt { parts, ..Prompt::new(tag, label) }
    }
}

/// Each page's own state.
pub enum Data {
    Vpn(Vec<crate::vpn::Conn>),
    Hotspot(crate::vpn::Hotspot),
    Proxy(crate::vpn::Proxy),
    Power(crate::power::Power),
    Users(Vec<crate::users::User>),
    Firewall(crate::firewall::Firewall),
    Sharing(Vec<crate::firewall::Service>),
}

pub struct Page {
    pub kind: Kind,
    /// None until the first read is done
    pub data: Option<Data>,
    /// the last result: text, and whether it is a problem
    pub msg: Option<(String, bool)>,
    pub busy: bool,
}

pub type Shared = Arc<Mutex<Page>>;

pub fn open(kind: Kind) -> Shared {
    let p = Arc::new(Mutex::new(Page { kind, data: None, msg: None, busy: false }));
    reload(p.clone());
    p
}

fn read(kind: Kind) -> Data {
    match kind {
        Kind::Vpn => Data::Vpn(crate::vpn::list()),
        Kind::Hotspot => Data::Hotspot(crate::vpn::Hotspot::read()),
        Kind::Proxy => Data::Proxy(crate::vpn::Proxy::read()),
        Kind::Power => Data::Power(crate::power::Power::read()),
        Kind::Users => Data::Users(crate::users::list()),
        Kind::Firewall => Data::Firewall(crate::firewall::Firewall::read()),
        Kind::Sharing => Data::Sharing(crate::firewall::services()),
    }
}

/// Read the page again on a thread; what the user changed but did not
/// apply yet (power's pending choices), and ufw's ports, are kept.
pub fn reload(p: Shared) {
    let kind = p.lock().unwrap().kind;
    std::thread::spawn(move || {
        let mut fresh = read(kind);
        let mut g = p.lock().unwrap();
        match (&mut fresh, &g.data) {
            (Data::Power(new), Some(Data::Power(old))) => new.keep_pending(old),
            (Data::Firewall(new), Some(Data::Firewall(old))) => new.keep_ports(old),
            _ => {}
        }
        g.data = Some(fresh);
    });
}

/// Run a change on a thread, say how it went, then read the page again.
pub fn apply(p: &Shared, done: &'static str, job: impl FnOnce() -> Result<(), String> + Send + 'static) {
    {
        let mut g = p.lock().unwrap();
        g.busy = true;
        g.msg = Some((crate::i18n::t("working..").into(), false));
    }
    let p = p.clone();
    std::thread::spawn(move || {
        let r = job();
        {
            let mut g = p.lock().unwrap();
            g.busy = false;
            g.msg = Some(match r {
                Ok(()) => (crate::i18n::t(done).into(), false),
                Err(e) => (e, true),
            });
        }
        reload(p);
    });
}

pub fn say(p: &Shared, msg: &str, bad: bool) {
    p.lock().unwrap().msg = Some((msg.into(), bad));
}

impl Page {
    pub fn rows(&self) -> Vec<Row> {
        match &self.data {
            None => Vec::new(),
            Some(Data::Vpn(c)) => crate::vpn::vpn_rows(c),
            Some(Data::Hotspot(h)) => h.rows(),
            Some(Data::Proxy(x)) => x.rows(),
            Some(Data::Power(x)) => x.rows(),
            Some(Data::Users(u)) => crate::users::rows(u),
            Some(Data::Firewall(f)) => f.rows(),
            Some(Data::Sharing(s)) => crate::firewall::service_rows(s),
        }
    }

    /// What to write when there are no rows yet, or none at all.
    pub fn empty(&self) -> &'static str {
        match (&self.data, self.kind) {
            (None, _) => "loading..",
            (_, Kind::Vpn) => "no VPN connections yet: i imports a .conf or .ovpn file",
            (_, Kind::Users) => "AccountsService is not running (install accountsservice)",
            (_, Kind::Sharing) => "neither openssh nor samba is installed",
            _ => "",
        }
    }
}

pub fn hint(kind: Kind) -> &'static str {
    match kind {
        Kind::Vpn => "enter connect/disconnect  i import  d remove  r reload  esc back",
        Kind::Hotspot => "enter start/stop or edit  r reload  esc back",
        Kind::Proxy => "left/right mode  enter edit  esc back",
        Kind::Power => "left/right change  enter apply  r reload  esc back",
        Kind::Users => "enter admin on/off  a add  d delete  r reload  esc back",
        Kind::Firewall => "enter on/off  a open a port  d close port  l list ports  esc back",
        Kind::Sharing => "enter on/off  r reload  esc back",
    }
}

/// A key on the page (not the arrows up/down or esc, which settings handles).
/// Returns a question to ask, if the key needs one.
pub fn key(p: &Shared, sel: usize, sym: K, ch: Option<char>) -> Option<Prompt> {
    let (kind, row) = {
        let g = p.lock().unwrap();
        if g.busy {
            return None;
        }
        (g.kind, g.rows().get(sel).cloned())
    };
    if matches!(ch, Some('r')) {
        reload(p.clone());
        return None;
    }
    let dir = match sym {
        K::Left => -1,
        K::Right => 1,
        _ => 0,
    };
    let enter = matches!(sym, K::Return | K::KP_Enter | K::space);
    match kind {
        Kind::Vpn => crate::vpn::vpn_key(p, row.as_ref(), enter, ch),
        Kind::Hotspot => crate::vpn::hotspot_key(p, row.as_ref(), enter),
        Kind::Proxy => crate::vpn::proxy_key(p, row.as_ref(), enter, dir),
        Kind::Power => crate::power::key(p, row.as_ref(), enter, dir),
        Kind::Users => crate::users::key(p, row.as_ref(), enter, ch),
        Kind::Firewall => crate::firewall::key(p, row.as_ref(), enter, ch),
        Kind::Sharing => crate::firewall::service_key(p, row.as_ref(), enter),
    }
}

/// Enter on a question: the next question, or None when done.
pub fn submit(p: &Shared, q: Prompt) -> Option<Prompt> {
    let kind = p.lock().unwrap().kind;
    match kind {
        Kind::Vpn | Kind::Hotspot | Kind::Proxy => crate::vpn::submit(p, q),
        Kind::Users => crate::users::submit(p, q),
        Kind::Firewall => crate::firewall::submit(p, q),
        Kind::Power | Kind::Sharing => None,
    }
}

/// Run a command line; its error is the last line it printed.
pub fn run(cmd: &[String]) -> Result<String, String> {
    run_with_input(cmd, None)
}

/// Run a command line, writing `input` to it first (pkexec tee, passwords).
pub fn run_with_input(cmd: &[String], input: Option<&str>) -> Result<String, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new(&cmd[0])
        .args(&cmd[1..])
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", cmd[0]))?;
    if let (Some(text), Some(mut i)) = (input, child.stdin.take()) {
        let _ = i.write_all(text.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    // pkexec: 126 is a dismissed dialog, 127 a refused password
    if cmd[0] == "pkexec" && matches!(out.status.code(), Some(126 | 127)) && err.trim().is_empty() {
        return Err(crate::i18n::t("not authorized").into());
    }
    Err(err.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("failed").trim_start_matches("Error: ").to_string())
}

/// Turn a list of words into a command line.
pub fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

/// Write a root-owned file through polkit: `pkexec tee <path>`.
pub fn pkexec_tee(path: &str) -> Vec<String> {
    argv(&["pkexec", "tee", path])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_collect_answers() {
        let mut q = Prompt::new("a", "first: ");
        q.text = "one".into();
        let mut q = q.then("b", "second: ");
        q.text = "two".into();
        let q = q.then("c", "third: ");
        assert_eq!(q.parts, ["one", "two"]);
        assert_eq!(q.tag, "c");
        assert!(q.text.is_empty());
    }

    #[test]
    fn errors_are_the_last_line() {
        assert_eq!(run(&argv(&["sh", "-c", "echo one >&2; echo 'Error: two' >&2; exit 1"])), Err("two".into()));
        assert_eq!(run_with_input(&argv(&["cat"]), Some("hi")), Ok("hi".into()));
    }

    #[test]
    fn every_page_has_a_name() {
        for n in ["vpn", "hotspot", "proxy", "power", "users", "firewall", "sharing"] {
            assert!(Kind::from_name(n).is_some(), "{n}");
        }
    }
}
