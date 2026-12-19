//! System readings for the bar and dashboard, sampled once a second from /proc and /sys.

use std::fs;

#[derive(Default, Clone)]
pub struct Stats {
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub disk_used: u64,
    pub disk_total: u64,
    pub battery: Option<(u8, String)>,
    pub brightness: Option<u8>,
    pub temp_c: Option<f32>,
    pub wifi: Option<(String, u8)>,
    pub uptime_s: u64,
    pub load: String,
    pub kernel: String,
    pub user_host: String,
    prev_cpu: Option<(u64, u64)>,
}

fn read(p: &str) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

impl Stats {
    pub fn new() -> Self {
        let user = std::env::var("USER").unwrap_or_default();
        let host = read("/etc/hostname").unwrap_or_else(|| "nan".into());
        let mut s = Self {
            kernel: read("/proc/sys/kernel/osrelease").unwrap_or_default(),
            user_host: format!("{user}@{host}"),
            ..Default::default()
        };
        s.sample();
        s
    }

    pub fn sample(&mut self) {
        // cpu: busy/total delta of the aggregate line
        if let Some(line) = read("/proc/stat").and_then(|s| s.lines().next().map(String::from)) {
            let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
            if v.len() >= 5 {
                let idle = v[3] + v[4];
                let total: u64 = v.iter().sum();
                if let Some((pi, pt)) = self.prev_cpu {
                    let dt = total.saturating_sub(pt).max(1);
                    let di = idle.saturating_sub(pi);
                    self.cpu = 1.0 - di as f32 / dt as f32;
                }
                self.prev_cpu = Some((idle, total));
            }
        }

        if let Some(m) = read("/proc/meminfo") {
            let kb = |k: &str| {
                m.lines()
                    .find(|l| l.starts_with(k))
                    .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
                    .unwrap_or(0)
                    * 1024
            };
            self.mem_total = kb("MemTotal:");
            self.mem_used = self.mem_total.saturating_sub(kb("MemAvailable:"));
            self.swap_total = kb("SwapTotal:");
            self.swap_used = self.swap_total.saturating_sub(kb("SwapFree:"));
        }

        if let Ok(st) = smithay::reexports::rustix::fs::statvfs("/") {
            let f = st.f_frsize.max(1);
            self.disk_total = st.f_blocks * f;
            self.disk_used = (st.f_blocks - st.f_bfree) * f;
        }

        self.battery = fs::read_dir("/sys/class/power_supply").ok().and_then(|d| {
            d.flatten().find_map(|e| {
                let p = e.path();
                let t = read(&format!("{}/type", p.display()))?;
                if t != "Battery" {
                    return None;
                }
                let cap = read(&format!("{}/capacity", p.display()))?.parse().ok()?;
                let status = read(&format!("{}/status", p.display())).unwrap_or_default();
                Some((cap, status.to_lowercase()))
            })
        });

        self.brightness = fs::read_dir("/sys/class/backlight").ok().and_then(|d| {
            d.flatten().find_map(|e| {
                let p = e.path();
                let cur: f32 = read(&format!("{}/brightness", p.display()))?.parse().ok()?;
                let max: f32 = read(&format!("{}/max_brightness", p.display()))?.parse().ok()?;
                Some((cur / max.max(1.0) * 100.0).round() as u8)
            })
        });

        self.temp_c = fs::read_dir("/sys/class/thermal").ok().and_then(|d| {
            let zones: Vec<_> = d.flatten().map(|e| e.path()).collect();
            let pick = |want: &str| {
                zones.iter().find_map(|z| {
                    (read(&format!("{}/type", z.display()))? == want)
                        .then(|| read(&format!("{}/temp", z.display())))
                        .flatten()
                        .and_then(|t| t.parse::<f32>().ok())
                        .map(|t| t / 1000.0)
                })
            };
            pick("x86_pkg_temp").or_else(|| pick("TCPU")).or_else(|| pick("acpitz"))
        });

        // /proc/net/wireless: "iface: status link level ..."; link is 0..70
        self.wifi = read("/proc/net/wireless").and_then(|s| {
            let line = s.lines().nth(2)?;
            let mut it = line.split_whitespace();
            let iface = it.next()?.trim_end_matches(':').to_string();
            let _status = it.next()?;
            let link: f32 = it.next()?.trim_end_matches('.').parse().ok()?;
            Some((iface, (link / 70.0 * 100.0).clamp(0.0, 100.0) as u8))
        });

        self.uptime_s = read("/proc/uptime")
            .and_then(|s| s.split('.').next()?.parse().ok())
            .unwrap_or(0);
        self.load = read("/proc/loadavg")
            .map(|s| s.split_whitespace().take(3).collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
    }
}

pub fn human(bytes: u64) -> String {
    let g = bytes as f64 / (1u64 << 30) as f64;
    if g >= 100.0 {
        format!("{g:.0}G")
    } else {
        format!("{g:.1}G")
    }
}

pub fn uptime(s: u64) -> String {
    let (d, h, m) = (s / 86400, s / 3600 % 24, s / 60 % 60);
    if d > 0 {
        format!("{d}d {h}h {m}m")
    } else {
        format!("{h}h {m}m")
    }
}
