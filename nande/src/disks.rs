//! Removable disks: when udisks reports a new filesystem that is meant to be
//! mounted automatically (a USB stick, an SD card), mount it and say where.

use std::collections::HashMap;

use smithay::reexports::calloop::channel::Sender;
use zbus::zvariant::Value;

pub enum Event {
    Mounted { label: String, path: String, size: u64 },
    Failed { label: String, error: String },
    Removed { label: String },
}

const UDISKS: &str = "org.freedesktop.UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";

type Props = HashMap<String, zbus::zvariant::OwnedValue>;

fn as_bool(p: &Props, k: &str) -> bool {
    p.get(k).and_then(|v| bool::try_from(v).ok()).unwrap_or(false)
}

fn as_u64(p: &Props, k: &str) -> u64 {
    p.get(k).and_then(|v| u64::try_from(v).ok()).unwrap_or(0)
}

fn as_string(p: &Props, k: &str) -> String {
    p.get(k).and_then(|v| <&str>::try_from(v).ok().map(String::from)).unwrap_or_default()
}

pub fn start(tx: Sender<Event>) {
    std::thread::spawn(move || {
        if let Err(e) = run(&tx) {
            tracing::warn!("udisks: {e}");
        }
    });
}

fn run(tx: &Sender<Event>) -> zbus::Result<()> {
    let conn = zbus::blocking::Connection::system()?;
    let om = zbus::blocking::fdo::ObjectManagerProxy::builder(&conn)
        .destination(UDISKS)?
        .path("/org/freedesktop/UDisks2")?
        .build()?;
    let removed = om.receive_interfaces_removed()?;
    let added = om.receive_interfaces_added()?;
    let tx2 = tx.clone();
    // labels of what we mounted, by object path, to say which one went away
    let ours_removed = std::sync::Arc::new(std::sync::Mutex::new(HashMap::<String, String>::new()));
    let watch = ours_removed.clone();
    std::thread::spawn(move || {
        for sig in removed {
            let Ok(args) = sig.args() else { continue };
            let path = args.object_path().to_string();
            if args.interfaces().iter().any(|i| i.as_str() == FILESYSTEM) {
                if let Some(label) = watch.lock().unwrap().remove(&path) {
                    let _ = tx2.send(Event::Removed { label });
                }
            }
        }
    });
    for sig in added {
        let Ok(args) = sig.args() else { continue };
        let path = args.object_path().to_string();
        // the filesystem shows up once udev has probed the block device,
        // often in a signal of its own: read the block's properties then
        if !args.interfaces_and_properties().keys().any(|k| k.as_str() == FILESYSTEM) {
            continue;
        }
        let block: Props = match zbus::blocking::fdo::PropertiesProxy::builder(&conn)
            .destination(UDISKS)
            .and_then(|b| b.path(path.as_str()))
            .and_then(|b| b.build())
            .and_then(|p| p.get_all(zbus::names::InterfaceName::from_static_str_unchecked(BLOCK)).map_err(Into::into))
        {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("udisks {path}: {e}");
                continue;
            }
        };
        // HintAuto: udisks thinks this should be mounted on its own (removable media).
        // NANDE_DISKS=all takes loop devices too (for testing)
        let all = std::env::var("NANDE_DISKS").as_deref() == Ok("all");
        if !all && (!as_bool(&block, "HintAuto") || as_bool(&block, "HintIgnore") || as_bool(&block, "HintSystem")) {
            continue;
        }
        let label = {
            let l = as_string(&block, "IdLabel");
            if l.is_empty() {
                let fs = as_string(&block, "IdType");
                format!("{} disk", if fs.is_empty() { "removable".into() } else { fs })
            } else {
                l
            }
        };
        let size = as_u64(&block, "Size");
        let opts: HashMap<&str, Value> = HashMap::new();
        let reply = conn.call_method(Some(UDISKS), path.as_str(), Some(FILESYSTEM), "Mount", &(opts,));
        let event = match reply.and_then(|m| m.body().deserialize::<String>()) {
            Ok(mount) => {
                ours_removed.lock().unwrap().insert(path, label.clone());
                Event::Mounted { label, path: mount, size }
            }
            Err(e) => Event::Failed { label, error: e.to_string() },
        };
        let _ = tx.send(event);
    }
    Ok(())
}

/// Folders under /run/media/$USER: mounted removable disks, for the file manager.
pub fn mounted() -> Vec<(String, std::path::PathBuf)> {
    let user = std::env::var("USER").unwrap_or_default();
    let base = std::path::Path::new("/run/media").join(user);
    let mut v: Vec<_> = std::fs::read_dir(base)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    v.sort();
    v
}

/// Unmount a disk mounted at `dir` and power its drive off, so it can be pulled out.
pub fn eject(dir: &std::path::Path) -> Result<String, String> {
    let mounts = std::fs::read_to_string("/proc/mounts").map_err(|e| e.to_string())?;
    let want = dir.to_string_lossy().replace(' ', "\\040");
    let dev = mounts
        .lines()
        .find_map(|l| {
            let mut f = l.split(' ');
            let dev = f.next()?;
            (f.next()? == want).then(|| dev.to_string())
        })
        .ok_or_else(|| format!("{} is not mounted", dir.display()))?;
    let run = |args: &[&str]| -> Result<(), String> {
        let out = std::process::Command::new("udisksctl").args(args).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    };
    run(&["unmount", "--no-user-interaction", "-b", &dev])?;
    // power-off wants the whole drive; it fails harmlessly for some readers
    let _ = run(&["power-off", "--no-user-interaction", "-b", &dev]);
    Ok(format!("{} can be removed", dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
}
