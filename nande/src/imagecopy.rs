//! ext-image-copy-capture-v1 with ext-image-capture-source-v1: the standard
//! that replaces wlr-screencopy. A client makes a source (a whole output, or
//! one window from ext-foreign-toplevel-list), opens a session on it and asks
//! for frames into its shm buffers. Output frames are read back by capture.rs
//! with the screen's elements; window frames draw that window alone.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use smithay::{
    desktop::Window,
    output::Output,
    reexports::{
        wayland_protocols::ext::{
            foreign_toplevel_list::v1::server::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
            image_capture_source::v1::server::{
                ext_foreign_toplevel_image_capture_source_manager_v1::{self, ExtForeignToplevelImageCaptureSourceManagerV1},
                ext_image_capture_source_v1::{self, ExtImageCaptureSourceV1},
                ext_output_image_capture_source_manager_v1::{self, ExtOutputImageCaptureSourceManagerV1},
            },
            image_copy_capture::v1::server::{
                ext_image_copy_capture_cursor_session_v1::{self, ExtImageCopyCaptureCursorSessionV1},
                ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1, FailureReason},
                ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1},
                ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
            },
        },
        wayland_server::{
            protocol::{wl_buffer::WlBuffer, wl_shm},
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
        },
    },
    utils::{IsAlive, Physical, Rectangle, Size},
    wayland::foreign_toplevel_list::ForeignToplevelHandle,
};

use crate::capture::{Capture, Target, WindowCapture};
use crate::state::Nan;

/// What a source shows.
#[derive(Clone)]
pub enum Source {
    Output(Output),
    Window(Window),
    /// Its output or window was already gone when it was made.
    Gone,
}

pub struct SessionData {
    source: Source,
    /// The buffer size last advertised.
    size: Mutex<Size<i32, Physical>>,
    frame: Mutex<Option<ExtImageCopyCaptureFrameV1>>,
    stopped: AtomicBool,
}

pub struct FrameData {
    session: ExtImageCopyCaptureSessionV1,
    buffer: Mutex<Option<WlBuffer>>,
    captured: AtomicBool,
}

pub struct ImageCopy {
    /// Live sessions, to stop when their source goes away.
    sessions: Vec<ExtImageCopyCaptureSessionV1>,
}

impl ImageCopy {
    pub fn new(dh: &DisplayHandle) -> Self {
        dh.create_global::<Nan, ExtOutputImageCaptureSourceManagerV1, _>(1, ());
        dh.create_global::<Nan, ExtForeignToplevelImageCaptureSourceManagerV1, _>(1, ());
        dh.create_global::<Nan, ExtImageCopyCaptureManagerV1, _>(1, ());
        ImageCopy { sessions: Vec::new() }
    }
}

impl Nan {
    /// A source's buffer size now, and for a window the scale it is drawn
    /// at; None when the source is gone.
    pub fn source_size(&self, source: &Source) -> Option<(Size<i32, Physical>, f64)> {
        match source {
            Source::Output(o) => {
                let si = self.screen_of(o)?;
                let (w, h) = self.screens[si].physical();
                Some(((w, h).into(), self.screens[si].scale))
            }
            Source::Window(w) => {
                if !w.alive() || !self.all_windows().contains(w) {
                    return None;
                }
                // the scale of a screen showing it, else of the active one
                let wsi = self.workspaces.iter().position(|ws| ws.windows.contains(w));
                let screen = wsi.and_then(|i| self.screens.iter().find(|s| s.workspace == i)).or(self.screens.get(self.active));
                let scale = screen.map(|s| s.scale).unwrap_or(1.0);
                let size: Size<i32, Physical> = w.geometry().size.to_f64().to_physical(scale).to_i32_round();
                Some((Size::from((size.w.max(1), size.h.max(1))), scale))
            }
            Source::Gone => None,
        }
    }

    /// Stop the sessions whose output or window is gone.
    pub fn image_copy_tick(&mut self) {
        let sessions = std::mem::take(&mut self.protocols.image_copy.sessions);
        let alive: Vec<ExtImageCopyCaptureSessionV1> = sessions.into_iter().filter(|s| s.is_alive()).collect();
        for s in &alive {
            let Some(d) = s.data::<SessionData>() else { continue };
            if !d.stopped.load(Ordering::SeqCst) && self.source_size(&d.source).is_none() {
                d.stopped.store(true, Ordering::SeqCst);
                s.stopped();
            }
        }
        self.protocols.image_copy.sessions = alive;
        // frames waiting for a screen that left will not be drawn
        let screens: Vec<Output> = self.screens.iter().map(|s| s.output.clone()).collect();
        self.captures.queue.retain(|c| match &c.target {
            Target::Ext { frame, .. } if !screens.contains(&c.output) => {
                frame.failed(FailureReason::Stopped);
                false
            }
            _ => true,
        });
    }

    /// The window behind an ext-foreign-toplevel-list handle.
    fn window_of_handle(&self, handle: &ExtForeignToplevelHandleV1) -> Option<Window> {
        let id = ForeignToplevelHandle::from_resource(handle)?.identifier();
        self.protocols.toplevel_handles.iter().find(|(_, h)| h.identifier() == id).map(|(w, _)| w.clone())
    }
}

/// Tell a session what buffers to bring: size and shm formats.
fn send_constraints(session: &ExtImageCopyCaptureSessionV1, size: Size<i32, Physical>) {
    session.buffer_size(size.w as u32, size.h as u32);
    session.shm_format(wl_shm::Format::Argb8888);
    session.shm_format(wl_shm::Format::Xrgb8888);
    session.done();
}

// ── sources ──

macro_rules! source_manager_global {
    ($iface:ty) => {
        impl GlobalDispatch<$iface, ()> for Nan {
            fn bind(_: &mut Nan, _: &DisplayHandle, _: &Client, resource: New<$iface>, _: &(), init: &mut DataInit<'_, Nan>) {
                init.init(resource, ());
            }

            /// Sandboxed clients do not read the screen.
            fn can_view(client: Client, _data: &()) -> bool {
                crate::security::privileged(&client)
            }
        }
    };
}
source_manager_global!(ExtOutputImageCaptureSourceManagerV1);
source_manager_global!(ExtForeignToplevelImageCaptureSourceManagerV1);
source_manager_global!(ExtImageCopyCaptureManagerV1);

impl Dispatch<ExtOutputImageCaptureSourceManagerV1, ()> for Nan {
    fn request(
        _state: &mut Nan,
        _client: &Client,
        _resource: &ExtOutputImageCaptureSourceManagerV1,
        request: ext_output_image_capture_source_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        if let ext_output_image_capture_source_manager_v1::Request::CreateSource { source, output } = request {
            let src = Output::from_resource(&output).map(Source::Output).unwrap_or(Source::Gone);
            init.init(source, src);
        }
    }
}

impl Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        _resource: &ExtForeignToplevelImageCaptureSourceManagerV1,
        request: ext_foreign_toplevel_image_capture_source_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        if let ext_foreign_toplevel_image_capture_source_manager_v1::Request::CreateSource { source, toplevel_handle } = request {
            let src = state.window_of_handle(&toplevel_handle).map(Source::Window).unwrap_or(Source::Gone);
            init.init(source, src);
        }
    }
}

impl Dispatch<ExtImageCaptureSourceV1, Source> for Nan {
    fn request(
        _state: &mut Nan,
        _client: &Client,
        _resource: &ExtImageCaptureSourceV1,
        _request: ext_image_capture_source_v1::Request,
        _data: &Source,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Nan>,
    ) {
        // destroy only
    }
}

// ── sessions and frames ──

impl Dispatch<ExtImageCopyCaptureManagerV1, ()> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        resource: &ExtImageCopyCaptureManagerV1,
        request: ext_image_copy_capture_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        use ext_image_copy_capture_manager_v1::Request;
        match request {
            Request::CreateSession { session, source, options } => {
                // the cursor is drawn into output frames when the screen has one, whatever is asked
                if let WEnum::Unknown(_) = options {
                    resource.post_error(ext_image_copy_capture_manager_v1::Error::InvalidOption, "unknown option");
                    return;
                }
                let src = source.data::<Source>().cloned().unwrap_or(Source::Gone);
                let now = state.source_size(&src);
                let data = SessionData {
                    source: src,
                    size: Mutex::new(now.map(|(s, _)| s).unwrap_or_default()),
                    frame: Mutex::new(None),
                    stopped: AtomicBool::new(now.is_none()),
                };
                let s = init.init(session, data);
                match now {
                    Some((size, _)) => send_constraints(&s, size),
                    None => s.stopped(),
                }
                state.protocols.image_copy.sessions.push(s);
            }
            Request::CreatePointerCursorSession { session, .. } => {
                init.init(session, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureCursorSessionV1, ()> for Nan {
    fn request(
        _state: &mut Nan,
        _client: &Client,
        _resource: &ExtImageCopyCaptureCursorSessionV1,
        request: ext_image_copy_capture_cursor_session_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        // the cursor is not offered as its own image: its session stops at once
        if let ext_image_copy_capture_cursor_session_v1::Request::GetCaptureSession { session } = request {
            let data = SessionData {
                source: Source::Gone,
                size: Mutex::new(Size::default()),
                frame: Mutex::new(None),
                stopped: AtomicBool::new(true),
            };
            init.init(session, data).stopped();
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, SessionData> for Nan {
    fn request(
        _state: &mut Nan,
        _client: &Client,
        resource: &ExtImageCopyCaptureSessionV1,
        request: ext_image_copy_capture_session_v1::Request,
        data: &SessionData,
        _dh: &DisplayHandle,
        init: &mut DataInit<'_, Nan>,
    ) {
        if let ext_image_copy_capture_session_v1::Request::CreateFrame { frame } = request {
            let Ok(mut current) = data.frame.lock() else { return };
            if current.as_ref().is_some_and(|f| f.is_alive()) {
                resource.post_error(ext_image_copy_capture_session_v1::Error::DuplicateFrame, "a frame is already open");
                return;
            }
            let data = FrameData { session: resource.clone(), buffer: Mutex::new(None), captured: AtomicBool::new(false) };
            *current = Some(init.init(frame, data));
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, FrameData> for Nan {
    fn request(
        state: &mut Nan,
        _client: &Client,
        frame: &ExtImageCopyCaptureFrameV1,
        request: ext_image_copy_capture_frame_v1::Request,
        data: &FrameData,
        _dh: &DisplayHandle,
        _init: &mut DataInit<'_, Nan>,
    ) {
        use ext_image_copy_capture_frame_v1::{Error, Request};
        match request {
            Request::AttachBuffer { buffer } => {
                if let Ok(mut b) = data.buffer.lock() {
                    *b = Some(buffer);
                }
            }
            Request::DamageBuffer { x, y, width, height } => {
                // every frame is sent whole, so the client's damage is only checked
                if x < 0 || y < 0 || width <= 0 || height <= 0 {
                    frame.post_error(Error::InvalidBufferDamage, "invalid damage rectangle");
                }
            }
            Request::Capture => {
                if data.captured.swap(true, Ordering::SeqCst) {
                    frame.post_error(Error::AlreadyCaptured, "frame already captured");
                    return;
                }
                let Some(buffer) = data.buffer.lock().ok().and_then(|b| b.clone()) else {
                    frame.post_error(Error::NoBuffer, "no buffer attached");
                    return;
                };
                capture(state, frame, &data.session, buffer);
            }
            _ => {}
        }
    }
}

/// Queue a frame for the next draw, or fail it at once.
fn capture(state: &mut Nan, frame: &ExtImageCopyCaptureFrameV1, session: &ExtImageCopyCaptureSessionV1, buffer: WlBuffer) {
    let Some(d) = session.data::<SessionData>().filter(|_| session.is_alive()) else {
        frame.failed(FailureReason::Stopped);
        return;
    };
    let Some((size, scale)) = state.source_size(&d.source) else {
        frame.failed(FailureReason::Stopped);
        return;
    };
    // a new size: the client learns it and brings a fitting buffer
    if let Ok(mut known) = d.size.lock() {
        if *known != size {
            *known = size;
            send_constraints(session, size);
            frame.failed(FailureReason::BufferConstraints);
            return;
        }
    }
    let fits = smithay::wayland::shm::with_buffer_contents(&buffer, |_, _, b| {
        b.width == size.w
            && b.height == size.h
            && b.stride == size.w * 4
            && matches!(b.format, wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888)
    })
    .unwrap_or(false);
    if !fits {
        frame.failed(FailureReason::BufferConstraints);
        return;
    }
    match &d.source {
        Source::Output(o) => state.captures.queue.push(Capture {
            output: o.clone(),
            region: Rectangle::from_size(size),
            target: Target::Ext { frame: frame.clone(), buffer },
        }),
        Source::Window(w) => state.captures.windows.push(WindowCapture {
            window: w.clone(),
            scale,
            size,
            frame: frame.clone(),
            buffer,
        }),
        Source::Gone => frame.failed(FailureReason::Stopped),
    }
}
