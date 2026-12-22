//! Accessibility: large text (a bigger console font through setfont) and
//! screen reader detection (speakup, which espeakup voices).
//!
//! High contrast is only colors: see Theme::high_contrast.

use std::path::Path;
use std::process::{Command, Stdio};

const FONT_DIR: &str = "/usr/share/kbd/consolefonts";

/// Big console fonts, best first: Terminus (terminus-font) at 32 and 28
/// pixels, then the 32 pixel fonts kbd itself ships.
const LARGE_FONTS: &[&str] = &["ter-v32b", "ter-132b", "ter-v28b", "ter-128b", "latarcyrheb-sun32", "solar24x32"];

/// Is there a console font with this name (any of kbd's extensions)?
fn font_exists(dir: &Path, name: &str) -> bool {
    ["", ".psf", ".psfu", ".psf.gz", ".psfu.gz", ".gz"].iter().any(|ext| dir.join(format!("{name}{ext}")).is_file())
}

/// The font for large text: the configured one, or the first big font found.
pub fn large_font(configured: Option<&str>) -> Option<String> {
    pick_large_font(Path::new(FONT_DIR), configured)
}

fn pick_large_font(dir: &Path, configured: Option<&str>) -> Option<String> {
    if let Some(c) = configured.filter(|c| !c.is_empty()) {
        return Some(c.to_string());
    }
    LARGE_FONTS.iter().find(|f| font_exists(dir, f)).map(|f| f.to_string())
}

/// FONT= from /etc/vconsole.conf, what the console had before.
fn normal_font() -> Option<String> {
    let conf = std::fs::read_to_string("/etc/vconsole.conf").ok()?;
    conf.lines().find_map(|l| l.trim().strip_prefix("FONT=")).map(|v| v.trim_matches('"').to_string()).filter(|s| !s.is_empty())
}

/// Only the Linux console has fonts to change.
pub fn on_console() -> bool {
    std::env::var("TERM").as_deref() == Ok("linux")
}

/// Load the large font (`Some`) or the normal one back (`None`). setfont
/// may change the font of the VT it runs on: the greeter's own.
pub fn set_large(font: Option<&str>) -> Result<(), String> {
    if !on_console() {
        return Err("large text needs the Linux console (setfont)".into());
    }
    if let Some(f) = font.filter(|f| f.starts_with('-')) {
        return Err(format!("bad font name '{f}'"));
    }
    let mut cmd = Command::new("setfont");
    match font {
        Some(f) => {
            cmd.arg(f);
        }
        None => {
            // no argument: kbd's default font
            if let Some(f) = normal_font() {
                cmd.arg(f);
            }
        }
    }
    let status = cmd.stdout(Stdio::null()).stderr(Stdio::null()).status().map_err(|e| format!("setfont: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("setfont {} failed", font.unwrap_or("")))
    }
}

/// speakup (the kernel's console screen reader, which espeakup gives a
/// voice) is loaded. Then the greeter keeps the screen still: no rain or
/// glitches for it to read out.
pub fn screen_reader_running() -> bool {
    Path::new("/sys/accessibility/speakup").is_dir()
}

/// config: "auto" (detect speakup), "on", "off".
pub fn screen_reader(setting: &str) -> bool {
    match setting {
        "on" | "true" | "yes" => true,
        "off" | "false" | "no" => false,
        _ => screen_reader_running(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_fonts() {
        let dir = std::env::temp_dir().join(format!("nandm-fonts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(pick_large_font(&dir, None), None);
        std::fs::write(dir.join("solar24x32.psfu.gz"), b"").unwrap();
        assert_eq!(pick_large_font(&dir, None).as_deref(), Some("solar24x32"));
        std::fs::write(dir.join("ter-v32b.psf.gz"), b"").unwrap();
        assert_eq!(pick_large_font(&dir, None).as_deref(), Some("ter-v32b"));
        assert_eq!(pick_large_font(&dir, Some("my-font")).as_deref(), Some("my-font"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reader_setting() {
        assert!(screen_reader("on"));
        assert!(!screen_reader("off"));
    }
}
