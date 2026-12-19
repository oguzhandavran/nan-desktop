//! Media, volume and brightness keys. Commands run on a worker thread so
//! the compositor never waits on wpctl/brightnessctl; the result comes back
//! as an on-screen display.

use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use smithay::input::keyboard::Keysym;

#[derive(Clone, Copy, Debug)]
pub enum Media {
    VolUp,
    VolDown,
    Mute,
    MicMute,
    BrightUp,
    BrightDown,
    Play,
    Next,
    Prev,
}

/// What the OSD shows: a label and, for levels, a percentage.
#[derive(Clone, Debug)]
pub struct Osd {
    pub label: String,
    pub value: Option<u32>,
    pub muted: bool,
    pub at: Instant,
}

pub type OsdSlot = Arc<Mutex<Option<Osd>>>;

pub fn key(sym: Keysym) -> Option<Media> {
    Some(match sym {
        Keysym::XF86_AudioRaiseVolume => Media::VolUp,
        Keysym::XF86_AudioLowerVolume => Media::VolDown,
        Keysym::XF86_AudioMute => Media::Mute,
        Keysym::XF86_AudioMicMute => Media::MicMute,
        Keysym::XF86_MonBrightnessUp => Media::BrightUp,
        Keysym::XF86_MonBrightnessDown => Media::BrightDown,
        Keysym::XF86_AudioPlay | Keysym::XF86_AudioPause => Media::Play,
        Keysym::XF86_AudioNext => Media::Next,
        Keysym::XF86_AudioPrev => Media::Prev,
        _ => return None,
    })
}

pub fn run(m: Media, slot: OsdSlot) {
    std::thread::spawn(move || {
        let osd = apply(m);
        if let Some(mut o) = osd {
            o.at = Instant::now();
            *slot.lock().unwrap() = Some(o);
        }
    });
}

fn out(cmd: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(cmd).args(args).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

fn osd(label: impl Into<String>, value: Option<u32>, muted: bool) -> Option<Osd> {
    Some(Osd { label: label.into(), value, muted, at: Instant::now() })
}

/// "Volume: 0.73 [MUTED]" -> (73, true)
fn wp_level(node: &str) -> Option<(u32, bool)> {
    let s = out("wpctl", &["get-volume", node])?;
    let v: f32 = s.split_whitespace().nth(1)?.parse().ok()?;
    Some(((v * 100.0).round() as u32, s.contains("MUTED")))
}

const SINK: &str = "@DEFAULT_AUDIO_SINK@";
const SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";

fn apply(m: Media) -> Option<Osd> {
    match m {
        Media::VolUp | Media::VolDown | Media::Mute => {
            match m {
                Media::VolUp => out("wpctl", &["set-volume", "-l", "1.0", SINK, "5%+"]),
                Media::VolDown => out("wpctl", &["set-volume", SINK, "5%-"]),
                _ => out("wpctl", &["set-mute", SINK, "toggle"]),
            };
            let (v, muted) = wp_level(SINK)?;
            osd("volume", Some(v), muted)
        }
        Media::MicMute => {
            out("wpctl", &["set-mute", SOURCE, "toggle"]);
            let (v, muted) = wp_level(SOURCE)?;
            osd("microphone", Some(v), muted)
        }
        Media::BrightUp | Media::BrightDown => {
            let step = if matches!(m, Media::BrightUp) { "5%+" } else { "5%-" };
            // -n keeps the panel from going fully black
            // "--min-value=1%": the "-n 1%" form is silently taken as no change
            let s = out("brightnessctl", &["-m", "--min-value=1%", "s", step])?;
            let pct = s.lines().next()?.split(',').nth(3)?.trim_end_matches('%').parse().ok()?;
            osd("brightness", Some(pct), false)
        }
        Media::Play | Media::Next | Media::Prev => {
            let verb = match m {
                Media::Play => "play-pause",
                Media::Next => "next",
                _ => "previous",
            };
            out("playerctl", &[verb])?;
            std::thread::sleep(std::time::Duration::from_millis(150));
            let status = out("playerctl", &["status"]).unwrap_or_default();
            let title = out("playerctl", &["metadata", "--format", "{{artist}} - {{title}}"])
                .map(|t| t.trim().trim_start_matches(" - ").to_string())
                .unwrap_or_default();
            let icon = match status.trim() {
                "Playing" => ">",
                "Paused" => "||",
                _ => "[]",
            };
            osd(format!("{icon} {title}"), None, false)
        }
    }
}
