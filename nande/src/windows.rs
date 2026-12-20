//! Window bookkeeping beyond tiling: floating geometry remembered per app,
//! urgent windows, and the scratchpad terminal.

use std::collections::HashMap;

use smithay::desktop::Window;
use smithay::utils::IsAlive;

use crate::grid::CellRect;
use crate::state::{window_app_id, window_title, Nan};

/// app_id of the scratchpad terminal.
pub const SCRATCH_ID: &str = "nande-scratch";

/// Floating frames by app (cells), kept across restarts.
#[derive(Default)]
pub struct FloatMemory {
    rects: HashMap<String, (i32, i32, i32, i32)>,
}

fn memory_path() -> std::path::PathBuf {
    crate::state_dir().join("floats.json")
}

impl FloatMemory {
    pub fn load() -> Self {
        let rects = std::fs::read_to_string(memory_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self { rects }
    }

    fn save(&self) {
        if let Ok(s) = serde_json::to_string_pretty(&self.rects) {
            let p = memory_path();
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::write(p, s);
        }
    }

    pub fn get(&self, key: &str) -> Option<CellRect> {
        self.rects.get(key).map(|&(x, y, w, h)| CellRect::new(x, y, w, h))
    }

    pub fn put(&mut self, key: String, r: CellRect) {
        if key.is_empty() {
            return;
        }
        let v = (r.x, r.y, r.w, r.h);
        if self.rects.get(&key) != Some(&v) {
            self.rects.insert(key, v);
            // a small file, written on drag end and close only
            self.save();
        }
    }
}

/// What a window's floating frame is remembered by: the app, and for
/// dialogs the dialog's title too (a file chooser and an about box differ).
pub fn float_key(w: &Window) -> String {
    let app = window_app_id(w);
    if app.is_empty() {
        return String::new();
    }
    match w.toplevel().and_then(|t| t.parent()) {
        Some(_) => format!("{app}\u{1f}{}", window_title(w)),
        None => app,
    }
}

/// The terminal command with an app_id flag for the scratchpad.
pub fn scratch_command(terminal: &[String]) -> Vec<String> {
    let mut cmd = terminal.to_vec();
    let Some(bin) = cmd.first().map(|b| b.rsplit('/').next().unwrap_or(b).to_string()) else {
        return cmd;
    };
    let flag: &[&str] = match bin.as_str() {
        "kitty" | "alacritty" | "ghostty" => &["--class"],
        "foot" | "footclient" => &["--app-id"],
        "wezterm" => &["start", "--class"],
        _ => &["--class"],
    };
    let at = 1.min(cmd.len());
    for (i, f) in flag.iter().chain([&SCRATCH_ID]).enumerate() {
        cmd.insert(at + i, f.to_string());
    }
    cmd
}

impl Nan {
    /// Remember where `w` floats, by app.
    pub fn remember_float(&mut self, w: &Window) {
        let Some(r) = self.workspaces.iter().find_map(|ws| ws.float_rect(w)) else { return };
        let key = float_key(w);
        self.float_memory.put(key, r);
    }

    /// A remembered frame for `w`, kept inside `area`.
    pub fn recalled_float(&self, w: &Window, area: CellRect) -> Option<CellRect> {
        let r = self.float_memory.get(&float_key(w))?;
        let (cw, ch) = (r.w.min(area.w).max(12), r.h.min(area.h).max(4));
        let x = r.x.clamp(area.x, area.x + area.w - cw);
        let y = r.y.clamp(area.y, area.y + area.h - ch);
        Some(CellRect::new(x, y, cw, ch))
    }

    // ── pinned (sticky) windows ──

    /// mod+shift+s: pin the focused window to every workspace (it floats), or unpin it.
    pub fn toggle_sticky(&mut self) {
        let Some(w) = self.ws().focused().cloned() else { return };
        if let Some(i) = self.sticky.iter().position(|x| *x == w) {
            self.sticky.remove(i);
            self.osd_text("unpinned");
            return;
        }
        if self.ws().float_rect(&w).is_none() {
            self.toggle_float();
        }
        if self.ws().float_rect(&w).is_some() {
            self.sticky.push(w);
            self.osd_text("pinned to every workspace");
        }
        self.relayout();
    }

    /// Bring pinned windows to the workspace the active screen shows, same frame.
    pub fn carry_sticky(&mut self) {
        self.sticky.retain(|w| w.alive());
        let Some(target) = self.screens.get(self.active).map(|s| s.workspace) else { return };
        for w in self.sticky.clone() {
            let Some(from) = self.workspaces.iter().position(|ws| ws.windows.contains(&w)) else {
                continue;
            };
            if from == target {
                continue;
            }
            // pinned windows float; one tiled by hand stops being pinned
            let Some(rect) = self.workspaces[from].float_rect(&w) else {
                self.sticky.retain(|x| *x != w);
                continue;
            };
            let was_focused = self.workspaces[from].focused() == Some(&w);
            self.workspaces[from].remove(&w);
            let ws = &mut self.workspaces[target];
            ws.windows.push(w.clone());
            ws.set_float(&w, rect);
            if was_focused {
                ws.focus = ws.windows.len() - 1;
            }
        }
    }

    // ── urgent ──

    pub fn set_urgent(&mut self, w: &Window) {
        if self.ws().focused() != Some(w) && !self.urgent.contains(w) {
            self.urgent.push(w.clone());
        }
    }

    /// Windows that got focus are no longer urgent; gone ones neither.
    pub fn settle_urgent(&mut self) {
        let focused = self.ws().focused().cloned();
        let all: Vec<Window> = self.workspaces.iter().flat_map(|ws| ws.windows.iter().cloned()).collect();
        self.urgent.retain(|w| Some(w) != focused.as_ref() && all.contains(w));
    }

    pub fn ws_urgent(&self, wsi: usize) -> bool {
        self.urgent.iter().any(|w| self.workspaces[wsi].windows.contains(w))
    }

    /// Jump to the oldest urgent window.
    pub fn focus_urgent(&mut self) {
        let Some(w) = self.urgent.first().cloned() else { return };
        self.focus_window(&w);
    }

    /// Bring `w` up: its workspace on a screen, and focus on it.
    pub fn focus_window(&mut self, w: &Window) {
        let Some(wsi) = self.workspaces.iter().position(|ws| ws.windows.contains(w)) else { return };
        match self.screens.iter().position(|s| s.workspace == wsi) {
            Some(si) => self.active = si,
            None => self.view(wsi),
        }
        let ws = &mut self.workspaces[wsi];
        if let Some(i) = ws.windows.iter().position(|x| x == w) {
            ws.focus = i;
        }
        self.relayout();
    }

    // ── scratchpad ──

    /// Show or hide the scratchpad terminal; start it the first time.
    pub fn toggle_scratch(&mut self) {
        let Some(w) = self.scratch.clone().filter(|w| w.alive()) else {
            self.scratch = None;
            let cmd = scratch_command(&self.config.terminal);
            self.spawn(&cmd);
            return;
        };
        let cur = self.current_ws();
        let here = self.workspaces[cur].windows.contains(&w);
        let focused = self.ws().focused() == Some(&w);
        if here && focused {
            // hide: out of every workspace, kept aside
            self.remember_float(&w);
            for ws in &mut self.workspaces {
                ws.remove(&w);
            }
            self.space.unmap_elem(&w);
        } else {
            for ws in &mut self.workspaces {
                ws.remove(&w);
            }
            self.place_scratch(&w);
        }
        self.relayout();
    }

    /// Put the scratchpad window on the current workspace, floating, focused.
    pub fn place_scratch(&mut self, w: &Window) {
        let Some(area) = self.screens.get(self.active).map(|s| s.work_area()) else { return };
        let r = self.recalled_float(w, area).unwrap_or_else(|| {
            let (cw, ch) = (area.w * 3 / 4, area.h * 3 / 5);
            CellRect::new(area.x + (area.w - cw) / 2, area.y + 1, cw, ch)
        });
        let ws = self.ws_mut();
        if !ws.windows.contains(w) {
            ws.windows.push(w.clone());
        }
        ws.set_float(w, r);
        ws.focus = ws.windows.len() - 1;
        tracing::debug!("scratchpad at {r:?} on area {area:?}");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn scratch_flags() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(super::scratch_command(&s(&["kitty"])), s(&["kitty", "--class", "nande-scratch"]));
        assert_eq!(super::scratch_command(&s(&["/usr/bin/foot"])), s(&["/usr/bin/foot", "--app-id", "nande-scratch"]));
    }
}
