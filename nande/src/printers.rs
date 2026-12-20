//! Printing: queued jobs from CUPS (`lpstat`), checked every few seconds on a
//! thread while the session runs. The bar shows "print N" while jobs wait, and
//! a toast says when a printer stops with an error.

use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default, Clone, PartialEq)]
pub struct Printing {
    /// Jobs waiting or printing.
    pub jobs: usize,
    /// Printers that stopped (disabled with a reason), with that reason.
    pub stopped: Vec<(String, String)>,
}

fn lpstat(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("lpstat").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// "printer X disabled since ... -\n\treason" blocks from `lpstat -p`.
fn stopped(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        let Some(rest) = l.strip_prefix("printer ") else { continue };
        let name = rest.split_whitespace().next().unwrap_or("").to_string();
        if rest.contains(" disabled") {
            let reason = lines.peek().filter(|n| n.starts_with(char::is_whitespace)).map(|n| n.trim().to_string()).unwrap_or_default();
            out.push((name, reason));
        }
    }
    out
}

impl crate::state::Nan {
    /// A toast for each printer that newly stopped.
    pub fn printers_tick(&mut self) {
        let stopped = self.printing.lock().unwrap().stopped.clone();
        for (name, reason) in &stopped {
            if !self.printers_told.contains(name) {
                self.printers_told.push(name.clone());
                let why = if reason.is_empty() { "stopped".to_string() } else { reason.clone() };
                self.toast("printer", &format!("{name}: {why}"), true);
            }
        }
        self.printers_told.retain(|n| stopped.iter().any(|(s, _)| s == n));
    }
}

pub fn start(shared: Arc<Mutex<Printing>>) {
    // no CUPS client, no thread
    if lpstat(&["-r"]).is_none() {
        return;
    }
    std::thread::spawn(move || loop {
        let jobs = lpstat(&["-o"]).map(|s| s.lines().filter(|l| !l.trim().is_empty()).count()).unwrap_or(0);
        let stopped = lpstat(&["-p"]).map(|s| stopped(&s)).unwrap_or_default();
        *shared.lock().unwrap() = Printing { jobs, stopped };
        std::thread::sleep(Duration::from_secs(if jobs > 0 { 3 } else { 15 }));
    });
}

// ── the printers page in settings ──

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Printer {
    pub name: String,
    /// idle, printing, stopped
    pub state: String,
    pub reason: String,
    pub default: bool,
    pub uri: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    /// "office-12"
    pub id: String,
    pub user: String,
    pub size: String,
}

/// A device CUPS can see (`lpinfo -v`), to add as a printer.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub uri: String,
    /// "network", "direct"
    pub class: String,
}

#[derive(Default)]
pub struct Queue {
    pub printers: Vec<Printer>,
    pub jobs: Vec<Job>,
    /// None until `lpinfo` answered
    pub devices: Option<Vec<Device>>,
    pub loaded: bool,
    /// no CUPS here
    pub missing: bool,
    /// what the last command said, and whether it failed
    pub note: Option<(String, bool)>,
}

pub type SharedQueue = Arc<Mutex<Queue>>;

/// `lpstat -p` (state), `lpstat -d` (the default) and `lpstat -v` (where).
pub fn parse_printers(p: &str, d: &str, v: &str) -> Vec<Printer> {
    let default = d.lines().find_map(|l| l.split_once(": ").map(|(_, n)| n.trim().to_string())).unwrap_or_default();
    let mut out: Vec<Printer> = Vec::new();
    let mut lines = p.lines().peekable();
    while let Some(l) = lines.next() {
        let Some(rest) = l.strip_prefix("printer ") else { continue };
        let name = rest.split_whitespace().next().unwrap_or("").to_string();
        let state = if rest.contains(" disabled") {
            "stopped"
        } else if rest.contains("now printing") {
            "printing"
        } else {
            "idle"
        };
        let reason = lines.peek().filter(|n| n.starts_with(char::is_whitespace)).map(|n| n.trim().to_string()).unwrap_or_default();
        out.push(Printer { default: name == default, name, state: state.into(), reason, uri: String::new() });
    }
    // "device for office: ipp://..."
    for l in v.lines() {
        if let Some((n, uri)) = l.strip_prefix("device for ").and_then(|r| r.split_once(": ")) {
            if let Some(p) = out.iter_mut().find(|p| p.name == n) {
                p.uri = uri.trim().to_string();
            }
        }
    }
    out
}

/// `lpstat -o`: "office-12   ali   10240   Sat 19 Dec 2026 ..."
pub fn parse_jobs(o: &str) -> Vec<Job> {
    o.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let id = w.next()?.to_string();
            let user = w.next().unwrap_or("").to_string();
            let size = w.next().and_then(|n| n.parse::<u64>().ok()).map(crate::files::human).unwrap_or_default();
            Some(Job { id, user, size })
        })
        .collect()
}

/// `lpinfo -v`: "network ipp://..." lines; bare backends ("network socket") skipped.
pub fn parse_devices(v: &str) -> Vec<Device> {
    v.lines()
        .filter_map(|l| {
            let (class, uri) = l.trim().split_once(' ')?;
            uri.contains(':').then(|| Device { uri: uri.trim().to_string(), class: class.to_string() })
        })
        .collect()
}

/// A printer name from a device: letters, digits, - and _ only.
pub fn name_for(uri: &str) -> String {
    let path = uri.split('?').next().unwrap_or(uri);
    let tail = path.rsplit('/').find(|s| !s.is_empty()).unwrap_or("printer");
    let tail = tail.split(':').next().unwrap_or(tail);
    let mut n: String = tail.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    n.truncate(40);
    if n.is_empty() || n.chars().all(|c| c == '_') { "printer".into() } else { n }
}

/// The driver for a device: driverless over IPP, else generic PostScript.
pub fn model_for(uri: &str) -> &'static str {
    if uri.starts_with("ipp://") || uri.starts_with("ipps://") {
        "everywhere"
    } else {
        "drv:///sample.drv/generic.ppd"
    }
}

/// Read printers and jobs on a thread.
pub fn refresh(q: SharedQueue) {
    std::thread::spawn(move || {
        if lpstat(&["-r"]).is_none() {
            let mut g = q.lock().unwrap();
            g.missing = true;
            g.loaded = true;
            return;
        }
        let printers = parse_printers(
            &lpstat(&["-p"]).unwrap_or_default(),
            &lpstat(&["-d"]).unwrap_or_default(),
            &lpstat(&["-v"]).unwrap_or_default(),
        );
        let jobs = parse_jobs(&lpstat(&["-o"]).unwrap_or_default());
        let mut g = q.lock().unwrap();
        g.printers = printers;
        g.jobs = jobs;
        g.loaded = true;
    });
}

/// Look for devices to add (lpinfo can take several seconds).
pub fn scan(q: SharedQueue) {
    q.lock().unwrap().devices = None;
    std::thread::spawn(move || {
        let out = std::process::Command::new("lpinfo").arg("-v").output();
        let list = out.ok().filter(|o| o.status.success()).map(|o| parse_devices(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default();
        q.lock().unwrap().devices = Some(list);
    });
}

/// Run a CUPS command; one that needs admin rights is tried again through
/// pkexec. Then read everything again.
pub fn run(q: SharedQueue, cmd: Vec<String>, admin: bool, done: &'static str) {
    q.lock().unwrap().note = Some((crate::i18n::t("working..").into(), false));
    std::thread::spawn(move || {
        let go = |c: &[String]| std::process::Command::new(&c[0]).args(&c[1..]).stdin(std::process::Stdio::null()).output();
        let mut out = go(&cmd);
        if admin && !out.as_ref().is_ok_and(|o| o.status.success()) {
            let mut p = vec!["pkexec".to_string()];
            p.extend(cmd.iter().cloned());
            out = go(&p);
        }
        let note = match out {
            Ok(o) if o.status.success() => (crate::i18n::t(done).to_string(), false),
            Ok(o) => (String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("failed").to_string(), true),
            Err(e) => (format!("{}: {e}", cmd[0]), true),
        };
        q.lock().unwrap().note = Some(note);
        refresh(q);
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_stopped_printers() {
        let t = "printer office is idle.  enabled since Sat 19 Dec\nprinter lab disabled since Sat 19 Dec -\n\tPaper jam\n";
        assert_eq!(super::stopped(t), vec![("lab".to_string(), "Paper jam".to_string())]);
    }

    #[test]
    fn parses_the_queue() {
        let p = "printer office now printing office-12.  enabled since Sat 19 Dec\nprinter lab disabled since Sat 19 Dec -\n\tPaper jam\n";
        let d = "system default destination: lab\n";
        let v = "device for office: ipp://10.0.0.5/ipp/print\ndevice for lab: usb://HP/LaserJet\n";
        let ps = super::parse_printers(p, d, v);
        assert_eq!(ps.len(), 2);
        assert_eq!((ps[0].state.as_str(), ps[0].default, ps[0].uri.as_str()), ("printing", false, "ipp://10.0.0.5/ipp/print"));
        assert_eq!((ps[1].state.as_str(), ps[1].default, ps[1].reason.as_str()), ("stopped", true, "Paper jam"));
        let jobs = super::parse_jobs("office-12   ali   10240   Sat 19 Dec 2026 10:00:00\n");
        assert_eq!((jobs[0].id.as_str(), jobs[0].user.as_str(), jobs[0].size.as_str()), ("office-12", "ali", "10.0K"));
        let devs = super::parse_devices("network socket\nnetwork ipp://HP-Office._ipp._tcp.local/\ndirect usb://Brother/HL-L2350DW?serial=X\n");
        assert_eq!(devs.len(), 2);
        assert_eq!(super::name_for(&devs[1].uri), "HL-L2350DW");
        assert_eq!(super::name_for(&devs[0].uri), "HP-Office__ipp__tcp_local");
        assert_eq!(super::model_for(&devs[0].uri), "everywhere");
        assert_eq!(super::model_for(&devs[1].uri), "drv:///sample.drv/generic.ppd");
    }
}
