//! Smaller Wayland protocols apps expect from a real desktop:
//! idle-inhibit (video players), ext-idle-notify (idle daemons), wlr/ext data
//! control (clipboard managers), pointer constraints + relative pointer
//! (games, Blender, VMs), text-input + input-method (fcitx5 and friends).

use smithay::{
    delegate_data_control, delegate_ext_data_control, delegate_idle_inhibit, delegate_idle_notify,
    delegate_input_method_manager, delegate_pointer_constraints, delegate_relative_pointer,
    delegate_text_input_manager,
    desktop::PopupKind,
    input::pointer::PointerHandle,
    reexports::wayland_server::{protocol::wl_surface::WlSurface, DisplayHandle},
    utils::{Logical, Point, Rectangle},
    wayland::{
        idle_inhibit::{IdleInhibitHandler, IdleInhibitManagerState},
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
        input_method::{InputMethodHandler, InputMethodManagerState, PopupSurface},
        pointer_constraints::{with_pointer_constraint, PointerConstraintsHandler, PointerConstraintsState},
        relative_pointer::RelativePointerManagerState,
        selection::{
            ext_data_control::{DataControlHandler as ExtDataControlHandler, DataControlState as ExtDataControlState},
            wlr_data_control::{DataControlHandler, DataControlState},
        },
        text_input::TextInputManagerState,
    },
};

use crate::state::Nan;

/// Protocol globals that only need to be kept alive.
#[allow(dead_code)]
pub struct Protocols {
    pub idle_inhibit: IdleInhibitManagerState,
    pub idle_notifier: IdleNotifierState<Nan>,
    pub data_control: DataControlState,
    pub ext_data_control: ExtDataControlState,
    pub pointer_constraints: PointerConstraintsState,
    pub relative_pointer: RelativePointerManagerState,
    pub text_input: TextInputManagerState,
    pub input_method: InputMethodManagerState,
    /// Clients name a cursor shape and NaNDE draws its own art for it.
    pub cursor_shape: smithay::wayland::cursor_shape::CursorShapeManagerState,
}

impl Protocols {
    pub fn new(
        dh: &DisplayHandle,
        loop_handle: smithay::reexports::calloop::LoopHandle<'static, Nan>,
        primary: &smithay::wayland::selection::primary_selection::PrimarySelectionState,
    ) -> Self {
        Self {
            idle_inhibit: IdleInhibitManagerState::new::<Nan>(dh),
            idle_notifier: IdleNotifierState::new(dh, loop_handle),
            data_control: DataControlState::new::<Nan, _>(dh, Some(primary), |_| true),
            ext_data_control: ExtDataControlState::new::<Nan, _>(dh, Some(primary), |_| true),
            pointer_constraints: PointerConstraintsState::new::<Nan>(dh),
            relative_pointer: RelativePointerManagerState::new::<Nan>(dh),
            text_input: TextInputManagerState::new::<Nan>(dh),
            input_method: InputMethodManagerState::new::<Nan, _>(dh, |_| true),
            cursor_shape: smithay::wayland::cursor_shape::CursorShapeManagerState::new::<Nan>(dh),
        }
    }
}

// ── idle ──

impl IdleInhibitHandler for Nan {
    fn inhibit(&mut self, surface: WlSurface) {
        tracing::info!("idle inhibited by a client");
        self.inhibitors.push(surface);
        self.update_inhibit();
    }
    fn uninhibit(&mut self, surface: WlSurface) {
        self.inhibitors.retain(|s| *s != surface);
        self.update_inhibit();
    }
}
delegate_idle_inhibit!(Nan);

impl IdleNotifierHandler for Nan {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.protocols.idle_notifier
    }
}
delegate_idle_notify!(Nan);

// ── clipboard managers ──

impl DataControlHandler for Nan {
    fn data_control_state(&self) -> &DataControlState {
        &self.protocols.data_control
    }
}
delegate_data_control!(Nan);

impl ExtDataControlHandler for Nan {
    fn data_control_state(&self) -> &ExtDataControlState {
        &self.protocols.ext_data_control
    }
}
delegate_ext_data_control!(Nan);

// ── pointer lock / confine ──

impl PointerConstraintsHandler for Nan {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        // active at once if the pointer is already over that surface
        if pointer.current_focus().as_ref() == Some(surface) {
            with_pointer_constraint(surface, pointer, |c| {
                if let Some(c) = c {
                    c.activate();
                }
            });
        }
    }

    fn cursor_position_hint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>, location: Point<f64, Logical>) {
        // when a lock ends, put the cursor where the client says it is
        let active = with_pointer_constraint(surface, pointer, |c| c.is_some_and(|c| c.is_active()));
        if active {
            if let Some(origin) = self.surface_origin(surface) {
                self.pointer_loc = origin + location;
            }
        }
    }
}
delegate_pointer_constraints!(Nan);
delegate_relative_pointer!(Nan);

// ── input methods ──

delegate_text_input_manager!(Nan);

impl InputMethodHandler for Nan {
    fn new_popup(&mut self, surface: PopupSurface) {
        if let Err(e) = self.popups.track_popup(PopupKind::InputMethod(surface)) {
            tracing::warn!("input method popup: {e}");
        }
    }
    fn popup_repositioned(&mut self, _surface: PopupSurface) {}
    fn dismiss_popup(&mut self, surface: PopupSurface) {
        if let Some(parent) = surface.get_parent().map(|p| p.surface.clone()) {
            let _ = PopupManager::dismiss_popup(&parent, &PopupKind::InputMethod(surface));
        }
    }
    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        self.find_window(parent)
            .and_then(|(_, w)| self.space.element_geometry(&w))
            .unwrap_or_default()
    }
}
delegate_input_method_manager!(Nan);
// cursor-shape asks for this; tablet tool cursors are not handled yet
impl smithay::wayland::tablet_manager::TabletSeatHandler for Nan {}
smithay::delegate_cursor_shape!(Nan);

use smithay::desktop::PopupManager;

impl Nan {
    /// Global position of a toplevel surface's (0,0).
    pub fn surface_origin(&self, surface: &WlSurface) -> Option<Point<f64, Logical>> {
        let (_, w) = self.find_window(surface)?;
        let loc = self.space.element_location(&w)?;
        Some((loc - w.geometry().loc).to_f64())
    }

    /// Video players and the like hold idle off while their surface is alive.
    pub fn update_inhibit(&mut self) {
        use smithay::utils::IsAlive;
        self.inhibitors.retain(|s| s.alive());
        let on = !self.inhibitors.is_empty();
        self.protocols.idle_notifier.set_is_inhibited(on);
    }
}
