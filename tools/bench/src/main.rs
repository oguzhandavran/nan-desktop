//! nan-probe: key-to-screen latency in a Wayland session.
//!
//! Opens a small window, waits for keyboard focus, then N times: notes the
//! monotonic clock, presses and releases "a" through zwp_virtual_keyboard_v1,
//! and when the key reaches the window repaints it in the other colour with
//! a wp_presentation feedback. Latency is the presented time minus the time
//! of the press; "key" is when the key event reached the client. Prints one
//! JSON object.
//!
//!     nan-probe [--samples N] [--gap-ms MS]

use std::fs::File;
use std::io::Write;
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use wayland_client::protocol::{wl_buffer, wl_compositor, wl_keyboard, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols::wp::presentation_time::client::{wp_presentation, wp_presentation_feedback};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1};

const W: i32 = 240;
const H: i32 = 160;
/// evdev KEY_A
const KEY: u32 = 30;

fn now_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid timespec to fill
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

#[derive(Default)]
struct Probe {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    seat: Option<wl_seat::WlSeat>,
    wm: Option<xdg_wm_base::XdgWmBase>,
    presentation: Option<wp_presentation::WpPresentation>,
    vkm: Option<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1>,
    /// the presentation clock is CLOCK_MONOTONIC
    monotonic: bool,
    configured: bool,
    focused: bool,
    /// a key press reached the window (ns), waiting for the repaint
    key_at: Option<u64>,
    /// the repaint's presentation time (ns), or None when discarded
    presented: Option<Option<u64>>,
}

/// Wait up to `ms` for events and handle them.
fn pump(q: &mut EventQueue<Probe>, p: &mut Probe, ms: i32) {
    let _ = q.flush();
    let _ = q.dispatch_pending(p);
    if let Some(guard) = q.prepare_read() {
        let fd = guard.connection_fd();
        let mut pfd = libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(&fd), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd
        let n = unsafe { libc::poll(&mut pfd, 1, ms) };
        if n > 0 {
            let _ = guard.read();
        }
    }
    let _ = q.dispatch_pending(p);
}

fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f64 * q).round() as usize]
}

fn shm_file(len: usize) -> File {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let path = format!("{dir}/nan-probe-{}", std::process::id());
    let f = File::options().read(true).write(true).create(true).truncate(true).open(&path).expect("shm file");
    let _ = std::fs::remove_file(&path);
    f.set_len(len as u64).expect("shm size");
    f
}

fn main() {
    let mut samples = 40usize;
    let mut gap = 60u64;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--samples" => samples = args.next().and_then(|v| v.parse().ok()).unwrap_or(samples),
            "--gap-ms" => gap = args.next().and_then(|v| v.parse().ok()).unwrap_or(gap),
            _ => {
                eprintln!("usage: nan-probe [--samples N] [--gap-ms MS]");
                std::process::exit(2);
            }
        }
    }
    let conn = Connection::connect_to_env().unwrap_or_else(|e| {
        eprintln!("nan-probe: no Wayland session: {e}");
        std::process::exit(2)
    });
    let mut q = conn.new_event_queue();
    let qh = q.handle();
    conn.display().get_registry(&qh, ());
    let mut p = Probe::default();
    q.roundtrip(&mut p).expect("roundtrip");
    q.roundtrip(&mut p).expect("roundtrip");
    let missing: Vec<&str> = [
        ("wl_compositor", p.compositor.is_none()),
        ("wl_shm", p.shm.is_none()),
        ("wl_seat", p.seat.is_none()),
        ("xdg_wm_base", p.wm.is_none()),
        ("wp_presentation", p.presentation.is_none()),
        ("zwp_virtual_keyboard_manager_v1", p.vkm.is_none()),
    ]
    .iter()
    .filter(|(_, m)| *m)
    .map(|(n, _)| *n)
    .collect();
    if !missing.is_empty() {
        eprintln!("nan-probe: the compositor lacks {}", missing.join(", "));
        std::process::exit(2);
    }

    // two solid buffers to swap between
    let stride = W * 4;
    let size = (stride * H) as usize;
    let mut file = shm_file(size * 2);
    let mut px = Vec::with_capacity(size * 2);
    for color in [0xff20_2020u32, 0xff33_dd66] {
        for _ in 0..W * H {
            px.extend_from_slice(&color.to_le_bytes());
        }
    }
    file.write_all(&px).expect("shm write");
    let pool = p.shm.as_ref().unwrap().create_pool(file.as_fd(), (size * 2) as i32, &qh, ());
    let buffers: Vec<wl_buffer::WlBuffer> = (0..2).map(|i| pool.create_buffer(i * size as i32, W, H, stride, wl_shm::Format::Xrgb8888, &qh, ())).collect();

    let surface = p.compositor.as_ref().unwrap().create_surface(&qh, ());
    let xs = p.wm.as_ref().unwrap().get_xdg_surface(&surface, &qh, ());
    let top = xs.get_toplevel(&qh, ());
    top.set_title("nan-probe".into());
    top.set_app_id("nan-probe".into());
    surface.commit();
    let start = Instant::now();
    while !p.configured && start.elapsed() < Duration::from_secs(10) {
        pump(&mut q, &mut p, 100);
    }
    surface.attach(Some(&buffers[0]), 0, 0);
    surface.damage_buffer(0, 0, W, H);
    surface.commit();
    p.seat.as_ref().unwrap().get_keyboard(&qh, ());
    while !p.focused && start.elapsed() < Duration::from_secs(10) {
        pump(&mut q, &mut p, 100);
    }
    if !p.focused {
        eprintln!("nan-probe: the window never got keyboard focus");
        std::process::exit(1);
    }

    // the virtual keyboard needs a keymap: the plain US one
    let ctx = xkbcommon::xkb::Context::new(xkbcommon::xkb::CONTEXT_NO_FLAGS);
    let keymap = xkbcommon::xkb::Keymap::new_from_names(&ctx, "", "", "us", "", None, xkbcommon::xkb::KEYMAP_COMPILE_NO_FLAGS).expect("us keymap");
    let mut text = keymap.get_as_string(xkbcommon::xkb::KEYMAP_FORMAT_TEXT_V1).into_bytes();
    text.push(0);
    let mut kf = shm_file(text.len());
    kf.write_all(&text).expect("keymap write");
    let vk = p.vkm.as_ref().unwrap().create_virtual_keyboard(p.seat.as_ref().unwrap(), &qh, ());
    vk.keymap(1, kf.as_fd(), text.len() as u32);
    pump(&mut q, &mut p, 50);

    let (mut latency, mut key) = (Vec::new(), Vec::new());
    let mut lost = 0;
    let t_ms = || (now_ns() / 1_000_000) as u32;
    for n in 0..samples {
        p.key_at = None;
        p.presented = None;
        let t0 = now_ns();
        vk.key(t_ms(), KEY, 1);
        vk.key(t_ms(), KEY, 0);
        let deadline = Instant::now() + Duration::from_millis(1000);
        let mut painted = false;
        while Instant::now() < deadline && p.presented.is_none() {
            pump(&mut q, &mut p, 20);
            if let (Some(_), false) = (p.key_at, painted) {
                painted = true;
                surface.attach(Some(&buffers[(n + 1) % 2]), 0, 0);
                surface.damage_buffer(0, 0, W, H);
                p.presentation.as_ref().unwrap().feedback(&surface, &qh, ());
                surface.commit();
            }
        }
        match (p.key_at, p.presented) {
            (Some(k), Some(Some(at))) if at >= t0 => {
                key.push((k - t0) as f64 / 1e6);
                latency.push((at - t0) as f64 / 1e6);
            }
            _ => lost += 1,
        }
        std::thread::sleep(Duration::from_millis(gap));
        pump(&mut q, &mut p, 0);
    }
    latency.sort_by(f64::total_cmp);
    key.sort_by(f64::total_cmp);
    let r = |x: f64| (x * 1000.0).round() / 1000.0;
    println!(
        "{{\"samples\": {}, \"lost\": {lost}, \"clock_monotonic\": {}, \"key_ms_p50\": {}, \"latency_ms_p50\": {}, \"latency_ms_p95\": {}, \"latency_ms_max\": {}}}",
        latency.len(),
        p.monotonic,
        r(quantile(&key, 0.5)),
        r(quantile(&latency, 0.5)),
        r(quantile(&latency, 0.95)),
        r(latency.last().copied().unwrap_or(0.0)),
    );
}

impl Dispatch<wl_registry::WlRegistry, ()> for Probe {
    fn event(p: &mut Self, reg: &wl_registry::WlRegistry, ev: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, version } = ev {
            match interface.as_str() {
                "wl_compositor" => p.compositor = Some(reg.bind(name, version.min(4), qh, ())),
                "wl_shm" => p.shm = Some(reg.bind(name, 1, qh, ())),
                "wl_seat" if p.seat.is_none() => p.seat = Some(reg.bind(name, version.min(5), qh, ())),
                "xdg_wm_base" => p.wm = Some(reg.bind(name, 1, qh, ())),
                "wp_presentation" => p.presentation = Some(reg.bind(name, 1, qh, ())),
                "zwp_virtual_keyboard_manager_v1" => p.vkm = Some(reg.bind(name, 1, qh, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Probe {
    fn event(_: &mut Self, wm: &xdg_wm_base::XdgWmBase, ev: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = ev {
            wm.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for Probe {
    fn event(p: &mut Self, xs: &xdg_surface::XdgSurface, ev: xdg_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_surface::Event::Configure { serial } = ev {
            xs.ack_configure(serial);
            p.configured = true;
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Probe {
    fn event(p: &mut Self, _: &wl_keyboard::WlKeyboard, ev: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wl_keyboard::Event::Enter { .. } => p.focused = true,
            wl_keyboard::Event::Leave { .. } => p.focused = false,
            wl_keyboard::Event::Key { key, state: WEnum::Value(wl_keyboard::KeyState::Pressed), .. } if key == KEY && p.key_at.is_none() => {
                p.key_at = Some(now_ns());
            }
            _ => {}
        }
    }
}

impl Dispatch<wp_presentation::WpPresentation, ()> for Probe {
    fn event(p: &mut Self, _: &wp_presentation::WpPresentation, ev: wp_presentation::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wp_presentation::Event::ClockId { clk_id } = ev {
            p.monotonic = clk_id == libc::CLOCK_MONOTONIC as u32;
        }
    }
}

impl Dispatch<wp_presentation_feedback::WpPresentationFeedback, ()> for Probe {
    fn event(p: &mut Self, _: &wp_presentation_feedback::WpPresentationFeedback, ev: wp_presentation_feedback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match ev {
            wp_presentation_feedback::Event::Presented { tv_sec_hi, tv_sec_lo, tv_nsec, .. } => {
                let secs = (tv_sec_hi as u64) << 32 | tv_sec_lo as u64;
                p.presented = Some(Some(secs * 1_000_000_000 + tv_nsec as u64));
            }
            wp_presentation_feedback::Event::Discarded => p.presented = Some(None),
            _ => {}
        }
    }
}

macro_rules! ignore {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for Probe {
            fn event(_: &mut Self, _: &$t, _: <$t as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

ignore!(
    wl_compositor::WlCompositor,
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_buffer::WlBuffer,
    wl_seat::WlSeat,
    wl_surface::WlSurface,
    xdg_toplevel::XdgToplevel,
    zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
    zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1
);

#[cfg(test)]
mod tests {
    #[test]
    fn quantiles() {
        let v: Vec<f64> = (0..11).map(|x| x as f64).collect();
        assert_eq!(super::quantile(&v, 0.5), 5.0);
        assert_eq!(super::quantile(&v, 0.95), 10.0);
        assert_eq!(super::quantile(&[], 0.5), 0.0);
    }
}
