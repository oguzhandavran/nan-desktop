//! nande as a wlcs integration module (`wlcs_server_integration`, from
//! wlcs's include/wlcs/display_server.h, struct version 2).
//!
//! wlcs expects the compositor inside its own process. nande is a program
//! with its own event loop, so `start` runs it as a child instead: a private
//! Xvfb, a private XDG_RUNTIME_DIR, HOME and D-Bus session, and nande nested
//! on that Xvfb. `create_client_socket` connects to the child's Wayland
//! socket, which is all the core-protocol tests need.
//!
//! What is missing, so those tests fail or are skipped:
//! - `position_window_absolute`: wlcs passes client-side pointers and nande
//!   has no request that moves a window to a pixel position; a no-op.
//! - fake pointer and touch devices: no-ops (nande would need input
//!   injection over its IPC socket, or this module a Wayland client of its
//!   own on zwlr_virtual_pointer_v1).
//!
//! ```text
//! cargo build -p nande -p nande-wlcs
//! wlcs target/debug/libnande_wlcs.so        (NANDE_BIN for another nande)
//! ```

use std::ffi::{c_char, c_int, c_void};
use std::os::unix::io::IntoRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[repr(C)]
pub struct ExtensionDescriptor {
    pub name: *const c_char,
    pub version: u32,
}

#[repr(C)]
pub struct IntegrationDescriptor {
    pub version: u32,
    pub num_extensions: usize,
    pub supported_extensions: *const ExtensionDescriptor,
}

#[repr(C)]
pub struct DisplayServer {
    pub version: u32,
    pub start: unsafe extern "C" fn(*mut DisplayServer),
    pub stop: unsafe extern "C" fn(*mut DisplayServer),
    pub create_client_socket: unsafe extern "C" fn(*mut DisplayServer) -> c_int,
    pub position_window_absolute:
        unsafe extern "C" fn(*mut DisplayServer, *mut c_void, *mut c_void, c_int, c_int),
    pub create_pointer: unsafe extern "C" fn(*mut DisplayServer) -> *mut Pointer,
    pub create_touch: unsafe extern "C" fn(*mut DisplayServer) -> *mut Touch,
    pub get_descriptor: unsafe extern "C" fn(*const DisplayServer) -> *const IntegrationDescriptor,
}

#[repr(C)]
pub struct ServerIntegration {
    pub version: u32,
    pub create_server: unsafe extern "C" fn(c_int, *const *const c_char) -> *mut DisplayServer,
    pub destroy_server: unsafe extern "C" fn(*mut DisplayServer),
}

#[repr(C)]
pub struct Pointer {
    pub version: u32,
    pub move_absolute: unsafe extern "C" fn(*mut Pointer, i32, i32),
    pub move_relative: unsafe extern "C" fn(*mut Pointer, i32, i32),
    pub button_up: unsafe extern "C" fn(*mut Pointer, c_int),
    pub button_down: unsafe extern "C" fn(*mut Pointer, c_int),
    pub destroy: unsafe extern "C" fn(*mut Pointer),
}

#[repr(C)]
pub struct Touch {
    pub version: u32,
    pub touch_down: unsafe extern "C" fn(*mut Touch, i32, i32),
    pub touch_move: unsafe extern "C" fn(*mut Touch, i32, i32),
    pub touch_up: unsafe extern "C" fn(*mut Touch),
    pub destroy: unsafe extern "C" fn(*mut Touch),
}

/// Statics holding raw pointers to 'static data.
#[repr(transparent)]
pub struct Shared<T>(pub T);
unsafe impl<T> Sync for Shared<T> {}

macro_rules! ext {
    ($name:literal, $v:literal) => {
        ExtensionDescriptor {
            name: concat!($name, "\0").as_ptr() as *const c_char,
            version: $v,
        }
    };
}

/// The globals nande announces that wlcs has tests for (nande/src/state.rs).
pub static EXTENSIONS: Shared<[ExtensionDescriptor; 19]> = Shared([
    ext!("wl_compositor", 6),
    ext!("wl_subcompositor", 1),
    ext!("wl_shm", 1),
    ext!("wl_seat", 9),
    ext!("wl_output", 4),
    ext!("wl_data_device_manager", 3),
    ext!("xdg_wm_base", 6),
    ext!("zwlr_layer_shell_v1", 4),
    ext!("zwp_pointer_constraints_v1", 1),
    ext!("zwp_relative_pointer_manager_v1", 1),
    ext!("zwp_primary_selection_device_manager_v1", 1),
    ext!("zwp_text_input_manager_v3", 1),
    ext!("xdg_activation_v1", 1),
    ext!("zxdg_decoration_manager_v1", 1),
    ext!("wp_viewporter", 1),
    ext!("wp_presentation", 1),
    ext!("wp_fractional_scale_manager_v1", 1),
    ext!("zwlr_foreign_toplevel_manager_v1", 3),
    ext!("zwlr_virtual_pointer_manager_v1", 2),
]);

static DESCRIPTOR: Shared<IntegrationDescriptor> = Shared(IntegrationDescriptor {
    version: 1,
    num_extensions: 19,
    supported_extensions: &EXTENSIONS.0 as *const _ as *const ExtensionDescriptor,
});

#[no_mangle]
#[used]
pub static wlcs_server_integration: Shared<ServerIntegration> = Shared(ServerIntegration {
    version: 1,
    create_server,
    destroy_server,
});

/// One nested nande. `base` is first, so wlcs's pointer is also ours.
#[repr(C)]
struct Server {
    base: DisplayServer,
    tmp: PathBuf,
    xvfb: Option<Child>,
    nande: Option<Child>,
    socket: Option<PathBuf>,
}

fn nande_bin() -> PathBuf {
    if let Some(p) = std::env::var_os("NANDE_BIN") {
        return PathBuf::from(p);
    }
    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/nande");
    if built.exists() {
        built
    } else {
        PathBuf::from("nande")
    }
}

fn have(prog: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file()))
        .unwrap_or(false)
}

/// A private Xvfb: (process, ":N").
fn xvfb() -> std::io::Result<(Child, String)> {
    let (mut r, w) = UnixStream::pair()?;
    let wfd = std::os::unix::io::AsRawFd::as_raw_fd(&w);
    let mut cmd = Command::new("Xvfb");
    cmd.args([
        "-displayfd",
        &wfd.to_string(),
        "-screen",
        "0",
        "1280x800x24",
        "-nolisten",
        "tcp",
    ])
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    // keep the write end open across exec
    unsafe {
        cmd.pre_exec(move || {
            let flags = libc::fcntl(wfd, libc::F_GETFD);
            libc::fcntl(wfd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    drop(w);
    r.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    while std::io::Read::read(&mut r, &mut byte)? == 1 && byte[0] != b'\n' {
        buf.push(byte[0]);
    }
    Ok((child, format!(":{}", String::from_utf8_lossy(&buf).trim())))
}

impl Server {
    fn start(&mut self) -> Result<(), String> {
        let home = self.tmp.join("home");
        let run = self.tmp.join("run");
        std::fs::create_dir_all(home.join(".config/nande")).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&run).map_err(|e| e.to_string())?;
        std::fs::set_permissions(&run, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .map_err(|e| e.to_string())?;
        std::fs::write(
            home.join(".config/nande/config.toml"),
            "[general]\ncity = \"Nowhere\"\n",
        )
        .map_err(|e| e.to_string())?;
        let (x, display) = xvfb().map_err(|e| format!("Xvfb: {e}"))?;
        self.xvfb = Some(x);
        let mut cmd = if have("dbus-run-session") {
            let mut c = Command::new("dbus-run-session");
            c.arg("--").arg(nande_bin());
            c
        } else {
            Command::new(nande_bin())
        };
        // nothing of the session wlcs runs in: only what nande needs
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &home)
            .env("XDG_RUNTIME_DIR", &run)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("DISPLAY", &display)
            .env("LANG", "C.UTF-8")
            .env("NANDE_TOUR", "0")
            // no gvfs FUSE mount in the private runtime dir: it outlives a
            // killed session and blocks removing the directory
            .env("GVFS_DISABLE_FUSE", "1")
            .env("GIO_USE_VFS", "local")
            .process_group(0);
        let log = std::fs::File::create(self.tmp.join("nande.log")).map_err(|e| e.to_string())?;
        cmd.stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("{}: {e}", nande_bin().display()))?;
        let t0 = Instant::now();
        let socket = loop {
            if let Some(s) = std::fs::read_dir(&run).ok().and_then(|d| {
                d.flatten().map(|e| e.path()).find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("wayland-") && !n.ends_with(".lock"))
                })
            }) {
                break s;
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!(
                    "nande exited ({status}); log: {}",
                    self.tmp.join("nande.log").display()
                ));
            }
            if t0.elapsed() > Duration::from_secs(20) {
                let _ = child.kill();
                return Err("nande made no Wayland socket in 20 s".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        self.nande = Some(child);
        self.socket = Some(socket);
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(mut c) = self.nande.take() {
            // the whole group: dbus-run-session, nande and its children
            let pg = c.id() as i32;
            unsafe { libc::kill(-pg, libc::SIGTERM) };
            let t0 = Instant::now();
            while c.try_wait().ok().flatten().is_none() && t0.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
            unsafe { libc::kill(-pg, libc::SIGKILL) };
            let _ = c.wait();
            // until every process of the group is gone (they write to tmp)
            let t0 = Instant::now();
            while unsafe { libc::kill(-pg, 0) } == 0 && t0.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let gvfs = self.tmp.join("run/gvfs");
        if gvfs.exists() {
            let _ = Command::new("fusermount3")
                .arg("-uz")
                .arg(&gvfs)
                .stderr(Stdio::null())
                .status();
        }
        if let Some(mut x) = self.xvfb.take() {
            let _ = x.kill();
            let _ = x.wait();
        }
        self.socket = None;
    }
}

unsafe fn server<'a>(s: *mut DisplayServer) -> &'a mut Server {
    &mut *(s as *mut Server)
}

unsafe extern "C" fn start(s: *mut DisplayServer) {
    if let Err(e) = server(s).start() {
        eprintln!("nande-wlcs: {e}");
    }
}

unsafe extern "C" fn stop(s: *mut DisplayServer) {
    server(s).stop();
}

unsafe extern "C" fn create_client_socket(s: *mut DisplayServer) -> c_int {
    let Some(path) = server(s).socket.clone() else {
        return -1;
    };
    match UnixStream::connect(&path) {
        Ok(c) => c.into_raw_fd(),
        Err(e) => {
            eprintln!("nande-wlcs: {}: {e}", path.display());
            -1
        }
    }
}

unsafe extern "C" fn position_window_absolute(
    _: *mut DisplayServer,
    _: *mut c_void,
    _: *mut c_void,
    _: c_int,
    _: c_int,
) {
}

unsafe extern "C" fn pointer_motion(_: *mut Pointer, _: i32, _: i32) {}
unsafe extern "C" fn pointer_button(_: *mut Pointer, _: c_int) {}
unsafe extern "C" fn pointer_destroy(p: *mut Pointer) {
    drop(Box::from_raw(p));
}

unsafe extern "C" fn create_pointer(_: *mut DisplayServer) -> *mut Pointer {
    Box::into_raw(Box::new(Pointer {
        version: 1,
        move_absolute: pointer_motion,
        move_relative: pointer_motion,
        button_up: pointer_button,
        button_down: pointer_button,
        destroy: pointer_destroy,
    }))
}

unsafe extern "C" fn touch_at(_: *mut Touch, _: i32, _: i32) {}
unsafe extern "C" fn touch_up(_: *mut Touch) {}
unsafe extern "C" fn touch_destroy(t: *mut Touch) {
    drop(Box::from_raw(t));
}

unsafe extern "C" fn create_touch(_: *mut DisplayServer) -> *mut Touch {
    Box::into_raw(Box::new(Touch {
        version: 1,
        touch_down: touch_at,
        touch_move: touch_at,
        touch_up,
        destroy: touch_destroy,
    }))
}

unsafe extern "C" fn get_descriptor(_: *const DisplayServer) -> *const IntegrationDescriptor {
    &DESCRIPTOR.0
}

unsafe extern "C" fn create_server(
    _argc: c_int,
    _argv: *const *const c_char,
) -> *mut DisplayServer {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let tmp = std::env::temp_dir().join(format!(
        "nande-wlcs-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let s = Box::new(Server {
        base: DisplayServer {
            version: 2,
            start,
            stop,
            create_client_socket,
            position_window_absolute,
            create_pointer,
            create_touch,
            get_descriptor,
        },
        tmp,
        xvfb: None,
        nande: None,
        socket: None,
    });
    Box::into_raw(s) as *mut DisplayServer
}

unsafe extern "C" fn destroy_server(s: *mut DisplayServer) {
    let mut s = Box::from_raw(s as *mut Server);
    s.stop();
    let _ = std::fs::remove_dir_all(&s.tmp);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn descriptor_lists_core_and_xdg_shell() {
        let d = unsafe { &*get_descriptor(std::ptr::null()) };
        let names: Vec<&str> = (0..d.num_extensions)
            .map(|i| {
                unsafe { CStr::from_ptr((*d.supported_extensions.add(i)).name) }
                    .to_str()
                    .unwrap()
            })
            .collect();
        assert_eq!(names.len(), EXTENSIONS.0.len());
        assert!(names.contains(&"wl_compositor") && names.contains(&"xdg_wm_base"));
    }

    #[test]
    fn server_round_trip_without_start() {
        unsafe {
            let s = (wlcs_server_integration.0.create_server)(0, std::ptr::null());
            assert_eq!((*s).version, 2);
            // not started: no socket to give out
            assert_eq!(((*s).create_client_socket)(s), -1);
            let p = ((*s).create_pointer)(s);
            ((*p).move_absolute)(p, 256, 256);
            ((*p).destroy)(p);
            (wlcs_server_integration.0.destroy_server)(s);
        }
    }
}
