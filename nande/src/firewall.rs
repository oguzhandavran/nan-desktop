//! Security pages in settings: the firewall (firewalld or ufw) and sharing
//! (remote login over ssh, Windows file sharing with samba). Services are
//! switched with systemctl, which asks polkit over D-Bus; ufw needs root,
//! so it goes through pkexec.

use crate::syspage::{apply, argv, row, run, say, Data, Prompt, Row, Shared, Tone};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tool {
    Firewalld,
    Ufw,
}

#[derive(Clone, Debug, Default)]
pub struct Firewall {
    pub tool: Option<Tool>,
    pub active: bool,
    /// open ports, "8080/tcp"; None when not read (ufw asks a password)
    pub ports: Option<Vec<String>>,
}

/// "Status: active" and the ALLOW lines of `ufw status`: the open ports.
pub fn parse_ufw(text: &str) -> (bool, Vec<String>) {
    let active = text.lines().any(|l| l.trim() == "Status: active");
    let mut ports: Vec<String> = text
        .lines()
        .filter(|l| l.contains("ALLOW") && !l.contains("(v6)"))
        .filter_map(|l| l.split_whitespace().next().map(String::from))
        .collect();
    ports.dedup();
    (active, ports)
}

/// "8080", "8080/udp" or "6000-6010/tcp"; tcp when no protocol is given.
pub fn port_spec(s: &str) -> Option<String> {
    let (range, proto) = s.trim().split_once('/').unwrap_or((s.trim(), "tcp"));
    let ok = |n: &str| n.parse::<u16>().is_ok_and(|n| n > 0);
    let range_ok = match range.split_once('-') {
        Some((a, b)) => ok(a) && ok(b),
        None => ok(range),
    };
    (range_ok && matches!(proto, "tcp" | "udp")).then(|| format!("{range}/{proto}"))
}

/// The command lines that open (or close) a port, both now and after a restart.
pub fn port_cmds(tool: Tool, port: &str, open: bool) -> Vec<Vec<String>> {
    match tool {
        Tool::Firewalld => {
            let flag = format!("--{}-port={port}", if open { "add" } else { "remove" });
            vec![argv(&["firewall-cmd", "--permanent", &flag]), argv(&["firewall-cmd", &flag])]
        }
        Tool::Ufw if open => vec![argv(&["pkexec", "ufw", "allow", port])],
        Tool::Ufw => vec![argv(&["pkexec", "ufw", "delete", "allow", port])],
    }
}

/// The command lines that turn the firewall on or off (and at boot).
pub fn power_cmds(tool: Tool, on: bool) -> Vec<Vec<String>> {
    match tool {
        Tool::Firewalld => vec![argv(&["systemctl", if on { "enable" } else { "disable" }, "--now", "firewalld.service"])],
        Tool::Ufw if on => vec![argv(&["pkexec", "ufw", "--force", "enable"])],
        Tool::Ufw => vec![argv(&["pkexec", "ufw", "disable"])],
    }
}

fn run_all(cmds: Vec<Vec<String>>) -> Result<(), String> {
    cmds.iter().try_for_each(|c| run(c).map(|_| ()))
}

/// Open or close a port. ufw's list is not read again (that asks a
/// password), so the change is made to the list shown.
fn change_port(p: &Shared, tool: Tool, port: String, open: bool) {
    let page = p.clone();
    apply(p, if open { "port opened" } else { "port closed" }, move || {
        run_all(port_cmds(tool, &port, open))?;
        if let Some(Data::Firewall(Firewall { ports: Some(list), .. })) = page.lock().unwrap().data.as_mut() {
            list.retain(|x| *x != port);
            if open {
                list.push(port);
            }
        }
        Ok(())
    });
}

impl Firewall {
    pub fn read() -> Firewall {
        if crate::net::have("firewall-cmd") {
            let active = run(&argv(&["firewall-cmd", "--state"])).is_ok_and(|s| s.trim() == "running");
            let ports = active.then(|| run(&argv(&["firewall-cmd", "--list-ports"])).unwrap_or_default().split_whitespace().map(String::from).collect());
            return Firewall { tool: Some(Tool::Firewalld), active, ports };
        }
        if crate::net::have("ufw") {
            // ufw.conf is readable by anyone; the rules are not
            let conf = std::fs::read_to_string("/etc/ufw/ufw.conf").unwrap_or_default();
            let active = conf.lines().any(|l| l.trim() == "ENABLED=yes");
            return Firewall { tool: Some(Tool::Ufw), active, ports: None };
        }
        Firewall::default()
    }

    /// After a reload: ufw's ports, read once with a password, stay.
    pub fn keep_ports(&mut self, old: &Firewall) {
        if self.ports.is_none() && self.tool == Some(Tool::Ufw) && old.tool == self.tool {
            self.ports = old.ports.clone();
        }
    }

    pub fn rows(&self) -> Vec<Row> {
        let t = crate::i18n::t;
        let Some(tool) = self.tool else {
            return vec![row("", "", "firewall", t("none installed (install firewalld or ufw)").into(), Tone::Warn)];
        };
        let name = if tool == Tool::Firewalld { "firewalld" } else { "ufw" };
        let state = format!("{}  ({name})", t(if self.active { "on" } else { "off" }));
        let mut rows = vec![row("fw-on", "", "firewall", state, if self.active { Tone::On } else { Tone::Off })];
        match &self.ports {
            None if self.active => rows.push(row("", "", "open ports", t("l lists them (asks a password)").into(), Tone::Dim)),
            Some(p) if p.is_empty() => rows.push(row("", "", "open ports", t("none").into(), Tone::Dim)),
            Some(p) => rows.extend(p.iter().map(|port| row("fw-port", port, "open port", port.clone(), Tone::Normal))),
            None => {}
        }
        rows
    }
}

pub fn key(p: &Shared, row: Option<&Row>, enter: bool, ch: Option<char>) -> Option<Prompt> {
    let (tool, active) = match &p.lock().unwrap().data {
        Some(Data::Firewall(f)) => (f.tool?, f.active),
        _ => return None,
    };
    match ch {
        Some('a') if active => return Some(Prompt::new("fw-open", "port to open (8080, 8080/udp, 6000-6010/tcp): ")),
        Some('a') => {
            say(p, crate::i18n::t("turn the firewall on first"), true);
            return None;
        }
        Some('l') if tool == Tool::Ufw => {
            let page = p.clone();
            apply(p, "ports read", move || {
                let out = run(&argv(&["pkexec", "ufw", "status"]))?;
                let (active, ports) = parse_ufw(&out);
                page.lock().unwrap().data = Some(Data::Firewall(Firewall { tool: Some(Tool::Ufw), active, ports: Some(ports) }));
                Ok(())
            });
            return None;
        }
        Some('d') => {
            let port = row.filter(|r| r.id == "fw-port")?.arg.clone();
            change_port(p, tool, port, false);
            return None;
        }
        _ => {}
    }
    if enter && row.is_some_and(|r| r.id == "fw-on") {
        apply(p, if active { "firewall off" } else { "firewall on" }, move || run_all(power_cmds(tool, !active)));
    }
    None
}

pub fn submit(p: &Shared, q: Prompt) -> Option<Prompt> {
    let tool = match &p.lock().unwrap().data {
        Some(Data::Firewall(f)) => f.tool?,
        _ => return None,
    };
    match port_spec(&q.text) {
        Some(port) => change_port(p, tool, port, true),
        None => say(p, crate::i18n::t("not a port: write 8080, 8080/udp or 6000-6010/tcp"), true),
    }
    None
}

// ── sharing ──

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub label: &'static str,
    pub unit: String,
    pub active: bool,
    pub enabled: bool,
}

/// What can be shared: (label, units to look for; the first one installed counts).
const SHARES: [(&str, &[&str]); 2] = [("remote login (ssh)", &["sshd.service", "ssh.service"]), ("windows file sharing", &["smb.service", "smbd.service"])];

/// The installed ones, with their state (systemctl reads need no password).
pub fn services() -> Vec<Service> {
    let mut out = Vec::new();
    for (label, units) in SHARES {
        let found = units.iter().find(|u| run(&argv(&["systemctl", "list-unit-files", "--no-legend", u])).is_ok_and(|o| !o.trim().is_empty()));
        if let Some(unit) = found {
            let state = |verb: &str, want: &str| run(&argv(&["systemctl", verb, unit])).is_ok_and(|o| o.trim() == want);
            out.push(Service { label, unit: unit.to_string(), active: state("is-active", "active"), enabled: state("is-enabled", "enabled") });
        }
    }
    out
}

/// Turn a service on now and at boot, or off now and at boot.
pub fn service_cmd(unit: &str, on: bool) -> Vec<String> {
    argv(&["systemctl", if on { "enable" } else { "disable" }, "--now", unit])
}

/// This machine's address on the network, to say how to reach it.
fn address() -> Option<String> {
    let out = run(&argv(&["ip", "-4", "-o", "addr", "show", "scope", "global"])).ok()?;
    let word = out.split_whitespace().skip_while(|w| *w != "inet").nth(1)?;
    Some(word.split('/').next()?.to_string())
}

pub fn service_rows(s: &[Service]) -> Vec<Row> {
    let t = crate::i18n::t;
    let addr = s.iter().any(|x| x.active).then(address).flatten();
    s.iter()
        .map(|x| {
            let mut v = t(if x.active { "on" } else { "off" }).to_string();
            if x.active != x.enabled {
                v += &format!("  ({})", t(if x.enabled { "starts at boot" } else { "not at boot" }));
            }
            if let (true, Some(a)) = (x.active, &addr) {
                let user = std::env::var("USER").unwrap_or_default();
                v += &format!("  {}", if x.unit.starts_with("ssh") { format!("ssh {user}@{a}") } else { format!("\\\\{a}") });
            }
            row("share", &x.unit, x.label, v, if x.active { Tone::On } else { Tone::Off })
        })
        .collect()
}

pub fn service_key(p: &Shared, row: Option<&Row>, enter: bool) -> Option<Prompt> {
    let r = row.filter(|r| enter && r.id == "share")?;
    let on = r.tone != Tone::On;
    let cmd = service_cmd(&r.arg, on);
    apply(p, if on { "sharing on" } else { "sharing off" }, move || run(&cmd).map(|_| ()));
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports() {
        assert_eq!(port_spec("8080").as_deref(), Some("8080/tcp"));
        assert_eq!(port_spec(" 53/udp ").as_deref(), Some("53/udp"));
        assert_eq!(port_spec("6000-6010/tcp").as_deref(), Some("6000-6010/tcp"));
        assert_eq!(port_spec("0"), None);
        assert_eq!(port_spec("70000"), None);
        assert_eq!(port_spec("80/icmp"), None);
        assert_eq!(port_spec("ssh"), None);
    }

    #[test]
    fn command_lines() {
        assert_eq!(
            port_cmds(Tool::Firewalld, "8080/tcp", true),
            vec![argv(&["firewall-cmd", "--permanent", "--add-port=8080/tcp"]), argv(&["firewall-cmd", "--add-port=8080/tcp"])]
        );
        assert_eq!(port_cmds(Tool::Ufw, "53/udp", false), vec![argv(&["pkexec", "ufw", "delete", "allow", "53/udp"])]);
        assert_eq!(power_cmds(Tool::Firewalld, false), vec![argv(&["systemctl", "disable", "--now", "firewalld.service"])]);
        assert_eq!(power_cmds(Tool::Ufw, true), vec![argv(&["pkexec", "ufw", "--force", "enable"])]);
        assert_eq!(service_cmd("sshd.service", true), argv(&["systemctl", "enable", "--now", "sshd.service"]));
    }

    #[test]
    fn ufw_status() {
        let s = "Status: active\n\nTo                         Action      From\n--                         ------      ----\n22/tcp                     ALLOW       Anywhere\n8080/tcp                   ALLOW       Anywhere\n22/tcp (v6)                ALLOW       Anywhere (v6)\n";
        assert_eq!(parse_ufw(s), (true, vec!["22/tcp".to_string(), "8080/tcp".to_string()]));
        assert_eq!(parse_ufw("Status: inactive\n").0, false);
    }
}
