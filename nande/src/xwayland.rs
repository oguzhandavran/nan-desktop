//! X11 apps via xwayland-satellite: it runs Xwayland rootless and presents
//! every X11 window to us as an ordinary xdg-toplevel.

use std::{
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

/// Start the satellite on a free display number and keep it alive.
/// Returns the DISPLAY value for children, or None if unavailable.
pub fn start() -> Option<String> {
    let found = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join("xwayland-satellite").is_file()))
        .unwrap_or(false);
    if !found {
        tracing::warn!("xwayland-satellite not found: X11 apps disabled");
        return None;
    }
    let n = (0..64).find(|n| {
        !Path::new(&format!("/tmp/.X11-unix/X{n}")).exists() && !Path::new(&format!("/tmp/.X{n}-lock")).exists()
    })?;
    let disp = format!(":{n}");
    let d = disp.clone();
    std::thread::spawn(move || {
        let mut quick_exits = 0;
        loop {
            let started = Instant::now();
            match Command::new("xwayland-satellite").arg(&d).status() {
                Ok(status) => tracing::warn!("xwayland-satellite exited: {status}"),
                Err(e) => {
                    tracing::error!("xwayland-satellite: {e}");
                    return;
                }
            }
            if started.elapsed() < Duration::from_secs(10) {
                quick_exits += 1;
                if quick_exits >= 3 {
                    tracing::error!("xwayland-satellite keeps crashing, giving up");
                    return;
                }
            } else {
                quick_exits = 0;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    tracing::info!("X11 via xwayland-satellite on {}", disp);
    Some(disp)
}
