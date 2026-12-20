//! The app filter: ordinary windows drawn as if they ran in a terminal.
//! `general.app_filter`:
//! - "dots": every cell split into 2x4 dots, each in the colour under it
//!   and bigger where it is brighter (halftone);
//! - "phosphor": colours mapped onto the theme's ramp (background, accent,
//!   text) with ordered dithering and faint scanlines; text stays readable;
//! - "ascii": every grid cell becomes one character (` .:-=+*#%@`) by the
//!   brightness under it, in the colour under it, as real ASCII art (small
//!   text no longer reads);
//! - "off" (default).
//! `general.filter_skip` lists app ids drawn as they are ("mpv, gimp");
//! the `filter_window` action adds or removes the focused app for the session.
//!
//! A texture shader replaces smithay's default one while a window's
//! surfaces are drawn ([`Filtered`]). Changing the mode gives the windows'
//! elements new ids, so the damage tracker redraws them whole.

use std::cell::RefCell;
use std::collections::HashMap;

use smithay::backend::renderer::element::{Element, Id, Kind, RenderElement, UnderlyingStorage};
use smithay::backend::renderer::gles::{GlesError, GlesFrame, GlesRenderer, GlesTexProgram, Uniform, UniformName, UniformType};
use smithay::backend::renderer::utils::{CommitCounter, DamageSet, OpaqueRegions};
use smithay::utils::{Buffer as BufferCoords, Physical, Point, Rectangle, Scale, Transform};

const SHADER: &str = r#"#version 100

//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif
#extension GL_OES_standard_derivatives : enable

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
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

uniform float u_mode;
uniform vec2 u_cell;
uniform float u_height;
uniform vec3 u_dark;
uniform vec3 u_mid;
uniform vec3 u_bright;

vec3 ramp(float l) {
    return l < 0.5 ? mix(u_dark, u_mid, l * 2.0) : mix(u_mid, u_bright, l * 2.0 - 1.0);
}

// premultiplied in, plain brightness out
float luma(vec4 c) {
    vec3 rgb = c.a > 0.001 ? c.rgb / c.a : vec3(0.0);
    return dot(rgb, vec3(0.299, 0.587, 0.114));
}

// premultiplied in, plain colour out
vec3 plain(vec4 c) {
    return c.a > 0.001 ? c.rgb / c.a : vec3(0.0);
}

// the hue kept, brought up so that dim colours still show on the dark ground
vec3 vivid(vec3 c, float l) {
    float m = max(max(c.r, c.g), c.b);
    vec3 hue = m > 0.001 ? c / m : vec3(1.0);
    vec3 grey = vec3(dot(hue, vec3(0.299, 0.587, 0.114)));
    return mix(grey, hue, 1.15) * mix(0.5, 1.0, l);
}

float bayer2(vec2 a) { a = floor(a); return fract(dot(a, vec2(0.5, a.y * 0.75))); }
float bayer4(vec2 a) { return bayer2(0.5 * a) * 0.25 + bayer2(a); }

// a 4x6 glyph, rows top to bottom, 4 bits each, the top-left bit highest
float glyph(float n, vec2 p) {
    vec2 q = floor(p * vec2(4.0, 6.0));
    float bit = (5.0 - q.y) * 4.0 + (3.0 - q.x);
    return mod(floor(n / exp2(bit)), 2.0);
}

float ramp_glyph(float i) {
    if (i < 0.5) return 0.0;        // ' '
    if (i < 1.5) return 64.0;       // .
    if (i < 2.5) return 262208.0;   // :
    if (i < 3.5) return 3584.0;     // -
    if (i < 4.5) return 57568.0;    // =
    if (i < 5.5) return 320512.0;   // +
    if (i < 6.5) return 674304.0;   // *
    if (i < 7.5) return 11513760.0; // #
    if (i < 8.5) return 9512073.0;  // %
    return 6929287.0;               // @
}

void main() {
    vec4 color = texture2D(tex, v_coords);
#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0);
#endif
    vec2 frag = gl_FragCoord.xy;
    float a = color.a;
    vec3 rgb;
    if (u_mode > 2.5) {
        // dots: each cell split 2x4 (braille density); every dot in the
        // colour under it, bigger where it is brighter (halftone)
        vec2 pos = vec2(frag.x, u_height - frag.y);
        vec2 pitch = u_cell / vec2(2.0, 4.0);
        vec2 dcell = floor(pos / pitch);
        vec2 d = (dcell + 0.5) * pitch - pos;
        vec2 c = v_coords + dFdx(v_coords) * d.x - dFdy(v_coords) * d.y;
        vec4 s = texture2D(tex, c);
#if defined(NO_ALPHA)
        s.a = 1.0;
#endif
        vec3 src = clamp(plain(s), 0.0, 1.0);
        float l = dot(src, vec3(0.299, 0.587, 0.114));
        vec3 sat = clamp(mix(vec3(l), src, 1.25), 0.0, 1.0);
        float unit = min(pitch.x, pitch.y);
        float dist = length(d) / unit;
        float radius = mix(0.2, 0.56, l);
        float on = 1.0 - smoothstep(radius - 0.5 / unit, radius + 0.5 / unit, dist);
        rgb = mix(u_dark, sat, on);
        a = s.a;
    } else if (u_mode > 1.5) {
        // the desktop grid's cell this pixel is in (counted from the top),
        // sampled around its centre
        vec2 pos = vec2(frag.x, u_height - frag.y);
        vec2 cell = floor(pos / u_cell);
        vec2 d = (cell + 0.5) * u_cell - pos;
        vec2 dx = dFdx(v_coords);
        vec2 dy = dFdy(v_coords);
        vec2 c = v_coords + dx * d.x - dy * d.y;
        vec2 ox = dx * u_cell.x * 0.25;
        vec2 oy = dy * u_cell.y * 0.25;
        vec4 s0 = texture2D(tex, c + ox + oy);
        vec4 s1 = texture2D(tex, c - ox + oy);
        vec4 s2 = texture2D(tex, c + ox - oy);
        vec4 s3 = texture2D(tex, c - ox - oy);
        float l = (luma(s0) + luma(s1) + luma(s2) + luma(s3)) * 0.25;
        vec3 avg = (plain(s0) + plain(s1) + plain(s2) + plain(s3)) * 0.25;
        a = max(max(s0.a, s1.a), max(s2.a, s3.a));
#if defined(NO_ALPHA)
        a = 1.0;
#endif
        vec2 p = (pos - cell * u_cell) / u_cell;
        vec2 g = (p - vec2(0.12, 0.14)) / vec2(0.76, 0.72);
        float on = 0.0;
        if (g.x >= 0.0 && g.x < 1.0 && g.y >= 0.0 && g.y < 1.0) {
            on = glyph(ramp_glyph(floor(clamp(l, 0.0, 0.999) * 10.0)), g);
        }
        // the character in the colour under it
        rgb = mix(u_dark, vivid(avg, l), on);
    } else {
        float l = luma(color);
        float levels = 8.0;
        l = clamp(floor(l * levels + bayer4(frag) * 0.999) / levels, 0.0, 1.0);
        rgb = ramp(l);
        // scanlines: every other pixel row a little darker
        rgb *= mod(floor(frag.y), 2.0) < 1.0 ? 0.84 : 1.0;
    }
    color = vec4(rgb * a, a) * alpha;

#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif

    gl_FragColor = color;
}
"#;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Dots,
    Ascii,
    Phosphor,
}

impl Mode {
    pub fn from_config(s: Option<&str>) -> Option<Mode> {
        match s.unwrap_or("off") {
            "dots" => Some(Mode::Dots),
            "phosphor" => Some(Mode::Phosphor),
            "ascii" => Some(Mode::Ascii),
            _ => None,
        }
    }
}

/// The compiled shader, kept with the renderer's context (one per GPU).
struct Program(Option<GlesTexProgram>);

fn program(renderer: &mut GlesRenderer) -> Option<GlesTexProgram> {
    if renderer.egl_context().user_data().get::<Program>().is_none() {
        let names = [
            UniformName::new("u_mode", UniformType::_1f),
            UniformName::new("u_cell", UniformType::_2f),
            UniformName::new("u_height", UniformType::_1f),
            UniformName::new("u_dark", UniformType::_3f),
            UniformName::new("u_mid", UniformType::_3f),
            UniformName::new("u_bright", UniformType::_3f),
        ];
        let p = match renderer.compile_custom_texture_shader(SHADER, &names) {
            Ok(p) => Some(p),
            Err(e) => {
                tracing::warn!("app filter shader: {e:?}");
                None
            }
        };
        renderer.egl_context().user_data().insert_if_missing(|| Program(p));
    }
    renderer.egl_context().user_data().get::<Program>().and_then(|p| p.0.clone())
}

/// What one frame's filtered windows share.
#[derive(Clone)]
pub struct Setup {
    program: GlesTexProgram,
    uniforms: Vec<Uniform<'static>>,
    /// grows one cell's worth of damage on each side (ascii: cells
    /// depend on their whole area)
    pad: i32,
}

/// Ids for the filtered elements, renewed when the mode changes.
#[derive(Default)]
pub struct Ids {
    key: Option<u64>,
    map: HashMap<Id, Id>,
}

impl Ids {
    pub fn reset(&mut self) {
        self.key = None;
        self.map.clear();
    }

    fn get(&mut self, inner: &Id) -> Id {
        // old surfaces' entries: start over now and then (one full redraw)
        if self.map.len() > 1024 {
            self.map.clear();
        }
        self.map.entry(inner.clone()).or_insert_with(Id::new).clone()
    }
}

fn rgb(c: crate::grid::Rgb) -> (f32, f32, f32) {
    let c = crate::theme::map(c);
    (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0)
}

/// The frame's setup for `mode` at the screen's cell size and height
/// (physical pixels).
pub fn setup(renderer: &mut GlesRenderer, mode: Mode, cell: (f64, f64), height: f64, ids: &RefCell<Ids>) -> Option<Setup> {
    use crate::desktop::{ACCENT, BG, FG};
    use std::hash::{Hash, Hasher};
    let program = program(renderer)?;
    // what the picture depends on: new ids (a full redraw) when it changes
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (mode as u8, crate::theme::map(BG), crate::theme::map(ACCENT), crate::theme::map(FG), cell.0.to_bits(), cell.1.to_bits(), height.to_bits()).hash(&mut h);
    let key = h.finish();
    {
        let mut ids = ids.borrow_mut();
        if ids.key != Some(key) {
            ids.key = Some(key);
            ids.map.clear();
        }
    }
    let uniforms = vec![
        Uniform::new("u_mode", match mode {
            Mode::Phosphor => 1.0f32,
            Mode::Ascii => 2.0,
            Mode::Dots => 3.0,
        }),
        Uniform::new("u_cell", (cell.0.max(2.0) as f32, cell.1.max(2.0) as f32)),
        Uniform::new("u_height", height as f32),
        Uniform::new("u_dark", rgb(BG)),
        Uniform::new("u_mid", rgb(ACCENT)),
        Uniform::new("u_bright", rgb(FG)),
    ];
    let pad = if mode == Mode::Phosphor { 0 } else { cell.0.max(cell.1).ceil() as i32 };
    Some(Setup { program, uniforms, pad })
}

/// An element drawn through the filter shader.
pub struct Filtered<E> {
    inner: E,
    id: Id,
    setup: Setup,
}

impl<E: Element> Filtered<E> {
    pub fn new(inner: E, setup: &Setup, ids: &RefCell<Ids>) -> Self {
        let id = ids.borrow_mut().get(inner.id());
        Filtered { inner, id, setup: setup.clone() }
    }
}

impl<E: Element> Element for Filtered<E> {
    fn id(&self) -> &Id {
        &self.id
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
        let d = self.inner.damage_since(scale, commit);
        if self.setup.pad == 0 {
            return d;
        }
        // whole cells: the damage grown by a cell, kept inside the element
        let size = self.inner.geometry(scale).size;
        let full = Rectangle::from_size(size);
        let p = self.setup.pad;
        DamageSet::from_slice(
            &d.iter()
                .filter_map(|r| Rectangle::new((r.loc.x - p, r.loc.y - p).into(), (r.size.w + 2 * p, r.size.h + 2 * p).into()).intersection(full))
                .collect::<Vec<_>>(),
        )
    }
    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        self.inner.opaque_regions(scale)
    }
    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }
    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl<E: RenderElement<GlesRenderer>> RenderElement<GlesRenderer> for Filtered<E> {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        src: Rectangle<f64, BufferCoords>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        frame.override_default_tex_program(self.setup.program.clone(), self.setup.uniforms.clone());
        let r = self.inner.draw(frame, src, dst, damage, opaque_regions);
        frame.clear_tex_program_override();
        r
    }

    /// Never scanned out directly: that would skip the shader.
    fn underlying_storage(&self, _renderer: &mut GlesRenderer) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

/// Whether `app_id` is drawn through the filter.
pub fn applies(app_id: &str, skip_config: Option<&str>, skip_session: &std::collections::HashSet<String>) -> bool {
    let id = app_id.to_lowercase();
    if skip_session.contains(&id) {
        return false;
    }
    !skip_config.unwrap_or("").split([',', ' ']).map(|s| s.trim().to_lowercase()).any(|s| !s.is_empty() && s == id)
}

impl crate::state::Nan {
    /// off, dots, ascii, phosphor, off (for the session; settings keep it)
    pub fn cycle_app_filter(&mut self) {
        let next = match Mode::from_config(self.config.general.app_filter.as_deref()) {
            None => "dots",
            Some(Mode::Dots) => "ascii",
            Some(Mode::Ascii) => "phosphor",
            Some(Mode::Phosphor) => "off",
        };
        self.config.general.app_filter = Some(next.to_string());
        self.osd_text(&crate::i18n::tf("app filter: {}", &[crate::i18n::t(next)]));
    }

    pub fn toggle_filter_window(&mut self) {
        let Some(w) = self.ws().focused().cloned() else { return };
        let id = crate::state::window_app_id(&w).to_lowercase();
        if id.is_empty() {
            return;
        }
        if !self.filter_skip.remove(&id) {
            self.filter_skip.insert(id.clone());
        }
        // its elements change kind: drawn again whole
        self.filter_ids.borrow_mut().reset();
        let on = !self.filter_skip.contains(&id);
        self.osd_text(&crate::i18n::tf(if on { "{}: filtered" } else { "{}: unfiltered" }, &[&id]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_and_skips() {
        assert_eq!(Mode::from_config(None), None);
        assert_eq!(Mode::from_config(Some("ascii")), Some(Mode::Ascii));
        assert_eq!(Mode::from_config(Some("phosphor")), Some(Mode::Phosphor));
        assert_eq!(Mode::from_config(Some("dots")), Some(Mode::Dots));
        let none = std::collections::HashSet::new();
        assert!(applies("firefox", Some("mpv, gimp"), &none));
        assert!(!applies("MPV", Some("mpv, gimp"), &none));
        assert!(!applies("gimp", Some("mpv,gimp"), &none));
        let session: std::collections::HashSet<String> = ["firefox".to_string()].into();
        assert!(!applies("firefox", None, &session));
    }
}
