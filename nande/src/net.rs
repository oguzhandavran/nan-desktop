//! Wi-Fi (NetworkManager, via nmcli) and Bluetooth (BlueZ, via bluetoothctl).
//! Status is polled on a worker thread every few seconds; actions run on their
//! own threads and poll again when done. The compositor only reads the slot.

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Ap {
    pub ssid: String,
    pub signal: u8,
    pub secure: bool,
    pub active: bool,
    /// A saved NetworkManager profile exists for it.
    pub known: bool,
    /// WPA-Enterprise (802.1X): asks for a user name as well as a password.
    pub enterprise: bool,
}

#[derive(Clone, Debug)]
pub struct BtDev {
    pub mac: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
}

/// A PipeWire/PulseAudio sink (output) or source (input).
#[derive(Clone, Debug)]
pub struct AudioDev {
    pub name: String,
    pub desc: String,
    pub volume: u32,
    pub mute: bool,
    pub default: bool,
    pub input: bool,
    /// (port name, description, usable), and the active port's name.
    pub ports: Vec<(String, String, bool)>,
    pub port: Option<String>,
    /// an app's playback stream ("#<index>" as the name); `port` holds
    /// the name of the output it plays on
    pub app: bool,
}

impl AudioDev {
    /// "Built-in Audio · Speakers" when the device has a choice of ports.
    pub fn label(&self) -> String {
        let port = self.port.as_ref().and_then(|p| self.ports.iter().find(|q| &q.0 == p));
        // "Built-in Audio Analog Stereo" says nothing the port name doesn't
        let mut desc = self.desc.as_str();
        for tail in [" Analog Stereo", " Digital Stereo (HDMI)", " Digital Stereo", " Mono"] {
            desc = desc.strip_suffix(tail).unwrap_or(desc);
        }
        match port {
            Some((_, d, _)) if self.ports.len() > 1 => format!("{desc} · {d}"),
            _ => desc.to_string(),
        }
    }
}

#[derive(Default)]
pub struct Net {
    /// nmcli / bluetoothctl present.
    pub has_nm: bool,
    pub has_bt: bool,
    pub wifi_on: bool,
    pub aps: Vec<Ap>,
    pub bt_on: bool,
    pub bt: Vec<BtDev>,
    pub bt_scanning: bool,
    pub wifi_scanning: bool,
    /// An action in flight, shown in the panel.
    pub busy: Option<String>,
    /// Last action result: text, success, when.
    pub msg: Option<(String, bool, Instant)>,
    pub polling: bool,
    pub polled: Option<Instant>,
    pub has_audio: bool,
    /// Outputs first, then inputs.
    pub audio: Vec<AudioDev>,
    /// Apps recording from a microphone right now (not from a monitor).
    pub mic_users: Vec<String>,
    /// NetworkManager VPN and WireGuard profiles: (name, active).
    pub vpns: Vec<(String, bool)>,
}

impl Net {
    pub fn active_ap(&self) -> Option<&Ap> {
        self.aps.iter().find(|a| a.active)
    }
    pub fn bt_connected(&self) -> impl Iterator<Item = &BtDev> {
        self.bt.iter().filter(|d| d.connected)
    }
    pub fn default_output(&self) -> Option<&AudioDev> {
        self.audio.iter().find(|d| d.default && !d.input)
    }
}

pub type Slot = Arc<Mutex<Net>>;

pub enum Op {
    WifiPower(bool),
    WifiRescan,
    Connect { ssid: String, password: Option<String>, known: bool },
    /// A WPA-Enterprise network: PEAP or TTLS with a user name and password.
    ConnectEap { ssid: String, identity: String, password: String, ttls: bool },
    Disconnect(String),
    Forget(String),
    /// Bring a saved connection (a VPN) up.
    Up(String),
    BtPower(bool),
    BtScan,
    BtConnect(String),
    BtDisconnect(String),
    BtPair(String),
    BtRemove(String),
    /// Make this sink/source the default and move playing streams to it.
    AudioDefault { name: String, input: bool },
    AudioVolume { name: String, input: bool, delta: i32 },
    AudioMute { name: String, input: bool },
    AudioPort { name: String, input: bool, port: String },
    /// Move an app's stream ("#<index>") to another output.
    AudioMove { stream: String, sink: String },
}

pub fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    match Command::new(cmd).args(args).output() {
        Ok(o) if o.status.success() => Ok(String::from_utf8_lossy(&o.stdout).into_owned()),
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            let out = String::from_utf8_lossy(&o.stdout);
            let line = err
                .lines()
                .chain(out.lines())
                .map(str::trim)
                .rfind(|l| !l.is_empty())
                .unwrap_or("failed")
                .trim_start_matches("Error: ")
                .to_string();
            Err(line)
        }
        Err(e) => Err(format!("{cmd}: {e}")),
    }
}

/// The nmcli line that saves a WPA-Enterprise profile: PEAP with MSCHAPv2
/// inside, or TTLS with PAP inside (what most universities and offices use).
pub fn eap_profile(ssid: &str, identity: &str, password: &str, ttls: bool) -> Vec<String> {
    let (eap, inner) = if ttls { ("ttls", "pap") } else { ("peap", "mschapv2") };
    [
        "nmcli", "connection", "add", "type", "wifi", "con-name", ssid, "ssid", ssid,
        "wifi-sec.key-mgmt", "wpa-eap", "802-1x.eap", eap, "802-1x.phase2-auth", inner,
        "802-1x.identity", identity, "802-1x.password", password,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

pub fn have(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
        .unwrap_or(false)
}

/// Split one `nmcli -t` line on unescaped ':' and unescape `\:` / `\\`.
pub fn nm_fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut esc = false;
    for c in line.chars() {
        if esc {
            out.last_mut().unwrap().push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == ':' {
            out.push(String::new());
        } else {
            out.last_mut().unwrap().push(c);
        }
    }
    out
}

fn bt_list(filter: Option<&str>) -> Vec<(String, String)> {
    let mut args = vec!["devices"];
    if let Some(f) = filter {
        args.push(f);
    }
    run("bluetoothctl", &args)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("Device ")?;
            let (mac, name) = rest.split_once(' ').unwrap_or((rest, rest));
            Some((mac.to_string(), name.to_string()))
        })
        .collect()
}

fn read_status(has_nm: bool, has_bt: bool) -> (bool, Vec<Ap>, bool, Vec<BtDev>) {
    let (mut wifi_on, mut aps) = (false, Vec::new());
    if has_nm {
        wifi_on = run("nmcli", &["radio", "wifi"]).map(|s| s.trim() == "enabled").unwrap_or(false);
        if wifi_on {
            let known: Vec<String> = run("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show"])
                .unwrap_or_default()
                .lines()
                .map(nm_fields)
                .filter(|f| f.len() >= 2 && f[1] == "802-11-wireless")
                .map(|f| f[0].clone())
                .collect();
            let list = run("nmcli", &["-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list", "--rescan", "no"])
                .unwrap_or_default();
            for f in list.lines().map(nm_fields) {
                if f.len() < 4 || f[1].is_empty() {
                    continue;
                }
                let ap = Ap {
                    ssid: f[1].clone(),
                    signal: f[2].parse().unwrap_or(0),
                    secure: !f[3].is_empty() && f[3] != "--",
                    active: f[0] == "*",
                    known: known.contains(&f[1]),
                    enterprise: f[3].contains("802.1X"),
                };
                // one row per SSID: keep the strongest / the one in use
                match aps.iter_mut().find(|a: &&mut Ap| a.ssid == ap.ssid) {
                    Some(a) => {
                        a.active |= ap.active;
                        a.signal = a.signal.max(ap.signal);
                    }
                    None => aps.push(ap),
                }
            }
            aps.sort_by(|a, b| b.active.cmp(&a.active).then(b.known.cmp(&a.known)).then(b.signal.cmp(&a.signal)));
        }
    }

    let (mut bt_on, mut bt) = (false, Vec::new());
    if has_bt {
        bt_on = run("bluetoothctl", &["show"])
            .map(|s| s.lines().any(|l| l.trim() == "Powered: yes"))
            .unwrap_or(false);
        if bt_on {
            let paired: Vec<String> = bt_list(Some("Paired")).into_iter().map(|d| d.0).collect();
            let connected: Vec<String> = bt_list(Some("Connected")).into_iter().map(|d| d.0).collect();
            for (mac, name) in bt_list(None) {
                let is_paired = paired.contains(&mac);
                // discovered devices without a real name are noise
                if !is_paired && name.replace('-', ":").eq_ignore_ascii_case(&mac) {
                    continue;
                }
                bt.push(BtDev { connected: connected.contains(&mac), paired: is_paired, mac, name });
            }
            bt.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.paired.cmp(&a.paired)).then(a.name.cmp(&b.name)));
        }
    }
    (wifi_on, aps, bt_on, bt)
}

fn read_audio() -> Vec<AudioDev> {
    let json = |args: &[&str]| -> serde_json::Value {
        let mut a = vec!["-f", "json"];
        a.extend_from_slice(args);
        run("pactl", &a).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    };
    let info = json(&["info"]);
    let def_sink = info["default_sink_name"].as_str().unwrap_or("").to_string();
    let def_source = info["default_source_name"].as_str().unwrap_or("").to_string();
    let mut out = Vec::new();
    for (kind, input, def) in [("sinks", false, &def_sink), ("sources", true, &def_source)] {
        let list = json(&["list", kind]);
        for d in list.as_array().into_iter().flatten() {
            let name = d["name"].as_str().unwrap_or("").to_string();
            if name.is_empty() || name.ends_with(".monitor") {
                continue;
            }
            let volume = d["volume"]
                .as_object()
                .and_then(|v| v.values().next())
                .and_then(|c| c["value_percent"].as_str())
                .and_then(|p| p.trim_end_matches('%').parse().ok())
                .unwrap_or(0);
            let ports = d["ports"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| {
                    (
                        p["name"].as_str().unwrap_or("").to_string(),
                        p["description"].as_str().unwrap_or("").to_string(),
                        p["availability"].as_str() != Some("not available"),
                    )
                })
                .collect();
            out.push(AudioDev {
                default: &name == def,
                desc: d["description"].as_str().unwrap_or(&name).to_string(),
                volume,
                mute: d["mute"].as_bool().unwrap_or(false),
                input,
                ports,
                port: d["active_port"].as_str().map(String::from),
                name,
                app: false,
            });
        }
    }
    // apps playing now, each with its own level
    let sinks = json(&["list", "sinks"]);
    let sink_name = |idx: u64| sinks.as_array().into_iter().flatten().find(|s| s["index"].as_u64() == Some(idx)).and_then(|s| s["name"].as_str()).map(String::from);
    for st in json(&["list", "sink-inputs"]).as_array().into_iter().flatten() {
        let p = &st["properties"];
        if p["media.name"].as_str() == Some("Peak detect") {
            continue;
        }
        let Some(index) = st["index"].as_u64() else { continue };
        let app = p["application.name"].as_str().or(p["application.process.binary"].as_str()).unwrap_or("app");
        let volume = st["volume"]
            .as_object()
            .and_then(|v| v.values().next())
            .and_then(|c| c["value_percent"].as_str())
            .and_then(|p| p.trim_end_matches('%').parse().ok())
            .unwrap_or(0);
        out.push(AudioDev {
            name: format!("#{index}"),
            desc: app.to_string(),
            volume,
            mute: st["mute"].as_bool().unwrap_or(false),
            default: false,
            input: false,
            ports: Vec::new(),
            port: st["sink"].as_u64().and_then(sink_name),
            app: true,
        });
    }
    out
}

fn read_vpns() -> Vec<(String, bool)> {
    run("nmcli", &["-t", "-f", "NAME,TYPE,ACTIVE", "connection", "show"])
        .unwrap_or_default()
        .lines()
        .map(nm_fields)
        .filter(|f| f.len() >= 3 && matches!(f[1].as_str(), "vpn" | "wireguard"))
        .map(|f| (f[0].clone(), f[2] == "yes"))
        .collect()
}

/// Apps with a recording stream on a real source (monitors are playback
/// taps, e.g. the visualizer, and do not count).
fn read_mic_users() -> Vec<String> {
    let json = |args: &[&str]| -> serde_json::Value {
        let mut a = vec!["-f", "json"];
        a.extend_from_slice(args);
        run("pactl", &a).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    };
    let sources = json(&["list", "sources"]);
    let monitor: Vec<u64> = sources
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["name"].as_str().is_some_and(|n| n.ends_with(".monitor")) || !s["monitor_of_sink"].is_null() && s["monitor_of_sink"].as_str() != Some("n/a"))
        .filter_map(|s| s["index"].as_u64())
        .collect();
    let mut users: Vec<String> = json(&["list", "source-outputs"])
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["source"].as_u64().is_some_and(|i| !monitor.contains(&i)))
        // peak meters (pavucontrol) are not recording
        .filter(|o| o["properties"]["media.name"].as_str() != Some("Peak detect"))
        .map(|o| {
            let p = &o["properties"];
            p["application.name"].as_str().or(p["application.process.binary"].as_str()).unwrap_or("app").to_string()
        })
        .collect();
    users.sort();
    users.dedup();
    users
}

/// Refresh the status in the background (no-op if one is already running).
pub fn poll(slot: Slot) {
    {
        let mut n = slot.lock().unwrap();
        if n.polling {
            return;
        }
        n.polling = true;
        if n.polled.is_none() {
            n.has_nm = have("nmcli");
            n.has_bt = have("bluetoothctl");
        }
    }
    std::thread::spawn(move || {
        let (has_nm, has_bt) = {
            let n = slot.lock().unwrap();
            (n.has_nm, n.has_bt)
        };
        let (wifi_on, aps, bt_on, bt) = read_status(has_nm, has_bt);
        let audio = read_audio();
        let mic = read_mic_users();
        let vpns = if has_nm { read_vpns() } else { Vec::new() };
        let mut n = slot.lock().unwrap();
        n.mic_users = mic;
        n.vpns = vpns;
        n.has_audio = !audio.is_empty();
        n.audio = audio;
        n.wifi_on = wifi_on;
        n.aps = aps;
        n.bt_on = bt_on;
        n.bt = bt;
        n.polling = false;
        n.polled = Some(Instant::now());
    });
}

pub fn due(slot: &Slot, every: Duration) -> bool {
    let n = slot.lock().unwrap();
    !n.polling && n.polled.is_none_or(|t| t.elapsed() >= every)
}

fn finish(slot: &Slot, r: Result<String, String>) {
    {
        let mut n = slot.lock().unwrap();
        n.busy = None;
        n.msg = Some(match r {
            Ok(m) => (m, true, Instant::now()),
            Err(e) => (e, false, Instant::now()),
        });
        n.polling = false;
    }
    poll(slot.clone());
}

/// Run an action on a worker thread.
pub fn act(slot: Slot, op: Op) {
    let label = match &op {
        Op::WifiPower(true) => crate::i18n::t("turning wifi on").to_string(),
        Op::WifiPower(false) => crate::i18n::t("turning wifi off").to_string(),
        Op::WifiRescan => crate::i18n::t("scanning").to_string(),
        Op::Connect { ssid, .. } | Op::ConnectEap { ssid, .. } => crate::i18n::tf("connecting to {}", &[ssid]),
        Op::Disconnect(s) => crate::i18n::tf("disconnecting {}", &[s]),
        Op::Up(s) => crate::i18n::tf("connecting {}", &[s]),
        Op::Forget(s) => crate::i18n::tf("forgetting {}", &[s]),
        Op::BtPower(true) => crate::i18n::t("turning bluetooth on").to_string(),
        Op::BtPower(false) => crate::i18n::t("turning bluetooth off").to_string(),
        Op::BtScan => crate::i18n::t("looking for devices").to_string(),
        Op::BtConnect(_) => crate::i18n::t("connecting").to_string(),
        Op::BtDisconnect(_) => crate::i18n::t("disconnecting").to_string(),
        Op::BtPair(_) => crate::i18n::t("pairing").to_string(),
        Op::BtRemove(_) => crate::i18n::t("removing").to_string(),
        Op::AudioDefault { .. } => crate::i18n::t("switching output").to_string(),
        Op::AudioVolume { .. } | Op::AudioMute { .. } | Op::AudioPort { .. } | Op::AudioMove { .. } => String::new(),
    };
    // quick audio tweaks: no busy line, no message, just a fresh poll
    let quick = match &op {
        Op::AudioVolume { name, delta, .. } if name.starts_with('#') => Some(vec!["set-sink-input-volume".into(), name[1..].to_string(), format!("{delta:+}%")]),
        Op::AudioMute { name, .. } if name.starts_with('#') => Some(vec!["set-sink-input-mute".into(), name[1..].to_string(), "toggle".into()]),
        Op::AudioMove { stream, sink } => Some(vec!["move-sink-input".into(), stream.trim_start_matches('#').to_string(), sink.clone()]),
        Op::AudioVolume { name, input, delta } => Some(vec![
            (if *input { "set-source-volume" } else { "set-sink-volume" }).to_string(),
            name.clone(),
            format!("{delta:+}%"),
        ]),
        Op::AudioMute { name, input } => Some(vec![
            (if *input { "set-source-mute" } else { "set-sink-mute" }).to_string(),
            name.clone(),
            "toggle".to_string(),
        ]),
        _ => None,
    };
    if let Some(args) = quick {
        std::thread::spawn(move || {
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            let _ = run("pactl", &a);
            slot.lock().unwrap().polling = false;
            poll(slot);
        });
        return;
    }
    {
        let mut n = slot.lock().unwrap();
        match op {
            Op::BtScan if n.bt_scanning => return,
            Op::BtScan => n.bt_scanning = true,
            Op::WifiRescan if n.wifi_scanning => return,
            Op::WifiRescan => n.wifi_scanning = true,
            _ => n.busy = Some(label),
        }
    }
    std::thread::spawn(move || {
        let r = match op {
            Op::WifiPower(on) => {
                if on {
                    let _ = run("rfkill", &["unblock", "wlan"]);
                }
                run("nmcli", &["radio", "wifi", if on { "on" } else { "off" }])
                    .map(|_| crate::i18n::t(if on { "wifi on" } else { "wifi off" }).to_string())
            }
            Op::WifiRescan => {
                let r = run("nmcli", &["device", "wifi", "rescan"]);
                // results trickle in; let NetworkManager collect them
                std::thread::sleep(Duration::from_secs(3));
                slot.lock().unwrap().wifi_scanning = false;
                poll(slot.clone());
                if let Err(e) = r {
                    finish(&slot, Err(e));
                }
                return;
            }
            Op::Connect { ssid, password, known } => {
                let r = match (&password, known) {
                    (None, true) => run("nmcli", &["connection", "up", "id", &ssid]),
                    (Some(pw), _) => run("nmcli", &["device", "wifi", "connect", &ssid, "password", pw]),
                    (None, false) => run("nmcli", &["device", "wifi", "connect", &ssid]),
                };
                // a failed first attempt leaves a broken profile behind; drop it
                if r.is_err() && !known {
                    let _ = run("nmcli", &["connection", "delete", "id", &ssid]);
                }
                r.map(|_| crate::i18n::tf("connected to {}", &[&ssid]))
            }
            Op::ConnectEap { ssid, identity, password, ttls } => {
                let add = eap_profile(&ssid, &identity, &password, ttls);
                let a: Vec<&str> = add.iter().map(String::as_str).collect();
                let r = run(a[0], &a[1..]).and_then(|_| run("nmcli", &["connection", "up", "id", &ssid]));
                if r.is_err() {
                    let _ = run("nmcli", &["connection", "delete", "id", &ssid]);
                }
                r.map(|_| crate::i18n::tf("connected to {}", &[&ssid]))
            }
            Op::Disconnect(ssid) => run("nmcli", &["connection", "down", "id", &ssid]).map(|_| format!("{ssid} disconnected")),
            Op::Forget(ssid) => run("nmcli", &["connection", "delete", "id", &ssid]).map(|_| format!("{ssid} forgotten")),
            Op::Up(name) => run("nmcli", &["connection", "up", "id", &name]).map(|_| format!("{name} connected")),
            Op::BtPower(on) => {
                if on {
                    let _ = run("rfkill", &["unblock", "bluetooth"]);
                }
                run("bluetoothctl", &["power", if on { "on" } else { "off" }])
                    .map(|_| crate::i18n::t(if on { "bluetooth on" } else { "bluetooth off" }).to_string())
            }
            Op::BtScan => {
                // poll while discovery runs so devices show up as they are found
                let s2 = slot.clone();
                let watcher = std::thread::spawn(move || {
                    for _ in 0..6 {
                        std::thread::sleep(Duration::from_secs(2));
                        poll(s2.clone());
                    }
                });
                let r = run("bluetoothctl", &["--timeout", "12", "scan", "on"]);
                let _ = watcher.join();
                slot.lock().unwrap().bt_scanning = false;
                poll(slot.clone());
                if let Err(e) = r {
                    finish(&slot, Err(e));
                }
                return;
            }
            Op::BtConnect(mac) => run("bluetoothctl", &["connect", &mac]).map(|_| "connected".to_string()),
            Op::BtDisconnect(mac) => run("bluetoothctl", &["disconnect", &mac]).map(|_| "disconnected".to_string()),
            Op::BtPair(mac) => run("bluetoothctl", &["pair", &mac])
                .and_then(|_| run("bluetoothctl", &["trust", &mac]))
                .and_then(|_| run("bluetoothctl", &["connect", &mac]))
                .map(|_| crate::i18n::t("paired and connected").to_string()),
            Op::BtRemove(mac) => run("bluetoothctl", &["remove", &mac]).map(|_| "device removed".to_string()),
            Op::AudioDefault { name, input } => {
                let (set, list, mv) = if input {
                    ("set-default-source", "source-outputs", "move-source-output")
                } else {
                    ("set-default-sink", "sink-inputs", "move-sink-input")
                };
                run("pactl", &[set, &name]).map(|_| {
                    // streams already playing follow the new default
                    for id in run("pactl", &["list", "short", list])
                        .unwrap_or_default()
                        .lines()
                        .filter_map(|l| l.split_whitespace().next())
                    {
                        let _ = run("pactl", &[mv, id, &name]);
                    }
                    crate::i18n::t(if input { "input switched" } else { "output switched" }).to_string()
                })
            }
            Op::AudioPort { name, input, port } => {
                let what = if input { "set-source-port" } else { "set-sink-port" };
                run("pactl", &[what, &name, &port]).map(|_| "port switched".to_string())
            }
            Op::AudioVolume { .. } | Op::AudioMute { .. } | Op::AudioMove { .. } => unreachable!(),
        };
        finish(&slot, r);
    });
}

/// The panel's cursor and text input.
#[derive(Default)]
pub struct Panel {
    /// 0 wifi, 1 bluetooth, 2 sound
    pub section: usize,
    pub sel: usize,
    /// Typing a Wi-Fi password: (ssid, text).
    pub input: Option<(String, String)>,
    /// Signing in to a WPA-Enterprise network.
    pub eap: Option<Eap>,
}

/// The two questions a WPA-Enterprise network asks: user name, then password.
#[derive(Default)]
pub struct Eap {
    pub ssid: String,
    /// TTLS instead of PEAP (tab switches)
    pub ttls: bool,
    /// set once the user name is entered; `text` is the password then
    pub identity: Option<String>,
    pub text: String,
}

/// Signal strength as 1..=4 ticks.
pub fn level(signal: u8) -> usize {
    match signal {
        0..=19 => 1,
        20..=44 => 2,
        45..=69 => 3,
        _ => 4,
    }
}
