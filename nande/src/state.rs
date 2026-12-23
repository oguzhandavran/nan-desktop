//! Compositor state: smithay protocol states plus NaNDE's own model.
//!
//! Model: 9 global workspaces; every screen (output) shows exactly one of them,
//! xmonad-style. Switching to a workspace that another screen shows swaps the two.

use std::{ffi::OsString, sync::Arc};

use smithay::{
    backend::{
        egl::EGLDevice,
        renderer::{gles::GlesRenderer, ImportDma},
        session::libseat::LibSeatSession,
    },
    desktop::{PopupManager, Space, Window, WindowSurfaceType},
    input::{keyboard::XkbConfig, pointer::CursorImageStatus, Seat, SeatState},
    output::Output,
    reexports::{
        calloop::{generic::Generic, EventLoop, Interest, LoopSignal, Mode, PostAction},
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
            Display, DisplayHandle,
        },
    },
    utils::{Logical, Physical, Point, Rectangle, SERIAL_COUNTER},
    wayland::{
        compositor::{with_states, CompositorClientState, CompositorState},
        dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufState},
        output::OutputManagerState,
        selection::{data_device::DataDeviceState, primary_selection::PrimarySelectionState},
        shell::xdg::{decoration::XdgDecorationState, XdgShellState, XdgToplevelSurfaceData},
        shm::ShmState,
        socket::ListeningSocketSource,
        viewporter::ViewporterState,
        xdg_activation::XdgActivationState,
    },
};

use crate::grid::CellRect;
use crate::launcher::Launcher;
use crate::notify::{self, Notification, Reason};
use crate::stats::Stats;
use crate::layout::{self, Workspace, WORKSPACES};

pub use crate::config::{Config, ModKey};

/// A window placed on a screen.
pub struct Tile {
    pub window: Window,
    pub frame: CellRect,
    /// Client area in global logical pixels; the window is cropped to it.
    pub area: Rectangle<i32, Logical>,
    pub focused: bool,
    pub floating: bool,
    pub fullscreen: bool,
}

/// One output and the character grid laid over it.
pub struct Screen {
    pub output: Output,
    pub origin: Point<i32, Logical>,
    pub size: (i32, i32),
    pub cols: i32,
    pub rows: i32,
    pub workspace: usize,
    pub tiles: Vec<Tile>,
    pub brain: crate::brain::Brain,
    pub wall: Option<crate::wallpaper::Cells>,
    /// Cells taken by layer-shell exclusive zones: top, right, bottom, left.
    pub reserved: [i32; 4],
    /// Physical pixels per logical one; `size` and the cell grid are logical.
    pub scale: f64,
}

impl Screen {
    /// The screen in physical pixels.
    pub fn physical(&self) -> (i32, i32) {
        ((self.size.0 as f64 * self.scale).round() as i32, (self.size.1 as f64 * self.scale).round() as i32)
    }

    /// A logical rectangle on this screen in physical pixels.
    pub fn to_phys(&self, r: Rectangle<i32, Physical>) -> Rectangle<i32, Physical> {
        let s = self.scale;
        let (x0, y0) = ((r.loc.x as f64 * s).round() as i32, (r.loc.y as f64 * s).round() as i32);
        let (x1, y1) = (((r.loc.x + r.size.w) as f64 * s).round() as i32, ((r.loc.y + r.size.h) as f64 * s).round() as i32);
        let (pw, ph) = self.physical();
        Rectangle::new((x0.min(pw), y0.min(ph)).into(), ((x1.min(pw) - x0).max(0), (y1.min(ph) - y0).max(0)).into())
    }

    pub fn rect(&self) -> Rectangle<i32, Logical> {
        Rectangle::new(self.origin, self.size.into())
    }
    /// Where windows may go: below the bar, above the hint line, 1-cell margin.
    pub fn work_area(&self) -> CellRect {
        // a layer bar's strip comes off the edge it sits on
        let [t, r, b, l] = self.reserved;
        let top = 2.max(t);
        let left = 1.max(l);
        CellRect::new(left, top, self.cols - left - 1.max(r), self.rows - top - 1.max(b))
    }
}

pub struct Nan {
    pub start_time: std::time::Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,
    pub loop_signal: LoopSignal,

    pub space: Space<Window>,
    pub popups: PopupManager,
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    #[allow(dead_code)] // globals must stay alive
    pub xdg_decoration_state: XdgDecorationState,
    pub shm_state: ShmState,
    #[allow(dead_code)]
    pub output_manager_state: OutputManagerState,
    #[allow(dead_code)]
    pub viewporter_state: ViewporterState,
    pub dmabuf_state: DmabufState,
    pub dmabuf_global: Option<DmabufGlobal>,
    pub seat_state: SeatState<Nan>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    pub activation_state: XdgActivationState,
    pub seat: Seat<Self>,
    /// Seats made by remote desktop servers (ext-transient-seat-v1).
    pub transient_seats: Vec<crate::tseat::Transient>,

    pub config: Config,
    pub workspaces: Vec<Workspace>,
    pub screens: Vec<Screen>,
    /// Index into `screens` that has keyboard focus.
    pub active: usize,
    pub cell_w: i32,
    pub cell_h: i32,
    pub pointer_loc: Point<f64, Logical>,
    pub cursor_status: CursorImageStatus,
    /// Set by the TTY backend; used for VT switching.
    pub session: Option<LibSeatSession>,
    /// `nande --headless`: the VNC socket viewers reach the session on.
    pub vnc_socket: Option<std::path::PathBuf>,

    pub launcher: Option<Launcher>,
    pub dashboard: bool,
    pub notifications: Vec<Notification>,
    pub notify_conn: Option<zbus::blocking::Connection>,
    /// FileManager1 and the FileChooser portal (xdg.rs)
    pub xdg_conns: Vec<zbus::blocking::Connection>,
    /// The desktop folder at the left edge (desk.rs)
    pub desk: Option<crate::desk::Desk>,
    pub stats: Stats,
    pub osd: crate::media::OsdSlot,
    pub lock: Option<crate::lock::Lock>,
    /// A lock client's hold on the session (ext-session-lock-v1).
    pub ext_lock: Option<crate::sessionlock::ExtLock>,
    /// Quitting: the apps were asked to close at this moment.
    pub quitting: Option<std::time::Instant>,
    pub session_lock_state: smithay::wayland::session_lock::SessionLockManagerState,
    /// a press on a file manager row: where, and the files it would drag
    pub files_press: Option<(smithay::utils::Point<f64, smithay::utils::Logical>, Vec<std::path::PathBuf>)>,
    /// files being dragged out of the file manager
    pub file_drag: Option<crate::dnd::FileDrag>,
    /// an app's drag while the file manager is open: its file list, once read
    /// explicit sync, when the GPU can (udev backend only)
    /// VR headsets offered for lease (udev backend only)
    pub drm_lease: Option<crate::lease::Lease>,
    pub syncobj_state: Option<smithay::wayland::drm_syncobj::DrmSyncobjState>,
    pub app_drag: Option<std::sync::Arc<std::sync::Mutex<Option<String>>>>,
    pub lock_tx: Option<smithay::reexports::calloop::channel::Sender<Result<(), String>>>,
    /// Hidden windows, most recent last. Not on any workspace.
    pub minimized: Vec<Window>,
    /// Floated before their size was known: they pick a size themselves and
    /// the frame fits it at their first real commit.
    pub fit_pending: Vec<Window>,
    /// Touchpad swipe in progress: fingers, accumulated dx, dy.
    pub gesture: Option<(u32, f64, f64)>,
    /// Calendar overlay.
    pub calendar: Option<crate::calendar::Calendar>,
    /// mod+r: the reminders.
    pub reminders: Option<crate::reminders::Panel>,
    /// mod+shift+t: the kanban to-do board.
    pub kanban: Option<crate::kanban::Board>,
    /// Sticky notes on the first screen's desktop.
    pub notes: crate::notes::Notes,
    pub drawers: crate::drawers::Drawers,
    /// World clocks, stopwatch, timer, the alarm's ring.
    pub clocks: crate::clocks::Clocks,
    /// mod+z: their panel.
    pub clock_panel: Option<crate::clocks::Panel>,
    /// When the reminders were last looked at (None: not yet).
    pub remind_last: Option<chrono::NaiveDateTime>,
    /// Clickable spans of the bar, filled while drawing: (screen, x0, x1, what).
    pub bar_hits: std::cell::RefCell<Vec<(usize, i32, i32, BarHit)>>,
    /// Tabs on a monocle frame: (screen, row, x0, x1, index in the workspace's windows)
    pub tab_hits: std::cell::RefCell<Vec<(usize, i32, i32, i32, usize)>>,
    /// Workspace overview click targets, drawn this frame: (cells, workspace, window row).
    pub overview_hits: std::cell::RefCell<Vec<(crate::grid::CellRect, usize, Option<usize>)>>,
    /// where the overview shows windows live: (cells, window)
    pub overview_thumbs: std::cell::RefCell<Vec<(crate::grid::CellRect, Window)>>,
    /// a press on a window in the overview: (workspace, window), for dragging it elsewhere
    pub overview_press: Option<(usize, usize)>,
    pub osk: Option<crate::osk::Osk>,
    /// touch points that went to the on-screen keyboard
    pub touch_swallowed: Vec<smithay::backend::input::TouchSlot>,
    /// Mouse move/resize of a floating window in progress.
    pub drag: Option<Drag>,
    /// Exit code 75 tells nande-session to start the new binary.
    pub restart: bool,
    /// Screen magnifier factor (1.0 = off), around the pointer.
    pub zoom: f64,
    /// Accessibility: where the magnifier looks when it follows the keyboard
    /// (focus, text cursor) instead of the pointer; global logical pixels.
    pub zoom_at: Option<Point<f64, Logical>>,
    /// The colour filter the screen is drawn through.
    pub filter: crate::access::Filter,
    /// Something changed every pixel (a colour filter): repaint whole screens.
    pub redraw_all: bool,
    /// Screen reader, auto keyboard, focus tracking.
    pub a11y: crate::access::State,
    /// Windows of a restored session still to appear.
    pub session_pending: Vec<crate::session::Pending>,
    pub wallpaper: Option<crate::wallpaper::Wallpaper>,
    pub weather: crate::weather::Slot,
    pub weather_panel: bool,
    /// Power menu open, with the selected row.
    pub power: Option<usize>,
    pub help: bool,
    /// the first-run tour (tour.rs), when showing
    pub tour: Option<crate::tour::Tour>,
    pub net: crate::net::Slot,
    /// Do not disturb: notifications go to the history without a toast.
    pub dnd: bool,
    /// Writing a reply to a notification: its id and the text so far.
    pub reply: Option<(u32, String)>,
    /// Apps opened up in the notification center's groups.
    pub center_open: Vec<String>,
    pub loop_handle: smithay::reexports::calloop::LoopHandle<'static, Nan>,
    /// the fast timer for an animated picture is running
    pub gif_timer: bool,
    /// Past notifications, oldest first.
    pub history: Vec<Notification>,
    /// Notification center open, with the selected row (0 = newest).
    pub center: Option<usize>,
    /// Clipboard history, newest last.
    pub clips: Vec<String>,
    /// Clipboard panel open, with the selected row (0 = newest).
    pub clip_panel: Option<usize>,
    /// System tray items (filled by D-Bus threads) and the open item menu.
    pub tray: crate::tray::Slot,
    pub tray_menu: Option<crate::tray::Menu>,
    /// Item keys in bar order, as last drawn (BarHit::Tray indexes this).
    pub tray_hits: std::cell::RefCell<Vec<String>>,
    /// Where the open tray menu is drawn, for clicks.
    pub tray_menu_rect: std::cell::Cell<Option<(usize, crate::grid::CellRect)>>,
    /// Bar column of the last tray click: the menu hangs from it.
    pub tray_anchor: i32,
    pub float_memory: crate::windows::FloatMemory,
    /// Windows that asked for attention, oldest first.
    pub urgent: Vec<Window>,
    /// The scratchpad terminal (shown or hidden).
    pub scratch: Option<Window>,
    /// Keep awake: idle never blanks, locks or suspends.
    pub caffeine: bool,
    /// The workspace viewed before the current one (mod+backspace, or the
    /// current number again).
    pub prev_ws: Option<usize>,
    /// [[output]] config changed; the backend re-applies it.
    pub outputs_changed: bool,
    /// wlr-output-management: known monitors, client overrides, managers.
    pub outman: crate::outman::OutputManagement,
    /// A layer surface given the keyboard by a click (on-demand interactivity).
    pub layer_focus: Option<WlSurface>,
    /// Font size in pixels now, the configured one, and a change the backend applies.
    pub font_px: f32,
    pub font_px_default: f32,
    pub font_change: Option<f32>,
    /// Workspace switch wipe: started, direction, screen.
    pub transition: Option<(std::time::Instant, i32, usize)>,
    pub settings: Option<crate::settings::Settings>,
    pub files: Option<crate::files::Files>,
    /// The built-in text editor (over the file manager when opened from it).
    pub editor: Option<crate::editor::Editor>,
    /// the other open files: tabs before the shown one, then after it
    pub editor_tabs: Vec<crate::editor::Editor>,
    /// language servers for the editor's files
    pub lsp: crate::editor::lsp::Servers,
    /// where the shown file sits among the tabs
    pub editor_pos: usize,
    /// The picture viewer, full screen over everything.
    pub image_view: Option<crate::imageview::ImageView>,
    pub tasks: Option<crate::tasks::Tasks>,
    /// The disk tool, archive browser or font viewer (apps.rs).
    pub app: Option<Box<dyn crate::apps::App>>,
    pub app_wheel_acc: f64,
    pub displays: Option<crate::displays::Displays>,
    pub overview: Option<crate::overview::Overview>,
    /// Pinned floating windows: they follow the active screen to every workspace.
    pub sticky: Vec<Window>,
    /// Dashboard quick toggle buttons drawn this frame: (cells, toggle).
    pub dash_hits: std::cell::RefCell<Vec<(CellRect, usize)>>,
    /// wheel travel over the bar not yet turned into a step
    pub bar_scroll_acc: f64,
    pub printing: std::sync::Arc<std::sync::Mutex<crate::printers::Printing>>,
    pub updates: std::sync::Arc<std::sync::Mutex<crate::updates::Updates>>,
    /// Printers already reported as stopped.
    pub printers_told: Vec<String>,
    pub gamma: crate::gamma::Gamma,
    pub profiles: crate::profiles::Slot,
    /// Windows by last focus, newest first (alt+tab order).
    pub mru: Vec<Window>,
    pub switcher: Option<crate::switcher::Switcher>,
    pub recording: Option<crate::record::Recording>,
    /// The "what to record" menu: the chosen row.
    pub record_menu: Option<usize>,
    /// Polkit password dialogs, the first one is shown.
    pub polkit: Vec<crate::polkit::Dialog>,
    pub polkit_tx: Option<smithay::reexports::calloop::channel::Sender<crate::polkit::Event>>,
    /// Inhibits taken over D-Bus (org.freedesktop.ScreenSaver).
    pub dbus_inhibits: crate::screensaver::Slot,
    /// Now playing (MPRIS), filled by a worker thread.
    pub mpris: crate::mpris::Slot,
    pub viz: crate::viz::Slot,
    /// Claude Code quota from the statusline file.
    pub claude: Option<crate::claude::Quota>,
    pub claude_mtime: Option<std::time::SystemTime>,
    /// The open bar dropdown, the bar column it hangs from, where it was
    /// drawn and its clickable parts (x0, x1, y, what).
    pub drop: Option<crate::dropdown::Drop>,
    pub drop_x: i32,
    pub drop_rect: std::cell::Cell<Option<(usize, crate::grid::CellRect)>>,
    pub drop_hits: std::cell::RefCell<Vec<(i32, i32, i32, crate::dropdown::Hit)>>,
    pub clip_tx: Option<smithay::reexports::calloop::channel::Sender<String>>,
    /// Toast rectangles from the last overlay draw: (screen, rect, id).
    pub toast_hits: std::cell::RefCell<Vec<(usize, CellRect, u32)>>,
    /// Action buttons on toasts: (screen, cells, notification, action key). Checked before the toast.
    pub toast_buttons: std::cell::RefCell<Vec<(usize, CellRect, u32, String)>>,
    pub captures: crate::capture::Captures,
    pub shot_select: Option<crate::shot::Select>,
    /// Waiting for a click to read a pixel's color.
    pub color_pick: bool,
    /// The ScreenCast / Screenshot portal: its pickers and streams.
    pub portal: crate::portal::PortalState,
    /// xdg-toplevel-drag: windows carried along by a drag (torn-off tabs).
    pub toplevel_drags: crate::toplevel_drag::ToplevelDrags,
    #[allow(dead_code)]
    pub screencopy: crate::capture::ScreencopyState,
    pub protocols: crate::protocols::Protocols,
    /// Drawing tablets (zwp_tablet_v2).
    pub tablets: crate::tablet::Tablets,
    /// Sticky, slow, bounce and mouse keys.
    pub access: crate::access::Access,
    /// Surfaces holding idle off (idle-inhibit).
    pub inhibitors: Vec<WlSurface>,
    pub idle: crate::idle::Idle,
    /// libinput pointer devices, re-configured when the config changes.
    pub input_devices: Vec<smithay::reexports::input::Device>,
    pub config_mtime: Option<std::time::SystemTime>,
    /// Active xkb layout index (for the bar).
    pub layout_idx: usize,
    /// Wi-Fi / Bluetooth panel.
    pub net_panel: Option<crate::net::Panel>,
}

pub struct Drag {
    pub window: Window,
    pub start: Point<f64, Logical>,
    pub rect: CellRect,
    pub resize: bool,
    /// it was tiled: dropped on another tiled window, it takes that place
    pub tiled: bool,
    /// the tiled window under the pointer, where a drop would put it
    pub target: Option<Window>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BarHit {
    Power,
    Workspace(usize),
    Minimized,
    Clock,
    /// 0 wifi, 1 bluetooth, 2 sound
    Net(usize),
    Layout,
    /// Index into `tray_hits`.
    Tray(usize),
    Media,
    Claude,
    /// The tiling layout symbol.
    LayoutCycle,
    /// "awake": keep-awake is on.
    Caffeine,
    NightLight,
    Record,
    /// The weather: opens the weather panel.
    Weather,
    /// "upd N": opens a terminal that upgrades.
    Updates,
    /// The side drawers' switches: 0 left, 1 right.
    Drawer(usize),
}

impl Nan {
    pub fn new(event_loop: &mut EventLoop<'static, Nan>, display: Display<Self>, config: Config) -> Self {
        let dh = display.handle();
        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let xdg_decoration_state = XdgDecorationState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let viewporter_state = ViewporterState::new::<Self>(&dh);
        // any client may lock (only the one that locked can unlock)
        let session_lock_state = smithay::wayland::session_lock::SessionLockManagerState::new::<Self, _>(&dh, crate::security::privileged);
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);
        let screencopy = crate::capture::ScreencopyState::new(&dh);
        crate::outman::init(&dh);
        crate::gamma::init(&dh);
        let protocols = crate::protocols::Protocols::new(&dh, event_loop.handle(), &primary_selection_state);
        let tablets = crate::tablet::Tablets::new(&dh);
        crate::vpointer::init(&dh);
        crate::tseat::init(&dh);
        crate::toplevel_drag::init(&dh);
        crate::colormgmt::init(&dh);
        let activation_state = XdgActivationState::new::<Self>(&dh);
        let mut seat_state = SeatState::new();
        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, crate::seat::from_env());
        let xkb = XkbConfig {
            layout: &config.xkb_layout,
            variant: &config.xkb_variant,
            options: config.xkb_options.clone(),
            ..Default::default()
        };
        if let Err(e) = seat.add_keyboard(xkb, 300, 30) {
            tracing::warn!("keymap {:?} failed ({e:?}), falling back to us", config.xkb_layout);
            seat.add_keyboard(Default::default(), 300, 30).expect("keyboard");
        }
        seat.add_pointer();
        seat.add_touch();

        let socket_name = init_listener(display, event_loop);

        Self {
            start_time: std::time::Instant::now(),
            socket_name,
            display_handle: dh,
            loop_signal: event_loop.get_signal(),
            space: Space::default(),
            popups: PopupManager::default(),
            compositor_state,
            xdg_shell_state,
            xdg_decoration_state,
            shm_state,
            output_manager_state,
            viewporter_state,
            dmabuf_state: DmabufState::new(),
            dmabuf_global: None,
            seat_state,
            data_device_state,
            primary_selection_state,
            activation_state,
            seat,
            transient_seats: Vec::new(),
            config,
            workspaces: (0..WORKSPACES).map(|_| Workspace::default()).collect(),
            screens: Vec::new(),
            active: 0,
            cell_w: 8,
            cell_h: 16,
            pointer_loc: (0.0, 0.0).into(),
            cursor_status: CursorImageStatus::default_named(),
            session: None,
            vnc_socket: None,
            launcher: None,
            dashboard: false,
            notifications: Vec::new(),
            notify_conn: None,
            xdg_conns: Vec::new(),
            desk: None,
            stats: Stats::new(),
            osd: Default::default(),
            lock: None,
            ext_lock: None,
            quitting: None,
            session_lock_state,
            files_press: None,
            file_drag: None,
            app_drag: None,
            syncobj_state: None,
            drm_lease: None,
            lock_tx: None,
            minimized: Vec::new(),
            fit_pending: Vec::new(),
            gesture: None,
            calendar: None,
            reminders: None,
            kanban: None,
            notes: crate::notes::Notes::load(),
            drawers: crate::drawers::Drawers::default(),
            clocks: crate::clocks::Clocks::load(),
            clock_panel: None,
            remind_last: None,
            bar_hits: Default::default(),
            tab_hits: Default::default(),
            overview_hits: Default::default(),
            overview_thumbs: Default::default(),
            overview_press: None,
            osk: None,
            touch_swallowed: Vec::new(),
            drag: None,
            restart: false,
            zoom: 1.0,
            zoom_at: None,
            filter: Default::default(),
            redraw_all: false,
            a11y: Default::default(),
            session_pending: Vec::new(),
            weather: Default::default(),
            weather_panel: false,
            power: None,
            help: false,
            tour: None,
            net: Default::default(),
            dnd: false,
            loop_handle: event_loop.handle(),
            gif_timer: false,
            history: Vec::new(),
            reply: None,
            center_open: Vec::new(),
            center: None,
            clips: Vec::new(),
            clip_panel: None,
            tray: Default::default(),
            tray_menu: None,
            tray_hits: Default::default(),
            tray_menu_rect: Default::default(),
            tray_anchor: 0,
            float_memory: crate::windows::FloatMemory::load(),
            urgent: Vec::new(),
            scratch: None,
            caffeine: crate::idle::caffeine_marker().exists(),
            prev_ws: None,
            outputs_changed: false,
            outman: Default::default(),
            layer_focus: None,
            font_px: 16.0,
            font_px_default: 16.0,
            font_change: None,
            transition: None,
            settings: None,
            files: None,
            editor: None,
            editor_tabs: Vec::new(),
            lsp: Default::default(),
            editor_pos: 0,
            image_view: None,
            tasks: None,
            app: None,
            app_wheel_acc: 0.0,
            displays: None,
            overview: None,
            bar_scroll_acc: 0.0,
            dash_hits: Default::default(),
            sticky: Vec::new(),
            printing: Default::default(),
            updates: Default::default(),
            printers_told: Vec::new(),
            gamma: Default::default(),
            profiles: Default::default(),
            mru: Vec::new(),
            switcher: None,
            recording: None,
            record_menu: None,
            polkit: Vec::new(),
            polkit_tx: None,
            dbus_inhibits: Default::default(),
            mpris: Default::default(),
            viz: Default::default(),
            claude: None,
            claude_mtime: None,
            drop: None,
            drop_x: 0,
            drop_rect: Default::default(),
            drop_hits: Default::default(),
            clip_tx: None,
            toast_hits: Default::default(),
            toast_buttons: Default::default(),
            captures: Default::default(),
            shot_select: None,
            color_pick: false,
            portal: Default::default(),
            toplevel_drags: Default::default(),
            screencopy,
            protocols,
            tablets,
            access: Default::default(),
            inhibitors: Vec::new(),
            idle: Default::default(),
            input_devices: Vec::new(),
            config_mtime: crate::config::mtime(),
            layout_idx: 0,
            net_panel: None,
            wallpaper: crate::wallpaper::find().and_then(|p| {
                crate::wallpaper::Wallpaper::load(&p)
                    .inspect(|_| tracing::info!("wallpaper {}", p.display()))
                    .map_err(|e| tracing::warn!("wallpaper: {e}"))
                    .ok()
            }),
        }
    }

    /// Advertise linux-dmabuf so GPU clients skip the shm copy.
    pub fn init_dmabuf(&mut self, renderer: &GlesRenderer) {
        let formats = renderer.dmabuf_formats();
        let node = EGLDevice::device_for_display(renderer.egl_context().display())
            .ok()
            .and_then(|d| d.try_get_render_node().ok().flatten());
        let feedback = node.and_then(|n| DmabufFeedbackBuilder::new(n.dev_id(), formats.clone()).build().ok());
        let global = match feedback {
            Some(fb) => self
                .dmabuf_state
                .create_global_with_default_feedback::<Nan>(&self.display_handle, &fb),
            None => self.dmabuf_state.create_global::<Nan>(&self.display_handle, formats),
        };
        self.dmabuf_global = Some(global);
    }

    // ── screens ──

    /// The scale for an output: NANDE_SCALE, else its `[[output]] scale`, else 1.
    pub fn scale_for(&self, name: &str) -> f64 {
        let env = std::env::var("NANDE_SCALE").ok().and_then(|v| v.parse::<f64>().ok());
        env.or_else(|| self.output_conf(name).and_then(|o| o.scale)).filter(|s| s.is_finite()).unwrap_or(1.0).clamp(0.5, 4.0)
    }

    /// Add a screen of `w` x `h` physical pixels.
    pub fn add_screen(&mut self, output: Output, w: i32, h: i32, at: (i32, i32)) {
        let scale = self.scale_for(&output.name());
        output.change_current_state(None, None, Some(smithay::output::Scale::Fractional(scale)), None);
        let (w, h) = ((w as f64 / scale).round() as i32, (h as f64 / scale).round() as i32);
        let (x, y) = at;
        let shown: Vec<usize> = self.screens.iter().map(|s| s.workspace).collect();
        let workspace = (0..WORKSPACES).find(|i| !shown.contains(i)).unwrap_or(0);
        self.space.map_output(&output, (x, y));
        if self.screens.is_empty() {
            self.pointer_loc = ((x + w / 2) as f64, (y + h / 2) as f64).into();
        }
        self.screens.push(Screen {
            output,
            origin: (x, y).into(),
            size: (w, h),
            cols: w / self.cell_w,
            rows: h / self.cell_h,
            workspace,
            tiles: Vec::new(),
            brain: crate::brain::Brain::new(w / self.cell_w, h / self.cell_h),
            reserved: [0; 4],
            scale,
            wall: self
                .wallpaper
                .as_ref()
                .map(|wp| wp.render(w / self.cell_w, h / self.cell_h, self.cell_w, self.cell_h)),
        });
        self.relayout();
    }

    /// general.background changed: load the new picture (or none) and redraw.
    pub fn reload_background(&mut self) {
        self.wallpaper = crate::wallpaper::find().and_then(|p| {
            crate::wallpaper::Wallpaper::load(&p)
                .map_err(|e| {
                    tracing::warn!("wallpaper: {e}");
                    self.toast("background", &e, true);
                })
                .ok()
        });
        let (cw, ch) = (self.cell_w, self.cell_h);
        for s in &mut self.screens {
            s.wall = self.wallpaper.as_ref().map(|wp| wp.render(s.cols, s.rows, cw, ch));
        }
    }

    /// mod+minus / mod+plus / mod+0: the backend reloads the font.
    pub fn font_zoom(&mut self, step: i32) {
        let px = if step == 0 { self.font_px_default } else { (self.font_px + step as f32 * 2.0).clamp(8.0, 48.0) };
        if px != self.font_px {
            self.font_change = Some(px);
            self.osd_text(&format!("font {px:.0}px"));
        }
    }

    /// The backend loaded a new font: new cell size, every grid re-measured.
    pub fn set_cell_size(&mut self, px: f32, cw: i32, ch: i32) {
        self.font_px = px;
        self.cell_w = cw;
        self.cell_h = ch;
        for s in &mut self.screens {
            let (w, h) = s.size;
            s.cols = w / cw;
            s.rows = h / ch;
            s.brain.resize(s.cols, s.rows);
            if let Some(wp) = &self.wallpaper {
                s.wall = Some(wp.render(s.cols, s.rows, cw, ch));
            }
        }
        self.relayout();
    }

    /// A screen moved in the layout (config position change).
    pub fn move_screen(&mut self, output: &Output, at: (i32, i32)) {
        if let Some(s) = self.screens.iter_mut().find(|s| s.output == *output) {
            if (s.origin.x, s.origin.y) != at {
                s.origin = at.into();
                self.space.map_output(output, at);
                self.relayout();
            }
        }
    }

    /// The screen's mode changed: `w` x `h` physical pixels.
    pub fn resize_screen(&mut self, output: &Output, w: i32, h: i32) {
        if let Some(s) = self.screens.iter_mut().find(|s| s.output == *output) {
            let (w, h) = ((w as f64 / s.scale).round() as i32, (h as f64 / s.scale).round() as i32);
            if s.size != (w, h) {
                s.size = (w, h);
                s.cols = w / self.cell_w;
                s.rows = h / self.cell_h;
                s.brain.resize(s.cols, s.rows);
                if let Some(wp) = &self.wallpaper {
                    s.wall = Some(wp.render(s.cols, s.rows, self.cell_w, self.cell_h));
                }
                self.relayout();
            }
        }
    }

    /// `[[output]] scale` changed: new logical sizes, and the backend
    /// rasterizes the grid again at the new resolution.
    pub fn rescale(&mut self) {
        let mut changed = false;
        for si in 0..self.screens.len() {
            let want = self.scale_for(&self.screens[si].output.name());
            let s = &mut self.screens[si];
            if (want - s.scale).abs() < 1e-6 {
                continue;
            }
            let (pw, ph) = s.physical();
            s.scale = want;
            s.output.change_current_state(None, None, Some(smithay::output::Scale::Fractional(want)), None);
            s.size = ((pw as f64 / want).round() as i32, (ph as f64 / want).round() as i32);
            s.cols = s.size.0 / self.cell_w;
            s.rows = s.size.1 / self.cell_h;
            s.brain.resize(s.cols, s.rows);
            if let Some(wp) = &self.wallpaper {
                s.wall = Some(wp.render(s.cols, s.rows, self.cell_w, self.cell_h));
            }
            changed = true;
        }
        if changed {
            self.font_change = Some(self.font_px);
            self.relayout();
        }
    }

    pub fn remove_screen(&mut self, output: &Output) {
        let Some(i) = self.screens.iter().position(|s| s.output == *output) else {
            return;
        };
        self.space.unmap_output(output);
        let gone = self.screens.remove(i);
        let orphan = gone.workspace;
        // re-pack remaining screens left to right
        let mut x = 0;
        for s in &mut self.screens {
            s.origin = (x, 0).into();
            self.space.map_output(&s.output, (x, 0));
            x += s.size.0;
        }
        if self.active >= self.screens.len() {
            self.active = self.screens.len().saturating_sub(1);
        }
        // the pointer may have been on the screen that left
        if self.screen_at(self.pointer_loc).is_none() {
            if let Some(s) = self.screens.get(self.active) {
                self.pointer_loc = (s.origin.to_f64().x + s.size.0 as f64 / 2.0, s.size.1 as f64 / 2.0).into();
            }
        }
        // its windows are not lost: bring them here if this screen is idle, else say where they are
        if !self.screens.is_empty() && !self.workspaces[orphan].windows.is_empty() {
            if self.ws().windows.is_empty() {
                self.view(orphan);
            } else {
                let name = output.name();
                self.toast("screen disconnected", &format!("{name}: its windows are on workspace {}", orphan + 1), false);
            }
        }
        self.relayout();
    }

    pub fn screen_at(&self, p: Point<f64, Logical>) -> Option<usize> {
        self.screens.iter().position(|s| s.rect().to_f64().contains(p))
    }

    pub fn screen_of(&self, output: &Output) -> Option<usize> {
        self.screens.iter().position(|s| s.output == *output)
    }

    pub fn current_ws(&self) -> usize {
        self.screens.get(self.active).map(|s| s.workspace).unwrap_or(0)
    }
    pub fn ws(&self) -> &Workspace {
        &self.workspaces[self.current_ws()]
    }
    pub fn ws_mut(&mut self) -> &mut Workspace {
        let i = self.current_ws();
        &mut self.workspaces[i]
    }

    /// Show workspace `i` on the active screen, swapping with whoever shows it.
    pub fn view(&mut self, i: usize) {
        let Some(cur) = self.screens.get(self.active).map(|s| s.workspace) else {
            return;
        };
        if cur != i {
            self.prev_ws = Some(cur);
            if self.config.general.animations.unwrap_or(true) {
                self.transition = Some((std::time::Instant::now(), if i > cur { 1 } else { -1 }, self.active));
            }
        }
        if let Some(other) = self.screens.iter().position(|s| s.workspace == i) {
            self.screens[other].workspace = cur;
        }
        self.screens[self.active].workspace = i;
    }

    // ── layout ──

    /// Recompute tiles on every screen, configure + place windows, update focus.
    pub fn relayout(&mut self) {
        self.settle_urgent();
        self.carry_sticky();
        for si in 0..self.screens.len() {
            self.screens[si].reserved = self.layer_reserved(si);
            // clients draw at the screen's scale (wp_fractional_scale, else wl_surface's integer one)
            let scale = self.screens[si].scale;
            for t in &self.screens[si].tiles {
                if let Some(tl) = t.window.toplevel() {
                    crate::protocols::prefer_scale(tl.wl_surface(), scale);
                }
            }
            // the open side drawers push the windows in
            let (dl, dr) = self.drawer_widths(si);
            if dl > 0 {
                self.screens[si].reserved[3] = self.screens[si].reserved[3].max(dl + 1);
            }
            if dr > 0 {
                self.screens[si].reserved[1] = self.screens[si].reserved[1].max(dr + 1);
            }
            // a pinned desktop folder keeps windows off the left edge
            let desk = self.desk_reserve(si);
            if desk > 0 {
                self.screens[si].reserved[3] = self.screens[si].reserved[3].max(desk);
            }
            // windows make room for the on-screen keyboard
            if self.osk.as_ref().is_some_and(|o| o.screen == si) {
                self.screens[si].reserved[2] = self.screens[si].reserved[2].max(crate::osk::HEIGHT);
            }
        }
        self.note_focus();
        let (cw, ch) = (self.cell_w, self.cell_h);
        let visible: Vec<usize> = self.screens.iter().map(|s| s.workspace).collect();

        let mapped: Vec<Window> = self.space.elements().cloned().collect();
        for w in mapped {
            let shown = visible.iter().any(|&i| self.workspaces[i].windows.contains(&w));
            if !shown {
                self.space.unmap_elem(&w);
            }
        }

        for si in 0..self.screens.len() {
            let wsi = self.screens[si].workspace;
            let area = self.screens[si].work_area();
            self.auto_float(wsi, area);
            let s = &self.screens[si];
            let ws = &mut self.workspaces[wsi];
            // the focused floating window comes to the top
            if let Some(f) = ws.focused().cloned() {
                ws.raise(&f);
            }
            // fullscreen ends when focus moves to another window
            let drop_full = matches!((&ws.fullscreen, ws.focused()), (Some(f), Some(cur)) if f != cur);
            let unfull = if drop_full { ws.fullscreen.take() } else { None };
            if ws.layout == layout::Layout::Scroll {
                ws.follow_scroll();
            }
            if let Some(w) = unfull {
                set_fullscreen_state(&w, false);
            }
            let ws = &self.workspaces[wsi];
            let focused_w = ws.focused().cloned();
            let origin = s.origin;
            let screen_active = si == self.active;
            let mut tiles = Vec::new();
            if let Some(fw) = ws.fullscreen.clone() {
                // one window, the whole screen, pixel exact
                let size = s.size;
                configure(&fw, size, screen_active, true, false);
                self.space.map_element(fw.clone(), origin, true);
                tiles.push(Tile {
                    window: fw,
                    frame: CellRect::new(0, 0, s.cols, s.rows),
                    area: Rectangle::new(origin, size.into()),
                    focused: screen_active,
                    floating: false,
                    fullscreen: true,
                });
            } else {
                let mut tiled: Vec<&Window> = ws.windows.iter().filter(|w| ws.float_rect(w).is_none()).collect();
                let mono = ws.monocle;
                if ws.monocle {
                    // the focused tiled window, else the first one
                    let pick = tiled.iter().position(|w| Some(*w) == focused_w.as_ref()).unwrap_or(0);
                    tiled = tiled.into_iter().skip(pick).take(1).collect();
                } else if ws.layout == layout::Layout::Scroll {
                    tiled = tiled.into_iter().skip(ws.scroll).take(ws.scroll_visible()).collect();
                }
                let rects = if area.w > 12 && area.h > 6 {
                    let weights: Vec<f32> = tiled.iter().map(|w| ws.weight(w)).collect();
                    let params = layout::Params {
                        layout: ws.layout,
                        ratio: ws.ratio,
                        nmaster: ws.nmaster,
                        gap: self.config.gap(),
                        weights: &weights,
                    };
                    layout::tile(tiled.len(), area, &params)
                } else {
                    vec![]
                };
                let mut placed: Vec<(Window, CellRect, bool)> =
                    tiled.iter().map(|w| (*w).clone()).zip(rects).map(|(w, r)| (w, r, false)).collect();
                // floats after tiles, bottom to top, kept inside the work area
                for (w, r) in &ws.floating {
                    placed.push((w.clone(), clamp_rect(*r, area), true));
                }
                for (w, frame, floating) in placed {
                    let focused = screen_active && focused_w.as_ref() == Some(&w);
                    let inner = frame.inner();
                    let size = (inner.w * cw, inner.h * ch);
                    let loc = origin + Point::from((inner.x * cw, inner.y * ch));
                    // a float that has not picked its size yet: 0x0 lets it
                    let size = if floating && self.fit_pending.contains(&w) { (0, 0) } else { size };
                    configure(&w, size, focused, false, mono && !floating);
                    // floats are always raised so they stay above tiles in the space too
                    self.space.map_element(w.clone(), loc, focused || floating);
                    tiles.push(Tile {
                        window: w,
                        frame,
                        area: Rectangle::new(loc, size.into()),
                        focused,
                        floating,
                        fullscreen: false,
                    });
                }
            }
            // windows of this workspace that are not shown (monocle, fullscreen) leave the space
            let hidden: Vec<Window> =
                ws.windows.iter().filter(|w| !tiles.iter().any(|t| &t.window == *w)).cloned().collect();
            for w in hidden {
                self.space.unmap_elem(&w);
            }
            // render order is front to back: top float first, tiles last
            tiles.reverse();
            self.screens[si].tiles = tiles;
        }

        // nothing gets keys while locked
        let focus = if self.ext_lock.is_some() {
            self.lock_keyboard_focus()
        } else if self.lock.is_some() {
            None
        } else {
            self.layer_keyboard_focus()
                .or_else(|| self.ws().focused().and_then(|w| w.toplevel()).map(|t| t.wl_surface().clone()))
        };
        let keyboard = self.seat.get_keyboard().unwrap();
        if keyboard.current_focus() != focus {
            keyboard.set_focus(self, focus, SERIAL_COUNTER.next_serial());
        }
        // task bars and workspace lists see the new state at once
        self.sync_toplevels();
        self.sync_workspaces();
    }

    /// A short message in the OSD box (layout changes and the like).
    /// mod+ctrl+= / - / 0: the magnifier in steps of 1.5x, up to 8x.
    pub fn magnify(&mut self, step: i32) {
        self.zoom = match step {
            0 => 1.0,
            s if s > 0 => (self.zoom * 1.5).min(8.0),
            _ => (self.zoom / 1.5).max(1.0),
        };
        if self.zoom < 1.05 {
            self.zoom = 1.0;
        }
        let label = if self.zoom == 1.0 { crate::i18n::t("magnifier off").to_string() } else { format!("{} {:.1}x", crate::i18n::t("magnifier"), self.zoom) };
        self.osd_text(&label);
    }

    pub fn osd_text(&self, label: &str) {
        crate::access::say(label);
        *self.osd.lock().unwrap() =
            Some(crate::media::Osd { label: label.to_string(), value: None, muted: false, at: std::time::Instant::now() });
    }

    /// A centered overlay panel is showing.
    pub fn modal_open(&self) -> bool {
        self.launcher.is_some()
            || self.dashboard
            || self.help
            || self.tour.is_some()
            || self.power.is_some()
            || self.weather_panel
            || self.calendar.is_some()
            || self.reminders.is_some()
            || self.kanban.is_some()
            || self.clock_panel.is_some()
            || self.net_panel.is_some()
            || self.center.is_some()
            || self.clip_panel.is_some()
            || self.settings.is_some()
            || self.files.is_some()
            || self.editor.is_some()
            || self.image_view.is_some()
            || self.tasks.is_some()
            || self.app.is_some()
            || self.displays.is_some()
            || self.overview.is_some()
    }

    pub fn find_window(&self, surface: &WlSurface) -> Option<(usize, Window)> {
        self.workspaces.iter().enumerate().find_map(|(i, ws)| {
            ws.windows
                .iter()
                .find(|w| w.toplevel().is_some_and(|t| t.wl_surface() == surface))
                .map(|w| (i, w.clone()))
        })
    }

    pub fn surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        use smithay::wayland::shell::wlr_layer::Layer;
        // overlay/top layers, windows, bottom/background layers
        self.layer_surface_under(pos, &[Layer::Overlay, Layer::Top])
            .or_else(|| {
                self.space.element_under(pos).and_then(|(window, location)| {
                    window
                        .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                        .map(|(s, p)| (s, (p + location).to_f64()))
                })
            })
            .or_else(|| self.layer_surface_under(pos, &[Layer::Bottom, Layer::Background]))
    }

    pub fn spawn(&self, cmd: &[String]) {
        self.spawn_in(cmd, None);
    }

    /// Start a program, in `dir` if given.
    pub fn spawn_in(&self, cmd: &[String], dir: Option<&std::path::Path>) {
        let Some((prog, args)) = cmd.split_first() else {
            return;
        };
        let mut c = std::process::Command::new(prog);
        c.args(args);
        if let Some(d) = dir.filter(|d| d.is_dir()) {
            c.current_dir(d);
        }
        match c.spawn() {
            // reap it when it exits so it does not linger as a zombie
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => tracing::warn!("spawn {prog}: {e}"),
        }
    }

    /// The folder of the shell in the focused terminal, if the focused window
    /// is a terminal running a shell (mod+enter opens the next one there).
    pub fn focused_shell_dir(&self) -> Option<std::path::PathBuf> {
        use smithay::reexports::wayland_server::Resource;
        let w = self.ws().focused()?;
        let client = w.toplevel()?.wl_surface().client()?;
        let pid = client.get_credentials(&self.display_handle).ok()?.pid as u32;
        let children = |p: u32| -> Vec<u32> {
            std::fs::read_to_string(format!("/proc/{p}/task/{p}/children"))
                .unwrap_or_default()
                .split_whitespace()
                .filter_map(|n| n.parse().ok())
                .collect()
        };
        const SHELLS: &[&str] = &["bash", "zsh", "fish", "sh", "dash", "nu", "xonsh", "elvish", "ksh", "tcsh"];
        // down the newest children until a shell: terminal -> shell (kitty may have a helper between)
        let mut cur = pid;
        for _ in 0..3 {
            let next = *children(cur).last()?;
            let comm = std::fs::read_to_string(format!("/proc/{next}/comm")).unwrap_or_default();
            if SHELLS.contains(&comm.trim()) {
                return std::fs::read_link(format!("/proc/{next}/cwd")).ok();
            }
            cur = next;
        }
        None
    }

    // ── notifications ──

    pub fn notification(&mut self, msg: notify::Msg) {
        match msg {
            notify::Msg::Show(n) => {
                // the user's per-app choice: dropped, or history only
                let app = n.app.to_lowercase();
                let listed = |l: &[String]| l.iter().any(|a| !a.is_empty() && a.to_lowercase() == app);
                if listed(&self.config.general.notify_block) {
                    return;
                }
                let quiet_app = listed(&self.config.general.notify_quiet);
                // everything goes to the history; do-not-disturb keeps non-critical ones off screen
                match self.history.iter_mut().find(|x| x.id == n.id) {
                    Some(old) => *old = n.clone(),
                    None => {
                        self.history.push(n.clone());
                        if self.history.len() > crate::center::HISTORY {
                            self.history.remove(0);
                        }
                    }
                }
                if quiet_app || (self.quiet() && !n.critical) {
                    return;
                }
                match self.notifications.iter_mut().find(|x| x.id == n.id) {
                    Some(old) => *old = n,
                    None => {
                        // a new one is read out when speech is on
                        crate::access::say(&format!("{}. {}", n.summary, n.body));
                        self.notifications.push(n);
                    }
                }
            }
            notify::Msg::Close(id) => self.drop_notification(id, Reason::Closed),
        }
    }

    pub fn drop_notification(&mut self, id: u32, reason: Reason) {
        let before = self.notifications.len();
        self.notifications.retain(|n| n.id != id);
        if self.notifications.len() != before {
            if let Some(conn) = &self.notify_conn {
                notify::emit_closed(conn, id, reason);
            }
        }
    }

    // ── floating ──

    /// Frame for a window that starts floating: its own size if it has one, centered.
    pub fn float_frame(&self, w: &Window, area: CellRect) -> CellRect {
        if let Some(r) = self.recalled_float(w, area) {
            return r;
        }
        let g = w.geometry().size;
        let (_, max) = size_limits(w);
        let area_px = (area.w * self.cell_w, area.h * self.cell_h);
        let cells = |pw: i32, ph: i32| ((pw + self.cell_w - 1) / self.cell_w + 2, (ph + self.cell_h - 1) / self.cell_h + 2);
        // its own size, within its limits; else as big as it may be; else 3/5 of the room
        let cap = |v: i32, m: i32| if m > 0 { v.min(m) } else { v };
        let limited = |m: i32, room: i32| if m > 0 { m.min(room) } else { room * 3 / 5 };
        let (cols, rows) = if g.w > 40 && g.h > 40 {
            cells(cap(g.w, max.0), cap(g.h, max.1))
        } else if max.0 > 0 || max.1 > 0 {
            cells(limited(max.0, area_px.0), limited(max.1, area_px.1))
        } else {
            (area.w * 3 / 5, area.h * 3 / 5)
        };
        let (cols, rows) = (cols.min(area.w), rows.min(area.h));
        CellRect::new(area.x + (area.w - cols) / 2, area.y + (area.h - rows) / 2, cols, rows)
    }

    /// Dialogs (toplevels with a parent) and windows with a size limit
    /// smaller than the screen float (at their own size) unless the user
    /// tiled them.
    fn auto_float(&mut self, wsi: usize, area: CellRect) {
        let room = (area.w * self.cell_w, area.h * self.cell_h);
        let ws = &self.workspaces[wsi];
        let new: Vec<Window> = ws
            .windows
            .iter()
            .filter(|w| ws.float_rect(w).is_none() && !ws.forced_tiled.contains(w))
            .filter(|w| {
                let (_, max) = size_limits(w);
                let small = (max.0 > 0 && max.0 < room.0 * 9 / 10) || (max.1 > 0 && max.1 < room.1 * 9 / 10);
                small || w.toplevel().is_some_and(|t| t.parent().is_some())
            })
            .cloned()
            .collect();
        for w in new {
            self.float_new(wsi, &w, area);
        }
    }

    /// Float a new window; one whose size is not known yet picks it itself
    /// and its frame follows (`fit_float`).
    pub fn float_new(&mut self, wsi: usize, w: &Window, area: CellRect) {
        let r = self.float_frame(w, area);
        self.workspaces[wsi].set_float(w, r);
        let g = w.geometry().size;
        if (g.w <= 40 || g.h <= 40) && !self.fit_pending.contains(w) {
            self.fit_pending.push(w.clone());
        }
    }

    /// A pending window committed: fit its frame to the size it chose.
    pub fn fit_float(&mut self, w: &Window) {
        if !self.fit_pending.contains(w) {
            return;
        }
        let g = w.geometry().size;
        if g.w <= 40 || g.h <= 40 {
            return;
        }
        self.fit_pending.retain(|x| x != w);
        let Some((wsi, old)) = self.workspaces.iter().enumerate().find_map(|(i, ws)| ws.float_rect(w).map(|r| (i, r))) else { return };
        let Some(area) = self.screens.get(self.active).map(|s| s.work_area()) else { return };
        let (cols, rows) = (((g.w + self.cell_w - 1) / self.cell_w + 2).min(area.w), ((g.h + self.cell_h - 1) / self.cell_h + 2).min(area.h));
        // same middle as the placeholder frame, kept on screen
        let x = (old.x + (old.w - cols) / 2).clamp(area.x, area.x + area.w - cols);
        let y = (old.y + (old.h - rows) / 2).clamp(area.y, area.y + area.h - rows);
        let r = CellRect::new(x, y, cols, rows);
        self.workspaces[wsi].set_float(w, r);
        self.relayout();
    }

    /// Fullscreen on/off for `w` (the focused window when None).
    pub fn set_fullscreen(&mut self, w: Option<Window>, on: Option<bool>) {
        let Some(w) = w.or_else(|| self.ws().focused().cloned()) else { return };
        let Some(wsi) = self.workspaces.iter().position(|ws| ws.windows.contains(&w)) else { return };
        let ws = &mut self.workspaces[wsi];
        let now = ws.fullscreen.as_ref() == Some(&w);
        let want = on.unwrap_or(!now);
        if want {
            if let Some(old) = ws.fullscreen.replace(w.clone()) {
                if old != w {
                    set_fullscreen_state(&old, false);
                }
            }
            if let Some(i) = ws.windows.iter().position(|x| *x == w) {
                ws.focus = i;
            }
        } else if now {
            ws.fullscreen = None;
            set_fullscreen_state(&w, false);
        }
        self.relayout();
    }

    pub fn toggle_monocle(&mut self) {
        let ws = self.ws_mut();
        ws.monocle = !ws.monocle;
        self.relayout();
    }

    pub fn toggle_float(&mut self) {
        let Some(w) = self.ws().focused().cloned() else { return };
        let area = match self.screens.get(self.active) {
            Some(s) => s.work_area(),
            None => return,
        };
        if self.ws().float_rect(&w).is_some() {
            self.ws_mut().unfloat(&w);
        } else {
            let r = self.float_frame(&w, area);
            self.ws_mut().set_float(&w, r);
        }
        self.relayout();
    }

    /// Move (dx, dy) or resize (dw, dh) the focused floating window, in cells.
    pub fn nudge_float(&mut self, dx: i32, dy: i32, dw: i32, dh: i32) {
        let Some(w) = self.ws().focused().cloned() else { return };
        let Some(r) = self.ws().float_rect(&w) else {
            // a tiled window: arrows move focus, shift+arrows swap places
            let (ux, uy) = ((dx + dw).signum(), (dy + dh).signum());
            if dw != 0 || dh != 0 {
                self.swap_dir(ux, uy);
            } else {
                self.focus_dir(ux, uy);
            }
            return;
        };
        let r = CellRect::new(r.x + dx, r.y + dy, (r.w + dw).max(12), (r.h + dh).max(4));
        self.ws_mut().set_float(&w, r);
        self.remember_float(&w);
        self.relayout();
    }

    /// The window next to the focused one in a direction, as an index into
    /// the workspace, from what is on screen now.
    fn window_towards(&self, dx: i32, dy: i32) -> Option<usize> {
        let s = self.screens.get(self.active)?;
        let ws = self.ws();
        let cur = ws.focused()?;
        let shown: Vec<&Tile> = s.tiles.iter().filter(|t| !t.fullscreen).collect();
        let frames: Vec<CellRect> = shown.iter().map(|t| t.frame).collect();
        let from = shown.iter().position(|t| &t.window == cur)?;
        let to = layout::neighbour(&frames, from, dx, dy)?;
        ws.windows.iter().position(|w| *w == shown[to].window)
    }

    /// Focus the neighbour in a direction; past the edge, the screen there.
    pub fn focus_dir(&mut self, dx: i32, dy: i32) {
        if let Some(i) = self.window_towards(dx, dy) {
            self.ws_mut().focus = i;
        } else if let Some(si) = self.screen_towards(dx, dy) {
            self.active = si;
        }
        self.relayout();
    }

    pub fn swap_dir(&mut self, dx: i32, dy: i32) {
        if let Some(i) = self.window_towards(dx, dy) {
            self.ws_mut().swap_with(i);
            self.relayout();
        }
    }

    /// The nearest screen whose middle lies in a direction from the active one.
    fn screen_towards(&self, dx: i32, dy: i32) -> Option<usize> {
        let a = self.screens.get(self.active)?;
        let mid = |s: &Screen| (s.origin.x + s.size.0 / 2, s.origin.y + s.size.1 / 2);
        let (ax, ay) = mid(a);
        self.screens
            .iter()
            .enumerate()
            .filter(|(i, s)| {
                let (x, y) = mid(s);
                *i != self.active && (dx == 0 || (x - ax).signum() == dx) && (dy == 0 || (y - ay).signum() == dy)
            })
            .min_by_key(|(_, s)| {
                let (x, y) = mid(s);
                (x - ax).abs() + (y - ay).abs()
            })
            .map(|(i, _)| i)
    }

    /// Start dragging `w`; a tiled window is made floating at its current frame.
    pub fn begin_drag(&mut self, w: Window, resize: bool) {
        let si = self.active;
        let frame = self
            .screens
            .get(si)
            .and_then(|s| s.tiles.iter().find(|t| t.window == w).map(|t| t.frame));
        let rect = match self.ws().float_rect(&w).or(frame) {
            Some(r) => r,
            None => return,
        };
        let ws = self.ws_mut();
        let tiled = ws.float_rect(&w).is_none();
        ws.set_float(&w, rect);
        if let Some(i) = ws.windows.iter().position(|x| *x == w) {
            ws.focus = i;
        }
        self.drag = Some(Drag { window: w, start: self.pointer_loc, rect, resize, tiled, target: None });
        self.relayout();
    }

    pub fn update_drag(&mut self) {
        let Some(d) = &self.drag else { return };
        let delta = self.pointer_loc - d.start;
        let dc = (delta.x / self.cell_w as f64).round() as i32;
        let dr = (delta.y / self.cell_h as f64).round() as i32;
        let r = d.rect;
        let r = if d.resize {
            CellRect::new(r.x, r.y, (r.w + dc).max(12), (r.h + dr).max(4))
        } else {
            CellRect::new(r.x + dc, r.y + dr, r.w, r.h)
        };
        let w = d.window.clone();
        let target = if d.tiled && !d.resize { self.tile_under_pointer(&w) } else { None };
        let retarget = d.target != target;
        if let Some(d) = self.drag.as_mut() {
            d.target = target;
        }
        let ws = self.ws_mut();
        if ws.float_rect(&w) != Some(r) {
            ws.set_float(&w, r);
            self.relayout();
        } else if retarget {
            self.relayout();
        }
    }

    /// The tiled window (not `but`) whose frame is under the pointer.
    fn tile_under_pointer(&self, but: &Window) -> Option<Window> {
        let s = self.screens.get(self.active)?;
        let local = self.pointer_loc - s.origin.to_f64();
        let (c, r) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        s.tiles
            .iter()
            .find(|t| !t.floating && !t.fullscreen && t.window != *but && c >= t.frame.x && c < t.frame.x + t.frame.w && r >= t.frame.y && r < t.frame.y + t.frame.h)
            .map(|t| t.window.clone())
    }

    /// The end of a window drag: a tiled window dropped on another tiled
    /// one is tiled again in its place (the two swap); else it floats there.
    pub fn end_drag(&mut self) {
        let Some(d) = self.drag.take() else { return };
        match d.target {
            Some(t) => {
                let ws = self.ws_mut();
                ws.unfloat(&d.window);
                let a = ws.windows.iter().position(|x| *x == d.window);
                let b = ws.windows.iter().position(|x| *x == t);
                if let (Some(a), Some(b)) = (a, b) {
                    ws.windows.swap(a, b);
                    ws.focus = b;
                }
            }
            None => self.remember_float(&d.window),
        }
        self.relayout();
    }

    /// A client asked to be maximized (its title bar's square button): the
    /// workspace goes monocle with it in front; un-maximize goes back.
    pub fn maximize(&mut self, w: &Window, on: bool) {
        let Some((i, w)) = w.toplevel().and_then(|t| self.find_window(t.wl_surface())) else { return };
        let ws = &mut self.workspaces[i];
        if on {
            ws.unfloat(&w);
            if let Some(k) = ws.windows.iter().position(|x| *x == w) {
                ws.focus = k;
            }
        }
        ws.monocle = on;
        self.relayout();
        // an answer even when nothing changed (it was already so)
        if let Some(tl) = w.toplevel().filter(|t| t.is_initial_configure_sent()) {
            tl.send_configure();
        }
    }

    // ── minimize ──

    pub fn minimize(&mut self, w: &Window) {
        if let Some((i, w)) = w.toplevel().and_then(|t| self.find_window(t.wl_surface())) {
            self.workspaces[i].remove(&w);
            // tell the client it lost focus, so a later restore is a real state change
            if let Some(tl) = w.toplevel() {
                tl.with_pending_state(|s| s.states.unset(xdg_toplevel::State::Activated));
                if tl.is_initial_configure_sent() {
                    tl.send_pending_configure();
                }
            }
            self.minimized.retain(|x| *x != w);
            self.minimized.push(w);
            tracing::info!("minimize: {} hidden", self.minimized.len());
            self.relayout();
        }
    }

    /// Bring back the most recently minimized window onto the current workspace.
    pub fn restore(&mut self) {
        tracing::info!("restore: {} hidden", self.minimized.len());
        if let Some(w) = self.minimized.pop() {
            let ws = self.ws_mut();
            let at = if ws.windows.is_empty() { 0 } else { ws.focus + 1 };
            ws.windows.insert(at, w.clone());
            ws.focus = at;
            self.relayout();
            // clients that track minimize themselves (Chromium) wake on a fresh configure
            if let Some(tl) = w.toplevel() {
                if tl.is_initial_configure_sent() {
                    tl.send_configure();
                }
            }
        }
    }

    pub fn expire_notifications(&mut self) {
        let now = std::time::Instant::now();
        let expired: Vec<u32> = self
            .notifications
            .iter()
            // not while a reply to it is being written
            .filter(|n| n.expires.is_some_and(|t| t <= now) && self.reply.as_ref().is_none_or(|r| r.0 != n.id))
            .map(|n| n.id)
            .collect();
        for id in expired {
            self.drop_notification(id, Reason::Expired);
        }
    }
}

/// Keep at least the title row and a corner of a floating frame on screen.
fn clamp_rect(r: CellRect, area: CellRect) -> CellRect {
    let w = r.w.clamp(12, area.w.max(12));
    let h = r.h.clamp(4, area.h.max(4));
    let x = r.x.clamp(area.x - w + 8, area.x + area.w - 8);
    let y = r.y.clamp(area.y, area.y + area.h - 2);
    CellRect::new(x, y, w, h)
}

fn set_fullscreen_state(w: &Window, on: bool) {
    if let Some(tl) = w.toplevel() {
        tl.with_pending_state(|s| {
            if on {
                s.states.set(xdg_toplevel::State::Fullscreen);
            } else {
                s.states.unset(xdg_toplevel::State::Fullscreen);
            }
        });
        if tl.is_initial_configure_sent() {
            tl.send_pending_configure();
        }
    }
}

fn configure(w: &Window, size: (i32, i32), focused: bool, fullscreen: bool, maximized: bool) {
    let Some(tl) = w.toplevel() else {
        return;
    };
    tl.with_pending_state(|s| {
        s.size = Some(size.into());
        for st in [
            xdg_toplevel::State::TiledLeft,
            xdg_toplevel::State::TiledRight,
            xdg_toplevel::State::TiledTop,
            xdg_toplevel::State::TiledBottom,
        ] {
            if fullscreen {
                s.states.unset(st);
            } else {
                s.states.set(st);
            }
        }
        if fullscreen {
            s.states.set(xdg_toplevel::State::Fullscreen);
        } else {
            s.states.unset(xdg_toplevel::State::Fullscreen);
        }
        // so the client's own square button shows "restore" while it is
        if maximized {
            s.states.set(xdg_toplevel::State::Maximized);
        } else {
            s.states.unset(xdg_toplevel::State::Maximized);
        }
        if focused {
            s.states.set(xdg_toplevel::State::Activated);
        } else {
            s.states.unset(xdg_toplevel::State::Activated);
        }
    });
    if tl.is_initial_configure_sent() {
        tl.send_pending_configure();
    }
}

pub fn window_app_id(w: &Window) -> String {
    let Some(tl) = w.toplevel() else {
        return String::new();
    };
    with_states(tl.wl_surface(), |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .and_then(|d| d.lock().unwrap().app_id.clone())
            .unwrap_or_default()
    })
}

/// The size limits a client set (0: none on that axis): (min, max).
pub fn size_limits(w: &Window) -> ((i32, i32), (i32, i32)) {
    let Some(tl) = w.toplevel() else {
        return ((0, 0), (0, 0));
    };
    with_states(tl.wl_surface(), |states| {
        let mut c = states.cached_state.get::<smithay::wayland::shell::xdg::SurfaceCachedState>();
        let c = c.current();
        ((c.min_size.w, c.min_size.h), (c.max_size.w, c.max_size.h))
    })
}

pub fn window_title(w: &Window) -> String {
    let Some(tl) = w.toplevel() else {
        return String::new();
    };
    with_states(tl.wl_surface(), |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .and_then(|d| {
                let d = d.lock().unwrap();
                d.title.clone().or_else(|| d.app_id.clone())
            })
            .unwrap_or_default()
    })
}

fn init_listener(display: Display<Nan>, event_loop: &mut EventLoop<Nan>) -> OsString {
    let socket = ListeningSocketSource::new_auto().expect("wayland socket");
    let name = socket.socket_name().to_os_string();
    let handle = event_loop.handle();
    handle
        .insert_source(socket, |stream, _, state| {
            if let Err(e) = state
                .display_handle
                .insert_client(stream, Arc::new(ClientState::default()))
            {
                tracing::warn!("client insert failed: {e}");
            }
        })
        .expect("socket source");
    handle
        .insert_source(Generic::new(display, Interest::READ, Mode::Level), |_, display, state| {
            // SAFETY: the display is never dropped while the loop runs
            unsafe {
                display.get_mut().dispatch_clients(state).unwrap();
            }
            Ok(PostAction::Continue)
        })
        .expect("display source");
    name
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// Set for clients of a sandbox (wp-security-context-v1).
    pub security_context: Option<smithay::wayland::security_context::SecurityContext>,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}
