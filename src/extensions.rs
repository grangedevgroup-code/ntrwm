use std::{env, fs, path::PathBuf};

use smithay::{
    backend::input::{InputEvent, InputTime},
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel::XdgToplevel,
        wayland_server::protocol::{wl_buffer::WlBuffer, wl_pointer::WlPointer, wl_shm, wl_surface::WlSurface},
    },
    utils::{Logical, Point, Serial},
    wayland::{
        compositor::{get_parent, with_states},
        pointer_warp::PointerWarpHandler,
        shm::with_buffer_contents,
        virtual_pointer::{VirtualPointerBackend, VirtualPointerHandler},
        xdg_system_bell::XdgSystemBellHandler,
        xdg_toplevel_icon::{ToplevelIconCachedState, XdgToplevelIconHandler},
        xdg_toplevel_tag::XdgToplevelTagHandler,
    },
};
use tracing::warn;

use crate::{shell::pointer::Target, state::Rwm, ui::canvas::BYTES_PER_PIXEL};

const ICON_FOLDER_NAME: &str = "ntrwm-icons";

impl VirtualPointerHandler for Rwm {
    fn process_virtual_pointer_event(&mut self, event: InputEvent<VirtualPointerBackend>) {
        self.process_input(event);
    }
}

impl PointerWarpHandler for Rwm {
    /// Moves the pointer within the surface it is over, as programs such as games ask.
    fn warp_pointer(&mut self, surface: WlSurface, _pointer: WlPointer, position: Point<f64, Logical>, serial: Serial) {
        let is_after_enter = self.pointer.last_enter().is_some_and(|enter| serial.is_no_older_than(&enter));
        let Target::Client {
            surface: under,
            position: origin,
            ..
        } = self.target_at(self.pointer.current_location())
        else {
            return;
        };
        if is_after_enter && under == surface {
            self.pointer_moved(origin + position, InputTime::now());
        }
    }
}

impl XdgSystemBellHandler for Rwm {
    /// Highlights the window that rang, unless it is the one in use.
    fn ring(&mut self, surface: Option<WlSurface>) {
        let Some(mut root) = surface else {
            return;
        };
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if let Some(id) = self.windows.id_of(&root) {
            self.mark_attention(id);
        }
    }
}

impl XdgToplevelTagHandler for Rwm {}

impl XdgToplevelIconHandler for Rwm {
    fn set_icon(&mut self, _toplevel: XdgToplevel, surface: WlSurface) {
        if !self.windows.icons_waiting_for_commit.contains(&surface) {
            self.windows.icons_waiting_for_commit.push(surface);
        }
    }
}

impl Rwm {
    /// Reads a window icon that a program set, once the program committed it.
    pub fn icon_committed(&mut self, surface: &WlSurface) {
        let waiting = &mut self.windows.icons_waiting_for_commit;
        let Some(index) = waiting.iter().position(|pending| pending == surface) else {
            return;
        };
        waiting.swap_remove(index);
        if let Some(id) = self.windows.id_of(surface) {
            self.update_window_names(id);
        }
    }
}

/// Returns the icon a program set for its window, as a theme name or the path of a picture file.
pub fn program_icon(surface: &WlSurface) -> Option<String> {
    let (name, buffer) = with_states(surface, |states| {
        let mut cached = states.cached_state.get::<ToplevelIconCachedState>();
        let icon = cached.current();
        let largest = icon
            .buffers()
            .iter()
            .max_by_key(|(_, scale)| *scale)
            .map(|(buffer, _)| buffer.clone());
        (icon.icon_name().map(str::to_owned), largest)
    });
    name.or_else(|| buffer.and_then(|buffer| save_icon(&buffer)))
}

/// Writes an icon picture to a file named after its content and returns the path.
fn save_icon(buffer: &WlBuffer) -> Option<String> {
    let (pixels, size_px) = with_buffer_contents(buffer, |start, length, data| {
        let is_square = data.width == data.height && data.width > 0;
        let row = usize::try_from(data.width).ok()? * BYTES_PER_PIXEL;
        let stride = usize::try_from(data.stride).ok()?;
        let offset = usize::try_from(data.offset).ok()?;
        let end = offset.checked_add(stride.checked_mul(usize::try_from(data.height).ok()?)?)?;
        if !is_square || data.format != wl_shm::Format::Argb8888 || stride < row || end > length {
            return None;
        }
        // The checks above keep the read inside the shared memory.
        let memory = unsafe { std::slice::from_raw_parts(start.add(offset), end - offset) };
        let pixels: Vec<u8> = memory.chunks(stride).flat_map(|line| straight_rgba(&line[..row])).collect();
        Some((pixels, data.width as u32))
    })
    .ok()??;
    let folder = env::var_os("XDG_RUNTIME_DIR").map(|folder| PathBuf::from(folder).join(ICON_FOLDER_NAME))?;
    let path = folder.join(format!("{:08x}.png", crc32fast::hash(&pixels)));
    if !path.exists() {
        let saved = fs::create_dir_all(&folder)
            .map_err(image::ImageError::IoError)
            .and_then(|()| image::save_buffer(&path, &pixels, size_px, size_px, image::ExtendedColorType::Rgba8));
        if let Err(error) = saved {
            warn!(%error, "Could not keep the icon of a window");
            return None;
        }
    }
    Some(path.to_string_lossy().into_owned())
}

/// Turns blue, green, red and premultiplied alpha bytes into red, green, blue and plain alpha.
fn straight_rgba(row: &[u8]) -> Vec<u8> {
    row.as_chunks::<BYTES_PER_PIXEL>()
        .0
        .iter()
        .flat_map(|&[blue, green, red, alpha]| {
            let unpremultiply = |channel: u8| match alpha {
                0 => 0,
                _ => (u16::from(channel) * u16::from(u8::MAX) / u16::from(alpha)).min(u16::from(u8::MAX)) as u8,
            };
            [unpremultiply(red), unpremultiply(green), unpremultiply(blue), alpha]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_pixels_become_straight_rgba() {
        assert_eq!(straight_rgba(&[10, 20, 30, 255]), [30, 20, 10, 255]);
        assert_eq!(straight_rgba(&[0, 64, 128, 128]), [255, 127, 0, 128]);
        assert_eq!(straight_rgba(&[5, 5, 5, 0]), [0, 0, 0, 0]);
    }
}
