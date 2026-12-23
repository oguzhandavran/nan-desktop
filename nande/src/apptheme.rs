//! Apps in NaNDE's colours: GTK 3/4 through a `nande.css` imported at the
//! end of the user's gtk.css (their own file stays; our defines win), Qt
//! through its GTK platform theme. Dark preference is always set.
//! `theme_apps = false` takes the import out again.
//!
//! In the real session (not nested) GNOME's settings follow too: dark
//! colour scheme, the nearest accent colour and the font, through
//! gsettings; and KDE/Qt 6 apps read the colours, accent and font from the
//! keys we keep in ~/.config/kdeglobals (other keys there stay).

use std::path::PathBuf;

use crate::desktop::{ACCENT, BG, FAINT, FG, LINE, RED, SUBTLE};
use crate::grid::Rgb;

const IMPORT: &str = "@import \"nande.css\"; /* NaNDE: theme_apps */";

fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn css() -> String {
    use crate::theme::map;
    let (bg, fg) = (map(BG), map(FG));
    // a little of the text color over the background: views, then popovers
    let tint = |t: u32| -> Rgb { std::array::from_fn(|i| ((bg[i] as u32 * (100 - t) + fg[i] as u32 * t) / 100) as u8) };
    let (surface, raised) = (tint(4), tint(7));
    format!(
        "/* written by NaNDE from its palette; edits are overwritten */
@define-color accent_color {acc};
@define-color accent_bg_color {acc};
@define-color accent_fg_color {bg};
@define-color destructive_color {red};
@define-color destructive_bg_color {red};
@define-color window_bg_color {bg};
@define-color window_fg_color {fg};
@define-color view_bg_color {surface};
@define-color view_fg_color {fg};
@define-color headerbar_bg_color {bg};
@define-color headerbar_fg_color {fg};
@define-color headerbar_border_color {line};
@define-color headerbar_backdrop_color {bg};
@define-color popover_bg_color {raised};
@define-color popover_fg_color {fg};
@define-color dialog_bg_color {raised};
@define-color dialog_fg_color {fg};
@define-color card_bg_color {surface};
@define-color card_fg_color {fg};
@define-color sidebar_bg_color {surface};
@define-color sidebar_fg_color {fg};
@define-color sidebar_backdrop_color {surface};
@define-color sidebar_border_color {line};
@define-color borders {line};
@define-color theme_bg_color {bg};
@define-color theme_fg_color {fg};
@define-color theme_base_color {surface};
@define-color theme_text_color {fg};
@define-color theme_selected_bg_color {acc};
@define-color theme_selected_fg_color {bg};
@define-color insensitive_fg_color {faint};
@define-color theme_unfocused_fg_color {subtle};
",
        acc = hex(map(ACCENT)),
        bg = hex(bg),
        fg = hex(fg),
        red = hex(map(RED)),
        line = hex(map(LINE)),
        faint = hex(map(FAINT)),
        subtle = hex(map(SUBTLE)),
        surface = hex(surface),
        raised = hex(raised),
    )
}

fn gtk_dirs() -> Vec<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"));
    vec![base.join("gtk-3.0"), base.join("gtk-4.0")]
}

/// Set by main in a real session: only then are gsettings written (a nested
/// test session would change the desktop it runs in).
pub static LIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// GNOME 47's accent names and their colours; the nearest hue wins.
const ACCENTS: [(&str, [u8; 3]); 9] = [
    ("blue", [0x35, 0x84, 0xe4]),
    ("teal", [0x21, 0x90, 0xa4]),
    ("green", [0x3a, 0x94, 0x4a]),
    ("yellow", [0xc8, 0x88, 0x00]),
    ("orange", [0xed, 0x5b, 0x00]),
    ("red", [0xe6, 0x2d, 0x42]),
    ("pink", [0xd5, 0x61, 0x99]),
    ("purple", [0x91, 0x41, 0xac]),
    ("slate", [0x6f, 0x83, 0x96]),
];

fn hue(c: Rgb) -> Option<f32> {
    let [r, g, b] = c.map(|v| v as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if d < 0.08 {
        return None;
    }
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    Some(h * 60.0)
}

/// The GNOME accent name nearest to `c` (grey ones are "slate").
pub fn accent_name(c: Rgb) -> &'static str {
    let Some(h) = hue(c) else { return "slate" };
    ACCENTS
        .iter()
        .filter(|(n, _)| *n != "slate")
        .min_by(|a, b| {
            let dist = |x: [u8; 3]| {
                let d = (hue(x).unwrap_or(0.0) - h).abs();
                d.min(360.0 - d)
            };
            dist(a.1).total_cmp(&dist(b.1))
        })
        .map_or("slate", |a| a.0)
}

fn rgb_list(c: Rgb) -> String {
    format!("{},{},{}", c[0], c[1], c[2])
}

/// Put our keys into kdeglobals' text: each (section, key, value) replaces
/// that key or is added to its section; everything else stays.
pub fn merge_ini(old: &str, keys: &[(&str, &str, String)]) -> String {
    let mut lines: Vec<String> = old.lines().map(String::from).collect();
    for (section, key, value) in keys {
        let head = format!("[{section}]");
        let start = match lines.iter().position(|l| l.trim() == head) {
            Some(i) => i,
            None => {
                if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                    lines.push(String::new());
                }
                lines.push(head);
                lines.len() - 1
            }
        };
        let end = lines[start + 1..].iter().position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |i| start + 1 + i);
        let line = format!("{key}={value}");
        match lines[start + 1..end].iter().position(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == *key)) {
            Some(i) => lines[start + 1 + i] = line,
            None => {
                // after the section's last non-empty line
                let mut at = end;
                while at > start + 1 && lines[at - 1].trim().is_empty() {
                    at -= 1;
                }
                lines.insert(at, line);
            }
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn kde_keys(font: Option<(&str, f32)>) -> Vec<(&'static str, &'static str, String)> {
    use crate::theme::map;
    let (bg, fg, acc) = (map(BG), map(FG), map(ACCENT));
    let tint = |t: u32| -> Rgb { std::array::from_fn(|i| ((bg[i] as u32 * (100 - t) + fg[i] as u32 * t) / 100) as u8) };
    let mut k = vec![("General", "AccentColor", rgb_list(acc)), ("General", "ColorScheme", "NaNDE".into())];
    for (section, back) in [("Colors:Window", bg), ("Colors:View", tint(4)), ("Colors:Button", tint(7)), ("Colors:Header", bg), ("Colors:Tooltip", tint(7))] {
        k.push((section, "BackgroundNormal", rgb_list(back)));
        k.push((section, "BackgroundAlternate", rgb_list(tint(10))));
        k.push((section, "ForegroundNormal", rgb_list(fg)));
        k.push((section, "DecorationFocus", rgb_list(acc)));
    }
    k.push(("Colors:Selection", "BackgroundNormal", rgb_list(acc)));
    k.push(("Colors:Selection", "ForegroundNormal", rgb_list(bg)));
    if let Some((family, size)) = font {
        let qfont = format!("{family},{},-1,5,400,0,0,0,0,0,0,0,0,0,0,1", size.round() as i32);
        k.push(("General", "font", qfont.clone()));
        k.push(("General", "fixed", qfont));
    }
    k
}

fn gsettings(key: &str, val: &str) {
    let _ = std::process::Command::new("gsettings")
        .args(["set", "org.gnome.desktop.interface", key, val])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|mut c| std::thread::spawn(move || c.wait()));
}

/// Write or remove the GTK import; set the environment Qt reads; in the
/// real session also GNOME's settings and kdeglobals. `font` is the
/// family (not a file path) and size in points.
pub fn apply(on: bool, font: Option<(&str, f32)>) {
    for dir in gtk_dirs() {
        let gtk = dir.join("gtk.css");
        let old = std::fs::read_to_string(&gtk).unwrap_or_default();
        let without: String = old.lines().filter(|l| !l.contains("NaNDE: theme_apps")).map(|l| format!("{l}\n")).collect();
        let new = if on { format!("{}{IMPORT}\n", without) } else { without };
        if on {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join("nande.css"), css());
        }
        if new != old && !(new.trim().is_empty() && old.is_empty()) {
            let _ = std::fs::write(&gtk, new);
        }
    }
    if on && std::env::var_os("QT_QPA_PLATFORMTHEME").is_none() {
        std::env::set_var("QT_QPA_PLATFORMTHEME", "gtk3");
    }
    let font = font.filter(|(f, _)| !f.is_empty() && !f.contains('/'));
    if on {
        let base = gtk_dirs()[0].parent().map(PathBuf::from).unwrap_or_default();
        let kde = base.join("kdeglobals");
        let old = std::fs::read_to_string(&kde).unwrap_or_default();
        let new = merge_ini(&old, &kde_keys(font));
        if new != old {
            let _ = std::fs::write(&kde, new);
        }
    }
    if on && LIVE.load(std::sync::atomic::Ordering::Relaxed) {
        gsettings("color-scheme", "prefer-dark");
        gsettings("accent-color", accent_name(crate::theme::map(ACCENT)));
        if let Some((family, size)) = font {
            let name = format!("{family} {}", size.round() as i32);
            gsettings("font-name", &name);
            gsettings("monospace-font-name", &name);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn css_has_palette() {
        let c = super::css();
        assert!(c.contains("@define-color accent_color #33dd66;"));
        assert!(c.contains("window_bg_color #000000"));
    }

    #[test]
    fn accent_names() {
        assert_eq!(super::accent_name([0x33, 0xdd, 0x66]), "green");
        assert_eq!(super::accent_name([0x30, 0x80, 0xf0]), "blue");
        assert_eq!(super::accent_name([0xf0, 0x30, 0x40]), "red");
        assert_eq!(super::accent_name([0x80, 0x80, 0x80]), "slate");
    }

    #[test]
    fn kdeglobals_keeps_other_keys() {
        let old = "[General]\nfoo=1\nAccentColor=1,2,3\n\n[KDE]\nSingleClick=false\n";
        let new = super::merge_ini(old, &[("General", "AccentColor", "9,9,9".into()), ("General", "font", "X,10".into()), ("Colors:View", "BackgroundNormal", "0,0,0".into())]);
        assert_eq!(new, "[General]\nfoo=1\nAccentColor=9,9,9\nfont=X,10\n\n[KDE]\nSingleClick=false\n\n[Colors:View]\nBackgroundNormal=0,0,0\n");
        // a second run changes nothing
        let again = super::merge_ini(&new, &[("General", "AccentColor", "9,9,9".into())]);
        assert_eq!(again, new);
    }
}
