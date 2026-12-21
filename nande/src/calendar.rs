//! Calendar overlay state and events. Layout after ascii-magic-art's
//! "calendar-month" (MIT): month grid with event dots, a selected day and
//! an agenda panel. Events live in ~/.config/nande/events.txt, one per line:
//!   2026-12-24 18:00 Dinner
//!   2026-12-31 New year's eve        (no time: all day)

use chrono::{Datelike, Duration, NaiveDate};

#[derive(Clone, Debug)]
pub struct Event {
    pub date: NaiveDate,
    pub time: Option<String>,
    pub title: String,
}

pub struct Calendar {
    pub sel: NaiveDate,
    pub events: Vec<Event>,
    /// Typing a new event for `sel`: "HH:MM title" or just "title".
    pub input: Option<String>,
    /// The day's passage scrolled down this many lines (for `read_day`).
    pub read: usize,
    pub read_day: NaiveDate,
    pub wheel: f64,
    /// The reminder list's own reminders (for the agenda).
    pub reminders: Vec<crate::reminders::Reminder>,
}

fn path() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join(".config/nande/events.txt"))
}

/// Fixed-date public holidays in Türkiye (religious ones move each year and are not listed).
fn holidays(year: i32) -> Vec<Event> {
    [
        (1, 1, "New Year's Day"),
        (4, 23, "National Sovereignty and Children's Day"),
        (5, 1, "Labour Day"),
        (5, 19, "Atatürk Commemoration, Youth and Sports Day"),
        (7, 15, "Democracy and National Unity Day"),
        (8, 30, "Victory Day"),
        (10, 29, "Republic Day"),
    ]
    .iter()
    .filter_map(|&(m, d, t)| {
        Some(Event { date: NaiveDate::from_ymd_opt(year, m, d)?, time: None, title: format!("holiday: {t}") })
    })
    .collect()
}

/// The events in events.txt (no holidays).
pub fn load_events() -> Vec<Event> {
    let mut c = Calendar { sel: NaiveDate::MIN, events: Vec::new(), input: None, read: 0, read_day: NaiveDate::MIN, wheel: 0.0, reminders: Vec::new() };
    c.load();
    c.events
}

/// Take the reminder mark off the event written as `line` ("date time title").
pub fn unmark(line: &str) {
    let mut c = Calendar { sel: NaiveDate::MIN, events: Vec::new(), input: None, read: 0, read_day: NaiveDate::MIN, wheel: 0.0, reminders: Vec::new() };
    c.load();
    for e in &mut c.events {
        if format!("{} {} {}", e.date, e.time.as_deref().unwrap_or(""), e.title) == line {
            e.title = crate::reminders::mark(&e.title).0.to_string();
        }
    }
    c.save();
}

impl Calendar {
    pub fn open() -> Self {
        let today = crate::clock::now().date_naive();
        let mut c = Calendar { sel: today, events: Vec::new(), input: None, read: 0, read_day: today, wheel: 0.0, reminders: Vec::new() };
        c.load();
        c.reminders = crate::reminders::load(crate::clock::now().naive_local()).into_iter().filter(|r| r.event.is_none()).collect();
        c
    }

    fn load(&mut self) {
        self.events.clear();
        let text = path().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((d, rest)) = line.split_once(' ') else { continue };
            let Ok(date) = NaiveDate::parse_from_str(d, "%Y-%m-%d") else { continue };
            let (time, title) = split_time(rest.trim());
            self.events.push(Event { date, time, title });
        }
    }

    fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let mut evs = self.events.clone();
        evs.sort_by(|a, b| (a.date, &a.time).cmp(&(b.date, &b.time)));
        let mut out = String::from("# NaNDE calendar: YYYY-MM-DD [HH:MM] title\n");
        for e in evs {
            match &e.time {
                Some(t) => out.push_str(&format!("{} {} {}\n", e.date, t, e.title)),
                None => out.push_str(&format!("{} {}\n", e.date, e.title)),
            }
        }
        if let Err(e) = std::fs::write(&p, out) {
            tracing::warn!("calendar: {}: {e}", p.display());
        }
    }

    /// Events of one day: user events sorted by time, then holidays.
    pub fn on(&self, day: NaiveDate) -> Vec<Event> {
        let mut v: Vec<Event> = self.events.iter().filter(|e| e.date == day).cloned().collect();
        v.sort_by(|a, b| a.time.cmp(&b.time));
        v.extend(holidays(day.year()).into_iter().filter(|e| e.date == day));
        v
    }

    /// Scroll the selected day's passage by `n` lines.
    pub fn scroll_read(&mut self, n: i32) {
        if self.read_day != self.sel {
            self.read_day = self.sel;
            self.read = 0;
        }
        self.read = (self.read as i32 + n).max(0) as usize;
    }

    /// Lines the selected day's passage is scrolled by.
    pub fn read_offset(&self) -> usize {
        if self.read_day == self.sel { self.read } else { 0 }
    }

    pub fn first(&self) -> NaiveDate {
        self.sel.with_day(1).unwrap_or(self.sel)
    }

    pub fn add_months(&mut self, n: i32) {
        let m0 = self.sel.year() * 12 + self.sel.month0() as i32 + n;
        let (y, m) = (m0.div_euclid(12), m0.rem_euclid(12) as u32 + 1);
        // keep the day, clamped to the new month's length
        let mut d = self.sel.day();
        while NaiveDate::from_ymd_opt(y, m, d).is_none() && d > 28 {
            d -= 1;
        }
        if let Some(nd) = NaiveDate::from_ymd_opt(y, m, d) {
            self.sel = nd;
        }
    }

    pub fn add_days(&mut self, n: i64) {
        self.sel += Duration::days(n);
    }

    pub fn commit_input(&mut self) {
        let Some(text) = self.input.take() else { return };
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let (time, title) = split_time(text);
        self.events.push(Event { date: self.sel, time, title });
        self.save();
    }

    /// Remove the last user event of the selected day.
    pub fn delete_last(&mut self) {
        let sel = self.sel;
        let last = self
            .events
            .iter()
            .enumerate()
            .filter(|(_, e)| e.date == sel)
            .max_by(|a, b| a.1.time.cmp(&b.1.time))
            .map(|(i, _)| i);
        if let Some(i) = last {
            self.events.remove(i);
            self.save();
        }
    }
}

/// "18:00 Dinner" -> (Some("18:00"), "Dinner")
fn split_time(s: &str) -> (Option<String>, String) {
    if let Some((t, rest)) = s.split_once(' ') {
        let b = t.as_bytes();
        if b.len() == 5 && b[2] == b':' && t.chars().filter(|c| c.is_ascii_digit()).count() == 4 {
            return (Some(t.to_string()), rest.trim().to_string());
        }
    }
    (None, s.to_string())
}
