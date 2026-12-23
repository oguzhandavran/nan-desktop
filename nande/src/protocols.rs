//! Smaller Wayland protocols apps expect from a real desktop:
//! idle-inhibit (video players), ext-idle-notify (idle daemons), wlr/ext data
//! control (clipboard managers), pointer constraints + relative pointer
//! (games, Blender, VMs), text-input + input-method (fcitx5 and friends),
//! keyboard-shortcuts-inhibit (VMs, remote desktops), ext-foreign-toplevel-list
//! (window lists), fractional-scale (clients learn their screen's scale),
//! xdg-foreign (portal dialogs over their parent), single-pixel-buffer,
//! xdg-system-bell, virtual-keyboard (wtype, on-screen keyboards).

use smithay::{
    delegate_data_control, delegate_ext_data_control, delegate_idle_inhibit, delegate_idle_notify,
    delegate_pointer_constraints, delegate_relative_pointer,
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
        keyboard_shortcuts_inhibit::{KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor, KeyboardShortcutsInhibitorSeat},
        foreign_toplevel_list::{ForeignToplevelHandle, ForeignToplevelListHandler, ForeignToplevelListState},
        fractional_scale::{with_fractional_scale, FractionalScaleHandler, FractionalScaleManagerState},
        xdg_foreign::{XdgForeignHandler, XdgForeignState},
        single_pixel_buffer::SinglePixelBufferState,
        xdg_system_bell::{XdgSystemBellHandler, XdgSystemBellState},
        virtual_keyboard::VirtualKeyboardManagerState,
        compositor::with_states,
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
    pub shortcuts_inhibit: KeyboardShortcutsInhibitState,
    pub toplevel_list: ForeignToplevelListState,
    /// One handle per window for ext-foreign-toplevel-list.
    pub toplevel_handles: Vec<(smithay::desktop::Window, ForeignToplevelHandle)>,
    pub fractional_scale: FractionalScaleManagerState,
    pub tearing: smithay::reexports::wayland_server::backend::GlobalId,
    pub xdg_foreign: XdgForeignState,
    pub single_pixel: SinglePixelBufferState,
    pub bell: XdgSystemBellState,
    pub virtual_keyboard: VirtualKeyboardManagerState,
    pub layer_shell: smithay::wayland::shell::wlr_layer::WlrLayerShellState,
    pub presentation: smithay::wayland::presentation::PresentationState,
    pub dialog: smithay::wayland::shell::xdg::dialog::XdgDialogState,
    pub toplevel_icon: smithay::wayland::xdg_toplevel_icon::XdgToplevelIconManager,
    pub content_type: smithay::wayland::content_type::ContentTypeState,
    pub alpha_modifier: smithay::wayland::alpha_modifier::AlphaModifierState,
    #[allow(dead_code)]
    pub security_context: smithay::wayland::security_context::SecurityContextState,
    pub timing: crate::timing::Timing,
    #[allow(dead_code)]
    pub gestures: smithay::wayland::pointer_gestures::PointerGesturesState,
    pub wlr_toplevels: crate::toplevels::Toplevels,
    pub ext_workspaces: crate::extworkspace::Workspaces,
    pub image_copy: crate::imagecopy::ImageCopy,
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
            // privileged globals: none of them for sandboxed clients
            data_control: DataControlState::new::<Nan, _>(dh, Some(primary), crate::security::privileged),
            ext_data_control: ExtDataControlState::new::<Nan, _>(dh, Some(primary), crate::security::privileged),
            pointer_constraints: PointerConstraintsState::new::<Nan>(dh),
            relative_pointer: RelativePointerManagerState::new::<Nan>(dh),
            text_input: TextInputManagerState::new::<Nan>(dh),
            input_method: InputMethodManagerState::new::<Nan, _>(dh, crate::security::privileged),
            cursor_shape: smithay::wayland::cursor_shape::CursorShapeManagerState::new::<Nan>(dh),
            shortcuts_inhibit: KeyboardShortcutsInhibitState::new::<Nan>(dh),
            toplevel_list: ForeignToplevelListState::new_with_filter::<Nan>(dh, crate::security::privileged),
            toplevel_handles: Vec::new(),
            fractional_scale: FractionalScaleManagerState::new::<Nan>(dh),
            tearing: crate::tearing::global(dh),
            xdg_foreign: XdgForeignState::new::<Nan>(dh),
            single_pixel: SinglePixelBufferState::new::<Nan>(dh),
            bell: XdgSystemBellState::new::<Nan>(dh),
            // only clients NaNDE started (the session) may type for others
            virtual_keyboard: VirtualKeyboardManagerState::new::<Nan, _>(dh, crate::security::privileged),
            layer_shell: smithay::wayland::shell::wlr_layer::WlrLayerShellState::new::<Nan>(dh),
            // CLOCK_MONOTONIC, the clock vblank times are given in
            presentation: smithay::wayland::presentation::PresentationState::new::<Nan>(dh, 1),
            dialog: smithay::wayland::shell::xdg::dialog::XdgDialogState::new::<Nan>(dh),
            toplevel_icon: smithay::wayland::xdg_toplevel_icon::XdgToplevelIconManager::new::<Nan>(dh),
            content_type: smithay::wayland::content_type::ContentTypeState::new::<Nan>(dh),
            alpha_modifier: smithay::wayland::alpha_modifier::AlphaModifierState::new::<Nan>(dh),
            security_context: crate::security::global(dh),
            timing: crate::timing::Timing::new(dh),
            gestures: smithay::wayland::pointer_gestures::PointerGesturesState::new::<Nan>(dh),
            wlr_toplevels: crate::toplevels::Toplevels::new(dh),
            ext_workspaces: crate::extworkspace::Workspaces::new(dh),
            image_copy: crate::imagecopy::ImageCopy::new(dh),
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

// text-input: Smithay's, watched on the way for the accessibility features
// (the on-screen keyboard opens for a text field, the magnifier follows the caret)
mod text_input_watch {
    use smithay::reexports::wayland_protocols::wp::text_input::zv3::server::{
        zwp_text_input_manager_v3::{self, ZwpTextInputManagerV3},
        zwp_text_input_v3::{self, ZwpTextInputV3},
    };
    use smithay::reexports::wayland_server::{backend::ClientId, Client, DataInit, Dispatch, DisplayHandle};
    use smithay::wayland::text_input::{TextInputManagerState, TextInputUserData};

    use crate::state::Nan;

    smithay::reexports::wayland_server::delegate_global_dispatch!(Nan: [ZwpTextInputManagerV3: ()] => TextInputManagerState);

    impl Dispatch<ZwpTextInputManagerV3, ()> for Nan {
        fn request(
            state: &mut Nan,
            client: &Client,
            resource: &ZwpTextInputManagerV3,
            request: zwp_text_input_manager_v3::Request,
            data: &(),
            dh: &DisplayHandle,
            data_init: &mut DataInit<'_, Nan>,
        ) {
            <TextInputManagerState as Dispatch<ZwpTextInputManagerV3, (), Nan>>::request(state, client, resource, request, data, dh, data_init);
            // a text-input made while its window has the focus
            state.text_input_sync();
        }
    }

    impl Dispatch<ZwpTextInputV3, TextInputUserData> for Nan {
        fn request(
            state: &mut Nan,
            client: &Client,
            resource: &ZwpTextInputV3,
            request: zwp_text_input_v3::Request,
            data: &TextInputUserData,
            dh: &DisplayHandle,
            data_init: &mut DataInit<'_, Nan>,
        ) {
            state.text_input_request(resource, &request);
            <TextInputManagerState as Dispatch<ZwpTextInputV3, TextInputUserData, Nan>>::request(state, client, resource, request, data, dh, data_init);
        }

        fn destroyed(state: &mut Nan, client: ClientId, resource: &ZwpTextInputV3, data: &TextInputUserData) {
            <TextInputManagerState as Dispatch<ZwpTextInputV3, TextInputUserData, Nan>>::destroyed(state, client, resource, data);
            state.text_input_gone(resource);
        }
    }
}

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
// Smithay's input-method manager, as delegate_input_method_manager! does,
// except that NaNDE notes which clients make an input method: while one
// runs, Smithay drives text-input itself (see access.rs).
mod input_method_watch {
    use smithay::reexports::wayland_protocols_misc::zwp_input_method_v2::server::{
        zwp_input_method_keyboard_grab_v2::ZwpInputMethodKeyboardGrabV2,
        zwp_input_method_manager_v2::{self, ZwpInputMethodManagerV2},
        zwp_input_method_v2::ZwpInputMethodV2,
        zwp_input_popup_surface_v2::ZwpInputPopupSurfaceV2,
    };
    use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle};
    use smithay::wayland::input_method::{
        InputMethodKeyboardUserData, InputMethodManagerGlobalData, InputMethodManagerState, InputMethodPopupSurfaceUserData,
        InputMethodUserData,
    };

    use crate::state::Nan;

    smithay::reexports::wayland_server::delegate_global_dispatch!(Nan: [ZwpInputMethodManagerV2: InputMethodManagerGlobalData] => InputMethodManagerState);
    smithay::reexports::wayland_server::delegate_dispatch!(Nan: [ZwpInputMethodV2: InputMethodUserData<Nan>] => InputMethodManagerState);
    smithay::reexports::wayland_server::delegate_dispatch!(Nan: [ZwpInputMethodKeyboardGrabV2: InputMethodKeyboardUserData<Nan>] => InputMethodManagerState);
    smithay::reexports::wayland_server::delegate_dispatch!(Nan: [ZwpInputPopupSurfaceV2: InputMethodPopupSurfaceUserData] => InputMethodManagerState);

    impl Dispatch<ZwpInputMethodManagerV2, ()> for Nan {
        fn request(
            state: &mut Nan,
            client: &Client,
            resource: &ZwpInputMethodManagerV2,
            request: zwp_input_method_manager_v2::Request,
            data: &(),
            dh: &DisplayHandle,
            data_init: &mut DataInit<'_, Nan>,
        ) {
            if matches!(request, zwp_input_method_manager_v2::Request::GetInputMethod { .. }) {
                crate::access::note_ime_client(client);
            }
            <InputMethodManagerState as Dispatch<ZwpInputMethodManagerV2, (), Nan>>::request(state, client, resource, request, data, dh, data_init);
            // Smithay takes over text-input from here
            state.text_input_sync();
        }
    }
}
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

// ── keyboard-shortcuts-inhibit ──

impl KeyboardShortcutsInhibitHandler for Nan {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.protocols.shortcuts_inhibit
    }
    // allowed right away; mod+shift+Escape takes the keys back
    fn new_inhibitor(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        tracing::info!("keyboard shortcuts inhibited by a client (mod+shift+Escape releases)");
        inhibitor.activate();
        self.osd_text("shortcuts go to the app   mod+shift+esc takes them back");
    }
}
smithay::delegate_keyboard_shortcuts_inhibit!(Nan);

impl Nan {
    pub fn keyboard_focus_surface(&self) -> Option<WlSurface> {
        self.seat.get_keyboard()?.current_focus().and_then(|f| {
            use smithay::wayland::seat::WaylandFocus;
            f.wl_surface().map(|s| s.into_owned())
        })
    }

    /// The focused surface holds an active shortcuts inhibitor.
    pub fn shortcuts_inhibited(&self) -> bool {
        let Some(surface) = self.keyboard_focus_surface() else { return false };
        self.seat.keyboard_shortcuts_inhibitor_for_surface(&surface).is_some_and(|i| i.is_active())
    }

    pub fn release_shortcuts(&mut self) {
        let Some(surface) = self.keyboard_focus_surface() else { return };
        if let Some(i) = self.seat.keyboard_shortcuts_inhibitor_for_surface(&surface) {
            i.inactivate();
            self.osd_text("shortcuts back to NaNDE");
        }
    }

    /// Keep ext-foreign-toplevel-list in step with the windows.
    pub fn sync_toplevel_list(&mut self) {
        let all = self.all_windows();
        let mut handles = std::mem::take(&mut self.protocols.toplevel_handles);
        handles.retain(|(w, h)| {
            let keep = all.contains(w);
            if !keep {
                self.protocols.toplevel_list.remove_toplevel(h);
            }
            keep
        });
        for w in all {
            let title = crate::state::window_title(&w);
            let app_id = crate::state::window_app_id(&w);
            match handles.iter().find(|(x, _)| *x == w) {
                Some((_, h)) => {
                    if h.title() != title || h.app_id() != app_id {
                        h.send_title(&title);
                        h.send_app_id(&app_id);
                        h.send_done();
                    }
                }
                None => {
                    let h = self.protocols.toplevel_list.new_toplevel::<Nan>(&title, &app_id);
                    handles.push((w, h));
                }
            }
        }
        self.protocols.toplevel_handles = handles;
    }
}

// ── ext-foreign-toplevel-list ──

impl ForeignToplevelListHandler for Nan {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.protocols.toplevel_list
    }
}
smithay::delegate_foreign_toplevel_list!(Nan);

// ── fractional-scale: clients draw at their screen's scale ──

/// Tell a surface the scale to draw at: exactly (wp_fractional_scale), and
/// rounded up for those that only know wl_surface.preferred_buffer_scale.
pub fn prefer_scale(surface: &WlSurface, scale: f64) {
    with_states(surface, |states| {
        with_fractional_scale(states, |fs| fs.set_preferred_scale(scale));
        smithay::wayland::compositor::send_surface_state(surface, states, scale.ceil() as i32, smithay::utils::Transform::Normal);
    });
}

impl FractionalScaleHandler for Nan {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let scale = self.screens.get(self.active).map(|s| s.scale).unwrap_or(1.0);
        prefer_scale(&surface, scale);
    }
}
smithay::delegate_fractional_scale!(Nan);

// ── xdg-foreign ──

impl XdgForeignHandler for Nan {
    fn xdg_foreign_state(&mut self) -> &mut XdgForeignState {
        &mut self.protocols.xdg_foreign
    }
}
smithay::delegate_xdg_foreign!(Nan);

smithay::delegate_single_pixel_buffer!(Nan);

// ── xdg-system-bell: the window's workspace turns urgent ──

impl XdgSystemBellHandler for Nan {
    fn ring(&mut self, surface: Option<WlSurface>) {
        if let Some(s) = surface {
            if let Some((_, w)) = self.find_window(&s) {
                self.set_urgent(&w);
            }
        }
    }
}
smithay::delegate_xdg_system_bell!(Nan);
smithay::delegate_pointer_gestures!(Nan);

smithay::delegate_virtual_keyboard_manager!(Nan);

smithay::delegate_presentation!(Nan);

// ── xdg-dialog: modal dialogs float over their parent ──

impl smithay::wayland::shell::xdg::dialog::XdgDialogHandler for Nan {
    fn modal_changed(&mut self, toplevel: smithay::wayland::shell::xdg::ToplevelSurface, is_modal: bool) {
        if !is_modal {
            return;
        }
        let Some((wsi, w)) = self.find_window(toplevel.wl_surface()) else { return };
        if self.workspaces[wsi].float_rect(&w).is_none() {
            if let Some(area) = self.screens.get(self.active).map(|s| s.work_area()) {
                self.float_new(wsi, &w, area);
                self.relayout();
            }
        }
    }
}
smithay::delegate_xdg_dialog!(Nan);

impl smithay::wayland::xdg_toplevel_icon::XdgToplevelIconHandler for Nan {}
smithay::delegate_xdg_toplevel_icon!(Nan);
smithay::delegate_content_type!(Nan);
smithay::delegate_alpha_modifier!(Nan);
