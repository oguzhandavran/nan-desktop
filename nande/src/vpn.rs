//! Network pages in settings: VPN connections (NetworkManager VPN plugins
//! and WireGuard), the Wi-Fi hotspot and the proxy. All through nmcli,
//! which talks to NetworkManager over D-Bus and asks polkit when it must.

use crate::syspage::{apply, argv, row, run, say, Data, Prompt, Row, Shared, Tone};

#[derive(Clone, Debug, PartialEq)]
pub struct Conn {
    pub name: String,
    /// "wireguard", or the VPN plugin ("openvpn", "vpnc"...)
    pub kind: String,
    pub active: bool,
}

/// `nmcli -t -f NAME,TYPE,ACTIVE connection show` lines: the VPN ones.
pub fn parse_conns(text: &str) -> Vec<Conn> {
    text.lines()
        .map(crate::net::nm_fields)
        .filter(|f| f.len() >= 3 && matches!(f[1].as_str(), "vpn" | "wireguard"))
        .map(|f| Conn { name: f[0].clone(), kind: f[1].clone(), active: f[2] == "yes" })
        .collect()
}

pub fn list() -> Vec<Conn> {
    let mut conns = parse_conns(&run(&argv(&["nmcli", "-t", "-f", "NAME,TYPE,ACTIVE", "connection", "show"])).unwrap_or_default());
    // "vpn" says little: name the plugin (openvpn, vpnc...)
    for c in conns.iter_mut().filter(|c| c.kind == "vpn") {
        if let Ok(t) = run(&argv(&["nmcli", "-g", "vpn.service-type", "connection", "show", &c.name])) {
            c.kind = t.trim().rsplit('.').next().unwrap_or("vpn").to_string();
        }
    }
    conns
}

/// The nmcli line that imports a WireGuard .conf or an OpenVPN .ovpn file.
pub fn import_cmd(path: &str) -> Result<Vec<String>, String> {
    let ext = std::path::Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let kind = match ext.as_str() {
        "conf" => "wireguard",
        "ovpn" => "openvpn",
        _ => return Err(crate::i18n::t("pick a WireGuard .conf or an OpenVPN .ovpn file").into()),
    };
    Ok(argv(&["nmcli", "connection", "import", "type", kind, "file", path]))
}

pub fn vpn_rows(conns: &[Conn]) -> Vec<Row> {
    conns
        .iter()
        .map(|c| {
            let state = crate::i18n::t(if c.active { "connected" } else { "off" });
            row("vpn", &c.name, &c.name, format!("{state}  ({})", c.kind), if c.active { Tone::On } else { Tone::Off })
        })
        .collect()
}

pub fn vpn_key(p: &Shared, row: Option<&Row>, enter: bool, ch: Option<char>) -> Option<Prompt> {
    match (ch, row) {
        (Some('i'), _) => return Some(Prompt::new("import", "file to import: ").path().text("~/")),
        (Some('d'), Some(r)) => return Some(Prompt { parts: vec![r.arg.clone()], ..Prompt::new("vpn-delete", &crate::i18n::tf("type yes to remove {}: ", &[&r.arg])) }),
        _ => {}
    }
    let r = row.filter(|_| enter)?;
    let up = r.tone != Tone::On;
    let cmd = argv(&["nmcli", "connection", if up { "up" } else { "down" }, "id", &r.arg]);
    apply(p, if up { "connected" } else { "disconnected" }, move || run(&cmd).map(|_| ()));
    None
}

// ── hotspot ──

/// The connection nmcli makes for `device wifi hotspot`.
const HOTSPOT: &str = "Hotspot";

#[derive(Clone, Debug, Default)]
pub struct Hotspot {
    pub active: bool,
    /// a saved hotspot exists (its password is kept by NetworkManager)
    pub saved: bool,
    pub ssid: String,
    /// typed on this page, not saved anywhere by us
    pub password: Option<String>,
    /// a Wi-Fi device that can be an access point
    pub can: bool,
}

/// The hotspot command: a new password makes a new hotspot, else the saved one comes up.
pub fn hotspot_start(ssid: &str, password: Option<&str>) -> Vec<String> {
    match password {
        Some(pw) => argv(&["nmcli", "device", "wifi", "hotspot", "con-name", HOTSPOT, "ssid", ssid, "password", pw]),
        None => argv(&["nmcli", "connection", "up", "id", HOTSPOT]),
    }
}

impl Hotspot {
    pub fn read() -> Hotspot {
        let host = std::fs::read_to_string("/etc/hostname").unwrap_or_default().trim().to_string();
        let mut h = Hotspot { ssid: format!("Hotspot-{}", if host.is_empty() { "nande" } else { &host }), ..Default::default() };
        let devs = run(&argv(&["nmcli", "-t", "-f", "GENERAL.TYPE,WIFI-PROPERTIES.AP", "device", "show"])).unwrap_or_default();
        h.can = devs.lines().collect::<Vec<_>>().windows(2).any(|w| w[0] == "GENERAL.TYPE:wifi" && w[1] == "WIFI-PROPERTIES.AP:yes");
        if let Ok(t) = run(&argv(&["nmcli", "-t", "-g", "802-11-wireless.ssid,GENERAL.STATE", "connection", "show", HOTSPOT])) {
            let mut l = t.lines();
            h.saved = true;
            if let Some(s) = l.next().filter(|s| !s.is_empty()) {
                h.ssid = s.to_string();
            }
            h.active = l.next().is_some_and(|s| s.contains("activated"));
        }
        h
    }

    pub fn rows(&self) -> Vec<Row> {
        let t = crate::i18n::t;
        if !self.can {
            return vec![row("", "", "hotspot", t("this Wi-Fi card cannot share a connection").into(), Tone::Warn)];
        }
        let pw = match (&self.password, self.saved) {
            (Some(p), _) => "•".repeat(p.chars().count()),
            (None, true) => t("(saved)").into(),
            (None, false) => t("(not set)").into(),
        };
        vec![
            row("hs-on", "", "hotspot", t(if self.active { "on" } else { "off" }).into(), if self.active { Tone::On } else { Tone::Off }),
            row("hs-name", "", "network name", self.ssid.clone(), Tone::Normal),
            row("hs-pass", "", "password", pw, Tone::Normal),
            row("", "", "", t("the Wi-Fi connection drops while the hotspot runs").into(), Tone::Dim),
        ]
    }
}

pub fn hotspot_key(p: &Shared, row: Option<&Row>, enter: bool) -> Option<Prompt> {
    let r = row.filter(|_| enter)?;
    let h = match &p.lock().unwrap().data {
        Some(Data::Hotspot(h)) => h.clone(),
        _ => return None,
    };
    match r.id {
        "hs-name" => Some(Prompt::new("hs-name", "network name: ").text(&h.ssid)),
        "hs-pass" => Some(Prompt::new("hs-pass", "password (8 or more characters): ").secret()),
        "hs-on" if h.active => {
            apply(p, "hotspot stopped", || run(&argv(&["nmcli", "connection", "down", "id", HOTSPOT])).map(|_| ()));
            None
        }
        "hs-on" if h.password.is_none() && !h.saved => Some(Prompt::new("hs-pass-start", "password (8 or more characters): ").secret()),
        "hs-on" => {
            let cmd = hotspot_start(&h.ssid, h.password.as_deref());
            apply(p, "hotspot started", move || run(&cmd).map(|_| ()));
            None
        }
        _ => None,
    }
}

// ── proxy ──

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Proxy {
    /// "none", "manual" or "auto"
    pub mode: String,
    /// host:port for http and https
    pub server: String,
    /// hosts that skip the proxy, comma separated
    pub skip: String,
    /// the PAC file's URL for "auto"
    pub pac: String,
}

const MODES: [&str; 3] = ["none", "manual", "auto"];
const SKIP: &str = "localhost,127.0.0.1,::1";

/// The systemd user environment file NaNDE writes the proxy to.
fn env_file() -> std::path::PathBuf {
    crate::config::path().parent().map(|d| d.parent().unwrap_or(d).to_path_buf()).unwrap_or_default().join("environment.d/90-nande-proxy.conf")
}

impl Proxy {
    pub fn read() -> Proxy {
        Proxy::parse(&std::fs::read_to_string(env_file()).unwrap_or_default())
    }

    /// Back from the file `env_text` wrote.
    pub fn parse(text: &str) -> Proxy {
        let mut p = Proxy { mode: "none".into(), skip: SKIP.into(), ..Default::default() };
        for l in text.lines() {
            if let Some(m) = l.strip_prefix("# mode=") {
                p.mode = m.trim().into();
            } else if let Some(u) = l.strip_prefix("# pac=") {
                p.pac = u.trim().into();
            } else if let Some(v) = l.strip_prefix("http_proxy=") {
                p.server = v.trim().trim_start_matches("http://").trim_end_matches('/').into();
            } else if let Some(v) = l.strip_prefix("no_proxy=") {
                p.skip = v.trim().into();
            }
        }
        p
    }

    /// The environment variables for this proxy (empty when there is none).
    pub fn vars(&self) -> Vec<(&'static str, String)> {
        if self.mode != "manual" || self.server.is_empty() {
            return Vec::new();
        }
        let url = format!("http://{}/", self.server);
        let mut v = Vec::new();
        for k in ["http_proxy", "https_proxy", "ftp_proxy", "HTTP_PROXY", "HTTPS_PROXY", "FTP_PROXY"] {
            v.push((k, url.clone()));
        }
        v.push(("no_proxy", self.skip.clone()));
        v.push(("NO_PROXY", self.skip.clone()));
        v
    }

    /// The environment.d file: the variables, with mode and PAC as comments
    /// (no variable says "use this PAC file").
    pub fn env_text(&self) -> String {
        let mut s = format!("# Written by NaNDE settings (proxy).\n# mode={}\n", self.mode);
        if !self.pac.is_empty() {
            s += &format!("# pac={}\n", self.pac);
        }
        for (k, v) in self.vars() {
            s += &format!("{k}={v}\n");
        }
        s
    }

    /// gsettings lines for GNOME/GTK apps and browsers that read org.gnome.system.proxy.
    pub fn gsettings(&self) -> Vec<Vec<String>> {
        let set = |schema: &str, key: &str, v: String| argv(&["gsettings", "set", schema, key, &v]);
        let mode = if self.mode == "manual" && self.server.is_empty() { "none" } else { self.mode.as_str() };
        let mut out = vec![set("org.gnome.system.proxy", "mode", mode.into())];
        let (host, port) = self.server.rsplit_once(':').unwrap_or((&self.server, "8080"));
        for s in ["org.gnome.system.proxy.http", "org.gnome.system.proxy.https"] {
            out.push(set(s, "host", host.into()));
            out.push(set(s, "port", port.parse::<u16>().unwrap_or(8080).to_string()));
        }
        let hosts: Vec<String> = self.skip.split(',').map(|h| format!("'{}'", h.trim())).filter(|h| h != "''").collect();
        out.push(set("org.gnome.system.proxy", "ignore-hosts", format!("[{}]", hosts.join(", "))));
        out.push(set("org.gnome.system.proxy", "autoconfig-url", self.pac.clone()));
        out
    }

    pub fn rows(&self) -> Vec<Row> {
        let t = crate::i18n::t;
        let unset = |s: &str| if s.is_empty() { t("(not set)").to_string() } else { s.to_string() };
        let mut rows = vec![row("px-mode", "", "proxy", t(&self.mode).into(), Tone::Choice)];
        match self.mode.as_str() {
            "manual" => {
                rows.push(row("px-server", "", "server (host:port)", unset(&self.server), Tone::Normal));
                rows.push(row("px-skip", "", "no proxy for", unset(&self.skip), Tone::Normal));
            }
            "auto" => rows.push(row("px-pac", "", "configuration url", unset(&self.pac), Tone::Normal)),
            _ => {}
        }
        rows.push(row("", "", "", t("apps started from now on use it; GNOME apps at once").into(), Tone::Dim));
        rows
    }

    /// Save, export to NaNDE's own environment (apps it starts from now on)
    /// and to gsettings. Called on the compositor thread: the environment
    /// must not change while another thread reads it.
    fn store(&self, p: &Shared) {
        let file = env_file();
        let r = if self.mode == "none" {
            match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        } else {
            file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&file, self.env_text()))
        };
        if let Err(e) = r {
            say(p, &format!("{}: {e}", file.display()), true);
            return;
        }
        for k in ["http_proxy", "https_proxy", "ftp_proxy", "HTTP_PROXY", "HTTPS_PROXY", "FTP_PROXY", "no_proxy", "NO_PROXY"] {
            std::env::remove_var(k);
        }
        for (k, v) in self.vars() {
            std::env::set_var(k, v);
        }
        p.lock().unwrap().data = Some(Data::Proxy(self.clone()));
        if crate::net::have("gsettings") {
            let cmds = self.gsettings();
            apply(p, "proxy saved", move || cmds.iter().try_for_each(|c| run(c).map(|_| ())));
        } else {
            say(p, crate::i18n::t("proxy saved"), false);
        }
    }
}

pub fn proxy_key(p: &Shared, row: Option<&Row>, enter: bool, dir: i64) -> Option<Prompt> {
    let r = row?;
    let mut x = match &p.lock().unwrap().data {
        Some(Data::Proxy(x)) => x.clone(),
        _ => return None,
    };
    match r.id {
        "px-mode" if dir != 0 || enter => {
            let at = MODES.iter().position(|m| *m == x.mode).unwrap_or(0) as i64;
            x.mode = MODES[(at + if dir == 0 { 1 } else { dir }).rem_euclid(3) as usize].into();
            x.store(p);
            None
        }
        "px-server" if enter => Some(Prompt::new("px-server", "proxy server (host:port): ").text(&x.server)),
        "px-skip" if enter => Some(Prompt::new("px-skip", "no proxy for (comma separated): ").text(&x.skip)),
        "px-pac" if enter => Some(Prompt::new("px-pac", "configuration (PAC) url: ").text(&x.pac)),
        _ => None,
    }
}

/// host:port with a port number.
pub fn valid_server(s: &str) -> bool {
    s.rsplit_once(':').is_some_and(|(h, p)| !h.is_empty() && !h.contains(['/', ' ']) && p.parse::<u16>().is_ok_and(|p| p > 0))
}

pub fn submit(p: &Shared, q: Prompt) -> Option<Prompt> {
    let t = q.text.trim().to_string();
    match q.tag {
        "import" => {
            let path = crate::config::expand(&t);
            match import_cmd(&path) {
                Ok(cmd) => apply(p, "connection imported", move || run(&cmd).map(|_| ())),
                Err(e) => say(p, &e, true),
            }
        }
        "vpn-delete" if t == "yes" || t == crate::i18n::t("yes") => {
            let cmd = argv(&["nmcli", "connection", "delete", "id", &q.parts[0]]);
            apply(p, "connection removed", move || run(&cmd).map(|_| ()));
        }
        "hs-name" | "hs-pass" | "hs-pass-start" => {
            if q.tag != "hs-name" && t.chars().count() < 8 {
                say(p, crate::i18n::t("a hotspot password needs 8 or more characters"), true);
                return None;
            }
            let mut g = p.lock().unwrap();
            let Some(Data::Hotspot(h)) = g.data.as_mut() else { return None };
            match q.tag {
                "hs-name" if !t.is_empty() => h.ssid = t,
                "hs-name" => {}
                _ => h.password = Some(q.text.clone()),
            }
            let start = q.tag == "hs-pass-start" || h.active;
            let cmd = hotspot_start(&h.ssid, h.password.as_deref());
            drop(g);
            // a running hotspot restarts with the new name or password
            if start {
                apply(p, "hotspot started", move || run(&cmd).map(|_| ()));
            }
        }
        "px-server" | "px-skip" | "px-pac" => {
            let mut x = match &p.lock().unwrap().data {
                Some(Data::Proxy(x)) => x.clone(),
                _ => return None,
            };
            match q.tag {
                "px-server" if !t.is_empty() && !valid_server(&t) => {
                    say(p, crate::i18n::t("write the server as host:port"), true);
                    return None;
                }
                "px-server" => x.server = t,
                "px-skip" => x.skip = if t.is_empty() { SKIP.into() } else { t },
                _ => x.pac = t,
            }
            x.store(p);
        }
        _ => {}
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vpn_lines() {
        let c = parse_conns("wg0:wireguard:yes\nhome:802-11-wireless:yes\nwork\\:vpn:vpn:no\n");
        assert_eq!(c.len(), 2);
        assert_eq!(c[0], Conn { name: "wg0".into(), kind: "wireguard".into(), active: true });
        assert_eq!(c[1].name, "work:vpn");
        assert!(!c[1].active);
    }

    #[test]
    fn import_lines() {
        assert_eq!(import_cmd("/h/a/wg0.conf").unwrap(), argv(&["nmcli", "connection", "import", "type", "wireguard", "file", "/h/a/wg0.conf"]));
        assert_eq!(import_cmd("x.OVPN").unwrap()[4], "openvpn");
        assert!(import_cmd("x.txt").is_err());
    }

    #[test]
    fn hotspot_lines() {
        assert_eq!(
            hotspot_start("cafe", Some("secret12")),
            argv(&["nmcli", "device", "wifi", "hotspot", "con-name", "Hotspot", "ssid", "cafe", "password", "secret12"])
        );
        assert_eq!(hotspot_start("cafe", None), argv(&["nmcli", "connection", "up", "id", "Hotspot"]));
    }

    #[test]
    fn proxy_round_trip() {
        let p = Proxy { mode: "manual".into(), server: "10.0.0.1:3128".into(), skip: "localhost,.lan".into(), pac: String::new() };
        let text = p.env_text();
        assert!(text.contains("https_proxy=http://10.0.0.1:3128/\n"));
        assert!(text.contains("NO_PROXY=localhost,.lan\n"));
        assert_eq!(Proxy::parse(&text), p);
        let auto = Proxy { mode: "auto".into(), pac: "http://wpad/wpad.dat".into(), ..p.clone() };
        assert!(auto.vars().is_empty());
        assert_eq!(Proxy::parse(&auto.env_text()).pac, "http://wpad/wpad.dat");
        assert_eq!(Proxy::parse("").mode, "none");
    }

    #[test]
    fn proxy_gsettings() {
        let p = Proxy { mode: "manual".into(), server: "proxy.lan:8000".into(), skip: "localhost, .lan".into(), pac: String::new() };
        let g = p.gsettings();
        assert_eq!(g[0], argv(&["gsettings", "set", "org.gnome.system.proxy", "mode", "manual"]));
        assert!(g.contains(&argv(&["gsettings", "set", "org.gnome.system.proxy.https", "port", "8000"])));
        assert!(g.contains(&argv(&["gsettings", "set", "org.gnome.system.proxy", "ignore-hosts", "['localhost', '.lan']"])));
        let none = Proxy { mode: "manual".into(), ..Default::default() };
        assert_eq!(none.gsettings()[0][4], "none");
    }

    #[test]
    fn servers() {
        assert!(valid_server("proxy.lan:3128"));
        assert!(!valid_server("proxy.lan"));
        assert!(!valid_server("http://x:1"));
        assert!(!valid_server(":80"));
    }

    #[test]
    fn eap_line() {
        let a = crate::net::eap_profile("eduroam", "ali@uni.edu", "pw", false);
        let s = a.join(" ");
        assert!(s.starts_with("nmcli connection add type wifi con-name eduroam ssid eduroam"));
        assert!(s.contains("wifi-sec.key-mgmt wpa-eap 802-1x.eap peap 802-1x.phase2-auth mschapv2"));
        assert!(s.ends_with("802-1x.identity ali@uni.edu 802-1x.password pw"));
        assert!(crate::net::eap_profile("x", "u", "p", true).join(" ").contains("802-1x.eap ttls 802-1x.phase2-auth pap"));
    }
}
