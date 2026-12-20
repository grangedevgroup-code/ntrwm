//! Pointer pictures from the installed cursor theme.

use std::{collections::HashMap, env, fs};

use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    input::pointer::{CursorIcon, CursorImageStatus},
    utils::{Logical, Physical, Point, Size, Transform},
};
use xcursor::{
    CursorTheme,
    parser::{Image, parse_xcursor},
};

use crate::ui::{
    canvas::scaled,
    icons::{Bitmap, Icons},
};

pub const DEFAULT_SIZE_PX: u32 = 24;

#[derive(Clone)]
pub struct CursorPicture {
    pub buffer: MemoryRenderBuffer,
    /// Size of the buffer on screen.
    pub size: Size<i32, Logical>,
    pub hotspot: Point<i32, Physical>,
    /// The picture as bytes, kept for X11 which needs a copy.
    pub image: Image,
}

pub struct Cursors {
    pub status: CursorImageStatus,
    /// Set while the pointer is over something the desktop draws.
    pub desktop_icon: Option<CursorIcon>,
    theme: CursorTheme,
    size_px: u32,
    pictures: HashMap<(CursorIcon, u64), CursorPicture>,
}

impl Cursors {
    pub fn load() -> Self {
        let name = env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".to_owned());
        let size = env::var("XCURSOR_SIZE").ok().and_then(|size| size.parse().ok());
        Self {
            status: CursorImageStatus::default_named(),
            desktop_icon: None,
            theme: CursorTheme::load(&name),
            size_px: size.unwrap_or(DEFAULT_SIZE_PX),
            pictures: HashMap::new(),
        }
    }

    pub fn picture(&mut self, icon: CursorIcon, scale: f64, icons: &Icons) -> CursorPicture {
        let size_px = (f64::from(self.size_px) * scale).round() as u32;
        if let Some(picture) = self.pictures.get(&(icon, scale.to_bits())) {
            return picture.clone();
        }
        let image = self.load_image(icon, size_px).unwrap_or_else(|| built_in_arrow(icons, size_px));
        let (size, pixels, buffer_size) = padded(&image, scale);
        let buffer = MemoryRenderBuffer::from_slice(&pixels, Fourcc::Abgr8888, buffer_size, 1, Transform::Normal, None);
        let picture = CursorPicture {
            buffer,
            size,
            hotspot: (image.xhot as i32, image.yhot as i32).into(),
            image,
        };
        self.pictures.insert((icon, scale.to_bits()), picture.clone());
        picture
    }

    fn load_image(&self, icon: CursorIcon, size_px: u32) -> Option<Image> {
        let mut names = std::iter::once(icon.name())
            .chain(icon.alt_names().iter().copied())
            .chain(["default", "left_ptr"]);
        let path = names.find_map(|name| self.theme.load_icon(name))?;
        let images = parse_xcursor(&fs::read(path).ok()?)?;
        images.into_iter().min_by_key(|image| image.size.abs_diff(size_px))
    }
}

/// Adds empty pixels to the right and below until the picture fills whole desktop pixels, so it is never stretched.
fn padded(image: &Image, scale: f64) -> (Size<i32, Logical>, Vec<u8>, (i32, i32)) {
    const PIXEL_BYTES: usize = 4;
    let whole = |length: u32| (f64::from(length) / scale).ceil() as i32;
    let size = Size::from((whole(image.width), whole(image.height)));
    let buffer_size = (scaled(size.w, scale), scaled(size.h, scale));
    let row_bytes = buffer_size.0 as usize * PIXEL_BYTES;
    let mut pixels = Vec::with_capacity(row_bytes * buffer_size.1 as usize);
    for row in image.pixels_rgba.chunks_exact(image.width.max(1) as usize * PIXEL_BYTES) {
        pixels.extend_from_slice(row);
        pixels.resize(pixels.len().next_multiple_of(row_bytes), 0);
    }
    pixels.resize(row_bytes * buffer_size.1 as usize, 0);
    (size, pixels, buffer_size)
}

fn built_in_arrow(icons: &Icons, size_px: u32) -> Image {
    let Bitmap { pixels, .. } = &*icons.drawn("arrow", size_px as i32);
    let pixels_rgba = pixels
        .iter()
        .flat_map(|pixel| [(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8, (pixel >> 24) as u8])
        .collect();
    Image {
        size: size_px,
        width: size_px,
        height: size_px,
        xhot: 1,
        yhot: 1,
        delay: 0,
        pixels_rgba,
        pixels_argb: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_fill_whole_desktop_pixels() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let image = built_in_arrow(&Icons::default(), 32);
            let (size, pixels, (width, height)) = padded(&image, scale);
            assert!(width >= 32 && height >= 32);
            assert_eq!((width, height), (scaled(size.w, scale), scaled(size.h, scale)));
            assert_eq!(pixels.len(), (width * height * 4) as usize);
        }
    }
}
