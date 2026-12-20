//! What the pointer is over, and what clicking it does.

use std::time::{Duration, Instant};

use smithay::{
    backend::input::InputTime,
    desktop::{WindowSurfaceType, layer_map_for_output},
    input::pointer::{CursorIcon, MotionEvent},
    output::Output,
    reexports::{
        calloop::timer::{TimeoutAction, Timer},
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::shell::wlr_layer::Layer,
};
use tracing::warn;

use crate::{
    action::{Action, Page, WindowCommand, WindowId},
    clock,
    input::MouseButton,
    services::TrayClick,
    shell::drag::Drag,
    state::Rwm,
    ui::{
        desktop::Pick,
        flyout::{Flyout, FlyoutPart},
        frame::{FramePart, Sides, part_at},
        menu::Anchor,
        overlays::NotificationPart,
        start::{StartMenu, StartPart},
        taskbar::TaskbarPart,
    },
    ui::{
        gallery::{GalleryKind, GalleryPart},
        theme::Look,
    },
    windows::Placement,
};

const TOOLTIP_DELAY: Duration = Duration::from_millis(600);
const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(500);
const DOUBLE_CLICK_DISTANCE_PX: f64 = 8.0;
/// Fingers do not hit the same spot twice as well as a mouse does.
const DOUBLE_TAP_DISTANCE_PX: f64 = 28.0;
const VOLUME_SCROLL_PERCENT: i32 = 5;

/// What is under the pointer, from front to back.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Menu,
    /// None means a place between the parts of the Start menu.
    Start(Option<StartPart>),
    Flyout(FlyoutPart),
    Gallery(GalleryPart),
    Notification(u32, NotificationPart),
    Dialog(usize),
    Taskbar(TaskbarPart),
    Frame(WindowId, FramePart),
    Client {
        surface: WlSurface,
        position: Point<f64, Logical>,
        window: Option<WindowId>,
    },
    Desktop,
    Nothing,
}

/// The last press, used to notice double clicks.
pub struct LastClick {
    time: Instant,
    position: Point<f64, Logical>,
    target: Target,
}

/// The panel whose scroll bar thumb the pointer holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbOwner {
    Start,
    Flyout,
}

/// A scroll bar thumb the pointer holds and how far below its top it was grabbed.
pub struct HeldThumb {
    owner: ThumbOwner,
    grab_px: i32,
}

type SurfaceFocus = Option<(WlSurface, Point<f64, Logical>)>;

impl Rwm {
    pub fn target_at(&self, position: Point<f64, Logical>) -> Target {
        let Some(output) = self.space.output_under(position).next() else {
            return Target::Nothing;
        };
        if self.lock.is_locked() {
            let corner = self.space.output_geometry(output).unwrap_or_default().loc.to_f64();
            return self.lock.surface(output).map_or(Target::Nothing, |surface| Target::Client {
                surface: surface.clone(),
                position: corner,
                window: None,
            });
        }
        if let Some(open) = &self.shell.menu {
            return if open.menu.contains(position) {
                Target::Menu
            } else {
                Target::Nothing
            };
        }
        if let Some(part) = self.shell.gallery.as_ref().and_then(|gallery| gallery.part_at(position)) {
            return Target::Gallery(part);
        }
        if let Some(start) = self.shell.start.as_ref().filter(|start| start.contains(position)) {
            return Target::Start(start.part_at(position));
        }
        if let Some(flyout) = self.shell.flyout.as_ref().filter(|flyout| flyout.contains(position)) {
            return Target::Flyout(flyout.part_at(position));
        }
        for shown in &self.shell.notifications {
            if let Some(part) = shown.content.part_at(position) {
                return Target::Notification(shown.content.notification.id, part);
            }
        }
        if let Some(target) = self.layer_at(output, Layer::Overlay, position) {
            return target;
        }
        if !self.has_fullscreen_window(output) {
            if let Some(part) = self
                .shell
                .taskbars
                .get(&output.name())
                .and_then(|taskbar| taskbar.part_at(position))
            {
                return Target::Taskbar(part);
            }
            if let Some(target) = self.layer_at(output, Layer::Top, position) {
                return target;
            }
        }
        if let Some(index) = self.shell.dialogs.iter().rposition(|dialog| dialog.contains(position)) {
            return Target::Dialog(index);
        }
        let window = if self.shell.is_peeking { None } else { self.window_at(position) };
        window
            .or_else(|| self.layer_at(output, Layer::Bottom, position))
            .or_else(|| self.layer_at(output, Layer::Background, position))
            .unwrap_or(Target::Desktop)
    }

    fn layer_at(&self, output: &Output, layer: Layer, position: Point<f64, Logical>) -> Option<Target> {
        let corner = self.space.output_geometry(output)?.loc.to_f64();
        let layers = layer_map_for_output(output);
        layers.layers_on(layer).rev().find_map(|surface| {
            let origin = corner + layers.layer_geometry(surface)?.loc.to_f64();
            let (under, offset) = surface.surface_under(position - origin, WindowSurfaceType::ALL)?;
            Some(Target::Client {
                surface: under,
                position: origin + offset.to_f64(),
                window: None,
            })
        })
    }

    fn window_at(&self, position: Point<f64, Logical>) -> Option<Target> {
        for window in self.space.elements().rev() {
            let Some(content) = self.space.element_location(window) else {
                continue;
            };
            let managed = self.windows.by_window(window);
            let origin = (content - window.geometry().loc).to_f64();
            if let Some((surface, offset)) = window.surface_under(position - origin, WindowSurfaceType::ALL) {
                return Some(Target::Client {
                    surface,
                    position: origin + offset.to_f64(),
                    window: managed.map(|managed| managed.id),
                });
            }
            let Some(managed) = managed.filter(|managed| managed.has_frame()) else {
                continue;
            };
            let is_maximized = managed.placement == Placement::Maximized;
            let can_drag_borders = managed.can_resize() && managed.placement == Placement::Normal;
            let content = self.content_rect(managed.id)?;
            if let Some(part) = part_at(content, self.theme(), is_maximized, can_drag_borders, position) {
                return Some(Target::Frame(managed.id, part));
            }
        }
        None
    }

    /// Tells the program under the pointer that it moved. None means the desktop has the pointer.
    pub fn send_pointer_motion(&mut self, focus: SurfaceFocus, location: Point<f64, Logical>, time: InputTime) {
        let pointer = self.pointer.clone();
        pointer.motion(
            self,
            focus,
            &MotionEvent {
                location,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.frame(self);
    }

    /// Handles a new pointer position.
    pub fn pointer_moved(&mut self, position: Point<f64, Logical>, time: InputTime) {
        if self.input.drag.is_some() {
            self.send_pointer_motion(None, position, time);
            self.continue_drag(position);
            self.queue_redraw_all();
            return;
        }
        if self.thumb_moved(position) || self.slider_moved(position) {
            self.send_pointer_motion(None, position, time);
            self.queue_redraw_all();
            return;
        }
        let target = self.target_at(position);
        let focus = match &target {
            Target::Client { surface, position, .. } => Some((surface.clone(), *position)),
            _ => None,
        };
        self.send_pointer_motion(focus, position, time);
        let client_has_pointer = self.pointer.is_grabbed() && self.input.pressed.is_none();
        if client_has_pointer {
            self.cursors.desktop_icon = None;
        } else {
            self.shell_hovered(target, position);
        }
        self.queue_redraw_all();
    }

    /// Checks again what is under the pointer after something there changed.
    pub fn refresh_pointer_focus(&mut self) {
        self.pointer_moved(self.pointer.current_location(), InputTime::now());
    }

    fn shell_hovered(&mut self, target: Target, position: Point<f64, Logical>) {
        self.cursors.desktop_icon = match &target {
            Target::Client { .. } => None,
            Target::Frame(_, part) => Some(cursor_for(*part)),
            _ if self.shell.busy_until.is_some() => Some(CursorIcon::Progress),
            _ => Some(CursorIcon::Default),
        };
        let painter = self.shell.painter.clone();
        if let Some(open) = &mut self.shell.menu {
            open.menu.pointer_moved(&painter, position);
            self.shell.needs_update = true;
        }
        self.update_popup_hover(&target);
        let on_desktop = (target == Target::Desktop).then_some(position);
        self.shell.needs_update |= self.shell.desktop.hover(on_desktop);
        match self.input.pressed.clone() {
            Some(Target::Dialog(_)) => {
                if let Some(dialog) = self.shell.dialogs.last_mut() {
                    dialog.pointer_moved(position);
                    self.shell.needs_update = true;
                }
            }
            Some(pressed @ Target::Frame(id, part)) if part.is_button() => {
                self.shell.pressed_frame = (pressed == target).then_some((id, part));
                self.shell.needs_update = true;
            }
            Some(pressed @ Target::Taskbar(TaskbarPart::Task(id))) => {
                self.shell.pressed_task = (pressed == target).then_some(id);
                self.shell.needs_update = true;
            }
            _ => {}
        }
        let part = match target {
            Target::Gallery(_) => self.input.hovered_part,
            Target::Taskbar(part) if part != TaskbarPart::Empty => Some(part),
            _ => None,
        };
        if self.input.hovered_part != part {
            self.hide_hover();
            self.input.hovered_part = part;
            self.shell.needs_update = true;
            if part.is_some() && !self.shell.has_popup() {
                self.start_hover_timer();
            }
        }
    }

    /// Highlights what is under the pointer in the Start menu, the tray panel and title bars.
    fn update_popup_hover(&mut self, target: &Target) {
        let part = match target {
            Target::Gallery(part) => Some(*part),
            _ => None,
        };
        if let Some(gallery) = &mut self.shell.gallery {
            self.shell.needs_update |= gallery.hover(part);
        }
        let frame = match target {
            Target::Frame(id, part) if part.is_button() => Some((*id, *part)),
            _ => None,
        };
        if std::mem::replace(&mut self.shell.hovered_frame, frame) != frame {
            self.shell.needs_update = true;
        }
        if let (Some(start), Target::Start(part)) = (&mut self.shell.start, target)
            && part.is_some()
            && start.hovered() != *part
        {
            start.hover(*part);
            self.shell.needs_update = true;
        }
        if let (Some(flyout), Target::Flyout(part)) = (&mut self.shell.flyout, target)
            && flyout.hovered() != Some(*part)
        {
            flyout.hover(Some(*part));
            self.shell.needs_update = true;
        }
    }

    fn start_hover_timer(&mut self) {
        let timer = self.handle.insert_source(Timer::from_duration(TOOLTIP_DELAY), |_, (), state| {
            state.input.hover_timer = None;
            state.hover_timer_ended();
            TimeoutAction::Drop
        });
        self.input.hover_timer = timer.inspect_err(|error| warn!(%error, "No tooltip will be shown")).ok();
    }

    fn hover_timer_ended(&mut self) {
        let Some(part) = self.input.hovered_part else {
            return;
        };
        if part == TaskbarPart::ShowDesktop {
            self.shell.is_peeking = true;
            self.shell.needs_update = true;
            return;
        }
        if let TaskbarPart::Task(id) = part
            && self.show_preview(id)
        {
            return;
        }
        if let Some(text) = self.tooltip_text(part) {
            self.show_tooltip(text, part);
        }
    }

    fn tooltip_text(&self, part: TaskbarPart) -> Option<String> {
        match part {
            TaskbarPart::Start => Some("Start".to_owned()),
            TaskbarPart::Search => Some("Search".to_owned()),
            TaskbarPart::TaskView => Some("Task View".to_owned()),
            TaskbarPart::Notifications => Some("Notifications".to_owned()),
            TaskbarPart::Task(id) => self.windows.get(id).map(|managed| managed.title.clone()),
            TaskbarPart::Tray(index) => self.services.tray.get(index).map(|item| item.title.clone()),
            TaskbarPart::Pin(index) => self.taskbar_pins().get(index).map(|pin| pin.name.clone()),
            TaskbarPart::Status(name) => self.status_text(name),
            TaskbarPart::Clock => Some(clock::date_label()),
            TaskbarPart::ShowDesktop | TaskbarPart::Empty => None,
        }
    }

    fn status_text(&self, name: &str) -> Option<String> {
        let text = match status_page(name)? {
            Page::Sound => match self.services.sound.speakers? {
                level if level.is_muted => "Muted".to_owned(),
                level => format!("Volume: {}%", level.percent),
            },
            Page::Power if name == "awake" => "Sleep and screen locking are blocked".to_owned(),
            Page::Power => self.services.battery?.description(),
            Page::Network => self.services.network.description(),
            Page::Bluetooth => {
                let devices = self.services.bluetooth.devices.iter().filter(|device| device.is_connected);
                let names: Vec<&str> = devices.map(|device| device.name.as_str()).collect();
                if names.is_empty() {
                    "Bluetooth".to_owned()
                } else {
                    names.join("\n")
                }
            }
            Page::Clipboard => "Clipboard".to_owned(),
            Page::Notifications => "Notifications".to_owned(),
            Page::Display | Page::Quick | Page::Calendar => "Display".to_owned(),
        };
        Some(text)
    }

    /// Shows text next to a part of the taskbar.
    pub fn show_tooltip(&mut self, text: String, part: TaskbarPart) {
        let Some(output) = self.active_output().filter(|_| !text.is_empty()) else {
            return;
        };
        let area = self.work_area(&output);
        let Some(taskbar) = self.shell.taskbars.get(&output.name()) else {
            return;
        };
        let Some(rect) = taskbar.part_rect(part) else {
            return;
        };
        let anchor = rect.loc + Point::from((rect.size.w / 2, 0));
        let painter = self.shell.painter.clone();
        self.shell
            .tooltip
            .show(&painter, text, anchor, area, output.current_scale().fractional_scale());
        self.shell.needs_update = true;
        self.queue_redraw_all();
    }

    fn stop_hover_timer(&mut self) {
        if let Some(timer) = self.input.hover_timer.take() {
            self.handle.remove(timer);
        }
    }

    /// Removes the tooltip and stops peeking at the desktop.
    pub fn hide_hover(&mut self) {
        self.stop_hover_timer();
        self.input.hovered_part = None;
        self.shell.close_gallery(GalleryKind::Preview);
        let had_tooltip = self.shell.tooltip.panel.hide();
        let was_peeking = std::mem::take(&mut self.shell.is_peeking);
        self.shell.needs_update |= had_tooltip || was_peeking;
    }

    /// Handles a press. Returns whether the desktop used it.
    pub fn pointer_pressed(&mut self, button: MouseButton, position: Point<f64, Logical>) -> bool {
        let target = self.target_at(position);
        let is_double = self.is_double_click(button, position, &target);
        if !matches!(target, Target::Gallery(_)) {
            self.hide_hover();
        }
        if self.shell.has_popup() && !matches!(target, Target::Menu | Target::Start(_) | Target::Flyout(_) | Target::Gallery(_)) {
            return self.pressed_outside_popup(button, position);
        }
        if !matches!(
            target,
            Target::Dialog(_) | Target::Menu | Target::Start(_) | Target::Flyout(_) | Target::Notification(..) | Target::Taskbar(_)
        ) && self.shell.has_active_dialog()
        {
            self.shell.is_dialog_active = false;
            self.shell.needs_update = true;
        }
        match &target {
            Target::Client { window, .. } => return self.client_pressed(*window, button),
            Target::Dialog(index) => self.dialog_pressed(*index, button, position),
            Target::Taskbar(part) => self.taskbar_pressed(*part, button),
            Target::Frame(id, part) => self.frame_pressed(*id, *part, button, position, is_double),
            Target::Desktop => self.desktop_pressed(button, position, is_double),
            Target::Start(Some(StartPart::ScrollBar)) if button == MouseButton::Left => self.start_scroll_bar_pressed(position),
            Target::Flyout(part) if button == MouseButton::Left => self.flyout_pressed(*part, position),
            Target::Menu | Target::Start(_) | Target::Flyout(_) | Target::Gallery(_) | Target::Notification(..) | Target::Nothing => {}
        }
        self.input.pressed = Some(target);
        true
    }

    /// Closes the open menu. The press reaches what is under it, except on the button that opened the menu.
    fn pressed_outside_popup(&mut self, button: MouseButton, position: Point<f64, Logical>) -> bool {
        let had_start = self.start_is_open();
        let page = self.shell.flyout.as_ref().map(Flyout::page);
        let had_menu = self.shell.menu.is_some();
        self.shell.close_menu();
        if had_menu && matches!(self.target_at(position), Target::Start(_) | Target::Flyout(_)) {
            return self.pointer_pressed(button, position);
        }
        self.close_popups();
        let is_opener = match self.target_at(position) {
            Target::Taskbar(TaskbarPart::Start | TaskbarPart::Search) => had_start,
            Target::Taskbar(TaskbarPart::Status(name)) => page.is_some() && self.page_for_status(name) == page,
            Target::Taskbar(TaskbarPart::Clock) => page == Some(self.clock_page()),
            Target::Taskbar(TaskbarPart::Notifications) => page == Some(Page::Notifications),
            _ => false,
        };
        if is_opener {
            self.input.pressed = Some(Target::Nothing);
            return true;
        }
        self.pointer_pressed(button, position)
    }

    fn is_double_click(&mut self, button: MouseButton, position: Point<f64, Logical>, target: &Target) -> bool {
        let last = self.input.last_click.take();
        if button != MouseButton::Left {
            return false;
        }
        let max_distance = if self.input.shell_touch.is_some() {
            DOUBLE_TAP_DISTANCE_PX
        } else {
            DOUBLE_CLICK_DISTANCE_PX
        };
        let is_double = last.is_some_and(|last| {
            let distance = (position.x - last.position.x).hypot(position.y - last.position.y);
            last.time.elapsed() < DOUBLE_CLICK_TIME && distance < max_distance && last.target == *target
        });
        if !is_double {
            self.input.last_click = Some(LastClick {
                time: Instant::now(),
                position,
                target: target.clone(),
            });
        }
        is_double
    }

    /// Focuses the window. With the Super key held, the press moves or resizes it instead.
    fn client_pressed(&mut self, window: Option<WindowId>, button: MouseButton) -> bool {
        let Some(id) = window.filter(|_| !self.lock.is_locked()) else {
            return false;
        };
        if self.windows.focused == Some(id) {
            self.update_keyboard_focus();
        } else {
            self.focus_window(Some(id));
        }
        if !self.keyboard.modifier_state().logo || self.are_shortcuts_inhibited() {
            return false;
        }
        match button {
            MouseButton::Left => self.start_move(id),
            MouseButton::Right => self.start_resize(id, self.nearest_corner(id)),
            MouseButton::Middle | MouseButton::Other => return false,
        }
        self.input.pressed = Some(Target::Nothing);
        true
    }

    fn nearest_corner(&self, id: WindowId) -> Sides {
        let content = self.content_rect(id).unwrap_or_default();
        let from_corner = self.pointer.current_location() - content.loc.to_f64();
        let is_left = from_corner.x < f64::from(content.size.w) / 2.0;
        let is_top = from_corner.y < f64::from(content.size.h) / 2.0;
        Sides {
            left: is_left,
            right: !is_left,
            top: is_top,
            bottom: !is_top,
        }
    }

    fn dialog_pressed(&mut self, index: usize, button: MouseButton, position: Point<f64, Logical>) {
        let dialog = self.shell.dialogs.remove(index);
        self.shell.dialogs.push(dialog);
        if !self.shell.is_dialog_active {
            self.activate_dialog();
        }
        if button == MouseButton::Left
            && let Some(dialog) = self.shell.dialogs.last_mut()
        {
            let event = dialog.pointer_pressed(position);
            self.handle_dialog_event(event);
        }
    }

    fn taskbar_pressed(&mut self, part: TaskbarPart, button: MouseButton) {
        match (part, button) {
            (TaskbarPart::Start | TaskbarPart::Search, MouseButton::Left) => self.toggle_start_menu(),
            (TaskbarPart::Task(id), MouseButton::Left) => {
                self.shell.pressed_task = Some(id);
                self.shell.needs_update = true;
            }
            _ => {}
        }
        if button == MouseButton::Left
            && let Some(app) = self.pinned_app_at(part)
        {
            let start = self.pointer.current_location();
            self.input.drag = Some(Drag::Pin {
                app,
                start,
                has_moved: false,
            });
        }
    }

    fn frame_pressed(&mut self, id: WindowId, part: FramePart, button: MouseButton, position: Point<f64, Logical>, is_double: bool) {
        if part != FramePart::Minimize {
            self.focus_window(Some(id));
        }
        match (part, button) {
            (FramePart::Border(sides), MouseButton::Left) => self.start_resize(id, sides),
            (FramePart::Icon, MouseButton::Left) if is_double => self.close_window(id),
            (FramePart::Icon, MouseButton::Left) => {
                if let Some(content) = self.content_rect(id) {
                    self.open_window_menu(id, content.loc);
                }
            }
            (FramePart::Title, MouseButton::Left) if is_double => self.run_window_command(id, WindowCommand::ToggleMaximize),
            (FramePart::Title, MouseButton::Left) => self.start_move(id),
            (FramePart::Minimize | FramePart::Maximize | FramePart::Close, MouseButton::Left) => {
                self.shell.pressed_frame = Some((id, part));
            }
            (_, MouseButton::Right) => self.open_window_menu(id, position.to_i32_round()),
            _ => {}
        }
        self.shell.needs_update = true;
    }

    fn desktop_pressed(&mut self, button: MouseButton, position: Point<f64, Logical>, is_double: bool) {
        self.focus_window(None);
        let held = self.keyboard.modifier_state();
        let pick = match (button, held.ctrl, held.shift) {
            (MouseButton::Right, ..) => Pick::KeepIfSelected,
            (_, _, true) => Pick::Range,
            (_, true, false) => Pick::Toggle,
            _ => Pick::Only,
        };
        let icon = self.shell.desktop.select_at(position, pick);
        self.shell.needs_update = true;
        match (icon, button) {
            (Some(icon), MouseButton::Left) if is_double => self.perform(icon.action),
            (None, MouseButton::Left) => {
                self.shell.desktop.start_box(position, held.ctrl || held.shift);
                self.input.drag = Some(Drag::Select { start: position });
            }
            (None, MouseButton::Right) => self.open_desktop_menu(position.to_i32_round()),
            (Some(_), MouseButton::Right) => self.open_selection_menu(position.to_i32_round()),
            _ => {}
        }
    }

    /// Finishes what a press on the desktop started. Returns whether there was one.
    pub fn pointer_released(&mut self, button: MouseButton, position: Point<f64, Logical>) -> bool {
        let Some(pressed) = self.input.pressed.take() else {
            return false;
        };
        if matches!(self.input.drag, Some(Drag::Pin { has_moved: false, .. })) {
            // A pin that never moved was clicked.
            self.input.drag = None;
        }
        if self.input.drag.is_some() {
            self.finish_drag();
            self.shell.pressed_task = None;
            self.refresh_pointer_focus();
            return true;
        }
        self.slider_released();
        self.thumb_released();
        let target = self.target_at(position);
        self.shell.pressed_task = None;
        self.shell.pressed_frame = None;
        self.shell.needs_update = true;
        match pressed {
            // A menu also works by holding the button and letting go over an entry.
            _ if target == Target::Menu => self.menu_clicked(position),
            Target::Dialog(_) if button == MouseButton::Left => {
                if let Some(dialog) = self.shell.dialogs.last_mut() {
                    let event = dialog.pointer_released();
                    self.handle_dialog_event(event);
                }
            }
            Target::Start(Some(part)) if target == Target::Start(Some(part)) => self.start_clicked(part, button, position),
            Target::Flyout(part) if target == Target::Flyout(part) && button == MouseButton::Left => self.flyout_clicked(part),
            Target::Gallery(part) if target == Target::Gallery(part) => self.gallery_clicked(part, button),
            Target::Notification(id, part) if target == Target::Notification(id, part) => self.notification_clicked(id, part),
            Target::Taskbar(part) if target == Target::Taskbar(part) => self.taskbar_clicked(part, button, position),
            Target::Frame(id, part) if target == Target::Frame(id, part) && button == MouseButton::Left => match part {
                FramePart::Minimize => self.run_window_command(id, WindowCommand::Minimize),
                FramePart::Maximize => self.run_window_command(id, WindowCommand::ToggleMaximize),
                FramePart::Close => self.close_window(id),
                FramePart::Title | FramePart::Icon | FramePart::Border(_) => {}
            },
            _ => {}
        }
        self.refresh_pointer_focus();
        true
    }

    fn taskbar_clicked(&mut self, part: TaskbarPart, button: MouseButton, position: Point<f64, Logical>) {
        let place = Point::from((
            position.x.round() as i32,
            self.part_corner(part).map_or(position.y as i32, |corner| corner.y),
        ));
        match (part, button) {
            (TaskbarPart::Task(id), MouseButton::Left) => self.toggle_task(id),
            (TaskbarPart::Task(id), MouseButton::Middle) => self.close_window(id),
            (TaskbarPart::Task(id), MouseButton::Right) => self.open_task_menu(id, place),
            (TaskbarPart::Pin(index), MouseButton::Left | MouseButton::Right) => {
                let Some(pin) = self.taskbar_pins().into_iter().nth(index) else {
                    return;
                };
                if button == MouseButton::Left {
                    self.launch_app(&pin.id);
                } else {
                    self.open_app_menu(&pin.id, Anchor::Above(place));
                }
            }
            (TaskbarPart::Status(name), MouseButton::Left | MouseButton::Right) => {
                if let Some(page) = self.page_for_status(name) {
                    self.toggle_page(page);
                }
            }
            (TaskbarPart::Start, MouseButton::Right) => self.open_start_button_menu(place),
            (TaskbarPart::Status(name), MouseButton::Middle) if status_page(name) == Some(Page::Sound) => self.perform(Action::ToggleMute),
            (TaskbarPart::Tray(index), _) => {
                let click = match button {
                    MouseButton::Right => TrayClick::Menu,
                    MouseButton::Middle => TrayClick::Secondary,
                    MouseButton::Left | MouseButton::Other => TrayClick::Primary,
                };
                self.services.click_tray(index, click, position.to_i32_round());
            }
            (TaskbarPart::TaskView, MouseButton::Left) => self.toggle_task_view(),
            (TaskbarPart::Clock, MouseButton::Left) => self.toggle_page(self.clock_page()),
            (TaskbarPart::Notifications, MouseButton::Left) => self.toggle_page(Page::Notifications),
            (TaskbarPart::ShowDesktop, MouseButton::Left) => self.toggle_show_desktop(),
            (TaskbarPart::Clock | TaskbarPart::Empty, MouseButton::Right) => self.open_taskbar_menu(place),
            _ => {}
        }
    }

    /// Returns the page a tray icon opens, which is the same one for most icons of the Windows 11 look.
    fn page_for_status(&self, name: &str) -> Option<Page> {
        let page = status_page(name)?;
        let is_grouped = !matches!(page, Page::Clipboard | Page::Notifications | Page::Bluetooth);
        let has_group = self.theme().look == Look::Eleven;
        Some(if has_group && is_grouped { Page::Quick } else { page })
    }

    pub fn clock_page(&self) -> Page {
        if matches!(self.theme().look, Look::Ten | Look::Cinnamon) {
            Page::Calendar
        } else {
            Page::Notifications
        }
    }

    /// Minimizes the window in use, and brings any other one to the front.
    pub fn toggle_task(&mut self, id: WindowId) {
        let is_in_use = self.windows.focused == Some(id) && !self.shell.has_active_dialog();
        self.shell.is_dialog_active = false;
        if is_in_use {
            self.minimize_window(id);
        } else {
            self.focus_window(Some(id));
        }
    }

    /// Scrolls what the desktop drew under the pointer. Returns whether it used the movement.
    fn start_scroll_bar_pressed(&mut self, position: Point<f64, Logical>) {
        let grab = self.shell.start.as_mut().and_then(|start| start.press_scroll_bar(position));
        self.input.thumb = grab.map(|grab_px| HeldThumb {
            owner: ThumbOwner::Start,
            grab_px,
        });
        self.shell.needs_update = true;
    }

    pub fn flyout_scroll_bar_pressed(&mut self, position: Point<f64, Logical>) {
        let grab = self.shell.flyout.as_mut().and_then(|flyout| flyout.press_scroll_bar(position));
        self.input.thumb = grab.map(|grab_px| HeldThumb {
            owner: ThumbOwner::Flyout,
            grab_px,
        });
        self.shell.needs_update = true;
    }

    /// Moves the held thumb with the pointer and returns whether a thumb is held.
    fn thumb_moved(&mut self, position: Point<f64, Logical>) -> bool {
        let Some(held) = &self.input.thumb else {
            return false;
        };
        let top_y = position.y.round() as i32 - held.grab_px;
        match held.owner {
            ThumbOwner::Start => self.shell.start.as_mut().map(|start| start.drag_thumb(top_y)),
            ThumbOwner::Flyout => self.shell.flyout.as_mut().map(|flyout| flyout.drag_thumb(top_y)),
        };
        self.shell.needs_update = true;
        true
    }

    fn thumb_released(&mut self) {
        let Some(held) = self.input.thumb.take() else {
            return;
        };
        match held.owner {
            ThumbOwner::Start => self.shell.start.as_mut().map(StartMenu::release_thumb),
            ThumbOwner::Flyout => self.shell.flyout.as_mut().map(Flyout::release_thumb),
        };
        self.shell.needs_update = true;
    }

    pub fn shell_scrolled(&mut self, position: Point<f64, Logical>, rows: i32) -> bool {
        match self.target_at(position) {
            Target::Client { .. } => false,
            Target::Menu => {
                if let Some(open) = &mut self.shell.menu {
                    open.menu.scrolled(position, rows);
                    self.shell.needs_update = true;
                }
                true
            }
            Target::Start(_) => {
                if let Some(start) = &mut self.shell.start {
                    start.scroll(rows);
                    self.shell.needs_update = true;
                }
                true
            }
            Target::Flyout(part) => {
                self.flyout_scrolled(part, rows);
                true
            }
            Target::Taskbar(TaskbarPart::Status(name)) if rows != 0 && status_page(name) == Some(Page::Sound) => {
                self.perform(Action::ChangeVolume(-rows.signum() * VOLUME_SCROLL_PERCENT));
                true
            }
            _ => true,
        }
    }
}

/// Returns the page a tray icon opens.
fn status_page(name: &str) -> Option<Page> {
    Some(match name {
        "volume" | "volume-medium" | "volume-low" | "volume-muted" => Page::Sound,
        "network" | "network-off" | "wifi" | "wifi-good" | "wifi-weak" => Page::Network,
        "battery" | "battery-charging" | "awake" => Page::Power,
        "bluetooth" => Page::Bluetooth,
        "clipboard" => Page::Clipboard,
        "bell" | "bell-off" => Page::Notifications,
        _ => return None,
    })
}

fn cursor_for(part: FramePart) -> CursorIcon {
    let FramePart::Border(sides) = part else {
        return CursorIcon::Default;
    };
    match (sides.left, sides.right, sides.top, sides.bottom) {
        (true, _, true, _) | (_, true, _, true) => CursorIcon::NwseResize,
        (true, _, _, true) | (_, true, true, _) => CursorIcon::NeswResize,
        (true, ..) | (_, true, ..) => CursorIcon::EwResize,
        _ => CursorIcon::NsResize,
    }
}
