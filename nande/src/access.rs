//! Accessibility: colour filters for colour-blind users, colour inversion,
//! and the `[accessibility]` table of config.toml.
//!
//! The filters are a 3x3 colour matrix (and an optional inversion) applied
//! to every texture NaNDE draws, so the whole screen changes, client windows
//! and NaNDE's own grid alike. Each render element is wrapped in [`Filtered`],
//! which swaps in a texture shader for its draw and keeps it off direct
//! scan-out planes (those would bypass the shader).

use std::cell::RefCell;

use serde::Deserialize;
use smithay::backend::renderer::{
    element::{Element, Id, Kind, RenderElement, UnderlyingStorage},
    gles::{GlesError, GlesFrame, GlesRenderer, GlesTexProgram, Uniform, UniformName, UniformType},
    utils::{CommitCounter, DamageSet, OpaqueRegions},
};
use smithay::utils::{Buffer as BufferCoords, Physical, Point, Rectangle, Scale, Transform};

use smithay::reexports::wayland_protocols::wp::text_input::zv3::server::zwp_text_input_v3::{self, ZwpTextInputV3};
use smithay::reexports::wayland_server::{backend::ClientId, protocol::wl_surface::WlSurface, Client, Resource};
use smithay::utils::Logical;
use smithay::wayland::text_input::TextInputSeat;

use crate::render::NanElement;

/// `[accessibility]` in config.toml.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Accessibility {
    /// "none", "protanopia", "deuteranopia" or "tritanopia".
    pub color_filter: String,
    /// "correct" (daltonize: shift the colours the eye cannot tell apart
    /// into ones it can) or "simulate" (show what such an eye sees).
    pub filter_mode: String,
    /// Invert all colours (after the filter).
    pub invert: bool,
    /// The magnifier follows the keyboard focus and the text cursor.
    pub magnifier_follow: bool,
    /// Open the on-screen keyboard when a text field gets the focus, close
    /// it when the field goes away.
    pub osk_auto: bool,
    /// Speak the focused item of NaNDE's own panels (speech-dispatcher).
    pub speech: bool,
    /// The program that speaks (gets the text as its last argument).
    pub speech_command: String,
    /// Publish NaNDE's panels on the AT-SPI bus, for Orca (idle unless an
    /// assistive technology is running).
    pub atspi: bool,
}

impl Default for Accessibility {
    fn default() -> Self {
        Self {
            color_filter: "none".into(),
            filter_mode: "correct".into(),
            invert: false,
            magnifier_follow: true,
            osk_auto: false,
            speech: false,
            speech_command: "spd-say".into(),
            atspi: true,
        }
    }
}

impl Accessibility {
    pub fn check(&self) -> Result<(), String> {
        if ColorBlind::parse(&self.color_filter).is_none() {
            return Err(format!(
                "accessibility.color_filter: '{}' (use none, protanopia, deuteranopia or tritanopia)",
                self.color_filter
            ));
        }
        if !matches!(self.filter_mode.as_str(), "correct" | "simulate") {
            return Err(format!("accessibility.filter_mode: '{}' (use correct or simulate)", self.filter_mode));
        }
        if self.speech_command.trim().is_empty() {
            return Err("accessibility.speech_command is empty (default: spd-say)".into());
        }
        Ok(())
    }

    pub fn filter(&self) -> Filter {
        Filter {
            kind: ColorBlind::parse(&self.color_filter).unwrap_or(ColorBlind::None),
            simulate: self.filter_mode == "simulate",
            invert: self.invert,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ColorBlind {
    #[default]
    None,
    Protanopia,
    Deuteranopia,
    Tritanopia,
}

impl ColorBlind {
    pub const ALL: [ColorBlind; 4] = [ColorBlind::None, ColorBlind::Protanopia, ColorBlind::Deuteranopia, ColorBlind::Tritanopia];

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim() {
            "" | "none" | "off" => ColorBlind::None,
            "protanopia" => ColorBlind::Protanopia,
            "deuteranopia" => ColorBlind::Deuteranopia,
            "tritanopia" => ColorBlind::Tritanopia,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            ColorBlind::None => "none",
            ColorBlind::Protanopia => "protanopia",
            ColorBlind::Deuteranopia => "deuteranopia",
            ColorBlind::Tritanopia => "tritanopia",
        }
    }

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|k| *k == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    /// What a dichromat sees (Machado, Oliveira & Fernandes 2009, severity 1).
    pub fn simulation(self) -> Mat {
        match self {
            ColorBlind::None => IDENTITY,
            ColorBlind::Protanopia => [
                [0.152_286, 1.052_583, -0.204_868],
                [0.114_503, 0.786_281, 0.099_216],
                [-0.003_882, -0.048_116, 1.051_998],
            ],
            ColorBlind::Deuteranopia => [
                [0.367_322, 0.860_646, -0.227_968],
                [0.280_085, 0.672_501, 0.047_413],
                [-0.011_820, 0.042_940, 0.968_881],
            ],
            ColorBlind::Tritanopia => [
                [1.255_528, -0.076_749, -0.178_779],
                [-0.078_411, 0.930_809, 0.147_602],
                [0.004_733, 0.691_367, 0.303_900],
            ],
        }
    }

    /// Daltonization: the part of each colour the eye loses (original minus
    /// simulation) is moved into channels it still tells apart.
    /// corrected = c + shift * (c - sim(c)) = (I + shift * (I - S)) c
    pub fn correction(self) -> Mat {
        let shift: Mat = match self {
            ColorBlind::None => return IDENTITY,
            // red-green: the lost red/green difference goes to green and blue
            ColorBlind::Protanopia | ColorBlind::Deuteranopia => [[0.0, 0.0, 0.0], [0.7, 1.0, 0.0], [0.7, 0.0, 1.0]],
            // blue-yellow: the lost blue difference goes to red and green
            ColorBlind::Tritanopia => [[1.0, 0.0, 0.7], [0.0, 1.0, 0.7], [0.0, 0.0, 0.0]],
        };
        let lost = sub(IDENTITY, self.simulation());
        add(IDENTITY, mul(shift, lost))
    }
}

pub type Mat = [[f32; 3]; 3];

pub const IDENTITY: Mat = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn mul(a: Mat, b: Mat) -> Mat {
    let mut m = [[0.0; 3]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    m
}

fn add(a: Mat, b: Mat) -> Mat {
    let mut m = a;
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] += b[i][j];
        }
    }
    m
}

fn sub(a: Mat, b: Mat) -> Mat {
    let mut m = a;
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] -= b[i][j];
        }
    }
    m
}

/// What the screen is drawn through right now.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Filter {
    pub kind: ColorBlind,
    pub simulate: bool,
    pub invert: bool,
}

impl Filter {
    pub fn active(&self) -> bool {
        self.kind != ColorBlind::None || self.invert
    }

    pub fn matrix(&self) -> Mat {
        if self.simulate {
            self.kind.simulation()
        } else {
            self.kind.correction()
        }
    }

    /// The background colour, through the filter (it is not a texture).
    pub fn clear(&self, c: [f32; 4]) -> [f32; 4] {
        let [r, g, b] = self.apply([c[0], c[1], c[2]]);
        [r, g, b, c[3]]
    }

    /// The colour a pixel ends up as (the shader does the same).
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let m = self.matrix();
        let mut out = [0.0; 3];
        for (i, o) in out.iter_mut().enumerate() {
            *o = (m[i][0] * rgb[0] + m[i][1] * rgb[1] + m[i][2] * rgb[2]).clamp(0.0, 1.0);
            if self.invert {
                *o = 1.0 - *o;
            }
        }
        out
    }

    /// A short name for the OSD: "deuteranopia (correct), inverted".
    pub fn label(&self) -> String {
        let t = crate::i18n::t;
        let mut parts = Vec::new();
        if self.kind != ColorBlind::None {
            let mode = t(if self.simulate { "simulate" } else { "correct" });
            parts.push(format!("{} ({mode})", t(self.kind.name())));
        }
        if self.invert {
            parts.push(t("inverted colors").to_string());
        }
        if parts.is_empty() {
            return t("color filter off").to_string();
        }
        parts.join(", ")
    }

    fn uniforms(&self) -> Vec<Uniform<'static>> {
        let m = self.matrix();
        vec![
            Uniform::new("row0", (m[0][0], m[0][1], m[0][2])),
            Uniform::new("row1", (m[1][0], m[1][1], m[1][2])),
            Uniform::new("row2", (m[2][0], m[2][1], m[2][2])),
            Uniform::new("invert", if self.invert { 1.0f32 } else { 0.0 }),
        ]
    }
}

/// Smithay's texture shader with the matrix after the sample. Colours are
/// premultiplied, which a linear matrix keeps; inverting premultiplied rgb is
/// alpha - rgb.
const SHADER: &str = r#"#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

precision mediump float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
varying vec2 v_coords;

#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

uniform vec3 row0;
uniform vec3 row1;
uniform vec3 row2;
uniform float invert;

void main() {
    vec4 color = texture2D(tex, v_coords);
#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0);
#endif
    vec3 c = vec3(dot(row0, color.rgb), dot(row1, color.rgb), dot(row2, color.rgb));
    c = clamp(c, 0.0, color.a);
    if (invert > 0.5) {
        c = vec3(color.a) - c;
    }
    color = vec4(c, color.a) * alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
"#;

thread_local! {
    /// The compiled shader (one renderer per process); Err once it failed.
    static PROGRAM: RefCell<Option<Result<GlesTexProgram, ()>>> = const { RefCell::new(None) };
}

fn program(renderer: &mut GlesRenderer) -> Option<GlesTexProgram> {
    PROGRAM.with(|p| {
        let mut p = p.borrow_mut();
        if p.is_none() {
            let names = [
                UniformName::new("row0", UniformType::_3f),
                UniformName::new("row1", UniformType::_3f),
                UniformName::new("row2", UniformType::_3f),
                UniformName::new("invert", UniformType::_1f),
            ];
            *p = Some(renderer.compile_custom_texture_shader(SHADER, &names).map_err(|e| {
                tracing::warn!("colour filter shader: {e:?}");
            }));
        }
        p.as_ref().and_then(|r| r.as_ref().ok().cloned())
    })
}

/// Wrap every element in the filter (no-op when the filter is off).
pub fn wrap(filter: Filter, renderer: &mut GlesRenderer, elements: Vec<NanElement>) -> Vec<NanElement> {
    if !filter.active() {
        return elements;
    }
    let Some(program) = program(renderer) else { return elements };
    let uniforms = filter.uniforms();
    elements
        .into_iter()
        .map(|e| NanElement::Filtered(Filtered { inner: Box::new(e), program: program.clone(), uniforms: uniforms.clone() }))
        .collect()
}

/// One element drawn through the colour filter.
pub struct Filtered {
    inner: Box<NanElement>,
    program: GlesTexProgram,
    uniforms: Vec<Uniform<'static>>,
}

impl Element for Filtered {
    fn id(&self) -> &Id {
        self.inner.id()
    }
    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }
    fn location(&self, scale: Scale<f64>) -> Point<i32, Physical> {
        self.inner.location(scale)
    }
    fn src(&self) -> Rectangle<f64, BufferCoords> {
        self.inner.src()
    }
    fn transform(&self) -> Transform {
        self.inner.transform()
    }
    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.inner.geometry(scale)
    }
    fn damage_since(&self, scale: Scale<f64>, commit: Option<CommitCounter>) -> DamageSet<i32, Physical> {
        self.inner.damage_since(scale, commit)
    }
    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        self.inner.opaque_regions(scale)
    }
    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }
    fn kind(&self) -> Kind {
        // not the cursor plane: that would skip the shader
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for Filtered {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, BufferCoords>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        frame.override_default_tex_program(self.program.clone(), self.uniforms.clone());
        let r = self.inner.draw(frame, src, dst, damage, opaque_regions);
        frame.clear_tex_program_override();
        r
    }

    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        // direct scan-out would show the buffer unfiltered
        None
    }
}

/// Runtime accessibility state that is not configuration.
#[derive(Default)]
pub struct State {
    /// What was last spoken: (panel, item), so a frame that changes nothing
    /// says nothing.
    pub spoken: Option<(String, String)>,
    /// The on-screen keyboard was opened by a text field (so it also closes
    /// with it); a keyboard opened by hand stays.
    pub osk_auto_opened: bool,
    /// The AT-SPI bridge (Orca and other assistive technologies).
    pub atspi: Option<Atspi>,
    /// The bar, desktop folder or a drawer has the keyboard (mod+F6).
    pub region: Option<crate::keynav::Focus>,
    /// text-input-v3 objects of clients, as far as NaNDE follows them.
    fields: Vec<Field>,
    /// text-inputs NaNDE sent `enter` to itself (Smithay does it only when
    /// an input method runs): (object, surface).
    entered: Vec<(ZwpTextInputV3, WlSurface)>,
}

/// One client text-input: what it asked for, pending until its commit.
struct Field {
    ti: ZwpTextInputV3,
    pending_enable: Option<bool>,
    pending_rect: Option<Rectangle<i32, Logical>>,
    enabled: bool,
}

/// Clients that bound the input-method manager (fcitx5 and the like):
/// while one runs, Smithay does the text-input enter/leave itself.
pub static IME_CLIENTS: std::sync::Mutex<Vec<ClientId>> = std::sync::Mutex::new(Vec::new());

/// A client made an input method.
pub fn note_ime_client(client: &Client) {
    let mut v = IME_CLIENTS.lock().unwrap();
    if !v.contains(&client.id()) {
        v.push(client.id());
    }
}

impl crate::state::Nan {
    /// Apply `[accessibility]` after a (re)load.
    pub fn apply_access(&mut self, old: Option<&crate::config::Config>) {
        let a = self.config.accessibility.clone();
        if old.is_none_or(|o| o.accessibility.filter() != a.filter()) {
            self.set_filter(a.filter());
        }
        if a.atspi && self.access.atspi.is_none() {
            self.access.atspi = Some(Atspi::new());
        } else if !a.atspi {
            self.access.atspi = None;
        }
        if old.is_none_or(|o| o.accessibility.speech != a.speech || o.accessibility.speech_command != a.speech_command) {
            set_speech(a.speech, &a.speech_command);
        }
    }

    pub fn set_filter(&mut self, f: Filter) {
        if f != self.filter {
            self.filter = f;
            self.redraw_all = true;
        }
    }

    /// mod+ctrl+c: the next colour-blind filter (or the one given); kept in
    /// config.toml.
    pub fn color_filter(&mut self, kind: Option<ColorBlind>) {
        let kind = kind.unwrap_or_else(|| self.filter.kind.next());
        let f = Filter { kind, ..self.filter };
        self.set_filter(f);
        self.config.accessibility.color_filter = kind.name().into();
        if let Err(e) = crate::settings::set_value("accessibility.color_filter", kind.name()) {
            tracing::warn!("colour filter: {e}");
        }
        let label = f.label();
        self.osd_text(&label);
    }

    /// mod+ctrl+i: invert all colours; kept in config.toml.
    pub fn invert_colors(&mut self) {
        let f = Filter { invert: !self.filter.invert, ..self.filter };
        self.set_filter(f);
        self.config.accessibility.invert = f.invert;
        if let Err(e) = crate::settings::set_bool("accessibility.invert", f.invert) {
            tracing::warn!("invert colours: {e}");
        }
        let label = f.label();
        self.osd_text(&label);
    }

    /// mod+ctrl+r: speak NaNDE's panels on / off (for this session; the
    /// setting is accessibility.speech).
    pub fn toggle_speech(&mut self) {
        let on = !speech_on();
        set_speech(on, &self.config.accessibility.speech_command);
        self.access.spoken = None;
        let label = crate::i18n::t(if on { "speech on" } else { "speech off" });
        self.osd_text(label);
        if !on {
            // said either way, so turning it off is heard too
            speak(label);
        }
    }
}

// ── AT-SPI: the open panel and its focused item as an accessible tree ──

/// What the tree shows: the open panel's name and its focused item.
type Snapshot = Option<(String, String)>;

pub struct Atspi {
    adapter: accesskit_unix::Adapter,
    shared: std::sync::Arc<std::sync::Mutex<Snapshot>>,
}

struct Initial(std::sync::Arc<std::sync::Mutex<Snapshot>>);
impl accesskit::ActivationHandler for Initial {
    fn request_initial_tree(&mut self) -> Option<accesskit::TreeUpdate> {
        Some(tree(&self.0.lock().unwrap()))
    }
}
struct NoActions;
impl accesskit::ActionHandler for NoActions {
    fn do_action(&mut self, _request: accesskit::ActionRequest) {}
}
struct Quiet;
impl accesskit::DeactivationHandler for Quiet {
    fn deactivate_accessibility(&mut self) {}
}

const ROOT: accesskit::NodeId = accesskit::NodeId(1);
const PANEL: accesskit::NodeId = accesskit::NodeId(2);

/// A node id per item text: a new item is a new node, so the screen reader
/// hears a focus change.
fn item_id(text: &str) -> accesskit::NodeId {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    accesskit::NodeId(16 + (h.finish() >> 8))
}

/// The whole tree: the NaNDE window, the open panel (a dialog) and its
/// focused item (a list item), which has the focus.
pub fn tree(snap: &Snapshot) -> accesskit::TreeUpdate {
    use accesskit::{Node, Role, TreeId, TreeInfo, TreeUpdate};
    let mut root = Node::new(Role::Window);
    root.set_label("NaNDE");
    let mut nodes = Vec::new();
    let mut focus = ROOT;
    if let Some((panel, item)) = snap {
        root.set_children(vec![PANEL]);
        let mut p = Node::new(Role::Dialog);
        p.set_label(panel.clone());
        focus = PANEL;
        if !item.is_empty() {
            let id = item_id(item);
            let mut i = Node::new(Role::ListItem);
            i.set_label(item.clone());
            p.set_children(vec![id]);
            nodes.push((id, i));
            focus = id;
        }
        nodes.push((PANEL, p));
    }
    nodes.push((ROOT, root));
    let mut info = TreeInfo::new(ROOT);
    info.toolkit_name = Some("NaNDE".into());
    info.toolkit_version = Some(env!("CARGO_PKG_VERSION").into());
    TreeUpdate { nodes, tree: Some(info), tree_id: TreeId::ROOT, focus }
}

impl Atspi {
    pub fn new() -> Self {
        let shared = std::sync::Arc::new(std::sync::Mutex::new(None));
        let adapter = accesskit_unix::Adapter::new(Initial(shared.clone()), NoActions, Quiet);
        Atspi { adapter, shared }
    }

    /// A panel opened, closed or moved its focus.
    pub fn show(&mut self, snap: Snapshot) {
        let open = snap.is_some();
        *self.shared.lock().unwrap() = snap.clone();
        self.adapter.update_if_active(|| tree(&snap));
        self.adapter.update_window_focus_state(open);
    }
}

// ── speech ──

static SPEECH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SPEECH_COMMAND: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static SPEAKER: std::sync::Mutex<Option<std::sync::mpsc::Sender<(String, String)>>> = std::sync::Mutex::new(None);

pub fn speech_on() -> bool {
    SPEECH.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_speech(on: bool, command: &str) {
    SPEECH.store(on, std::sync::atomic::Ordering::Relaxed);
    *SPEECH_COMMAND.lock().unwrap() = command.to_string();
}

/// Speak a line if speech is on.
pub fn say(text: &str) {
    if speech_on() {
        speak(text);
    }
}

/// Hand a line to the speech thread; it cuts off what is still being said.
pub fn speak(text: &str) {
    let text = clean(text);
    if text.is_empty() {
        return;
    }
    let mut cmd = SPEECH_COMMAND.lock().unwrap().clone();
    if cmd.trim().is_empty() {
        cmd = "spd-say".into();
    }
    let mut speaker = SPEAKER.lock().unwrap();
    if speaker.is_none() {
        let (tx, rx) = std::sync::mpsc::channel::<(String, String)>();
        if std::thread::Builder::new().name("speech".into()).spawn(move || speech_thread(rx)).is_ok() {
            *speaker = Some(tx);
        }
    }
    if let Some(tx) = speaker.as_ref() {
        let _ = tx.send((cmd, text));
    }
}

/// Text as it should be read: frame and marker glyphs out, check boxes as
/// words, runs of spaces as one.
pub fn clean(text: &str) -> String {
    let t = crate::i18n::t;
    let text = text
        .replace("[x]", &format!(" {} ", t("checked")))
        .replace("[ ]", &format!(" {} ", t("not checked")))
        .replace("< ", " ")
        .replace(" >", " ");
    let kept: String = text
        .chars()
        .map(|c| match c {
            // box drawing, blocks, arrows used as markers
            '\u{2500}'..='\u{259f}' | '▸' | '▾' | '►' | '●' | '○' | '·' | '›' | '»' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let mut out = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    // a leading "> " marks the selection in some lists
    if let Some(rest) = out.strip_prefix("> ") {
        out = rest.to_string();
    }
    out
}

// ── what NaNDE's own panels have in focus ──

/// The focused row of a composed panel grid: the widest run of inverted
/// cells (dark text on a light or coloured bar), as every NaNDE list draws
/// its selection. Its cells and its text.
pub fn focused_row(g: &crate::grid::Grid) -> Option<(crate::grid::CellRect, String)> {
    let bg = crate::desktop::BG;
    let mut best: Option<(crate::grid::CellRect, String)> = None;
    for y in 0..g.rows {
        let mut x = 0;
        while x < g.cols {
            let inverted = |x: i32| {
                let c = &g.cells[(y * g.cols + x) as usize];
                !c.clear && c.bg != bg && (c.fg == bg || c.ch == ' ')
            };
            if !inverted(x) {
                x += 1;
                continue;
            }
            let start = x;
            while x < g.cols && inverted(x) {
                x += 1;
            }
            let w = x - start;
            let text: String = (start..x).map(|cx| g.cells[(y * g.cols + cx) as usize].ch).collect();
            if w >= 4 && !text.trim().is_empty() && best.as_ref().is_none_or(|(r, _)| w > r.w) {
                best = Some((crate::grid::CellRect::new(start, y, w, 1), text));
            }
        }
    }
    best
}

impl crate::state::Nan {
    /// The panel that takes the keys now, in the order the keyboard asks them.
    pub fn open_panel(&self) -> Option<crate::guard::Panel> {
        use crate::guard::Panel as P;
        Some(if self.launcher.is_some() {
            P::Launcher
        } else if self.switcher.is_some() {
            P::Switcher
        } else if self.overview.is_some() {
            P::Overview
        } else if self.displays.is_some() {
            P::Displays
        } else if self.tasks.is_some() {
            P::Tasks
        } else if self.image_view.is_some() {
            P::ImageView
        } else if self.editor.is_some() {
            P::Editor
        } else if self.files.is_some() {
            P::Files
        } else if self.settings.is_some() {
            P::Settings
        } else if self.power.is_some() {
            P::Power
        } else if self.net_panel.is_some() {
            P::Net
        } else if self.center.is_some() {
            P::Center
        } else if self.clip_panel.is_some() {
            P::Clipboard
        } else if self.drop.is_some() {
            P::Drop
        } else if self.tray_menu.is_some() {
            P::Tray
        } else if self.clock_panel.is_some() {
            P::Clocks
        } else if self.kanban.is_some() {
            P::Kanban
        } else if self.reminders.is_some() {
            P::Reminders
        } else if self.calendar.is_some() {
            P::Calendar
        } else if self.dashboard {
            P::Dashboard
        } else if self.weather_panel {
            P::Weather
        } else if self.help {
            P::Help
        } else {
            return None;
        })
    }

    /// After screen `si`'s overlay was composed: say what came into focus,
    /// and let the magnifier follow it.
    pub fn observe_panels(&mut self, si: usize, overlay: Option<&crate::grid::Grid>, desktop: Option<&crate::grid::Grid>) {
        if si != self.active {
            return;
        }
        let (name, row) = match (self.open_panel(), self.access.region) {
            (Some(panel), _) => {
                // the editor's inverted cells are its cursor and selection, not a row
                let row = if panel == crate::guard::Panel::Editor { None } else { overlay.and_then(focused_row) };
                (crate::i18n::t(panel.name()).to_string(), row)
            }
            (None, Some(f)) => {
                let row = self.region_rect(si).zip(desktop).map(|(r, g)| {
                    let text: String = (r.x..r.x + r.w).filter(|x| *x >= 0 && *x < g.cols && r.y < g.rows).map(|x| g.cells[(r.y * g.cols + x) as usize].ch).collect();
                    (r, text)
                });
                // a bar item says what it is (its text may be a symbol)
                let row = match (f.region, row) {
                    (crate::keynav::Region::Bar, Some((r, text))) => match self.bar_items().get(f.item) {
                        Some(h) => Some((r, format!("{}: {text}", crate::keynav::bar_label(h.2)))),
                        None => Some((r, text)),
                    },
                    (_, row) => row,
                };
                (crate::i18n::t(f.region.name()).to_string(), row)
            }
            (None, None) => {
                if self.access.spoken.take().is_some() {
                    if let Some(a) = self.access.atspi.as_mut() {
                        a.show(None);
                    }
                }
                return;
            }
        };
        let item = row.as_ref().map(|(_, t)| clean(t)).unwrap_or_default();
        let now = (name.clone(), item.clone());
        if self.access.spoken.as_ref() == Some(&now) {
            return;
        }
        let new_panel = self.access.spoken.as_ref().is_none_or(|(p, _)| *p != name);
        self.access.spoken = Some(now);
        if let Some(a) = self.access.atspi.as_mut() {
            a.show(Some((name.clone(), item.clone())));
        }
        if speech_on() {
            let line = if new_panel && !item.is_empty() { format!("{name}. {item}") } else if new_panel { name } else { item };
            speak(&line);
        }
        if let Some((r, _)) = row {
            if self.zoom > 1.0 && self.config.accessibility.magnifier_follow {
                let s = &self.screens[si];
                let (cw, ch) = (self.cell_w as f64, self.cell_h as f64);
                // the start of the row's text, where reading begins
                let x = s.origin.x as f64 + (r.x as f64 + (r.w as f64).min(12.0)) * cw;
                let y = s.origin.y as f64 + (r.y as f64 + 0.5) * ch;
                self.zoom_at = Some((x, y).into());
            }
        }
    }
}

// ── text fields: the on-screen keyboard opens for them, the magnifier follows the caret ──

impl crate::state::Nan {
    fn ime_running(&self) -> bool {
        let dh = self.display_handle.backend_handle();
        let mut v = IME_CLIENTS.lock().unwrap();
        v.retain(|c| dh.get_client_credentials(c.clone()).is_ok());
        !v.is_empty()
    }

    /// Whether NaNDE wants to hear about text fields at all.
    fn follows_fields(&self) -> bool {
        let a = &self.config.accessibility;
        a.osk_auto || a.magnifier_follow
    }

    /// Keyboard focus moved (or a text-input appeared): tell text-inputs
    /// about it when no input method does, so clients report their fields.
    pub fn text_input_sync(&mut self) {
        let focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        self.text_input_sync_to(focus.as_ref());
    }

    /// As text_input_sync, with the focus given (inside focus_changed the
    /// keyboard is locked: asking it would deadlock).
    fn text_input_sync_to(&mut self, focus: Option<&WlSurface>) {
        let want = self.follows_fields() && !self.ime_running();
        let entered = std::mem::take(&mut self.access.entered);
        let mut keep = Vec::new();
        for (ti, surface) in entered {
            if !ti.is_alive() {
                continue;
            }
            if want && focus == Some(&surface) {
                keep.push((ti, surface));
            } else if surface.is_alive() {
                ti.leave(&surface);
                ti.done(0);
            }
        }
        if want {
            self.seat.text_input().with_focused_text_input(|ti, surface| {
                if !keep.iter().any(|(t, _)| t == ti) {
                    ti.enter(surface);
                    keep.push((ti.clone(), surface.clone()));
                }
            });
        }
        self.access.entered = keep;
    }

    /// A text-input request, seen before Smithay handles it.
    pub fn text_input_request(&mut self, ti: &ZwpTextInputV3, request: &zwp_text_input_v3::Request) {
        use zwp_text_input_v3::Request as R;
        let at = match self.access.fields.iter().position(|f| f.ti == *ti) {
            Some(i) => i,
            None => {
                self.access.fields.push(Field { ti: ti.clone(), pending_enable: None, pending_rect: None, enabled: false });
                self.access.fields.len() - 1
            }
        };
        match request {
            R::Enable => {
                let f = &mut self.access.fields[at];
                f.pending_enable = Some(true);
                // enable resets the state, the caret included
                f.pending_rect = None;
            }
            R::Disable => self.access.fields[at].pending_enable = Some(false),
            R::SetCursorRectangle { x, y, width, height } => {
                self.access.fields[at].pending_rect = Some(Rectangle::new((*x, *y).into(), (*width, *height).into()));
            }
            R::Commit => {
                let f = &mut self.access.fields[at];
                let was = f.enabled;
                if let Some(e) = f.pending_enable.take() {
                    f.enabled = e;
                }
                let now = f.enabled;
                let rect = f.pending_rect.take();
                if now && !was {
                    self.field_focused(true);
                } else if was && !now {
                    self.field_focused(false);
                }
                if let (true, Some(r)) = (now, rect) {
                    self.caret_moved(ti, r);
                }
            }
            _ => {}
        }
    }

    pub fn text_input_gone(&mut self, ti: &ZwpTextInputV3) {
        let enabled = self.access.fields.iter().any(|f| f.ti == *ti && f.enabled);
        self.access.fields.retain(|f| f.ti != *ti && f.ti.is_alive());
        self.access.entered.retain(|(t, _)| t != ti);
        if enabled {
            self.field_focused(false);
        }
    }

    /// A text field got (true) or lost (false) the focus.
    fn field_focused(&mut self, on: bool) {
        tracing::info!("text field {}", if on { "focused" } else { "left" });
        if !self.config.accessibility.osk_auto {
            return;
        }
        if on {
            if self.osk.is_none() {
                self.toggle_osk();
                self.access.osk_auto_opened = true;
            }
            return;
        }
        if !self.access.osk_auto_opened {
            return;
        }
        // moving from one field to the next disables and enables again:
        // close only if no field is back a moment later
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        let _ = self.loop_handle.insert_source(Timer::from_duration(std::time::Duration::from_millis(400)), |_, _, state: &mut crate::state::Nan| {
            let any = state.access.fields.iter().any(|f| f.enabled && f.ti.is_alive());
            if !any && state.access.osk_auto_opened && state.osk.is_some() {
                state.toggle_osk();
            }
            if !any {
                state.access.osk_auto_opened = false;
            }
            TimeoutAction::Drop
        });
    }

    /// The text cursor of the focused field moved (surface-local rectangle).
    fn caret_moved(&mut self, ti: &ZwpTextInputV3, r: Rectangle<i32, Logical>) {
        if !self.config.accessibility.magnifier_follow {
            return;
        }
        let Some(focus) = self.seat.get_keyboard().and_then(|k| k.current_focus()) else { return };
        if !focus.id().same_client_as(&ti.id()) {
            return;
        }
        let Some(origin) = self.surface_origin(&focus) else { return };
        let c = r.loc.to_f64() + Point::from((r.size.w as f64 / 2.0, r.size.h as f64 / 2.0));
        self.zoom_at = Some(origin + c);
    }

    /// The keyboard focus moved to another window: the magnifier follows
    /// (unless the pointer is already over it: then it was a click).
    pub fn access_focus_changed(&mut self, focused: Option<&WlSurface>) {
        self.text_input_sync_to(focused);
        if self.zoom <= 1.0 || !self.config.accessibility.magnifier_follow {
            return;
        }
        let Some(w) = focused.and_then(|s| self.find_window(s)).map(|(_, w)| w) else { return };
        let Some(geo) = self.space.element_geometry(&w) else { return };
        if geo.to_f64().contains(self.pointer_loc) {
            return;
        }
        self.zoom_at = Some(geo.loc.to_f64() + Point::from((geo.size.w as f64 / 2.0, geo.size.h as f64 / 2.0)));
    }

    /// Where the magnifier is centred: the keyboard's place when it follows
    /// the keyboard, else the pointer.
    pub fn zoom_center(&self) -> Point<f64, Logical> {
        match self.zoom_at {
            Some(p) if self.config.accessibility.magnifier_follow => p,
            _ => self.pointer_loc,
        }
    }
}

/// Speaks one line at a time; a newer line replaces the ones still queued and
/// cancels the one being said.
fn speech_thread(rx: std::sync::mpsc::Receiver<(String, String)>) {
    use std::process::{Command, Stdio};
    let lang = crate::i18n::code();
    while let Ok(mut job) = rx.recv() {
        while let Ok(newer) = rx.try_recv() {
            job = newer;
        }
        let (cmd, text) = job;
        let mut words = cmd.split_whitespace();
        let Some(prog) = words.next() else { continue };
        let args: Vec<&str> = words.collect();
        let spd = std::path::Path::new(prog).file_name().is_some_and(|n| n == "spd-say");
        if spd {
            // stop what is being said, then say the new line
            let _ = Command::new(prog).arg("-C").stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
        let mut c = Command::new(prog);
        c.args(&args);
        if spd && !lang.is_empty() {
            c.args(["-l", &lang]);
        }
        c.arg("--").arg(&text).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        if let Err(e) = c.status() {
            tracing::warn!("speech ({prog}): {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.02)
    }

    #[test]
    fn grey_stays_grey() {
        // every row of the simulation and correction matrices sums to ~1,
        // so neutral colours pass unchanged
        for kind in ColorBlind::ALL {
            for simulate in [false, true] {
                let f = Filter { kind, simulate, invert: false };
                for v in [0.0, 0.5, 1.0] {
                    assert!(close(f.apply([v, v, v]), [v, v, v]), "{kind:?} sim={simulate} {:?}", f.apply([v, v, v]));
                }
            }
        }
    }

    #[test]
    fn invert_flips() {
        let f = Filter { kind: ColorBlind::None, simulate: false, invert: true };
        assert!(close(f.apply([1.0, 0.0, 0.2]), [0.0, 1.0, 0.8]));
        assert!(f.active());
        assert!(!Filter::default().active());
    }

    #[test]
    fn simulation_merges_red_and_green() {
        // a deuteranope cannot tell pure red from a dark yellow-green apart
        // as well as a normal eye: the red-green difference shrinks
        let f = Filter { kind: ColorBlind::Deuteranopia, simulate: true, invert: false };
        let (r, g) = (f.apply([1.0, 0.0, 0.0]), f.apply([0.0, 1.0, 0.0]));
        let d = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).abs() + (a[1] - b[1]).abs() + (a[2] - b[2]).abs();
        assert!(d(r, g) < d([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]));
    }

    #[test]
    fn correction_moves_red_into_blue() {
        // daltonized red gains blue, so it differs from green on a channel
        // a protanope still sees
        let f = Filter { kind: ColorBlind::Protanopia, simulate: false, invert: false };
        let red = f.apply([1.0, 0.0, 0.0]);
        assert!(red[2] > 0.3, "{red:?}");
    }

    #[test]
    fn the_selected_row_is_found_and_read() {
        use crate::grid::{CellRect, Grid};
        let mut g = Grid::transparent(60, 20);
        let r = crate::ui::open(&mut g, 40, 10, 20, 5, "power", crate::desktop::FG).unwrap();
        let (fg, bg) = crate::ui::row(&mut g, r, r.y + 3, true);
        g.text(r.x + 3, r.y + 3, "> lock   [l]", fg, bg, r.x + r.w - 2);
        g.text(r.x + 3, r.y + 2, "log out", crate::desktop::FG, None, r.x + r.w - 2);
        let (cells, text) = focused_row(&g).expect("a selected row");
        assert_eq!(cells, CellRect::new(r.x + 1, r.y + 3, r.w - 2, 1));
        assert_eq!(clean(&text), "lock [l]");
        // nothing selected: nothing found
        let mut g = Grid::transparent(60, 20);
        crate::ui::open(&mut g, 40, 10, 20, 5, "power", crate::desktop::FG).unwrap();
        assert!(focused_row(&g).is_none());
    }

    #[test]
    fn clean_reads_check_boxes_and_drops_frames() {
        assert_eq!(clean("│ invert colors      [x] on │"), "invert colors checked on");
        assert_eq!(clean("theme   < nan >"), "theme nan");
    }

    #[test]
    fn the_accessible_tree_focuses_the_item() {
        let t = tree(&None);
        assert_eq!(t.focus, ROOT);
        let t = tree(&Some(("settings".into(), "theme nan".into())));
        assert_eq!(t.focus, item_id("theme nan"));
        assert_eq!(t.nodes.len(), 3);
        let t = tree(&Some(("weather".into(), String::new())));
        assert_eq!(t.focus, PANEL);
    }

    #[test]
    fn config_checks() {
        let mut a = Accessibility::default();
        assert!(a.check().is_ok());
        a.color_filter = "purple".into();
        assert!(a.check().is_err());
        a.color_filter = "tritanopia".into();
        a.filter_mode = "simulate".into();
        assert!(a.check().is_ok());
        assert_eq!(a.filter(), Filter { kind: ColorBlind::Tritanopia, simulate: true, invert: false });
        assert_eq!(ColorBlind::None.next(), ColorBlind::Protanopia);
        assert_eq!(ColorBlind::Tritanopia.next(), ColorBlind::None);
    }
}
