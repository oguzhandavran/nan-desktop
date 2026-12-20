//! The time panels show. NANDE_TEST_TIME="2026-01-02 12:00" freezes it, so
//! screenshot tests come out the same every run.

use chrono::{DateTime, Local, NaiveDateTime, TimeZone};

pub fn now() -> DateTime<Local> {
    static FROZEN: std::sync::OnceLock<Option<DateTime<Local>>> = std::sync::OnceLock::new();
    let frozen = FROZEN.get_or_init(|| {
        let s = std::env::var("NANDE_TEST_TIME").ok()?;
        let t = NaiveDateTime::parse_from_str(s.trim(), "%Y-%m-%d %H:%M").ok()?;
        Local.from_local_datetime(&t).single()
    });
    frozen.unwrap_or_else(Local::now)
}
