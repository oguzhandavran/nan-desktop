//! Input: keybindings, click-to-focus, pointer forwarding.

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, GestureBeginEvent, GestureEndEvent,
        GestureSwipeUpdateEvent, InputBackend, InputEvent, KeyState, KeyboardKeyEvent, PointerAxisEvent,
        PointerButtonEvent, PointerMotionEvent, TouchEvent,
    },
    backend::session::Session,
    input::{
        keyboard::{FilterResult, Keysym, ModifiersState},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    utils::{Logical, Point, SERIAL_COUNTER},
};

use crate::guard::Panel;
use crate::state::{BarHit, ModKey, Nan};

#[derive(Clone, Debug)]
pub enum Action {
    Terminal,
    Close,
    Focus(isize),
    Swap(isize),
    Promote,
    Ratio(f32),
    /// Next tiling layout.
    CycleLayout,
    Scratchpad,
    FocusUrgent,
    /// Back to the previously viewed workspace.
    WorkspaceBack,
    /// Take the compositor shortcuts back from a client that inhibited them.
    ReleaseShortcuts,
    NightLight,
    /// Next colour-blind filter (None) or a given one.
    ColorFilter(Option<crate::access::ColorBlind>),
    /// Invert all colours on / off.
    InvertColors,
    /// Speaking the focused panel item on / off.
    Speech,
    /// A key while picking a color.
    PickKey(Keysym),
    /// mod+F6: keyboard focus to the bar, desktop folder, drawers, and back.
    FocusRegion,
    /// A key while one of those has the focus: keysym, shift, ctrl.
    RegionKey(Keysym, bool, bool),
    /// alt+tab / alt+shift+tab
    Switcher(bool),
    Record,
    PolkitKey(Keysym, Option<char>),
    /// A key for the portal's screen picker.
    PortalKey(Keysym),
    /// +1 bigger, -1 smaller, 0 back to the configured size
    FontZoom(i32),
    /// Screen magnifier: +1 closer, -1 back out, 0 off.
    Zoom(i32),
    Settings,
    /// the key, its character, and the combination's name for the shortcut editor
    SettingsKey(Keysym, Option<char>, Option<String>),
    Files,
    FilesKey(Keysym, Option<char>, bool),
    /// The built-in editor: the file, or the notes file.
    Edit(Option<String>),
    /// the files panel at a folder, or with a file selected (`files <path>`)
    FilesAt(String),
    /// pin / unpin the desktop folder
    DeskPin,
    /// a picture in the viewer (`view <path>`)
    View(String),
    /// A key for the picture viewer.
    ImageKey(Keysym, Option<char>),
    /// A key for the editor: keysym, text, ctrl, shift.
    EditorKey(Keysym, Option<char>, bool, bool),
    Tasks,
    TasksKey(Keysym, Option<char>),
    ColorPicker,
    Displays,
    DisplaysKey(Keysym),
    /// All workspaces at once (mod+g).
    Overview,
    /// on-screen keyboard on / off
    Osk,
    /// Pin the focused window to every workspace (mod+shift+s).
    Sticky,
    /// A dashboard quick toggle: 0 wifi, 1 bluetooth, 2 do not disturb, 3 night light, 4 keep awake.
    QuickToggle(usize),
    OverviewKey(Keysym, Option<char>, bool),
    SwitcherKey(Keysym),
    SwitcherCommit,
    /// Keep the screen awake (no blanking, locking or suspend while idle).
    Caffeine,
    /// More or fewer windows in the master area.
    Masters(isize),
    /// Grow or shrink the focused window's share.
    Grow(f32),
    Workspace(usize),
    MoveTo(usize),
    NextScreen,
    MoveToNextScreen,
    Launcher,
    Dashboard,
    Dismiss,
    /// A key typed while the launcher is open.
    LauncherKey(Keysym, Option<char>, bool),
    /// Escape closes overlays.
    CloseOverlay,
    Vt(i32),
    Quit,
    Media(crate::media::Media),
    Minimize,
    Restore,
    ToggleFloat,
    Fullscreen,
    Monocle,
    /// Run a shell command (config binds).
    Exec(String),
    LayoutNext,
    Screenshot(crate::shot::Kind),
    /// A key while selecting a screenshot region.
    ShotKey(Keysym),
    CenterKey(Keysym),
    ClipKey(Keysym),
    TrayKey(Keysym),
    DropKey(Keysym),
    Clipboard,
    Notifications,
    DoNotDisturb,
    Weather,
    Power,
    Help,
    /// Show the first-run tour again (or close it).
    Tour,
    TourKey(Keysym),
    PowerKey(Keysym),
    /// Wi-Fi (0), Bluetooth (1) or sound (2) panel.
    Net(usize),
    NetKey(Keysym, Option<char>),
    /// Move (dx, dy) / resize (dw, dh) the focused float, in cells.
    Nudge(i32, i32, i32, i32),
    Restart,
    WorkspaceStep(isize),
    Calendar,
    /// A key typed while the calendar is open.
    CalendarKey(Keysym, Option<char>),
    /// A key in the "what to record" menu.
    RecordKey(Keysym, Option<char>),
    /// A key while writing a reply to a notification.
    ReplyKey(Keysym, Option<char>),
    Reminders,
    RemindersKey(Keysym, Option<char>),
    Kanban,
    /// Open or close a side drawer: 0 left, 1 right.
    Drawer(usize),
    KanbanKey(Keysym, Option<char>),
    Clocks,
    ClocksKey(Keysym, Option<char>),
    /// Open a tool in the app slot: "disks", "archive <path>", "font <path>".
    App(String),
    AppKey(Keysym, Option<char>),
    /// mod+y: a new sticky note.
    NewNote,
    /// A key for the sticky note being written: keysym, text, ctrl, shift.
    NoteKey(Keysym, Option<char>, bool, bool),
    Lock,
    /// A key typed on the lock screen (and whether ctrl is down: ctrl keys
    /// work the music player).
    LockKey(Keysym, Option<char>, bool),
}

impl Action {
    /// The panel whose code this action runs, if any.
    fn panel(&self) -> Option<Panel> {
        Some(match self {
            Action::Launcher | Action::LauncherKey(..) => Panel::Launcher,
            Action::Dashboard | Action::QuickToggle(_) => Panel::Dashboard,
            Action::Weather => Panel::Weather,
            Action::Help => Panel::Help,
            Action::Calendar | Action::CalendarKey(..) => Panel::Calendar,
            Action::Reminders | Action::RemindersKey(..) => Panel::Reminders,
            Action::Kanban | Action::KanbanKey(..) => Panel::Kanban,
            Action::Clocks | Action::ClocksKey(..) => Panel::Clocks,
            Action::Net(_) | Action::NetKey(..) => Panel::Net,
            Action::Notifications | Action::CenterKey(_) => Panel::Center,
            Action::Clipboard | Action::ClipKey(_) => Panel::Clipboard,
            Action::Power | Action::PowerKey(_) => Panel::Power,
            Action::Switcher(_) | Action::SwitcherKey(_) | Action::SwitcherCommit => Panel::Switcher,
            Action::Files | Action::FilesAt(_) | Action::FilesKey(..) => Panel::Files,
            Action::Tasks | Action::TasksKey(..) => Panel::Tasks,
            Action::App(_) | Action::AppKey(..) => Panel::App,
            Action::Displays | Action::DisplaysKey(_) => Panel::Displays,
            Action::Overview | Action::OverviewKey(..) => Panel::Overview,
            Action::Settings | Action::SettingsKey(..) => Panel::Settings,
            Action::Edit(_) | Action::EditorKey(..) => Panel::Editor,
            Action::View(_) | Action::ImageKey(..) => Panel::ImageView,
            Action::TrayKey(_) => Panel::Tray,
            Action::DropKey(_) => Panel::Drop,
            _ => return None,
        })
    }
}

/// One scroll event, whatever it came from: [horizontal, vertical].
pub struct Scroll {
    pub time: u32,
    pub source: AxisSource,
    /// Logical pixels (15 for one wheel click).
    pub amount: [f64; 2],
    /// High resolution wheel steps, 120 for one click.
    pub v120: [Option<f64>; 2],
    /// A finger left the touchpad: kinetic scrolling may start.
    pub stop: [bool; 2],
}

impl Scroll {
    pub fn new(time: u32, source: AxisSource) -> Self {
        Self { time, source, amount: [0.0; 2], v120: [None; 2], stop: [false; 2] }
    }

    /// The scrolling as one wl_pointer axis frame.
    pub fn frame(&self) -> AxisFrame {
        let mut frame = AxisFrame::new(self.time).source(self.source);
        for (i, axis) in [Axis::Horizontal, Axis::Vertical].into_iter().enumerate() {
            if self.amount[i] != 0.0 {
                frame = frame.value(axis, self.amount[i]);
                if let Some(v) = self.v120[i] {
                    frame = frame.v120(axis, v as i32);
                }
            }
            if self.stop[i] {
                frame = frame.stop(axis);
            }
        }
        frame
    }
}

fn vt_switch(sym: Keysym) -> Option<i32> {
    let (first, last) = (Keysym::XF86_Switch_VT_1.raw(), Keysym::XF86_Switch_VT_12.raw());
    (first..=last).contains(&sym.raw()).then(|| (sym.raw() - first + 1) as i32)
}

/// 3 fingers: left/right workspace, up dashboard, down minimize.
/// 4 fingers: up launcher, down restore.
fn swipe_action(fingers: u32, dx: f64, dy: f64) -> Option<Action> {
    const MIN: f64 = 60.0;
    let horizontal = dx.abs() > dy.abs();
    let dist = if horizontal { dx.abs() } else { dy.abs() };
    if dist < MIN {
        return None;
    }
    Some(match (fingers, horizontal, if horizontal { dx > 0.0 } else { dy > 0.0 }) {
        (3, true, true) => Action::WorkspaceStep(-1),
        (3, true, false) => Action::WorkspaceStep(1),
        (3, false, false) => Action::Dashboard,
        (3, false, true) => Action::Minimize,
        (4, false, false) => Action::Launcher,
        (4, false, true) => Action::Restore,
        (4, true, true) => Action::WorkspaceStep(-1),
        (4, true, false) => Action::WorkspaceStep(1),
        _ => return None,
    })
}

#[cfg(test)]
pub fn binding_for_test(modkey: ModKey, mods: &ModifiersState, sym: Keysym) -> Option<Action> {
    binding(modkey, mods, sym)
}

fn binding(modkey: ModKey, mods: &ModifiersState, sym: Keysym) -> Option<Action> {
    // Print: region, shift+Print: window, mod+Print: whole screen
    // ctrl+Print: start / stop a screen recording
    if sym == Keysym::Escape && mods.ctrl && mods.shift && !mods.logo && !mods.alt {
        return Some(Action::Tasks);
    }
    if sym == Keysym::Print && mods.ctrl {
        return Some(Action::Record);
    }
    if sym == Keysym::Print && !mods.ctrl {
        use crate::shot::Kind;
        let held = mods.logo || mods.alt;
        return Some(Action::Screenshot(if held { Kind::Screen } else if mods.shift { Kind::Window } else { Kind::Region }));
    }
    let held = match modkey {
        ModKey::Super => mods.logo,
        ModKey::Alt => mods.alt,
    };
    // mod+ctrl+= / - / 0: screen magnifier (zooms around the pointer)
    if held && mods.ctrl && !mods.shift {
        return match sym {
            Keysym::equal | Keysym::plus | Keysym::KP_Add => Some(Action::Zoom(1)),
            Keysym::minus | Keysym::KP_Subtract => Some(Action::Zoom(-1)),
            Keysym::_0 => Some(Action::Zoom(0)),
            Keysym::k => Some(Action::Osk),
            Keysym::c => Some(Action::ColorFilter(None)),
            Keysym::i => Some(Action::InvertColors),
            Keysym::r => Some(Action::Speech),
            _ => None,
        };
    }
    if !held || mods.ctrl {
        return None;
    }
    let shift = mods.shift;
    let digit = (Keysym::_1.raw()..=Keysym::_9.raw())
        .contains(&sym.raw())
        .then(|| (sym.raw() - Keysym::_1.raw()) as usize);
    Some(match (shift, sym) {
        (false, Keysym::Return) => Action::Terminal,
        (false, Keysym::q) => Action::Close,
        (false, Keysym::j) => Action::Focus(1),
        (false, Keysym::k) => Action::Focus(-1),
        (true, Keysym::j) | (true, Keysym::J) => Action::Swap(1),
        (true, Keysym::k) | (true, Keysym::K) => Action::Swap(-1),
        (false, Keysym::space) => Action::Promote,
        (false, Keysym::h) => Action::Ratio(-0.05),
        (false, Keysym::l) => Action::Ratio(0.05),
        (true, Keysym::h) | (true, Keysym::H) => Action::Grow(-0.25),
        (true, Keysym::l) | (true, Keysym::L) => Action::Grow(0.25),
        (false, Keysym::Tab) => Action::CycleLayout,
        // the key left of 1: ` on US, " on Turkish Q
        (false, Keysym::grave) | (false, Keysym::quotedbl) => Action::Scratchpad,
        (false, Keysym::u) => Action::FocusUrgent,
        (false, Keysym::BackSpace) => Action::WorkspaceBack,
        (false, Keysym::s) => Action::Settings,
        (false, Keysym::e) => Action::Files,
        (false, Keysym::p) => Action::Displays,
        (false, Keysym::g) => Action::Overview,
        (true, Keysym::s) | (true, Keysym::S) => Action::Sticky,
        (_, Keysym::minus) | (_, Keysym::KP_Subtract) => Action::FontZoom(-1),
        (_, Keysym::equal) | (_, Keysym::plus) | (_, Keysym::asterisk) | (_, Keysym::KP_Add) => Action::FontZoom(1),
        (false, Keysym::_0) => Action::FontZoom(0),
        (true, Keysym::c) | (true, Keysym::C) => Action::Caffeine,
        (false, Keysym::comma) => Action::Masters(-1),
        (false, Keysym::period) => Action::Masters(1),
        (true, Keysym::e) | (true, Keysym::E) => Action::Quit,
        (false, Keysym::o) => Action::NextScreen,
        (false, Keysym::d) => Action::Launcher,
        (false, Keysym::a) => Action::Dashboard,
        (false, Keysym::n) => Action::Dismiss,
        (false, Keysym::Escape) => Action::Lock,
        (false, Keysym::m) => Action::Minimize,
        (true, Keysym::m) | (true, Keysym::M) => Action::Restore,
        (false, Keysym::c) => Action::Calendar,
        (false, Keysym::r) => Action::Reminders,
        (true, Keysym::t) | (true, Keysym::T) => Action::Kanban,
        (true, Keysym::a) | (true, Keysym::A) => Action::Drawer(0),
        (true, Keysym::d) | (true, Keysym::D) => Action::Drawer(1),
        (false, Keysym::y) => Action::NewNote,
        (false, Keysym::z) => Action::Clocks,
        (false, Keysym::f) => Action::ToggleFloat,
        (true, Keysym::f) | (true, Keysym::F) => Action::Fullscreen,
        (false, Keysym::t) => Action::Monocle,
        (true, Keysym::space) => Action::LayoutNext,
        (true, Keysym::v) | (true, Keysym::V) => Action::Clipboard,
        (true, Keysym::n) | (true, Keysym::N) => Action::Notifications,
        (true, Keysym::b) | (true, Keysym::B) => Action::NightLight,
        (true, Keysym::x) | (true, Keysym::X) => Action::ColorPicker,
        (false, Keysym::w) => Action::Weather,
        // Turkish layouts: the dotless ı key counts too
        (false, Keysym::i) | (false, Keysym::idotless) => Action::Net(0),
        (false, Keysym::b) => Action::Net(1),
        (false, Keysym::v) => Action::Net(2),
        (true, Keysym::p) | (true, Keysym::P) => Action::Power,
        (_, Keysym::F1) | (_, Keysym::slash) | (_, Keysym::question) => Action::Help,
        (false, Keysym::F6) => Action::FocusRegion,
        (true, Keysym::r) | (true, Keysym::R) => Action::Restart,
        (false, Keysym::Left) => Action::Nudge(-2, 0, 0, 0),
        (false, Keysym::Right) => Action::Nudge(2, 0, 0, 0),
        (false, Keysym::Up) => Action::Nudge(0, -1, 0, 0),
        (false, Keysym::Down) => Action::Nudge(0, 1, 0, 0),
        (true, Keysym::Left) => Action::Nudge(0, 0, -2, 0),
        (true, Keysym::Right) => Action::Nudge(0, 0, 2, 0),
        (true, Keysym::Up) => Action::Nudge(0, 0, 0, -1),
        (true, Keysym::Down) => Action::Nudge(0, 0, 0, 1),
        (true, Keysym::o) | (true, Keysym::O) => Action::MoveToNextScreen,
        _ => match digit {
            Some(d) if shift => Action::MoveTo(d),
            Some(d) => Action::Workspace(d),
            None => return None,
        },
    })
}

impl Nan {
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        if !matches!(event, InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. }) {
            self.activity();
        }
        match event {
            InputEvent::Keyboard { event, .. } => {
                let time = Event::time_msec(&event);
                self.physical_key(event.key_code(), event.state(), time);
            }
            InputEvent::TouchDown { event, .. } => {
                let pos = self.touch_pos(&event);
                let slot = event.slot();
                if self.osk_press(pos) {
                    self.touch_swallowed.push(slot);
                    return;
                }
                self.pointer_loc = pos;
                let focus = self.surface_under(pos);
                // a touch also focuses the window it lands on
                if let Some(w) = self.space.element_under(pos).map(|(w, _)| w.clone()) {
                    if let Some(i) = self.workspaces[self.current_ws()].windows.iter().position(|x| *x == w) {
                        let ws = self.current_ws();
                        self.workspaces[ws].focus = i;
                        self.relayout();
                    }
                }
                if let Some(t) = self.seat.get_touch() {
                    let ev = smithay::input::touch::DownEvent { slot, location: pos, serial: SERIAL_COUNTER.next_serial(), time: event.time_msec() };
                    t.down(self, focus, &ev);
                }
            }
            InputEvent::TouchMotion { event, .. } => {
                if self.touch_swallowed.contains(&event.slot()) {
                    // a finger sliding over the accented forms
                    let pos = self.touch_pos(&event);
                    if let Some(o) = self.osk.as_mut() {
                        o.last_press = Some(pos);
                    }
                    return;
                }
                let pos = self.touch_pos(&event);
                let focus = self.surface_under(pos);
                if let Some(t) = self.seat.get_touch() {
                    t.motion(self, focus, &smithay::input::touch::MotionEvent { slot: event.slot(), location: pos, time: event.time_msec() });
                }
            }
            InputEvent::TouchUp { event, .. } => {
                if let Some(i) = self.touch_swallowed.iter().position(|s| *s == event.slot()) {
                    self.touch_swallowed.remove(i);
                    // a held letter types, or picks the accented form under the finger
                    self.osk_release(None);
                    return;
                }
                if let Some(t) = self.seat.get_touch() {
                    t.up(self, &smithay::input::touch::UpEvent { slot: event.slot(), serial: SERIAL_COUNTER.next_serial(), time: event.time_msec() });
                }
            }
            InputEvent::TouchFrame { .. } => {
                if let Some(t) = self.seat.get_touch() {
                    t.frame(self);
                }
            }
            InputEvent::TouchCancel { .. } => {
                self.touch_swallowed.clear();
                if let Some(t) = self.seat.get_touch() {
                    t.cancel(self);
                }
            }
            InputEvent::PointerMotionAbsolute { event, .. } => {
                let Some(output) = self.space.outputs().next() else {
                    return;
                };
                let geo = self.space.output_geometry(output).unwrap();
                let pos = event.position_transformed(geo.size) + geo.loc.to_f64();
                self.pointer_to(pos, event.time_msec());
            }
            InputEvent::PointerMotion { event, .. } => {
                self.pointer_relative(event.delta(), event.delta_unaccel(), event.time(), event.time_msec());
            }
            InputEvent::PointerButton { event, .. } => self.pointer_button(event.button_code(), event.state(), event.time_msec()),
            // pinch and hold go to the app under the pointer (zoom in a browser,
            // a picture); swipes with 3-4 fingers are the desktop's
            InputEvent::GesturePinchBegin { event, .. } if !self.locked() => {
                let pointer = self.seat.get_pointer().unwrap();
                let serial = SERIAL_COUNTER.next_serial();
                pointer.gesture_pinch_begin(self, &smithay::input::pointer::GesturePinchBeginEvent { serial, time: event.time_msec(), fingers: event.fingers() });
            }
            InputEvent::GesturePinchUpdate { event, .. } if !self.locked() => {
                use smithay::backend::input::GesturePinchUpdateEvent as _;
                let pointer = self.seat.get_pointer().unwrap();
                pointer.gesture_pinch_update(
                    self,
                    &smithay::input::pointer::GesturePinchUpdateEvent { time: event.time_msec(), delta: event.delta(), scale: event.scale(), rotation: event.rotation() },
                );
            }
            InputEvent::GesturePinchEnd { event, .. } if !self.locked() => {
                let pointer = self.seat.get_pointer().unwrap();
                let serial = SERIAL_COUNTER.next_serial();
                pointer.gesture_pinch_end(self, &smithay::input::pointer::GesturePinchEndEvent { serial, time: event.time_msec(), cancelled: event.cancelled() });
            }
            InputEvent::GestureHoldBegin { event, .. } if !self.locked() => {
                let pointer = self.seat.get_pointer().unwrap();
                let serial = SERIAL_COUNTER.next_serial();
                pointer.gesture_hold_begin(self, &smithay::input::pointer::GestureHoldBeginEvent { serial, time: event.time_msec(), fingers: event.fingers() });
            }
            InputEvent::GestureHoldEnd { event, .. } if !self.locked() => {
                let pointer = self.seat.get_pointer().unwrap();
                let serial = SERIAL_COUNTER.next_serial();
                pointer.gesture_hold_end(self, &smithay::input::pointer::GestureHoldEndEvent { serial, time: event.time_msec(), cancelled: event.cancelled() });
            }
            InputEvent::GestureSwipeBegin { event, .. } => {
                self.gesture = Some((event.fingers(), 0.0, 0.0));
            }
            InputEvent::GestureSwipeUpdate { event, .. } => {
                if let Some(g) = self.gesture.as_mut() {
                    g.1 += event.delta_x();
                    g.2 += event.delta_y();
                }
            }
            InputEvent::GestureSwipeEnd { event, .. } => {
                if let Some((fingers, dx, dy)) = self.gesture.take() {
                    if !event.cancelled() && self.lock.is_none() {
                        if let Some(a) = swipe_action(fingers, dx, dy) {
                            self.run(a);
                        }
                    }
                }
            }
            InputEvent::PointerAxis { event, .. } => {
                let source = event.source();
                let mut scroll = Scroll::new(event.time_msec(), source);
                for (i, axis) in [Axis::Horizontal, Axis::Vertical].into_iter().enumerate() {
                    scroll.v120[i] = event.amount_v120(axis);
                    scroll.amount[i] = event.amount(axis).unwrap_or_else(|| event.amount_v120(axis).unwrap_or(0.0) * 15.0 / 120.0);
                    scroll.stop[i] = source == AxisSource::Finger && event.amount(axis) == Some(0.0);
                }
                self.pointer_axis(scroll);
            }
            InputEvent::DeviceAdded { device } => self.tablet_added(&device),
            InputEvent::DeviceRemoved { device } => self.tablet_removed(&device),
            InputEvent::TabletToolProximity { event, .. } => self.tablet_proximity::<I>(&event),
            InputEvent::TabletToolAxis { event, .. } => self.tablet_axis::<I>(&event),
            InputEvent::TabletToolTip { event, .. } => self.tablet_tip::<I>(&event),
            InputEvent::TabletToolButton { event, .. } => self.tablet_button::<I>(&event),
            _ => {}
        }
    }

    /// Relative pointer motion, from a mouse, a touchpad or a remote desktop's
    /// virtual pointer.
    pub fn pointer_relative(&mut self, delta: Point<f64, Logical>, delta_unaccel: Point<f64, Logical>, utime: u64, time: u32) {
        use smithay::input::pointer::RelativeMotionEvent;
        use smithay::wayland::pointer_constraints::{with_pointer_constraint, PointerConstraint};
        let pointer = self.seat.get_pointer().unwrap();
        let under = if self.ext_lock.is_some() {
            self.lock_surface_under(self.pointer_loc)
        } else if self.lock.is_some() {
            None
        } else {
            self.surface_under(self.pointer_loc)
        };
        // games and 3D apps lock the pointer: motion goes out as relative only
        let mut locked = false;
        let mut confined = false;
        if let Some((surface, _)) = &under {
            with_pointer_constraint(surface, &pointer, |c| match c {
                Some(c) if c.is_active() => match &*c {
                    PointerConstraint::Locked(_) => locked = true,
                    PointerConstraint::Confined(_) => confined = true,
                },
                _ => {}
            });
        }
        pointer.relative_motion(self, under.clone(), &RelativeMotionEvent { delta, delta_unaccel, utime });
        if locked {
            pointer.frame(self);
            return;
        }
        let mut pos = self.pointer_loc + delta;
        if confined {
            // keep it inside the window it is confined to
            if let Some((surface, _)) = &under {
                if let Some((_, w)) = self.find_window(surface) {
                    if let Some(t) = self.screens.iter().flat_map(|s| s.tiles.iter()).find(|t| t.window == w) {
                        let a = t.area.to_f64();
                        pos.x = pos.x.clamp(a.loc.x, a.loc.x + a.size.w - 1.0);
                        pos.y = pos.y.clamp(a.loc.y, a.loc.y + a.size.h - 1.0);
                    }
                }
            }
        }
        self.pointer_to(pos, time);
    }

    /// A pointer button, from a mouse, a touchpad, a virtual pointer, a
    /// tablet pen over an app without tablet support, or the keypad (mouse
    /// keys). NaNDE's own panels get the press first, then the window.
    pub fn pointer_button(&mut self, button: u32, state: ButtonState, time: u32) {
        let pressed = state == ButtonState::Pressed;
        if self.lock.is_some() {
            return;
        }
        // a lock client holds the session: its surface gets the clicks, nothing else
        if self.ext_lock.is_some() {
            let pointer = self.seat.get_pointer().unwrap();
            let serial = SERIAL_COUNTER.next_serial();
            pointer.button(self, &ButtonEvent { button, state, serial, time });
            pointer.frame(self);
            return;
        }
        // color picker: the click reads the pixel, and goes to no window
        if self.color_pick {
            if pressed {
                self.pick_click();
            }
            return;
        }
        // screenshot region: press starts, release takes it
        if self.shot_select.is_some() {
            self.shot_button(pressed);
            return;
        }
        // drawing marks on a picture: presses and releases both count
        if self.image_view.as_ref().is_some_and(|v| v.mark.is_some() || v.edit.is_some()) {
            self.image_mark_button(pressed, button);
            return;
        }
        // extra presses during a drag are swallowed
        if self.drag.is_some() && pressed {
            return;
        }
        // mod + left drag moves, mod + right drag resizes (and floats the window)
        if pressed && self.mod_held() {
            if let Some(w) = self.window_under_pointer() {
                const BTN_RIGHT: u32 = 0x111;
                self.begin_drag(w, button == BTN_RIGHT);
                return;
            }
        }
        // NaNDE's panels, front to back; the first that takes the press ends it
        if pressed {
            let shift = self.seat.get_keyboard().is_some_and(|k| k.modifier_state().shift);
            let taken = self.osk_press(self.pointer_loc)
                || self.image_click(button)
                || self.editor_click(button, shift)
                || self.overview_click()
                || self.dashboard_click()
                || self.app_click(button)
                || self.files_click(button)
                || self.settings_click(button)
                || (self.kanban.is_some() && self.kanban_press())
                || self.tasks_click(button)
                || self.tray_menu_click()
                || self.drop_click()
                || self.bar_click(button)
                || self.drawer_press(button)
                || self.notes_press(button)
                || self.clock_click(button)
                || self.desk_click(button)
                || (self.lock.is_none() && self.toast_click());
            if taken {
                return;
            }
        }
        // a letter held on the on-screen keyboard: its release types it (or
        // picks the accented form under the pointer)
        if !pressed && self.osk_release(Some(self.pointer_loc)) {
            return;
        }
        // a release ends a drag and is still forwarded, so a client's implicit grab ends too
        if !pressed {
            self.files_press = None;
            self.desk_release();
            self.kanban_release();
            self.notes_release();
            self.drawer_release();
            if self.overview_press.is_some() {
                self.overview_release();
            }
            if self.drag.is_some() {
                self.end_drag();
            }
        }
        let pointer = self.seat.get_pointer().unwrap();
        let serial = SERIAL_COUNTER.next_serial();
        if pressed && !pointer.is_grabbed() {
            self.click_focus(pointer.current_location());
        }
        pointer.button(self, &ButtonEvent { button, state, serial, time });
        pointer.frame(self);
        if !pressed {
            self.sticky_after_click(time);
        }
    }

    /// A press at `pos` focuses what is there: its screen, a layer surface
    /// that takes keys, or the window. Remote seats' clicks focus the same way.
    pub fn click_focus(&mut self, pos: Point<f64, Logical>) {
        if let Some(si) = self.screen_at(pos) {
            if si != self.active {
                self.active = si;
                self.relayout();
            }
        }
        use smithay::wayland::shell::wlr_layer::Layer;
        let front = self.layer_surface_under(pos, &[Layer::Overlay, Layer::Top]);
        let hit = if front.is_some() {
            None
        } else {
            self.space.element_under(pos).map(|(w, _)| w.clone())
        };
        let layer_hit = front.or_else(|| {
            if hit.is_some() {
                None
            } else {
                self.layer_surface_under(pos, &[Layer::Bottom, Layer::Background])
            }
        });
        match layer_hit {
            Some((s, _)) => {
                self.layer_clicked(&s);
            }
            None if self.layer_focus.is_some() => {
                self.layer_focus = None;
                self.relayout();
            }
            None => {}
        }
        if let Some(w) = hit {
            let ws = self.ws_mut();
            if let Some(i) = ws.windows.iter().position(|x| *x == w) {
                if ws.focus != i {
                    ws.focus = i;
                    self.relayout();
                }
            }
        }
    }

    /// Scrolling, from a wheel, a touchpad or a virtual pointer. Over the
    /// bar the wheel turns the volume or walks the workspaces; NaNDE's
    /// panels scroll themselves; the rest goes to the window.
    pub fn pointer_axis(&mut self, scroll: Scroll) {
        if self.lock.is_some() {
            return;
        }
        let v = scroll.v120[1].map(|v| v * 15.0 / 120.0).unwrap_or(scroll.amount[1]);
        if !self.locked() && self.bar_scroll(v) || (!self.locked() && v != 0.0 && (self.app_wheel(v) || self.image_wheel(v, self.seat.get_keyboard().is_some_and(|k| k.modifier_state().ctrl)) || self.editor_wheel(v) || self.files_wheel(v) || self.settings_wheel(v) || self.tasks_wheel(v) || self.calendar_wheel(v) || self.drawer_wheel(v) || self.desk_wheel(v))) {
            return;
        }
        let pointer = self.seat.get_pointer().unwrap();
        pointer.axis(self, scroll.frame());
        pointer.frame(self);
    }

    /// One key, from a keyboard or the on-screen keyboard: the compositor's
    /// bindings and panels first, then the focused window.
    pub fn key(&mut self, code: smithay::input::keyboard::Keycode, key_state: KeyState, time: u32) {
        let serial = SERIAL_COUNTER.next_serial();
        let modkey = self.config.modkey;
        let pressed = key_state == KeyState::Pressed;
        let keyboard = self.seat.get_keyboard().unwrap();
        let action = keyboard.input::<Action, _>(
            self,
            code,
            key_state,
            serial,
            time,
            |state, mods, handle| {
                // ctrl+alt+Fn: xkb turns it into XF86Switch_VT_n
                if let Some(vt) = vt_switch(handle.modified_sym()) {
                    return if pressed {
                        FilterResult::Intercept(Action::Vt(vt))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                // media keys work everywhere, also on the lock screen
                if let Some(m) = crate::media::key(handle.modified_sym()) {
                    return if pressed {
                        FilterResult::Intercept(Action::Media(m))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                // a lock client gets every other key, untouched
                if state.ext_lock.is_some() {
                    return FilterResult::Forward;
                }
                if state.color_pick && state.lock.is_none() {
                    if pressed && handle.modified_sym() == Keysym::Escape {
                        return FilterResult::Intercept(Action::ColorPicker);
                    }
                    // arrows move the pointer a pixel, enter picks there
                    if pressed {
                        return FilterResult::Intercept(Action::PickKey(handle.modified_sym()));
                    }
                    return FilterResult::Intercept(Action::Focus(0));
                }
                if state.shot_select.is_some() && state.lock.is_none() {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::ShotKey(typed))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.lock.is_some() {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::LockKey(typed, typed.key_char(), mods.ctrl))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                // a polkit password dialog takes every key
                if !state.polkit.is_empty() {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::PolkitKey(typed, typed.key_char()))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                // the portal's screen picker takes every key
                if !state.portal.picks.is_empty() && state.lock.is_none() {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::PortalKey(typed))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                // alt+tab: walk while alt is held, switch when it is let go
                let tab = matches!(handle.modified_sym(), Keysym::Tab | Keysym::ISO_Left_Tab);
                if state.switcher.is_some() {
                    if !mods.alt {
                        return FilterResult::Intercept(Action::SwitcherCommit);
                    }
                    return match (pressed, tab) {
                        (true, true) => FilterResult::Intercept(Action::Switcher(mods.shift)),
                        (true, false) => FilterResult::Intercept(Action::SwitcherKey(handle.modified_sym())),
                        _ => FilterResult::Intercept(Action::Focus(0)),
                    };
                }
                // alt+tab only when alt is not the mod key (then mod+tab cycles layouts)
                if tab && pressed && mods.alt && !mods.ctrl && !mods.logo && modkey == ModKey::Super {
                    return FilterResult::Intercept(Action::Switcher(mods.shift));
                }
                if handle.modified_sym() == Keysym::XF86_ScreenSaver {
                    return FilterResult::Intercept(if pressed { Action::Lock } else { Action::Focus(0) });
                }
                let sym = handle
                    .raw_latin_sym_or_raw_current_sym()
                    .unwrap_or_else(|| handle.modified_sym());
                // the config's [[bind]] entries come first; action = "none" frees a default key
                let bound = match state.config.binds.iter().find(|b| b.hits(mods, sym)) {
                    Some(b) => b.action.clone(),
                    None => binding(modkey, mods, sym),
                };
                // the launcher is modal: it eats every key except its own toggle
                if state.launcher.is_some() && !matches!(bound, Some(Action::Launcher)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::LauncherKey(typed, typed.key_char(), mods.ctrl))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.overview.is_some() && !matches!(bound, Some(Action::Overview)) {
                    let typed = handle.modified_sym();
                    let shift = mods.shift;
                    return if pressed {
                        FilterResult::Intercept(Action::OverviewKey(typed, typed.key_char(), shift))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.displays.is_some() && !matches!(bound, Some(Action::Displays)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::DisplaysKey(typed))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.app.is_some() && !matches!(bound, Some(Action::Lock)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::AppKey(typed, typed.key_char()))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.tasks.is_some() && !matches!(bound, Some(Action::Tasks)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::TasksKey(typed, typed.key_char()))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.image_view.is_some() && !matches!(bound, Some(Action::Lock)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::ImageKey(typed, typed.key_char()))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                // the editor takes every key, bindings too: it is where the typing goes
                if state.editor.is_some() && !matches!(bound, Some(Action::Lock)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::EditorKey(typed, typed.key_char(), mods.ctrl, mods.shift))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.files.is_some() && !matches!(bound, Some(Action::Files)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::FilesKey(typed, typed.key_char(), mods.ctrl))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                let capturing = state.settings.as_ref().is_some_and(|s| s.capturing());
                if state.settings.is_some() && (capturing || !matches!(bound, Some(Action::Settings))) {
                    let typed = handle.modified_sym();
                    let combo = capturing.then(|| crate::shortcuts::name(modkey, mods, sym)).flatten();
                    return if pressed {
                        FilterResult::Intercept(Action::SettingsKey(typed, typed.key_char(), combo))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.tour.is_some() && !matches!(bound, Some(Action::Tour)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::TourKey(typed))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.power.is_some() && !matches!(bound, Some(Action::Power)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::PowerKey(typed))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.net_panel.is_some() && !matches!(bound, Some(Action::Net(_))) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::NetKey(typed, typed.key_char()))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.center.is_some() && !matches!(bound, Some(Action::Notifications)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::CenterKey(typed))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.clip_panel.is_some() && !matches!(bound, Some(Action::Clipboard)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::ClipKey(typed))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.drop.is_some() {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::DropKey(typed))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.tray_menu.is_some() {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::TrayKey(typed))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.clock_panel.is_some() && !matches!(bound, Some(Action::Clocks)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::ClocksKey(typed, typed.key_char()))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.kanban.is_some() && !matches!(bound, Some(Action::Kanban)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::KanbanKey(typed, typed.key_char()))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.reminders.is_some() && !matches!(bound, Some(Action::Reminders)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::RemindersKey(typed, typed.key_char()))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.record_menu.is_some() && !state.locked() && !matches!(bound, Some(Action::Record)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::RecordKey(typed, typed.key_char()))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                // writing a reply to a notification: every key goes there
                if state.reply.is_some() && !state.locked() {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::ReplyKey(typed, typed.key_char()))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if state.calendar.is_some() && !matches!(bound, Some(Action::Calendar)) {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::CalendarKey(typed, typed.key_char()))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                // the bar, desktop folder or a drawer has the keyboard (mod+F6):
                // unbound keys walk it
                if state.a11y.region.is_some() && bound.is_none() && !state.modal_open() {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::RegionKey(typed, mods.shift, mods.ctrl))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                // writing in a sticky note: keys go there (shortcuts still work)
                if state.notes.edit.is_some() && bound.is_none() && !state.modal_open() {
                    let typed = handle.modified_sym();
                    return if pressed {
                        FilterResult::Intercept(Action::NoteKey(typed, typed.key_char(), mods.ctrl, mods.shift))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                // 1-5 flip the dashboard's quick toggles
                let digit = handle.modified_sym().key_char().and_then(|c| c.to_digit(10)).filter(|d| (1..=5).contains(d));
                if let (true, None, Some(d)) = (state.dashboard, &bound, digit) {
                    return if pressed {
                        FilterResult::Intercept(Action::QuickToggle(d as usize - 1))
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                if (state.dashboard || state.weather_panel || state.help) && bound.is_none() && handle.modified_sym() == Keysym::Escape {
                    return if pressed {
                        FilterResult::Intercept(Action::CloseOverlay)
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                // a VM or remote desktop asked for every key: our bindings step
                // aside, except mod+shift+Escape, which takes the keys back
                if bound.is_some() && state.shortcuts_inhibited() {
                    let escape = mods.shift && handle.modified_sym() == Keysym::Escape;
                    if !escape {
                        return FilterResult::Forward;
                    }
                    return if pressed {
                        FilterResult::Intercept(Action::ReleaseShortcuts)
                    } else {
                        FilterResult::Intercept(Action::Focus(0))
                    };
                }
                // keys an app was given through the GlobalShortcuts portal
                if bound.is_none() && !state.locked() && !state.shortcuts_inhibited() {
                    let given = crate::portal2::hits(mods, sym);
                    if !given.is_empty() {
                        if pressed {
                            if let Some(conn) = state.xdg_conns.last() {
                                for b in &given {
                                    crate::portal2::activate(conn, b);
                                }
                            }
                        }
                        return FilterResult::Intercept(Action::Focus(0));
                    }
                }
                match bound {
                    Some(a) if pressed => FilterResult::Intercept(a),
                    // swallow the release of a bound key too
                    Some(_) => FilterResult::Intercept(Action::Focus(0)),
                    None => FilterResult::Forward,
                }
            },
        );
        if self.config.xkb_layout.contains(',') {
            self.sync_layout();
        }
        if let Some(a) = action {
            self.run(a);
        }
    }
    /// Where a touch lands: on the screen the touch screen maps to (the first one).
    fn touch_pos<E: smithay::backend::input::AbsolutePositionEvent<I>, I: InputBackend>(&self, event: &E) -> Point<f64, Logical> {
        let Some(output) = self.space.outputs().next() else { return self.pointer_loc };
        let geo = self.space.output_geometry(output).unwrap();
        event.position_transformed(geo.size) + geo.loc.to_f64()
    }

    pub fn pointer_to(&mut self, pos: Point<f64, Logical>, time: u32) {
        let mut pos = pos;
        // stay on screen: if we left every output, clamp to the one we were on
        if self.screen_at(pos).is_none() {
            let from = self.screen_at(self.pointer_loc).unwrap_or(self.active);
            if let Some(s) = self.screens.get(from) {
                let r = s.rect();
                pos.x = pos.x.clamp(r.loc.x as f64, (r.loc.x + r.size.w - 1) as f64);
                pos.y = pos.y.clamp(r.loc.y as f64, (r.loc.y + r.size.h - 1) as f64);
            }
        }
        // the pointer moved: the magnifier follows it again, not the keyboard
        if pos != self.pointer_loc {
            self.zoom_at = None;
        }
        self.pointer_loc = pos;
        if self.drag.is_some() {
            self.update_drag();
        }
        if self.files_press.is_some() {
            self.files_drag_motion(pos);
        }
        self.desk_motion();
        if self.notes.drag.is_some() {
            self.notes_motion();
        }
        self.drawer_motion();
        self.toplevel_drag_motion();
        let pointer = self.seat.get_pointer().unwrap();
        // the file manager panel hides what is under it (and takes drops itself)
        let under = if self.ext_lock.is_some() {
            self.lock_surface_under(pos)
        } else if self.lock.is_some() || self.drag.is_some() || self.over_files_panel(pos) {
            None
        } else if let Some((w, _)) = self.toplevel_drag_window() {
            // a window carried by a drag is no drop target
            self.surface_under_but(pos, &w)
        } else {
            self.surface_under(pos)
        };
        pointer.motion(
            self,
            under.clone(),
            &MotionEvent {
                location: pos,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.frame(self);
        // entering a surface that asked for a lock/confine turns it on
        if let Some((surface, _)) = under {
            smithay::wayland::pointer_constraints::with_pointer_constraint(&surface, &pointer, |c| {
                if let Some(c) = c {
                    if !c.is_active() {
                        c.activate();
                    }
                }
            });
        }
    }

    /// Run an action. A panic in a panel's code closes that panel; a panic
    /// elsewhere is reported. Either way the session goes on.
    pub fn run(&mut self, action: Action) {
        let panel = action.panel();
        // the variant name only: a LockKey's text is a password character
        let what: String = format!("{action:?}").chars().take_while(|c| c.is_alphanumeric()).collect();
        if let Err(msg) = crate::guard::catch(|| self.run_action(action)) {
            match panel {
                Some(p) => self.panel_failed(p, &msg),
                None => {
                    tracing::error!("action {what} panicked: {msg}");
                    let short: String = msg.lines().next().unwrap_or("").chars().take(160).collect();
                    self.toast("an action failed", &format!("{what}: {short}"), true);
                }
            }
        }
    }

    fn run_action(&mut self, action: Action) {
        match action {
            Action::Terminal => {
                let cmd = self.config.terminal.clone();
                // from a terminal: the new one starts in the same folder
                let dir = self.focused_shell_dir();
                self.spawn_in(&cmd, dir.as_deref());
            }
            Action::Close => {
                if let Some(tl) = self.ws().focused().and_then(|w| w.toplevel()) {
                    tl.send_close();
                }
            }
            Action::Focus(0) => return,
            Action::Focus(step) => self.ws_mut().cycle_focus(step),
            Action::Swap(step) => self.ws_mut().swap(step),
            Action::Promote => self.ws_mut().promote(),
            Action::Ratio(d) => {
                let ws = self.ws_mut();
                ws.ratio = (ws.ratio + d).clamp(0.2, 0.8);
            }
            Action::CycleLayout => {
                let ws = self.ws_mut();
                ws.layout = ws.layout.next();
                ws.monocle = false;
                let name = ws.layout.name();
                self.osd_text(&format!("layout {name}"));
            }
            Action::Masters(d) => {
                let ws = self.ws_mut();
                let n = ws.windows.len().max(1) as isize;
                ws.nmaster = (ws.nmaster as isize + d).clamp(1, n) as usize;
                let m = ws.nmaster;
                self.osd_text(&format!("master {m}"));
            }
            Action::Grow(d) => self.ws_mut().grow(d),
            Action::Scratchpad => {
                self.toggle_scratch();
                return;
            }
            Action::Caffeine => {
                self.toggle_caffeine();
                return;
            }
            Action::FocusUrgent => {
                self.focus_urgent();
                return;
            }
            // the current number again goes back, as in i3
            Action::Workspace(i) if i == self.current_ws() => {
                if let Some(p) = self.prev_ws {
                    self.view(p);
                }
            }
            Action::Workspace(i) => self.view(i),
            Action::ReleaseShortcuts => self.release_shortcuts(),
            Action::NightLight => self.toggle_night_light(),
            Action::ColorFilter(kind) => self.color_filter(kind),
            Action::InvertColors => self.invert_colors(),
            Action::Speech => self.toggle_speech(),
            Action::FocusRegion => self.focus_next_region(),
            Action::PickKey(sym) => self.pick_key(sym),
            Action::RegionKey(sym, shift, ctrl) => self.region_key(sym, shift, ctrl),
            Action::Displays => {
                self.toggle_displays();
                return;
            }
            Action::Osk => self.toggle_osk(),
            Action::Overview => {
                self.toggle_overview();
                return;
            }
            Action::Sticky => {
                self.toggle_sticky();
                return;
            }
            Action::QuickToggle(i) => {
                self.quick_toggle(i);
                return;
            }
            Action::OverviewKey(sym, ch, shift) => {
                self.overview_key(sym, ch, shift);
                return;
            }
            Action::DisplaysKey(sym) => {
                self.displays_key(sym);
                return;
            }
            Action::ColorPicker => {
                self.color_picker();
                return;
            }
            Action::Tasks => {
                self.toggle_tasks();
                return;
            }
            Action::TasksKey(sym, ch) => {
                self.tasks_key(sym, ch);
                return;
            }
            Action::App(spec) => {
                self.open_app(&spec);
                return;
            }
            Action::AppKey(sym, ch) => {
                self.app_key(sym, ch);
                return;
            }
            Action::Files => {
                self.toggle_files();
                return;
            }
            Action::FilesKey(sym, ch, ctrl) => {
                self.files_key(sym, ch, ctrl);
                return;
            }
            Action::Edit(path) => {
                self.open_editor(path.map(|p| crate::config::path_arg(&p)));
                return;
            }
            Action::DeskPin => {
                self.toggle_desk_pin();
                return;
            }
            Action::FilesAt(path) => {
                self.files = Some(crate::files::Files::showing(&crate::config::path_arg(&path)));
                return;
            }
            Action::View(path) => {
                let path = crate::config::path_arg(&path);
                if crate::imageview::is_image(&path) {
                    self.open_image(&path);
                } else {
                    // not a picture: shown selected in its folder
                    self.files = Some(crate::files::Files::showing(&path));
                }
                return;
            }
            Action::ImageKey(sym, ch) => {
                self.image_key(sym, ch);
                return;
            }
            Action::EditorKey(sym, ch, ctrl, shift) => {
                self.editor_key(sym, ch, ctrl, shift);
                return;
            }
            Action::Settings => {
                self.toggle_settings();
                return;
            }
            Action::SettingsKey(sym, ch, combo) => {
                self.settings_key(sym, ch, combo);
                return;
            }
            Action::FontZoom(step) => {
                self.font_zoom(step);
                return;
            }
            Action::Zoom(step) => {
                self.magnify(step);
                return;
            }
            Action::PolkitKey(sym, ch) => {
                self.polkit_key(sym, ch);
                return;
            }
            Action::PortalKey(sym) => {
                self.portal_key(sym);
                return;
            }
            Action::Record => {
                self.toggle_recording();
                return;
            }
            Action::RecordKey(sym, ch) => {
                self.record_menu_key(sym, ch);
                return;
            }
            Action::Switcher(back) => {
                self.switcher_step(back);
                return;
            }
            Action::SwitcherKey(sym) => {
                self.switcher_key(sym);
                return;
            }
            Action::SwitcherCommit => {
                self.switcher_commit();
                return;
            }
            Action::WorkspaceBack => {
                if let Some(p) = self.prev_ws {
                    self.view(p);
                }
            }
            Action::NextScreen => {
                if !self.screens.is_empty() {
                    self.active = (self.active + 1) % self.screens.len();
                }
            }
            Action::MoveToNextScreen => {
                let n = self.screens.len();
                if n > 1 {
                    if let Some(w) = self.ws().focused().cloned() {
                        self.ws_mut().remove(&w);
                        self.active = (self.active + 1) % n;
                        let ws = self.ws_mut();
                        ws.windows.push(w);
                        ws.focus = ws.windows.len() - 1;
                    }
                }
            }
            Action::MoveTo(i) => {
                if i != self.current_ws() {
                    if let Some(w) = self.ws().focused().cloned() {
                        self.ws_mut().remove(&w);
                        let target = &mut self.workspaces[i];
                        target.windows.push(w);
                        target.focus = target.windows.len() - 1;
                    }
                }
            }
            Action::Launcher => {
                self.launcher = match self.launcher.take() {
                    Some(_) => None,
                    None => Some(crate::launcher::Launcher::with_windows(self.window_list())),
                };
                return;
            }
            Action::Dashboard => {
                self.dashboard = !self.dashboard;
                if self.dashboard {
                    self.stats.sample();
                }
                return;
            }
            Action::CloseOverlay => {
                self.tray_menu = None;
                self.drop = None;
                self.power = None;
                self.net_panel = None;
                self.center = None;
                self.clip_panel = None;
                self.help = false;
                self.dashboard = false;
                self.weather_panel = false;
                self.calendar = None;
                self.reminders = None;
                self.kanban = None;
                self.clock_panel = None;
                self.clocks.stop_ring();
                return;
            }
            Action::Dismiss => {
                self.clocks.stop_ring();
                if let Some(id) = self.notifications.last().map(|n| n.id) {
                    self.drop_notification(id, crate::notify::Reason::Dismissed);
                }
                return;
            }
            Action::LauncherKey(sym, ch, ctrl) => {
                self.launcher_key(sym, ch, ctrl);
                return;
            }
            Action::Vt(vt) => {
                if let Some(session) = self.session.as_mut() {
                    if let Err(e) = session.change_vt(vt) {
                        tracing::warn!("vt switch to {vt} failed: {e}");
                    }
                }
                return;
            }
            Action::Quit => {
                self.begin_quit();
                return;
            }
            Action::Media(m) => {
                crate::media::run(m, self.osd.clone());
                return;
            }
            Action::Lock => {
                if self.lock.is_none() {
                    self.lock = Some(crate::lock::Lock::with_finger(self.lock_tx.clone()));
                    self.launcher = None;
                    self.dashboard = false;
                    // panels that show files or processes close behind the lock
                    self.files = None;
                    self.tasks = None;
                    self.overview = None;
                    self.settings = None;
                    self.color_pick = false;
                    if self.displays.is_some() {
                        self.toggle_displays();
                    }
                    self.cursor_status = smithay::input::pointer::CursorImageStatus::default_named();
                    let pos = self.pointer_loc;
                    self.pointer_to(pos, 0);
                }
            }
            Action::Help => {
                self.help = !self.help;
                return;
            }
            Action::Tour => {
                self.tour = match self.tour {
                    Some(_) => {
                        crate::tour::seen();
                        None
                    }
                    None => Some(crate::tour::Tour::default()),
                };
                return;
            }
            Action::TourKey(sym) => {
                if let Some(t) = &mut self.tour {
                    if t.key(sym) == crate::tour::Step::Done {
                        self.tour = None;
                        crate::tour::seen();
                    }
                }
                return;
            }
            Action::Power => {
                self.power = match self.power {
                    Some(_) => None,
                    None => Some(0),
                };
                crate::profiles::refresh(self.profiles.clone());
                return;
            }
            Action::PowerKey(sym) => {
                self.power_key(sym);
                return;
            }
            Action::Net(section) => {
                // the same key closes it; another one switches panels
                self.net_panel = match self.net_panel.take() {
                    Some(p) if p.section == section => None,
                    _ => {
                        crate::net::poll(self.net.clone());
                        Some(crate::net::Panel { section, ..Default::default() })
                    }
                };
                return;
            }
            Action::NetKey(sym, ch) => {
                self.net_key(sym, ch);
                return;
            }
            Action::Weather => {
                self.weather_panel = !self.weather_panel;
                if self.weather_panel {
                    let stale = self
                        .weather
                        .lock()
                        .unwrap()
                        .data
                        .as_ref()
                        .is_none_or(|w| w.fetched.elapsed() > std::time::Duration::from_secs(300));
                    if stale {
                        crate::weather::refresh(self.weather.clone());
                    }
                }
                return;
            }
            Action::ToggleFloat => {
                self.toggle_float();
                return;
            }
            Action::Exec(cmd) => {
                self.spawn(&["/bin/sh".into(), "-c".into(), cmd]);
                return;
            }
            Action::LayoutNext => {
                self.next_layout();
                return;
            }
            Action::Screenshot(kind) => {
                self.screenshot(kind);
                return;
            }
            Action::ShotKey(sym) => {
                self.shot_key(sym);
                return;
            }
            Action::CenterKey(sym) => {
                self.center_key(sym);
                return;
            }
            Action::DropKey(sym) => {
                self.drop_key(sym);
                return;
            }
            Action::TrayKey(sym) => {
                self.tray_key(sym);
                return;
            }
            Action::ClipKey(sym) => {
                self.clip_key(sym);
                return;
            }
            Action::Clipboard => {
                self.toggle_clipboard();
                return;
            }
            Action::Notifications => {
                self.toggle_notification_center();
                return;
            }
            Action::DoNotDisturb => {
                self.dnd = !self.dnd;
                return;
            }
            Action::Fullscreen => {
                self.set_fullscreen(None, None);
                return;
            }
            Action::Monocle => {
                self.toggle_monocle();
                return;
            }
            Action::Nudge(dx, dy, dw, dh) => {
                self.nudge_float(dx, dy, dw, dh);
                return;
            }
            Action::Restart => {
                self.restart = true;
                self.loop_signal.stop();
                return;
            }
            Action::Minimize => {
                if let Some(w) = self.ws().focused().cloned() {
                    self.minimize(&w);
                }
                return;
            }
            Action::Restore => {
                self.restore();
                return;
            }
            Action::WorkspaceStep(d) => {
                let n = crate::layout::WORKSPACES as isize;
                let i = (self.current_ws() as isize + d).rem_euclid(n) as usize;
                self.view(i);
            }
            Action::Reminders => {
                self.toggle_reminders();
                return;
            }
            Action::Kanban => {
                self.toggle_kanban();
                return;
            }
            Action::Drawer(side) => {
                self.toggle_drawer(side);
                return;
            }
            Action::Clocks => {
                self.toggle_clocks();
                return;
            }
            Action::ClocksKey(sym, ch) => {
                self.clocks_key(sym, ch);
                return;
            }
            Action::NewNote => {
                self.new_note();
                return;
            }
            Action::NoteKey(sym, ch, ctrl, shift) => {
                self.note_key(sym, ch, ctrl, shift);
                return;
            }
            Action::KanbanKey(sym, ch) => {
                self.kanban_key(sym, ch);
                return;
            }
            Action::RemindersKey(sym, ch) => {
                self.reminders_key(sym, ch);
                return;
            }
            Action::Calendar => {
                self.calendar = match self.calendar.take() {
                    Some(_) => None,
                    None => Some(crate::calendar::Calendar::open()),
                };
                return;
            }
            Action::ReplyKey(sym, ch) => {
                self.reply_key(sym, ch);
                return;
            }
            Action::CalendarKey(sym, ch) => {
                self.calendar_key(sym, ch);
                return;
            }
            Action::LockKey(sym, ch, ctrl) => {
                self.lock_key(sym, ch, ctrl);
                return;
            }
        }
        self.relayout();
    }
}

impl Nan {
    fn power_key(&mut self, sym: Keysym) {
        use crate::overlay::POWER_ITEMS;
        let Some(sel) = self.power else { return };
        let n = POWER_ITEMS.len();
        let pick = match sym {
            Keysym::Escape | Keysym::q => {
                self.power = None;
                return;
            }
            Keysym::Up | Keysym::k | Keysym::ISO_Left_Tab => {
                self.power = Some((sel + n - 1) % n);
                return;
            }
            Keysym::Down | Keysym::j | Keysym::Tab => {
                self.power = Some((sel + 1) % n);
                return;
            }
            Keysym::Return | Keysym::KP_Enter | Keysym::space => sel,
            // the letter in brackets picks directly
            other => match other.key_char().and_then(|c| POWER_ITEMS.iter().position(|it| it.1 == c)) {
                Some(i) => i,
                None => return,
            },
        };
        self.power = None;
        let systemctl = |verb: &str| {
            let cmd = vec!["systemctl".to_string(), verb.to_string()];
            cmd
        };
        match POWER_ITEMS[pick].2 {
            "caffeine" => self.toggle_caffeine(),
            "night" => self.toggle_night_light(),
            // stays open so the new mode shows; enter again cycles on
            "profile" => {
                crate::profiles::cycle(self.profiles.clone());
                self.power = Some(pick);
            }
            "lock" => self.run(Action::Lock),
            "logout" => self.loop_signal.stop(),
            verb => {
                // lock first so the session is protected when it wakes up
                if verb == "suspend" {
                    self.run(Action::Lock);
                }
                let cmd = systemctl(verb);
                self.spawn(&cmd);
            }
        }
    }

    fn net_key(&mut self, sym: Keysym, ch: Option<char>) {
        use crate::net::{act, Op};
        let slot = self.net.clone();
        let Some(p) = self.net_panel.as_mut() else { return };
        // a WPA-Enterprise sign-in: user name, then password
        if let Some(e) = p.eap.as_mut() {
            match sym {
                Keysym::Escape => p.eap = None,
                Keysym::Tab => e.ttls = !e.ttls,
                Keysym::BackSpace => {
                    e.text.pop();
                }
                Keysym::Return | Keysym::KP_Enter if e.identity.is_none() => {
                    if !e.text.trim().is_empty() {
                        e.identity = Some(std::mem::take(&mut e.text).trim().to_string());
                    }
                }
                Keysym::Return | Keysym::KP_Enter => {
                    let e = p.eap.take().unwrap();
                    if !e.text.is_empty() {
                        act(slot, Op::ConnectEap { ssid: e.ssid, identity: e.identity.unwrap_or_default(), password: e.text, ttls: e.ttls });
                    }
                }
                _ => {
                    if let Some(c) = ch.filter(|c| !c.is_control()) {
                        e.text.push(c);
                    }
                }
            }
            return;
        }
        // typing a Wi-Fi password
        if let Some((_, text)) = p.input.as_mut() {
            match sym {
                Keysym::Return | Keysym::KP_Enter => {
                    let (ssid, pw) = p.input.take().unwrap();
                    if !pw.is_empty() {
                        act(slot, Op::Connect { ssid, password: Some(pw), known: false });
                    }
                }
                Keysym::Escape => p.input = None,
                Keysym::BackSpace => {
                    text.pop();
                }
                _ => {
                    if let Some(c) = ch.filter(|c| !c.is_control()) {
                        text.push(c);
                    }
                }
            }
            return;
        }
        let (len, ap, dev, snd, wifi_on, bt_on) = {
            let n = slot.lock().unwrap();
            let len = [n.aps.len(), n.bt.len(), n.audio.len()][p.section.min(2)];
            p.sel = p.sel.min(len.saturating_sub(1));
            (len, n.aps.get(p.sel).cloned(), n.bt.get(p.sel).cloned(), n.audio.get(p.sel).cloned(), n.wifi_on, n.bt_on)
        };
        let wifi = p.section == 0;
        // sound: enter makes default, left/right volume, space mute, p port
        if p.section == 2 {
            let Some(d) = snd else {
                return self.net_key_common(sym, len);
            };
            let (name, input) = (d.name.clone(), d.input);
            match sym {
                // an app: enter sends it to the next output
                Keysym::Return | Keysym::KP_Enter if d.app => {
                    let outs: Vec<String> = slot.lock().unwrap().audio.iter().filter(|o| !o.app && !o.input).map(|o| o.name.clone()).collect();
                    let at = outs.iter().position(|o| Some(o) == d.port.as_ref());
                    if outs.len() > 1 {
                        let sink = outs[at.map_or(0, |i| (i + 1) % outs.len())].clone();
                        act(slot, Op::AudioMove { stream: name, sink });
                    }
                }
                Keysym::Return | Keysym::KP_Enter => {
                    if !d.default {
                        act(slot, Op::AudioDefault { name, input });
                    }
                }
                Keysym::Left | Keysym::h | Keysym::minus => act(slot, Op::AudioVolume { name, input, delta: -5 }),
                Keysym::Right | Keysym::l | Keysym::plus | Keysym::equal => {
                    if d.volume < 150 {
                        act(slot, Op::AudioVolume { name, input, delta: 5 })
                    }
                }
                Keysym::space | Keysym::m | Keysym::t => act(slot, Op::AudioMute { name, input }),
                Keysym::p => {
                    // next usable port after the active one
                    let usable: Vec<&(String, String, bool)> = d.ports.iter().filter(|q| q.2).collect();
                    let cur = usable.iter().position(|q| Some(&q.0) == d.port.as_ref());
                    if usable.len() > 1 {
                        let next = usable[cur.map_or(0, |i| (i + 1) % usable.len())].0.clone();
                        act(slot, Op::AudioPort { name, input, port: next });
                    }
                }
                Keysym::r => crate::net::poll(slot),
                _ => self.net_key_common(sym, len),
            }
            return;
        }
        match sym {
            Keysym::Escape | Keysym::q | Keysym::Up | Keysym::k | Keysym::Down | Keysym::j => {
                self.net_key_common(sym, len)
            }
            Keysym::space | Keysym::t => {
                act(slot, if wifi { Op::WifiPower(!wifi_on) } else { Op::BtPower(!bt_on) });
            }
            Keysym::r | Keysym::s => act(slot, if wifi { Op::WifiRescan } else { Op::BtScan }),
            // v: the active VPN goes down, else the first one comes up
            Keysym::v if wifi => {
                let vpns = self.net.lock().unwrap().vpns.clone();
                match vpns.iter().find(|v| v.1).or(vpns.first()) {
                    Some((name, true)) => act(slot, Op::Disconnect(name.clone())),
                    Some((name, false)) => act(slot, Op::Up(name.clone())),
                    None => {}
                }
            }
            Keysym::Return | Keysym::KP_Enter => {
                if wifi {
                    if let Some(ap) = ap.filter(|a| !a.active) {
                        if ap.enterprise && !ap.known {
                            p.eap = Some(crate::net::Eap { ssid: ap.ssid, ..Default::default() });
                        } else if ap.secure && !ap.known {
                            p.input = Some((ap.ssid, String::new()));
                        } else {
                            act(slot, Op::Connect { ssid: ap.ssid, password: None, known: ap.known });
                        }
                    }
                } else if let Some(d) = dev {
                    act(slot, match (d.connected, d.paired) {
                        (true, _) => Op::BtDisconnect(d.mac),
                        (false, true) => Op::BtConnect(d.mac),
                        (false, false) => Op::BtPair(d.mac),
                    });
                }
            }
            Keysym::d => {
                if wifi {
                    if let Some(ap) = ap.filter(|a| a.active) {
                        act(slot, Op::Disconnect(ap.ssid));
                    }
                } else if let Some(d) = dev.filter(|d| d.connected) {
                    act(slot, Op::BtDisconnect(d.mac));
                }
            }
            Keysym::x | Keysym::Delete => {
                if wifi {
                    if let Some(ap) = ap.filter(|a| a.known) {
                        act(slot, Op::Forget(ap.ssid));
                    }
                } else if let Some(d) = dev.filter(|d| d.paired) {
                    act(slot, Op::BtRemove(d.mac));
                }
            }
            _ => {}
        }
    }

    /// Keys every section of the network panel shares.
    fn net_key_common(&mut self, sym: Keysym, len: usize) {
        let Some(p) = self.net_panel.as_mut() else { return };
        match sym {
            Keysym::Escape | Keysym::q => self.net_panel = None,
            Keysym::Up | Keysym::k | Keysym::ISO_Left_Tab => p.sel = p.sel.saturating_sub(1),
            Keysym::Down | Keysym::j | Keysym::Tab => p.sel = (p.sel + 1).min(len.saturating_sub(1)),
            _ => {}
        }
    }

    fn mod_held(&self) -> bool {
        let mods = self.seat.get_keyboard().unwrap().modifier_state();
        match self.config.modkey {
            ModKey::Super => mods.logo,
            ModKey::Alt => mods.alt,
        }
    }

    fn window_under_pointer(&self) -> Option<smithay::desktop::Window> {
        self.space.element_under(self.pointer_loc).map(|(w, _)| w.clone())
    }

    fn calendar_key(&mut self, sym: Keysym, ch: Option<char>) {
        let Some(c) = self.calendar.as_mut() else { return };
        // typing a new event
        if let Some(text) = c.input.as_mut() {
            match sym {
                Keysym::Return | Keysym::KP_Enter => c.commit_input(),
                Keysym::Escape => c.input = None,
                Keysym::BackSpace => {
                    text.pop();
                }
                _ => {
                    if let Some(ch) = ch.filter(|ch| !ch.is_control()) {
                        text.push(ch);
                    }
                }
            }
            return;
        }
        match sym {
            Keysym::Escape | Keysym::q => self.calendar = None,
            Keysym::Left | Keysym::h => c.add_days(-1),
            Keysym::Right | Keysym::l => c.add_days(1),
            Keysym::Up | Keysym::k => c.add_days(-7),
            Keysym::Down | Keysym::j => c.add_days(7),
            Keysym::Prior | Keysym::comma | Keysym::less => c.add_months(-1),
            Keysym::Next | Keysym::period | Keysym::greater => c.add_months(1),
            Keysym::t | Keysym::Home => c.sel = crate::clock::now().date_naive(),
            Keysym::n | Keysym::plus | Keysym::Return => c.input = Some(String::new()),
            Keysym::x | Keysym::Delete => c.delete_last(),
            // the day's passage
            Keysym::space => c.scroll_read(8),
            Keysym::b | Keysym::BackSpace => c.scroll_read(-8),
            _ => {}
        }
    }

    /// The wheel while the calendar is open scrolls the day's passage.
    pub fn calendar_wheel(&mut self, amount: f64) -> bool {
        let Some(c) = self.calendar.as_mut() else { return false };
        c.wheel += amount;
        while c.wheel.abs() >= 15.0 {
            let down = c.wheel > 0.0;
            c.wheel -= 15.0_f64.copysign(c.wheel);
            c.scroll_read(if down { 2 } else { -2 });
        }
        true
    }

    /// A press on the bar row: workspace numbers, minimized tray, clock.
    /// The dashboard's quick toggles: (label, on) in key order.
    pub fn quick_toggles(&self) -> [(&'static str, bool); 5] {
        let (wifi, bt) = {
            let n = self.net.lock().unwrap();
            (n.wifi_on, n.bt_on)
        };
        [("wifi", wifi), ("bluetooth", bt), ("quiet", self.dnd), ("night light", self.gamma.night), ("awake", self.caffeine)]
    }

    pub fn quick_toggle(&mut self, i: usize) {
        let on = self.quick_toggles().get(i).map(|t| t.1).unwrap_or(false);
        match i {
            0 => crate::net::act(self.net.clone(), crate::net::Op::WifiPower(!on)),
            1 => crate::net::act(self.net.clone(), crate::net::Op::BtPower(!on)),
            2 => {
                self.dnd = !self.dnd;
                self.osd_text(if self.dnd { "do not disturb on" } else { "do not disturb off" });
            }
            3 => self.toggle_night_light(),
            4 => self.toggle_caffeine(),
            _ => {}
        }
    }

    /// A click on a dashboard toggle. True when it hit one.
    fn dashboard_click(&mut self) -> bool {
        if !self.dashboard {
            return false;
        }
        let Some(s) = self.screens.get(self.active) else { return false };
        let local = self.pointer_loc - s.origin.to_f64();
        let (col, row) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        let hit = self.dash_hits.borrow().iter().find(|(r, _)| col >= r.x && col < r.x + r.w && row == r.y).map(|h| h.1);
        match hit {
            Some(i) => {
                self.quick_toggle(i);
                true
            }
            None => false,
        }
    }

    /// The bar item under the pointer, if the pointer is on a bar.
    fn bar_hit_at_pointer(&self) -> Option<(usize, BarHit)> {
        let pos = self.pointer_loc;
        let si = self.screen_at(pos)?;
        let s = &self.screens[si];
        let local = pos - s.origin.to_f64();
        if local.y >= self.cell_h as f64 || s.tiles.iter().any(|t| t.fullscreen) {
            return None;
        }
        let col = (local.x / self.cell_w as f64) as i32;
        self.bar_hits.borrow().iter().find(|(hs, x0, x1, _)| *hs == si && col >= *x0 && col < *x1).map(|h| (si, h.3))
    }

    /// A wheel turn over the bar; true when the bar used it. One step per
    /// 15 units (a wheel click), so touchpads do not race.
    pub fn bar_scroll(&mut self, amount: f64) -> bool {
        if amount == 0.0 {
            return false;
        }
        let Some((si, hit)) = self.bar_hit_at_pointer() else {
            self.bar_scroll_acc = 0.0;
            return false;
        };
        if !matches!(hit, BarHit::Net(2) | BarHit::Workspace(_)) {
            return false;
        }
        self.bar_scroll_acc += amount;
        while self.bar_scroll_acc.abs() >= 15.0 {
            let down = self.bar_scroll_acc > 0.0;
            self.bar_scroll_acc -= 15.0_f64.copysign(self.bar_scroll_acc);
            match hit {
                BarHit::Net(_) => {
                    let m = if down { crate::media::Media::VolDown } else { crate::media::Media::VolUp };
                    crate::media::run(m, self.osd.clone());
                }
                _ => {
                    self.active = si;
                    let n = crate::layout::WORKSPACES;
                    let cur = self.screens[si].workspace;
                    self.view(if down { (cur + 1) % n } else { (cur + n - 1) % n });
                }
            }
        }
        true
    }

    pub fn bar_click(&mut self, button: u32) -> bool {
        let pos = self.pointer_loc;
        let Some(si) = self.screen_at(pos) else { return false };
        let s = &self.screens[si];
        let local = pos - s.origin.to_f64();
        // a tab on a monocle frame
        let (col, row) = ((local.x / self.cell_w as f64) as i32, (local.y / self.cell_h as f64) as i32);
        let tab = self.tab_hits.borrow().iter().find(|h| h.0 == si && h.1 == row && col >= h.2 && col < h.3).map(|h| h.4);
        let covered = s.tiles.iter().any(|t| t.fullscreen);
        if let Some(idx) = tab.filter(|_| button == 0x110 && !covered) {
            self.active = si;
            let ws = self.ws_mut();
            if idx < ws.windows.len() && ws.monocle {
                ws.focus = idx;
                self.relayout();
                return true;
            }
        }
        // a fullscreen window covers the bar
        if local.y >= self.cell_h as f64 || covered {
            return false;
        }
        let col = (local.x / self.cell_w as f64) as i32;
        let hit = self
            .bar_hits
            .borrow()
            .iter()
            .find(|(hs, x0, x1, _)| *hs == si && col >= *x0 && col < *x1)
            .map(|h| h.3);
        let Some(hit) = hit else { return false };
        self.bar_activate(si, hit, col, button);
        true
    }

    /// A bar item clicked (or entered from the keyboard).
    pub fn bar_activate(&mut self, si: usize, hit: BarHit, col: i32, button: u32) {
        self.active = si;
        match hit {
            BarHit::Power => self.run(Action::Power),
            BarHit::Workspace(i) => self.view(i),
            BarHit::Minimized => self.restore(),
            BarHit::Clock => self.run(Action::Calendar),
            BarHit::Updates => self.run_updates(),
            BarHit::Net(section) => self.run(Action::Net(section)),
            BarHit::Layout => self.next_layout(),
            BarHit::Media => {
                const BTN_MIDDLE: u32 = 0x112;
                if button == BTN_MIDDLE {
                    self.media(crate::mpris::Cmd::PlayPause);
                } else {
                    self.toggle_drop(crate::dropdown::Drop::Media, col);
                }
            }
            BarHit::Claude => self.toggle_drop(crate::dropdown::Drop::Claude, col),
            BarHit::LayoutCycle => self.run(Action::CycleLayout),
            BarHit::Caffeine => self.toggle_caffeine(),
            BarHit::NightLight => self.toggle_night_light(),
            BarHit::Record => self.toggle_recording(),
            BarHit::Weather => self.run(Action::Weather),
            BarHit::Drawer(side) => self.toggle_drawer(side),
            BarHit::Tray(i) => {
                let key = self.tray_hits.borrow().get(i).cloned();
                if let Some(key) = key {
                    self.tray_click(key, button, col);
                }
            }
        }
        self.relayout();
    }

    fn lock_key(&mut self, sym: Keysym, ch: Option<char>, ctrl: bool) {
        let user = std::env::var("USER").unwrap_or_default();
        let tx = self.lock_tx.clone();
        // the key that woke a blanked screen only wakes it
        if self.idle.woke_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(800)) {
            return;
        }
        // ctrl+space / ctrl+← / ctrl+→: the music, without unlocking
        if ctrl {
            use crate::mpris::Cmd;
            let cmd = match sym {
                Keysym::space => Some(Cmd::PlayPause),
                Keysym::Left => Some(Cmd::Prev),
                Keysym::Right => Some(Cmd::Next),
                _ => None,
            };
            if let Some(c) = cmd {
                self.mpris.lock().unwrap().send(c);
            }
            return;
        }
        let Some(l) = self.lock.as_mut() else { return };
        if l.busy {
            return;
        }
        match sym {
            Keysym::Return | Keysym::KP_Enter => {
                if let Some(tx) = tx {
                    l.submit(user, tx);
                }
            }
            Keysym::BackSpace => {
                l.input.pop();
            }
            Keysym::Escape => l.input.clear(),
            _ => {
                if let Some(c) = ch.filter(|c| !c.is_control()) {
                    l.input.push(c);
                    l.error = None;
                }
            }
        }
    }

    /// PAM answered.
    pub fn lock_result(&mut self, r: Result<(), String>) {
        let Some(l) = self.lock.as_mut() else { return };
        l.busy = false;
        match r {
            Ok(()) => {
                self.lock = None;
                self.relayout();
            }
            Err(e) => {
                tracing::info!("lock: authentication failed: {e}");
                l.fails += 1;
                l.error = Some((e, std::time::Instant::now()));
            }
        }
    }

    fn launcher_key(&mut self, sym: Keysym, ch: Option<char>, ctrl: bool) {
        let Some(l) = self.launcher.as_mut() else { return };
        match sym {
            Keysym::Escape => self.launcher = None,
            // ctrl+enter on a file: NaNDE's editor instead of its usual app
            Keysym::Return | Keysym::KP_Enter
                if ctrl && l.extra.get(l.selected).is_some_and(|e| e.cmd.first().is_some_and(|c| c == "xdg-open") && std::path::Path::new(&e.cmd[1]).is_file()) =>
            {
                let path = std::path::PathBuf::from(&l.extra[l.selected].cmd[1]);
                self.launcher = None;
                self.open_editor(Some(path));
            }
            Keysym::Return | Keysym::KP_Enter => {
                let terminal = self.config.terminal.clone();
                let cmd = l.choose(&terminal);
                self.launcher = None;
                if let Some(cmd) = cmd {
                    self.spawn(&cmd);
                }
            }
            Keysym::Up | Keysym::ISO_Left_Tab => l.move_sel(-1),
            Keysym::Tab => {
                if !l.complete() {
                    l.move_sel(1);
                }
            }
            Keysym::Down => l.move_sel(1),
            Keysym::BackSpace => {
                l.query.pop();
                l.selected = 0;
                l.refilter();
            }
            _ if ctrl && matches!(sym, Keysym::u | Keysym::U) => {
                l.query.clear();
                l.selected = 0;
                l.refilter();
            }
            _ if ctrl && matches!(sym, Keysym::n | Keysym::j) => l.move_sel(1),
            _ if ctrl && matches!(sym, Keysym::p | Keysym::k) => l.move_sel(-1),
            _ => {
                if let Some(c) = ch.filter(|c| !c.is_control() && !ctrl) {
                    l.query.push(c);
                    l.selected = 0;
                    l.refilter();
                }
            }
        }
    }
}

#[cfg(test)]
mod keyboard_paths {
    use super::*;
    use crate::guard::Panel as P;

    fn mods(logo: bool, ctrl: bool, shift: bool) -> ModifiersState {
        ModifiersState { logo, ctrl, shift, ..Default::default() }
    }

    /// Every panel that has a key of its own opens from it (docs/KEYBOARD.md
    /// lists the rest: the editor and viewer open from the file manager, the
    /// tray menus and dropdowns from the bar with mod+F6).
    #[test]
    fn every_panel_opens_from_the_keyboard() {
        let cases: &[(P, ModifiersState, Keysym)] = &[
            (P::Launcher, mods(true, false, false), Keysym::d),
            (P::Dashboard, mods(true, false, false), Keysym::a),
            (P::Weather, mods(true, false, false), Keysym::w),
            (P::Help, mods(true, false, false), Keysym::F1),
            (P::Calendar, mods(true, false, false), Keysym::c),
            (P::Reminders, mods(true, false, false), Keysym::r),
            (P::Kanban, mods(true, false, true), Keysym::T),
            (P::Clocks, mods(true, false, false), Keysym::z),
            (P::Net, mods(true, false, false), Keysym::i),
            (P::Center, mods(true, false, true), Keysym::N),
            (P::Clipboard, mods(true, false, true), Keysym::V),
            (P::Power, mods(true, false, true), Keysym::P),
            (P::Files, mods(true, false, false), Keysym::e),
            (P::Tasks, mods(false, true, true), Keysym::Escape),
            (P::Displays, mods(true, false, false), Keysym::p),
            (P::Overview, mods(true, false, false), Keysym::g),
            (P::Settings, mods(true, false, false), Keysym::s),
        ];
        for (panel, m, sym) in cases {
            let a = binding(ModKey::Super, m, *sym).unwrap_or_else(|| panic!("no key opens the {}", panel.name()));
            assert_eq!(a.panel(), Some(*panel), "{sym:?} opens {a:?}, not the {}", panel.name());
        }
    }

    /// The bar, desktop folder and drawers take the keyboard with mod+F6;
    /// the accessibility keys are bound.
    #[test]
    fn desktop_regions_and_accessibility_keys() {
        let m = mods(true, false, false);
        assert!(matches!(binding(ModKey::Super, &m, Keysym::F6), Some(Action::FocusRegion)));
        let mc = mods(true, true, false);
        assert!(matches!(binding(ModKey::Super, &mc, Keysym::k), Some(Action::Osk)));
        assert!(matches!(binding(ModKey::Super, &mc, Keysym::c), Some(Action::ColorFilter(None))));
        assert!(matches!(binding(ModKey::Super, &mc, Keysym::i), Some(Action::InvertColors)));
        assert!(matches!(binding(ModKey::Super, &mc, Keysym::r), Some(Action::Speech)));
        assert!(matches!(binding(ModKey::Super, &mc, Keysym::equal), Some(Action::Zoom(1))));
    }
}
