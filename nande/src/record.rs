//! Screen recording with wf-recorder (it reads the screen through our
//! wlr-screencopy). ctrl+Print opens a small menu: whole screen, a dragged
//! region or the focused window, and the sound (desktop, microphone, none).
//! The bar shows "rec 0:12" while it runs; ctrl+Print or a click there
//! stops it. Video is x264 (our screencopy hands out shm buffers, so no
//! VA-API path).

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use smithay::utils::{Physical, Rectangle};

use crate::state::Nan;

pub struct Recording {
    child: Child,
    pub path: PathBuf,
    pub started: Instant,
}

fn videos_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()));
    let from_user_dirs = std::fs::read_to_string(home.join(".config/user-dirs.dirs")).ok().and_then(|s| {
        s.lines()
            .find_map(|l| l.strip_prefix("XDG_VIDEOS_DIR="))
            .map(|v| v.trim_matches('"').replace("$HOME", &home.to_string_lossy()))
    });
    from_user_dirs.map(PathBuf::from).unwrap_or_else(|| home.join("Videos")).join("Recordings")
}

/// The menu's rows, after which comes the sound row.
pub const MENU: [&str; 3] = ["whole screen", "region (drag)", "focused window"];
pub const AUDIO: [&str; 3] = ["desktop", "mic", "off"];

/// wf-recorder's arguments: the output, or a region as "x,y wxh" in layout
/// coordinates, and the sound source.
pub fn args(output: &str, geometry: Option<(i32, i32, i32, i32)>, audio: &str, path: &std::path::Path) -> Vec<String> {
    let mut a = vec!["-y".to_string()];
    match geometry {
        Some((x, y, w, h)) => a.extend(["-g".into(), format!("{x},{y} {w}x{h}")]),
        None => a.extend(["-o".into(), output.to_string()]),
    }
    match audio {
        "off" => {}
        "mic" => a.push("--audio=@DEFAULT_SOURCE@".into()),
        _ => a.push("--audio=@DEFAULT_MONITOR@".into()),
    }
    a.extend(["-c", "libx264", "-p", "preset=veryfast", "-p", "crf=23", "-f"].map(String::from));
    a.push(path.to_string_lossy().into_owned());
    a
}

fn start(output: &str, geometry: Option<(i32, i32, i32, i32)>, audio: &str) -> std::io::Result<(Child, PathBuf)> {
    let dir = videos_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(chrono::Local::now().format("Recording_%Y-%m-%d_%H-%M-%S.mp4").to_string());
    let mut cmd = Command::new("wf-recorder");
    cmd.args(args(output, geometry, audio, &path));
    let child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    Ok((child, path))
}

impl Nan {
    /// ctrl+Print: stop a recording, or ask what to record.
    pub fn toggle_recording(&mut self) {
        match self.recording.take() {
            Some(r) => self.stop_recording(r),
            None => self.record_menu = if self.record_menu.is_some() { None } else { Some(0) },
        }
    }

    pub fn record_audio(&self) -> &str {
        let a = self.config.general.record_audio.as_deref().unwrap_or("desktop");
        if AUDIO.contains(&a) { a } else { "desktop" }
    }

    /// A key in the record menu.
    pub fn record_menu_key(&mut self, sym: smithay::input::keyboard::Keysym, ch: Option<char>) {
        use smithay::input::keyboard::Keysym as K;
        let Some(sel) = self.record_menu else { return };
        let n = MENU.len() + 1;
        let pick = match (sym, ch) {
            (K::Escape, _) | (_, Some('q')) => {
                self.record_menu = None;
                return;
            }
            (K::Up, _) | (_, Some('k')) => {
                self.record_menu = Some((sel + n - 1) % n);
                return;
            }
            (K::Down | K::Tab, _) | (_, Some('j')) => {
                self.record_menu = Some((sel + 1) % n);
                return;
            }
            (_, Some(c @ '1'..='3')) => c as usize - '1' as usize,
            (_, Some('a')) => MENU.len(),
            (K::Return | K::KP_Enter | K::space, _) => sel,
            _ => return,
        };
        if pick == MENU.len() {
            // the sound row: next source, remembered in config.toml
            let i = AUDIO.iter().position(|a| *a == self.record_audio()).unwrap_or(0);
            let next = AUDIO[(i + 1) % AUDIO.len()];
            self.config.general.record_audio = Some(next.into());
            if let Err(e) = crate::settings::set_value("general.record_audio", next) {
                tracing::warn!("record_audio: {e}");
            }
            self.record_menu = Some(MENU.len());
            return;
        }
        self.record_menu = None;
        let si = self.active;
        match pick {
            1 => self.shot_select = Some(crate::shot::Select { screen: si, start: None, record: true }),
            2 => {
                let area = self.screens.get(si).and_then(|s| {
                    let a = s.tiles.iter().find(|t| t.focused)?.area;
                    Some(Rectangle::<i32, Physical>::new((a.loc.x - s.origin.x, a.loc.y - s.origin.y).into(), (a.size.w, a.size.h).into()))
                });
                self.record_area(si, area);
            }
            _ => self.record_area(si, None),
        }
    }

    /// Start recording screen `si`: all of it, or `region` (screen-local).
    pub fn record_area(&mut self, si: usize, region: Option<Rectangle<i32, Physical>>) {
        let Some(screen) = self.screens.get(si) else { return };
        let output = screen.output.name();
        let geometry = region.filter(|r| r.size.w >= 2 && r.size.h >= 2).map(|r| {
            // wf-recorder wants even sizes for x264
            (screen.origin.x + r.loc.x, screen.origin.y + r.loc.y, r.size.w & !1, r.size.h & !1)
        });
        let audio = self.record_audio().to_string();
        match start(&output, geometry, &audio) {
            Ok((child, path)) => {
                tracing::info!("recording {output} {geometry:?} to {}", path.display());
                self.recording = Some(Recording { child, path, started: Instant::now() });
                self.osd_text("recording   ctrl+print stops");
            }
            Err(e) => self.toast("screen recording", &format!("wf-recorder: {e}\ninstall it: pacman -S wf-recorder"), true),
        }
    }

    fn stop_recording(&mut self, mut r: Recording) {
        // SIGINT lets wf-recorder finish the file
        // SAFETY: kill(2) on our own child, not yet waited on, so the pid cannot be reused
        unsafe {
            libc_kill(r.child.id() as i32, 2);
        }
        let path = r.path.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(Some(_)) = r.child.try_wait() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = r.child.kill();
            let _ = r.child.wait();
        });
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let p = path.to_string_lossy().into_owned();
        self.toast_with(
            "recording saved",
            &format!("{name}\n{}", path.parent().map(|p| p.display().to_string()).unwrap_or_default()),
            false,
            vec![(format!("open:{p}"), "play".into()), (format!("files:{p}"), "show in files".into())],
        );
    }

    /// Called every second: notice a recorder that died.
    pub fn recording_tick(&mut self) {
        let Some(r) = self.recording.as_mut() else { return };
        let Ok(Some(status)) = r.child.try_wait() else { return };
        let r = self.recording.take().unwrap();
        if r.started.elapsed() < Duration::from_secs(3) {
            let _ = std::fs::remove_file(&r.path);
        }
        self.toast("screen recording stopped", &format!("wf-recorder exited ({status})"), true);
    }

    /// "rec 1:23" for the bar.
    pub fn recording_label(&self) -> Option<String> {
        let s = self.recording.as_ref()?.started.elapsed().as_secs();
        Some(format!("rec {}:{:02}", s / 60, s % 60))
    }
}

extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorder_arguments() {
        let p = std::path::Path::new("/v/a.mp4");
        let a = args("eDP-1", None, "desktop", p);
        assert_eq!(a[..3], ["-y", "-o", "eDP-1"]);
        assert!(a.contains(&"--audio=@DEFAULT_MONITOR@".to_string()));
        let a = args("eDP-1", Some((10, 20, 300, 200)), "off", p);
        assert_eq!(a[1..3], ["-g", "10,20 300x200"]);
        assert!(!a.iter().any(|x| x.starts_with("--audio")));
        assert!(args("x", None, "mic", p).contains(&"--audio=@DEFAULT_SOURCE@".to_string()));
        assert_eq!(a.last().unwrap(), "/v/a.mp4");
    }
}
