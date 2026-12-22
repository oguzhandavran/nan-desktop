//! Keyboard layout and language for the session being started.
//!
//! The greeter itself types with the console keymap (the VT's, set by
//! vconsole.conf); what is picked here goes to the session through greetd's
//! start_session environment: XKB_DEFAULT_LAYOUT/VARIANT (read by most
//! Wayland compositors), NANDE_XKB_LAYOUT/VARIANT (NaNDE, which prefers
//! them over its config file) and LANG. Arch's /etc/profile.d/locale.sh
//! keeps a LANG that is already set, so the choice survives the profile
//! greetd sources.

use std::fs;

/// Characters a layout or locale name may have. Anything else is dropped,
/// so nothing odd reaches the session environment.
pub fn valid(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || "_.@()-+,:".contains(c))
}

/// "tr(f)" → ("tr", "f"); "us" → ("us", "").
pub fn split_layout(s: &str) -> (&str, &str) {
    match s.split_once('(') {
        Some((l, v)) => (l, v.trim_end_matches(')')),
        None => (s, ""),
    }
}

/// The system keyboard layout, as localectl wrote it: XKBLAYOUT in
/// vconsole.conf, or XkbLayout in Xorg's 00-keyboard.conf. "tr" or "tr(f)".
pub fn system_layout() -> Option<String> {
    let vc = fs::read_to_string("/etc/vconsole.conf").unwrap_or_default();
    let x11 = fs::read_to_string("/etc/X11/xorg.conf.d/00-keyboard.conf").unwrap_or_default();
    parse_system_layout(&vc, &x11)
}

fn parse_system_layout(vconsole: &str, x11: &str) -> Option<String> {
    let var = |k: &str| vconsole.lines().find_map(|l| l.trim().strip_prefix(k)).map(|v| v.trim_matches('"').to_string());
    let xopt = |k: &str| {
        x11.lines().find_map(|l| {
            let l = l.trim();
            let rest = l.strip_prefix("Option")?.trim();
            let rest = rest.strip_prefix(&format!("\"{k}\""))?.trim();
            Some(rest.trim_matches('"').to_string())
        })
    };
    let layout = var("XKBLAYOUT=").or_else(|| xopt("XkbLayout")).filter(|s| !s.is_empty())?;
    let variant = var("XKBVARIANT=").or_else(|| xopt("XkbVariant")).unwrap_or_default();
    // several layouts ("tr,us"): the first is the one typed with
    let first = layout.split(',').next().unwrap_or("").to_string();
    let first_var = variant.split(',').next().unwrap_or("");
    Some(if first_var.is_empty() { first } else { format!("{first}({first_var})") })
}

/// LANG from /etc/locale.conf.
pub fn system_lang() -> Option<String> {
    let t = fs::read_to_string("/etc/locale.conf").ok()?;
    t.lines().find_map(|l| l.trim().strip_prefix("LANG=")).map(|v| v.trim_matches('"').to_string()).filter(|s| !s.is_empty())
}

/// The generated locales: uncommented lines of /etc/locale.gen.
pub fn parse_locale_gen(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

fn dedup(v: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for x in v {
        if valid(&x) && !out.contains(&x) {
            out.push(x);
        }
    }
    out
}

/// Choices offered: "" (the system's own) first, then the configured list,
/// or the system layout plus "us".
pub fn layouts(configured: &[String], system: Option<&str>) -> Vec<String> {
    let mut v = vec![String::new()];
    let list = if configured.is_empty() {
        system.map(|s| s.to_string()).into_iter().chain(["us".to_string()]).collect()
    } else {
        configured.to_vec()
    };
    v.extend(dedup(list));
    v
}

/// "" first, then the configured list, or the generated locales plus C.UTF-8.
pub fn languages(configured: &[String], generated: &[String]) -> Vec<String> {
    let mut v = vec![String::new()];
    let list = if configured.is_empty() {
        generated.iter().cloned().chain(["C.UTF-8".to_string()]).collect()
    } else {
        configured.to_vec()
    };
    v.extend(dedup(list));
    v
}

pub fn generated_locales() -> Vec<String> {
    parse_locale_gen(&fs::read_to_string("/etc/locale.gen").unwrap_or_default())
}

/// The environment for a picked layout and language ("" = leave as is).
pub fn session_env(layout: &str, lang: &str) -> Vec<String> {
    let mut env = Vec::new();
    if valid(layout) {
        let (l, v) = split_layout(layout);
        env.push(format!("XKB_DEFAULT_LAYOUT={l}"));
        env.push(format!("NANDE_XKB_LAYOUT={l}"));
        if !v.is_empty() {
            env.push(format!("XKB_DEFAULT_VARIANT={v}"));
            env.push(format!("NANDE_XKB_VARIANT={v}"));
        }
    }
    if valid(lang) {
        env.push(format!("LANG={lang}"));
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_layout_sources() {
        assert_eq!(parse_system_layout("KEYMAP=trq\nXKBLAYOUT=tr\n", "").as_deref(), Some("tr"));
        assert_eq!(parse_system_layout("XKBLAYOUT=tr,us\nXKBVARIANT=f,\n", "").as_deref(), Some("tr(f)"));
        let x11 = "Section \"InputClass\"\n  Option \"XkbLayout\" \"de\"\nEndSection\n";
        assert_eq!(parse_system_layout("KEYMAP=de\n", x11).as_deref(), Some("de"));
        assert_eq!(parse_system_layout("", ""), None);
    }

    #[test]
    fn lists() {
        assert_eq!(layouts(&[], Some("tr")), ["", "tr", "us"]);
        assert_eq!(layouts(&[], Some("us")), ["", "us"]);
        assert_eq!(layouts(&["de".into(), "bad layout".into()], Some("tr")), ["", "de"]);
        let gen = parse_locale_gen("#en_US.UTF-8 UTF-8\ntr_TR.UTF-8 UTF-8  \n\n");
        assert_eq!(gen, ["tr_TR.UTF-8"]);
        assert_eq!(languages(&[], &gen), ["", "tr_TR.UTF-8", "C.UTF-8"]);
    }

    #[test]
    fn env() {
        assert!(session_env("", "").is_empty());
        assert_eq!(
            session_env("tr(f)", "de_DE.UTF-8"),
            ["XKB_DEFAULT_LAYOUT=tr", "NANDE_XKB_LAYOUT=tr", "XKB_DEFAULT_VARIANT=f", "NANDE_XKB_VARIANT=f", "LANG=de_DE.UTF-8"]
        );
        assert_eq!(session_env("us; rm -rf /", ""), Vec::<String>::new());
    }
}
