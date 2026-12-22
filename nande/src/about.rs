//! The about page's slower facts (graphics through lspci, the OS, the
//! machine) read once on a thread, and the system report it copies for
//! bug reports.

use std::sync::OnceLock;

#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// PRETTY_NAME from os-release
    pub os: String,
    /// vendor and model from DMI
    pub machine: String,
    pub gpus: Vec<String>,
}

static FACTS: OnceLock<Facts> = OnceLock::new();

/// Start reading the facts (once); `get` is None until they are in.
pub fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            let _ = FACTS.set(read());
        });
    });
}

pub fn get() -> Option<&'static Facts> {
    FACTS.get()
}

fn read() -> Facts {
    let os = std::fs::read_to_string("/etc/os-release").or_else(|_| std::fs::read_to_string("/usr/lib/os-release")).unwrap_or_default();
    let dmi = |f: &str| std::fs::read_to_string(format!("/sys/class/dmi/id/{f}")).unwrap_or_default().trim().to_string();
    let lspci = std::process::Command::new("lspci").arg("-mm").stdin(std::process::Stdio::null()).output();
    let gpus = match lspci {
        Ok(o) if o.status.success() => gpus(&String::from_utf8_lossy(&o.stdout)),
        _ => drm_gpus(),
    };
    Facts { os: os_name(&os), machine: format!("{} {}", dmi("sys_vendor"), dmi("product_name")).trim().to_string(), gpus }
}

/// PRETTY_NAME (or NAME) from an os-release file.
pub fn os_name(text: &str) -> String {
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=').map(|v| v.trim_matches('"').to_string()));
    get("PRETTY_NAME").or_else(|| get("NAME")).unwrap_or_else(|| "Linux".into())
}

/// Display controllers from `lspci -mm`: "Intel TigerLake-LP GT2 [Iris Xe Graphics]".
pub fn gpus(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('"').collect();
            // 0 slot, 1 class, 3 vendor, 5 device
            let class = f.get(1)?;
            let gpu = class.contains("VGA") || class.contains("3D") || class.contains("Display");
            // "Intel Corporation" says no more than "Intel"
            let vendor = f.get(3)?.replace(" Corporation", "").replace(", Inc.", "").replace(" Inc.", "");
            gpu.then(|| Some(format!("{vendor} {}", f.get(5)?))).flatten()
        })
        .collect()
}

/// Without lspci: the kernel drivers of the DRM cards.
fn drm_gpus() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().strip_prefix("card").is_some_and(|n| n.chars().all(|c| c.is_ascii_digit())))
        .filter_map(|e| std::fs::read_link(e.path().join("device/driver")).ok()?.file_name().map(|d| d.to_string_lossy().into_owned()))
        .collect();
    v.sort();
    v.dedup();
    v
}

/// smithay's version, from the workspace's Cargo.lock at build time.
pub fn smithay_version() -> &'static str {
    lock_version(include_str!("../../Cargo.lock"), "smithay").unwrap_or("?")
}

pub fn lock_version<'a>(lock: &'a str, name: &str) -> Option<&'a str> {
    let want = format!("name = \"{name}\"");
    let mut lines = lock.lines();
    while let Some(l) = lines.next() {
        if l == want {
            return lines.next()?.strip_prefix("version = \"")?.strip_suffix('"');
        }
    }
    None
}

/// "Wayland, own session (tty)" or "Wayland, nested in another session".
pub fn session() -> String {
    let nested = crate::NESTED.load(std::sync::atomic::Ordering::Relaxed);
    let how = if nested { crate::i18n::t("nested in another session") } else { crate::i18n::t("own session (tty)") };
    format!("Wayland, {how}")
}

/// The report: plain text, one fact a line, `extra` (screens) at the end.
pub fn report(st: &crate::stats::Stats, cpu: &str, extra: &[String]) -> String {
    let f = get().cloned().unwrap_or_default();
    let mut lines = vec![
        format!("NaNDE {} (smithay {})", env!("CARGO_PKG_VERSION"), smithay_version()),
        format!("OS: {}", f.os),
        format!("Kernel: {}", st.kernel),
        format!("Session: {}", session()),
        format!("Machine: {}", f.machine),
        format!("CPU: {cpu}"),
        format!("Memory: {} of {}", crate::stats::human(st.mem_used), crate::stats::human(st.mem_total)),
        format!("Disk (/): {} of {}", crate::stats::human(st.disk_used), crate::stats::human(st.disk_total)),
    ];
    lines.extend(f.gpus.iter().map(|g| format!("GPU: {g}")));
    lines.extend(extra.iter().map(|e| format!("Screen: {e}")));
    lines.push(format!("Uptime: {}", crate::stats::uptime(st.uptime_s)));
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_versions_and_names() {
        assert_eq!(smithay_version(), "0.7.1");
        assert_eq!(os_name("NAME=\"Arch Linux\"\nPRETTY_NAME=\"Arch Linux\"\nID=arch\n"), "Arch Linux");
        assert_eq!(os_name("NAME=Debian\n"), "Debian");
        let l = "00:02.0 \"VGA compatible controller\" \"Intel Corporation\" \"TigerLake-LP GT2 [Iris Xe Graphics]\" -r01 -p00 \"ASUSTeK\" \"Device\"\n00:14.0 \"USB controller\" \"Intel\" \"x\"\n01:00.0 \"3D controller\" \"NVIDIA Corporation\" \"GA107M\"\n";
        assert_eq!(gpus(l), ["Intel TigerLake-LP GT2 [Iris Xe Graphics]", "NVIDIA GA107M"]);
    }

    #[test]
    fn report_has_the_basics() {
        let st = crate::stats::Stats::new();
        let r = report(&st, "Some CPU", &["eDP-1 1920x1080@60 scale 1".into()]);
        assert!(r.starts_with("NaNDE ") && r.contains("CPU: Some CPU\n") && r.contains("Screen: eDP-1 1920x1080@60 scale 1\n"), "{r}");
    }
}
