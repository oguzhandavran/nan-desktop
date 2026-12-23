//! PipeWire video streams for the ScreenCast portal (portal.rs).
//!
//! One thread runs a PipeWire main loop with a video source stream per shared
//! screen or window. The compositor puts the newest frame (B,G,R,A rows, read
//! back by capture.rs) into the stream's [`Shared`] slot and wakes the thread,
//! which copies it into a PipeWire buffer. Frames are made only while a
//! consumer is streaming (`Shared::active`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use pipewire as pw;
use pw::spa;
use pw::spa::pod::{Pod, Property, Value};

use crate::portal::Tx;

/// The most frames a second a stream gets.
pub const MAX_FPS: u32 = 30;

/// One frame: size in pixels and top-down B,G,R,A rows (stride = 4 * width).
pub struct Frame {
    pub w: i32,
    pub h: i32,
    pub data: Vec<u8>,
}

/// What the compositor and the PipeWire thread share for one stream.
#[derive(Default)]
pub struct Shared {
    /// A consumer is connected and the stream runs.
    pub active: AtomicBool,
    /// The stream asked for a picture now (it just started).
    pub want: AtomicBool,
    /// The newest frame not yet copied out.
    pub latest: Mutex<Option<Frame>>,
}

pub enum Cmd {
    /// A new stream of `w` x `h`; its PipeWire node id goes to `node`.
    Create {
        key: u64,
        w: i32,
        h: i32,
        shared: Arc<Shared>,
        node: Tx<u32>,
    },
    /// `Shared::latest` holds a new frame.
    Frame {
        key: u64,
    },
    Destroy {
        key: u64,
    },
}

/// The compositor's end: commands to the PipeWire thread.
pub struct Handle {
    tx: pw::channel::Sender<Cmd>,
}

impl Handle {
    pub fn send(&self, cmd: Cmd) {
        // a dead thread drops the command; a Create's node answer is then
        // dropped too, which fails the portal call
        let _ = self.tx.send(cmd);
    }
}

/// Start the thread. It connects to the PipeWire daemon of this session;
/// without one, every stream request fails.
pub fn start() -> Option<Handle> {
    let (tx, rx) = pw::channel::channel::<Cmd>();
    let spawned = std::thread::Builder::new().name("nande-pipewire".into()).spawn(move || {
        if let Err(e) = run(rx) {
            tracing::warn!("pipewire: {e}");
        }
    });
    match spawned {
        Ok(_) => Some(Handle { tx }),
        Err(e) => {
            tracing::warn!("pipewire thread: {e}");
            None
        }
    }
}

/// Per stream, inside the PipeWire thread.
struct Entry {
    stream: pw::stream::StreamRc,
    _listener: pw::stream::StreamListener<Data>,
    data: Rc<RefCell<Inner>>,
}

struct Inner {
    shared: Arc<Shared>,
    node: Option<Tx<u32>>,
    /// The size the consumer agreed to.
    size: (i32, i32),
    /// The size of the frames we have now, offered when it differs.
    offered: (i32, i32),
}

struct Data(Rc<RefCell<Inner>>);

fn run(rx: pw::channel::Receiver<Cmd>) -> Result<(), pw::Error> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_rc(None)?;
    let streams: Rc<RefCell<HashMap<u64, Entry>>> = Rc::new(RefCell::new(HashMap::new()));
    let s = streams.clone();
    let _rx = rx.attach(mainloop.loop_(), move |cmd| match cmd {
        Cmd::Create { key, w, h, shared, node } => match create(&core, w, h, shared, node) {
            Ok(e) => {
                s.borrow_mut().insert(key, e);
            }
            Err(e) => tracing::warn!("pipewire stream: {e}"),
        },
        Cmd::Frame { key } => {
            if let Some(e) = s.borrow().get(&key) {
                offer_new_size(e);
                let _ = e.stream.trigger_process();
            }
        }
        Cmd::Destroy { key } => {
            if let Some(e) = s.borrow_mut().remove(&key) {
                let _ = e.stream.disconnect();
            }
        }
    });
    mainloop.run();
    drop(streams);
    Ok(())
}

/// The format a stream offers: BGRx or BGRA of one fixed size, any rate up to MAX_FPS.
fn format_pod(w: i32, h: i32) -> Vec<u8> {
    use spa::param::format::{FormatProperties, MediaSubtype, MediaType};
    use spa::param::video::VideoFormat;
    let obj = spa::pod::object!(
        spa::utils::SpaTypes::ObjectParamFormat,
        spa::param::ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(FormatProperties::VideoFormat, Choice, Enum, Id, VideoFormat::BGRx, VideoFormat::BGRx, VideoFormat::BGRA),
        spa::pod::property!(FormatProperties::VideoSize, Rectangle, spa::utils::Rectangle { width: w as u32, height: h as u32 }),
        spa::pod::property!(FormatProperties::VideoFramerate, Fraction, spa::utils::Fraction { num: 0, denom: 1 }),
        spa::pod::property!(
            FormatProperties::VideoMaxFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction { num: MAX_FPS, denom: 1 },
            spa::utils::Fraction { num: 1, denom: 1 },
            spa::utils::Fraction { num: MAX_FPS, denom: 1 }
        ),
    );
    serialize(Value::Object(obj))
}

/// Buffers for the agreed size: shared memory the consumer maps.
fn buffers_pod(w: i32, h: i32) -> Vec<u8> {
    use spa::sys;
    let stride = w * 4;
    let int = Value::Int;
    let obj = spa::pod::Object {
        type_: sys::SPA_TYPE_OBJECT_ParamBuffers,
        id: sys::SPA_PARAM_Buffers,
        properties: vec![
            Property::new(
                sys::SPA_PARAM_BUFFERS_buffers,
                Value::Choice(spa::pod::ChoiceValue::Int(spa::utils::Choice(
                    spa::utils::ChoiceFlags::empty(),
                    spa::utils::ChoiceEnum::Range { default: 4, min: 2, max: 8 },
                ))),
            ),
            Property::new(sys::SPA_PARAM_BUFFERS_blocks, int(1)),
            Property::new(sys::SPA_PARAM_BUFFERS_size, int(stride * h)),
            Property::new(sys::SPA_PARAM_BUFFERS_stride, int(stride)),
            Property::new(
                sys::SPA_PARAM_BUFFERS_dataType,
                Value::Choice(spa::pod::ChoiceValue::Int(spa::utils::Choice(
                    spa::utils::ChoiceFlags::empty(),
                    spa::utils::ChoiceEnum::Flags {
                        default: 1 << sys::SPA_DATA_MemFd,
                        flags: vec![1 << sys::SPA_DATA_MemFd, 1 << sys::SPA_DATA_MemPtr],
                    },
                ))),
            ),
        ],
    };
    serialize(Value::Object(obj))
}

fn serialize(v: Value) -> Vec<u8> {
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &v).map(|(c, _)| c.into_inner()).unwrap_or_default()
}

fn create(core: &pw::core::CoreRc, w: i32, h: i32, shared: Arc<Shared>, node: Tx<u32>) -> Result<Entry, pw::Error> {
    let stream = pw::stream::StreamRc::new(
        core.clone(),
        "nande-screencast",
        pw::properties::properties! {
            *pw::keys::MEDIA_CLASS => "Video/Source",
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
            *pw::keys::NODE_NAME => "nande-screencast",
        },
    )?;
    let data = Rc::new(RefCell::new(Inner { shared, node: Some(node), size: (w, h), offered: (w, h) }));
    let listener = stream
        .add_local_listener_with_user_data(Data(data.clone()))
        .state_changed(|stream, d, _old, new| {
            let mut i = d.0.borrow_mut();
            tracing::debug!("pipewire stream {}: {new:?}", stream.node_id());
            match new {
                pw::stream::StreamState::Paused => {
                    if let Some(tx) = i.node.take() {
                        tx.send(stream.node_id());
                    }
                    i.shared.active.store(false, Ordering::SeqCst);
                }
                pw::stream::StreamState::Streaming => {
                    i.shared.active.store(true, Ordering::SeqCst);
                    i.shared.want.store(true, Ordering::SeqCst);
                }
                pw::stream::StreamState::Error(e) => {
                    tracing::warn!("pipewire stream: {e}");
                    // a node never made: the portal call fails
                    i.node = None;
                    i.shared.active.store(false, Ordering::SeqCst);
                }
                _ => i.shared.active.store(false, Ordering::SeqCst),
            }
        })
        .param_changed(|stream, d, id, param| {
            let Some(param) = param else { return };
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            let mut info = spa::param::video::VideoInfoRaw::new();
            if info.parse(param).is_err() {
                return;
            }
            let size = info.size();
            let (w, h) = (size.width as i32, size.height as i32);
            d.0.borrow_mut().size = (w, h);
            let pod = buffers_pod(w, h);
            if let Some(p) = Pod::from_bytes(&pod) {
                let _ = stream.update_params(&mut [p]);
            }
        })
        .process(|stream, d| {
            let i = d.0.borrow();
            let Some(frame) = i.shared.latest.lock().ok().and_then(|mut l| l.take()) else {
                return;
            };
            if (frame.w, frame.h) != i.size {
                // waits for the consumer to agree to the new size
                return;
            }
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let datas = buffer.datas_mut();
            let Some(out) = datas.first_mut() else { return };
            let stride = frame.w * 4;
            let n = if let Some(dst) = out.data() {
                let n = dst.len().min(frame.data.len());
                dst[..n].copy_from_slice(&frame.data[..n]);
                n
            } else {
                0
            };
            let chunk = out.chunk_mut();
            *chunk.offset_mut() = 0;
            *chunk.stride_mut() = stride;
            *chunk.size_mut() = n as u32;
        })
        .register()?;
    let pod = format_pod(w, h);
    let mut params = [Pod::from_bytes(&pod).ok_or(pw::Error::CreationFailed)?];
    stream.connect(spa::utils::Direction::Output, None, pw::stream::StreamFlags::DRIVER | pw::stream::StreamFlags::MAP_BUFFERS, &mut params)?;
    Ok(Entry { stream, _listener: listener, data })
}

/// A window changed size: offer its new size; frames wait until it is agreed.
fn offer_new_size(e: &Entry) {
    let want = {
        let i = e.data.borrow();
        let latest = i.shared.latest.lock().ok().and_then(|l| l.as_ref().map(|f| (f.w, f.h)));
        match latest {
            Some(s) if s != i.size && s != i.offered => Some(s),
            _ => None,
        }
    };
    if let Some((w, h)) = want {
        e.data.borrow_mut().offered = (w, h);
        let pod = format_pod(w, h);
        if let Some(p) = Pod::from_bytes(&pod) {
            let _ = e.stream.update_params(&mut [p]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pods_parse() {
        let f = format_pod(640, 480);
        let pod = Pod::from_bytes(&f).expect("format pod");
        let mut info = spa::param::video::VideoInfoRaw::new();
        // EnumFormat with choices: parse fixes them to the defaults
        let _ = info.parse(pod);
        assert!(!buffers_pod(640, 480).is_empty());
    }
}
