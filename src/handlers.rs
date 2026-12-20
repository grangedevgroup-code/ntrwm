//! Answers to what programs ask through the Wayland protocols.

use std::{os::unix::io::OwnedFd, sync::Arc};

use smithay::{
    backend::{
        allocator::dmabuf::Dmabuf,
        renderer::utils::{on_commit_buffer_handler, with_renderer_surface_state},
    },
    delegate_dispatch2,
    desktop::{
        LayerSurface, PopupKeyboardGrab, PopupKind, PopupManager, PopupPointerGrab, PopupUngrabStrategy, Window, WindowSurfaceType,
        find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output,
    },
    input::{
        Seat, SeatHandler, SeatState,
        dnd::{DnDGrab, DndGrabHandler, DndTarget, GrabType, Source},
        keyboard::LedState,
        pointer::{CursorImageStatus, CursorImageSurfaceData, Focus, PointerHandle},
        tablet::TabletSeatHandler,
    },
    output::Output,
    reexports::{
        calloop::Interest,
        wayland_protocols::xdg::{
            decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode, shell::server::xdg_toplevel,
        },
        wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::{Mode as KdeMode, OrgKdeKwinServerDecoration},
        wayland_server::{
            Client, Resource, WEnum,
            protocol::{wl_buffer::WlBuffer, wl_output::WlOutput, wl_seat::WlSeat, wl_surface::WlSurface},
        },
    },
    utils::{Logical, Point, Rectangle, Serial},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            BufferAssignment, CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes, add_blocker,
            add_pre_commit_hook, get_parent, is_sync_subsurface, with_states,
        },
        dmabuf::{DmabufFeedback, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier, get_dmabuf},
        drm_syncobj::{DrmSyncobjCachedState, DrmSyncobjHandler, DrmSyncobjState},
        fractional_scale::{FractionalScaleHandler, with_fractional_scale},
        idle_inhibit::IdleInhibitHandler,
        idle_notify::{IdleNotifierHandler, IdleNotifierState},
        input_method::{InputMethodHandler, PopupSurface as InputPopup},
        keyboard_shortcuts_inhibit::{KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor},
        output::OutputHandler,
        pointer_constraints::{ConstraintRemove, PointerConstraintsHandler, with_pointer_constraint},
        seat::WaylandFocus,
        security_context::{SecurityContext, SecurityContextHandler, SecurityContextListenerSource},
        selection::{
            SelectionHandler, SelectionSource, SelectionTarget,
            data_device::{DataDeviceHandler, DataDeviceState, WaylandDndGrabHandler, set_data_device_focus},
            ext_data_control::{DataControlHandler as ExtDataControlHandler, DataControlState as ExtDataControlState},
            primary_selection::{PrimarySelectionHandler, PrimarySelectionState, set_primary_focus},
            wlr_data_control::{DataControlHandler, DataControlState},
        },
        shell::{
            kde::decoration::{KdeDecorationHandler, KdeDecorationState},
            wlr_layer::{
                KeyboardInteractivity, Layer, LayerSurface as WlrLayerSurface, LayerSurfaceData, WlrLayerShellHandler, WlrLayerShellState,
            },
            xdg::{PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState, decoration::XdgDecorationHandler},
        },
        shm::{ShmHandler, ShmState},
        text_input::TextInputActivation,
        xdg_activation::{XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData},
        xdg_foreign::{XdgForeignHandler, XdgForeignState},
    },
    xwayland::XWaylandClientData,
};
use tracing::{debug, warn};

use crate::{
    clipboard::ClipboardSource,
    focus::KeyboardFocus,
    state::{ClientState, Rwm},
    ui::frame::Sides,
    windows::Placement,
};

const ACTIVATION_TOKEN_SECONDS: u64 = 10;

/// The picture that follows the pointer while something is dragged between programs.
pub struct DndIcon {
    pub surface: WlSurface,
    pub offset: Point<i32, Logical>,
}

delegate_dispatch2!(Rwm);

impl BufferHandler for Rwm {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl CompositorHandler for Rwm {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.protocols.compositor
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(state) = client.get_data::<XWaylandClientData>() {
            return &state.compositor_state;
        }
        &client
            .get_data::<ClientState>()
            .expect("every client is created with its state")
            .compositor
    }

    fn new_surface(&mut self, surface: &WlSurface) {
        add_pre_commit_hook::<Self, _>(surface, |state, _, surface| state.wait_for_gpu(surface));
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.backend.early_import(surface);
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            self.root_committed(&root);
        }
        self.popups.commit(surface);
        self.popup_committed(surface);
        self.layer_committed(surface);
        self.pointer_picture_committed(surface);
        self.icon_committed(surface);
        self.queue_redraw_for(surface);
    }
}

impl Rwm {
    /// Holds back a commit until the graphics card has finished drawing it.
    fn wait_for_gpu(&mut self, surface: &WlSurface) {
        let (acquire_point, dmabuf) = with_states(surface, |states| {
            let acquire_point = states.cached_state.get::<DrmSyncobjCachedState>().pending().acquire_point.clone();
            let mut attributes = states.cached_state.get::<SurfaceAttributes>();
            let dmabuf = match attributes.pending().buffer.as_ref() {
                Some(BufferAssignment::NewBuffer(buffer)) => get_dmabuf(buffer).cloned().ok(),
                _ => None,
            };
            (acquire_point, dmabuf)
        });
        let (Some(dmabuf), Some(client)) = (dmabuf, surface.client()) else {
            return;
        };
        let clear = move |state: &mut Rwm| {
            let display = state.display.clone();
            state.client_compositor_state(&client).blocker_cleared(state, &display);
        };
        if let Some((blocker, source)) = acquire_point.and_then(|point| point.generate_blocker().ok()) {
            let clear = clear.clone();
            let is_watched = self.handle.insert_source(source, move |_, _, state| {
                clear(state);
                Ok(())
            });
            if is_watched.is_ok() {
                add_blocker(surface, blocker);
                return;
            }
        }
        if let Ok((blocker, source)) = dmabuf.generate_blocker(Interest::READ) {
            let is_watched = self.handle.insert_source(source, move |_, _, state| {
                clear(state);
                Ok(())
            });
            if is_watched.is_ok() {
                add_blocker(surface, blocker);
            }
        }
    }

    /// Handles a commit of a window, including its first and last picture.
    fn root_committed(&mut self, root: &WlSurface) {
        let Some(managed) = self.windows.by_surface(root) else {
            return;
        };
        let (id, window, is_mapped) = (managed.id, managed.window.clone(), managed.is_mapped);
        window.on_commit();
        let Some(toplevel) = window.toplevel() else {
            return;
        };
        let has_picture = with_renderer_surface_state(root, |state| state.buffer().is_some()).unwrap_or(false);
        match (is_mapped, has_picture) {
            (false, true) => self.map_window(id),
            (true, false) => self.unmap_window(id),
            (false, false) if !toplevel.is_initial_configure_sent() => self.send_first_configure(id, toplevel),
            (true, true) => self.window_committed(id),
            (false, false) => {}
        }
    }

    fn send_first_configure(&mut self, id: u64, toplevel: &ToplevelSurface) {
        let output = self.active_output();
        let area = output.as_ref().map(|output| self.work_area(output));
        let Some(managed) = self.windows.get(id) else {
            return;
        };
        let extents = managed.extents(self.shell.painter.theme);
        let screen = output.and_then(|output| self.space.output_geometry(&output));
        toplevel.with_pending_state(|state| {
            state.bounds = area.map(|area| extents.within(area).size);
            state.size = match managed.placement {
                Placement::Maximized => area.map(|area| extents.within(area).size),
                Placement::Fullscreen => screen.map(|screen| screen.size),
                Placement::Normal | Placement::Snapped(_) => None,
            };
        });
        toplevel.send_configure();
    }

    fn popup_committed(&mut self, surface: &WlSurface) {
        if let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface)
            && !popup.is_initial_configure_sent()
            && let Err(error) = popup.send_configure()
        {
            warn!(%error, "Could not place a popup");
        }
    }

    fn layer_committed(&mut self, surface: &WlSurface) {
        let is_on = |output: &&Output| {
            layer_map_for_output(output)
                .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                .is_some()
        };
        let Some(output) = self.space.outputs().find(is_on).cloned() else {
            return;
        };
        let has_changed = {
            let mut layers = layer_map_for_output(&output);
            let has_changed = layers.arrange();
            if let Some(layer) = layers.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                && !is_layer_configured(surface)
            {
                layer.layer_surface().send_configure();
            }
            has_changed
        };
        if has_changed {
            self.refit_windows();
        }
        self.update_keyboard_focus();
    }

    /// Follows offset changes of the pointer picture and the drag picture.
    fn pointer_picture_committed(&mut self, surface: &WlSurface) {
        let take_offset = || {
            with_states(surface, |states| {
                states.cached_state.get::<SurfaceAttributes>().current().buffer_delta.take()
            })
            .unwrap_or_default()
        };
        if matches!(&self.cursors.status, CursorImageStatus::Surface(cursor) if cursor == surface) {
            let offset = take_offset();
            with_states(surface, |states| {
                if let Some(attributes) = states.data_map.get::<CursorImageSurfaceData>() {
                    attributes.lock().unwrap().hotspot -= offset;
                }
            });
        }
        if let Some(icon) = self.dnd_icon.as_mut().filter(|icon| icon.surface == *surface) {
            icon.offset += take_offset();
        }
    }

    /// Returns the panel or launcher that asked for all keys.
    pub fn keyboard_layer(&self) -> Option<WlSurface> {
        let wants_keys = |layer: &WlrLayerSurface| {
            layer.with_cached_state(|state| {
                state.keyboard_interactivity == KeyboardInteractivity::Exclusive && matches!(state.layer, Layer::Top | Layer::Overlay)
            })
        };
        let mut layers = self.protocols.layer_shell.layer_surfaces().rev();
        let found = layers.find(|layer| layer.alive() && wants_keys(layer))?;
        Some(found.wl_surface().clone())
    }

    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let kind = PopupKind::Xdg(popup.clone());
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        let Some((position, screen)) = self.popup_parent_area(&root) else {
            return;
        };
        let mut room = screen;
        room.loc -= position + get_popup_toplevel_coords(&kind);
        popup.with_pending_state(|state| state.geometry = state.positioner.get_unconstrained_geometry(room));
    }

    /// Returns where a popup's root starts and the screen it is on.
    fn popup_parent_area(&self, root: &WlSurface) -> Option<(Point<i32, Logical>, Rectangle<i32, Logical>)> {
        if let Some(id) = self.windows.id_of(root) {
            let output = self.output_of(id)?;
            return Some((self.content_rect(id)?.loc, self.space.output_geometry(&output)?));
        }
        self.space.outputs().find_map(|output| {
            let screen = self.space.output_geometry(output)?;
            let layers = layer_map_for_output(output);
            let layer = layers.layer_for_surface(root, WindowSurfaceType::TOPLEVEL)?;
            Some((screen.loc + layers.layer_geometry(layer)?.loc, screen))
        })
    }

    /// Draws the title bar of a window that can do without its own.
    fn decorate(&mut self, toplevel: &ToplevelSurface) {
        toplevel.with_pending_state(|state| state.decoration_mode = Some(DecorationMode::ServerSide));
        self.set_decorated(toplevel.wl_surface(), true);
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }

    fn set_decorated(&mut self, surface: &WlSurface, is_decorated: bool) {
        let Some(id) = self.windows.id_of(surface) else {
            return;
        };
        let content = self.content_rect(id);
        if let Some(managed) = self.windows.get_mut(id)
            && managed.is_decorated != is_decorated
        {
            managed.is_decorated = is_decorated;
            let placement = managed.placement;
            if let Some(content) = content
                && placement != Placement::Normal
            {
                self.configure_content(id, content);
                self.set_placement(id, placement);
            }
            self.shell.needs_update = true;
        }
    }
}

fn is_layer_configured(surface: &WlSurface) -> bool {
    with_states(surface, |states| {
        let data = states.data_map.get::<LayerSurfaceData>();
        data.is_some_and(|data| data.lock().unwrap().initial_configure_sent)
    })
}

impl XdgShellHandler for Rwm {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.protocols.xdg_shell
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        self.manage_window(Window::new_wayland_window(surface), false);
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        if let Some(id) = self.windows.id_of(surface.wl_surface()) {
            self.forget_window(id);
        }
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        if let Err(error) = self.popups.track_popup(PopupKind::Xdg(surface)) {
            warn!(%error, "Could not track a popup");
        }
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn grab(&mut self, surface: PopupSurface, _seat: WlSeat, serial: Serial) {
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else {
            return;
        };
        let root = match self.windows.by_surface(&root).and_then(|managed| managed.window.x11_surface()) {
            Some(x11) => KeyboardFocus::X11(x11.clone()),
            None => KeyboardFocus::Surface(root),
        };
        let seat = self.seat.clone();
        let mut grab = match self.popups.grab_popup(root, kind, &seat, serial) {
            Ok(grab) => grab,
            Err(error) => {
                debug!(%error, "A popup could not take input");
                return;
            }
        };
        let (keyboard, pointer) = (self.keyboard.clone(), self.pointer.clone());
        let previous = grab.previous_serial().unwrap_or(serial);
        let keyboard_is_taken = keyboard.is_grabbed() && !keyboard.has_grab(serial) && !keyboard.has_grab(previous);
        let pointer_is_taken = pointer.is_grabbed() && !pointer.has_grab(serial) && !pointer.has_grab(previous);
        if keyboard_is_taken || pointer_is_taken {
            grab.ungrab(PopupUngrabStrategy::All);
            return;
        }
        keyboard.set_focus(self, grab.current_grab(), serial);
        keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
    }

    fn move_request(&mut self, surface: ToplevelSurface, _seat: WlSeat, serial: Serial) {
        if let Some(id) = self.windows.id_of(surface.wl_surface())
            && self.pointer.has_grab(serial)
        {
            self.start_client_move(id);
        }
    }

    fn resize_request(&mut self, surface: ToplevelSurface, _seat: WlSeat, serial: Serial, edges: xdg_toplevel::ResizeEdge) {
        use xdg_toplevel::ResizeEdge;
        let sides = Sides {
            left: matches!(edges, ResizeEdge::Left | ResizeEdge::TopLeft | ResizeEdge::BottomLeft),
            right: matches!(edges, ResizeEdge::Right | ResizeEdge::TopRight | ResizeEdge::BottomRight),
            top: matches!(edges, ResizeEdge::Top | ResizeEdge::TopLeft | ResizeEdge::TopRight),
            bottom: matches!(edges, ResizeEdge::Bottom | ResizeEdge::BottomLeft | ResizeEdge::BottomRight),
        };
        if let Some(id) = self.windows.id_of(surface.wl_surface())
            && self.pointer.has_grab(serial)
        {
            self.start_client_resize(id, sides);
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        self.request_placement(&surface, Placement::Maximized);
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        let is_maximized = |placement| placement == Placement::Maximized;
        if self
            .windows
            .by_surface(surface.wl_surface())
            .is_some_and(|managed| is_maximized(managed.placement))
        {
            self.request_placement(&surface, Placement::Normal);
        } else if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, output: Option<WlOutput>) {
        if let Some(screen) = output
            .as_ref()
            .and_then(Output::from_resource)
            .and_then(|output| self.space.output_geometry(&output))
            && let Some(id) = self.windows.id_of(surface.wl_surface())
            && self.output_of(id).and_then(|current| self.space.output_geometry(&current)) != Some(screen)
        {
            self.place_window(id, screen.loc);
        }
        self.request_placement(&surface, Placement::Fullscreen);
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(id) = self.windows.id_of(surface.wl_surface()) {
            self.leave_fullscreen(id);
        }
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some(id) = self.windows.id_of(surface.wl_surface()) {
            self.minimize_window(id);
        }
    }

    fn show_window_menu(&mut self, surface: ToplevelSurface, _seat: WlSeat, _serial: Serial, location: Point<i32, Logical>) {
        if let Some(id) = self.windows.id_of(surface.wl_surface())
            && let Some(content) = self.content_rect(id)
        {
            self.open_window_menu(id, content.loc + location);
        }
    }

    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        if let Some(id) = self.windows.id_of(surface.wl_surface()) {
            self.update_window_names(id);
        }
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        self.app_id_changed(surface);
    }
}

impl Rwm {
    fn request_placement(&mut self, surface: &ToplevelSurface, placement: Placement) {
        if let Some(id) = self.windows.id_of(surface.wl_surface()) {
            self.set_placement(id, placement);
        }
        // The protocol wants an answer even when nothing changes.
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }
}

impl XdgDecorationHandler for Rwm {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        self.decorate(&toplevel);
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        self.decorate(&toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        self.decorate(&toplevel);
    }

    fn decoration_destroyed(&mut self, toplevel: ToplevelSurface) {
        self.set_decorated(toplevel.wl_surface(), false);
    }
}

impl KdeDecorationHandler for Rwm {
    fn kde_decoration_state(&self) -> &KdeDecorationState {
        &self.protocols.kde_decoration
    }

    fn request_mode(&mut self, surface: &WlSurface, decoration: &OrgKdeKwinServerDecoration, mode: WEnum<KdeMode>) {
        if let WEnum::Value(mode) = mode {
            decoration.mode(mode);
            self.set_decorated(surface, mode == KdeMode::Server);
        }
    }
}

impl WlrLayerShellHandler for Rwm {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.protocols.layer_shell
    }

    fn new_layer_surface(&mut self, surface: WlrLayerSurface, output: Option<WlOutput>, _layer: Layer, namespace: String) {
        let output = output.as_ref().and_then(Output::from_resource).or_else(|| self.active_output());
        let Some(output) = output else {
            surface.send_close();
            return;
        };
        if let Err(error) = layer_map_for_output(&output).map_layer(&LayerSurface::new(surface, namespace)) {
            warn!(%error, "Could not show a panel");
        }
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        for output in self.space.outputs() {
            let mut layers = layer_map_for_output(output);
            let layer = layers.layers().find(|layer| layer.layer_surface() == &surface).cloned();
            if let Some(layer) = layer {
                layers.unmap_layer(&layer);
            }
        }
        self.refit_windows();
        self.update_keyboard_focus();
        self.queue_redraw_all();
    }
}

impl SeatHandler for Rwm {
    type KeyboardFocus = KeyboardFocus;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.protocols.seat
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focus: Option<&KeyboardFocus>) {
        let surface = focus.and_then(WaylandFocus::wl_surface);
        let client = surface.and_then(|surface| self.display.get_client(surface.id()).ok());
        set_data_device_focus(&self.display, seat, client.clone());
        set_primary_focus(&self.display, seat, client);
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.cursors.status = image;
        self.queue_redraw_all();
    }

    fn led_state_changed(&mut self, _seat: &Seat<Self>, leds: LedState) {
        self.backend.update_leds(leds);
    }
}

impl TabletSeatHandler for Rwm {
    type ToolFocus = WlSurface;
}

impl SelectionHandler for Rwm {
    type SelectionUserData = ClipboardSource;

    fn new_selection(&mut self, target: SelectionTarget, source: Option<SelectionSource>, _seat: Seat<Self>) {
        let kinds = source.map(|source| source.mime_types());
        if target == SelectionTarget::Clipboard {
            self.clipboard_changed(kinds.clone());
        }
        self.xwayland.offer_selection(target, kinds);
    }

    fn send_selection(&mut self, target: SelectionTarget, mime_type: String, fd: OwnedFd, _seat: Seat<Self>, source: &ClipboardSource) {
        self.send_clipboard(target, mime_type, fd, source);
    }
}

impl DataDeviceHandler for Rwm {
    fn data_device_state(&mut self) -> &mut DataDeviceState {
        &mut self.protocols.data_device
    }
}

impl PrimarySelectionHandler for Rwm {
    fn primary_selection_state(&mut self) -> &mut PrimarySelectionState {
        &mut self.protocols.primary_selection
    }
}

impl DataControlHandler for Rwm {
    fn data_control_state(&mut self) -> &mut DataControlState {
        &mut self.protocols.data_control
    }
}

impl ExtDataControlHandler for Rwm {
    fn data_control_state(&mut self) -> &mut ExtDataControlState {
        &mut self.protocols.ext_data_control
    }
}

impl WaylandDndGrabHandler for Rwm {
    fn dnd_requested<S: Source>(&mut self, source: S, icon: Option<WlSurface>, seat: Seat<Self>, serial: Serial, kind: GrabType) {
        self.dnd_icon = icon.map(|surface| DndIcon {
            surface,
            offset: Point::default(),
        });
        match kind {
            GrabType::Pointer => {
                let pointer = self.pointer.clone();
                if let Some(start) = pointer.grab_start_data() {
                    pointer.set_grab(
                        self,
                        DnDGrab::new_pointer(&self.display.clone(), start, source, seat),
                        serial,
                        Focus::Keep,
                    );
                }
            }
            GrabType::Touch => {
                if let Some(touch) = seat.get_touch()
                    && let Some(start) = touch.grab_start_data()
                {
                    touch.set_grab(self, DnDGrab::new_touch(&self.display.clone(), start, source, seat), serial);
                }
            }
        }
    }
}

impl DndGrabHandler for Rwm {
    fn dropped(&mut self, _target: Option<DndTarget<'_, Self>>, _validated: bool, _seat: Seat<Self>, _location: Point<f64, Logical>) {
        self.dnd_icon = None;
        self.queue_redraw_all();
    }
}

impl InputMethodHandler for Rwm {
    fn new_popup(&mut self, surface: InputPopup) {
        if let Err(error) = self.popups.track_popup(PopupKind::from(surface)) {
            warn!(%error, "Could not track an input method popup");
        }
    }

    fn popup_repositioned(&mut self, _surface: InputPopup) {}

    fn dismiss_popup(&mut self, surface: InputPopup) {
        if let Some(parent) = surface.get_parent().map(|parent| parent.surface.clone()) {
            let _ = PopupManager::dismiss_popup(&parent, &PopupKind::from(surface));
        }
    }

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        self.windows
            .by_surface(parent)
            .map(|managed| managed.window.geometry())
            .unwrap_or_default()
    }
}

impl KeyboardShortcutsInhibitHandler for Rwm {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.protocols.shortcuts_inhibit
    }

    fn new_inhibitor(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        inhibitor.activate();
    }
}

impl PointerConstraintsHandler for Rwm {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        if pointer.current_focus().as_ref() == Some(surface) {
            with_pointer_constraint(surface, pointer, |constraint| {
                if let Some(constraint) = constraint {
                    constraint.activate();
                }
            });
        }
    }

    fn remove_constraint(&mut self, _surface: &WlSurface, pointer: &PointerHandle<Self>, removed: ConstraintRemove) {
        let hint = self.input.cursor_hint.take();
        if let (Some((surface, position)), ConstraintRemove::Destroyed(_)) = (hint, removed)
            && let Some(content) = self.windows.id_of(&surface).and_then(|id| self.content_rect(id))
        {
            let geometry = self
                .windows
                .by_surface(&surface)
                .map(|managed| managed.window.geometry().loc)
                .unwrap_or_default();
            pointer.set_location((content.loc - geometry).to_f64() + position);
            self.queue_redraw_all();
        }
    }

    fn cursor_position_hint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>, position: Point<f64, Logical>) {
        if with_pointer_constraint(surface, pointer, |constraint| {
            constraint.is_some_and(|constraint| constraint.is_active())
        }) {
            self.input.cursor_hint = Some((surface.clone(), position));
        }
    }
}

impl XdgActivationHandler for Rwm {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.protocols.xdg_activation
    }

    fn token_created(&mut self, _token: XdgActivationToken, _data: XdgActivationTokenData) -> bool {
        true
    }

    /// Focuses a window if the request follows from something the user did, and highlights it otherwise.
    fn request_activation(&mut self, _token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        let Some(id) = self.windows.id_of(&surface) else {
            return;
        };
        let last_input = [self.keyboard.last_enter(), self.pointer.last_enter()];
        let is_recent = data.timestamp.elapsed().as_secs() < ACTIVATION_TOKEN_SECONDS;
        let follows_input = data
            .serial
            .as_ref()
            .is_some_and(|(serial, _)| last_input.iter().flatten().any(|last| serial.is_no_older_than(last)));
        if is_recent && follows_input {
            self.focus_window(Some(id));
        } else {
            self.mark_attention(id);
        }
    }
}

impl Rwm {
    pub fn mark_attention(&mut self, id: u64) {
        if self.windows.focused != Some(id)
            && let Some(managed) = self.windows.get_mut(id)
        {
            managed.needs_attention = true;
            self.shell.needs_update = true;
        }
    }
}

impl FractionalScaleHandler for Rwm {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        let output = self
            .windows
            .id_of(&root)
            .and_then(|id| self.output_of(id))
            .or_else(|| self.active_output());
        if let Some(output) = output {
            with_states(&surface, |states| {
                with_fractional_scale(states, |scale| scale.set_preferred_scale(output.current_scale().fractional_scale()));
            });
        }
    }
}

impl SecurityContextHandler for Rwm {
    fn context_created(&mut self, source: SecurityContextListenerSource, context: SecurityContext) {
        let is_listening = self.handle.insert_source(source, move |stream, _, state| {
            let client = ClientState {
                security_context: Some(context.clone()),
                ..ClientState::default()
            };
            if let Err(error) = state.display.insert_client(stream, Arc::new(client)) {
                warn!(%error, "A sandboxed program could not connect");
            }
        });
        if let Err(error) = is_listening {
            warn!(%error, "Could not listen for a sandboxed program");
        }
    }
}

impl DmabufHandler for Rwm {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.protocols.dmabuf
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        if self.backend.import_dmabuf(&dmabuf) {
            let _ = notifier.successful::<Self>();
        } else {
            notifier.failed();
        }
    }

    fn new_surface_feedback(&mut self, _surface: &WlSurface, _global: &DmabufGlobal) -> Option<DmabufFeedback> {
        None
    }
}

impl DrmSyncobjHandler for Rwm {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.protocols.syncobj.as_mut()
    }
}

impl IdleNotifierHandler for Rwm {
    fn idle_notifier_state(&mut self) -> &mut IdleNotifierState<Self> {
        &mut self.protocols.idle_notifier
    }
}

impl IdleInhibitHandler for Rwm {
    fn inhibit(&mut self, surface: WlSurface) {
        self.idle.inhibitors.insert(surface);
        self.update_idle_inhibition();
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.idle.inhibitors.remove(&surface);
        self.update_idle_inhibition();
    }
}

impl ShmHandler for Rwm {
    fn shm_state(&self) -> &ShmState {
        &self.protocols.shm
    }
}

impl XdgForeignHandler for Rwm {
    fn xdg_foreign_state(&mut self) -> &mut XdgForeignState {
        &mut self.protocols.xdg_foreign
    }
}

impl OutputHandler for Rwm {}

impl TextInputActivation for Rwm {}
