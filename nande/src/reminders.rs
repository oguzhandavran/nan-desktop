//! Reminders: their own list and the calendar's events, one model.
//!
//! ~/.config/nande/reminders.txt, one per line:
//!   2026-12-24 17:30 Buy bread      once
//!   daily 09:00 Water               every day
//!   weekly mon 09:00 Standup        every week (mon..sun, or pzt..paz)
//! A calendar event with a mark at its end is a reminder too:
//!   2026-12-24 18:00 Dinner !30m    (30 minutes before; !0 at the time, !1h, !1d)
//!
//! mod+r lists them all by when they come next; `n` adds one ("15m tea",
//! "18:00 call", "tomorrow 9:00 x", "daily 9:00 x", "weekly fri 17:00 x",
//! "2026-12-24 18:00 x"), `x` deletes (for an event: its mark). When one
//! comes, a notification stays until dismissed, with a sound.

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Weekday};
use smithay::input::keyboard::Keysym;

use crate::desktop::{ACCENT, BG, FAINT, FG, LINE, ORANGE, SUBTLE};
use crate::grid::{CellRect, Grid, Line};
use crate::state::Nan;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    Once(NaiveDateTime),
    Daily(NaiveTime),
    Weekly(Weekday, NaiveTime),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reminder {
    pub when: When,
    pub title: String,
    /// from a calendar event (its line in events.txt, as written)
    pub event: Option<String>,
}

fn path() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config/nande/reminders.txt"))
}

fn weekday(s: &str) -> Option<Weekday> {
    let s = s.to_lowercase();
    Some(match s.as_str() {
        "mon" | "monday" | "pzt" | "pazartesi" => Weekday::Mon,
        "tue" | "tuesday" | "sal" | "salı" => Weekday::Tue,
        "wed" | "wednesday" | "çar" | "çarşamba" | "car" => Weekday::Wed,
        "thu" | "thursday" | "per" | "perşembe" => Weekday::Thu,
        "fri" | "friday" | "cum" | "cuma" => Weekday::Fri,
        "sat" | "saturday" | "cmt" | "cumartesi" => Weekday::Sat,
        "sun" | "sunday" | "paz" | "pazar" => Weekday::Sun,
        _ => return None,
    })
}

fn day_name(d: Weekday) -> &'static str {
    ["mon", "tue", "wed", "thu", "fri", "sat", "sun"][d.num_days_from_monday() as usize]
}

fn time(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s, "%H:%M").ok().or_else(|| s.parse::<u32>().ok().and_then(|h| NaiveTime::from_hms_opt(h, 0, 0)))
}

/// The longest duration accepted, in minutes (a hundred years).
const MAX_MINUTES: i64 = 100 * 366 * 1440;

/// "15m", "2h", "1h30m", "1d": minutes.
fn duration(s: &str) -> Option<i64> {
    let s = s.replace("dk", "m");
    let mut total = 0i64;
    let mut num = String::new();
    let mut any = false;
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: i64 = num.parse().ok()?;
        num.clear();
        // m(inute)/dk, h(our)/s(aat), d(ay)/g(ün)
        let unit = match c {
            'm' => 1,
            'h' | 's' => 60,
            'd' | 'g' => 1440,
            _ => return None,
        };
        total = total.checked_add(n.checked_mul(unit)?)?;
        any = true;
    }
    if !num.is_empty() {
        // a bare number: minutes
        total = total.checked_add(num.parse::<i64>().ok()?)?;
        any = true;
    }
    // a hundred years is plenty; more would overflow the date maths
    any.then_some(total).filter(|t| *t <= MAX_MINUTES)
}

/// An event's reminder mark: "Dinner !30m" -> ("Dinner", Some(30)).
pub fn mark(title: &str) -> (&str, Option<i64>) {
    if let Some((head, m)) = title.rsplit_once(" !") {
        if let Some(n) = duration(m) {
            return (head.trim_end(), Some(n));
        }
    }
    (title, None)
}

/// A line of reminders.txt (or what was typed, with `now` for "15m" and
/// a bare "HH:MM").
pub fn parse(line: &str, now: NaiveDateTime) -> Option<Reminder> {
    let line = line.trim();
    let (first, rest) = line.split_once(' ')?;
    let mk = |when, title: &str| (!title.trim().is_empty()).then(|| Reminder { when, title: title.trim().to_string(), event: None });
    match first.to_lowercase().as_str() {
        "daily" | "hergün" | "hergun" => {
            let (t, title) = rest.split_once(' ')?;
            mk(When::Daily(time(t)?), title)
        }
        "weekly" | "haftalık" | "haftalik" => {
            let (d, rest) = rest.split_once(' ')?;
            let (t, title) = rest.split_once(' ')?;
            mk(When::Weekly(weekday(d)?, time(t)?), title)
        }
        "tomorrow" | "yarın" | "yarin" => {
            let (t, title) = rest.split_once(' ')?;
            mk(When::Once((now.date() + Duration::days(1)).and_time(time(t)?)), title)
        }
        _ => {
            if let Ok(d) = NaiveDate::parse_from_str(first, "%Y-%m-%d") {
                let (t, title) = rest.split_once(' ')?;
                return mk(When::Once(d.and_time(time(t)?)), title);
            }
            if first.contains(':') {
                // today, or tomorrow when the time has gone
                let t = time(first)?;
                let mut at = now.date().and_time(t);
                if at <= now {
                    at += Duration::days(1);
                }
                return mk(When::Once(at), rest);
            }
            let mins = duration(first)?;
            mk(When::Once(now.checked_add_signed(Duration::try_minutes(mins)?)?), rest)
        }
    }
}

impl Reminder {
    /// Its line in reminders.txt.
    pub fn line(&self) -> String {
        match self.when {
            When::Once(t) => format!("{} {}", t.format("%Y-%m-%d %H:%M"), self.title),
            When::Daily(t) => format!("daily {} {}", t.format("%H:%M"), self.title),
            When::Weekly(d, t) => format!("weekly {} {} {}", day_name(d), t.format("%H:%M"), self.title),
        }
    }

    /// The first time it comes after `after` (None: never again).
    pub fn next(&self, after: NaiveDateTime) -> Option<NaiveDateTime> {
        match self.when {
            When::Once(t) => (t > after).then_some(t),
            When::Daily(t) => {
                let today = after.date().and_time(t);
                Some(if today > after { today } else { today + Duration::days(1) })
            }
            When::Weekly(d, t) => {
                let ahead = (d.num_days_from_monday() as i64 - after.weekday().num_days_from_monday() as i64).rem_euclid(7);
                let at = (after.date() + Duration::days(ahead)).and_time(t);
                Some(if at > after { at } else { at + Duration::days(7) })
            }
        }
    }

    /// Does it come on `day`?
    pub fn on(&self, day: NaiveDate) -> Option<NaiveTime> {
        match self.when {
            When::Once(t) => (t.date() == day).then(|| t.time()),
            When::Daily(t) => Some(t),
            When::Weekly(d, t) => (day.weekday() == d).then_some(t),
        }
    }
}

/// All reminders: the list's, then the calendar events with a mark.
pub fn load(now: NaiveDateTime) -> Vec<Reminder> {
    let text = path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let mut out: Vec<Reminder> = text.lines().filter(|l| !l.trim().starts_with('#')).filter_map(|l| parse(l, now)).collect();
    for e in crate::calendar::load_events() {
        let (title, Some(lead)) = mark(&e.title) else { continue };
        let Some(t) = e.time.as_deref().and_then(time) else { continue };
        let at = e.date.and_time(t);
        let line = format!("{} {} {}", e.date, e.time.as_deref().unwrap_or(""), e.title);
        let Some(when) = at.checked_sub_signed(Duration::minutes(lead)) else { continue };
        out.push(Reminder { when: When::Once(when), title: format!("{title} ({})", at.format("%H:%M")), event: Some(line) });
    }
    out
}

fn save(list: &[Reminder]) {
    let Some(p) = path() else { return };
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut out = String::from("# NaNDE reminders: YYYY-MM-DD HH:MM title | daily HH:MM title | weekly mon HH:MM title\n");
    for r in list.iter().filter(|r| r.event.is_none()) {
        out.push_str(&r.line());
        out.push('\n');
    }
    if let Err(e) = std::fs::write(&p, out) {
        tracing::warn!("reminders: {}: {e}", p.display());
    }
}

/// Add one to the list.
pub fn add(r: Reminder) {
    let now = crate::clock::now().naive_local();
    let mut list: Vec<Reminder> = load(now).into_iter().filter(|r| r.event.is_none()).collect();
    list.push(r);
    save(&list);
}

/// Take one off the list.
pub fn remove(r: &Reminder) {
    let now = crate::clock::now().naive_local();
    let list: Vec<Reminder> = load(now).into_iter().filter(|x| x.event.is_none() && x != r).collect();
    save(&list);
}

/// Alarms are reminders titled "alarm: ...": they ring until stopped.
pub fn is_alarm(r: &Reminder) -> bool {
    r.title.starts_with("alarm:")
}

/// The mod+r list.
pub struct Panel {
    pub list: Vec<Reminder>,
    pub sel: usize,
    pub input: Option<String>,
    pub error: bool,
}

impl Panel {
    pub fn open() -> Self {
        let now = crate::clock::now().naive_local();
        let mut p = Panel { list: load(now), sel: 0, input: None, error: false };
        p.sort(now);
        p
    }

    fn sort(&mut self, now: NaiveDateTime) {
        // what comes next first; past ones (once, gone) at the end
        self.list.sort_by_key(|r| r.next(now).unwrap_or(NaiveDateTime::MAX));
    }
}

fn when_text(r: &Reminder, now: NaiveDateTime) -> String {
    let repeat = match r.when {
        When::Daily(_) => format!("{} · ", crate::i18n::t("every day")),
        When::Weekly(d, _) => format!("{} · ", crate::i18n::t(match d {
            Weekday::Mon => "Mon",
            Weekday::Tue => "Tue",
            Weekday::Wed => "Wed",
            Weekday::Thu => "Thu",
            Weekday::Fri => "Fri",
            Weekday::Sat => "Sat",
            Weekday::Sun => "Sun",
        })),
        When::Once(_) => String::new(),
    };
    let Some(at) = r.next(now) else { return format!("{repeat}{}", crate::i18n::t("past")) };
    let mins = (at - now).num_minutes();
    let rel = if mins < 60 {
        crate::i18n::tf("in {} min", &[&mins.max(1).to_string()])
    } else if at.date() == now.date() {
        at.format("%H:%M").to_string()
    } else if at.date() == now.date() + Duration::days(1) {
        format!("{} {}", crate::i18n::t("Tomorrow"), at.format("%H:%M"))
    } else {
        crate::i18n::date(&at.format("%d %b %H:%M").to_string())
    };
    format!("{repeat}{rel}")
}

pub fn draw(g: &mut Grid, p: &Panel) {
    let now = crate::clock::now().naive_local();
    let w = 72.min(g.cols - 4);
    let rows = (p.list.len().max(1) as i32).min(16);
    let h = rows + 7;
    if w < 40 || g.rows < h + 2 {
        return;
    }
    let r = CellRect::new((g.cols - w) / 2, (g.rows - h) / 2, w, h);
    g.fill(r, ' ', FG, BG);
    g.frame(r, Line::Single, LINE);
    let end = r.x + w - 2;
    g.text(r.x + 2, r.y, &format!(" {} ", crate::i18n::t("reminders")), SUBTLE, None, end);
    if p.list.is_empty() {
        g.text(r.x + 3, r.y + 2, crate::i18n::t("No reminders"), FAINT, None, end);
    }
    let first = p.sel.saturating_sub(rows as usize - 1);
    for (k, rem) in p.list.iter().enumerate().skip(first).take(rows as usize) {
        let y = r.y + 2 + (k - first) as i32;
        let sel = k == p.sel && p.input.is_none();
        let past = rem.next(now).is_none();
        if sel {
            g.fill(CellRect::new(r.x + 1, y, w - 2, 1), ' ', FG, LINE);
        }
        let bg = if sel { Some(LINE) } else { None };
        // ▣ from the calendar, ↻ repeats, ◦ once
        let (icon, ic) = match (&rem.event, rem.when) {
            (Some(_), _) => ("▣", ORANGE),
            (_, When::Once(_)) => ("◦", ACCENT),
            _ => ("↻", ACCENT),
        };
        g.text(r.x + 3, y, icon, if past { FAINT } else { ic }, bg, end);
        let when = when_text(rem, now);
        let wx = end - when.chars().count() as i32;
        g.text(r.x + 5, y, &rem.title, if past { FAINT } else { FG }, bg, wx - 1);
        g.text(wx, y, &when, if past { FAINT } else { SUBTLE }, bg, end + 1);
    }
    let iy = r.y + h - 4;
    for x in r.x + 1..r.x + w - 1 {
        g.put(x, iy, '─', LINE);
    }
    match &p.input {
        Some(text) => {
            let x = g.text(r.x + 3, iy + 1, "› ", ACCENT, None, end);
            let x = g.text(x, iy + 1, text, FG, None, end);
            g.put_bg(x, iy + 1, ' ', BG, FG);
            let hint = if p.error { "not understood: 15m tea · 18:00 call · tomorrow 9:00 x · daily 9:00 x · weekly fri 17:00 x" } else { "15m tea · 18:00 call · tomorrow 9:00 x · daily 9:00 x · weekly fri 17:00 x" };
            g.text(r.x + 3, iy + 2, crate::i18n::t(hint), if p.error { ORANGE } else { FAINT }, None, end);
        }
        None => {
            g.text(r.x + 3, iy + 1, crate::i18n::t("a calendar event ending in !30m reminds 30 minutes before"), FAINT, None, end);
            g.text(r.x + 3, iy + 2, crate::i18n::t("n new   x delete   ↑↓ pick   esc close"), SUBTLE, None, end);
        }
    }
}

impl Nan {
    pub fn toggle_reminders(&mut self) {
        self.reminders = match self.reminders.take() {
            Some(_) => None,
            None => Some(Panel::open()),
        };
    }

    pub fn reminders_key(&mut self, sym: Keysym, ch: Option<char>) {
        let now = crate::clock::now().naive_local();
        let Some(p) = self.reminders.as_mut() else { return };
        if let Some(text) = p.input.as_mut() {
            match sym {
                Keysym::Escape => p.input = None,
                Keysym::Return | Keysym::KP_Enter => match parse(text, now) {
                    Some(r) => {
                        p.input = None;
                        p.error = false;
                        p.list.push(r);
                        save(&p.list);
                        p.sort(now);
                    }
                    None => p.error = true,
                },
                Keysym::BackSpace => {
                    text.pop();
                }
                _ => {
                    if let Some(c) = ch.filter(|c| !c.is_control()) {
                        text.push(c);
                    }
                }
            }
            return;
        }
        match sym {
            Keysym::Escape | Keysym::q => self.reminders = None,
            Keysym::Up | Keysym::k => p.sel = p.sel.saturating_sub(1),
            Keysym::Down | Keysym::j => p.sel = (p.sel + 1).min(p.list.len().saturating_sub(1)),
            Keysym::n | Keysym::plus | Keysym::Return => p.input = Some(String::new()),
            Keysym::x | Keysym::Delete => {
                if p.sel < p.list.len() {
                    let r = p.list.remove(p.sel);
                    match &r.event {
                        Some(line) => crate::calendar::unmark(line),
                        None => save(&p.list),
                    }
                    p.sel = p.sel.min(p.list.len().saturating_sub(1));
                }
            }
            _ => {}
        }
    }

    /// Every few seconds: the reminders whose time came since the last look.
    pub fn reminders_tick(&mut self) {
        let now = crate::clock::now().naive_local();
        let since = self.remind_last.replace(now);
        let Some(since) = since else { return };
        if now <= since {
            return;
        }
        let list = load(since);
        let due: Vec<&Reminder> = list.iter().filter(|r| r.next(since).is_some_and(|t| t <= now)).collect();
        if due.is_empty() {
            return;
        }
        for r in &due {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX - 5000);
            let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.notification(crate::notify::Msg::Show(crate::notify::Notification {
                id,
                app: "nande".into(),
                summary: format!("⏰ {}", r.title),
                body: crate::i18n::t("reminder").into(),
                critical: true,
                created: std::time::Instant::now(),
                // stays until dismissed
                expires: None,
                actions: Vec::new(),
                desktop_entry: None,
                value: None,
            }));
        }
        if due.iter().any(|r| is_alarm(r)) {
            self.clocks.ring();
        } else {
            let sound = "/usr/share/sounds/freedesktop/stereo/complete.oga";
            if std::path::Path::new(sound).exists() {
                self.spawn(&["paplay".into(), sound.into()]);
            }
        }
        // once-only ones that came are done
        let keep: Vec<Reminder> = list.into_iter().filter(|r| r.event.is_some() || !matches!(r.when, When::Once(t) if t <= now)).collect();
        save(&keep);
        if let Some(p) = self.reminders.as_mut() {
            *p = Panel::open();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
    }

    #[test]
    fn parses_and_schedules() {
        let now = at("2026-12-22 10:00"); // a Tuesday
        assert_eq!(parse("15m tea", now).unwrap().when, When::Once(at("2026-12-22 10:15")));
        assert_eq!(parse("1h30m x", now).unwrap().when, When::Once(at("2026-12-22 11:30")));
        assert_eq!(parse("09:00 early", now).unwrap().when, When::Once(at("2026-12-23 09:00")));
        assert_eq!(parse("18:00 call", now).unwrap().when, When::Once(at("2026-12-22 18:00")));
        assert_eq!(parse("yarın 9:00 x", now).unwrap().when, When::Once(at("2026-12-23 09:00")));
        let d = parse("daily 09:00 water", now).unwrap();
        assert_eq!(d.next(now), Some(at("2026-12-23 09:00")));
        let w = parse("weekly cum 17:00 review", now).unwrap();
        assert_eq!(w.next(now), Some(at("2026-12-25 17:00")));
        assert_eq!(parse(&w.line(), now).unwrap(), w);
        assert!(parse("tea", now).is_none() && parse("15m", now).is_none());
        assert_eq!(mark("Dinner !30m"), ("Dinner", Some(30)));
        assert_eq!(mark("Trip !1d"), ("Trip", Some(1440)));
        assert_eq!(mark("a ! b"), ("a ! b", None));
    }
}
