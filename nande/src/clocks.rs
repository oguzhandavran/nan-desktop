//! Clocks (mod+z): world clocks, alarms, a stopwatch and a timer, one
//! panel with four tabs (tab or 1-4 switches).
//!
//! World clocks: ~/.config/nande/clocks.txt, a zone per line
//! ("Europe/London"); `n` adds one by city ("london", "new york"), `x`
//! deletes. Offsets come from the system's zoneinfo (via `date`), so
//! summer time is right.
//!
//! Alarms are reminders titled "alarm: ..." (reminders.rs): every day or
//! on a weekday; when one comes it rings until a key in this panel, esc,
//! or a minute passes. The stopwatch and timer keep running with the panel
//! closed; a finished timer rings too.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use smithay::input::keyboard::Keysym;

use crate::desktop::{ACCENT, BG, FAINT, FG, LINE, ORANGE, SUBTLE};
use crate::grid::{CellRect, Grid, Line};
use crate::reminders::{Reminder, When};
use crate::state::Nan;

const TABS: [&str; 4] = ["world", "alarm", "stopwatch", "timer"];
const RING: &str = "/usr/share/sounds/freedesktop/stereo/alarm-clock-elapsed.oga";

/// What keeps going with the panel closed.
pub struct Clocks {
    pub zones: Vec<String>,
    offsets: Arc<Mutex<HashMap<String, i32>>>,
    sw_start: Option<Instant>,
    sw_acc: Duration,
    pub laps: Vec<Duration>,
    pub timer_set: Duration,
    timer_end: Option<Instant>,
    timer_left: Duration,
    ring_until: Option<Instant>,
    last_ring: Option<Instant>,
}

pub struct Panel {
    pub tab: usize,
    pub sel: usize,
    pub input: Option<String>,
    pub error: bool,
}

fn path() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config/nande/clocks.txt"))
}

/// A zone by its name or its city: "london", "new york", "Asia/Tokyo".
pub fn find_zone(name: &str) -> Option<String> {
    let want = name.trim().to_lowercase().replace(' ', "_");
    if want.is_empty() {
        return None;
    }
    let root = std::path::Path::new("/usr/share/zoneinfo");
    let mut stack = vec![root.to_path_buf()];
    let mut best: Option<String> = None;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(rel) = p.strip_prefix(root) else { continue };
            let rel = rel.to_string_lossy().to_string();
            // the old and odd trees are left out
            if rel.starts_with("posix") || rel.starts_with("right") || rel.starts_with("Etc") {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let city = rel.rsplit('/').next().unwrap_or(&rel).to_lowercase();
            if rel.to_lowercase() == want || (city == want && rel.contains('/')) {
                // prefer the shortest (Europe/London over Europe/... aliases)
                if best.as_ref().is_none_or(|b| rel.len() < b.len()) {
                    best = Some(rel);
                }
            }
        }
    }
    best
}

fn city(zone: &str) -> String {
    zone.rsplit('/').next().unwrap_or(zone).replace('_', " ")
}

fn fmt_dur(d: Duration, tenths: bool) -> (String, String) {
    let s = d.as_secs();
    let (h, m, sec) = (s / 3600, s / 60 % 60, s % 60);
    let big = if h > 0 { format!("{h}:{m:02}:{sec:02}") } else { format!("{m:02}:{sec:02}") };
    let small = if tenths { format!(".{:02}", d.subsec_millis() / 10) } else { String::new() };
    (big, small)
}

/// "25m", "1h30m", "90" (minutes), "45s", "10:00" (minutes:seconds).
pub fn parse_duration(s: &str) -> Option<Duration> {
    let s = s.trim().to_lowercase().replace("dk", "m").replace("sa", "h").replace("sn", "s");
    if let Some((m, sec)) = s.split_once(':') {
        return Some(Duration::from_secs(m.parse::<u64>().ok()?.checked_mul(60)?.checked_add(sec.parse::<u64>().ok()?)?));
    }
    let mut total = 0u64;
    let mut num = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num.parse().ok()?;
        num.clear();
        let unit = match c {
            'h' | 'a' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
        total = total.checked_add(n.checked_mul(unit)?)?;
    }
    if !num.is_empty() {
        total = total.checked_add(num.parse::<u64>().ok()?.checked_mul(60)?)?;
    }
    (total > 0).then(|| Duration::from_secs(total))
}

impl Clocks {
    pub fn load() -> Self {
        let text = path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let mut zones: Vec<String> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect();
        if zones.is_empty() && text.is_empty() {
            zones = ["Europe/London", "America/New_York", "Asia/Tokyo"].map(String::from).to_vec();
        }
        let c = Clocks {
            zones,
            offsets: Arc::default(),
            sw_start: None,
            sw_acc: Duration::ZERO,
            laps: Vec::new(),
            timer_set: Duration::from_secs(25 * 60),
            timer_end: None,
            timer_left: Duration::from_secs(25 * 60),
            ring_until: None,
            last_ring: None,
        };
        c.refresh_offsets();
        c
    }

    fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&p, format!("# NaNDE world clocks: a zone per line\n{}\n", self.zones.join("\n")));
    }

    /// The zones' UTC offsets, asked of the system off the main thread.
    pub fn refresh_offsets(&self) {
        let zones = self.zones.clone();
        let out = self.offsets.clone();
        std::thread::spawn(move || {
            for z in zones {
                let Ok(o) = std::process::Command::new("date").arg("+%z").env("TZ", &z).output() else { continue };
                let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if s.len() == 5 {
                    let sign = if s.starts_with('-') { -1 } else { 1 };
                    let (h, m): (i32, i32) = (s[1..3].parse().unwrap_or(0), s[3..5].parse().unwrap_or(0));
                    out.lock().unwrap().insert(z, sign * (h * 3600 + m * 60));
                }
            }
        });
    }

    fn offset(&self, zone: &str) -> Option<i32> {
        self.offsets.lock().unwrap().get(zone).copied()
    }

    pub fn stopwatch(&self) -> Duration {
        self.sw_acc + self.sw_start.map(|s| s.elapsed()).unwrap_or_default()
    }

    pub fn timer_left(&self) -> Duration {
        match self.timer_end {
            Some(end) => end.saturating_duration_since(Instant::now()),
            None => self.timer_left,
        }
    }

    /// Start ringing (a minute at most).
    pub fn ring(&mut self) {
        self.ring_until = Some(Instant::now() + Duration::from_secs(60));
        self.last_ring = None;
    }

    pub fn ringing(&self) -> bool {
        self.ring_until.is_some_and(|t| Instant::now() < t)
    }

    pub fn stop_ring(&mut self) {
        self.ring_until = None;
    }
}

pub fn draw(g: &mut Grid, c: &Clocks, p: &Panel) {
    let w = 74.min(g.cols - 4);
    let h = 26.min(g.rows - 4);
    if w < 50 || h < 18 {
        return;
    }
    let r = CellRect::new((g.cols - w) / 2, (g.rows - h) / 2, w, h);
    g.fill(r, ' ', FG, BG);
    g.frame(r, Line::Single, if c.ringing() { ORANGE } else { LINE });
    let end = r.x + w - 2;
    // tabs
    let mut x = r.x + 2;
    for (i, t) in TABS.iter().enumerate() {
        let label = format!(" {} {} ", i + 1, crate::i18n::t(t));
        let on = i == p.tab;
        let len = label.chars().count() as i32;
        if on {
            g.fill(CellRect::new(x, r.y + 1, len, 1), ' ', BG, ACCENT);
        }
        g.text(x, r.y + 1, &label, if on { BG } else { SUBTLE }, if on { Some(ACCENT) } else { None }, end);
        x += len + 1;
    }
    for xx in r.x + 1..r.x + w - 1 {
        g.put(xx, r.y + 2, '─', LINE);
    }
    let body = CellRect::new(r.x + 2, r.y + 4, w - 4, h - 8);
    let big = crate::segclock::SMALL;
    let centre = |g: &mut Grid, y: i32, text: &str, lit, small: &str| {
        let tw = big.width(text) + small.chars().count() as i32;
        let x = body.x + (body.w - tw) / 2;
        // draw returns the width
        let x2 = x + big.draw(g, x, y, text, lit, LINE, true);
        g.text(x2 + 1, y + big.height() - 1, small, SUBTLE, None, end);
    };
    let hint: String = match p.tab {
        0 => {
            let now = crate::clock::now();
            centre(g, body.y, &now.format("%H:%M").to_string(), ACCENT, "");
            let mut y = body.y + big.height() + 2;
            let local = now.offset().local_minus_utc();
            for (i, z) in c.zones.iter().enumerate() {
                if y >= body.y + body.h {
                    break;
                }
                let sel = i == p.sel && p.input.is_none();
                if sel {
                    g.fill(CellRect::new(body.x, y, body.w, 1), ' ', FG, LINE);
                }
                let bg = if sel { Some(LINE) } else { None };
                g.text(body.x + 1, y, &city(z), FG, bg, body.x + 24);
                match c.offset(z) {
                    Some(off) => {
                        let t = chrono::Utc::now() + chrono::Duration::seconds(off as i64);
                        let diff = (off - local) / 60;
                        let rel = match diff {
                            0 => crate::i18n::t("same time").to_string(),
                            d if d % 60 == 0 => format!("{:+} {}", d / 60, crate::i18n::t("h")),
                            d => format!("{:+}:{:02} {}", d / 60, (d % 60).abs(), crate::i18n::t("h")),
                        };
                        let day = t.date_naive().signed_duration_since(now.date_naive()).num_days();
                        let dayw = match day {
                            1 => crate::i18n::t("Tomorrow"),
                            -1 => crate::i18n::t("Yesterday"),
                            _ => "",
                        };
                        g.text(body.x + 26, y, &t.format("%H:%M").to_string(), ACCENT, bg, body.x + 33);
                        g.text(body.x + 35, y, &rel, SUBTLE, bg, body.x + 50);
                        g.text(body.x + 52, y, dayw, FAINT, bg, end);
                    }
                    None => {
                        g.text(body.x + 26, y, "…", FAINT, bg, end);
                    }
                }
                y += 1;
            }
            crate::i18n::t("n add city   x delete   ↑↓ pick").into()
        }
        1 => {
            let now = crate::clock::now().naive_local();
            let alarms = alarms();
            if alarms.is_empty() {
                g.text(body.x + 1, body.y, crate::i18n::t("No alarms"), FAINT, None, end);
            }
            for (i, a) in alarms.iter().enumerate().take(body.h as usize) {
                let y = body.y + i as i32;
                let sel = i == p.sel && p.input.is_none();
                if sel {
                    g.fill(CellRect::new(body.x, y, body.w, 1), ' ', FG, LINE);
                }
                let bg = if sel { Some(LINE) } else { None };
                let (t, days) = match a.when {
                    When::Daily(t) => (t, crate::i18n::t("every day").to_string()),
                    When::Weekly(d, t) => (t, crate::i18n::t(["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][d.num_days_from_monday() as usize]).to_string()),
                    When::Once(t) => (t.time(), crate::i18n::date(&t.format("%d %b").to_string())),
                };
                g.text(body.x + 1, y, &t.format("%H:%M").to_string(), ACCENT, bg, end);
                g.text(body.x + 8, y, a.title.trim_start_matches("alarm:").trim(), FG, bg, body.x + 32);
                // how long until it rings: "15:43"
                let next = a.next(now).map(|n| {
                    let m = (n - now).num_minutes();
                    crate::i18n::tf("in {}", &[&format!("{}:{:02}", m / 60, m % 60)])
                });
                let next = next.unwrap_or_default();
                g.text(body.x + 34, y, &days, SUBTLE, bg, body.x + 48);
                g.text(end - next.chars().count() as i32, y, &next, FAINT, bg, end + 1);
            }
            crate::i18n::t("n new: 07:00 wake · fri 07:30 gym   x delete").into()
        }
        2 => {
            let (b, s) = fmt_dur(c.stopwatch(), true);
            centre(g, body.y, &b, if c.sw_start.is_some() { ACCENT } else { FG }, &s);
            let mut y = body.y + big.height() + 2;
            for (i, lap) in c.laps.iter().enumerate().rev().take((body.h - big.height() - 2).max(0) as usize) {
                let earlier = if i > 0 { c.laps[i - 1] } else { Duration::ZERO };
                let (t, ts) = fmt_dur(*lap, true);
                let (d, ds) = fmt_dur(*lap - earlier, true);
                g.text(body.x + 10, y, &format!("{:>2}", i + 1), FAINT, None, end);
                g.text(body.x + 16, y, &format!("{t}{ts}"), FG, None, end);
                g.text(body.x + 32, y, &format!("+{d}{ds}"), SUBTLE, None, end);
                y += 1;
            }
            crate::i18n::t("space start/stop   l lap   r reset").into()
        }
        _ => {
            let left = c.timer_left();
            let (b, _) = fmt_dur(left, false);
            let done = left.is_zero();
            centre(g, body.y, &b, if done { ORANGE } else if c.timer_end.is_some() { ACCENT } else { FG }, "");
            // how much is left, as a bar
            let y = body.y + big.height() + 2;
            let bw = body.w - 10;
            let frac = if c.timer_set.is_zero() { 0.0 } else { left.as_secs_f64() / c.timer_set.as_secs_f64() };
            let fill = (bw as f64 * frac).round() as i32;
            for k in 0..bw {
                g.put(body.x + 5 + k, y, if k < fill { '█' } else { '░' }, if k < fill { ACCENT } else { LINE });
            }
            let (set, _) = fmt_dur(c.timer_set, false);
            g.text(body.x + 5, y + 2, &format!("{}: {set}", crate::i18n::t("set")), SUBTLE, None, end);
            crate::i18n::t("space start/stop   n set: 25m · 1h30m · 10:00   r reset").into()
        }
    };
    // the input line, then the hint
    let iy = r.y + h - 3;
    for xx in r.x + 1..r.x + w - 1 {
        g.put(xx, iy, '─', LINE);
    }
    match &p.input {
        Some(text) => {
            let x = g.text(r.x + 2, iy + 1, "› ", ACCENT, None, end);
            let x = g.text(x, iy + 1, text, FG, None, end);
            g.put_bg(x, iy + 1, ' ', BG, FG);
            if p.error {
                g.text(x + 3, iy + 1, crate::i18n::t("not understood"), ORANGE, None, end);
            }
        }
        None if c.ringing() => {
            g.text(r.x + 2, iy + 1, crate::i18n::t("ringing: any key stops it"), ORANGE, None, end);
        }
        None => {
            g.text(r.x + 2, iy + 1, &format!("{hint}   tab/1-4   esc"), SUBTLE, None, end);
        }
    }
}

/// The alarms, by time of day.
fn alarms() -> Vec<Reminder> {
    let now = crate::clock::now().naive_local();
    let mut v: Vec<Reminder> = crate::reminders::load(now).into_iter().filter(crate::reminders::is_alarm).collect();
    v.sort_by_key(|r| match r.when {
        When::Daily(t) | When::Weekly(_, t) => t,
        When::Once(t) => t.time(),
    });
    v
}

/// "07:00 wake", "fri 07:30 gym", "weekly mon 7:00 x": an alarm.
fn parse_alarm(text: &str) -> Option<Reminder> {
    let now = crate::clock::now().naive_local();
    let t = text.trim();
    let first = t.split_whitespace().next()?;
    let line = if first.contains(':') || first.chars().all(|c| c.is_ascii_digit()) {
        let (time, label) = t.split_once(' ').unwrap_or((t, ""));
        format!("daily {time} alarm: {}", if label.trim().is_empty() { crate::i18n::t("Alarm") } else { label.trim() })
    } else if first.eq_ignore_ascii_case("weekly") || first.eq_ignore_ascii_case("haftalık") {
        let rest = t[first.len()..].trim();
        let mut it = rest.splitn(3, ' ');
        let (d, time, label) = (it.next()?, it.next()?, it.next().unwrap_or(""));
        format!("weekly {d} {time} alarm: {}", if label.trim().is_empty() { crate::i18n::t("Alarm") } else { label.trim() })
    } else {
        let mut it = t.splitn(3, ' ');
        let (d, time, label) = (it.next()?, it.next()?, it.next().unwrap_or(""));
        format!("weekly {d} {time} alarm: {}", if label.trim().is_empty() { crate::i18n::t("Alarm") } else { label.trim() })
    };
    crate::reminders::parse(&line, now)
}

impl Nan {
    pub fn toggle_clocks(&mut self) {
        self.clocks.stop_ring();
        self.clock_panel = match self.clock_panel.take() {
            Some(_) => None,
            None => {
                self.clocks.refresh_offsets();
                Some(Panel { tab: 0, sel: 0, input: None, error: false })
            }
        };
    }

    pub fn clocks_key(&mut self, sym: Keysym, ch: Option<char>) {
        let ringing = self.clocks.ringing();
        self.clocks.stop_ring();
        let Some(p) = self.clock_panel.as_mut() else { return };
        if ringing && p.input.is_none() {
            // the key that stops a ring does nothing else
            return;
        }
        let c = &mut self.clocks;
        if let Some(text) = p.input.as_mut() {
            match sym {
                Keysym::Escape => p.input = None,
                Keysym::Return | Keysym::KP_Enter => {
                    let t = text.clone();
                    let ok = match p.tab {
                        0 => match find_zone(&t) {
                            Some(z) => {
                                if !c.zones.contains(&z) {
                                    c.zones.push(z);
                                    c.save();
                                    c.refresh_offsets();
                                }
                                true
                            }
                            None => false,
                        },
                        1 => match parse_alarm(&t) {
                            Some(a) => {
                                crate::reminders::add(a);
                                true
                            }
                            None => false,
                        },
                        _ => match parse_duration(&t) {
                            Some(d) => {
                                c.timer_set = d;
                                c.timer_left = d;
                                c.timer_end = Some(Instant::now() + d);
                                true
                            }
                            None => false,
                        },
                    };
                    p.error = !ok;
                    if ok {
                        p.input = None;
                    }
                }
                Keysym::BackSpace => {
                    text.pop();
                }
                _ => {
                    if let Some(ch) = ch.filter(|c| !c.is_control()) {
                        text.push(ch);
                    }
                }
            }
            return;
        }
        let n = match p.tab {
            0 => c.zones.len(),
            1 => alarms().len(),
            _ => 0,
        };
        match sym {
            Keysym::Escape | Keysym::q => self.clock_panel = None,
            Keysym::Tab => {
                p.tab = (p.tab + 1) % TABS.len();
                p.sel = 0;
            }
            Keysym::_1 | Keysym::_2 | Keysym::_3 | Keysym::_4 => {
                p.tab = (sym.raw() - Keysym::_1.raw()) as usize;
                p.sel = 0;
            }
            Keysym::Up | Keysym::k => p.sel = p.sel.saturating_sub(1),
            Keysym::Down | Keysym::j => p.sel = (p.sel + 1).min(n.saturating_sub(1)),
            Keysym::n | Keysym::plus if p.tab != 2 => {
                p.input = Some(String::new());
                p.error = false;
            }
            Keysym::x | Keysym::Delete => match p.tab {
                0 if p.sel < c.zones.len() => {
                    c.zones.remove(p.sel);
                    c.save();
                    p.sel = p.sel.min(c.zones.len().saturating_sub(1));
                }
                1 => {
                    if let Some(a) = alarms().get(p.sel) {
                        crate::reminders::remove(a);
                    }
                    p.sel = p.sel.min(n.saturating_sub(2));
                }
                _ => {}
            },
            Keysym::space => match p.tab {
                2 => match c.sw_start.take() {
                    Some(s) => c.sw_acc += s.elapsed(),
                    None => c.sw_start = Some(Instant::now()),
                },
                3 => match c.timer_end.take() {
                    Some(end) => c.timer_left = end.saturating_duration_since(Instant::now()),
                    None => {
                        if c.timer_left.is_zero() {
                            c.timer_left = c.timer_set;
                        }
                        c.timer_end = Some(Instant::now() + c.timer_left);
                    }
                },
                _ => {}
            },
            Keysym::l if p.tab == 2 && c.sw_start.is_some() => {
                let t = c.stopwatch();
                c.laps.push(t);
            }
            Keysym::r => match p.tab {
                2 => {
                    c.sw_start = None;
                    c.sw_acc = Duration::ZERO;
                    c.laps.clear();
                }
                3 => {
                    c.timer_end = None;
                    c.timer_left = c.timer_set;
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Every second: a finished timer, and the ring's sound.
    pub fn clocks_tick(&mut self) {
        if let Some(end) = self.clocks.timer_end {
            if Instant::now() >= end {
                self.clocks.timer_end = None;
                self.clocks.timer_left = Duration::ZERO;
                self.clocks.ring();
                let (set, _) = fmt_dur(self.clocks.timer_set, false);
                self.toast("timer done", &set, true);
            }
        }
        if self.clocks.ringing() {
            let due = self.clocks.last_ring.is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
            if due && std::path::Path::new(RING).exists() {
                self.clocks.last_ring = Some(Instant::now());
                self.spawn(&["paplay".into(), RING.into()]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_zones_and_alarms() {
        assert_eq!(parse_duration("25m"), Some(Duration::from_secs(1500)));
        assert_eq!(parse_duration("1h30m"), Some(Duration::from_secs(5400)));
        assert_eq!(parse_duration("90"), Some(Duration::from_secs(5400)));
        assert_eq!(parse_duration("10:30"), Some(Duration::from_secs(630)));
        assert_eq!(parse_duration("45s"), Some(Duration::from_secs(45)));
        assert_eq!(parse_duration("1sa30dk"), Some(Duration::from_secs(5400)));
        assert_eq!(parse_duration("x"), None);
        assert_eq!(fmt_dur(Duration::from_millis(3_723_450), true), ("1:02:03".into(), ".45".into()));
        assert_eq!(city("America/New_York"), "New York");
        if std::path::Path::new("/usr/share/zoneinfo/Europe/London").exists() {
            assert_eq!(find_zone("london").as_deref(), Some("Europe/London"));
            assert_eq!(find_zone("new york").as_deref(), Some("America/New_York"));
            assert_eq!(find_zone("nowhere"), None);
        }
        let a = parse_alarm("07:00 wake").unwrap();
        assert!(matches!(a.when, When::Daily(_)) && a.title == "alarm: wake");
        let b = parse_alarm("cum 07:30 spor").unwrap();
        assert!(matches!(b.when, When::Weekly(chrono::Weekday::Fri, _)));
    }
}
