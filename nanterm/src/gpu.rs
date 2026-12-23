//! Drawing with the GPU: EGL + OpenGL ES 2 on the Wayland surface.
//!
//! The libraries (libEGL, libGLESv2, libwayland-egl) are opened at run time,
//! so nanterm still starts where they are missing and draws in software.
//! A frame is a list of textured quads in three layers (cell backgrounds,
//! glyphs, then lines, cursors and ligatures) plus the pictures' pieces; the
//! glyphs come from [`crate::font::Font`] (so ligatures, colour emoji and
//! fallback fonts look as in software) into one atlas texture.

use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::Arc;

use crate::font::Glyph;
use crate::graphics::Image;

type EglDisplay = *mut c_void;
type EglConfig = *mut c_void;
type EglContext = *mut c_void;
type EglSurface = *mut c_void;
type EglInt = i32;
type EglBool = u32;
type GlUint = u32;
type GlInt = i32;
type GlEnum = u32;

// EGL
const EGL_NONE: EglInt = 0x3038;
const EGL_RED_SIZE: EglInt = 0x3024;
const EGL_GREEN_SIZE: EglInt = 0x3023;
const EGL_BLUE_SIZE: EglInt = 0x3022;
const EGL_ALPHA_SIZE: EglInt = 0x3021;
const EGL_SURFACE_TYPE: EglInt = 0x3033;
const EGL_WINDOW_BIT: EglInt = 0x0004;
const EGL_RENDERABLE_TYPE: EglInt = 0x3040;
const EGL_OPENGL_ES2_BIT: EglInt = 0x0004;
const EGL_CONTEXT_CLIENT_VERSION: EglInt = 0x3098;
const EGL_OPENGL_ES_API: u32 = 0x30A0;
const EGL_PLATFORM_WAYLAND_KHR: u32 = 0x31D8;

// GLES 2
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_TRIANGLES: GlEnum = 0x0004;
const GL_BLEND: GlEnum = 0x0BE2;
const GL_SRC_ALPHA: GlEnum = 0x0302;
const GL_ONE_MINUS_SRC_ALPHA: GlEnum = 0x0303;
const GL_ZERO: GlEnum = 0;
const GL_ONE: GlEnum = 1;
const GL_TEXTURE_2D: GlEnum = 0x0DE1;
const GL_TEXTURE0: GlEnum = 0x84C0;
const GL_RGBA: GlEnum = 0x1908;
const GL_UNSIGNED_BYTE: GlEnum = 0x1401;
const GL_FLOAT: GlEnum = 0x1406;
const GL_TEXTURE_MIN_FILTER: GlEnum = 0x2801;
const GL_TEXTURE_MAG_FILTER: GlEnum = 0x2800;
const GL_TEXTURE_WRAP_S: GlEnum = 0x2802;
const GL_TEXTURE_WRAP_T: GlEnum = 0x2803;
const GL_NEAREST: GlInt = 0x2600;
const GL_CLAMP_TO_EDGE: GlInt = 0x812F;
const GL_UNPACK_ALIGNMENT: GlEnum = 0x0CF5;
const GL_ARRAY_BUFFER: GlEnum = 0x8892;
const GL_STREAM_DRAW: GlEnum = 0x88E0;
const GL_VERTEX_SHADER: GlEnum = 0x8B31;
const GL_FRAGMENT_SHADER: GlEnum = 0x8B30;
const GL_COMPILE_STATUS: GlEnum = 0x8B81;
const GL_LINK_STATUS: GlEnum = 0x8B82;
const GL_MAX_TEXTURE_SIZE: GlEnum = 0x0D33;
const GL_RENDERER: GlEnum = 0x1F01;
const GL_SCISSOR_TEST: GlEnum = 0x0C11;

/// Function pointers out of a library opened at run time.
macro_rules! api {
    ($name:ident { $($f:ident : fn($($a:ty),*) $(-> $r:ty)?;)* }) => {
        #[allow(non_snake_case)]
        struct $name {
            _lib: libloading::Library,
            $($f: unsafe extern "C" fn($($a),*) $(-> $r)?,)*
        }
        impl $name {
            fn open(names: &[&str]) -> Result<$name, String> {
                let lib = names
                    .iter()
                    // SAFETY: system graphics libraries; their initialisers are sound
                    .find_map(|n| unsafe { libloading::Library::new(n) }.ok())
                    .ok_or_else(|| format!("{} not found", names[0]))?;
                // SAFETY: each symbol has the C signature declared above
                unsafe {
                    Ok($name {
                        $($f: *lib.get(concat!(stringify!($f), "\0").as_bytes()).map_err(|e| format!("{}: {e}", stringify!($f)))?,)*
                        _lib: lib,
                    })
                }
            }
        }
    };
}

api!(Egl {
    eglGetProcAddress: fn(*const c_char) -> *mut c_void;
    eglGetDisplay: fn(*mut c_void) -> EglDisplay;
    eglInitialize: fn(EglDisplay, *mut EglInt, *mut EglInt) -> EglBool;
    eglBindAPI: fn(u32) -> EglBool;
    eglChooseConfig: fn(EglDisplay, *const EglInt, *mut EglConfig, EglInt, *mut EglInt) -> EglBool;
    eglGetConfigAttrib: fn(EglDisplay, EglConfig, EglInt, *mut EglInt) -> EglBool;
    eglCreateContext: fn(EglDisplay, EglConfig, EglContext, *const EglInt) -> EglContext;
    eglCreateWindowSurface: fn(EglDisplay, EglConfig, *mut c_void, *const isize) -> EglSurface;
    eglMakeCurrent: fn(EglDisplay, EglSurface, EglSurface, EglContext) -> EglBool;
    eglSwapBuffers: fn(EglDisplay, EglSurface) -> EglBool;
    eglSwapInterval: fn(EglDisplay, EglInt) -> EglBool;
    eglDestroySurface: fn(EglDisplay, EglSurface) -> EglBool;
    eglDestroyContext: fn(EglDisplay, EglContext) -> EglBool;
    eglTerminate: fn(EglDisplay) -> EglBool;
    eglGetError: fn() -> EglInt;
});

api!(WlEgl {
    wl_egl_window_create: fn(*mut c_void, i32, i32) -> *mut c_void;
    wl_egl_window_resize: fn(*mut c_void, i32, i32, i32, i32);
    wl_egl_window_destroy: fn(*mut c_void);
});

api!(Gl {
    glGetString: fn(GlEnum) -> *const u8;
    glGetIntegerv: fn(GlEnum, *mut GlInt);
    glViewport: fn(GlInt, GlInt, GlInt, GlInt);
    glClearColor: fn(f32, f32, f32, f32);
    glClear: fn(u32);
    glDisable: fn(GlEnum);
    glCreateShader: fn(GlEnum) -> GlUint;
    glShaderSource: fn(GlUint, GlInt, *const *const c_char, *const GlInt);
    glCompileShader: fn(GlUint);
    glGetShaderiv: fn(GlUint, GlEnum, *mut GlInt);
    glGetShaderInfoLog: fn(GlUint, GlInt, *mut GlInt, *mut c_char);
    glCreateProgram: fn() -> GlUint;
    glAttachShader: fn(GlUint, GlUint);
    glBindAttribLocation: fn(GlUint, GlUint, *const c_char);
    glLinkProgram: fn(GlUint);
    glGetProgramiv: fn(GlUint, GlEnum, *mut GlInt);
    glGetProgramInfoLog: fn(GlUint, GlInt, *mut GlInt, *mut c_char);
    glUseProgram: fn(GlUint);
    glGetUniformLocation: fn(GlUint, *const c_char) -> GlInt;
    glUniform2f: fn(GlInt, f32, f32);
    glUniform1i: fn(GlInt, GlInt);
    glUniform1f: fn(GlInt, f32);
    glGenBuffers: fn(GlInt, *mut GlUint);
    glBindBuffer: fn(GlEnum, GlUint);
    glBufferData: fn(GlEnum, isize, *const c_void, GlEnum);
    glEnableVertexAttribArray: fn(GlUint);
    glVertexAttribPointer: fn(GlUint, GlInt, GlEnum, u8, GlInt, *const c_void);
    glGenTextures: fn(GlInt, *mut GlUint);
    glDeleteTextures: fn(GlInt, *const GlUint);
    glBindTexture: fn(GlEnum, GlUint);
    glActiveTexture: fn(GlEnum);
    glTexParameteri: fn(GlEnum, GlEnum, GlInt);
    glTexImage2D: fn(GlEnum, GlInt, GlInt, GlInt, GlInt, GlInt, GlEnum, GlEnum, *const c_void);
    glTexSubImage2D: fn(GlEnum, GlInt, GlInt, GlInt, GlInt, GlInt, GlEnum, GlEnum, *const c_void);
    glPixelStorei: fn(GlEnum, GlInt);
    glEnable: fn(GlEnum);
    glBlendFuncSeparate: fn(GlEnum, GlEnum, GlEnum, GlEnum);
    glDrawArrays: fn(GlEnum, GlInt, GlInt);
    glReadPixels: fn(GlInt, GlInt, GlInt, GlInt, GlEnum, GlEnum, *mut c_void);
});

const VERTEX: &str = "
attribute vec2 pos;
attribute vec2 uv;
attribute vec4 color;
uniform vec2 size;
varying vec2 v_uv;
varying vec4 v_color;
void main() {
    v_uv = uv;
    v_color = color;
    gl_Position = vec4(pos.x / size.x * 2.0 - 1.0, 1.0 - pos.y / size.y * 2.0, 0.0, 1.0);
}
";

/// `swap` 1 reads pictures' 0xAARRGGBB words, which are B, G, R, A in memory.
const FRAGMENT: &str = "
precision mediump float;
uniform sampler2D tex;
uniform float swap;
varying vec2 v_uv;
varying vec4 v_color;
void main() {
    vec4 t = texture2D(tex, v_uv);
    gl_FragColor = v_color * mix(t, t.bgra, swap);
}
";

/// One corner of a quad: where (buffer pixels), the texture spot, the colour.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
    pub rgba: [u8; 4],
}

/// Where a glyph comes from, for the atlas.
#[derive(Clone, Copy, Hash, PartialEq, Eq, Debug)]
pub enum GlyphKey {
    Char(char),
    Id(u16),
}

/// A rectangle in buffer pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Px {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Px {
    pub fn clip_to(self, to: Px) -> Option<Px> {
        let (x0, y0) = (self.x.max(to.x), self.y.max(to.y));
        let (x1, y1) = ((self.x + self.w).min(to.x + to.w), (self.y + self.h).min(to.y + to.h));
        (x1 > x0 && y1 > y0).then_some(Px { x: x0, y: y0, w: x1 - x0, h: y1 - y0 })
    }
}

/// Shelves of glyphs in a square texture; (0, 0) is a white pixel for solid rectangles.
pub struct Atlas {
    pub size: i32,
    shelf_x: i32,
    shelf_y: i32,
    shelf_h: i32,
}

impl Atlas {
    pub fn new(size: i32) -> Atlas {
        Atlas { size, shelf_x: 2, shelf_y: 0, shelf_h: 2 }
    }

    pub fn clear(&mut self) {
        *self = Atlas::new(self.size);
    }

    /// Whether a w×h glyph fits in an empty atlas.
    pub fn fits(&self, w: i32, h: i32) -> bool {
        w < self.size && h < self.size
    }

    /// Room for a w×h glyph (with a pixel's gap), or None when full.
    pub fn place(&mut self, w: i32, h: i32) -> Option<Px> {
        if !self.fits(w, h) {
            return None;
        }
        if self.shelf_x + w + 1 > self.size {
            self.shelf_y += self.shelf_h;
            self.shelf_x = 0;
            self.shelf_h = 0;
        }
        if self.shelf_y + h + 1 > self.size {
            return None;
        }
        let r = Px { x: self.shelf_x, y: self.shelf_y, w, h };
        self.shelf_x += w + 1;
        self.shelf_h = self.shelf_h.max(h + 1);
        Some(r)
    }
}

/// A glyph in the atlas: where, and how it sits in its cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub slot: Px,
    pub left: i32,
    pub top: i32,
    /// a colour glyph: drawn as it is, not in the text's colour
    pub color: bool,
}

/// A glyph as RGBA bytes: coverage glyphs white with the coverage as alpha
/// (the vertex colour tints them), colour glyphs as they are.
pub fn glyph_rgba(g: &Glyph) -> Vec<u8> {
    match &g.color {
        Some(px) => px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]).collect(),
        None => g.cov.iter().flat_map(|&a| [255, 255, 255, a]).collect(),
    }
}

pub fn rgba(c: u32) -> [u8; 4] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]
}

/// Two triangles for `dst`, reading `src` of a texture `tw`×`th` big.
pub fn quad(out: &mut Vec<Vertex>, dst: Px, src: (f32, f32, f32, f32), tw: f32, th: f32, rgba: [u8; 4]) {
    let (x0, y0, x1, y1) = (dst.x as f32, dst.y as f32, (dst.x + dst.w) as f32, (dst.y + dst.h) as f32);
    let (u0, v0, u1, v1) = (src.0 / tw, src.1 / th, (src.0 + src.2) / tw, (src.1 + src.3) / th);
    let v = |x, y, u, v| Vertex { x, y, u, v, rgba };
    out.extend_from_slice(&[v(x0, y0, u0, v0), v(x1, y0, u1, v0), v(x0, y1, u0, v1), v(x1, y0, u1, v0), v(x1, y1, u1, v1), v(x0, y1, u0, v1)]);
}

/// A picture's frame on the GPU, kept while it stays on screen.
struct PicTex {
    tex: GlUint,
    w: i32,
    h: i32,
    used: bool,
    /// holds the picture so its address (the key) is not reused
    _img: Arc<Image>,
}

pub struct Gpu {
    egl: Egl,
    wl: WlEgl,
    gl: Gl,
    display: EglDisplay,
    context: EglContext,
    surface: EglSurface,
    window: *mut c_void,
    program: GlUint,
    u_size: GlInt,
    u_swap: GlInt,
    vbo: GlUint,
    atlas_tex: GlUint,
    pub atlas: Atlas,
    /// the glyphs in the atlas; None for empty ones and ones too big
    placed: HashMap<GlyphKey, Option<Placed>>,
    max_tex: i32,
    pics: HashMap<(usize, usize), PicTex>,
    pub width: i32,
    pub height: i32,
    pub renderer: String,
}

impl Gpu {
    /// EGL on `surface` (a wl_surface) of `display` (the wl_display), or why not.
    pub fn new(display: *mut c_void, surface: *mut c_void, w: i32, h: i32) -> Result<Gpu, String> {
        let egl = Egl::open(&["libEGL.so.1", "libEGL.so"])?;
        let wl = WlEgl::open(&["libwayland-egl.so.1", "libwayland-egl.so"])?;
        let gl = Gl::open(&["libGLESv2.so.2", "libGLESv2.so"])?;
        // SAFETY: the EGL/GL calls follow the EGL 1.4 / GLES 2 specs; every
        // pointer handed over is valid for the call
        unsafe {
            type PlatformDisplay = unsafe extern "C" fn(u32, *mut c_void, *const EglInt) -> EglDisplay;
            let get_platform = (egl.eglGetProcAddress)(c"eglGetPlatformDisplayEXT".as_ptr());
            let dpy = if get_platform.is_null() {
                (egl.eglGetDisplay)(display)
            } else {
                std::mem::transmute::<*mut c_void, PlatformDisplay>(get_platform)(EGL_PLATFORM_WAYLAND_KHR, display, std::ptr::null())
            };
            if dpy.is_null() {
                return Err("no EGL display".into());
            }
            let (mut major, mut minor) = (0, 0);
            if (egl.eglInitialize)(dpy, &mut major, &mut minor) == 0 {
                return Err(format!("eglInitialize: {:#x}", (egl.eglGetError)()));
            }
            let fail = |what: &str| {
                let e = format!("{what}: {:#x}", (egl.eglGetError)());
                (egl.eglTerminate)(dpy);
                e
            };
            if (egl.eglBindAPI)(EGL_OPENGL_ES_API) == 0 {
                return Err(fail("eglBindAPI"));
            }
            let attrs = [
                EGL_SURFACE_TYPE, EGL_WINDOW_BIT, EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT,
                EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_NONE,
            ];
            let mut configs = [std::ptr::null_mut(); 64];
            let mut n = 0;
            if (egl.eglChooseConfig)(dpy, attrs.as_ptr(), configs.as_mut_ptr(), 64, &mut n) == 0 || n == 0 {
                return Err(fail("eglChooseConfig"));
            }
            // an opaque window: a config without alpha when there is one
            let alpha = |c: EglConfig| {
                let mut a = 0;
                (egl.eglGetConfigAttrib)(dpy, c, EGL_ALPHA_SIZE, &mut a);
                a
            };
            let config = configs[..n as usize].iter().copied().find(|&c| alpha(c) == 0).unwrap_or(configs[0]);
            let ctx_attrs = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
            let context = (egl.eglCreateContext)(dpy, config, std::ptr::null_mut(), ctx_attrs.as_ptr());
            if context.is_null() {
                return Err(fail("eglCreateContext"));
            }
            let window = (wl.wl_egl_window_create)(surface, w.max(1), h.max(1));
            if window.is_null() {
                (egl.eglDestroyContext)(dpy, context);
                return Err(fail("wl_egl_window_create"));
            }
            let esurf = (egl.eglCreateWindowSurface)(dpy, config, window, std::ptr::null());
            if esurf.is_null() {
                (wl.wl_egl_window_destroy)(window);
                (egl.eglDestroyContext)(dpy, context);
                return Err(fail("eglCreateWindowSurface"));
            }
            if (egl.eglMakeCurrent)(dpy, esurf, esurf, context) == 0 {
                (egl.eglDestroySurface)(dpy, esurf);
                (wl.wl_egl_window_destroy)(window);
                (egl.eglDestroyContext)(dpy, context);
                return Err(fail("eglMakeCurrent"));
            }
            // frames are paced by wl_surface.frame, not by the swap
            (egl.eglSwapInterval)(dpy, 0);
            let mut gpu = Gpu {
                egl,
                wl,
                gl,
                display: dpy,
                context,
                surface: esurf,
                window,
                program: 0,
                u_size: -1,
                u_swap: -1,
                vbo: 0,
                atlas_tex: 0,
                atlas: Atlas::new(1),
                placed: HashMap::new(),
                max_tex: 0,
                pics: HashMap::new(),
                width: w.max(1),
                height: h.max(1),
                renderer: String::new(),
            };
            gpu.setup()?;
            Ok(gpu)
        }
    }

    /// Shaders, the vertex buffer and the atlas.
    unsafe fn setup(&mut self) -> Result<(), String> {
        let gl = &self.gl;
        let name = (gl.glGetString)(GL_RENDERER);
        if !name.is_null() {
            self.renderer = CStr::from_ptr(name as *const c_char).to_string_lossy().into_owned();
        }
        let compile = |kind, src: &str| -> Result<GlUint, String> {
            let s = (gl.glCreateShader)(kind);
            let ptr = src.as_ptr() as *const c_char;
            let len = src.len() as GlInt;
            (gl.glShaderSource)(s, 1, &ptr, &len);
            (gl.glCompileShader)(s);
            let mut ok = 0;
            (gl.glGetShaderiv)(s, GL_COMPILE_STATUS, &mut ok);
            if ok == 0 {
                let mut log = vec![0 as c_char; 1024];
                (gl.glGetShaderInfoLog)(s, 1024, std::ptr::null_mut(), log.as_mut_ptr());
                return Err(format!("shader: {}", CStr::from_ptr(log.as_ptr()).to_string_lossy()));
            }
            Ok(s)
        };
        let (vs, fs) = (compile(GL_VERTEX_SHADER, VERTEX)?, compile(GL_FRAGMENT_SHADER, FRAGMENT)?);
        let p = (gl.glCreateProgram)();
        (gl.glAttachShader)(p, vs);
        (gl.glAttachShader)(p, fs);
        (gl.glBindAttribLocation)(p, 0, c"pos".as_ptr());
        (gl.glBindAttribLocation)(p, 1, c"uv".as_ptr());
        (gl.glBindAttribLocation)(p, 2, c"color".as_ptr());
        (gl.glLinkProgram)(p);
        let mut ok = 0;
        (gl.glGetProgramiv)(p, GL_LINK_STATUS, &mut ok);
        if ok == 0 {
            let mut log = vec![0 as c_char; 1024];
            (gl.glGetProgramInfoLog)(p, 1024, std::ptr::null_mut(), log.as_mut_ptr());
            return Err(format!("link: {}", CStr::from_ptr(log.as_ptr()).to_string_lossy()));
        }
        (gl.glUseProgram)(p);
        self.program = p;
        self.u_size = (gl.glGetUniformLocation)(p, c"size".as_ptr());
        self.u_swap = (gl.glGetUniformLocation)(p, c"swap".as_ptr());
        (gl.glUniform1i)((gl.glGetUniformLocation)(p, c"tex".as_ptr()), 0);
        (gl.glGenBuffers)(1, &mut self.vbo);
        (gl.glBindBuffer)(GL_ARRAY_BUFFER, self.vbo);
        let stride = std::mem::size_of::<Vertex>() as GlInt;
        for i in 0..3 {
            (gl.glEnableVertexAttribArray)(i);
        }
        (gl.glVertexAttribPointer)(0, 2, GL_FLOAT, 0, stride, std::ptr::null());
        (gl.glVertexAttribPointer)(1, 2, GL_FLOAT, 0, stride, 8 as *const c_void);
        (gl.glVertexAttribPointer)(2, 4, GL_UNSIGNED_BYTE, 1, stride, 16 as *const c_void);
        (gl.glEnable)(GL_BLEND);
        // the window stays opaque: alpha is never written
        (gl.glBlendFuncSeparate)(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA, GL_ZERO, GL_ONE);
        (gl.glDisable)(GL_SCISSOR_TEST);
        (gl.glPixelStorei)(GL_UNPACK_ALIGNMENT, 1);
        (gl.glActiveTexture)(GL_TEXTURE0);
        (gl.glGetIntegerv)(GL_MAX_TEXTURE_SIZE, &mut self.max_tex);
        let size = self.max_tex.clamp(256, 2048);
        self.atlas_tex = self.texture(size, size, std::ptr::null());
        self.atlas = Atlas::new(size);
        (gl.glViewport)(0, 0, self.width, self.height);
        self.clear_atlas();
        Ok(())
    }

    unsafe fn texture(&self, w: i32, h: i32, data: *const c_void) -> GlUint {
        let gl = &self.gl;
        let mut t = 0;
        (gl.glGenTextures)(1, &mut t);
        (gl.glBindTexture)(GL_TEXTURE_2D, t);
        (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
        (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        (gl.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        (gl.glTexImage2D)(GL_TEXTURE_2D, 0, GL_RGBA as GlInt, w, h, 0, GL_RGBA, GL_UNSIGNED_BYTE, data);
        t
    }

    /// Forget every glyph (a new font, or the atlas is full); keep the white pixel.
    pub fn clear_atlas(&mut self) {
        self.atlas.clear();
        self.placed.clear();
        let white = [255u8; 16];
        // SAFETY: a 2×2 RGBA upload into the atlas texture
        unsafe {
            (self.gl.glBindTexture)(GL_TEXTURE_2D, self.atlas_tex);
            (self.gl.glTexSubImage2D)(GL_TEXTURE_2D, 0, 0, 0, 2, 2, GL_RGBA, GL_UNSIGNED_BYTE, white.as_ptr() as *const c_void);
        }
    }

    /// A glyph already in the atlas (Some(None): one with nothing to draw).
    pub fn cached(&self, k: GlyphKey) -> Option<Option<Placed>> {
        self.placed.get(&k).copied()
    }

    /// Put the glyph in the atlas; None for an empty glyph, Err(()) when the
    /// atlas is full (draw what uses it, clear it, try again).
    pub fn glyph(&mut self, k: GlyphKey, g: &Glyph) -> Result<Option<Placed>, ()> {
        if let Some(p) = self.cached(k) {
            return Ok(p);
        }
        let (w, h) = (g.w as i32, g.h as i32);
        if w == 0 || h == 0 || !self.atlas.fits(w, h) {
            self.placed.insert(k, None);
            return Ok(None);
        }
        let r = self.atlas.place(w, h).ok_or(())?;
        let p = Placed { slot: r, left: g.left, top: g.top, color: g.color.is_some() };
        self.placed.insert(k, Some(p));
        let bytes = glyph_rgba(g);
        // SAFETY: bytes holds w×h RGBA pixels
        unsafe {
            (self.gl.glBindTexture)(GL_TEXTURE_2D, self.atlas_tex);
            (self.gl.glTexSubImage2D)(GL_TEXTURE_2D, 0, r.x, r.y, r.w, r.h, GL_RGBA, GL_UNSIGNED_BYTE, bytes.as_ptr() as *const c_void);
        }
        Ok(Some(p))
    }

    /// A solid rectangle (through the atlas' white pixel).
    pub fn rect(&self, out: &mut Vec<Vertex>, r: Px, color: u32) {
        if r.w > 0 && r.h > 0 {
            let s = self.atlas.size as f32;
            quad(out, r, (0.5, 0.5, 0.0, 0.0), s, s, rgba(color));
        }
    }

    /// The glyph in a cell whose top left is (x, y), cut to `clip`, in
    /// colour `fg` (colour glyphs keep theirs).
    pub fn glyph_quad(&self, out: &mut Vec<Vertex>, p: Placed, x: i32, y: i32, clip: Px, fg: u32) {
        let (slot, x, y) = (p.slot, x + p.left, y + p.top);
        let rgba = if p.color { [255; 4] } else { rgba(fg) };
        let at = Px { x, y, w: slot.w, h: slot.h };
        if let Some(c) = at.clip_to(clip) {
            let s = self.atlas.size as f32;
            let src = ((slot.x + c.x - x) as f32, (slot.y + c.y - y) as f32, c.w as f32, c.h as f32);
            quad(out, c, src, s, s, rgba);
        }
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        self.width = w.max(1);
        self.height = h.max(1);
        // SAFETY: the window and context are alive
        unsafe {
            (self.wl.wl_egl_window_resize)(self.window, self.width, self.height, 0, 0);
            (self.gl.glViewport)(0, 0, self.width, self.height);
        }
    }

    /// Clear to `bg`, ready for [`Gpu::draw`] calls.
    pub fn begin(&mut self, bg: u32) {
        let c = rgba(bg).map(|v| v as f32 / 255.0);
        for p in self.pics.values_mut() {
            p.used = false;
        }
        // SAFETY: plain GL state calls
        unsafe {
            (self.gl.glClearColor)(c[0], c[1], c[2], 1.0);
            (self.gl.glClear)(GL_COLOR_BUFFER_BIT);
            (self.gl.glUniform2f)(self.u_size, self.width as f32, self.height as f32);
        }
    }

    /// Draw quads made against the atlas.
    pub fn draw(&self, verts: &[Vertex]) {
        self.draw_with(self.atlas_tex, 0.0, verts);
    }

    fn draw_with(&self, tex: GlUint, swap: f32, verts: &[Vertex]) {
        if verts.is_empty() {
            return;
        }
        // SAFETY: verts outlives the upload; the attribute layout matches Vertex
        unsafe {
            let gl = &self.gl;
            (gl.glBindTexture)(GL_TEXTURE_2D, tex);
            (gl.glUniform1f)(self.u_swap, swap);
            (gl.glBufferData)(GL_ARRAY_BUFFER, std::mem::size_of_val(verts) as isize, verts.as_ptr() as *const c_void, GL_STREAM_DRAW);
            (gl.glDrawArrays)(GL_TRIANGLES, 0, verts.len() as GlInt);
        }
    }

    /// Pieces of a picture's frame: (where, the source rectangle in the picture).
    pub fn picture(&mut self, img: &Arc<Image>, frame: usize, pieces: &[(Px, Px)]) {
        if pieces.is_empty() || img.w as i32 > self.max_tex || img.h as i32 > self.max_tex {
            return;
        }
        let key = (Arc::as_ptr(img) as usize, frame);
        if !self.pics.contains_key(&key) {
            let px = img.frame_px(frame);
            if px.len() < img.w * img.h {
                return;
            }
            // SAFETY: px holds w×h 32-bit pixels
            let tex = unsafe { self.texture(img.w as i32, img.h as i32, px.as_ptr() as *const c_void) };
            self.pics.insert(key, PicTex { tex, w: img.w as i32, h: img.h as i32, used: true, _img: img.clone() });
        }
        let p = self.pics.get_mut(&key).expect("just made");
        p.used = true;
        let (tex, tw, th) = (p.tex, p.w as f32, p.h as f32);
        let mut verts = Vec::with_capacity(pieces.len() * 6);
        for (dst, src) in pieces {
            quad(&mut verts, *dst, (src.x as f32, src.y as f32, src.w as f32, src.h as f32), tw, th, [255; 4]);
        }
        self.draw_with(tex, 1.0, &verts);
    }

    /// Show the frame; pictures not drawn in it are let go.
    pub fn finish(&mut self) -> Result<(), String> {
        let gone: Vec<(usize, usize)> = self.pics.iter().filter(|(_, p)| !p.used).map(|(k, _)| *k).collect();
        for k in gone {
            if let Some(p) = self.pics.remove(&k) {
                // SAFETY: a texture this context made
                unsafe { (self.gl.glDeleteTextures)(1, &p.tex) };
            }
        }
        // SAFETY: the display and surface are alive
        if unsafe { (self.egl.eglSwapBuffers)(self.display, self.surface) } == 0 {
            return Err(format!("eglSwapBuffers: {:#x}", unsafe { (self.egl.eglGetError)() }));
        }
        Ok(())
    }

    /// The frame drawn so far as 0xRRGGBB rows, top first (for tests).
    #[allow(dead_code)]
    pub fn read(&self) -> Vec<u32> {
        let (w, h) = (self.width, self.height);
        let mut bytes = vec![0u8; (w * h * 4) as usize];
        // SAFETY: bytes holds w×h RGBA pixels
        unsafe { (self.gl.glReadPixels)(0, 0, w, h, GL_RGBA, GL_UNSIGNED_BYTE, bytes.as_mut_ptr() as *mut c_void) };
        let mut out = Vec::with_capacity((w * h) as usize);
        for y in (0..h).rev() {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                out.push((bytes[i] as u32) << 16 | (bytes[i + 1] as u32) << 8 | bytes[i + 2] as u32);
            }
        }
        out
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: tearing down what new() made, in reverse
        unsafe {
            (self.egl.eglMakeCurrent)(self.display, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            (self.egl.eglDestroySurface)(self.display, self.surface);
            (self.wl.wl_egl_window_destroy)(self.window);
            (self.egl.eglDestroyContext)(self.display, self.context);
            (self.egl.eglTerminate)(self.display);
        }
    }
}

/// Whether to try the GPU: NANTERM_RENDERER, then `renderer` in the config;
/// anything but "software" means yes.
pub fn wanted(env: Option<&str>, config: Option<&str>) -> bool {
    env.or(config).map(|v| !v.eq_ignore_ascii_case("software")).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice() {
        assert!(wanted(None, None));
        assert!(!wanted(Some("software"), None));
        assert!(!wanted(None, Some("software")));
        assert!(wanted(Some("gpu"), Some("software")));
        assert!(!wanted(Some("Software"), Some("gpu")));
    }

    #[test]
    fn atlas_packs_and_fills() {
        let mut a = Atlas::new(32);
        let r = a.place(10, 10).unwrap();
        // the white pixel's corner stays free
        assert_eq!((r.x, r.y), (2, 0));
        let r2 = a.place(10, 12).unwrap();
        assert_eq!((r2.x, r2.y), (13, 0));
        // no room on the shelf: the next one
        let r3 = a.place(10, 5).unwrap();
        assert_eq!((r3.x, r3.y), (0, 13));
        // too big for any atlas
        assert!(!a.fits(40, 4));
        assert!(a.place(40, 4).is_none());
        // full, though it would fit an empty one
        assert!(a.fits(20, 20));
        assert!(a.place(20, 20).is_none());
        a.clear();
        assert_eq!(a.place(20, 20).map(|r| (r.x, r.y)), Some((2, 0)));
    }

    #[test]
    fn quads_and_clipping() {
        let mut v = Vec::new();
        quad(&mut v, Px { x: 1, y: 2, w: 3, h: 4 }, (0.0, 0.0, 8.0, 8.0), 16.0, 16.0, [1, 2, 3, 255]);
        assert_eq!(v.len(), 6);
        assert_eq!((v[0].x, v[0].y, v[4].x, v[4].y), (1.0, 2.0, 4.0, 6.0));
        assert_eq!((v[4].u, v[4].v), (0.5, 0.5));
        let cell = Px { x: 0, y: 0, w: 10, h: 10 };
        assert_eq!(Px { x: -2, y: 8, w: 5, h: 5 }.clip_to(cell), Some(Px { x: 0, y: 8, w: 3, h: 2 }));
        assert_eq!(Px { x: 10, y: 0, w: 5, h: 5 }.clip_to(cell), None);
    }

    #[test]
    fn glyph_bytes() {
        let g = Glyph { left: 0, top: 0, w: 2, h: 1, cov: vec![0, 200], color: None };
        assert_eq!(glyph_rgba(&g), vec![255, 255, 255, 0, 255, 255, 255, 200]);
        let g = Glyph { left: 0, top: 0, w: 1, h: 1, cov: vec![], color: Some(vec![0x80112233]) };
        assert_eq!(glyph_rgba(&g), vec![0x11, 0x22, 0x33, 0x80]);
    }
}
