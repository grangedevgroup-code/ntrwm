//! Arrangement of screens next to each other.

use smithay::{
    backend::renderer::element::{RenderElementStates, utils::select_dmabuf_feedback},
    desktop::{layer_map_for_output, utils::surface_primary_scanout_output},
    output::Output,
    utils::{Logical, Point},
    wayland::{dmabuf::DmabufFeedback, fractional_scale::with_fractional_scale},
};

use crate::{config::Display, state::Rwm};

impl Rwm {
    /// Returns the saved position of a screen, or the place right of all others.
    pub fn position_for_new_output(&self, saved: Option<&Display>) -> Point<i32, Logical> {
        if let Some((x, y)) = saved.and_then(|display| Some((display.x?, display.y?))) {
            return (x, y).into();
        }
        let right_edge = |output: &Output| self.space.output_geometry(output).map_or(0, |screen| screen.loc.x + screen.size.w);
        (self.space.outputs().map(right_edge).max().unwrap_or(0), 0).into()
    }

    /// Adapts everything to new screen sizes, positions or scales.
    pub fn outputs_changed(&mut self) {
        self.update_x11_scale();
        self.close_gaps_between_outputs();
        let outputs: Vec<Output> = self.space.outputs().cloned().collect();
        for output in &outputs {
            layer_map_for_output(output).arrange();
            for window in self.space.elements_for_output(output) {
                let scale = output.current_scale().fractional_scale();
                window.with_surfaces(|_, states| with_fractional_scale(states, |surface| surface.set_preferred_scale(scale)));
            }
        }
        self.refit_windows();
        self.keep_pointer_on_screen();
        self.apply_night_light();
        self.shell.needs_update = true;
        self.queue_redraw_all();
    }

    /// Places screens without a saved position side by side, since their width may have changed.
    fn close_gaps_between_outputs(&mut self) {
        let mut outputs: Vec<(Output, i32)> = self
            .space
            .outputs()
            .filter_map(|output| Some((output.clone(), self.space.output_geometry(output)?.loc.x)))
            .collect();
        outputs.sort_by_key(|(_, x)| *x);
        let mut next_x = 0;
        for (output, _) in outputs {
            let saved = self.config.displays.get(&output.name());
            let position = saved.and_then(|display| Some((display.x?, display.y?))).unwrap_or((next_x, 0));
            self.space.map_output(&output, position);
            output.change_current_state(None, None, None, Some(position.into()));
            let width = self.space.output_geometry(&output).map_or(0, |screen| screen.size.w);
            next_x = next_x.max(position.0 + width);
        }
    }

    fn keep_pointer_on_screen(&mut self) {
        let position = self.pointer.current_location();
        let nearest = self.nearest_position(position);
        if nearest != position {
            self.pointer.set_location(nearest);
            self.refresh_pointer_focus();
        }
    }

    /// Returns the closest position that is on a screen.
    pub fn nearest_position(&self, position: Point<f64, Logical>) -> Point<f64, Logical> {
        let clamp_to = |output: &Output| {
            let screen = self.space.output_geometry(output)?.to_f64();
            let x = position.x.clamp(screen.loc.x, screen.loc.x + (screen.size.w - 1.0).max(0.0));
            let y = position.y.clamp(screen.loc.y, screen.loc.y + (screen.size.h - 1.0).max(0.0));
            Some(Point::from((x, y)))
        };
        let distance = |candidate: &Point<f64, Logical>| (candidate.x - position.x).hypot(candidate.y - position.y);
        let candidates = self.space.outputs().filter_map(clamp_to);
        candidates
            .min_by(|first, second| distance(first).total_cmp(&distance(second)))
            .unwrap_or(position)
    }

    /// Tells programs which formats suit the way their windows were shown.
    pub fn send_format_feedback(&self, output: &Output, states: &RenderElementStates, render: &DmabufFeedback, scanout: &DmabufFeedback) {
        for window in self.space.elements_for_output(output) {
            window.send_dmabuf_feedback(output, surface_primary_scanout_output, |surface, _| {
                select_dmabuf_feedback(surface, states, render, scanout)
            });
        }
    }
}
