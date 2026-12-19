//! Reads background pictures and fits them to a screen.

use std::path::PathBuf;

use image::{ImageReader, imageops::FilterType};
use smithay::reexports::calloop::channel::Sender;
use tracing::warn;

use super::{ServiceEvent, send};
use crate::ui::canvas::BYTES_PER_PIXEL;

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
fn decode(path: &PathBuf, (width, height): (i32, i32)) -> image::ImageResult<Vec<u8>> {
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    reader.limits(limits);
    let picture = reader
        .decode()?
        .resize_to_fill(width.unsigned_abs(), height.unsigned_abs(), FilterType::Triangle);
    let mut pixels = picture.into_rgba8().into_raw();
    for pixel in pixels.as_chunks_mut::<BYTES_PER_PIXEL>().0 {
        pixel.swap(0, 2);
        pixel[3] = u8::MAX;
    }
    Ok(pixels)
}
