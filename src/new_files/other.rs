//! Empty pictures, archives, sounds and PDF documents.

use std::io::Cursor;

use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use tracing::warn;

use super::zip::Archive;

const PICTURE_PX: (u32, u32) = (800, 600);
const ICON_PX: (u32, u32) = (64, 64);

fn white_picture((width, height): (u32, u32), format: ImageFormat) -> Vec<u8> {
    let picture = DynamicImage::ImageRgb8(RgbImage::from_pixel(width, height, Rgb([u8::MAX; 3])));
    let picture = match format {
        ImageFormat::Gif | ImageFormat::Ico => DynamicImage::ImageRgba8(picture.into_rgba8()),
        _ => picture,
    };
    let mut bytes = Cursor::new(Vec::new());
    if let Err(error) = picture.write_to(&mut bytes, format) {
        warn!(%error, ?format, "An empty picture could not be made");
    }
    bytes.into_inner()
}

pub fn png_picture() -> Vec<u8> {
    white_picture(PICTURE_PX, ImageFormat::Png)
}

pub fn jpeg_picture() -> Vec<u8> {
    white_picture(PICTURE_PX, ImageFormat::Jpeg)
}

pub fn bitmap_picture() -> Vec<u8> {
    white_picture(PICTURE_PX, ImageFormat::Bmp)
}

pub fn gif_picture() -> Vec<u8> {
    white_picture(PICTURE_PX, ImageFormat::Gif)
}

pub fn webp_picture() -> Vec<u8> {
    white_picture(PICTURE_PX, ImageFormat::WebP)
}

pub fn tiff_picture() -> Vec<u8> {
    white_picture(PICTURE_PX, ImageFormat::Tiff)
}

pub fn icon_picture() -> Vec<u8> {
    white_picture(ICON_PX, ImageFormat::Ico)
}

pub fn zip_archive() -> Vec<u8> {
    Archive::default().finish()
}

/// Returns an archive that is only a header, with the checksum of its twenty empty bytes.
pub fn seven_zip_archive() -> Vec<u8> {
    const SIGNATURE: [u8; 6] = *b"7z\xBC\xAF\x27\x1C";
    const VERSION: [u8; 2] = [0, 4];
    const EMPTY_START: [u8; 20] = [0; 20];
    let checksum = crc32fast::hash(&EMPTY_START).to_le_bytes();
    [&SIGNATURE[..], &VERSION, &checksum, &EMPTY_START].concat()
}

/// Returns the empty blocks that end every archive of this kind.
pub fn tar_archive() -> Vec<u8> {
    const RECORD_BYTES: usize = 10240;
    vec![0; RECORD_BYTES]
}

/// Returns one second of silence for one speaker.
pub fn silent_sound() -> Vec<u8> {
    const SAMPLES_PER_SECOND: u32 = 44_100;
    const BYTES_PER_SAMPLE: u16 = 2;
    const FORMAT_BYTES: u32 = 16;
    const HEADER_BYTES: u32 = 36;
    const PLAIN_SAMPLES: u16 = 1;
    const CHANNELS: u16 = 1;
    let data_bytes = SAMPLES_PER_SECOND * u32::from(BYTES_PER_SAMPLE);
    let mut bytes = Vec::with_capacity((HEADER_BYTES + data_bytes) as usize);
    bytes.extend(b"RIFF");
    bytes.extend((HEADER_BYTES + data_bytes).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    bytes.extend(FORMAT_BYTES.to_le_bytes());
    bytes.extend([PLAIN_SAMPLES, CHANNELS].iter().flat_map(|value| value.to_le_bytes()));
    bytes.extend([SAMPLES_PER_SECOND, data_bytes].iter().flat_map(|value| value.to_le_bytes()));
    bytes.extend(
        [BYTES_PER_SAMPLE, BYTES_PER_SAMPLE * 8]
            .iter()
            .flat_map(|value| value.to_le_bytes()),
    );
    bytes.extend(b"data");
    bytes.extend(data_bytes.to_le_bytes());
    bytes.resize(bytes.len() + data_bytes as usize, 0);
    bytes
}

/// Returns a document with one empty page in letter size.
pub fn pdf_document() -> Vec<u8> {
    const OBJECTS: [&str; 3] = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> >>",
    ];
    let mut document = "%PDF-1.4\n".to_owned();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", OBJECTS.len() + 1);
    for (index, object) in OBJECTS.iter().enumerate() {
        table += &format!("{:010} 00000 n \n", document.len());
        document += &format!("{} 0 obj\n{object}\nendobj\n", index + 1);
    }
    let start = document.len();
    document += &table;
    document += &format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n",
        OBJECTS.len() + 1
    );
    document.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_pictures_can_be_read_again() {
        for (bytes, size) in [
            (png_picture(), PICTURE_PX),
            (jpeg_picture(), PICTURE_PX),
            (bitmap_picture(), PICTURE_PX),
            (gif_picture(), PICTURE_PX),
            (webp_picture(), PICTURE_PX),
            (tiff_picture(), PICTURE_PX),
            (icon_picture(), ICON_PX),
        ] {
            let picture = image::load_from_memory(&bytes).unwrap();
            assert_eq!((picture.width(), picture.height()), size);
        }
    }
}
