//! Reads background pictures and fits them to a screen.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use image::{ImageReader, imageops::FilterType};
use smithay::reexports::calloop::channel::Sender;
use tracing::warn;

use super::{ServiceEvent, send};
use crate::ui::{canvas::BYTES_PER_PIXEL, icons::render_background};

/// Backgrounds drawn for this project, with the names they have in the settings.
pub const BUILT_IN: [(&str, &[u8]); 5] = [
    ("ntrwm/Petals", include_bytes!("../../resources/backgrounds/petals-light.svg")),
    (
        "ntrwm/Petals at night",
        include_bytes!("../../resources/backgrounds/petals-dark.svg"),
    ),
    ("ntrwm/Beams", include_bytes!("../../resources/backgrounds/beams.svg")),
    ("ntrwm/Ribbons", include_bytes!("../../resources/backgrounds/ribbons.svg")),
    ("ntrwm/Dunes", include_bytes!("../../resources/backgrounds/dunes.svg")),
];

/// Larger pictures than this are refused instead of filling the memory.
const MAX_DECODED_BYTES: u64 = 512 * 1024 * 1024;

pub fn load(events: &Sender<ServiceEvent>, output: String, path: PathBuf, size_px: (i32, i32)) {
    match decode(&path, size_px) {
        Ok(pixels) => send(
            events,
            ServiceEvent::Wallpaper {
                output,
                path,
                size_px,
                pixels,
            },
        ),
        Err(error) => {
            warn!(%error, ?path, "Could not read the background picture");
            send(
                events,
                ServiceEvent::Failed(format!("The background picture could not be read. {error}")),
            );
        }
    }
}

/// Returns blue, green, red and unused bytes that cover the whole screen.
fn decode(path: &Path, (width, height): (i32, i32)) -> image::ImageResult<Vec<u8>> {
    let built_in = BUILT_IN.iter().find(|(name, _)| Path::new(name) == path);
    if let Some((_, svg)) = built_in {
        return Ok(to_screen_order(draw(svg, (width, height))?));
    }
    if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("svg")) {
        return Ok(to_screen_order(draw(&fs::read(path)?, (width, height))?));
    }
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    reader.limits(limits);
    let picture = reader
        .decode()?
        .resize_to_fill(width.unsigned_abs(), height.unsigned_abs(), FilterType::Triangle);
    Ok(to_screen_order(picture.into_rgba8().into_raw()))
}

fn draw(svg: &[u8], (width, height): (i32, i32)) -> io::Result<Vec<u8>> {
    let picture = render_background(svg, (width.unsigned_abs(), height.unsigned_abs()));
    let picture = picture.ok_or_else(|| io::Error::other("The file is not a valid SVG picture."))?;
    Ok(picture.take())
}

/// Turns red, green, blue and alpha bytes into blue, green, red and unused ones.
fn to_screen_order(mut pixels: Vec<u8>) -> Vec<u8> {
    for pixel in pixels.as_chunks_mut::<BYTES_PER_PIXEL>().0 {
        pixel.swap(0, 2);
        pixel[3] = u8::MAX;
    }
    pixels
}
