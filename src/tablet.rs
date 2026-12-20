use smithay::{
    backend::input::{
        Device, DeviceCapability, InputBackend, InputTime, ProximityState, TabletToolButtonEvent, TabletToolEvent,
        TabletToolProximityEvent, TabletToolTipEvent, TabletToolTipState,
    },
    input::{
        pointer::MotionEvent as PointerMotionEvent,
        tablet::{
            TabletDescriptor, TabletSeatTrait,
            tool::{AxisFrame, ButtonEvent, DownEvent, MotionEvent, ProximityInEvent, ProximityOutEvent, UpEvent},
        },
    },
    reexports::wayland_server::{Resource, protocol::wl_surface::WlSurface},
    utils::{Logical, Point, SERIAL_COUNTER},
};

use crate::{shell::pointer::Target, state::Rwm};

/// A surface under the pen and where its corner is.
type PenFocus = Option<(WlSurface, Point<f64, Logical>)>;

/// Returns the axes of a pen event that changed.
fn changed_axes<B: InputBackend, E: TabletToolEvent<B>>(event: &E) -> AxisFrame {
    let mut frame = AxisFrame::new();
    if event.pressure_has_changed() {
        frame = frame.pressure(event.pressure());
    }
    if event.distance_has_changed() {
        frame = frame.distance(event.distance());
    }
    if event.tilt_has_changed() {
        let (tilt_x, tilt_y) = event.tilt();
        frame = frame.tilt(tilt_x, tilt_y);
    }
    if event.rotation_has_changed() {
        frame = frame.rotation(event.rotation());
    }
    if event.slider_has_changed() {
        frame = frame.slider(event.slider_position());
    }
    if event.wheel_has_changed() {
        frame = frame.wheel(event.wheel_delta(), event.wheel_delta_discrete());
    }
    frame
}

impl Rwm {
    /// Tells programs about a drawing tablet that was plugged in or out.
    pub fn tablet_device_changed<B: InputBackend>(&mut self, device: &B::Device, is_added: bool) {
        if !device.has_capability(DeviceCapability::TabletTool) {
            return;
        }
        let tablets = self.seat.tablet_seat();
        let descriptor = TabletDescriptor::from(device);
        if is_added {
            tablets.add_wp_tablet(&self.display, &descriptor);
        } else {
            tablets.remove_tablet(&descriptor);
            if tablets.count_tablets() == 0 {
                tablets.clear_tools();
            }
        }
    }

    /// Returns the surface under the pen when its program understands drawing tablets.
    fn pen_focus<B: InputBackend, E: TabletToolEvent<B>>(&mut self, event: &E, position: Point<f64, Logical>) -> PenFocus {
        let Target::Client {
            surface, position: corner, ..
        } = self.target_at(position)
        else {
            return None;
        };
        let client = surface.client()?;
        let tool = self.seat.tablet_seat().get_tool(&event.tool())?;
        tool.client_tools(&client).next().is_some().then_some((surface, corner))
    }

    /// Moves the pointer picture with the pen without sending mouse input to programs.
    fn move_pointer_only(&mut self, position: Point<f64, Logical>, time: InputTime) {
        let pointer = self.pointer.clone();
        let motion = PointerMotionEvent {
            location: position,
            serial: SERIAL_COUNTER.next_serial(),
            time,
        };
        pointer.motion(self, None, &motion);
        pointer.frame(self);
    }

    /// Sends pen input to a program that understands drawing tablets and returns whether it did.
    pub fn tablet_moved_or_entered<B: InputBackend, E: TabletToolEvent<B>>(
        &mut self,
        event: &E,
        proximity: Option<ProximityState>,
    ) -> bool {
        let Some(position) = self.position_on_screen(event) else {
            return false;
        };
        let tablets = self.seat.tablet_seat();
        let Some(tablet) = tablets.get_tablet(&TabletDescriptor::from(&event.device())) else {
            return false;
        };
        let tool = tablets
            .get_tool(&event.tool())
            .unwrap_or_else(|| tablets.add_wp_tool(self, &self.display.clone(), &event.tool()));
        let focus = self.pen_focus(event, position);
        let serial = SERIAL_COUNTER.next_serial();
        let time = event.time();
        match proximity {
            Some(ProximityState::In) => {
                let entered = ProximityInEvent {
                    location: position,
                    axis: Some(changed_axes(event)),
                    serial,
                    time,
                };
                tool.proximity_in(self, focus.clone(), tablet, &entered);
            }
            Some(ProximityState::Out) => {
                tool.proximity_out(self, &ProximityOutEvent { serial, time });
            }
            None => {
                tool.motion(
                    self,
                    focus.clone(),
                    &MotionEvent {
                        location: position,
                        serial,
                        time,
                    },
                );
                tool.axis(self, changed_axes(event));
            }
        }
        tool.frame(self, time);
        let uses_tablet = focus.is_some();
        if uses_tablet {
            self.move_pointer_only(position, time);
        }
        uses_tablet
    }

    /// Sends the pen touching or leaving the tablet and returns whether a program that understands tablets got it.
    pub fn tablet_tip_changed<B: InputBackend, E: TabletToolTipEvent<B>>(&mut self, event: &E) -> bool {
        let Some(position) = self.position_on_screen(event) else {
            return false;
        };
        let Some(tool) = self.seat.tablet_seat().get_tool(&event.tool()) else {
            return false;
        };
        if self.pen_focus(event, position).is_none() {
            return false;
        }
        let serial = SERIAL_COUNTER.next_serial();
        let time = event.time();
        match event.tip_state() {
            TabletToolTipState::Down => tool.down(self, &DownEvent { serial, time }),
            TabletToolTipState::Up => tool.up(self, &UpEvent { serial, time }),
        }
        tool.frame(self, time);
        true
    }

    /// Sends a button on the pen to a program that understands drawing tablets.
    pub fn tablet_button_changed<B: InputBackend, E: TabletToolButtonEvent<B>>(&mut self, event: &E) {
        let Some(tool) = self.seat.tablet_seat().get_tool(&event.tool()) else {
            return;
        };
        let pressed = ButtonEvent {
            serial: SERIAL_COUNTER.next_serial(),
            button: event.button(),
            state: event.button_state(),
            time: event.time(),
        };
        tool.button(self, &pressed);
        tool.frame(self, event.time());
    }

    /// Sends a pen entering or leaving the tablet to programs that understand tablets.
    pub fn tablet_proximity_changed<B: InputBackend, E: TabletToolProximityEvent<B>>(&mut self, event: &E) -> bool {
        self.tablet_moved_or_entered(event, Some(event.state()))
    }
}
