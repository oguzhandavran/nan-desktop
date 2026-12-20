//! Themes. Everything NaNDE draws uses a dozen role colors (desktop.rs); a theme
//! swaps each role for another color when the grid is turned into pixels, so
//! every panel follows without knowing about themes.
//!
//! `theme = "light"` picks a built-in one; a path picks a file of role colors:
//!
//! ```toml
//! bg = "#f4f1e8"
//! text = "#1b2a20"
//! accent = "#1f8a43"
//! ```
//!
//! Roles: bg text subtle faint line accent green orange red purple yellow ice.
//! A role left out keeps NaNDE's own color.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;

use crate::desktop as d;
use crate::grid::Rgb;

pub const BUILT_IN: &[&str] = &["nan", "light", "amber", "ice", "mono"];

/// (role name, NaNDE's color)
const ROLES: &[(&str, Rgb)] = &[
    ("bg", d::BG),
    ("text", d::TEXT),
    ("subtle", d::SUBTLE),
    ("faint", d::FAINT),
    ("line", d::LINE),
    ("accent", d::BLUE),
    ("green", d::GREEN),
    ("orange", d::ORANGE),
    ("red", d::RED),
    ("purple", d::PURPLE),
    ("yellow", d::YELLOW),
    ("ice", d::ICE),
    ("void", d::VOID),
    ("raised", d::RAISED),
    ("glow", d::GLOW),
];

fn palette(name: &str) -> Option<[u32; 15]> {
    // same order as ROLES
    Some(match name {
        "light" => [
            0xf4f1e8, 0x1b2a20, 0x4f6b58, 0x9fb3a5, 0xc9d6cc, 0x1f8a43, 0x2e7d4f, 0xb85c00, 0xc0392b, 0x3a7a52, 0x8a6d00, 0x2b5d3a,
            0xe9e5d9, 0xe3ded0, 0x157236,
        ],
        "amber" => [
            0x0a0600, 0xffd9a0, 0xb07a30, 0x5a3d14, 0x3a2808, 0xffb000, 0xffc04d, 0xff8c1a, 0xff5a36, 0xffe0b0, 0xffe066, 0xfff0d6,
            0x050300, 0x1a1205, 0xffd27a,
        ],
        "ice" => [
            0x00060c, 0xe6f1ff, 0x6f8fb0, 0x2f4a66, 0x1b2f45, 0x4db8ff, 0x7fd1ff, 0xffb86b, 0xff6b81, 0xb0d9ff, 0xffe08a, 0xd0ecff,
            0x00030a, 0x0b1a2a, 0xa8dcff,
        ],
        "mono" => [
            0x0c0c0c, 0xeeeeee, 0x9a9a9a, 0x555555, 0x333333, 0xffffff, 0xcccccc, 0xbbbbbb, 0xff6b6b, 0xdddddd, 0xe0e0e0, 0xf4f4f4,
            0x000000, 0x1c1c1c, 0xffffff,
        ],
        _ => return None,
    })
}

fn rgb(v: u32) -> Rgb {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

pub fn parse_hex(s: &str) -> Option<Rgb> {
    let h = s.trim().trim_start_matches('#');
    (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok().map(rgb)).flatten()
}

static MAP: RwLock<Vec<(Rgb, Rgb)>> = RwLock::new(Vec::new());
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// The swaps for a theme name or file. Empty for NaNDE's own colors.
pub fn load(theme: Option<&str>) -> Result<Vec<(Rgb, Rgb)>, String> {
    let Some(name) = theme.map(str::trim).filter(|t| !t.is_empty() && *t != "nan") else {
        return Ok(Vec::new());
    };
    if let Some(p) = palette(name) {
        return Ok(ROLES.iter().zip(p).map(|((_, from), to)| (*from, rgb(to))).filter(|(a, b)| a != b).collect());
    }
    let path = crate::config::expand(name);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        if name.contains('/') {
            format!("theme {path}: {e}")
        } else {
            format!("no theme {name:?}: built in are {}, or give a file path", BUILT_IN.join(" "))
        }
    })?;
    let table: toml::Table = text.parse().map_err(|e| format!("theme {path}: {e}"))?;
    let mut out = Vec::new();
    for (key, v) in &table {
        let Some((_, from)) = ROLES.iter().find(|(r, _)| r == key) else {
            return Err(format!("theme {path}: unknown role {key:?} (roles: {})", ROLES.iter().map(|r| r.0).collect::<Vec<_>>().join(" ")));
        };
        let to = v.as_str().and_then(parse_hex).ok_or_else(|| format!("theme {path}: {key} wants \"#rrggbb\""))?;
        out.push((*from, to));
    }
    // older theme files have no void / raised / glow: made from their bg, line and accent
    let given = |role: &str| table.contains_key(role);
    let to = |role: &str, default: Rgb| ROLES.iter().find(|r| r.0 == role).and_then(|r| out.iter().find(|(f, _)| *f == r.1)).map(|p| p.1).unwrap_or(default);
    let mix = |a: Rgb, b: Rgb, t: f32| [0, 1, 2].map(|i| (a[i] as f32 * (1.0 - t) + b[i] as f32 * t).round() as u8);
    let (bg, line, accent) = (to("bg", d::BG), to("line", d::LINE), to("accent", d::BLUE));
    let mut derived = Vec::new();
    if !given("void") {
        derived.push((d::VOID, mix(bg, [0, 0, 0], 0.5)));
    }
    if !given("raised") {
        derived.push((d::RAISED, mix(bg, line, 0.5)));
    }
    if !given("glow") {
        derived.push((d::GLOW, mix(accent, [255, 255, 255], 0.4)));
    }
    out.extend(derived);
    Ok(out)
}

/// Make a theme current. Errors leave the previous one in place.
pub fn set(theme: Option<&str>) -> Result<(), String> {
    let map = load(theme)?;
    let mut cur = MAP.write().unwrap();
    if *cur != map {
        *cur = map;
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
    drop(cur);
    // programs started from now on (nanterm) can follow: "bg=#000000 text=#e8f0ea ..."
    let hex = |c: Rgb| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    let palette: Vec<String> = ROLES.iter().map(|(name, c)| format!("{name}={}", hex(self::map(*c)))).collect();
    // SAFETY: set while NaNDE's own threads do not read the environment
    unsafe { std::env::set_var("NANDE_PALETTE", palette.join(" ")) };
    Ok(())
}


/// Bumped on every change, so the rasterizers know to repaint everything.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

pub fn snapshot() -> Vec<(Rgb, Rgb)> {
    MAP.read().unwrap().clone()
}

/// One color through the current theme.
pub fn map(c: Rgb) -> Rgb {
    MAP.read().unwrap().iter().find(|(from, _)| *from == c).map(|(_, to)| *to).unwrap_or(c)
}

/// The background as GL wants it.
pub fn clear_color() -> [f32; 4] {
    let [r, g, b] = map(d::BG);
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_ins_load() {
        for name in BUILT_IN {
            load(Some(name)).unwrap();
        }
        assert!(load(Some("nan")).unwrap().is_empty());
        assert_eq!(load(Some("light")).unwrap()[0], (d::BG, [0xf4, 0xf1, 0xe8]));
    }

    #[test]
    fn files() {
        let p = std::env::temp_dir().join(format!("nande-theme-{}.toml", std::process::id()));
        std::fs::write(&p, "bg = \"#101010\"\naccent = \"#ff0000\"\n").unwrap();
        let m = load(Some(p.to_str().unwrap())).unwrap();
        assert!(m.contains(&(d::BG, [0x10, 0x10, 0x10])));
        std::fs::write(&p, "nope = \"#101010\"\n").unwrap();
        assert!(load(Some(p.to_str().unwrap())).is_err());
        std::fs::remove_file(&p).unwrap();
    }
}
