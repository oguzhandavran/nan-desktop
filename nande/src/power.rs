//! The power page in settings: power profile, battery health, the charge
//! limit and what the lid and the power button do. Battery facts come from
//! /sys/class/power_supply; the lid and button from logind over D-Bus.
//! Writes go through pkexec (polkit), so they wait on a thread.

use crate::syspage::{apply, argv, pkexec_tee, row, run_with_input, Data, Prompt, Row, Shared, Tone};
use std::path::{Path, PathBuf};

const SUPPLY: &str = "/sys/class/power_supply";
/// Our logind drop-in; it sorts after the usual ones so the choice here wins.
const DROPIN_DIR: &str = "/etc/systemd/logind.conf.d";
const DROPIN: &str = "95-nande.conf";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Battery {
    pub name: String,
    /// now and as designed, in Wh (µWh / µAh in sysfs)
    pub full: f64,
    pub design: f64,
    pub cycles: Option<u32>,
    pub status: String,
    /// charge_control_end_threshold, when the laptop has one
    pub limit: Option<u32>,
}

impl Battery {
    pub fn health(&self) -> Option<f64> {
        (self.design > 0.0).then(|| (self.full / self.design * 100.0).min(100.0))
    }
}

/// The batteries under a power_supply folder (a test passes its own).
pub fn batteries(root: &Path) -> Vec<Battery> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<Battery> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|d| std::fs::read_to_string(d.join("type")).is_ok_and(|t| t.trim() == "Battery"))
        .map(|d| {
            let num = |f: &str| std::fs::read_to_string(d.join(f)).ok().and_then(|s| s.trim().parse::<f64>().ok());
            // charge_* is in µAh: times the design voltage (µV) gives µWh
            let volts = num("voltage_min_design").unwrap_or(0.0) / 1e6;
            let wh = |e: &str, c: &str| num(e).map(|v| v / 1e6).or_else(|| num(c).map(|v| v / 1e6 * volts)).unwrap_or(0.0);
            Battery {
                name: d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                full: wh("energy_full", "charge_full"),
                design: wh("energy_full_design", "charge_full_design"),
                cycles: num("cycle_count").map(|c| c as u32).filter(|c| *c > 0),
                status: std::fs::read_to_string(d.join("status")).unwrap_or_default().trim().to_lowercase(),
                limit: num("charge_control_end_threshold").map(|v| v as u32),
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// What logind does: the logind.conf keys, with the settings' labels.
pub const KEYS: [(&str, &str); 3] = [
    ("HandleLidSwitch", "lid closed"),
    ("HandleLidSwitchExternalPower", "lid closed on mains"),
    ("HandlePowerKey", "power button"),
];
const ACTIONS: [&str; 6] = ["suspend", "hibernate", "lock", "poweroff", "ignore", "same"];

#[derive(Clone, Debug, Default)]
pub struct Power {
    pub profiles: Option<crate::profiles::Profiles>,
    pub batteries: Vec<Battery>,
    /// a charge limit picked but not applied yet: (battery, percent)
    pub limit: Option<(String, u32)>,
    /// logind's current answers for KEYS ("" = "same as the lid")
    pub logind: [String; 3],
    /// choices picked but not applied yet
    pub pending: [Option<String>; 3],
    /// other drop-ins that set these keys (ours wins, but say so)
    pub others: Vec<String>,
}

/// logind's settings, over D-Bus (read only, no password).
fn logind() -> [String; 3] {
    let read = || -> zbus::Result<[String; 3]> {
        let conn = zbus::blocking::Connection::system()?;
        let m = zbus::blocking::Proxy::new(&conn, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager")?;
        Ok([m.get_property(KEYS[0].0)?, m.get_property(KEYS[1].0)?, m.get_property(KEYS[2].0)?])
    };
    read().unwrap_or_default()
}

/// Drop-ins besides ours that set a lid or power-button key.
fn other_dropins(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name() != DROPIN)
        .filter(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t.lines().any(|l| KEYS.iter().any(|k| l.trim_start().starts_with(k.0)))))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// The drop-in for these choices; "same" (lid on mains as on battery) leaves the key out.
pub fn dropin_text(v: &[String; 3]) -> String {
    let mut s = String::from("# Written by NaNDE settings (battery & lid).\n[Login]\n");
    for (k, a) in KEYS.iter().zip(v) {
        if !a.is_empty() && a != "same" {
            s += &format!("{}={a}\n", k.0);
        }
    }
    s
}

/// One password: write the drop-in, then have logind read it again.
pub fn dropin_cmd() -> Vec<String> {
    let path = format!("{DROPIN_DIR}/{DROPIN}");
    argv(&["pkexec", "sh", "-c", &format!("mkdir -p {DROPIN_DIR} && cat > {path} && systemctl kill -s HUP systemd-logind")])
}

pub fn limit_path(battery: &str) -> PathBuf {
    Path::new(SUPPLY).join(battery).join("charge_control_end_threshold")
}

impl Power {
    pub fn read() -> Power {
        Power {
            profiles: crate::profiles::read(),
            batteries: batteries(Path::new(SUPPLY)),
            logind: logind(),
            others: other_dropins(Path::new(DROPIN_DIR)),
            ..Default::default()
        }
    }

    /// After a reload: keep what was picked but not applied.
    pub fn keep_pending(&mut self, old: &Power) {
        for (k, p) in old.pending.iter().enumerate() {
            if p.as_ref() != Some(&self.logind[k]) {
                self.pending[k] = p.clone();
            }
        }
        self.limit = old.limit.clone().filter(|(b, v)| self.batteries.iter().any(|x| x.name == *b && x.limit != Some(*v)));
    }

    /// The choice shown for a logind key: picked, else current.
    fn choice(&self, k: usize) -> String {
        self.pending[k].clone().unwrap_or_else(|| if self.logind[k].is_empty() { "same".into() } else { self.logind[k].clone() })
    }

    pub fn rows(&self) -> Vec<Row> {
        let t = crate::i18n::t;
        let mut rows = Vec::new();
        match &self.profiles {
            Some(p) => {
                rows.push(row("profile", "", "power mode", t(&p.active).into(), Tone::Choice));
                if !p.degraded.is_empty() {
                    rows.push(row("", "", "", crate::i18n::tf("performance held back: {}", &[&p.degraded.replace('-', " ")]), Tone::Warn));
                }
            }
            None => rows.push(row("", "", "power mode", t("needs power-profiles-daemon").into(), Tone::Dim)),
        }
        if self.batteries.is_empty() {
            rows.push(row("", "", "battery", t("no battery").into(), Tone::Dim));
        }
        for b in &self.batteries {
            let name = |l: &str| if self.batteries.len() > 1 { format!("{} {}", crate::i18n::t(l), b.name) } else { crate::i18n::t(l).to_string() };
            let health = match b.health() {
                Some(h) => crate::i18n::tf("{}%  ({} of {} Wh)", &[&format!("{h:.0}"), &format!("{:.1}", b.full), &format!("{:.1}", b.design)]),
                None => t("unknown").into(),
            };
            let tone = if b.health().is_some_and(|h| h < 70.0) { Tone::Warn } else { Tone::Dim };
            rows.push(row("", "", &name("battery health"), health, tone));
            let mut state: Vec<String> = Vec::new();
            if !b.status.is_empty() {
                state.push(t(&b.status).into());
            }
            if let Some(c) = b.cycles {
                state.push(crate::i18n::tf("{} charge cycles", &[&c.to_string()]));
            }
            if !state.is_empty() {
                rows.push(row("", "", &name("battery"), state.join(", "), Tone::Dim));
            }
            let label = name("charge limit");
            match (b.limit, &self.limit) {
                (None, _) => rows.push(row("", "", &label, t("not supported by this laptop").into(), Tone::Dim)),
                (Some(_), Some((n, v))) if *n == b.name => rows.push(row("limit", &b.name, &label, format!("{v}%  {}", t("(unsaved)")), Tone::Warn)),
                (Some(v), _) => rows.push(row("limit", &b.name, &label, format!("{v}%"), Tone::Choice)),
            }
        }
        for (k, (_, label)) in KEYS.iter().enumerate() {
            let shown = self.choice(k);
            let name = if shown == "same" { t("same as on battery").to_string() } else { t(&shown).to_string() };
            match self.pending[k] {
                Some(_) => rows.push(row("logind", &k.to_string(), label, format!("{name}  {}", t("(unsaved)")), Tone::Warn)),
                None => rows.push(row("logind", &k.to_string(), label, name, Tone::Choice)),
            }
        }
        if !self.others.is_empty() {
            rows.push(row("", "", "", crate::i18n::tf("also set in {} (NaNDE's choice wins)", &[&self.others.join(", ")]), Tone::Dim));
        }
        rows
    }
}

pub fn key(p: &Shared, row: Option<&Row>, enter: bool, dir: i64) -> Option<Prompt> {
    let r = row?;
    let mut g = p.lock().unwrap();
    let Some(Data::Power(x)) = g.data.as_mut() else { return None };
    match r.id {
        "profile" if dir != 0 || enter => {
            let next = x.profiles.as_ref().and_then(|pr| crate::profiles::next(pr, if dir == 0 { 1 } else { dir }).cloned())?;
            if let Some(pr) = x.profiles.as_mut() {
                pr.active = next.clone();
            }
            drop(g);
            apply(p, "power mode set", move || crate::profiles::set(&next));
        }
        "limit" if dir != 0 => {
            let now = x.limit.as_ref().filter(|l| l.0 == r.arg).map(|l| l.1).or(x.batteries.iter().find(|b| b.name == r.arg).and_then(|b| b.limit))?;
            x.limit = Some((r.arg.clone(), step_limit(now, dir)));
        }
        "limit" if enter => {
            let (bat, v) = x.limit.take()?;
            drop(g);
            let path = limit_path(&bat).to_string_lossy().into_owned();
            apply(p, "charge limit set (until the next restart)", move || run_with_input(&pkexec_tee(&path), Some(&format!("{v}\n"))).map(|_| ()));
        }
        "logind" if dir != 0 => {
            let k: usize = r.arg.parse().ok()?;
            let cur = x.choice(k);
            // "same" only makes sense for the lid on mains
            let opts: Vec<&str> = ACTIONS.iter().copied().filter(|a| *a != "same" || k == 1).collect();
            let at = opts.iter().position(|a| *a == cur).unwrap_or(0) as i64;
            let next = opts[(at + dir).rem_euclid(opts.len() as i64) as usize].to_string();
            let current = if x.logind[k].is_empty() { "same" } else { &x.logind[k] };
            x.pending[k] = (next != current).then_some(next);
        }
        "logind" if enter && x.pending.iter().any(Option::is_some) => {
            let v: [String; 3] = std::array::from_fn(|k| x.choice(k));
            x.pending = Default::default();
            x.logind = v.clone();
            drop(g);
            apply(p, "lid and button settings saved", move || run_with_input(&dropin_cmd(), Some(&dropin_text(&v))).map(|_| ()));
        }
        _ => {}
    }
    None
}

/// The charge limit in steps of 5, between 50 and 100 (lower wears nothing less).
pub fn step_limit(now: u32, dir: i64) -> u32 {
    ((now as i64 / 5 * 5) + dir * 5).clamp(50, 100) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_batteries() {
        let d = std::env::temp_dir().join(format!("nande-bat-{}", std::process::id()));
        let b = d.join("BAT1");
        let ac = d.join("AC");
        std::fs::create_dir_all(&b).unwrap();
        std::fs::create_dir_all(&ac).unwrap();
        std::fs::write(ac.join("type"), "Mains\n").unwrap();
        for (f, v) in [("type", "Battery"), ("charge_full", "4000000"), ("charge_full_design", "5000000"), ("voltage_min_design", "11400000"), ("cycle_count", "212"), ("status", "Discharging"), ("charge_control_end_threshold", "80")] {
            std::fs::write(b.join(f), format!("{v}\n")).unwrap();
        }
        let got = batteries(&d);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(got.len(), 1);
        let bat = &got[0];
        assert_eq!(bat.name, "BAT1");
        assert!((bat.full - 45.6).abs() < 0.01 && (bat.design - 57.0).abs() < 0.01, "{bat:?}");
        assert_eq!(bat.health().map(|h| h.round()), Some(80.0));
        assert_eq!((bat.cycles, bat.limit, bat.status.as_str()), (Some(212), Some(80), "discharging"));
    }

    #[test]
    fn limit_steps() {
        assert_eq!(step_limit(100, 1), 100);
        assert_eq!(step_limit(100, -1), 95);
        assert_eq!(step_limit(52, -1), 50);
        assert_eq!(step_limit(50, -1), 50);
        assert_eq!(limit_path("BAT0"), Path::new("/sys/class/power_supply/BAT0/charge_control_end_threshold"));
        assert_eq!(pkexec_tee("/x"), argv(&["pkexec", "tee", "/x"]));
    }

    #[test]
    fn logind_dropin() {
        let t = dropin_text(&["suspend".into(), "same".into(), "poweroff".into()]);
        assert_eq!(t, "# Written by NaNDE settings (battery & lid).\n[Login]\nHandleLidSwitch=suspend\nHandlePowerKey=poweroff\n");
        let c = dropin_cmd();
        assert_eq!(&c[..3], &["pkexec", "sh", "-c"]);
        assert_eq!(c[3], "mkdir -p /etc/systemd/logind.conf.d && cat > /etc/systemd/logind.conf.d/95-nande.conf && systemctl kill -s HUP systemd-logind");
    }

    #[test]
    fn pending_choices_survive_a_reload() {
        let mut old = Power { logind: ["suspend".into(), String::new(), "poweroff".into()], ..Default::default() };
        old.pending[2] = Some("ignore".into());
        old.pending[0] = Some("suspend".into());
        let mut new = Power { logind: old.logind.clone(), ..Default::default() };
        new.keep_pending(&old);
        assert_eq!(new.pending, [None, None, Some("ignore".into())]);
        assert_eq!(new.choice(1), "same");
    }
}
