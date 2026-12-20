//! Apps in NaNDE's colours: GTK 3/4 through a `nande.css` imported at the
//! end of the user's gtk.css (their own file stays; our defines win), Qt
//! through its GTK platform theme. Dark preference is always set.
//! `theme_apps = false` takes the import out again.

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

/// Write or remove the GTK import; set the environment Qt reads.
pub fn apply(on: bool) {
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
}

#[cfg(test)]
mod tests {
    #[test]
    fn css_has_palette() {
        let c = super::css();
        assert!(c.contains("@define-color accent_color #33dd66;"));
        assert!(c.contains("window_bg_color #000000"));
    }
}
