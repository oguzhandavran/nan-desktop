//! The system monitor's extra readings, beside the task manager's process
//! list: GPU use, disk and network throughput, each kept as a short history.
//!
//! GPU use needs no intel_gpu_top (which wants root): the kernel tells every
//! process how long each GPU engine worked for it, in
//! `/proc/<pid>/fdinfo/<fd>` (`drm-engine-render: 123456 ns` on i915 and
//! amdgpu, `drm-cycles-rcs` / `drm-total-cycles-rcs` on xe). Summed over the
//! clients we may read (our own processes) and compared between two samples,
//! that is the share of time each engine was busy. The card itself comes from
//! `/sys/class/drm`: driver, frequency, and amdgpu's own `gpu_busy_percent`.

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

/// Samples kept per history: a few minutes at the task manager's 1.5 s.
pub const KEEP: usize = 120;

fn read(p: &str) -> Option<String> {
    std::fs::read_to_string(p).ok()
}

fn push(h: &mut VecDeque<f64>, v: f64) {
    h.push_back(v);
    while h.len() > KEEP {
        h.pop_front();
    }
}

/// One GPU client's counters, from one fdinfo file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Client {
    pub driver: String,
    pub id: u64,
    /// engine -> busy nanoseconds (i915, amdgpu, nouveau...)
    pub ns: HashMap<String, u64>,
    /// engine -> (busy cycles, total cycles) (xe)
    pub cycles: HashMap<String, (u64, u64)>,
}

/// Parse an fdinfo file; None unless it is a DRM client.
pub fn parse_fdinfo(text: &str) -> Option<Client> {
    let mut c = Client::default();
    let mut drm = false;
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        let num = || v.split_whitespace().next().and_then(|n| n.parse::<u64>().ok());
        if k == "drm-driver" {
            c.driver = v.to_string();
            drm = true;
        } else if k == "drm-client-id" {
            c.id = num()?;
        } else if let Some(e) = k.strip_prefix("drm-engine-") {
            // "drm-engine-capacity-*" counts engines, not time
            if !e.starts_with("capacity") && v.ends_with("ns") {
                c.ns.insert(e.to_string(), num()?);
            }
        } else if let Some(e) = k.strip_prefix("drm-total-cycles-") {
            c.cycles.entry(e.to_string()).or_default().1 = num()?;
        } else if let Some(e) = k.strip_prefix("drm-cycles-") {
            c.cycles.entry(e.to_string()).or_default().0 = num()?;
        }
    }
    drm.then_some(c)
}

/// Every DRM client we can read: (pid, client). A client shared by several
/// fds (or processes) counts once, under the first pid seen.
fn clients() -> Vec<(i32, Client)> {
    let mut out: Vec<(i32, Client)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let Ok(rd) = std::fs::read_dir("/proc") else { return out };
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else { continue };
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fdinfo")) else { continue };
        for fd in fds.flatten() {
            // only DRM device files have the drm-* lines; look at the link first
            let link = std::fs::read_link(format!("/proc/{pid}/fd/{}", fd.file_name().to_string_lossy()));
            if !link.is_ok_and(|l| l.starts_with("/dev/dri")) {
                continue;
            }
            let Some(c) = std::fs::read_to_string(fd.path()).ok().and_then(|t| parse_fdinfo(&t)) else { continue };
            if seen.insert((c.driver.clone(), c.id)) {
                out.push((pid, c));
            }
        }
    }
    out
}

/// The busy share (0..1) of each engine between two sets of counters taken
/// `dt_ns` apart. Engines are summed over clients, then capped at 1.
pub fn engine_busy(before: &[(i32, Client)], after: &[(i32, Client)], dt_ns: u64) -> Vec<(String, f64)> {
    let key = |c: &Client| (c.driver.clone(), c.id);
    let old: HashMap<_, &Client> = before.iter().map(|(_, c)| (key(c), c)).collect();
    let mut busy: HashMap<String, f64> = HashMap::new();
    for (_, c) in after {
        let Some(o) = old.get(&key(c)) else { continue };
        for (e, ns) in &c.ns {
            let d = ns.saturating_sub(o.ns.get(e).copied().unwrap_or(*ns));
            *busy.entry(e.clone()).or_default() += d as f64 / dt_ns.max(1) as f64;
        }
        for (e, (b, t)) in &c.cycles {
            let (ob, ot) = o.cycles.get(e).copied().unwrap_or((*b, *t));
            let dt = t.saturating_sub(ot);
            if dt > 0 {
                *busy.entry(e.clone()).or_default() += b.saturating_sub(ob) as f64 / dt as f64;
            }
        }
    }
    let mut v: Vec<(String, f64)> = busy.into_iter().map(|(e, b)| (e, b.min(1.0))).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// Per process: the busiest engine share it used (0..1).
pub fn process_busy(before: &[(i32, Client)], after: &[(i32, Client)], dt_ns: u64) -> HashMap<i32, f64> {
    let mut out = HashMap::new();
    for a in after {
        let b: Vec<(i32, Client)> = before.iter().filter(|(_, c)| c.driver == a.1.driver && c.id == a.1.id).cloned().collect();
        let top = engine_busy(&b, std::slice::from_ref(a), dt_ns).into_iter().map(|(_, v)| v).fold(0.0, f64::max);
        if top > 0.0 {
            let e: &mut f64 = out.entry(a.0).or_default();
            *e = e.max(top);
        }
    }
    out
}

/// The first GPU card: (name like "card1", driver).
pub fn card() -> Option<(String, String)> {
    let mut cards: Vec<String> = std::fs::read_dir("/sys/class/drm")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.strip_prefix("card").is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit())))
        .collect();
    cards.sort();
    let name = cards.into_iter().next()?;
    let driver = std::fs::read_link(format!("/sys/class/drm/{name}/device/driver"))
        .ok()
        .and_then(|l| l.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
    Some((name, driver))
}

/// The card's (current, max) frequency in MHz, where the driver says.
fn freq(card: &str) -> Option<(u32, u32)> {
    let num = |p: String| read(&p).and_then(|s| s.trim().parse::<u32>().ok());
    let base = format!("/sys/class/drm/{card}");
    if let (Some(a), Some(m)) = (num(format!("{base}/gt_act_freq_mhz")), num(format!("{base}/gt_max_freq_mhz"))) {
        return Some((a, m));
    }
    // xe: per tile and gt
    let xe = format!("{base}/device/tile0/gt0/freq0");
    if let (Some(a), Some(m)) = (num(format!("{xe}/act_freq")), num(format!("{xe}/max_freq"))) {
        return Some((a, m));
    }
    None
}

/// A whole disk's counters from /proc/diskstats: (name, bytes read, bytes written).
pub fn parse_diskstats(text: &str, is_disk: impl Fn(&str) -> bool) -> Vec<(String, u64, u64)> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let name = *f.get(2)?;
            if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") || !is_disk(name) {
                return None;
            }
            let rd = f.get(5)?.parse::<u64>().ok()? * 512;
            let wr = f.get(9)?.parse::<u64>().ok()? * 512;
            Some((name.to_string(), rd, wr))
        })
        .collect()
}

/// Interfaces from /proc/net/dev but lo: (name, received, sent) bytes.
pub fn parse_netdev(text: &str) -> Vec<(String, u64, u64)> {
    text.lines()
        .skip(2)
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            let name = name.trim();
            if name == "lo" {
                return None;
            }
            let f: Vec<u64> = rest.split_whitespace().filter_map(|v| v.parse().ok()).collect();
            Some((name.to_string(), *f.first()?, *f.get(8)?))
        })
        .collect()
}

pub struct Monitor {
    pub card: Option<(String, String)>,
    /// (current, max) MHz
    pub freq: Option<(u32, u32)>,
    /// engine -> busy share, from the last two samples
    pub engines: Vec<(String, f64)>,
    /// busiest engine, 0..1, oldest first
    pub gpu: VecDeque<f64>,
    /// pid -> GPU share
    pub gpu_procs: HashMap<i32, f64>,
    /// bytes per second, oldest first
    pub disk_read: VecDeque<f64>,
    pub disk_write: VecDeque<f64>,
    pub net_rx: VecDeque<f64>,
    pub net_tx: VecDeque<f64>,
    pub disks: Vec<String>,
    pub ifaces: Vec<String>,
    last_clients: Vec<(i32, Client)>,
    last_disk: (u64, u64),
    last_net: (u64, u64),
    last_at: Option<Instant>,
}

impl Monitor {
    pub fn new() -> Self {
        Monitor {
            card: card(),
            freq: None,
            engines: Vec::new(),
            gpu: VecDeque::new(),
            gpu_procs: HashMap::new(),
            disk_read: VecDeque::new(),
            disk_write: VecDeque::new(),
            net_rx: VecDeque::new(),
            net_tx: VecDeque::new(),
            disks: Vec::new(),
            ifaces: Vec::new(),
            last_clients: Vec::new(),
            last_disk: (0, 0),
            last_net: (0, 0),
            last_at: None,
        }
    }

    pub fn sample(&mut self) {
        let now = Instant::now();
        let dt = self.last_at.map(|t| now.duration_since(t));
        let secs = dt.map(|d| d.as_secs_f64()).unwrap_or(0.0).max(1e-3);
        let clients = clients();
        let disks = parse_diskstats(&read("/proc/diskstats").unwrap_or_default(), |n| std::path::Path::new(&format!("/sys/block/{n}")).exists());
        let nets = parse_netdev(&read("/proc/net/dev").unwrap_or_default());
        let disk = disks.iter().fold((0, 0), |a, d| (a.0 + d.1, a.1 + d.2));
        let net = nets.iter().fold((0, 0), |a, d| (a.0 + d.1, a.1 + d.2));
        if let Some(dt) = dt {
            let ns = dt.as_nanos() as u64;
            self.engines = engine_busy(&self.last_clients, &clients, ns);
            self.gpu_procs = process_busy(&self.last_clients, &clients, ns);
            // amdgpu says it itself, for every client
            let own = self.card.as_ref().and_then(|(c, _)| read(&format!("/sys/class/drm/{c}/device/gpu_busy_percent"))).and_then(|s| s.trim().parse::<f64>().ok());
            let top = own.map(|p| p / 100.0).unwrap_or_else(|| self.engines.iter().map(|e| e.1).fold(0.0, f64::max));
            push(&mut self.gpu, top);
            push(&mut self.disk_read, disk.0.saturating_sub(self.last_disk.0) as f64 / secs);
            push(&mut self.disk_write, disk.1.saturating_sub(self.last_disk.1) as f64 / secs);
            push(&mut self.net_rx, net.0.saturating_sub(self.last_net.0) as f64 / secs);
            push(&mut self.net_tx, net.1.saturating_sub(self.last_net.1) as f64 / secs);
        }
        self.freq = self.card.as_ref().and_then(|(c, _)| freq(c));
        self.disks = disks.into_iter().map(|d| d.0).collect();
        self.ifaces = nets.into_iter().map(|n| n.0).collect();
        self.last_clients = clients;
        self.last_disk = disk;
        self.last_net = net;
        self.last_at = Some(now);
    }
}

/// "12.3 MB/s" style rate.
pub fn rate(bps: f64) -> String {
    format!("{}/s", crate::files::human(bps.max(0.0) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    const I915: &str = "pos:\t0\nflags:\t02100002\nmnt_id:\t26\nino:\t1063\ndrm-driver:\ti915\ndrm-client-id:\t7\ndrm-pdev:\t0000:00:02.0\ndrm-total-system:\t0\ndrm-engine-render:\t1000000000 ns\ndrm-engine-copy:\t0 ns\ndrm-engine-capacity-video:\t2\ndrm-engine-video:\t500000000 ns\n";

    #[test]
    fn fdinfo_i915_and_xe() {
        let c = parse_fdinfo(I915).unwrap();
        assert_eq!((c.driver.as_str(), c.id), ("i915", 7));
        assert_eq!(c.ns.get("render"), Some(&1_000_000_000));
        assert!(!c.ns.contains_key("capacity-video"), "capacity is a count");
        let xe = parse_fdinfo("drm-driver: xe\ndrm-client-id: 3\ndrm-cycles-rcs: 50\ndrm-total-cycles-rcs: 1000\n").unwrap();
        assert_eq!(xe.cycles.get("rcs"), Some(&(50, 1000)));
        assert!(parse_fdinfo("pos: 0\nflags: 2\n").is_none(), "not a DRM file");
    }

    #[test]
    fn busy_share_between_samples() {
        let a = vec![(10, parse_fdinfo(I915).unwrap())];
        let mut later = parse_fdinfo(I915).unwrap();
        // render worked 0.5 s of the 1 s between the samples
        later.ns.insert("render".into(), 1_500_000_000);
        let b = vec![(10, later)];
        let e = engine_busy(&a, &b, 1_000_000_000);
        let render = e.iter().find(|x| x.0 == "render").unwrap().1;
        assert!((render - 0.5).abs() < 1e-9, "{e:?}");
        assert_eq!(e.iter().find(|x| x.0 == "copy").unwrap().1, 0.0);
        let p = process_busy(&a, &b, 1_000_000_000);
        assert!((p[&10] - 0.5).abs() < 1e-9);
        // xe: busy cycles over total cycles
        let x0 = vec![(1, parse_fdinfo("drm-driver: xe\ndrm-client-id: 3\ndrm-cycles-rcs: 0\ndrm-total-cycles-rcs: 0\n").unwrap())];
        let x1 = vec![(1, parse_fdinfo("drm-driver: xe\ndrm-client-id: 3\ndrm-cycles-rcs: 250\ndrm-total-cycles-rcs: 1000\n").unwrap())];
        assert!((engine_busy(&x0, &x1, 1)[0].1 - 0.25).abs() < 1e-9);
        // a new client has nothing to compare with
        assert!(engine_busy(&[], &b, 1_000_000_000).is_empty());
    }

    #[test]
    fn disks_and_interfaces() {
        let ds = "   8       0 sda 100 0 2048 0 50 0 4096 0 0 0 0\n   8       1 sda1 1 0 8 0 1 0 8 0 0 0 0\n   7       0 loop0 1 0 8 0 0 0 0 0 0 0 0\n 259 0 nvme0n1 1 0 10 0 1 0 20 0 0 0 0\n";
        let v = parse_diskstats(ds, |n| n == "sda" || n == "nvme0n1");
        assert_eq!(v, vec![("sda".into(), 2048 * 512, 4096 * 512), ("nvme0n1".into(), 10 * 512, 20 * 512)]);
        let nd = "Inter-|   Receive |  Transmit\n face |bytes packets errs drop fifo frame compressed multicast|bytes packets\n    lo: 500 5 0 0 0 0 0 0 500 5 0 0 0 0 0 0\n wlan0: 1000 10 0 0 0 0 0 0 2000 20 0 0 0 0 0 0\n";
        assert_eq!(parse_netdev(nd), vec![("wlan0".into(), 1000, 2000)]);
    }

    #[test]
    fn history_is_bounded() {
        let mut h = VecDeque::new();
        for i in 0..KEEP + 10 {
            push(&mut h, i as f64);
        }
        assert_eq!(h.len(), KEEP);
        assert_eq!(h[0], 10.0);
    }
}
