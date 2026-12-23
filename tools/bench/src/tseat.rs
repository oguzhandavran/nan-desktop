//! nan-tseat: checks ext-transient-seat-v1 in a Wayland session.
//!
//! Opens a window, asks for a transient seat, waits for `ready`, binds the
//! wl_seat global it names, then drives a wlr virtual pointer and a virtual
//! keyboard made on that seat: the pointer sweeps the screens until it
//! enters the window, clicks, and the keyboard presses "a". The events must
//! come back on the transient seat's wl_pointer/wl_keyboard, not on the
//! main seat's. Last the transient seat is destroyed and its global must
//! leave the registry. Prints one JSON object; exit 1 when a check failed.
//!
//!     nan-tseat [--hold-ms MS]   (MS: wait before destroying, for screenshots)

use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use wayland_client::protocol::{wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols::ext::transient_seat::v1::client::{ext_transient_seat_manager_v1, ext_transient_seat_v1};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1};
use wayland_protocols_wlr::virtual_pointer::v1::client::{zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1};

const W: i32 = 320;
const H: i32 = 200;
/// evdev KEY_A and BTN_LEFT
const KEY: u32 = 30;
const BTN_LEFT: u32 = 0x110;

/// Which seat a wl_pointer / wl_keyboard / wl_seat belongs to.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Which {
    Main,
    Transient,
}

#[derive(Default)]
struct Seen {
    pointer_enter: bool,
    motion: u32,
    button: bool,
    kbd_enter: bool,
    key: bool,
}

#[derive(Default)]
struct App {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    wm: Option<xdg_wm_base::XdgWmBase>,
    main_seat: Option<wl_seat::WlSeat>,
    tsm: Option<ext_transient_seat_manager_v1::ExtTransientSeatManagerV1>,
    vpm: Option<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1>,
    vkm: Option<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1>,
    /// wl_seat globals: registry name -> version
    seats: HashMap<u32, u32>,
    removed: Vec<u32>,
    configured: bool,
    ready: Option<u32>,
    denied: bool,
    transient_name: Option<String>,
    main: Seen,
    transient: Seen,
}

impl App {
    fn seen(&mut self, w: Which) -> &mut Seen {
        match w {
            Which::Main => &mut self.main,
            Which::Transient => &mut self.transient,
        }
    }
}

fn pump(q: &mut EventQueue<App>, a: &mut App, ms: i32) {
    let _ = q.flush();
    let _ = q.dispatch_pending(a);
    if let Some(guard) = q.prepare_read() {
        let fd = guard.connection_fd();
        let mut pfd = libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(&fd), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd
        let n = unsafe { libc::poll(&mut pfd, 1, ms) };
        if n > 0 {
            let _ = guard.read();
        }
    }
    let _ = q.dispatch_pending(a);
}

fn wait(q: &mut EventQueue<App>, a: &mut App, ms: u64, done: impl Fn(&App) -> bool) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    while !done(a) && Instant::now() < end {
        pump(q, a, 20);
    }
    done(a)
}

fn shm_file(len: usize) -> File {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let path = format!("{dir}/nan-tseat-{}", std::process::id());
    let f = File::options().read(true).write(true).create(true).truncate(true).open(&path).expect("shm file");
    let _ = std::fs::remove_file(&path);
    f.set_len(len as u64).expect("shm size");
    f
}

fn ms() -> u32 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid timespec to fill
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    (ts.tv_sec as u64 * 1000 + ts.tv_nsec as u64 / 1_000_000) as u32
}

fn fail(msg: &str) -> ! {
    eprintln!("nan-tseat: {msg}");
    std::process::exit(1)
}

fn main() {
    let mut hold = 0u64;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--hold-ms" => hold = args.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            _ => {
                eprintln!("usage: nan-tseat [--hold-ms MS]");
                std::process::exit(2);
            }
        }
    }
    let conn = Connection::connect_to_env().unwrap_or_else(|e| fail(&format!("no Wayland session: {e}")));
    let mut q = conn.new_event_queue();
    let qh = q.handle();
    let registry = conn.display().get_registry(&qh, ());
    let mut a = App::default();
    q.roundtrip(&mut a).expect("roundtrip");
    q.roundtrip(&mut a).expect("roundtrip");
    for (name, missing) in [
        ("wl_compositor", a.compositor.is_none()),
        ("wl_shm", a.shm.is_none()),
        ("xdg_wm_base", a.wm.is_none()),
        ("wl_seat", a.main_seat.is_none()),
        ("ext_transient_seat_manager_v1", a.tsm.is_none()),
        ("zwlr_virtual_pointer_manager_v1", a.vpm.is_none()),
        ("zwp_virtual_keyboard_manager_v1", a.vkm.is_none()),
    ] {
        if missing {
            fail(&format!("the compositor lacks {name}"));
        }
    }
    let seats_before = a.seats.len();

    // a window to receive the transient seat's events
    let stride = W * 4;
    let size = (stride * H) as usize;
    let mut file = shm_file(size);
    let px: Vec<u8> = (0..W * H).flat_map(|_| 0xff33_66ddu32.to_le_bytes()).collect();
    file.write_all(&px).expect("shm write");
    let pool = a.shm.as_ref().unwrap().create_pool(file.as_fd(), size as i32, &qh, ());
    let buffer = pool.create_buffer(0, W, H, stride, wl_shm::Format::Xrgb8888, &qh, ());
    let surface = a.compositor.as_ref().unwrap().create_surface(&qh, ());
    let xs = a.wm.as_ref().unwrap().get_xdg_surface(&surface, &qh, ());
    let top = xs.get_toplevel(&qh, ());
    top.set_title("nan-tseat".into());
    top.set_app_id("nan-tseat".into());
    surface.commit();
    if !wait(&mut q, &mut a, 10_000, |a| a.configured) {
        fail("the window was never configured");
    }
    surface.attach(Some(&buffer), 0, 0);
    surface.damage_buffer(0, 0, W, H);
    surface.commit();
    let main_seat = a.main_seat.clone().unwrap();
    main_seat.get_pointer(&qh, Which::Main);
    main_seat.get_keyboard(&qh, Which::Main);
    wait(&mut q, &mut a, 3000, |a| a.main.kbd_enter);

    // the transient seat
    let ts = a.tsm.as_ref().unwrap().create(&qh, ());
    if !wait(&mut q, &mut a, 3000, |a| a.ready.is_some() || a.denied) || a.denied {
        fail("no ready event (denied or none)");
    }
    let gname = a.ready.unwrap();
    q.roundtrip(&mut a).expect("roundtrip");
    let Some(&version) = a.seats.get(&gname) else {
        fail(&format!("ready named global {gname}, which is no wl_seat"));
    };
    let seat: wl_seat::WlSeat = registry.bind(gname, version.min(7), &qh, Which::Transient);
    q.roundtrip(&mut a).expect("roundtrip");
    seat.get_pointer(&qh, Which::Transient);
    seat.get_keyboard(&qh, Which::Transient);
    q.roundtrip(&mut a).expect("roundtrip");
    let kbd_follow = wait(&mut q, &mut a, 2000, |a| a.transient.kbd_enter);

    // the pointer sweeps the screens until it is over the window
    let vp = a.vpm.as_ref().unwrap().create_virtual_pointer(Some(&seat), &qh, ());
    let main_motion_before = a.main.motion;
    'sweep: for y in (25..1000).step_by(50) {
        for x in (25..1000).step_by(50) {
            vp.motion_absolute(ms(), x, y, 1000, 1000);
            vp.frame();
            pump(&mut q, &mut a, 5);
            if a.transient.pointer_enter {
                break 'sweep;
            }
        }
    }
    wait(&mut q, &mut a, 500, |a| a.transient.pointer_enter);
    vp.motion(ms(), 2.0, 2.0);
    vp.frame();
    vp.button(ms(), BTN_LEFT, wl_pointer::ButtonState::Pressed);
    vp.frame();
    vp.button(ms(), BTN_LEFT, wl_pointer::ButtonState::Released);
    vp.frame();
    wait(&mut q, &mut a, 1000, |a| a.transient.button);

    // and a key through the seat's virtual keyboard
    let ctx = xkbcommon::xkb::Context::new(xkbcommon::xkb::CONTEXT_NO_FLAGS);
    let keymap = xkbcommon::xkb::Keymap::new_from_names(&ctx, "", "", "us", "", None, xkbcommon::xkb::KEYMAP_COMPILE_NO_FLAGS).expect("us keymap");
    let mut text = keymap.get_as_string(xkbcommon::xkb::KEYMAP_FORMAT_TEXT_V1).into_bytes();
    text.push(0);
    let mut kf = shm_file(text.len());
    kf.write_all(&text).expect("keymap write");
    let vk = a.vkm.as_ref().unwrap().create_virtual_keyboard(&seat, &qh, ());
    vk.keymap(1, kf.as_fd(), text.len() as u32);
    vk.key(ms(), KEY, 1);
    vk.key(ms(), KEY, 0);
    wait(&mut q, &mut a, 1000, |a| a.transient.key);
    let main_motion = a.main.motion - main_motion_before;

    if hold > 0 {
        wait(&mut q, &mut a, hold, |_| false);
    }
    vp.destroy();
    vk.destroy();
    ts.destroy();
    let removed = wait(&mut q, &mut a, 2000, |a| a.removed.contains(&gname));

    let ok = kbd_follow
        && a.transient.pointer_enter
        && a.transient.button
        && a.transient.key
        && !a.main.key
        && !a.main.button
        && main_motion == 0
        && removed;
    println!(
        "{{\"ok\": {ok}, \"global\": {gname}, \"seat_name\": {:?}, \"wl_seats_before\": {seats_before}, \"kbd_follows_main\": {kbd_follow}, \"pointer_enter\": {}, \"motion\": {}, \"button\": {}, \"key\": {}, \"main_key\": {}, \"main_button\": {}, \"main_motion\": {main_motion}, \"global_removed\": {removed}}}",
        a.transient_name.clone().unwrap_or_default(),
        a.transient.pointer_enter,
        a.transient.motion,
        a.transient.button,
        a.transient.key,
        a.main.key,
        a.main.button,
    );
    std::process::exit(if ok { 0 } else { 1 });
}

impl Dispatch<wl_registry::WlRegistry, ()> for App {
    fn event(a: &mut Self, reg: &wl_registry::WlRegistry, ev: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        match ev {
            wl_registry::Event::Global { name, interface, version } => match interface.as_str() {
                "wl_compositor" => a.compositor = Some(reg.bind(name, version.min(4), qh, ())),
                "wl_shm" => a.shm = Some(reg.bind(name, 1, qh, ())),
                "xdg_wm_base" => a.wm = Some(reg.bind(name, 1, qh, ())),
                "wl_seat" => {
                    if a.main_seat.is_none() {
                        a.main_seat = Some(reg.bind(name, version.min(7), qh, Which::Main));
                    }
                    a.seats.insert(name, version);
                }
                "ext_transient_seat_manager_v1" => a.tsm = Some(reg.bind(name, 1, qh, ())),
                "zwlr_virtual_pointer_manager_v1" => a.vpm = Some(reg.bind(name, version.min(2), qh, ())),
                "zwp_virtual_keyboard_manager_v1" => a.vkm = Some(reg.bind(name, 1, qh, ())),
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => a.removed.push(name),
            _ => {}
        }
    }
}

impl Dispatch<ext_transient_seat_v1::ExtTransientSeatV1, ()> for App {
    fn event(a: &mut Self, _: &ext_transient_seat_v1::ExtTransientSeatV1, ev: ext_transient_seat_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            ext_transient_seat_v1::Event::Ready { global_name } => a.ready = Some(global_name),
            ext_transient_seat_v1::Event::Denied => a.denied = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, Which> for App {
    fn event(a: &mut Self, _: &wl_seat::WlSeat, ev: wl_seat::Event, w: &Which, _: &Connection, _: &QueueHandle<Self>) {
        if let (wl_seat::Event::Name { name }, Which::Transient) = (ev, w) {
            a.transient_name = Some(name);
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, Which> for App {
    fn event(a: &mut Self, _: &wl_pointer::WlPointer, ev: wl_pointer::Event, w: &Which, _: &Connection, _: &QueueHandle<Self>) {
        let s = a.seen(*w);
        match ev {
            wl_pointer::Event::Enter { .. } => s.pointer_enter = true,
            wl_pointer::Event::Motion { .. } => s.motion += 1,
            wl_pointer::Event::Button { button: BTN_LEFT, .. } => s.button = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, Which> for App {
    fn event(a: &mut Self, _: &wl_keyboard::WlKeyboard, ev: wl_keyboard::Event, w: &Which, _: &Connection, _: &QueueHandle<Self>) {
        let s = a.seen(*w);
        match ev {
            wl_keyboard::Event::Enter { .. } => s.kbd_enter = true,
            wl_keyboard::Event::Key { key: KEY, state: WEnum::Value(wl_keyboard::KeyState::Pressed), .. } => s.key = true,
            _ => {}
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for App {
    fn event(_: &mut Self, wm: &xdg_wm_base::XdgWmBase, ev: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = ev {
            wm.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for App {
    fn event(a: &mut Self, xs: &xdg_surface::XdgSurface, ev: xdg_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = ev {
            xs.ack_configure(serial);
            a.configured = true;
        }
    }
}

macro_rules! ignore {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for App {
            fn event(_: &mut Self, _: &$t, _: <$t as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

ignore!(
    wl_compositor::WlCompositor,
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_buffer::WlBuffer,
    wl_surface::WlSurface,
    xdg_toplevel::XdgToplevel,
    ext_transient_seat_manager_v1::ExtTransientSeatManagerV1,
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1
);
