//! The list of open windows and everything that moves, sizes or focuses them.

use smithay::{
    desktop::{Window, WindowSurface, layer_map_for_output},
    output::Output,
    reexports::{wayland_protocols::xdg::shell::server::xdg_toplevel, wayland_server::protocol::wl_surface::WlSurface},
    utils::{IsAlive, Logical, Point, SERIAL_COUNTER, Serial, Size},
    wayland::{
        compositor::with_states,
        seat::WaylandFocus,
        shell::xdg::{SurfaceCachedState, XdgToplevelSurfaceData},
    },
};
use tracing::warn;

use crate::{
    action::{Direction, SnapArea, WindowCommand, WindowId},
    arrange::{CASCADE_STEP_PX, CASCADE_STEPS},
    focus::KeyboardFocus,
    state::Rwm,
    ui::{
        canvas::Rect,
        frame::{Extents, Frame, FrameModel, FramePart, Sides},
        menu::keep_inside,
        taskbar::split_screen,
        theme::Theme,
    },
};

const MIN_CONTENT_PX: (i32, i32) = (140, 40);
const ON_TOP_LAYER: u8 = 100;
const NORMAL_LAYER: u8 = 30;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Placement {
    #[default]
    Normal,
    Maximized,
    Snapped(SnapArea),
    Fullscreen,
}

/// A position change that waits until the client has drawn its new size.
#[derive(Clone, Copy, Debug)]
enum Relocation {
    MoveTo {
        position: Point<i32, Logical>,
        after: Serial,
    },
    /// Keeps the sides that are not dragged in place. Ends after the given configure.
    Anchor {
        start: Rect,
        sides: Sides,
        until: Option<Serial>,
    },
}

pub struct ManagedWindow {
    pub id: WindowId,
    pub window: Window,
    pub title: String,
    pub app_id: String,
    pub icon: String,
    /// Whether the desktop draws the title bar, or the program draws its own.
    pub is_decorated: bool,
    pub is_mapped: bool,
    pub is_minimized: bool,
    pub is_on_top: bool,
    pub needs_attention: bool,
    pub placement: Placement,
    placement_before_fullscreen: Placement,
    /// Where the content goes when the window leaves a maximized or snapped state.
    normal_content: Option<Rect>,
    /// Last position, kept while the window is minimized.
    position: Point<i32, Logical>,
    relocation: Option<Relocation>,
    /// Size of the last picture, used to notice when the frame has to follow.
    drawn_size: Size<i32, Logical>,
    pub frame: Frame,
}

impl ManagedWindow {
    pub fn extents(&self, theme: Theme) -> Extents {
        match self.placement {
            _ if !self.is_decorated => Extents::default(),
            Placement::Fullscreen => Extents::default(),
            Placement::Maximized => Extents::maximized(theme),
            Placement::Normal | Placement::Snapped(_) => Extents::normal(theme),
        }
    }

    pub fn has_frame(&self) -> bool {
        self.is_decorated && self.placement != Placement::Fullscreen
    }

    pub fn is_surface(&self, surface: &WlSurface) -> bool {
        self.window.wl_surface().as_deref() == Some(surface)
    }

    /// Returns the smallest and largest size the program allows. Zero means no limit.
    fn size_limits(&self) -> (Size<i32, Logical>, Size<i32, Logical>) {
        match self.window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => with_states(toplevel.wl_surface(), |states| {
                let mut state = states.cached_state.get::<SurfaceCachedState>();
                (state.current().min_size, state.current().max_size)
            }),
            WindowSurface::X11(surface) => (surface.min_size().unwrap_or_default(), surface.max_size().unwrap_or_default()),
        }
    }

    pub fn can_resize(&self) -> bool {
        let (min, max) = self.size_limits();
        max.w == 0 || max.h == 0 || min != max
    }

    pub fn can_maximize(&self) -> bool {
        self.can_resize()
    }

    pub fn limit_size(&self, size: Size<i32, Logical>) -> Size<i32, Logical> {
        let (min, max) = self.size_limits();
        let limit = |value: i32, low: i32, high: i32, fallback: i32| {
            let low = low.max(fallback);
            if high > 0 {
                value.min(high.max(low)).max(low)
            } else {
                value.max(low)
            }
        };
        (
            limit(size.w, min.w, max.w, MIN_CONTENT_PX.0),
            limit(size.h, min.h, max.h, MIN_CONTENT_PX.1),
        )
            .into()
    }

    pub fn frame_model(&self, is_active: bool, pressed: Option<FramePart>, hovered: Option<FramePart>) -> FrameModel {
        FrameModel {
            title: self.title.clone(),
            icon: self.icon.clone(),
            is_active,
            is_maximized: self.placement == Placement::Maximized,
            can_maximize: self.can_maximize(),
            pressed,
            hovered,
        }
    }
}

#[derive(Default)]
pub struct Windows {
    /// In the order they were opened, which is also the taskbar order.
    pub list: Vec<ManagedWindow>,
    pub focused: Option<WindowId>,
    /// Most recently used first.
    recent: Vec<WindowId>,
    last_id: WindowId,
    cascade_step: i32,
    /// Windows that Show Desktop hid and will bring back.
    pub hidden_by_show_desktop: Vec<WindowId>,
    /// Surfaces whose program set an icon that applies at their next commit.
    pub icons_waiting_for_commit: Vec<WlSurface>,
}

impl Windows {
    pub fn get(&self, id: WindowId) -> Option<&ManagedWindow> {
        self.list.iter().find(|window| window.id == id)
    }

    pub fn get_mut(&mut self, id: WindowId) -> Option<&mut ManagedWindow> {
        self.list.iter_mut().find(|window| window.id == id)
    }

    pub fn by_surface(&self, surface: &WlSurface) -> Option<&ManagedWindow> {
        self.list.iter().find(|window| window.is_surface(surface))
    }

    pub fn by_window(&self, window: &Window) -> Option<&ManagedWindow> {
        self.list.iter().find(|managed| managed.window == *window)
    }

    pub fn id_of(&self, surface: &WlSurface) -> Option<WindowId> {
        self.by_surface(surface).map(|window| window.id)
    }

    /// Returns mapped windows, most recently used first.
    pub fn recent(&self) -> impl Iterator<Item = &ManagedWindow> {
        self.recent.iter().filter_map(|id| self.get(*id)).filter(|window| window.is_mapped)
    }

    pub fn taskbar(&self) -> impl Iterator<Item = &ManagedWindow> {
        self.list
            .iter()
            .filter(|window| window.is_mapped && !is_hidden_from_taskbar(&window.window))
    }
}

fn is_hidden_from_taskbar(window: &Window) -> bool {
    window.x11_surface().is_some_and(|surface| surface.is_skip_taskbar())
}

fn center(size: Size<i32, Logical>, area: Rect) -> Point<i32, Logical> {
    area.loc + Point::from(((area.size.w - size.w) / 2, (area.size.h - size.h) / 2))
}

pub fn snap_rect(area: Rect, snap: SnapArea) -> Rect {
    let (width, height) = (area.size.w / 2, area.size.h / 2);
    let (right_width, lower_height) = (area.size.w - width, area.size.h - height);
    let (x, y) = (area.loc.x, area.loc.y);
    let (corner, size) = match snap {
        SnapArea::Left => ((x, y), (width, area.size.h)),
        SnapArea::Right => ((x + width, y), (right_width, area.size.h)),
        SnapArea::TopLeft => ((x, y), (width, height)),
        SnapArea::TopRight => ((x + width, y), (right_width, height)),
        SnapArea::BottomLeft => ((x, y + height), (width, lower_height)),
        SnapArea::BottomRight => ((x + width, y + height), (right_width, lower_height)),
    };
    Rect::new(corner.into(), size.into())
}

/// Returns the content area while some sides follow the pointer.
pub fn resized(start: Rect, sides: Sides, moved: Point<i32, Logical>) -> Rect {
    let mut rect = start;
    if sides.left {
        rect.loc.x += moved.x;
        rect.size.w -= moved.x;
    } else if sides.right {
        rect.size.w += moved.x;
    }
    if sides.top {
        rect.loc.y += moved.y;
        rect.size.h -= moved.y;
    } else if sides.bottom {
        rect.size.h += moved.y;
    }
    rect
}

/// Returns the position that keeps the sides opposite to the dragged ones in place.
fn anchored(start: Rect, sides: Sides, size: Size<i32, Logical>) -> Point<i32, Logical> {
    let x = if sides.left {
        start.loc.x + start.size.w - size.w
    } else {
        start.loc.x
    };
    let y = if sides.top {
        start.loc.y + start.size.h - size.h
    } else {
        start.loc.y
    };
    (x, y).into()
}

impl Rwm {
    /// Starts tracking a window. It appears once the program has drawn something.
    pub fn manage_window(&mut self, window: Window, is_decorated: bool) -> WindowId {
        self.windows.last_id += 1;
        let id = self.windows.last_id;
        self.windows.list.push(ManagedWindow {
            id,
            window,
            title: String::new(),
            app_id: String::new(),
            icon: String::new(),
            is_decorated,
            is_mapped: false,
            is_minimized: false,
            is_on_top: false,
            needs_attention: false,
            placement: Placement::Normal,
            placement_before_fullscreen: Placement::Normal,
            normal_content: None,
            position: Point::default(),
            relocation: None,
            drawn_size: Size::default(),
            frame: Frame::default(),
        });
        id
    }

    /// Reads the title and icon of a window again.
    pub fn update_window_names(&mut self, id: WindowId) {
        let Some(managed) = self.windows.get_mut(id) else {
            return;
        };
        let (title, app_id) = match managed.window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => with_states(toplevel.wl_surface(), |states| {
                let Some(data) = states.data_map.get::<XdgToplevelSurfaceData>() else {
                    return Default::default();
                };
                let data = data.lock().unwrap();
                (data.title.clone().unwrap_or_default(), data.app_id.clone().unwrap_or_default())
            }),
            WindowSurface::X11(surface) => (surface.title(), surface.class()),
        };
        let app = self.shell.apps.for_window(&app_id);
        let program_icon = match managed.window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => crate::extensions::program_icon(toplevel.wl_surface()),
            WindowSurface::X11(_) => None,
        };
        managed.icon = program_icon.unwrap_or_else(|| app.map_or_else(|| app_id.to_lowercase(), |app| app.icon.clone()));
        let fallback = app.map_or_else(|| app_id.clone(), |app| app.name.clone());
        managed.title = if title.is_empty() { fallback } else { title };
        managed.app_id = app_id;
        self.shell.needs_update = true;
    }

    /// Puts a window on screen for the first time.
    pub fn map_window(&mut self, id: WindowId) {
        self.start_finished();
        self.update_window_names(id);
        let Some(output) = self.active_output() else {
            warn!("A window opened while no screen was connected");
            return;
        };
        let area = self.work_area(&output);
        let parent = self.windows.get(id).and_then(|managed| self.parent_of(managed));
        let parent_rect = parent.and_then(|parent| self.frame_rect(parent));
        let cascade = self.windows.cascade_step;
        let Some(managed) = self.windows.get_mut(id) else {
            return;
        };
        let wanted_placement = managed.placement;
        managed.placement = Placement::Normal;
        let extents = managed.extents(self.shell.painter.theme);
        let requested = managed.window.geometry();
        let room = extents.within(area).size;
        let size = Size::from((requested.size.w.min(room.w), requested.size.h.min(room.h)));
        let frame_size = extents.around(Rect::from_size(size)).size;
        let corner = match parent_rect {
            Some(parent) => center(frame_size, parent),
            None => center(frame_size, area) + Point::from((1, 1)).upscale((cascade - CASCADE_STEPS / 2) * CASCADE_STEP_PX / 2),
        };
        let content = extents.within(keep_inside(Rect::new(corner, frame_size), area));
        managed.is_mapped = true;
        managed.position = content.loc;
        let window = managed.window.clone();
        if parent_rect.is_none() {
            self.windows.cascade_step = (cascade + 1) % CASCADE_STEPS;
        }
        window.override_z_index(NORMAL_LAYER);
        self.space.map_element(window, content.loc, false);
        if size != requested.size || requested.size.w == 0 {
            self.configure_content(id, content);
        }
        if let Some(surface) = self.windows.get(id).and_then(|managed| managed.window.x11_surface()) {
            let _ = surface.configure(content);
        }
        if wanted_placement != Placement::Normal {
            self.set_placement(id, wanted_placement);
        }
        self.focus_window(Some(id));
    }

    /// Removes a window from the screen. The program may show it again later.
    pub fn unmap_window(&mut self, id: WindowId) {
        let Some(managed) = self.windows.get_mut(id) else {
            return;
        };
        managed.is_mapped = false;
        managed.is_minimized = false;
        managed.placement = Placement::Normal;
        managed.normal_content = None;
        managed.relocation = None;
        managed.frame.hide();
        let window = managed.window.clone();
        self.space.unmap_elem(&window);
        self.windows.recent.retain(|recent| *recent != id);
        self.windows.hidden_by_show_desktop.retain(|hidden| *hidden != id);
        self.drag_window_gone(id);
        self.shell.window_gone(id);
        if self.windows.focused == Some(id) {
            self.windows.focused = None;
            self.focus_next_window();
        }
        self.shell.needs_update = true;
        self.queue_redraw_all();
    }

    pub fn forget_window(&mut self, id: WindowId) {
        self.unmap_window(id);
        self.windows.list.retain(|window| window.id != id);
    }

    /// Focuses the window used before the current one.
    pub fn focus_next_window(&mut self) {
        let next = self.windows.recent().find(|window| !window.is_minimized).map(|window| window.id);
        self.focus_window(next);
    }

    /// Raises and activates a window. None gives the keyboard to the desktop.
    pub fn focus_window(&mut self, id: Option<WindowId>) {
        let id = id.filter(|id| self.windows.get(*id).is_some_and(|window| window.is_mapped));
        if let Some(id) = id {
            self.show_minimized(id);
            self.raise_window(id);
            self.windows.recent.retain(|recent| *recent != id);
            self.windows.recent.insert(0, id);
            self.windows.hidden_by_show_desktop.clear();
            if let Some(managed) = self.windows.get_mut(id) {
                managed.needs_attention = false;
            }
        }
        self.windows.focused = id;
        for managed in self.windows.list.iter().filter(|window| window.is_mapped) {
            if managed.window.set_activated(Some(managed.id) == id)
                && let Some(toplevel) = managed.window.toplevel()
            {
                toplevel.send_pending_configure();
            }
        }
        self.update_keyboard_focus();
        self.input.is_pointer_focus_stale = true;
        self.shell.needs_update = true;
    }

    /// Gives the keyboard to whatever should have it now.
    pub fn update_keyboard_focus(&mut self) {
        let focus = self.wanted_keyboard_focus();
        let keyboard = self.keyboard.clone();
        if keyboard.current_focus() != focus {
            keyboard.set_focus(self, focus, SERIAL_COUNTER.next_serial());
        }
    }

    fn wanted_keyboard_focus(&self) -> Option<KeyboardFocus> {
        if self.lock.is_locked() {
            return self.lock.focus_surface(self.active_output().as_ref()).map(KeyboardFocus::Surface);
        }
        if let Some(layer) = self.keyboard_layer() {
            return Some(KeyboardFocus::Surface(layer));
        }
        if self.shell.has_active_dialog() {
            return None;
        }
        let window = &self.windows.get(self.windows.focused?)?.window;
        match window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => Some(KeyboardFocus::Surface(toplevel.wl_surface().clone())),
            WindowSurface::X11(surface) => Some(KeyboardFocus::X11(surface.clone())),
        }
    }

    fn raise_window(&mut self, id: WindowId) {
        let Some(managed) = self.windows.get(id) else {
            return;
        };
        let window = managed.window.clone();
        self.space.raise_element(&window, false);
        // Dialogs stay above the window they belong to.
        let children: Vec<_> = self
            .windows
            .list
            .iter()
            .filter(|child| child.is_mapped && self.parent_of(child) == Some(id))
            .collect();
        for child in children {
            self.space.raise_element(&child.window, false);
        }
        self.xwayland.match_stacking(&self.space);
        self.queue_redraw_all();
    }

    pub fn parent_of(&self, managed: &ManagedWindow) -> Option<WindowId> {
        let parent = match managed.window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => self.windows.id_of(&toplevel.parent()?),
            WindowSurface::X11(surface) => {
                let parent = surface.is_transient_for()?;
                let is_parent = |other: &&ManagedWindow| other.window.x11_surface().is_some_and(|surface| surface.window_id() == parent);
                self.windows.list.iter().find(is_parent).map(|other| other.id)
            }
        };
        parent.filter(|parent| *parent != managed.id)
    }

    /// Returns the content area of a window on the desktop.
    pub fn content_rect(&self, id: WindowId) -> Option<Rect> {
        let managed = self.windows.get(id).filter(|managed| managed.is_mapped)?;
        let position = self.space.element_location(&managed.window).unwrap_or(managed.position);
        Some(Rect::new(position, managed.window.geometry().size))
    }

    pub fn frame_rect(&self, id: WindowId) -> Option<Rect> {
        let theme = self.shell.painter.theme;
        Some(self.windows.get(id)?.extents(theme).around(self.content_rect(id)?))
    }

    /// Returns the part of a screen windows may cover when maximized.
    pub fn work_area(&self, output: &Output) -> Rect {
        let Some(screen) = self.space.output_geometry(output) else {
            return Rect::default();
        };
        let mut free = layer_map_for_output(output).non_exclusive_zone();
        free.loc += screen.loc;
        let (_, beside_taskbar) = split_screen(screen, &self.shell.painter);
        free.intersection(beside_taskbar).unwrap_or(beside_taskbar)
    }

    /// Returns the screen that shows most of a window.
    pub fn output_of(&self, id: WindowId) -> Option<Output> {
        let frame = self.frame_rect(id)?;
        let visible_area = |output: &&Output| {
            let shared = self.space.output_geometry(output).and_then(|screen| screen.intersection(frame));
            shared.map_or(0, |shared| i64::from(shared.size.w) * i64::from(shared.size.h))
        };
        let best = self.space.outputs().max_by_key(visible_area)?;
        Some(best.clone())
    }

    /// Asks a window to fill a content area.
    pub fn configure_content(&mut self, id: WindowId, content: Rect) {
        let Some(managed) = self.windows.get_mut(id) else {
            return;
        };
        let window = managed.window.clone();
        managed.relocation = None;
        match window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => {
                toplevel.with_pending_state(|state| state.size = Some(content.size));
                if managed.is_mapped
                    && let Some(after) = toplevel.send_pending_configure()
                {
                    managed.relocation = Some(Relocation::MoveTo {
                        position: content.loc,
                        after,
                    });
                    return;
                }
            }
            WindowSurface::X11(surface) => {
                if let Err(error) = surface.configure(content) {
                    warn!(%error, "Could not size an X11 window");
                }
            }
        }
        self.place_window(id, content.loc);
    }

    /// Moves a window without changing its size.
    pub fn place_window(&mut self, id: WindowId, position: Point<i32, Logical>) {
        let Some(managed) = self.windows.get_mut(id) else {
            return;
        };
        managed.position = position;
        let window = managed.window.clone();
        self.space.relocate_element(&window, position);
        self.shell.needs_update = true;
        if let Some(surface) = window.x11_surface() {
            // The window may not have drawn its newest size yet.
            let _ = surface.configure(Rect::new(position, surface.last_configure().size));
        }
        self.queue_redraw_all();
    }

    /// Applies position changes that waited for the program to draw.
    pub fn window_committed(&mut self, id: WindowId) {
        let Some(managed) = self.windows.get_mut(id) else {
            return;
        };
        let size = managed.window.geometry().size;
        if std::mem::replace(&mut managed.drawn_size, size) != size {
            self.shell.needs_update = true;
        }
        let Some(relocation) = managed.relocation else {
            return;
        };
        let Some(toplevel) = managed.window.toplevel() else {
            return;
        };
        let acknowledged = toplevel.with_cached_state(|state| state.last_acked.as_ref().map(|configure| configure.serial));
        let has_reached = |serial: Serial| acknowledged.is_some_and(|acknowledged| acknowledged.is_no_older_than(&serial));
        let position = match relocation {
            Relocation::MoveTo { after, .. } if !has_reached(after) => return,
            Relocation::MoveTo { position, .. } => {
                managed.relocation = None;
                position
            }
            Relocation::Anchor { start, sides, until } => {
                if until.is_some_and(has_reached) {
                    managed.relocation = None;
                }
                anchored(start, sides, managed.window.geometry().size)
            }
        };
        self.place_window(id, position);
    }

    /// Resizes a window while the user drags its border.
    pub fn resize_window(&mut self, id: WindowId, start: Rect, sides: Sides, moved: Point<i32, Logical>) {
        let Some(managed) = self.windows.get_mut(id) else {
            return;
        };
        let size = managed.limit_size(resized(start, sides, moved).size);
        match managed.window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => {
                managed.relocation = Some(Relocation::Anchor { start, sides, until: None });
                toplevel.with_pending_state(|state| {
                    state.states.set(xdg_toplevel::State::Resizing);
                    state.size = Some(size);
                });
                toplevel.send_pending_configure();
            }
            WindowSurface::X11(surface) => {
                let content = Rect::new(anchored(start, sides, size), size);
                let _ = surface.configure(content);
                self.place_window(id, content.loc);
            }
        }
    }

    pub fn finish_resize(&mut self, id: WindowId) {
        let Some(managed) = self.windows.get_mut(id) else {
            return;
        };
        let Some(toplevel) = managed.window.toplevel() else {
            return;
        };
        toplevel.with_pending_state(|state| {
            state.states.unset(xdg_toplevel::State::Resizing);
        });
        let serial = toplevel.send_pending_configure();
        if let Some(Relocation::Anchor { until, .. }) = &mut managed.relocation {
            *until = serial;
            if serial.is_none() {
                managed.relocation = None;
            }
        }
    }

    pub fn set_placement(&mut self, id: WindowId, placement: Placement) {
        let content = self.content_rect(id);
        let output = self.output_of(id).or_else(|| self.active_output());
        let (Some(output), Some(managed)) = (output, self.windows.get_mut(id)) else {
            return;
        };
        let previous = managed.placement;
        if !managed.is_mapped {
            // The window opens with this placement.
            managed.placement = placement;
            return;
        }
        if previous == Placement::Normal && placement != Placement::Normal {
            managed.normal_content = content;
        }
        if placement == Placement::Fullscreen && previous != Placement::Fullscreen {
            managed.placement_before_fullscreen = previous;
        }
        managed.placement = placement;
        let extents = managed.extents(self.shell.painter.theme);
        let normal_content = managed.normal_content;
        mark_placement(&managed.window, placement);
        let area = self.work_area(&output);
        let target = match placement {
            Placement::Fullscreen => self.space.output_geometry(&output),
            Placement::Maximized => Some(extents.within(area)),
            Placement::Snapped(snap) => Some(extents.within(snap_rect(area, snap))),
            Placement::Normal => normal_content.or(content),
        };
        if let Some(target) = target {
            self.configure_content(id, target);
        }
        self.shell.needs_update = true;
        self.queue_redraw_all();
    }

    pub fn leave_fullscreen(&mut self, id: WindowId) {
        if let Some(managed) = self.windows.get(id).filter(|managed| managed.placement == Placement::Fullscreen) {
            self.set_placement(id, managed.placement_before_fullscreen);
        }
    }

    /// Leaves a maximized or snapped state because the user started to drag the window.
    pub fn detach_for_move(&mut self, id: WindowId, pointer: Point<f64, Logical>) {
        let Some(current) = self.frame_rect(id) else {
            return;
        };
        let Some(managed) = self.windows.get_mut(id) else {
            return;
        };
        if matches!(managed.placement, Placement::Normal | Placement::Fullscreen) {
            return;
        }
        let size = managed
            .normal_content
            .map_or(managed.window.geometry().size, |content| content.size);
        let along_title = (pointer.x - f64::from(current.loc.x)) / f64::from(current.size.w.max(1));
        managed.placement = Placement::Normal;
        let extents = managed.extents(self.shell.painter.theme);
        let frame_size = extents.around(Rect::from_size(size)).size;
        let x = pointer.x - along_title * f64::from(frame_size.w);
        let content = extents.within(Rect::new((x.round() as i32, current.loc.y).into(), frame_size));
        managed.normal_content = None;
        mark_placement(&managed.window, Placement::Normal);
        self.configure_content(id, content);
        self.place_window(id, content.loc);
        if let Some(managed) = self.windows.get_mut(id) {
            managed.relocation = None;
        }
    }

    pub fn minimize_window(&mut self, id: WindowId) {
        let position = self.content_rect(id).map(|content| content.loc);
        let Some(managed) = self
            .windows
            .get_mut(id)
            .filter(|managed| managed.is_mapped && !managed.is_minimized)
        else {
            return;
        };
        managed.is_minimized = true;
        managed.position = position.unwrap_or(managed.position);
        let window = managed.window.clone();
        if let Some(surface) = window.x11_surface() {
            let _ = surface.set_hidden(true);
        }
        self.space.unmap_elem(&window);
        if self.windows.focused == Some(id) {
            self.windows.focused = None;
            self.focus_next_window();
        }
        self.shell.needs_update = true;
        self.queue_redraw_all();
    }

    fn show_minimized(&mut self, id: WindowId) {
        let Some(managed) = self.windows.get_mut(id).filter(|managed| managed.is_minimized) else {
            return;
        };
        managed.is_minimized = false;
        let (window, position) = (managed.window.clone(), managed.position);
        if let Some(surface) = window.x11_surface() {
            let _ = surface.set_hidden(false);
        }
        self.space.map_element(window, position, false);
    }

    pub fn close_window(&self, id: WindowId) {
        match self.windows.get(id).map(|managed| managed.window.underlying_surface()) {
            Some(WindowSurface::Wayland(toplevel)) => toplevel.send_close(),
            Some(WindowSurface::X11(surface)) => {
                let _ = surface.close();
            }
            None => {}
        }
    }

    pub fn run_window_command(&mut self, id: WindowId, command: WindowCommand) {
        let Some(managed) = self.windows.get(id) else {
            return;
        };
        let (placement, can_maximize, is_minimized) = (managed.placement, managed.can_maximize(), managed.is_minimized);
        match command {
            WindowCommand::Restore if is_minimized => self.focus_window(Some(id)),
            WindowCommand::Restore => self.set_placement(id, Placement::Normal),
            WindowCommand::Minimize => self.minimize_window(id),
            WindowCommand::ToggleMaximize if placement == Placement::Maximized => self.set_placement(id, Placement::Normal),
            WindowCommand::Maximize | WindowCommand::ToggleMaximize if can_maximize => {
                self.focus_window(Some(id));
                self.set_placement(id, Placement::Maximized);
            }
            WindowCommand::Snap(area) if can_maximize => self.set_placement(id, Placement::Snapped(area)),
            WindowCommand::Maximize | WindowCommand::ToggleMaximize | WindowCommand::Snap(_) => {}
            WindowCommand::ToggleOnTop => self.toggle_on_top(id),
            WindowCommand::Close => self.close_window(id),
        }
    }

    fn toggle_on_top(&mut self, id: WindowId) {
        let Some(managed) = self.windows.get_mut(id) else {
            return;
        };
        managed.is_on_top = !managed.is_on_top;
        managed
            .window
            .override_z_index(if managed.is_on_top { ON_TOP_LAYER } else { NORMAL_LAYER });
        self.focus_window(Some(id));
    }

    /// Moves the focused window between halves, quarters, maximized and minimized.
    pub fn snap_focused(&mut self, direction: Direction) {
        let Some(id) = self.windows.focused else {
            return;
        };
        let Some(managed) = self.windows.get(id) else {
            return;
        };
        let current = managed.placement;
        let next = next_placement(current, direction);
        match next {
            None => self.minimize_window(id),
            Some(Placement::Normal) => self.set_placement(id, Placement::Normal),
            Some(placement) if managed.can_maximize() => self.set_placement(id, placement),
            Some(_) => {}
        }
    }

    /// Removes windows whose program is gone.
    pub fn drop_dead_windows(&mut self) {
        let dead: Vec<_> = self
            .windows
            .list
            .iter()
            .filter(|managed| !managed.window.alive())
            .map(|managed| managed.id)
            .collect();
        for id in dead {
            self.forget_window(id);
        }
        self.windows.icons_waiting_for_commit.retain(|surface| surface.alive());
    }
}

fn mark_placement(window: &Window, placement: Placement) {
    match window.underlying_surface() {
        WindowSurface::Wayland(toplevel) => toplevel.with_pending_state(|state| {
            use xdg_toplevel::State;
            let tiled = [State::TiledLeft, State::TiledRight, State::TiledTop, State::TiledBottom];
            for flag in [State::Maximized, State::Fullscreen].into_iter().chain(tiled) {
                state.states.unset(flag);
            }
            match placement {
                Placement::Normal => {}
                Placement::Maximized => {
                    state.states.set(State::Maximized);
                }
                Placement::Fullscreen => {
                    state.states.set(State::Fullscreen);
                }
                Placement::Snapped(_) => {
                    for flag in tiled {
                        state.states.set(flag);
                    }
                }
            }
        }),
        WindowSurface::X11(surface) => {
            let _ = surface.set_maximized(placement == Placement::Maximized);
            let _ = surface.set_fullscreen(placement == Placement::Fullscreen);
        }
    }
}

/// Returns the placement after Win plus an arrow key. None means minimize.
fn next_placement(current: Placement, direction: Direction) -> Option<Placement> {
    use Placement::{Maximized, Normal, Snapped};
    use SnapArea::{BottomLeft, BottomRight, Left, Right, TopLeft, TopRight};
    let next = match (current, direction) {
        (Snapped(Left), Direction::Up) => Snapped(TopLeft),
        (Snapped(Left), Direction::Down) => Snapped(BottomLeft),
        (Snapped(Right), Direction::Up) => Snapped(TopRight),
        (Snapped(Right), Direction::Down) => Snapped(BottomRight),
        (Snapped(TopLeft | TopRight), Direction::Up) => Maximized,
        (Snapped(TopLeft), Direction::Down) | (Snapped(BottomLeft), Direction::Up) => Snapped(Left),
        (Snapped(TopRight), Direction::Down) | (Snapped(BottomRight), Direction::Up) => Snapped(Right),
        (Snapped(Right | TopRight | BottomRight), Direction::Left) | (Snapped(Left | TopLeft | BottomLeft), Direction::Right) => Normal,
        (_, Direction::Left) => Snapped(Left),
        (_, Direction::Right) => Snapped(Right),
        (_, Direction::Up) => Maximized,
        (Maximized, Direction::Down) => Normal,
        (_, Direction::Down) => return None,
    };
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect::new((0, 0).into(), (1001, 701).into())
    }

    #[test]
    fn snapped_halves_cover_the_whole_area() {
        let left = snap_rect(area(), SnapArea::Left);
        let right = snap_rect(area(), SnapArea::Right);
        assert_eq!(left.loc.x + left.size.w, right.loc.x);
        assert_eq!(right.loc.x + right.size.w, 1001);
    }

    #[test]
    fn resizing_from_the_top_left_keeps_the_bottom_right_corner() {
        let start = Rect::new((100, 100).into(), (400, 300).into());
        let sides = Sides {
            left: true,
            top: true,
            ..Sides::default()
        };
        assert_eq!(
            resized(start, sides, (10, 20).into()),
            Rect::new((110, 120).into(), (390, 280).into())
        );
        assert_eq!(anchored(start, sides, (350, 250).into()), Point::from((150, 150)));
    }

    #[test]
    fn arrow_keys_walk_through_the_placements() {
        use Placement::{Maximized, Normal, Snapped};
        assert_eq!(next_placement(Normal, Direction::Up), Some(Maximized));
        assert_eq!(next_placement(Maximized, Direction::Down), Some(Normal));
        assert_eq!(next_placement(Normal, Direction::Down), None);
        assert_eq!(
            next_placement(Snapped(SnapArea::Left), Direction::Up),
            Some(Snapped(SnapArea::TopLeft))
        );
        assert_eq!(next_placement(Snapped(SnapArea::Left), Direction::Right), Some(Normal));
    }
}
