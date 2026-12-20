//! Where the desktop is shown: on real screens, or in a window for testing.

mod edid;
mod nested;
mod screens;

pub use nested::NestedBackend;
pub use screens::ScreenBackend;
use smithay::{
    backend::{allocator::dmabuf::Dmabuf, renderer::gles::GlesRenderer},
    input::keyboard::LedState,
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
};

use crate::{night_light::Warmth, state::Rwm};

#[derive(Default)]
pub enum Backend {
    /// Before start, and while a screen is being drawn.
    #[default]
    None,
    Nested(Box<NestedBackend>),
    Screens(Box<ScreenBackend>),
}

impl Backend {
    /// Changes the color of white on every real screen.
    pub fn set_warmth(&mut self, warmth: Warmth) {
        if let Backend::Screens(screens) = self {
            screens.set_warmth(warmth);
        }
    }

    pub fn queue_redraw(&mut self, output: &Output) {
        match self {
            Backend::None => {}
            Backend::Nested(nested) => nested.needs_redraw = true,
            Backend::Screens(screens) => screens.queue_redraw(output),
        }
    }

    pub fn queue_redraw_all(&mut self) {
        match self {
            Backend::None => {}
            Backend::Nested(nested) => nested.needs_redraw = true,
            Backend::Screens(screens) => screens.queue_redraw_all(),
        }
    }

    pub fn early_import(&mut self, surface: &WlSurface) {
        if let Backend::Screens(screens) = self {
            screens.early_import(surface);
        }
    }

    pub fn import_dmabuf(&mut self, dmabuf: &Dmabuf) -> bool {
        match self {
            Backend::None => false,
            Backend::Nested(nested) => nested.import_dmabuf(dmabuf),
            Backend::Screens(screens) => screens.import_dmabuf(dmabuf),
        }
    }

    pub fn with_renderer<T>(&mut self, work: impl FnOnce(&mut GlesRenderer) -> T) -> Option<T> {
        match self {
            Backend::None => None,
            Backend::Nested(nested) => Some(work(nested.renderer())),
            Backend::Screens(screens) => screens.with_renderer(work),
        }
    }

    pub fn update_leds(&mut self, leds: LedState) {
        if let Backend::Screens(screens) = self {
            screens.update_leds(leds);
        }
    }

    pub fn apply_pointer_settings(&mut self, settings: &crate::config::Pointer) {
        if let Backend::Screens(screens) = self {
            screens.apply_pointer_settings(settings);
        }
    }

    pub fn switch_terminal(&mut self, number: i32) {
        if let Backend::Screens(screens) = self {
            screens.switch_terminal(number);
        }
    }

    /// Returns whether the screens were turned off.
    pub fn turn_screens_off(&mut self) -> bool {
        match self {
            Backend::Screens(screens) => screens.turn_off(),
            Backend::None | Backend::Nested(_) => false,
        }
    }

    pub fn turn_screens_on(&mut self) {
        if let Backend::Screens(screens) = self {
            screens.turn_on();
        }
    }

    /// Returns whether a screen shows a picture.
    pub fn is_screen_on(&self, output: &Output) -> bool {
        match self {
            Backend::Screens(screens) => screens.is_screen_on(output),
            Backend::None | Backend::Nested(_) => true,
        }
    }

    /// Turns one screen off or on and returns whether that worked.
    pub fn set_screen_power(&mut self, output: &Output, should_be_on: bool) -> bool {
        match self {
            Backend::Screens(screens) => screens.set_screen_power(output, should_be_on),
            Backend::None | Backend::Nested(_) => false,
        }
    }

    /// Returns how many entries each color table of a screen has, when its colors can be changed.
    pub fn gamma_size(&self, output: &Output) -> Option<u32> {
        match self {
            Backend::Screens(screens) => screens.gamma_size(output),
            Backend::None | Backend::Nested(_) => None,
        }
    }

    /// Sets or clears the color tables a program chose for a screen and returns whether that worked.
    pub fn set_program_gamma(&mut self, output: &Output, tables: Option<crate::gamma_control::GammaTables>) -> bool {
        match self {
            Backend::Screens(screens) => screens.set_program_gamma(output, tables),
            Backend::None | Backend::Nested(_) => false,
        }
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Backend::None)
    }

    pub fn is_nested(&self) -> bool {
        matches!(self, Backend::Nested(_))
    }
}

impl Rwm {
    /// Draws the screens that changed and are not still showing their last picture.
    pub fn draw_queued_outputs(&mut self) {
        match std::mem::take(&mut self.backend) {
            Backend::None => {}
            Backend::Nested(mut nested) => {
                nested.draw(self);
                self.backend = Backend::Nested(nested);
            }
            Backend::Screens(mut screens) => {
                let drawn = screens.draw_queued(self);
                self.backend = Backend::Screens(screens);
                for (output, has_changed) in drawn {
                    self.complete_captures(&output, has_changed);
                }
            }
        }
    }

    /// Runs code on the real screens backend, which is taken out of the state meanwhile.
    fn with_screens(&mut self, work: impl FnOnce(&mut Self, &mut ScreenBackend)) {
        match std::mem::take(&mut self.backend) {
            Backend::Screens(mut screens) => {
                work(self, &mut screens);
                self.backend = Backend::Screens(screens);
            }
            other => self.backend = other,
        }
    }
}
