//! Screen recording with wf-recorder (it reads the screen through our
//! wlr-screencopy). ctrl+Print starts and stops; the bar shows "rec 0:12"
//! while it runs, a click there stops it too. Desktop audio goes in; video
//! is x264 (our screencopy hands out shm buffers, so no VA-API path).

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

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

fn start(output: &str) -> std::io::Result<(Child, PathBuf)> {
    let dir = videos_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(chrono::Local::now().format("Recording_%Y-%m-%d_%H-%M-%S.mp4").to_string());
    let mut cmd = Command::new("wf-recorder");
    cmd.args(["-y", "-o", output, "--audio=@DEFAULT_MONITOR@", "-c", "libx264", "-p", "preset=veryfast", "-p", "crf=23", "-f"]).arg(&path);
    let child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    Ok((child, path))
}

impl Nan {
    pub fn toggle_recording(&mut self) {
        match self.recording.take() {
            Some(r) => self.stop_recording(r),
            None => {
                let Some(screen) = self.screens.get(self.active) else { return };
                let output = screen.output.name();
                match start(&output) {
                    Ok((child, path)) => {
                        tracing::info!("recording {} to {}", output, path.display());
                        self.recording = Some(Recording { child, path, started: Instant::now() });
                        self.osd_text("recording   ctrl+print stops");
                    }
                    Err(e) => self.toast("screen recording", &format!("wf-recorder: {e}\ninstall it: pacman -S wf-recorder"), true),
                }
            }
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
