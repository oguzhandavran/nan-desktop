//! The disk tool (`nande msg disks`): drives and their partitions from
//! UDisks2, SMART health, mounting, and formatting.
//!
//! Formatting erases a filesystem, so it takes three steps: pick the
//! filesystem and label, then type the device's name (`sdb1`) exactly. A
//! volume that is mounted, or a whole disk with a mounted partition (the
//! system disk always has one), is refused before anything is asked. The
//! D-Bus work runs on a thread; udisks asks polkit, whose password dialog
//! is NaNDE's own.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use smithay::input::keyboard::Keysym;

use crate::desktop::{ACCENT, BG, FG, MID, ORANGE, RED, SUBTLE};
use crate::grid::{CellRect, Grid, Line};

const UDISKS: &str = "org.freedesktop.UDisks2";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
const ATA: &str = "org.freedesktop.UDisks2.Drive.Ata";
const NVME: &str = "org.freedesktop.UDisks2.NVMe.Controller";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const PARTITION: &str = "org.freedesktop.UDisks2.Partition";
const TABLE: &str = "org.freedesktop.UDisks2.PartitionTable";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const LOOP: &str = "org.freedesktop.UDisks2.Loop";

/// Filesystems the format box offers, in its order.
pub const FS_TYPES: [&str; 5] = ["ext4", "vfat", "exfat", "ntfs", "btrfs"];

/// A D-Bus property, reduced to what the tool reads.
#[derive(Clone, Debug, PartialEq)]
pub enum P {
    S(String),
    U(u64),
    I(i64),
    B(bool),
    F(f64),
    Bytes(Vec<u8>),
    Strs(Vec<String>),
    BytesList(Vec<Vec<u8>>),
}

pub type Props = HashMap<String, P>;
/// object path -> interface -> properties
pub type Objects = BTreeMap<String, HashMap<String, Props>>;

fn conv(v: &zbus::zvariant::Value) -> Option<P> {
    use zbus::zvariant::Value as V;
    Some(match v {
        V::Bool(b) => P::B(*b),
        V::U8(n) => P::U(*n as u64),
        V::U16(n) => P::U(*n as u64),
        V::U32(n) => P::U(*n as u64),
        V::U64(n) => P::U(*n),
        V::I16(n) => P::I(*n as i64),
        V::I32(n) => P::I(*n as i64),
        V::I64(n) => P::I(*n),
        V::F64(f) => P::F(*f),
        V::Str(s) => P::S(s.to_string()),
        V::ObjectPath(o) => P::S(o.to_string()),
        V::Value(inner) => return conv(inner),
        V::Array(a) => match a.element_signature().to_string().as_str() {
            "y" => P::Bytes(a.inner().iter().filter_map(|x| if let V::U8(b) = x { Some(*b) } else { None }).collect()),
            "s" | "o" => P::Strs(a.inner().iter().filter_map(|x| match conv(x) {
                Some(P::S(s)) => Some(s),
                _ => None,
            }).collect()),
            "ay" => P::BytesList(a.inner().iter().filter_map(|x| match conv(x) {
                Some(P::Bytes(b)) => Some(b),
                _ => None,
            }).collect()),
            _ => return None,
        },
        _ => return None,
    })
}

fn s(p: &Props, k: &str) -> String {
    match p.get(k) {
        Some(P::S(v)) => v.clone(),
        Some(P::Bytes(b)) => cstr(b),
        _ => String::new(),
    }
}

fn u(p: &Props, k: &str) -> u64 {
    match p.get(k) {
        Some(P::U(v)) => *v,
        Some(P::I(v)) => (*v).max(0) as u64,
        _ => 0,
    }
}

fn b(p: &Props, k: &str) -> bool {
    matches!(p.get(k), Some(P::B(true)))
}

/// A NUL-terminated byte string (udisks' device names and mount points).
fn cstr(b: &[u8]) -> String {
    let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).into_owned()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Smart {
    /// false when the drive says it is failing or warns
    pub ok: bool,
    pub temp_c: Option<f64>,
    pub hours: Option<u64>,
    /// what is wrong, or the last self-test's result
    pub note: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drive {
    pub path: String,
    pub model: String,
    pub serial: String,
    pub size: u64,
    pub removable: bool,
    pub bus: String,
    pub smart: Option<Smart>,
    /// which interface takes SmartUpdate
    pub smart_iface: Option<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Vol {
    pub path: String,
    pub device: String,
    pub size: u64,
    pub fs: String,
    pub label: String,
    pub drive: String,
    pub number: Option<u64>,
    /// holds a partition table (a whole disk)
    pub table: bool,
    /// this partition's table: the whole disk's object path
    pub parent: Option<String>,
    pub filesystem: bool,
    pub mounts: Vec<String>,
    pub read_only: bool,
    pub system: bool,
    pub backing: Option<String>,
}

impl Vol {
    pub fn name(&self) -> &str {
        self.device.rsplit('/').next().unwrap_or(&self.device)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
    pub drives: Vec<Drive>,
    pub vols: Vec<Vol>,
    /// per FS_TYPES entry: the mkfs program it lacks, if any (Manager.CanFormat)
    pub missing: Vec<Option<String>>,
}

/// Ask udisks which filesystems it can make: for each of FS_TYPES, the
/// program that is missing.
fn can_format() -> Vec<Option<String>> {
    FS_TYPES
        .iter()
        .map(|t| {
            let r = call("/org/freedesktop/UDisks2/Manager", "org.freedesktop.UDisks2.Manager", "CanFormat", &(*t,));
            match r.and_then(|m| m.body().deserialize::<(bool, String)>().map_err(|e| e.to_string())) {
                Ok((true, _)) => None,
                Ok((false, util)) => Some(util),
                Err(_) => None,
            }
        })
        .collect()
}

/// Build the model from udisks' objects.
pub fn model(objs: &Objects) -> Model {
    let mut m = Model::default();
    for (path, ifaces) in objs {
        if let Some(d) = ifaces.get(DRIVE) {
            let smart = if let Some(a) = ifaces.get(ATA).filter(|a| b(a, "SmartSupported")) {
                let failing = b(a, "SmartFailing");
                let bad = u(a, "SmartNumAttributesFailing");
                let temp = match a.get("SmartTemperature") {
                    Some(P::F(k)) if *k > 0.0 => Some(k - 273.15),
                    _ => None,
                };
                let secs = u(a, "SmartPowerOnSeconds");
                let note = if failing {
                    "the drive says it is failing".to_string()
                } else if bad > 0 {
                    format!("{bad} attributes failing")
                } else {
                    s(a, "SmartSelftestStatus")
                };
                Some((Smart { ok: !failing && bad == 0, temp_c: temp, hours: (secs > 0).then_some(secs / 3600), note }, ATA))
            } else if let Some(n) = ifaces.get(NVME) {
                let warn = match n.get("SmartCriticalWarning") {
                    Some(P::Strs(v)) => v.clone(),
                    _ => Vec::new(),
                };
                let k = u(n, "SmartTemperature");
                let note = if warn.is_empty() { s(n, "SmartSelftestStatus") } else { warn.join(", ") };
                Some((Smart { ok: warn.is_empty(), temp_c: (k > 0).then_some(k as f64 - 273.15), hours: n.get("SmartPowerOnHours").map(|_| u(n, "SmartPowerOnHours")), note }, NVME))
            } else {
                None
            };
            let vendor = s(d, "Vendor");
            let model = s(d, "Model");
            m.drives.push(Drive {
                path: path.clone(),
                model: [vendor, model].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" "),
                serial: s(d, "Serial"),
                size: u(d, "Size"),
                removable: b(d, "Removable") || b(d, "MediaRemovable"),
                bus: s(d, "ConnectionBus"),
                smart_iface: smart.as_ref().map(|x| x.1),
                smart: smart.map(|x| x.0),
            });
        }
        if let Some(bl) = ifaces.get(BLOCK) {
            let part = ifaces.get(PARTITION);
            let fsys = ifaces.get(FILESYSTEM);
            let mounts = match fsys.and_then(|f| f.get("MountPoints")) {
                Some(P::BytesList(v)) => v.iter().map(|x| cstr(x)).filter(|x| !x.is_empty()).collect(),
                _ => Vec::new(),
            };
            let backing = ifaces.get(LOOP).map(|l| s(l, "BackingFile")).filter(|x| !x.is_empty());
            let drive = s(bl, "Drive");
            m.vols.push(Vol {
                path: path.clone(),
                device: {
                    let d = s(bl, "PreferredDevice");
                    if d.is_empty() { s(bl, "Device") } else { d }
                },
                size: u(bl, "Size"),
                fs: s(bl, "IdType"),
                label: s(bl, "IdLabel"),
                drive: if drive == "/" { String::new() } else { drive },
                number: part.map(|p| u(p, "Number")),
                table: ifaces.contains_key(TABLE),
                parent: part.map(|p| s(p, "Table")).filter(|t| !t.is_empty() && t != "/"),
                filesystem: fsys.is_some(),
                mounts,
                read_only: b(bl, "ReadOnly"),
                system: b(bl, "HintSystem"),
                backing,
            });
        }
    }
    m.vols.sort_by(|a, b| a.device.cmp(&b.device));
    m
}

/// One line of the list: a drive, or a volume under it.
#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Drive(usize),
    Vol(usize),
}

/// The list in order: each drive and its volumes (whole disk first), then
/// volumes without a drive (loop devices); zram swap is left out.
pub fn rows(m: &Model) -> Vec<Row> {
    let mut out = Vec::new();
    for (i, d) in m.drives.iter().enumerate() {
        out.push(Row::Drive(i));
        for (j, v) in m.vols.iter().enumerate() {
            if v.drive == d.path {
                out.push(Row::Vol(j));
            }
        }
    }
    for (j, v) in m.vols.iter().enumerate() {
        if v.drive.is_empty() && !v.name().starts_with("zram") {
            out.push(Row::Vol(j));
        }
    }
    out
}

/// Why `v` must not be formatted, if it must not: it or (for a whole disk)
/// a partition on it is mounted, or it is read-only.
pub fn refuse_format(m: &Model, v: &Vol) -> Option<String> {
    if v.read_only {
        return Some(crate::i18n::tf("{} is read-only", &[v.name()]));
    }
    if !v.mounts.is_empty() {
        return Some(crate::i18n::tf("{} is mounted at {}: unmount it first", &[v.name(), &v.mounts[0]]));
    }
    let busy = m.vols.iter().find(|p| p.parent.as_deref() == Some(v.path.as_str()) && !p.mounts.is_empty());
    if let Some(p) = busy {
        return Some(crate::i18n::tf("{} is mounted at {}: unmount it first", &[p.name(), &p.mounts[0]]));
    }
    None
}

/// Mount points the running system needs: the disk tool will not unmount them.
pub fn system_mount(m: &str) -> bool {
    const SYSTEM: [&str; 9] = ["/", "/boot", "/boot/efi", "/efi", "/home", "/usr", "/var", "/opt", "/nix"];
    SYSTEM.contains(&m) || ["/usr/", "/var/", "/boot/"].iter().any(|p| m.starts_with(p))
}

/// The typed confirmation: exactly the device's own name ("sdb1"), or its
/// whole path.
pub fn confirmed(typed: &str, v: &Vol) -> bool {
    let t = typed.trim();
    !t.is_empty() && (t == v.name() || t == v.device)
}

/// A Block.Format call, built before anything is sent.
#[derive(Clone, Debug, PartialEq)]
pub struct FormatCall {
    pub path: String,
    pub fstype: String,
    pub label: String,
    /// set the partition's type to match the filesystem
    pub update_partition_type: bool,
    /// let polkit ask for a password (false in tests: fail instead)
    pub interactive: bool,
}

pub fn format_call(v: &Vol, fstype: &str, label: &str) -> Result<FormatCall, String> {
    if !FS_TYPES.contains(&fstype) {
        return Err(format!("unknown filesystem {fstype}"));
    }
    // vfat labels are at most 11 characters; ext4 16; the others more
    let max = match fstype {
        "vfat" => 11,
        "ext4" => 16,
        _ => 32,
    };
    if label.chars().count() > max {
        return Err(crate::i18n::tf("the label is longer than {} characters", &[&max.to_string()]));
    }
    let label = if fstype == "vfat" { label.to_uppercase() } else { label.to_string() };
    Ok(FormatCall { path: v.path.clone(), fstype: fstype.into(), label, update_partition_type: v.number.is_some(), interactive: true })
}

impl FormatCall {
    /// The a{sv} options, as plain pairs (what goes on the wire).
    pub fn options(&self) -> Vec<(&'static str, P)> {
        let mut o = Vec::new();
        if !self.label.is_empty() {
            o.push(("label", P::S(self.label.clone())));
        }
        if self.update_partition_type {
            o.push(("update-partition-type", P::B(true)));
        }
        if !self.interactive {
            o.push(("auth.no_user_interaction", P::B(true)));
        }
        o
    }

    fn send(&self) -> Result<(), String> {
        use zbus::zvariant::Value;
        let mut opts: HashMap<&str, Value> = HashMap::new();
        for (k, v) in self.options() {
            match v {
                P::S(s) => opts.insert(k, Value::from(s)),
                P::B(b) => opts.insert(k, Value::from(b)),
                _ => None,
            };
        }
        call(&self.path, BLOCK, "Format", &(self.fstype.as_str(), opts)).map(|_| ())
    }
}

fn call<B: serde::Serialize + zbus::zvariant::DynamicType>(path: &str, iface: &str, method: &str, body: &B) -> Result<zbus::message::Message, String> {
    let conn = zbus::blocking::Connection::system().map_err(|e| e.to_string())?;
    conn.call_method(Some(UDISKS), path, Some(iface), method, body).map_err(|e| match e {
        zbus::Error::MethodError(_, Some(msg), _) => msg,
        other => other.to_string(),
    })
}

/// Every udisks object with its properties.
pub fn fetch() -> Result<Objects, String> {
    let conn = zbus::blocking::Connection::system().map_err(|e| e.to_string())?;
    let om = zbus::blocking::fdo::ObjectManagerProxy::builder(&conn)
        .destination(UDISKS)
        .and_then(|b| b.path("/org/freedesktop/UDisks2"))
        .and_then(|b| b.build())
        .map_err(|e| e.to_string())?;
    let all = om.get_managed_objects().map_err(|e| e.to_string())?;
    let mut out = Objects::new();
    for (path, ifaces) in all {
        let entry = out.entry(path.to_string()).or_default();
        for (iface, props) in ifaces {
            let p: Props = props.iter().filter_map(|(k, v)| Some((k.to_string(), conv(v)?))).collect();
            entry.insert(iface.to_string(), p);
        }
    }
    Ok(out)
}

/// The format box.
pub struct Format {
    pub vol: usize,
    pub fs: usize,
    pub label: String,
    /// typing the device name to confirm; None while choosing
    pub confirm: Option<String>,
}

pub struct DiskTool {
    pub model: Model,
    pub sel: usize,
    pub format: Option<Format>,
    pub status: Option<(String, bool)>,
    /// work on a thread: its result, then the list is read again
    pending: Arc<Mutex<Option<Result<String, String>>>>,
    loading: Arc<Mutex<Option<Result<Model, String>>>>,
    pub busy: bool,
    hits: std::cell::RefCell<Vec<(CellRect, usize)>>,
}

impl DiskTool {
    pub fn open() -> Self {
        let mut t = DiskTool {
            model: Model::default(),
            sel: 0,
            format: None,
            status: Some((crate::i18n::t("reading disks…").into(), false)),
            pending: Arc::default(),
            loading: Arc::default(),
            busy: false,
            hits: Default::default(),
        };
        t.reload();
        t
    }

    fn reload(&mut self) {
        let slot = self.loading.clone();
        std::thread::spawn(move || {
            let r = fetch().map(|o| Model { missing: can_format(), ..model(&o) });
            *slot.lock().unwrap() = Some(r);
        });
    }

    fn work(&mut self, f: impl FnOnce() -> Result<String, String> + Send + 'static) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.status = Some((crate::i18n::t("working…").into(), false));
        let slot = self.pending.clone();
        std::thread::spawn(move || {
            let r = f();
            *slot.lock().unwrap() = Some(r);
        });
    }

    fn selected(&self) -> Option<Row> {
        rows(&self.model).get(self.sel).cloned()
    }

    fn selected_vol(&self) -> Option<Vol> {
        match self.selected()? {
            Row::Vol(j) => self.model.vols.get(j).cloned(),
            Row::Drive(i) => {
                // the drive row stands for its whole-disk block
                let d = &self.model.drives[i];
                self.model.vols.iter().find(|v| v.drive == d.path && v.number.is_none()).cloned()
            }
        }
    }

    fn selected_drive(&self) -> Option<Drive> {
        let path = match self.selected()? {
            Row::Drive(i) => return self.model.drives.get(i).cloned(),
            Row::Vol(j) => self.model.vols.get(j)?.drive.clone(),
        };
        self.model.drives.iter().find(|d| d.path == path).cloned()
    }

    fn mount_toggle(&mut self) {
        let Some(v) = self.selected_vol().filter(|v| v.filesystem) else {
            self.status = Some((crate::i18n::t("no filesystem to mount here").into(), true));
            return;
        };
        if let Some(m) = v.mounts.iter().find(|m| system_mount(m)) {
            self.status = Some((crate::i18n::tf("{} is part of the running system: not unmounting it", &[m]), true));
            return;
        }
        let path = v.path.clone();
        if v.mounts.is_empty() {
            self.work(move || {
                let opts: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
                let m = call(&path, FILESYSTEM, "Mount", &(opts,))?;
                let at: String = m.body().deserialize().map_err(|e| e.to_string())?;
                Ok(crate::i18n::tf("mounted at {}", &[&at]))
            });
        } else {
            self.work(move || {
                let opts: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
                call(&path, FILESYSTEM, "Unmount", &(opts,))?;
                Ok(crate::i18n::t("unmounted").into())
            });
        }
    }

    fn smart_update(&mut self) {
        let Some(d) = self.selected_drive() else { return };
        let Some(iface) = d.smart_iface else {
            self.status = Some((crate::i18n::t("this drive has no SMART data").into(), true));
            return;
        };
        self.work(move || {
            let opts: HashMap<&str, zbus::zvariant::Value> = HashMap::new();
            call(&d.path, iface, "SmartUpdate", &(opts,))?;
            Ok(crate::i18n::t("SMART data read again").into())
        });
    }

    fn format_key(&mut self, sym: Keysym, ch: Option<char>) {
        let Some(f) = self.format.as_mut() else { return };
        let Some(v) = self.model.vols.get(f.vol).cloned() else {
            self.format = None;
            return;
        };
        if let Some(typed) = f.confirm.as_mut() {
            match sym {
                Keysym::Escape => f.confirm = None,
                Keysym::BackSpace => {
                    typed.pop();
                }
                Keysym::Return | Keysym::KP_Enter => {
                    if !confirmed(typed, &v) {
                        self.status = Some((crate::i18n::tf("type {} to format it", &[v.name()]), true));
                        return;
                    }
                    let call = match format_call(&v, FS_TYPES[f.fs], f.label.trim()) {
                        Ok(c) => c,
                        Err(e) => {
                            self.status = Some((e, true));
                            return;
                        }
                    };
                    // checked again: something may have been mounted meanwhile
                    if let Some(why) = refuse_format(&self.model, &v) {
                        self.status = Some((why, true));
                        self.format = None;
                        return;
                    }
                    self.format = None;
                    let name = v.name().to_string();
                    self.work(move || {
                        call.send()?;
                        Ok(crate::i18n::tf("{} formatted as {}", &[&name, &call.fstype]))
                    });
                }
                _ => {
                    if let Some(c) = ch.filter(|c| !c.is_control()) {
                        typed.push(c);
                    }
                }
            }
            return;
        }
        match sym {
            Keysym::Escape => self.format = None,
            Keysym::Left => f.fs = (f.fs + FS_TYPES.len() - 1) % FS_TYPES.len(),
            Keysym::Right | Keysym::Tab => f.fs = (f.fs + 1) % FS_TYPES.len(),
            Keysym::BackSpace => {
                f.label.pop();
            }
            Keysym::Return | Keysym::KP_Enter => {
                if let Some(Some(util)) = self.model.missing.get(f.fs) {
                    self.status = Some((crate::i18n::tf("{} is not installed", &[util]), true));
                    return;
                }
                match format_call(&v, FS_TYPES[f.fs], f.label.trim()) {
                    Ok(_) => f.confirm = Some(String::new()),
                    Err(e) => self.status = Some((e, true)),
                }
            }
            _ => {
                if let Some(c) = ch.filter(|c| !c.is_control()) {
                    f.label.push(c);
                }
            }
        }
    }
}

impl crate::apps::App for DiskTool {
    fn key(&mut self, sym: Keysym, ch: Option<char>) -> bool {
        if self.format.is_some() {
            self.format_key(sym, ch);
            return true;
        }
        let n = rows(&self.model).len();
        match sym {
            Keysym::Escape | Keysym::q => return false,
            Keysym::Up | Keysym::k => self.sel = self.sel.saturating_sub(1),
            Keysym::Down | Keysym::j => self.sel = (self.sel + 1).min(n.saturating_sub(1)),
            Keysym::Home | Keysym::g => self.sel = 0,
            Keysym::End | Keysym::G => self.sel = n.saturating_sub(1),
            Keysym::Return | Keysym::KP_Enter | Keysym::m => self.mount_toggle(),
            Keysym::r => {
                self.status = Some((crate::i18n::t("reading disks…").into(), false));
                self.reload();
            }
            Keysym::s => self.smart_update(),
            Keysym::F => {
                let Some(v) = self.selected_vol() else { return true };
                if let Some(why) = refuse_format(&self.model, &v) {
                    self.status = Some((why, true));
                    return true;
                }
                let vol = self.model.vols.iter().position(|x| x.path == v.path).unwrap_or(0);
                let fs = FS_TYPES.iter().position(|f| *f == v.fs).unwrap_or(0);
                self.format = Some(Format { vol, fs, label: v.label.clone(), confirm: None });
                self.status = None;
            }
            _ => {}
        }
        true
    }

    fn click(&mut self, col: i32, row: i32) -> bool {
        let hits = self.hits.borrow().clone();
        if let Some((_, i)) = hits.iter().skip(1).find(|(r, _)| crate::apps::inside(r, col, row)) {
            self.sel = *i;
        }
        hits.first().is_some_and(|(r, _)| crate::apps::inside(r, col, row))
    }

    fn wheel(&mut self, down: bool) {
        let n = rows(&self.model).len();
        self.sel = if down { (self.sel + 1).min(n.saturating_sub(1)) } else { self.sel.saturating_sub(1) };
    }

    fn tick(&mut self) {
        let done = self.pending.lock().unwrap().take();
        if let Some(r) = done {
            self.busy = false;
            self.status = Some(match r {
                Ok(m) => (m, false),
                Err(e) => (e, true),
            });
            self.reload();
        }
        let loaded = self.loading.lock().unwrap().take();
        if let Some(r) = loaded {
            match r {
                Ok(m) => {
                    self.model = m;
                    self.sel = self.sel.min(rows(&self.model).len().saturating_sub(1));
                    if self.status.as_ref().is_some_and(|s| !s.1 && s.0 == crate::i18n::t("reading disks…")) {
                        self.status = None;
                    }
                }
                Err(e) => self.status = Some((crate::i18n::tf("udisks: {}", &[&e]), true)),
            }
        }
    }

    fn draw(&self, g: &mut Grid) {
        let w = (g.cols - 6).min(100);
        let h = (g.rows - 4).min(36);
        let Some(r) = crate::ui::open(g, w, h, 50, 14, "disks", crate::desktop::LINE) else { return };
        let (left, right) = (r.x + 3, r.x + r.w - 2);
        let list = rows(&self.model);
        let mut hits = self.hits.borrow_mut();
        hits.clear();
        hits.push((r, usize::MAX));
        // the list on top, the details of the selection below it
        let detail_h = 6;
        let list_rows = (r.h - detail_h - 5).max(1) as usize;
        let first = crate::ui::scroll(list.len(), list_rows, self.sel);
        let human = crate::files::human;
        for (i, row) in list.iter().enumerate().skip(first).take(list_rows) {
            let y = r.y + 1 + (i - first) as i32;
            hits.push((CellRect::new(r.x + 1, y, r.w - 2, 1), i));
            let (fg, bg) = crate::ui::row(g, r, y, i == self.sel);
            let sel = i == self.sel;
            let dim = if sel { BG } else { MID };
            match row {
                Row::Drive(d) => {
                    let d = &self.model.drives[*d];
                    let x = g.text(left, y, "▣ ", if sel { BG } else { ACCENT }, bg, right);
                    let x = g.text(x, y, if d.model.is_empty() { "drive" } else { &d.model }, fg, bg, right);
                    let x = g.text(x + 2, y, &human(d.size), dim, bg, right);
                    let x = if d.removable { g.text(x + 2, y, crate::i18n::t("removable"), dim, bg, right) } else { x };
                    if let Some(sm) = &d.smart {
                        let (txt, c) = if sm.ok { (crate::i18n::t("healthy"), ACCENT) } else { (crate::i18n::t("FAILING"), RED) };
                        g.text(x + 2, y, txt, if sel { BG } else { c }, bg, right);
                    }
                }
                Row::Vol(j) => {
                    let v = &self.model.vols[*j];
                    let indent = if v.drive.is_empty() { "" } else if v.number.is_some() { "    └ " } else { "  " };
                    let x = g.text(left, y, indent, dim, bg, right);
                    let x = g.text(x, y, v.name(), fg, bg, right);
                    let x = g.text(left + 24, y, &format!("{:>8}", human(v.size)), dim, bg, right).max(x);
                    let fs = if v.table { crate::i18n::t("partition table") } else if v.fs.is_empty() { crate::i18n::t("empty") } else { &v.fs };
                    let x = g.text(x + 2, y, fs, if sel { BG } else { SUBTLE }, bg, right);
                    let x = if v.label.is_empty() { x } else { g.text(x + 2, y, &format!("\"{}\"", v.label), fg, bg, right) };
                    if let Some(m) = v.mounts.first() {
                        g.text(x + 2, y, &format!("→ {m}"), if sel { BG } else { ACCENT }, bg, right);
                    } else if let Some(bk) = &v.backing {
                        g.text(x + 2, y, &format!("⟵ {bk}"), dim, bg, right);
                    }
                }
            }
        }
        if list.is_empty() {
            g.text(left, r.y + 1, crate::i18n::t("no disks (is udisks2 running?)"), MID, None, right);
        }
        // details
        let dy = r.y + r.h - detail_h - 3;
        crate::ui::rule(g, r, dy);
        if let Some(d) = self.selected_drive() {
            let mut line = format!("{}  {}", d.model, human(d.size));
            if !d.serial.is_empty() {
                line.push_str(&format!("  #{}", d.serial));
            }
            if !d.bus.is_empty() {
                line.push_str(&format!("  {}", d.bus));
            }
            g.text(left, dy + 1, &line, FG, None, right);
            match &d.smart {
                Some(sm) => {
                    let x = g.text(left, dy + 2, "SMART: ", MID, None, right);
                    let x = g.text(x, dy + 2, crate::i18n::t(if sm.ok { "healthy" } else { "FAILING" }), if sm.ok { ACCENT } else { RED }, None, right);
                    let mut more = Vec::new();
                    if let Some(t) = sm.temp_c {
                        more.push(format!("{t:.0}°C"));
                    }
                    if let Some(hh) = sm.hours {
                        more.push(crate::i18n::tf("{} hours on", &[&hh.to_string()]));
                    }
                    if !sm.note.is_empty() {
                        more.push(sm.note.clone());
                    }
                    g.text(x + 2, dy + 2, &more.join("  "), FG, None, right);
                }
                None => {
                    g.text(left, dy + 2, crate::i18n::t("SMART: not available"), MID, None, right);
                }
            }
        }
        if let Some(v) = self.selected_vol() {
            let mut line = format!("{}  {}", v.device, human(v.size));
            if v.system {
                line.push_str(&format!("  {}", crate::i18n::t("system")));
            }
            if v.read_only {
                line.push_str(&format!("  {}", crate::i18n::t("read-only")));
            }
            g.text(left, dy + 3, &line, MID, None, right);
            if !v.mounts.is_empty() {
                g.text(left, dy + 4, &crate::i18n::tf("mounted at {}", &[&v.mounts.join(", ")]), MID, None, right);
            }
        }
        // status
        let sy = r.y + r.h - 2;
        crate::ui::rule(g, r, sy - 1);
        if let Some((msg, err)) = &self.status {
            g.text(left, sy, msg, if *err { RED } else { MID }, None, right);
        }
        crate::ui::hint(g, r, "enter mount/unmount  s SMART  F format  r refresh  esc close");
        drop(hits);
        if let Some(f) = &self.format {
            self.draw_format(g, f);
        }
    }
}

impl DiskTool {
    fn draw_format(&self, g: &mut Grid, f: &Format) {
        let Some(v) = self.model.vols.get(f.vol) else { return };
        let r = crate::ui::centered(g, 60, 11);
        g.fill(r, ' ', FG, BG);
        g.frame(r, Line::Single, RED);
        g.text(r.x + 2, r.y, &format!(" {} ", crate::i18n::tf("format {}", &[v.name()])), RED, None, r.x + r.w - 2);
        let (left, right) = (r.x + 3, r.x + r.w - 2);
        g.text(left, r.y + 1, &crate::i18n::tf("everything on {} ({}) will be erased", &[&v.device, &crate::files::human(v.size)]), ORANGE, None, right);
        let x = g.text(left, r.y + 3, crate::i18n::t("filesystem: "), MID, None, right);
        let mut x = x;
        for (i, t) in FS_TYPES.iter().enumerate() {
            let on = i == f.fs;
            let can = !matches!(self.model.missing.get(i), Some(Some(_)));
            x = g.text(x, r.y + 3, &format!(" {t} "), if on { BG } else if can { FG } else { MID }, on.then_some(if can { ACCENT } else { MID }), right) + 1;
        }
        if let Some(Some(util)) = self.model.missing.get(f.fs) {
            g.text(left, r.y + 5, &crate::i18n::tf("{} is not installed", &[util]), RED, None, right);
        }
        let x = g.text(left, r.y + 4, crate::i18n::t("label: "), MID, None, right);
        let x = g.text(x, r.y + 4, &f.label, FG, None, right);
        if f.confirm.is_none() {
            g.put_bg(x, r.y + 4, ' ', BG, ACCENT);
            crate::ui::hint(g, r, "left/right filesystem  type a label  enter next  esc cancel");
        }
        if let Some(typed) = &f.confirm {
            g.text(left, r.y + 6, &crate::i18n::tf("type {} and press enter to format:", &[v.name()]), RED, None, right);
            let x = g.text(left, r.y + 7, "> ", RED, None, right);
            let x = g.text(x, r.y + 7, typed, FG, None, right);
            g.put_bg(x, r.y + 7, ' ', BG, RED);
            crate::ui::hint(g, r, "enter format  esc back");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(kv: &[(&str, P)]) -> Props {
        kv.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    fn bytes(s: &str) -> P {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        P::Bytes(b)
    }

    fn sample() -> Objects {
        let mut o = Objects::new();
        let drive = "/org/freedesktop/UDisks2/drives/USB_STICK";
        o.insert(drive.into(), HashMap::from([
            (DRIVE.to_string(), props(&[("Vendor", P::S("Acme".into())), ("Model", P::S("Stick".into())), ("Size", P::U(8_000_000_000)), ("Removable", P::B(true)), ("ConnectionBus", P::S("usb".into()))])),
            (ATA.to_string(), props(&[("SmartSupported", P::B(true)), ("SmartFailing", P::B(false)), ("SmartTemperature", P::F(303.15)), ("SmartPowerOnSeconds", P::U(7200)), ("SmartSelftestStatus", P::S("success".into()))])),
        ]));
        let disk = "/org/freedesktop/UDisks2/block_devices/sdb";
        o.insert(disk.into(), HashMap::from([
            (BLOCK.to_string(), props(&[("Device", bytes("/dev/sdb")), ("Size", P::U(8_000_000_000)), ("Drive", P::S(drive.into()))])),
            (TABLE.to_string(), Props::new()),
        ]));
        o.insert("/org/freedesktop/UDisks2/block_devices/sdb1".into(), HashMap::from([
            (BLOCK.to_string(), props(&[("Device", bytes("/dev/sdb1")), ("Size", P::U(4_000_000_000)), ("Drive", P::S(drive.into())), ("IdType", P::S("vfat".into())), ("IdLabel", P::S("STICK".into()))])),
            (PARTITION.to_string(), props(&[("Number", P::U(1)), ("Table", P::S(disk.into()))])),
            (FILESYSTEM.to_string(), props(&[("MountPoints", P::BytesList(vec![b"/run/media/u/STICK\0".to_vec()]))])),
        ]));
        o.insert("/org/freedesktop/UDisks2/block_devices/sdb2".into(), HashMap::from([
            (BLOCK.to_string(), props(&[("Device", bytes("/dev/sdb2")), ("Size", P::U(4_000_000_000)), ("Drive", P::S(drive.into())), ("IdType", P::S("ext4".into()))])),
            (PARTITION.to_string(), props(&[("Number", P::U(2)), ("Table", P::S(disk.into()))])),
            (FILESYSTEM.to_string(), props(&[("MountPoints", P::BytesList(vec![]))])),
        ]));
        o.insert("/org/freedesktop/UDisks2/block_devices/loop0".into(), HashMap::from([
            (BLOCK.to_string(), props(&[("Device", bytes("/dev/loop0")), ("Size", P::U(1 << 20)), ("Drive", P::S("/".into()))])),
            (LOOP.to_string(), props(&[("BackingFile", bytes("/home/u/disk.img"))])),
        ]));
        o.insert("/org/freedesktop/UDisks2/block_devices/zram0".into(), HashMap::from([(BLOCK.to_string(), props(&[("Device", bytes("/dev/zram0")), ("Drive", P::S("/".into()))]))]));
        o
    }

    #[test]
    fn builds_drives_and_volumes() {
        let m = model(&sample());
        assert_eq!(m.drives.len(), 1);
        let d = &m.drives[0];
        assert_eq!(d.model, "Acme Stick");
        assert!(d.removable);
        let sm = d.smart.as_ref().unwrap();
        assert!(sm.ok);
        assert!((sm.temp_c.unwrap() - 30.0).abs() < 0.01);
        assert_eq!(sm.hours, Some(2));
        let names: Vec<&str> = m.vols.iter().map(|v| v.name()).collect();
        assert_eq!(names, vec!["loop0", "sdb", "sdb1", "sdb2", "zram0"]);
        let sdb1 = &m.vols[2];
        assert_eq!(sdb1.mounts, vec!["/run/media/u/STICK"]);
        assert_eq!(sdb1.parent.as_deref(), Some("/org/freedesktop/UDisks2/block_devices/sdb"));
        assert_eq!(m.vols[0].backing.as_deref(), Some("/home/u/disk.img"));
        // rows: the drive, its disk and partitions, then the loop device (no zram)
        let r = rows(&m);
        assert_eq!(r, vec![Row::Drive(0), Row::Vol(1), Row::Vol(2), Row::Vol(3), Row::Vol(0)]);
    }

    #[test]
    fn nvme_warnings_are_failing() {
        let mut o = Objects::new();
        o.insert("/d".into(), HashMap::from([
            (DRIVE.to_string(), props(&[("Model", P::S("NVMe".into()))])),
            (NVME.to_string(), props(&[("SmartCriticalWarning", P::Strs(vec!["spare".into()])), ("SmartTemperature", P::U(313)), ("SmartPowerOnHours", P::U(10))])),
        ]));
        let m = model(&o);
        let sm = m.drives[0].smart.as_ref().unwrap();
        assert!(!sm.ok);
        assert_eq!(sm.note, "spare");
        assert_eq!(sm.hours, Some(10));
        assert_eq!(m.drives[0].smart_iface, Some(NVME));
    }

    #[test]
    fn format_is_refused_while_mounted() {
        let m = model(&sample());
        let by = |n: &str| m.vols.iter().find(|v| v.name() == n).unwrap().clone();
        assert!(refuse_format(&m, &by("sdb1")).is_some(), "mounted partition");
        assert!(refuse_format(&m, &by("sdb")).is_some(), "whole disk with a mounted partition");
        assert!(refuse_format(&m, &by("sdb2")).is_none());
        let mut ro = by("sdb2");
        ro.read_only = true;
        assert!(refuse_format(&m, &ro).is_some());
    }

    #[test]
    fn system_mounts_stay() {
        assert!(system_mount("/") && system_mount("/boot") && system_mount("/var/lib/x"));
        assert!(!system_mount("/run/media/u/STICK") && !system_mount("/mnt/data"));
    }

    #[test]
    fn typed_confirmation_must_match() {
        let m = model(&sample());
        let v = m.vols.iter().find(|v| v.name() == "sdb2").unwrap();
        assert!(confirmed("sdb2", v));
        assert!(confirmed(" /dev/sdb2 ", v));
        assert!(!confirmed("sdb", v));
        assert!(!confirmed("sdb1", v));
        assert!(!confirmed("", v));
        assert!(!confirmed("y", v));
    }

    #[test]
    fn format_call_is_built_without_sending() {
        let m = model(&sample());
        let v = m.vols.iter().find(|v| v.name() == "sdb2").unwrap();
        let c = format_call(v, "vfat", "photos").unwrap();
        assert_eq!(c.path, "/org/freedesktop/UDisks2/block_devices/sdb2");
        assert_eq!(c.fstype, "vfat");
        assert_eq!(c.options(), vec![("label", P::S("PHOTOS".into())), ("update-partition-type", P::B(true))]);
        assert!(format_call(v, "vfat", "much-too-long-label").is_err());
        assert!(format_call(v, "zfs", "").is_err());
        // a loop device (no partition): no partition type, no label
        let lp = m.vols.iter().find(|v| v.name() == "loop0").unwrap();
        assert_eq!(format_call(lp, "ext4", "").unwrap().options(), vec![]);
    }

    /// Formats a real loop device, end to end. Run by hand only:
    /// `udisksctl loop-setup -f /some/scratch/file.img`, then
    /// `NANDE_LOOP_TEST=/dev/loopN cargo test -p nande loop_format -- --ignored`.
    /// It refuses anything but a loop device backed by a file we set up.
    #[test]
    #[ignore]
    fn loop_format() {
        let Ok(dev) = std::env::var("NANDE_LOOP_TEST") else { return };
        let m = model(&fetch().unwrap());
        let v = m.vols.iter().find(|v| v.device == dev).expect("the loop device is known to udisks").clone();
        let backing = v.backing.clone().expect("a loop device");
        assert!(v.name().starts_with("loop") && v.drive.is_empty() && std::path::Path::new(&backing).is_file(), "{v:?}");
        assert!(refuse_format(&m, &v).is_none());
        let mut c = format_call(&v, "ext4", "nantest").unwrap();
        c.interactive = false;
        c.send().unwrap();
        let after = model(&fetch().unwrap());
        let v = after.vols.iter().find(|x| x.device == dev).unwrap();
        assert_eq!((v.fs.as_str(), v.label.as_str()), ("ext4", "nantest"));
    }

    #[test]
    fn converts_dbus_values() {
        use zbus::zvariant::Value;
        assert_eq!(conv(&Value::from(true)), Some(P::B(true)));
        assert_eq!(conv(&Value::from(7u32)), Some(P::U(7)));
        assert_eq!(conv(&Value::from(vec![b'/', b'x', 0u8])), Some(P::Bytes(vec![b'/', b'x', 0])));
        assert_eq!(conv(&Value::from(vec!["a", "b"])), Some(P::Strs(vec!["a".into(), "b".into()])));
        assert_eq!(cstr(b"/dev/sda\0junk"), "/dev/sda");
    }
}
