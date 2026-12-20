//! Tells X11 programs the scale of the screen, so they draw sharp pictures instead of being enlarged.

use std::thread;

use smithay::{reexports::wayland_server::Client, wayland::compositor::CompositorHandler, xwayland::xwm::settings::Value};
use tracing::warn;
use x11rb::{
    connection::Connection,
    protocol::xproto::{AtomEnum, ConnectionExt, PropMode},
    wrapper::ConnectionExt as _,
};

use crate::{cursor::DEFAULT_SIZE_PX, state::Rwm};

/// Dots per inch that programs treat as normal size.
const NORMAL_DPI: f64 = 96.0;
/// Settings hold dots per inch in parts of 1024.
const DPI_PARTS: f64 = 1024.0;
const DPI_RESOURCE: &str = "Xft.dpi";

impl Rwm {
    /// Returns the scale of the largest one in use, since X11 knows a single scale for all screens.
    fn wanted_x11_scale(&self) -> f64 {
        let scales = self.space.outputs().map(|output| output.current_scale().fractional_scale());
        scales.fold(1.0, f64::max)
    }

    /// Gives X11 programs as many pixels as the screen has. Windows keep their size on the desktop.
    pub fn update_x11_scale(&mut self) {
        let Some(client) = self.xwayland.client.clone() else {
            return;
        };
        let scale = self.wanted_x11_scale();
        if self.client_compositor_state(&client).client_scale() == scale {
            return;
        }
        self.set_x11_scale(&client, scale);
        for managed in &self.windows.list {
            if let Some(surface) = managed.window.x11_surface() {
                let _ = surface.configure(surface.last_configure());
            }
        }
    }

    /// Sets the scale before the first X11 program starts.
    pub fn prepare_x11_scale(&mut self, client: &Client) {
        let scale = self.wanted_x11_scale();
        self.set_x11_scale(client, scale);
    }

    fn set_x11_scale(&mut self, client: &Client, scale: f64) {
        self.client_compositor_state(client).set_client_scale(scale);
        self.set_x11_pointer(scale);
        if let Some(wm) = &mut self.xwayland.wm
            && let Err(error) = wm.set_xsettings(settings(scale).into_iter())
        {
            warn!(%error, "Could not tell X11 programs the display scale");
        }
        if let Some(number) = self.xwayland.display_number {
            thread::spawn(move || {
                if let Err(error) = write_resources(number, scale) {
                    warn!(%error, "Could not store the display scale for X11 programs");
                }
            });
        }
    }
}

/// Returns the settings that toolkits follow while they run.
fn settings(scale: f64) -> [(String, Value); 4] {
    let window_factor = scale.floor().max(1.0);
    let dpi = NORMAL_DPI * scale * DPI_PARTS;
    let whole = |value: f64| Value::Integer(value.round() as i32);
    [
        ("Xft/DPI".to_owned(), whole(dpi)),
        ("Gdk/WindowScalingFactor".to_owned(), whole(window_factor)),
        ("Gdk/UnscaledDPI".to_owned(), whole(dpi / window_factor)),
        (
            "Gtk/CursorThemeSize".to_owned(),
            whole(f64::from(DEFAULT_SIZE_PX) * scale / window_factor),
        ),
    ]
}

/// Stores the scale where programs look when they start. Other entries stay as they are.
fn write_resources(display_number: u32, scale: f64) -> Result<(), Box<dyn std::error::Error>> {
    let (connection, screen) = x11rb::connect(Some(&format!(":{display_number}")))?;
    let root = connection.setup().roots[screen].root;
    let stored = connection
        .get_property(false, root, AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING, 0, u32::MAX / 4)?
        .reply()?;
    let resources = with_dpi(&String::from_utf8_lossy(&stored.value), scale);
    connection
        .change_property8(
            PropMode::REPLACE,
            root,
            AtomEnum::RESOURCE_MANAGER,
            AtomEnum::STRING,
            resources.as_bytes(),
        )?
        .check()?;
    Ok(())
}

fn with_dpi(resources: &str, scale: f64) -> String {
    let is_other = |line: &&str| line.split(':').next().map(str::trim) != Some(DPI_RESOURCE);
    let others: String = resources.lines().filter(is_other).map(|line| format!("{line}\n")).collect();
    format!("{others}{DPI_RESOURCE}:\t{}\n", (NORMAL_DPI * scale).round())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_replaces_only_its_own_entry() {
        let stored = "XTerm*faceSize:\t12\nXft.dpi:\t96\nXft.hinting:\t1\n";
        assert_eq!(with_dpi(stored, 1.25), "XTerm*faceSize:\t12\nXft.hinting:\t1\nXft.dpi:\t120\n");
        assert_eq!(with_dpi("", 1.0), "Xft.dpi:\t96\n");
    }

    #[test]
    fn whole_scales_enlarge_windows_and_the_rest_enlarges_text() {
        let value = |scale: f64, name: &str| match settings(scale).into_iter().find(|(setting, _)| setting == name) {
            Some((_, Value::Integer(value))) => value,
            _ => 0,
        };
        assert_eq!(value(1.25, "Gdk/WindowScalingFactor"), 1);
        assert_eq!(value(1.25, "Gdk/UnscaledDPI"), 120 * 1024);
        assert_eq!(value(2.0, "Gdk/WindowScalingFactor"), 2);
        assert_eq!(value(2.0, "Gdk/UnscaledDPI"), 96 * 1024);
    }
}
