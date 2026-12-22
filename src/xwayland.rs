//! Support for X11 programs through Xwayland.

use std::{os::unix::io::OwnedFd, process::Stdio};

use smithay::{
    desktop::{Space, Window},
    input::{Seat, pointer::CursorIcon},
    reexports::wayland_server::{Client, protocol::wl_surface::WlSurface},
    utils::{Logical, Point, Rectangle, Size},
    wayland::{
        selection::{
            SelectionTarget,
            data_device::{
                clear_data_device_selection, current_data_device_selection_userdata, request_data_device_client_selection,
                set_data_device_selection,
            },
            primary_selection::{
                clear_primary_selection, current_primary_selection_userdata, request_primary_client_selection, set_primary_selection,
            },
        },
        xwayland_keyboard_grab::{XWaylandKeyboardGrab, XWaylandKeyboardGrabHandler},
        xwayland_shell::{XWaylandShellHandler, XWaylandShellState},
    },
    xwayland::{
        X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler,
        xwm::{Reorder, ResizeEdge, WmWindowProperty, XwmId},
    },
};
use tracing::{debug, error, warn};

use crate::{apps::find_program, clipboard::ClipboardSource, focus::KeyboardFocus, state::Rwm, ui::frame::Sides, windows::Placement};

/// Menus and tooltips of X11 programs are shown above everything else.
const POPUP_LAYER: u8 = 200;

#[derive(Default)]
pub struct Xwayland {
    pub wm: Option<X11Wm>,
    /// The connection of Xwayland to this desktop.
    pub client: Option<Client>,
    /// Number that X11 programs connect to.
    pub display_number: Option<u32>,
}

impl Xwayland {
    /// Orders the X11 windows as they are on the screen, so clicks reach the window that is in front.
    pub fn match_stacking(&mut self, space: &Space<Window>) {
        let surfaces: Vec<_> = space.elements().filter_map(Window::x11_surface).collect();
        if let Some(wm) = &mut self.wm
            && let Err(error) = wm.update_stacking_order_upwards(surfaces.into_iter())
        {
            warn!(%error, "Could not order the X11 windows");
        }
    }

    pub fn offer_selection(&mut self, target: SelectionTarget, mime_types: Option<Vec<String>>) {
        if let Some(wm) = &mut self.wm
            && let Err(error) = wm.new_selection(target, mime_types)
        {
            warn!(%error, "Could not share the clipboard with X11 programs");
        }
    }

    pub fn send_selection(&mut self, target: SelectionTarget, mime_type: String, fd: OwnedFd) {
        if let Some(wm) = &mut self.wm
            && let Err(error) = wm.send_selection(target, mime_type, fd)
        {
            warn!(%error, "Could not read the clipboard of an X11 program");
        }
    }
}

impl Rwm {
    pub fn start_xwayland(&mut self) {
        if find_program("Xwayland").is_none() {
            debug!("Xwayland is not installed, so X11 programs will not run");
            self.session_ready();
            return;
        }
        let no_variables = std::iter::empty::<(String, String)>();
        let no_arguments = std::iter::empty::<String>();
        let started = XWayland::spawn(
            &self.display,
            None,
            no_variables,
            no_arguments,
            true,
            Stdio::null(),
            Stdio::null(),
            |_| (),
        );
        let (xwayland, client) = match started {
            Ok(started) => started,
            Err(error) => {
                error!(%error, "Could not start Xwayland");
                self.session_ready();
                return;
            }
        };
        let is_watched = self.handle.insert_source(xwayland, move |event, _, state| match event {
            XWaylandEvent::Ready {
                x11_socket,
                display_number,
            } => match X11Wm::start_wm(state.handle.clone(), &state.display, x11_socket, client.clone()) {
                Ok(wm) => state.xwayland_ready(wm, display_number, client.clone()),
                Err(error) => {
                    error!(%error, "Could not manage X11 windows");
                    state.session_ready();
                }
            },
            XWaylandEvent::Error => {
                error!("Xwayland stopped while starting");
                state.session_ready();
            }
        });
        if let Err(error) = is_watched {
            error!(%error, "Could not watch Xwayland");
        }
    }

    fn xwayland_ready(&mut self, wm: X11Wm, display_number: u32, client: Client) {
        self.xwayland.wm = Some(wm);
        self.xwayland.display_number = Some(display_number);
        self.prepare_x11_scale(&client);
        self.xwayland.client = Some(client);
        self.session_ready();
    }

    /// Sets the pointer that X11 programs show until they choose one.
    pub fn set_x11_pointer(&mut self, scale: f64) {
        let picture = self.cursors.picture(CursorIcon::Default, scale, &self.shell.painter.icons);
        let size = Size::from((picture.image.width as u16, picture.image.height as u16));
        let hotspot = Point::from((picture.image.xhot as u16, picture.image.yhot as u16));
        if let Some(wm) = &mut self.xwayland.wm
            && let Err(error) = wm.set_cursor(&picture.image.pixels_rgba, size, hotspot)
        {
            warn!(%error, "Could not set the X11 pointer picture");
        }
    }

    fn x11_window_id(&self, surface: &X11Surface) -> Option<u64> {
        self.windows
            .list
            .iter()
            .find(|managed| managed.window.x11_surface() == Some(surface))
            .map(|managed| managed.id)
    }

    /// Finds a menu or tooltip of an X11 program. Those are not in the window list.
    fn x11_popup(&self, surface: &X11Surface) -> Option<Window> {
        self.space.elements().find(|window| window.x11_surface() == Some(surface)).cloned()
    }
}

fn wants_frame(surface: &X11Surface) -> bool {
    !surface.is_decorated()
}

impl XWaylandShellHandler for Rwm {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.protocols.xwayland_shell
    }
}

impl XWaylandKeyboardGrabHandler for Rwm {
    /// Leaves the focus alone because Xwayland already sends grabbed keys to the right X11 program.
    fn grab(&mut self, _surface: WlSurface, _seat: Seat<Self>, _grab: XWaylandKeyboardGrab<Self>) {}

    fn keyboard_focus_for_xsurface(&self, surface: &WlSurface) -> Option<KeyboardFocus> {
        let managed = self.windows.by_surface(surface)?;
        managed.window.x11_surface().cloned().map(KeyboardFocus::X11)
    }
}

impl XwmHandler for Rwm {
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xwayland
            .wm
            .as_mut()
            .expect("X11 events only arrive while its window manager runs")
    }

    fn new_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn new_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn map_window_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Err(error) = surface.set_mapped(true) {
            warn!(%error, "Could not show an X11 window");
            return;
        }
        let is_decorated = wants_frame(&surface);
        let window = Window::new_x11_window(surface);
        let id = self.manage_window(window, is_decorated);
        self.map_window(id);
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, surface: X11Surface) {
        let position = surface.last_configure().loc;
        let window = Window::new_x11_window(surface);
        window.override_z_index(POPUP_LAYER);
        self.space.map_element(window, position, false);
        self.queue_redraw_all();
    }

    fn unmapped_window(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(id) = self.x11_window_id(&surface) {
            self.forget_window(id);
            let _ = surface.set_mapped(false);
        } else if let Some(popup) = self.x11_popup(&surface) {
            self.space.unmap_elem(&popup);
            self.queue_redraw_all();
        }
    }

    fn destroyed_window(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(id) = self.x11_window_id(&surface) {
            self.forget_window(id);
        }
    }

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        surface: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        width: Option<u32>,
        height: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        let mut wanted = surface.last_configure();
        let id = self.x11_window_id(&surface);
        let is_fixed = id
            .and_then(|id| self.windows.get(id))
            .is_some_and(|managed| managed.placement != Placement::Normal);
        if !is_fixed {
            wanted.size.w = width.map_or(wanted.size.w, |width| width as i32);
            wanted.size.h = height.map_or(wanted.size.h, |height| height as i32);
            if id.is_none() {
                wanted.loc = (x.unwrap_or(wanted.loc.x), y.unwrap_or(wanted.loc.y)).into();
            }
        }
        let _ = surface.configure(wanted);
        self.shell.needs_update = true;
        self.queue_redraw_all();
    }

    fn configure_notify(&mut self, _xwm: XwmId, surface: X11Surface, geometry: Rectangle<i32, Logical>, _above: Option<u32>) {
        if self.x11_window_id(&surface).is_none()
            && let Some(popup) = self.x11_popup(&surface)
        {
            self.space.relocate_element(&popup, geometry.loc);
            self.queue_redraw_all();
        }
    }

    fn property_notify(&mut self, _xwm: XwmId, surface: X11Surface, property: WmWindowProperty) {
        let Some(id) = self.x11_window_id(&surface) else {
            return;
        };
        match property {
            WmWindowProperty::Title | WmWindowProperty::Class => self.update_window_names(id),
            WmWindowProperty::MotifHints => {
                if let Some(managed) = self.windows.get_mut(id) {
                    managed.is_decorated = wants_frame(&surface);
                }
                self.shell.needs_update = true;
            }
            _ => {}
        }
    }

    fn maximize_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(id) = self.x11_window_id(&surface) {
            self.set_placement(id, Placement::Maximized);
        }
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(id) = self.x11_window_id(&surface) {
            self.set_placement(id, Placement::Normal);
        }
    }

    fn fullscreen_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(id) = self.x11_window_id(&surface) {
            self.set_placement(id, Placement::Fullscreen);
        }
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(id) = self.x11_window_id(&surface) {
            self.leave_fullscreen(id);
        }
    }

    fn minimize_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(id) = self.x11_window_id(&surface) {
            self.minimize_window(id);
        }
    }

    fn unminimize_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        let id = self.x11_window_id(&surface);
        self.focus_window(id.or(self.windows.focused));
    }

    fn demands_attention_request(&mut self, _xwm: XwmId, surface: X11Surface) {
        if let Some(id) = self.x11_window_id(&surface) {
            self.mark_attention(id);
        }
    }

    fn active_window_request(&mut self, _xwm: XwmId, surface: X11Surface, _timestamp: u32, current: Option<X11Surface>) {
        let Some(id) = self.x11_window_id(&surface) else {
            return;
        };
        // Only the program in use may hand the focus to another window.
        let focused = self
            .windows
            .focused
            .and_then(|id| self.windows.get(id))
            .and_then(|managed| managed.window.x11_surface());
        if current.is_some() && focused == current.as_ref() {
            self.focus_window(Some(id));
        } else {
            self.mark_attention(id);
        }
    }

    fn resize_request(&mut self, _xwm: XwmId, surface: X11Surface, _button: u32, edge: ResizeEdge) {
        let sides = Sides {
            left: matches!(edge, ResizeEdge::Left | ResizeEdge::TopLeft | ResizeEdge::BottomLeft),
            right: matches!(edge, ResizeEdge::Right | ResizeEdge::TopRight | ResizeEdge::BottomRight),
            top: matches!(edge, ResizeEdge::Top | ResizeEdge::TopLeft | ResizeEdge::TopRight),
            bottom: matches!(edge, ResizeEdge::Bottom | ResizeEdge::BottomLeft | ResizeEdge::BottomRight),
        };
        if let Some(id) = self.x11_window_id(&surface)
            && self.pointer.is_grabbed()
        {
            self.start_client_resize(id, sides);
        }
    }

    fn move_request(&mut self, _xwm: XwmId, surface: X11Surface, _button: u32) {
        if let Some(id) = self.x11_window_id(&surface)
            && self.pointer.is_grabbed()
        {
            self.start_client_move(id);
        }
    }

    /// X11 programs may read the clipboard only while one of them is in use.
    fn allow_selection_access(&mut self, xwm: XwmId, _selection: SelectionTarget) -> bool {
        matches!(self.keyboard.current_focus(), Some(KeyboardFocus::X11(surface)) if surface.xwm_id() == Some(xwm))
    }

    fn send_selection(&mut self, _xwm: XwmId, selection: SelectionTarget, mime_type: String, fd: OwnedFd) {
        let own = match selection {
            SelectionTarget::Clipboard => current_data_device_selection_userdata(&self.seat).map(|source| source.clone()),
            SelectionTarget::Primary => None,
        };
        if let Some(source @ (ClipboardSource::Files(_) | ClipboardSource::Text(_))) = own {
            self.send_clipboard(selection, mime_type, fd, &source);
            return;
        }
        let sent = match selection {
            SelectionTarget::Clipboard => {
                request_data_device_client_selection(&self.seat, mime_type, fd).map_err(|error| error.to_string())
            }
            SelectionTarget::Primary => request_primary_client_selection(&self.seat, mime_type, fd).map_err(|error| error.to_string()),
        };
        if let Err(error) = sent {
            warn!(error, "Could not give the clipboard to an X11 program");
        }
    }

    fn new_selection(&mut self, _xwm: XwmId, selection: SelectionTarget, mime_types: Vec<String>) {
        match selection {
            SelectionTarget::Clipboard => {
                set_data_device_selection(&self.display, &self.seat, mime_types.clone(), ClipboardSource::X11);
                self.clipboard_changed(Some(mime_types));
            }
            SelectionTarget::Primary => set_primary_selection(&self.display, &self.seat, mime_types, ClipboardSource::X11),
        }
    }

    fn cleared_selection(&mut self, _xwm: XwmId, selection: SelectionTarget) {
        match selection {
            SelectionTarget::Clipboard if current_data_device_selection_userdata(&self.seat).is_some() => {
                self.clipboard_changed(None);
                clear_data_device_selection(&self.display, &self.seat);
            }
            SelectionTarget::Primary if current_primary_selection_userdata(&self.seat).is_some() => {
                clear_primary_selection(&self.display, &self.seat);
            }
            SelectionTarget::Clipboard | SelectionTarget::Primary => {}
        }
    }

    fn disconnected(&mut self, _xwm: XwmId) {
        self.xwayland = Xwayland::default();
    }
}
