//! Live weather from Open-Meteo (no API key), fetched with curl on a worker
//! thread every 15 minutes. The panel layout follows ascii-magic-art's
//! "weather-city-widget" (MIT), with real data instead of demo cities.
//!
//! City: NANDE_CITY, else ~/.config/nande/city, else the city part of the
//! system time zone (/etc/localtime -> Europe/Istanbul -> Istanbul).

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sky {
    Sun,
    Cloud,
    Rain,
    Snow,
    Fog,
    Storm,
}

impl Sky {
    /// WMO weather code -> sky kind
    pub fn from_code(c: i64) -> Sky {
        match c {
            0 | 1 => Sky::Sun,
            2 | 3 => Sky::Cloud,
            45 | 48 => Sky::Fog,
            51..=67 | 80..=82 => Sky::Rain,
            71..=77 | 85 | 86 => Sky::Snow,
            95..=99 => Sky::Storm,
            _ => Sky::Cloud,
        }
    }

    pub fn mini(self) -> char {
        match self {
            Sky::Sun => '○',
            Sky::Cloud => '≈',
            Sky::Rain => '/',
            Sky::Snow => '*',
            Sky::Fog => '=',
            Sky::Storm => '!',
        }
    }
}

pub fn describe(code: i64) -> &'static str {
    match code {
        0 => "Clear sky",
        1 => "Mainly clear",
        2 => "Partly cloudy",
        3 => "Overcast",
        45 | 48 => "Fog",
        51 | 53 | 55 => "Drizzle",
        56 | 57 => "Freezing drizzle",
        61 => "Light rain",
        63 => "Rain",
        65 => "Heavy rain",
        66 | 67 => "Freezing rain",
        71 => "Light snow",
        73 => "Snow",
        75 => "Heavy snow",
        77 => "Snow grains",
        80..=82 => "Rain showers",
        85 | 86 => "Snow showers",
        95 => "Thunderstorm",
        96 | 99 => "Thunderstorm, hail",
        _ => "Unknown",
    }
}

#[derive(Clone, Debug)]
pub struct Weather {
    pub city: String,
    pub country: String,
    pub temp: f64,
    pub feels: f64,
    pub humidity: f64,
    pub wind: f64,
    pub code: i64,
    pub is_day: bool,
    pub hi: f64,
    pub lo: f64,
    pub uv: f64,
    /// (hour of day, temp, code), every 3 hours from now
    pub hourly: Vec<(u32, f64, i64)>,
    /// (weekday, code, max, min)
    pub daily: Vec<(String, i64, f64, f64)>,
    pub fetched: Instant,
}

#[derive(Default)]
pub struct State {
    pub data: Option<Weather>,
    pub error: Option<String>,
    pub busy: bool,
}

pub type Slot = Arc<Mutex<State>>;

pub const REFRESH: Duration = Duration::from_secs(15 * 60);

pub fn city() -> String {
    if let Ok(c) = std::env::var("NANDE_CITY") {
        return c;
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p = std::path::Path::new(&home).join(".config/nande/city");
        if let Ok(c) = std::fs::read_to_string(p) {
            if !c.trim().is_empty() {
                return c.trim().to_string();
            }
        }
    }
    std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| p.file_name().map(|f| f.to_string_lossy().replace('_', " ")))
        .unwrap_or_else(|| "Istanbul".into())
}

/// Start a background refresh unless one is running.
pub fn refresh(slot: Slot) {
    {
        let mut s = slot.lock().unwrap();
        if s.busy {
            return;
        }
        s.busy = true;
    }
    std::thread::spawn(move || {
        let r = fetch(&city());
        let mut s = slot.lock().unwrap();
        s.busy = false;
        match r {
            Ok(w) => {
                s.data = Some(w);
                s.error = None;
            }
            Err(e) => {
                tracing::warn!("weather: {e}");
                s.error = Some(e);
            }
        }
    });
}

fn get(url: &str) -> Result<Value, String> {
    let o = Command::new("curl")
        .args(["-sf", "--max-time", "15", url])
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !o.status.success() {
        return Err("offline or service unavailable".into());
    }
    serde_json::from_slice(&o.stdout).map_err(|e| format!("bad reply: {e}"))
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn fetch(city: &str) -> Result<Weather, String> {
    let geo = get(&format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={}&count=1&language=en",
        enc(city)
    ))?;
    let place = geo["results"].get(0).ok_or_else(|| format!("city not found: {city}"))?;
    let (lat, lon) = (place["latitude"].as_f64().unwrap_or(0.0), place["longitude"].as_f64().unwrap_or(0.0));
    let f = get(&format!(
        "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}\
         &current=temperature_2m,relative_humidity_2m,apparent_temperature,weather_code,wind_speed_10m,is_day\
         &hourly=temperature_2m,weather_code\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,uv_index_max\
         &timezone=auto&forecast_days=6"
    ))?;
    let cur = &f["current"];
    let num = |v: &Value| v.as_f64().unwrap_or(0.0);
    let now_time = cur["time"].as_str().unwrap_or("").to_string();

    // hourly: from the current hour on, every 3 hours, 8 entries
    let times = f["hourly"]["time"].as_array().cloned().unwrap_or_default();
    let temps = f["hourly"]["temperature_2m"].as_array().cloned().unwrap_or_default();
    let codes = f["hourly"]["weather_code"].as_array().cloned().unwrap_or_default();
    let start = times
        .iter()
        .position(|t| t.as_str().is_some_and(|t| t[..13.min(t.len())] >= now_time[..13.min(now_time.len())]))
        .unwrap_or(0);
    let hourly = (start..times.len())
        .step_by(3)
        .take(8)
        .map(|i| {
            let hour = times[i].as_str().and_then(|t| t.get(11..13)).and_then(|h| h.parse().ok()).unwrap_or(0);
            (hour, num(&temps[i]), codes.get(i).and_then(Value::as_i64).unwrap_or(0))
        })
        .collect();

    let d = &f["daily"];
    let days = d["time"].as_array().cloned().unwrap_or_default();
    let daily = days
        .iter()
        .enumerate()
        .take(5)
        .map(|(i, t)| {
            let name = t
                .as_str()
                .and_then(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
                .map(|dt| if i == 0 { crate::i18n::t("Today").to_string() } else { crate::i18n::date(&dt.format("%a").to_string()) })
                .unwrap_or_default();
            (
                name,
                d["weather_code"][i].as_i64().unwrap_or(0),
                num(&d["temperature_2m_max"][i]),
                num(&d["temperature_2m_min"][i]),
            )
        })
        .collect();

    Ok(Weather {
        city: place["name"].as_str().unwrap_or(city).to_string(),
        country: place["country"].as_str().unwrap_or("").to_string(),
        temp: num(&cur["temperature_2m"]),
        feels: num(&cur["apparent_temperature"]),
        humidity: num(&cur["relative_humidity_2m"]),
        wind: num(&cur["wind_speed_10m"]),
        code: cur["weather_code"].as_i64().unwrap_or(0),
        is_day: cur["is_day"].as_i64() == Some(1),
        hi: num(&d["temperature_2m_max"][0]),
        lo: num(&d["temperature_2m_min"][0]),
        uv: num(&d["uv_index_max"][0]),
        hourly,
        daily,
        fetched: Instant::now(),
    })
}
