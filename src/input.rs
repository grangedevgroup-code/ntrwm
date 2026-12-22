//! Keyboard, mouse, touch and tablet input.

use std::{collections::HashSet, path::PathBuf, time::Duration};

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, GestureBeginEvent, GestureEndEvent, GesturePinchUpdateEvent as _,
        GestureSwipeUpdateEvent as _, InputBackend, InputEvent, InputTime, KeyState, KeyboardKeyEvent, PointerAxisEvent,
        PointerButtonEvent, PointerMotionEvent, TabletToolEvent, TabletToolTipEvent, TabletToolTipState, TouchEvent, TouchSlot,
    },
    input::{
        keyboard::{FilterResult, Keycode, Keysym, KeysymHandle, ModifiersState},
        pointer::{
            AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent,
            GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent, RelativeMotionEvent,
        },
        touch,
    },
    reexports::{
        calloop::{
            RegistrationToken,
            timer::{TimeoutAction, Timer},
        },
        wayland_server::protocol::wl_surface::WlSurface,
    },
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::{
        compositor::{RegionAttributes, get_parent},
        keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorSeat,
        pointer_constraints::{PointerConstraint, with_pointer_constraint},
        seat::WaylandFocus,
        virtual_keyboard::{VirtualKeyboardBackend, VirtualKeyboardHandler, VirtualKeyboardSpecialEvent},
    },
};
use tracing::warn;

use crate::{
    action::{Action, Direction, FileCommand, NewItem, Page, PowerCommand, WindowCommand},
    shell::gallery::gallery_entry,
    shell::{
        drag::Drag,
        flyout::HeldSlider,
        pointer::{HeldThumb, LastClick, Target},
    },
    state::{Rwm, xkb_config},
    ui::{
        desktop::{IconKind, IconTarget, Step as IconStep},
        gallery::{Gallery, GalleryKind},
        taskbar::TaskbarPart,
    },
};

/// Codes of mouse buttons in Linux input events.
const BUTTON_LEFT: u32 = 0x110;
const BUTTON_RIGHT: u32 = 0x111;
const BUTTON_MIDDLE: u32 = 0x112;
/// One wheel notch in high resolution scroll units.
const WHEEL_NOTCH: f64 = 120.0;
const PIXELS_PER_NOTCH: f64 = 15.0;
/// Time a finger rests until it acts like the right mouse button.
const LONG_PRESS_TIME: Duration = Duration::from_millis(600);
const LONG_PRESS_DISTANCE_PX: f64 = 12.0;
const VOLUME_STEP_PERCENT: i32 = 5;
const BRIGHTNESS_STEP_PERCENT: i32 = 5;
const MILLISECONDS_PER_SECOND: u64 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Other,
}

impl MouseButton {
    fn from_code(code: u32) -> Self {
        match code {
            BUTTON_LEFT => MouseButton::Left,
            BUTTON_RIGHT => MouseButton::Right,
            BUTTON_MIDDLE => MouseButton::Middle,
            _ => MouseButton::Other,
        }
    }
}

#[derive(Default)]
pub struct InputState {
    pub drag: Option<Drag>,
    /// What the desktop drew where the button went down.
    pub pressed: Option<Target>,
    pub last_click: Option<LastClick>,
    pub hovered_part: Option<TaskbarPart>,
    /// The level slider the pointer holds.
    pub slider: Option<HeldSlider>,
    /// The scroll bar thumb the pointer holds.
    pub thumb: Option<HeldThumb>,
    pub hover_timer: Option<RegistrationToken>,
    /// Where a program that locked the pointer wants it afterwards.
    pub cursor_hint: Option<(WlSurface, Point<f64, Logical>)>,
    /// Set when the window under the pointer may have changed without the pointer moving.
    pub is_pointer_focus_stale: bool,
    /// Keys the desktop used, so programs do not see them released.
    used_keys: HashSet<Keycode>,
    /// Set while the Super key is down and nothing else was pressed.
    is_super_alone: bool,
    repeat: Option<(Keycode, RegistrationToken)>,
    /// Set while the layout of an on-screen keyboard is active.
    has_virtual_keymap: bool,
    /// A finger that acts as the mouse because it touched the desktop.
    pub shell_touch: Option<TouchSlot>,
    long_press: Option<RegistrationToken>,
    /// Wheel movement that did not add up to a row yet.
    scroll_rest: f64,
}

/// How a program limits the pointer over its window.
enum PointerLimit {
    Free,
    Locked,
    /// The pointer stays in the window, and in the region when there is one.
    Confined(Option<RegionAttributes>),
}

/// What to do with a key the desktop uses.
#[derive(Clone, Debug)]
enum KeyUse {
    Shortcut(Action),
    Switch {
        forward: bool,
    },
    FinishSwitch,
    /// A key for an open menu or dialog.
    Shell {
        key: Keysym,
        has_control: bool,
    },
    Ignore,
}

impl KeyUse {
    /// Returns whether holding the key does it again, which keys that open or run something never do.
    fn repeats(&self) -> bool {
        match self {
            KeyUse::Shell { key, .. } => !matches!(*key, Keysym::Return | Keysym::KP_Enter | Keysym::ISO_Enter | Keysym::space),
            KeyUse::Switch { .. } => true,
            KeyUse::Shortcut(action) => matches!(
                action,
                Action::ChangeVolume(_) | Action::ChangeMicrophone(_) | Action::ChangeBrightness(_) | Action::StepIcons { .. }
            ),
            KeyUse::Ignore | KeyUse::FinishSwitch => false,
        }
    }
}

impl Rwm {
    pub fn process_input<B: InputBackend>(&mut self, event: InputEvent<B>) {
        if !matches!(event, InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. }) {
            self.note_activity();
        }
        match event {
            InputEvent::Keyboard { event } => {
                self.restore_keymap();
                self.key_changed(event.key_code(), event.state(), event.time());
            }
            InputEvent::PointerMotion { event } => self.pointer_moved_by::<B>(&event),
            InputEvent::PointerMotionAbsolute { event } => {
                if let Some(position) = self.position_on_screen(&event) {
                    self.pointer_moved(position, event.time());
                }
            }
            InputEvent::PointerButton { event } => self.button_changed(event.button_code(), event.state(), event.time()),
            InputEvent::PointerAxis { event } => self.scrolled::<B>(&event),
            InputEvent::TouchDown { event } => self.touch_started::<B>(&event),
            InputEvent::TouchMotion { event } => self.touch_moved::<B>(&event),
            InputEvent::TouchUp { event } => self.touch_ended(event.slot(), event.time()),
            InputEvent::TouchFrame { .. } => {
                if let Some(touch) = self.seat.get_touch() {
                    touch.frame(self);
                }
            }
            InputEvent::TouchCancel { .. } => {
                if let Some(touch) = self.seat.get_touch() {
                    touch.cancel(self);
                }
            }
            InputEvent::DeviceAdded { device } => self.tablet_device_changed::<B>(&device, true),
            InputEvent::DeviceRemoved { device } => self.tablet_device_changed::<B>(&device, false),
            InputEvent::TabletToolAxis { event } => {
                if !self.tablet_moved_or_entered(&event, None) {
                    self.tablet_moved(&event);
                }
            }
            InputEvent::TabletToolProximity { event } => {
                if !self.tablet_proximity_changed(&event) {
                    self.tablet_moved(&event);
                }
            }
            InputEvent::TabletToolButton { event } => self.tablet_button_changed(&event),
            InputEvent::TabletToolTip { event } => {
                if self.tablet_tip_changed(&event) {
                    return;
                }
                self.tablet_moved(&event);
                let state = if event.tip_state() == TabletToolTipState::Down {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                };
                self.button_changed(BUTTON_LEFT, state, event.time());
            }
            event => self.gesture::<B>(event),
        }
    }

    /// Returns a position that the device gave as a share of its own size.
    pub fn position_on_screen<B: InputBackend>(&self, event: &impl AbsolutePositionEvent<B>) -> Option<Point<f64, Logical>> {
        // Touch screens are part of the built-in display when there is one.
        let built_in = self.space.outputs().find(|output| output.name().starts_with("eDP"));
        let output = built_in.or_else(|| self.space.outputs().next())?;
        let screen = self.space.output_geometry(output)?;
        Some(event.position_transformed(screen.size) + screen.loc.to_f64())
    }

    fn tablet_moved<B: InputBackend, E: TabletToolEvent<B> + AbsolutePositionEvent<B>>(&mut self, event: &E) {
        if let Some(position) = self.position_on_screen(event) {
            self.pointer_moved(position, event.time());
        }
    }

    fn pointer_moved_by<B: InputBackend>(&mut self, event: &B::PointerMotionEvent) {
        let pointer = self.pointer.clone();
        let start = pointer.current_location();
        let under = match self.target_at(start) {
            Target::Client { surface, position, .. } if self.input.drag.is_none() => Some((surface, position)),
            _ => None,
        };
        let motion = RelativeMotionEvent {
            delta: event.delta(),
            delta_unaccel: event.delta_unaccel(),
            time: event.time(),
        };
        pointer.relative_motion(self, under.clone(), &motion);
        let mut position = self.nearest_position(start + event.delta());
        if let Some((surface, origin)) = &under {
            match self.constrained_position(surface, *origin, start, position) {
                Some(allowed) => position = allowed,
                None => {
                    pointer.frame(self);
                    return;
                }
            }
        }
        self.pointer_moved(position, event.time());
    }

    /// Returns how far a program lets the pointer move. None means it is locked in place.
    fn constrained_position(
        &self,
        surface: &WlSurface,
        origin: Point<f64, Logical>,
        start: Point<f64, Logical>,
        wanted: Point<f64, Logical>,
    ) -> Option<Point<f64, Logical>> {
        // The constraint is read first because finding the window under a point locks the same surface.
        let limit = with_pointer_constraint(surface, &self.pointer, |constraint| {
            match constraint.filter(|constraint| constraint.is_active()) {
                None => PointerLimit::Free,
                Some(constraint) if matches!(&*constraint, PointerConstraint::Locked(_)) => PointerLimit::Locked,
                Some(constraint) => PointerLimit::Confined(constraint.region().cloned()),
            }
        });
        let region = match limit {
            PointerLimit::Free => return Some(wanted),
            PointerLimit::Locked => return None,
            PointerLimit::Confined(region) => region,
        };
        let is_allowed = |position: Point<f64, Logical>| {
            let in_region = region
                .as_ref()
                .is_none_or(|region| region.contains((position - origin).to_i32_round()));
            in_region && matches!(self.target_at(position), Target::Client { surface: under, .. } if under == *surface)
        };
        let candidates = [wanted, (wanted.x, start.y).into(), (start.x, wanted.y).into()];
        Some(candidates.into_iter().find(|position| is_allowed(*position)).unwrap_or(start))
    }

    /// Lets a program hold the pointer only while its window is in use and no menu or dialog is open.
    pub fn update_pointer_constraint(&mut self) {
        let Some(surface) = self.pointer.current_focus() else {
            return;
        };
        let is_active = with_pointer_constraint(&surface, &self.pointer, |constraint| {
            constraint.map(|constraint| constraint.is_active())
        });
        match (is_active, self.may_hold_pointer(&surface)) {
            (Some(true), false) => {
                self.input.cursor_hint = None;
                with_pointer_constraint(&surface, &self.pointer, |constraint| {
                    if let Some(constraint) = constraint {
                        constraint.deactivate();
                    }
                });
            }
            (Some(false), true) => self.activate_pointer_constraint(),
            _ => {}
        }
    }

    fn may_hold_pointer(&self, surface: &WlSurface) -> bool {
        if self.shell.has_popup() || self.shell.has_active_dialog() {
            return false;
        }
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        let window = self.windows.id_of(&root);
        window.is_none() || window == self.windows.focused
    }

    fn activate_pointer_constraint(&self) {
        let position = self.pointer.current_location();
        let Target::Client {
            surface, position: origin, ..
        } = self.target_at(position)
        else {
            return;
        };
        with_pointer_constraint(&surface, &self.pointer, |constraint| {
            if let Some(constraint) = constraint.filter(|constraint| !constraint.is_active())
                && constraint
                    .region()
                    .is_none_or(|region| region.contains((position - origin).to_i32_round()))
            {
                constraint.activate();
            }
        });
    }

    fn button_changed(&mut self, code: u32, state: ButtonState, time: InputTime) {
        self.input.is_super_alone = false;
        let button = MouseButton::from_code(code);
        let position = self.pointer.current_location();
        let is_used = match state {
            ButtonState::Pressed if self.input.pressed.is_some() => true,
            ButtonState::Pressed => self.pointer_pressed(button, position),
            ButtonState::Released => false,
        };
        let pointer = self.pointer.clone();
        if is_used && pointer.current_focus().is_some() {
            self.send_pointer_motion(None, position, time);
        }
        pointer.button(
            self,
            &ButtonEvent {
                button: code,
                state,
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.frame(self);
        if state == ButtonState::Released {
            self.pointer_released(button, position);
        }
    }

    fn scrolled<B: InputBackend>(&mut self, event: &B::PointerAxisEvent) {
        let amount = |axis: Axis| {
            event
                .amount(axis)
                .or_else(|| Some(event.amount_v120(axis)? * PIXELS_PER_NOTCH / WHEEL_NOTCH))
                .unwrap_or(0.0)
        };
        let vertical = amount(Axis::Vertical);
        self.input.scroll_rest += vertical / PIXELS_PER_NOTCH;
        let rows = self.input.scroll_rest.trunc();
        if self.shell_scrolled(self.pointer.current_location(), rows as i32) {
            self.input.scroll_rest -= rows;
            return;
        }
        self.input.scroll_rest = 0.0;
        let mut frame = AxisFrame::new(event.time()).source(event.source());
        for (axis, value) in [(Axis::Horizontal, amount(Axis::Horizontal)), (Axis::Vertical, vertical)] {
            if value != 0.0 {
                frame = frame.relative_direction(axis, event.relative_direction(axis)).value(axis, value);
                if let Some(steps) = event.amount_v120(axis) {
                    frame = frame.v120(axis, steps as i32);
                }
            } else if event.source() == AxisSource::Finger && event.amount(axis) == Some(0.0) {
                frame = frame.stop(axis);
            }
        }
        let pointer = self.pointer.clone();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    fn gesture<B: InputBackend>(&mut self, event: InputEvent<B>) {
        let serial = SERIAL_COUNTER.next_serial();
        let pointer = self.pointer.clone();
        match event {
            InputEvent::GestureSwipeBegin { event } => {
                pointer.gesture_swipe_begin(
                    self,
                    &GestureSwipeBeginEvent {
                        serial,
                        time: event.time(),
                        fingers: event.fingers(),
                    },
                );
            }
            InputEvent::GestureSwipeUpdate { event } => {
                pointer.gesture_swipe_update(
                    self,
                    &GestureSwipeUpdateEvent {
                        time: event.time(),
                        delta: event.delta(),
                    },
                );
            }
            InputEvent::GestureSwipeEnd { event } => {
                pointer.gesture_swipe_end(
                    self,
                    &GestureSwipeEndEvent {
                        serial,
                        time: event.time(),
                        cancelled: event.cancelled(),
                    },
                );
            }
            InputEvent::GesturePinchBegin { event } => {
                pointer.gesture_pinch_begin(
                    self,
                    &GesturePinchBeginEvent {
                        serial,
                        time: event.time(),
                        fingers: event.fingers(),
                    },
                );
            }
            InputEvent::GesturePinchUpdate { event } => {
                let (delta, scale, rotation) = (event.delta(), event.scale(), event.rotation());
                pointer.gesture_pinch_update(
                    self,
                    &GesturePinchUpdateEvent {
                        time: event.time(),
                        delta,
                        scale,
                        rotation,
                    },
                );
            }
            InputEvent::GesturePinchEnd { event } => {
                pointer.gesture_pinch_end(
                    self,
                    &GesturePinchEndEvent {
                        serial,
                        time: event.time(),
                        cancelled: event.cancelled(),
                    },
                );
            }
            InputEvent::GestureHoldBegin { event } => {
                pointer.gesture_hold_begin(
                    self,
                    &GestureHoldBeginEvent {
                        serial,
                        time: event.time(),
                        fingers: event.fingers(),
                    },
                );
            }
            InputEvent::GestureHoldEnd { event } => {
                pointer.gesture_hold_end(
                    self,
                    &GestureHoldEndEvent {
                        serial,
                        time: event.time(),
                        cancelled: event.cancelled(),
                    },
                );
            }
            _ => {}
        }
    }

    fn touch_started<B: InputBackend>(&mut self, event: &B::TouchDownEvent) {
        let (Some(location), Some(touch)) = (self.position_on_screen(event), self.seat.get_touch()) else {
            return;
        };
        let Target::Client { surface, position, window } = self.target_at(location) else {
            if self.input.shell_touch.is_none() && !touch.is_grabbed() {
                self.input.shell_touch = Some(event.slot());
                self.pointer_moved(location, event.time());
                self.button_changed(BUTTON_LEFT, ButtonState::Pressed, event.time());
                self.start_long_press(event.slot(), location);
            }
            return;
        };
        if window.is_some() && window != self.windows.focused {
            self.focus_window(window);
        }
        let down = touch::DownEvent {
            slot: event.slot(),
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: event.time(),
        };
        touch.down(self, Some((surface, position)), &down);
    }

    /// Opens the right-click menu when a finger rests on the desktop.
    fn start_long_press(&mut self, slot: TouchSlot, start: Point<f64, Logical>) {
        self.stop_long_press();
        let timer = self
            .handle
            .insert_source(Timer::from_duration(LONG_PRESS_TIME), move |_, (), state| {
                state.input.long_press = None;
                let moved = state.pointer.current_location() - start;
                if state.input.shell_touch == Some(slot) && moved.x.hypot(moved.y) < LONG_PRESS_DISTANCE_PX {
                    state.finger_rested();
                }
                TimeoutAction::Drop
            });
        self.input.long_press = timer.inspect_err(|error| warn!(%error, "A long press will not open a menu")).ok();
    }

    fn stop_long_press(&mut self) {
        if let Some(timer) = self.input.long_press.take() {
            self.handle.remove(timer);
        }
    }

    fn finger_rested(&mut self) {
        if self.shell.menu.is_some() || self.input.slider.is_some() || matches!(self.input.pressed, Some(Target::Dialog(_))) {
            return;
        }
        self.cancel_drag();
        // The first press must not also open or close what is under the finger.
        self.input.pressed = Some(Target::Nothing);
        self.button_changed(BUTTON_LEFT, ButtonState::Released, InputTime::now());
        self.button_changed(BUTTON_RIGHT, ButtonState::Pressed, InputTime::now());
        self.button_changed(BUTTON_RIGHT, ButtonState::Released, InputTime::now());
    }

    fn touch_moved<B: InputBackend>(&mut self, event: &B::TouchMotionEvent) {
        let Some(location) = self.position_on_screen(event) else {
            return;
        };
        if self.input.shell_touch == Some(event.slot()) {
            self.pointer_moved(location, event.time());
            return;
        }
        let focus = match self.target_at(location) {
            Target::Client { surface, position, .. } => Some((surface, position)),
            _ => None,
        };
        if let Some(touch) = self.seat.get_touch() {
            touch.motion(
                self,
                focus,
                &touch::MotionEvent {
                    slot: event.slot(),
                    location,
                    time: event.time(),
                },
            );
        }
    }

    fn touch_ended(&mut self, slot: TouchSlot, time: InputTime) {
        if self.input.shell_touch == Some(slot) {
            self.input.shell_touch = None;
            self.stop_long_press();
            self.button_changed(BUTTON_LEFT, ButtonState::Released, time);
        } else if let Some(touch) = self.seat.get_touch() {
            touch.up(
                self,
                &touch::UpEvent {
                    slot,
                    serial: SERIAL_COUNTER.next_serial(),
                    time,
                },
            );
        }
    }

    /// Goes back to the layout from the settings after an on-screen keyboard used its own.
    fn restore_keymap(&mut self) {
        if std::mem::take(&mut self.input.has_virtual_keymap) {
            let (keyboard, config) = (self.keyboard.clone(), self.config.clone());
            if let Err(error) = keyboard.set_xkb_config(self, xkb_config(&config)) {
                warn!(%error, "Could not go back to the keyboard layout");
            }
        }
    }

    /// Returns whether a program, such as a remote desktop, wants every key for itself.
    pub fn are_shortcuts_inhibited(&self) -> bool {
        let focus = self.keyboard.current_focus();
        let surface = focus.as_ref().and_then(WaylandFocus::wl_surface);
        let inhibitor = surface.and_then(|surface| self.seat.keyboard_shortcuts_inhibitor_for_surface(&surface));
        inhibitor.is_some_and(|inhibitor| inhibitor.is_active())
    }

    fn key_changed(&mut self, code: Keycode, key_state: KeyState, time: InputTime) {
        let keyboard = self.keyboard.clone();
        let serial = SERIAL_COUNTER.next_serial();
        let key_use = keyboard.input(self, code, key_state, serial, time, |state, modifiers, key| match key_state {
            KeyState::Pressed => state.key_pressed(code, modifiers, &key),
            KeyState::Released => state.key_released(code, modifiers, &key),
        });
        if key_state == KeyState::Released {
            self.stop_repeat(code);
        }
        let Some(key_use) = key_use else {
            return;
        };
        if key_state == KeyState::Pressed && key_use.repeats() {
            self.start_repeat(code, key_use.clone());
        }
        self.use_key(key_use);
    }

    fn key_pressed(&mut self, code: Keycode, modifiers: &ModifiersState, key: &KeysymHandle<'_>) -> FilterResult<KeyUse> {
        let keysym = key.modified_sym();
        self.input.is_super_alone = matches!(keysym, Keysym::Super_L | Keysym::Super_R);
        let key_use = self.use_for_key(modifiers, keysym, key.raw_latin_sym_or_raw_current_sym().unwrap_or(keysym));
        let Some(key_use) = key_use else {
            return FilterResult::Forward;
        };
        self.input.used_keys.insert(code);
        FilterResult::Intercept(key_use)
    }

    fn use_for_key(&self, modifiers: &ModifiersState, keysym: Keysym, latin: Keysym) -> Option<KeyUse> {
        if let Some(terminal) = terminal_number(keysym) {
            return Some(KeyUse::Shortcut(Action::SwitchTerminal(terminal)));
        }
        if let Some(action) = hardware_key(keysym, modifiers.shift) {
            return Some(KeyUse::Shortcut(action));
        }
        if self.lock.is_locked() {
            return None;
        }
        if keysym == Keysym::Print {
            return Some(KeyUse::Shortcut(Action::Screenshot));
        }
        if self.shell.has_popup() || (self.shell.has_active_dialog() && !is_window_shortcut(modifiers, latin)) {
            let is_modifier = keysym.is_modifier_key();
            return (!is_modifier).then_some(KeyUse::Shell {
                key: keysym,
                has_control: modifiers.ctrl,
            });
        }
        if self.are_shortcuts_inhibited() {
            return None;
        }
        if modifiers.alt && matches!(keysym, Keysym::Tab | Keysym::ISO_Left_Tab) {
            return Some(KeyUse::Switch { forward: !modifiers.shift });
        }
        if self.shell.has_gallery(GalleryKind::Switcher) && keysym == Keysym::Escape {
            return Some(KeyUse::Ignore);
        }
        let has_window = self.keyboard.current_focus().is_some();
        let on_desktop = || {
            let selection = DesktopSelection {
                focused: self.shell.desktop.selected(),
                files: self.shell.desktop.selected_files(),
            };
            desktop_shortcut(modifiers, latin, &selection)
        };
        let action = shortcut(modifiers, latin).or_else(|| (!has_window).then(on_desktop).flatten());
        action.map(KeyUse::Shortcut)
    }

    fn key_released(&mut self, code: Keycode, modifiers: &ModifiersState, key: &KeysymHandle<'_>) -> FilterResult<KeyUse> {
        let was_used = self.input.used_keys.remove(&code);
        let is_super = matches!(key.modified_sym(), Keysym::Super_L | Keysym::Super_R);
        if is_super && std::mem::take(&mut self.input.is_super_alone) && !self.lock.is_locked() && !self.are_shortcuts_inhibited() {
            // The program saw the key go down, so it also has to see it go up.
            self.handle.insert_idle(|state| state.toggle_start_menu());
            return FilterResult::Forward;
        }
        if self.shell.has_gallery(GalleryKind::Switcher) && !modifiers.alt {
            self.handle.insert_idle(|state| state.use_key(KeyUse::FinishSwitch));
        }
        if was_used {
            FilterResult::Intercept(KeyUse::Ignore)
        } else {
            FilterResult::Forward
        }
    }

    fn use_key(&mut self, key_use: KeyUse) {
        match key_use {
            KeyUse::Ignore => {}
            KeyUse::Shortcut(action) => self.perform(action),
            KeyUse::Switch { forward } => self.switch_window(forward),
            KeyUse::FinishSwitch => {
                let chosen = self.shell.gallery.as_ref().and_then(Gallery::selected);
                self.shell.close_gallery(GalleryKind::Switcher);
                if chosen.is_some() {
                    self.shell.is_dialog_active = false;
                    self.focus_window(chosen);
                }
            }
            KeyUse::Shell { key, .. } if self.shell.has_gallery(GalleryKind::Overview) => self.task_view_key_pressed(key),
            KeyUse::Shell { key, .. } if self.shell.menu.is_some() => self.menu_key_pressed(key),
            KeyUse::Shell { key, .. } if self.shell.start.is_some() => self.start_key_pressed(key),
            KeyUse::Shell { key, .. } if self.shell.flyout.is_some() => self.flyout_key_pressed(key),
            KeyUse::Shell { key, has_control } => self.dialog_key_pressed(key, has_control),
        }
    }

    fn switch_window(&mut self, forward: bool) {
        self.shell.needs_update = true;
        self.hide_hover();
        if !self.shell.has_gallery(GalleryKind::Switcher) {
            let entries: Vec<_> = self.windows.recent().map(gallery_entry).collect();
            self.shell.gallery = (!entries.is_empty()).then(|| Gallery::new(GalleryKind::Switcher, entries));
        }
        if let Some(gallery) = &mut self.shell.gallery {
            gallery.step(forward);
        }
    }

    fn start_repeat(&mut self, code: Keycode, key_use: KeyUse) {
        if let Some((old, _)) = self.input.repeat {
            self.stop_repeat(old);
        }
        let keys = &self.config.keyboard;
        let Ok(rate) = u64::try_from(keys.repeats_per_second) else {
            return;
        };
        if rate == 0 {
            return;
        }
        let interval = Duration::from_millis(MILLISECONDS_PER_SECOND / rate);
        let delay = Duration::from_millis(keys.repeat_delay_ms.max(0) as u64);
        let timer = self.handle.insert_source(Timer::from_duration(delay), move |_, (), state| {
            if !state.keyboard.pressed_keys().contains(&code) {
                state.input.repeat = None;
                return TimeoutAction::Drop;
            }
            state.use_key(key_use.clone());
            TimeoutAction::ToDuration(interval)
        });
        self.input.repeat = timer.ok().map(|timer| (code, timer));
    }

    fn stop_repeat(&mut self, code: Keycode) {
        if let Some((_, timer)) = self.input.repeat.take_if(|(repeating, _)| *repeating == code) {
            self.handle.remove(timer);
        }
    }
}

/// Returns the number of the terminal that Ctrl+Alt and a function key switch to.
fn terminal_number(keysym: Keysym) -> Option<i32> {
    let first = Keysym::XF86_Switch_VT_1.raw();
    let last = Keysym::XF86_Switch_VT_12.raw();
    (first..=last).contains(&keysym.raw()).then(|| (keysym.raw() - first + 1) as i32)
}

/// Returns what the special keys of keyboards and laptops do. They also work while the screen is locked.
fn hardware_key(keysym: Keysym, has_shift: bool) -> Option<Action> {
    let action = match keysym {
        Keysym::XF86_AudioRaiseVolume if has_shift => Action::ChangeMicrophone(VOLUME_STEP_PERCENT),
        Keysym::XF86_AudioLowerVolume if has_shift => Action::ChangeMicrophone(-VOLUME_STEP_PERCENT),
        Keysym::XF86_AudioRaiseVolume => Action::ChangeVolume(VOLUME_STEP_PERCENT),
        Keysym::XF86_AudioLowerVolume => Action::ChangeVolume(-VOLUME_STEP_PERCENT),
        Keysym::XF86_AudioMute => Action::ToggleMute,
        Keysym::XF86_AudioMicMute => Action::ToggleMicrophone,
        Keysym::XF86_AudioPlay | Keysym::XF86_AudioPause => Action::Media("PlayPause"),
        Keysym::XF86_AudioStop => Action::Media("Stop"),
        Keysym::XF86_AudioNext => Action::Media("Next"),
        Keysym::XF86_AudioPrev => Action::Media("Previous"),
        Keysym::XF86_MonBrightnessUp => Action::ChangeBrightness(BRIGHTNESS_STEP_PERCENT),
        Keysym::XF86_MonBrightnessDown => Action::ChangeBrightness(-BRIGHTNESS_STEP_PERCENT),
        _ => return None,
    };
    Some(action)
}

/// Returns whether a key combination still reaches the windows while a dialog is open.
fn is_window_shortcut(modifiers: &ModifiersState, key: Keysym) -> bool {
    modifiers.logo || (modifiers.alt && key == Keysym::Tab) || (modifiers.ctrl && modifiers.alt)
}

fn shortcut(modifiers: &ModifiersState, key: Keysym) -> Option<Action> {
    let held = (modifiers.logo, modifiers.ctrl, modifiers.alt, modifiers.shift);
    let action = match (held, key) {
        ((true, false, false, false), _) => return super_shortcut(key),
        ((true, false, false, true), Keysym::s) => Action::Screenshot,
        ((true, false, false, true), Keysym::c) => Action::ReloadConfig,
        ((true, false, false, true), Keysym::space) => Action::NextKeyboardLayout,
        ((false, true, false, false), Keysym::Escape) => Action::OpenStartMenu,
        ((false, true, false, true), Keysym::Escape) => Action::ToggleSystemMonitor,
        ((false, true, true, false), Keysym::Delete) => Action::ShowShutDownDialog,
        ((false, true, true, false), Keysym::t) => Action::OpenTerminal,
        ((false, false, true, false), Keysym::F4) => Action::FocusedWindow(WindowCommand::Close),
        ((false, false, true, false), Keysym::space) => Action::WindowMenu,
        _ => return None,
    };
    Some(action)
}

/// The desktop icons the keys act on.
struct DesktopSelection<'a> {
    focused: Option<&'a IconTarget>,
    files: Vec<PathBuf>,
}

/// Returns what a key does while the desktop itself is in use.
fn desktop_shortcut(modifiers: &ModifiersState, key: Keysym, selection: &DesktopSelection<'_>) -> Option<Action> {
    if modifiers.logo {
        return None;
    }
    let step = |step| Action::StepIcons {
        step,
        extends: modifiers.shift,
    };
    let focused_file = match selection.focused.map(|icon| &icon.kind) {
        Some(IconKind::File(path)) => vec![path.clone()],
        _ => Vec::new(),
    };
    let on_focused = |command| (!focused_file.is_empty()).then(|| Action::File(command, focused_file.clone()));
    let files = |command| (!selection.files.is_empty()).then(|| Action::File(command, selection.files.clone()));
    let held = (modifiers.ctrl, modifiers.alt, modifiers.shift);
    match (held, key) {
        ((true, false, false), Keysym::a) => Some(Action::SelectAllIcons),
        ((true, false, false), Keysym::v) => Some(Action::PasteFiles),
        ((true, false, false), Keysym::c) => files(FileCommand::Copy),
        ((true, false, false), Keysym::x) => files(FileCommand::Cut),
        ((true, false, true), Keysym::n | Keysym::N) => Some(Action::New(NewItem::Folder)),
        ((true, false, true), Keysym::c | Keysym::C) => files(FileCommand::CopyPath),
        ((false, false, _), Keysym::Up) => Some(step(IconStep::Up)),
        ((false, false, _), Keysym::Down) => Some(step(IconStep::Down)),
        ((false, false, _), Keysym::Left) => Some(step(IconStep::Left)),
        ((false, false, _), Keysym::Right) => Some(step(IconStep::Right)),
        ((false, false, _), Keysym::Home) => Some(step(IconStep::First)),
        ((false, false, _), Keysym::End) => Some(step(IconStep::Last)),
        ((false, false, false), Keysym::Return | Keysym::KP_Enter) => Some(Action::OpenSelectedIcons),
        ((false, false, false), Keysym::Escape) => Some(Action::ClearIconSelection),
        ((false, false, false), Keysym::Delete) => files(FileCommand::Delete),
        ((false, false, false), Keysym::F2) => on_focused(FileCommand::Rename),
        ((false, false, false), Keysym::F5) => Some(Action::RefreshDesktop),
        ((false, true, false), Keysym::Return) => on_focused(FileCommand::Properties),
        ((false, false, true), Keysym::F10) | ((false, false, false), Keysym::Menu) => Some(Action::OpenIconMenu),
        ((false, false, _), _) => key.key_char().filter(|letter| letter.is_alphanumeric()).map(Action::JumpToIcon),
        _ => None,
    }
}

fn super_shortcut(key: Keysym) -> Option<Action> {
    let digit = key.raw().checked_sub(Keysym::_1.raw()).filter(|digit| *digit < 9);
    if let Some(digit) = digit {
        return Some(Action::ActivateTaskButton(digit as usize));
    }
    let action = match key {
        Keysym::d | Keysym::m => Action::ShowDesktop,
        Keysym::Tab => Action::ToggleTaskView,
        Keysym::e => Action::OpenFiles,
        Keysym::r => Action::ShowRunDialog,
        Keysym::l => Action::Power(PowerCommand::Lock),
        Keysym::i => Action::ShowSettings,
        Keysym::a => Action::OpenPage(Page::Quick),
        Keysym::n => Action::OpenPage(Page::Notifications),
        Keysym::v => Action::OpenPage(Page::Clipboard),
        Keysym::p => Action::OpenPage(Page::Display),
        Keysym::b => Action::OpenWeb,
        Keysym::t | Keysym::Return => Action::OpenTerminal,
        Keysym::q => Action::FocusedWindow(WindowCommand::Close),
        Keysym::Left => Action::SnapFocused(Direction::Left),
        Keysym::Right => Action::SnapFocused(Direction::Right),
        Keysym::Up => Action::SnapFocused(Direction::Up),
        Keysym::Down => Action::SnapFocused(Direction::Down),
        _ => return None,
    };
    Some(action)
}

impl VirtualKeyboardHandler for Rwm {
    fn process_virtual_keyboard_event(&mut self, event: InputEvent<VirtualKeyboardBackend>) {
        let keyboard = self.keyboard.clone();
        match event {
            InputEvent::DeviceAdded { device } | InputEvent::Special(VirtualKeyboardSpecialEvent::KeymapChanged { device }) => {
                let Some(keymap) = device.keymap() else {
                    return;
                };
                match keyboard.set_keymap_from_keymap_file(self, keymap) {
                    Ok(()) => self.input.has_virtual_keymap = true,
                    Err(error) => warn!(%error, "Could not use the layout of an on-screen keyboard"),
                }
            }
            InputEvent::Special(VirtualKeyboardSpecialEvent::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            }) => {
                keyboard.with_xkb_state(self, |mut context| {
                    context.set_modifier_mask(mods_depressed, mods_latched, mods_locked, group)
                });
            }
            InputEvent::Keyboard { event } => {
                self.note_activity();
                self.key_changed(event.key_code(), event.state(), event.time());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(logo: bool, ctrl: bool, alt: bool) -> ModifiersState {
        ModifiersState {
            logo,
            ctrl,
            alt,
            ..ModifiersState::default()
        }
    }

    #[test]
    fn number_keys_choose_task_buttons() {
        assert_eq!(shortcut(&held(true, false, false), Keysym::_1), Some(Action::ActivateTaskButton(0)));
        assert_eq!(shortcut(&held(true, false, false), Keysym::_9), Some(Action::ActivateTaskButton(8)));
        assert_eq!(shortcut(&held(true, false, false), Keysym::_0), None);
    }

    #[test]
    fn plain_typing_is_never_a_shortcut() {
        for key in [Keysym::a, Keysym::Return, Keysym::Delete, Keysym::F4, Keysym::space] {
            assert_eq!(shortcut(&held(false, false, false), key), None);
        }
        assert_eq!(shortcut(&held(false, true, false), Keysym::c), None);
    }

    #[test]
    fn keys_that_run_something_do_not_repeat() {
        let shell = |key| KeyUse::Shell { key, has_control: false };
        assert!(!shell(Keysym::Return).repeats());
        assert!(!shell(Keysym::space).repeats());
        assert!(shell(Keysym::Down).repeats());
        assert!(!KeyUse::Shortcut(Action::OpenTerminal).repeats());
        assert!(KeyUse::Shortcut(Action::ChangeVolume(5)).repeats());
    }

    #[test]
    fn desktop_keys_act_on_every_selected_file() {
        let selection = DesktopSelection {
            focused: None,
            files: vec![PathBuf::from("/a"), PathBuf::from("/b")],
        };
        let copy = desktop_shortcut(&held(false, true, false), Keysym::c, &selection);
        assert_eq!(copy, Some(Action::File(FileCommand::Copy, selection.files.clone())));
        assert_eq!(
            desktop_shortcut(&held(false, true, false), Keysym::a, &selection),
            Some(Action::SelectAllIcons)
        );
        assert_eq!(
            desktop_shortcut(&held(false, false, false), Keysym::F2, &selection),
            None,
            "rename needs a file"
        );
        assert_eq!(
            desktop_shortcut(&held(true, false, false), Keysym::a, &selection),
            None,
            "Super keys are not desktop keys"
        );
    }

    #[test]
    fn function_keys_switch_terminals() {
        assert_eq!(terminal_number(Keysym::XF86_Switch_VT_1), Some(1));
        assert_eq!(terminal_number(Keysym::XF86_Switch_VT_12), Some(12));
        assert_eq!(terminal_number(Keysym::F1), None);
    }
}
