//! Claude Code quota: the status JSON Claude Code hands its statusline
//! command. `nande-claude-statusline` (installed as the statusline) saves it
//! to ~/.cache/nande/claude-status.json; NaNDE reads that file.

use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Clone, Debug, Default)]
pub struct Limit {
    pub used: f64,
    /// Unix seconds.
    pub resets_at: i64,
}

impl Limit {
    /// Usage now: a window that has reset since the file was written is empty.
    pub fn now(&self) -> f64 {
        if self.resets_at > 0 && chrono::Utc::now().timestamp() >= self.resets_at { 0.0 } else { self.used }
    }

    pub fn reset_passed(&self) -> bool {
        self.resets_at > 0 && chrono::Utc::now().timestamp() >= self.resets_at
    }
}

#[derive(Clone, Debug, Default)]
pub struct Quota {
    pub five_hour: Option<Limit>,
    pub seven_day: Option<Limit>,
    pub model: String,
    pub context: Option<f64>,
    pub cost: Option<f64>,
    pub updated: Option<SystemTime>,
}

impl Quota {
    /// The bar shows the window closest to running out.
    pub fn worst(&self) -> f64 {
        [&self.five_hour, &self.seven_day].iter().filter_map(|l| l.as_ref().map(|l| l.now())).fold(0.0, f64::max)
    }
}

pub fn path() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache"));
    base.join("nande/claude-status.json")
}

pub fn mtime() -> Option<SystemTime> {
    std::fs::metadata(path()).and_then(|m| m.modified()).ok()
}

pub fn parse(text: &str) -> Option<Quota> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let limit = |k: &str| {
        let l = v.get("rate_limits")?.get(k)?;
        Some(Limit {
            used: l.get("used_percentage")?.as_f64()?,
            resets_at: l.get("resets_at").and_then(|r| r.as_i64()).unwrap_or(0),
        })
    };
    Some(Quota {
        five_hour: limit("five_hour"),
        seven_day: limit("seven_day"),
        model: v.pointer("/model/display_name").and_then(|m| m.as_str()).unwrap_or_default().to_string(),
        context: v.pointer("/context_window/used_percentage").and_then(|c| c.as_f64()),
        cost: v.pointer("/cost/total_cost_usd").and_then(|c| c.as_f64()),
        updated: None,
    })
}

pub fn read() -> Option<Quota> {
    let mut q = parse(&std::fs::read_to_string(path()).ok()?)?;
    q.updated = mtime();
    (q.five_hour.is_some() || q.seven_day.is_some()).then_some(q)
}

/// "1h 12m", "3d 4h", "45m".
pub fn until(ts: i64) -> String {
    let s = (ts - chrono::Utc::now().timestamp()).max(0);
    let (d, h, m) = (s / 86400, s / 3600 % 24, s / 60 % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_rate_limits() {
        let q = super::parse(
            r#"{"model":{"display_name":"Opus 5.5"},"context_window":{"used_percentage":36},
               "rate_limits":{"five_hour":{"used_percentage":47,"resets_at":4102444800},
                              "seven_day":{"used_percentage":26,"resets_at":4102444800}}}"#,
        )
        .unwrap();
        assert_eq!(q.five_hour.unwrap().used, 47.0);
        assert_eq!(q.model, "Opus 5.5");
        assert_eq!(q.context, Some(36.0));
    }

    #[test]
    fn reset_window_reads_empty() {
        let l = super::Limit { used: 90.0, resets_at: 1 };
        assert_eq!(l.now(), 0.0);
    }
}
