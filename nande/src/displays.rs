//! Display settings (mod+p): resolution, rotation, placement and on/off for
//! each connected monitor. A change applies at once and reverts by itself
//! after 15 seconds unless kept, so a mode the monitor cannot show is harmless.
//! Kept settings go into config.toml as [[output]] tables.

use std::time::Instant;

use smithay::input::keyboard::Keysym;
use toml_edit::{value, Array, ArrayOfTables, DocumentMut, Item, Table};

use crate::config::OutputConf;
use crate::state::Nan;

pub const ROTATIONS: [&str; 4] = ["normal", "90", "180", "270"];
pub const PLACES: [&str; 5] = ["auto", "right of", "left of", "above", "below"];
pub const FIELDS: [&str; 5] = ["mode", "scale", "rotation", "place", "on"];
pub const SCALES: [f64; 7] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];
pub const REVERT_SECS: u64 = 15;

#[derive(Clone)]
pub struct Row {
    pub name: String,
    pub desc: String,
    /// (w, h, refresh mHz)
    pub modes: Vec<(i32, i32, i32)>,
    pub mode: usize,
    /// index into SCALES
    pub scale: usize,
    pub rotation: usize,
    pub place: usize,
    pub on: bool,
}

pub struct Displays {
    pub rows: Vec<Row>,
    /// (row, field)
    pub sel: (usize, usize),
    /// Applied and waiting to be kept: when, and the overrides to go back to.
    pub pending: Option<(Instant, std::collections::HashMap<String, OutputConf>)>,
    pub status: Option<(String, bool)>,
}

pub fn mode_label(m: (i32, i32, i32)) -> String {
    format!("{}x{} @ {:.2}", m.0, m.1, m.2 as f32 / 1000.0)
}

impl Row {
    fn conf(&self, anchor: Option<(&Row, (i32, i32), (i32, i32))>) -> OutputConf {
        let (w, h, r) = self.modes.get(self.mode).copied().unwrap_or((0, 0, 0));
        // placement next to the first other monitor that is on
        let size = if self.rotation % 2 == 1 { (h, w) } else { (w, h) };
        // the layout is in logical pixels
        let sc = SCALES[self.scale];
        let size = ((size.0 as f64 / sc).round() as i32, (size.1 as f64 / sc).round() as i32);
        let position = match (self.place, anchor) {
            (0, _) | (_, None) => None,
            (p, Some((_, at, other))) => Some(match p {
                1 => [at.0 + other.0, at.1],
                2 => [at.0 - size.0, at.1],
                3 => [at.0, at.1 - size.1],
                _ => [at.0, at.1 + other.1],
            }),
        };
        OutputConf {
            name: self.name.clone(),
            mode: (w > 0).then(|| format!("{w}x{h}@{:.3}", r as f32 / 1000.0)),
            position,
            transform: Some(ROTATIONS[self.rotation].to_string()),
            enabled: Some(self.on),
            scale: Some(SCALES[self.scale]),
        }
    }
}

impl Displays {
    pub fn open(state: &Nan) -> Self {
        let rows = state
            .outman
            .known
            .iter()
            .map(|info| {
                let mut modes: Vec<(i32, i32, i32)> = info.modes.iter().map(|m| (m.0, m.1, m.2)).collect();
                modes.sort_by(|a, b| (b.0 * b.1).cmp(&(a.0 * a.1)).then(b.2.cmp(&a.2)));
                modes.dedup();
                let screen = state.screens.iter().find(|s| s.output.name() == info.name);
                let current = screen.and_then(|s| s.output.current_mode());
                let mode = current
                    .and_then(|c| modes.iter().position(|m| m.0 == c.size.w && m.1 == c.size.h && m.2 == c.refresh))
                    .unwrap_or(0);
                let rotation = screen
                    .map(|s| match s.output.current_transform() {
                        smithay::utils::Transform::_90 => 1,
                        smithay::utils::Transform::_180 => 2,
                        smithay::utils::Transform::_270 => 3,
                        _ => 0,
                    })
                    .unwrap_or(0);
                let desc = format!("{} {}", info.make, info.model).trim().to_string();
                let now = screen.map(|s| s.scale).unwrap_or(1.0);
                let scale = SCALES.iter().position(|v| (v - now).abs() < 0.01).unwrap_or(0);
                Row { name: info.name.clone(), desc, modes, mode, scale, rotation, place: 0, on: screen.is_some() }
            })
            .collect();
        Displays { rows, sel: (0, 0), pending: None, status: None }
    }

    fn change(&mut self, d: i32) {
        let (r, f) = self.sel;
        let on_count = self.rows.iter().filter(|r| r.on).count();
        let Some(row) = self.rows.get_mut(r) else { return };
        let step = |v: usize, n: usize| ((v as i32 + d).rem_euclid(n.max(1) as i32)) as usize;
        match f {
            0 => row.mode = step(row.mode, row.modes.len()),
            1 => row.scale = step(row.scale, SCALES.len()),
            2 => row.rotation = step(row.rotation, ROTATIONS.len()),
            3 => row.place = step(row.place, PLACES.len()),
            _ => {
                // the last monitor that is on stays on
                if row.on && on_count <= 1 {
                    self.status = Some(("one monitor has to stay on".into(), true));
                    return;
                }
                row.on = !row.on;
            }
        }
    }
}

/// Write the kept settings into config.toml, replacing [[output]] tables of the same names.
fn persist(confs: &[OutputConf]) -> Result<(), String> {
    let path = crate::config::path();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("config.toml does not parse: {e}"))?;
    if !doc.contains_key("output") {
        doc.insert("output", Item::ArrayOfTables(ArrayOfTables::new()));
    }
    let arr = doc["output"].as_array_of_tables_mut().ok_or("[[output]] is not a list of tables")?;
    for c in confs {
        let existing = arr.iter_mut().find(|t| t.get("name").and_then(|v| v.as_str()) == Some(c.name.as_str()));
        let t = match existing {
            Some(t) => t,
            None => {
                let mut t = Table::new();
                t.insert("name", value(c.name.clone()));
                arr.push(t);
                arr.iter_mut().last().unwrap()
            }
        };
        match &c.mode {
            Some(m) => t.insert("mode", value(m.clone())),
            None => t.remove("mode"),
        };
        match c.position {
            Some([x, y]) => {
                let mut a = Array::new();
                a.push(x as i64);
                a.push(y as i64);
                t.insert("position", value(a));
            }
            None => {
                t.remove("position");
            }
        }
        if let Some(tf) = &c.transform {
            t.insert("transform", value(tf.clone()));
        }
        match c.scale {
            Some(s) if (s - 1.0).abs() > 1e-6 => {
                t.insert("scale", value(s));
            }
            _ => {
                t.remove("scale");
            }
        }
        t.insert("enabled", value(c.enabled.unwrap_or(true)));
    }
    std::fs::write(&path, doc.to_string()).map_err(|e| format!("{}: {e}", path.display()))
}

impl Nan {
    pub fn toggle_displays(&mut self) {
        self.displays = match self.displays.take() {
            Some(d) => {
                // closing while a change waits keeps the old settings
                if let Some((_, old)) = d.pending {
                    self.outman.overrides = old;
                    self.outputs_changed = true;
                    self.outman.dirty = true;
                }
                None
            }
            None => Some(Displays::open(self)),
        };
    }

    fn displays_apply(&mut self) {
        let Some(d) = self.displays.as_mut() else { return };
        let old = self.outman.overrides.clone();
        // the anchor: the first other monitor that is on, where it is now
        let confs: Vec<OutputConf> = d
            .rows
            .iter()
            .map(|row| {
                let anchor = d.rows.iter().filter(|o| o.on && o.name != row.name).find_map(|o| {
                    let s = self.screens.iter().find(|s| s.output.name() == o.name)?;
                    Some((o, (s.origin.x, s.origin.y), s.size))
                });
                row.conf(anchor)
            })
            .collect();
        for c in &confs {
            self.outman.overrides.insert(c.name.clone(), c.clone());
        }
        d.pending = Some((Instant::now(), old));
        d.status = None;
        self.outputs_changed = true;
        self.outman.dirty = true;
    }

    fn displays_keep(&mut self) {
        let Some(d) = self.displays.as_mut() else { return };
        if d.pending.take().is_none() {
            return;
        }
        let confs: Vec<OutputConf> = d.rows.iter().filter_map(|r| self.outman.overrides.get(&r.name).cloned()).collect();
        d.status = Some(match persist(&confs) {
            Ok(()) => ("kept, and saved to config.toml".into(), false),
            Err(e) => (format!("kept for now; not saved: {e}"), true),
        });
    }

    fn displays_revert(&mut self) {
        let Some(d) = self.displays.as_mut() else { return };
        let Some((_, old)) = d.pending.take() else { return };
        self.outman.overrides = old;
        self.outputs_changed = true;
        self.outman.dirty = true;
        let fresh = Displays::open(self);
        if let Some(d) = self.displays.as_mut() {
            d.rows = fresh.rows;
            d.status = Some(("went back to the previous settings".into(), false));
        }
    }

    /// From the tick: a change nobody kept goes back.
    pub fn displays_tick(&mut self) {
        let expired = self
            .displays
            .as_ref()
            .and_then(|d| d.pending.as_ref())
            .is_some_and(|(t, _)| t.elapsed().as_secs() >= REVERT_SECS);
        if expired {
            self.displays_revert();
        }
    }

    pub fn displays_key(&mut self, sym: Keysym) {
        let Some(d) = self.displays.as_mut() else { return };
        if d.pending.is_some() {
            match sym {
                Keysym::Return | Keysym::KP_Enter | Keysym::y | Keysym::k => self.displays_keep(),
                Keysym::Escape | Keysym::n | Keysym::BackSpace => self.displays_revert(),
                _ => {}
            }
            return;
        }
        let rows = d.rows.len();
        match sym {
            Keysym::Escape | Keysym::q => self.toggle_displays(),
            Keysym::Up | Keysym::k => {
                let (r, f) = d.sel;
                d.sel = if f > 0 { (r, f - 1) } else if r > 0 { (r - 1, FIELDS.len() - 1) } else { (r, f) };
            }
            Keysym::Down | Keysym::j | Keysym::Tab => {
                let (r, f) = d.sel;
                d.sel = if f + 1 < FIELDS.len() { (r, f + 1) } else if r + 1 < rows { (r + 1, 0) } else { (r, f) };
            }
            Keysym::Left | Keysym::h => d.change(-1),
            Keysym::Right | Keysym::l | Keysym::space => d.change(1),
            Keysym::Return | Keysym::KP_Enter => self.displays_apply(),
            _ => {}
        }
    }
}
