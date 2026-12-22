//! The task manager (ctrl+shift+escape): processes from /proc with their CPU
//! and memory use, sorted and filtered, and a way to end one.

use std::collections::HashMap;
use std::time::Instant;

use smithay::input::keyboard::Keysym;

use crate::state::Nan;

#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: i32,
    pub name: String,
    pub cmd: String,
    pub user: String,
    pub cpu: f32,
    pub mem: u64,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Sort {
    Cpu,
    Mem,
    Pid,
    Name,
}

pub struct Tasks {
    pub procs: Vec<Proc>,
    pub sel: usize,
    pub sort: Sort,
    pub filter: String,
    pub typing: bool,
    pub mine_only: bool,
    /// "end <name>? y/n": (pid, signal)
    pub confirm: Option<(i32, i32)>,
    /// the confirmed process's start time: a pid reused meanwhile is left alone
    confirm_start: Option<u64>,
    pub status: Option<String>,
    pub cpu_total: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    /// the last samples, oldest first: (cpu 0..1, memory 0..1)
    pub history: std::collections::VecDeque<(f32, f32)>,
    /// pid -> cpu ticks at the last sample
    last: HashMap<i32, u64>,
    last_total: u64,
    last_at: Option<Instant>,
    users: HashMap<u32, String>,
    my_uid: u32,
    /// Click targets drawn this frame: (row, index into shown()); the panel first.
    pub hits: std::cell::RefCell<Vec<(crate::grid::CellRect, usize)>>,
    wheel: f64,
}

const SIGTERM: i32 = 15;
const SIGKILL: i32 = 9;

extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}

/// A process's start time in clock ticks since boot (field 22 of
/// /proc/<pid>/stat): with the pid it names one process for good.
fn start_time(pid: i32) -> Option<u64> {
    let stat = read(&format!("/proc/{pid}/stat"))?;
    let (_, after) = stat.rsplit_once(')')?;
    after.split_whitespace().nth(19)?.parse().ok()
}

fn read(p: &str) -> Option<String> {
    std::fs::read_to_string(p).ok()
}

pub fn users() -> HashMap<u32, String> {
    read("/etc/passwd")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut f = l.split(':');
            let name = f.next()?;
            let uid = f.nth(1)?.parse().ok()?;
            Some((uid, name.to_string()))
        })
        .collect()
}

/// Sum of the first line of /proc/stat: all CPU time, in ticks.
fn total_ticks() -> u64 {
    read("/proc/stat")
        .and_then(|s| s.lines().next().map(|l| l.split_whitespace().skip(1).filter_map(|v| v.parse::<u64>().ok()).sum()))
        .unwrap_or(0)
}

impl Tasks {
    pub fn open() -> Self {
        let my_uid = std::fs::metadata("/proc/self").map(|m| std::os::unix::fs::MetadataExt::uid(&m)).unwrap_or(0);
        let mut t = Tasks {
            procs: Vec::new(),
            sel: 0,
            sort: Sort::Cpu,
            filter: String::new(),
            typing: false,
            mine_only: false,
            confirm: None,
            confirm_start: None,
            status: None,
            cpu_total: 0.0,
            mem_used: 0,
            mem_total: 0,
            last: HashMap::new(),
            last_total: 0,
            last_at: None,
            history: Default::default(),
            users: users(),
            my_uid,
            hits: Default::default(),
            wheel: 0.0,
        };
        t.sample();
        t
    }

    /// Read /proc again. CPU use is the share of all CPU time since the last sample,
    /// times the number of CPUs (so one busy core is 100%).
    pub fn sample(&mut self) {
        let ncpu = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f32;
        let total = total_ticks();
        let dt = total.saturating_sub(self.last_total).max(1) as f32;
        let first = self.last_at.is_none();
        let page = 4096u64;
        let keep = self.procs.get(self.sel).map(|p| p.pid);
        let mut procs = Vec::new();
        let mut seen = HashMap::new();
        if let Ok(rd) = std::fs::read_dir("/proc") {
            for e in rd.flatten() {
                let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else { continue };
                let Some(stat) = read(&format!("/proc/{pid}/stat")) else { continue };
                // "pid (name with spaces) S ..." : fields after the last ')'
                let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else { continue };
                let name = stat[open + 1..close].to_string();
                let rest: Vec<&str> = stat[close + 2..].split_whitespace().collect();
                if rest.len() < 22 {
                    continue;
                }
                let ticks = rest[11].parse::<u64>().unwrap_or(0) + rest[12].parse::<u64>().unwrap_or(0);
                let rss = rest[21].parse::<u64>().unwrap_or(0) * page;
                let uid = std::fs::metadata(format!("/proc/{pid}")).map(|m| std::os::unix::fs::MetadataExt::uid(&m)).unwrap_or(0);
                if self.mine_only && uid != self.my_uid {
                    continue;
                }
                let prev = self.last.get(&pid).copied();
                let cpu = match prev {
                    Some(p) if !first => ticks.saturating_sub(p) as f32 / dt * 100.0 * ncpu,
                    _ => 0.0,
                };
                seen.insert(pid, ticks);
                let cmd = read(&format!("/proc/{pid}/cmdline"))
                    .map(|c| c.replace('\0', " ").trim().to_string())
                    .filter(|c| !c.is_empty())
                    .unwrap_or_else(|| format!("[{name}]"));
                let user = self.users.get(&uid).cloned().unwrap_or_else(|| uid.to_string());
                procs.push(Proc { pid, name, cmd, user, cpu, mem: rss });
            }
        }
        self.last = seen;
        self.last_total = total;
        // the first sample has nothing to compare with: no cpu numbers yet
        let first = self.last_at.is_none();
        self.last_at = Some(Instant::now());
        // whole-machine numbers
        let busy: f32 = procs.iter().map(|p| p.cpu).sum::<f32>() / ncpu;
        self.cpu_total = busy.min(100.0);
        if let Some(m) = read("/proc/meminfo") {
            let get = |k: &str| {
                m.lines()
                    .find_map(|l| l.strip_prefix(k))
                    .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
                    .unwrap_or(0)
                    * 1024
            };
            self.mem_total = get("MemTotal:");
            self.mem_used = self.mem_total.saturating_sub(get("MemAvailable:"));
        }
        if !first {
            let mem = if self.mem_total > 0 { self.mem_used as f32 / self.mem_total as f32 } else { 0.0 };
            self.history.push_back((self.cpu_total / 100.0, mem));
            while self.history.len() > 120 {
                self.history.pop_front();
            }
        }
        self.procs = procs;
        self.resort();
        if let Some(pid) = keep {
            if let Some(i) = self.shown().iter().position(|p| p.pid == pid) {
                self.sel = i;
            }
        }
    }

    pub fn due(&self) -> bool {
        self.last_at.is_none_or(|t| t.elapsed().as_millis() >= 1500)
    }

    fn resort(&mut self) {
        match self.sort {
            Sort::Cpu => self.procs.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.mem.cmp(&a.mem))),
            Sort::Mem => self.procs.sort_by_key(|p| std::cmp::Reverse(p.mem)),
            Sort::Pid => self.procs.sort_by_key(|p| p.pid),
            Sort::Name => self.procs.sort_by_key(|p| p.name.to_lowercase()),
        }
    }

    /// The processes after the filter.
    pub fn shown(&self) -> Vec<&Proc> {
        let f = self.filter.to_lowercase();
        self.procs
            .iter()
            .filter(|p| f.is_empty() || p.name.to_lowercase().contains(&f) || p.cmd.to_lowercase().contains(&f) || p.pid.to_string() == f)
            .collect()
    }

    fn selected(&self) -> Option<Proc> {
        self.shown().get(self.sel).map(|p| (*p).clone())
    }
}

impl Nan {
    pub fn toggle_tasks(&mut self) {
        self.tasks = match self.tasks {
            Some(_) => None,
            None => Some(Tasks::open()),
        };
    }

    pub fn tasks_tick(&mut self) {
        if let Some(t) = self.tasks.as_mut() {
            if t.due() {
                t.sample();
            }
        }
    }

    /// A click in the task manager picks a row; outside the panel closes it.
    pub fn tasks_click(&mut self, _button: u32) -> bool {
        let Some(t) = self.tasks.as_ref() else { return false };
        let Some(scr) = self.screens.get(self.active) else { return false };
        let local = self.pointer_loc - scr.origin.to_f64();
        let (col, row) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        let hits = t.hits.borrow().clone();
        let inside = |r: &crate::grid::CellRect| col >= r.x && col < r.x + r.w && row >= r.y && row < r.y + r.h;
        match hits.iter().skip(1).find(|h| inside(&h.0)) {
            Some(&(_, i)) => {
                if let Some(t) = self.tasks.as_mut() {
                    t.sel = i;
                }
            }
            None if !hits.first().is_some_and(|h| inside(&h.0)) => self.tasks = None,
            None => {}
        }
        true
    }

    pub fn tasks_wheel(&mut self, amount: f64) -> bool {
        let Some(t) = self.tasks.as_mut() else { return false };
        t.wheel += amount;
        let n = t.shown().len();
        while t.wheel.abs() >= 15.0 {
            let down = t.wheel > 0.0;
            t.wheel -= 15.0_f64.copysign(t.wheel);
            t.sel = if down { (t.sel + 3).min(n.saturating_sub(1)) } else { t.sel.saturating_sub(3) };
        }
        true
    }

    pub fn tasks_key(&mut self, sym: Keysym, ch: Option<char>) {
        let Some(t) = self.tasks.as_mut() else { return };
        if let Some((pid, sig)) = t.confirm {
            t.confirm = None;
            if matches!(ch, Some('y') | Some('Y') | Some('e') | Some('E')) || sym == Keysym::Return {
                // the pid may have ended and been reused since the question:
                // only signal the process that was on screen
                let same = t.confirm_start.take().is_some_and(|s| start_time(pid) == Some(s));
                // SAFETY: kill(2) takes plain integers and touches no memory of ours
                let r = if same { unsafe { libc_kill(pid, sig) } } else { -1 };
                t.status = Some(if !same {
                    format!("{pid} has already ended")
                } else if r == 0 {
                    format!("sent {} to {pid}", if sig == SIGKILL { "KILL" } else { "TERM" })
                } else {
                    format!("could not end {pid}: {}", std::io::Error::last_os_error())
                });
                t.sample();
            }
            return;
        }
        if t.typing {
            match sym {
                Keysym::Escape => {
                    t.typing = false;
                    t.filter.clear();
                }
                Keysym::Return | Keysym::KP_Enter => t.typing = false,
                Keysym::BackSpace => {
                    t.filter.pop();
                }
                _ => {
                    if let Some(c) = ch.filter(|c| !c.is_control()) {
                        t.filter.push(c);
                        t.sel = 0;
                    }
                }
            }
            return;
        }
        let n = t.shown().len();
        let mv = |sel: usize, d: isize| (sel as isize + d).clamp(0, n.saturating_sub(1) as isize) as usize;
        match sym {
            Keysym::Escape if !t.filter.is_empty() => t.filter.clear(),
            Keysym::Escape | Keysym::q => self.tasks = None,
            Keysym::Up | Keysym::k => t.sel = mv(t.sel, -1),
            Keysym::Down | Keysym::j => t.sel = mv(t.sel, 1),
            Keysym::Page_Up => t.sel = mv(t.sel, -10),
            Keysym::Page_Down => t.sel = mv(t.sel, 10),
            Keysym::Home | Keysym::g => t.sel = 0,
            Keysym::End | Keysym::G => t.sel = n.saturating_sub(1),
            Keysym::Delete => {
                if let Some(p) = t.selected() {
                    t.confirm = Some((p.pid, SIGTERM));
                    t.confirm_start = t.confirm.and_then(|(pid, _)| start_time(pid));
                }
            }
            _ => match ch {
                Some('/') => t.typing = true,
                Some('c') => t.sort = Sort::Cpu,
                Some('m') => t.sort = Sort::Mem,
                Some('p') => t.sort = Sort::Pid,
                Some('n') => t.sort = Sort::Name,
                Some('u') => {
                    t.mine_only = !t.mine_only;
                    t.sample();
                }
                Some('x') => {
                    if let Some(p) = t.selected() {
                        t.confirm = Some((p.pid, SIGTERM));
                        t.confirm_start = t.confirm.and_then(|(pid, _)| start_time(pid));
                    }
                }
                Some('X') => {
                    if let Some(p) = t.selected() {
                        t.confirm = Some((p.pid, SIGKILL));
                        t.confirm_start = t.confirm.and_then(|(pid, _)| start_time(pid));
                    }
                }
                _ => {}
            },
        }
        if let Some(t) = self.tasks.as_mut() {
            t.resort();
        }
    }
}
