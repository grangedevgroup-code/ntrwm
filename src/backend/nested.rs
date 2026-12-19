//! Shows the desktop in a window of another desktop.

use std::time::Duration;

use smithay::{
    backend::{
        allocator::dmabuf::Dmabuf,
        egl::EGLDevice,
        renderer::{ImportDma, ImportEgl, ImportMemWl, damage::OutputDamageTracker, gles::GlesRenderer},
        winit::{self, WinitEvent, WinitGraphicsBackend},
    },
    output::{Mode, Output, PhysicalProperties, Scale, Subpixel},
    reexports::{
        calloop::timer::{TimeoutAction, Timer},
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback,
    },
    utils::{Physical, Size, Transform},
    wayland::{dmabuf::DmabufFeedbackBuilder, presentation::Refresh},
};
use tracing::{debug, error, warn};

use super::Backend;
use crate::state::Rwm;

const REFRESH_MHZ: i32 = 60_000;
/// Buffer age that draws the whole window. Asking for the real age fails after drawing off screen and loses a frame.
const REDRAW_EVERYTHING: usize = 0;
const FRAME_TIME: Duration = Duration::from_micros(16_667);

pub struct NestedBackend {
    graphics: WinitGraphicsBackend<GlesRenderer>,
    damage: OutputDamageTracker,
    output: Output,
    pub needs_redraw: bool,
    /// Set until the next frame may be drawn.
    is_waiting: bool,
}

fn mode(size: Size<i32, Physical>) -> Mode {
    Mode {
        size,
        refresh: REFRESH_MHZ,
    }
}

impl NestedBackend {
    /// Opens the window and adds it to the state as the only screen.
    pub fn start(state: &mut Rwm) -> Result<(), Box<dyn std::error::Error>> {
        let (mut graphics, events) = winit::init::<GlesRenderer>()?;
        let properties = PhysicalProperties {
            size: (0, 0).into(),
            subpixel: Subpixel::Unknown,
            make: "ntrwm".into(),
            model: "Nested".into(),
            serial_number: String::new(),
        };
        let output = Output::new("nested".to_owned(), properties);
        output.create_global::<Rwm>(&state.display);
        let size = graphics.window_size();
        let scale = state.config.display_scale(&output.name()).unwrap_or(1.0);
        output.change_current_state(
            Some(mode(size)),
            Some(Transform::Flipped180),
            Some(Scale::Fractional(scale)),
            Some((0, 0).into()),
        );
        output.set_preferred(mode(size));
        state.space.map_output(&output, (0, 0));

        let renderer = graphics.renderer();
        state.protocols.shm.update_formats(renderer.shm_formats());
        let formats = renderer.dmabuf_formats();
        let node = EGLDevice::device_for_display(renderer.egl_context().display()).and_then(|device| device.try_get_render_node());
        let feedback = node
            .ok()
            .flatten()
            .and_then(|node| DmabufFeedbackBuilder::new(node.dev_id(), formats.clone()).build().ok());
        let display = &state.display;
        state.protocols.dmabuf_global = Some(match feedback {
            Some(feedback) => state
                .protocols
                .dmabuf
                .create_global_with_default_feedback::<Rwm>(display, &feedback),
            None => state.protocols.dmabuf.create_global::<Rwm>(display, formats),
        });
        if let Err(error) = renderer.bind_wl_display(display) {
            debug!(%error, "Programs cannot share pictures through EGL");
        }

        let damage = OutputDamageTracker::from_output(&output);
        state.backend = Backend::Nested(Box::new(Self {
            graphics,
            damage,
            output,
            needs_redraw: true,
            is_waiting: false,
        }));
        state.handle.insert_source(events, |event, (), state| state.nested_event(event))?;
        Ok(())
    }

    pub fn renderer(&mut self) -> &mut GlesRenderer {
        self.graphics.renderer()
    }

    /// Applies the saved size of everything on the screen.
    pub fn apply_scale(&self, scale: f64) {
        self.output.change_current_state(None, None, Some(Scale::Fractional(scale)), None);
    }

    pub fn import_dmabuf(&mut self, dmabuf: &Dmabuf) -> bool {
        self.graphics.renderer().import_dmabuf(dmabuf, None).is_ok()
    }

    pub fn draw(&mut self, state: &mut Rwm) {
        if !self.needs_redraw || self.is_waiting {
            return;
        }
        self.needs_redraw = false;
        self.is_waiting = true;
        let output = self.output.clone();
        let damage = &mut self.damage;
        let drawn = self
            .graphics
            .bind()
            .map_err(|error| error.to_string())
            .and_then(|(renderer, mut framebuffer)| {
                let (elements, background) = state.screen_elements(renderer, &output, true);
                let result = damage.render_output(renderer, &mut framebuffer, REDRAW_EVERYTHING, &elements, background);
                result
                    .map(|result| (result.damage.cloned(), result.states))
                    .map_err(|error| error.to_string())
            });
        match drawn {
            Ok((damage, states)) => {
                if let Some(damage) = damage {
                    if let Err(error) = self.graphics.submit(Some(&damage)) {
                        warn!(%error, "Could not show a frame");
                    }
                    let kind = wp_presentation_feedback::Kind::Vsync;
                    state
                        .presentation_feedback(&output, &states)
                        .presented(state.clock.now(), Refresh::fixed(FRAME_TIME), 0, kind);
                }
                state.output_drawn(&output, &states);
            }
            Err(error) => warn!(error, "Could not draw a frame"),
        }
        self.graphics.window().set_cursor_visible(false);
        let timer = Timer::from_duration(FRAME_TIME);
        let is_scheduled = state.handle.insert_source(timer, move |_, _, state| {
            if let Backend::Nested(nested) = &mut state.backend {
                nested.is_waiting = false;
            }
            state.complete_captures(&output, true);
            TimeoutAction::Drop
        });
        if let Err(error) = is_scheduled {
            error!(%error, "Could not schedule the next frame");
        }
    }
}

impl Rwm {
    fn nested_event(&mut self, event: WinitEvent) {
        match event {
            WinitEvent::Resized { size, .. } => {
                if let Backend::Nested(nested) = &self.backend {
                    let output = nested.output.clone();
                    output.change_current_state(Some(mode(size)), None, None, None);
                    output.set_preferred(mode(size));
                    self.outputs_changed();
                }
            }
            WinitEvent::Input(event) => self.process_input(event),
            WinitEvent::Redraw => self.queue_redraw_all(),
            WinitEvent::CloseRequested => self.signal.stop(),
            WinitEvent::Focus(_) => {}
        }
    }
}
