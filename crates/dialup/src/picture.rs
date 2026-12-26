//! Pictures that a modem can carry and an old browser can show
//!
//! Pictures of today are many times larger than a page was in the 1990s, and
//! often in formats that are younger than the browser. They become JPEG, or GIF
//! when they are transparent or have few colors, and no larger than a screen of
//! that time.

use image::codecs::gif::GifEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, Frame, ImageReader, Limits, RgbaImage};
use std::collections::HashSet;
use std::io::Cursor;

/// Largest size in pixels
const WIDTH: u32 = 640;
const HEIGHT: u32 = 480;
/// Pictures below this many bytes are not worth the loss
const SMALL: usize = 2048;
const QUALITY: u8 = 45;

/// The type of a picture that begins with `data`, if it is one that may pass in
/// safe mode
pub fn media_type(data: &[u8]) -> Option<&'static str> {
    match data {
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [b'B', b'M', ..] => Some("image/bmp"),
        [0, 0, 1, 0, ..] => Some("image/x-icon"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

fn decode(data: &[u8]) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(data));
    reader = reader.with_guessed_format().ok()?;
    // Of small files that claim to be huge
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    reader.decode().ok()
}

/// Whether GIF keeps the colors and the transparency
fn suits_gif(picture: &RgbaImage) -> bool {
    let mut colors = HashSet::new();
    for pixel in picture.pixels() {
        if pixel[3] < 128 {
            return true;
        }
        if colors.len() <= 256 {
            colors.insert(pixel.0);
        }
    }
    colors.len() <= 256
}

/// A smaller version of the picture and its type. None when the original is as
/// good, or cannot be read.
pub fn shrink(data: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    let is_old = matches!(media_type(data), Some("image/gif" | "image/jpeg"));
    if is_old && data.len() <= SMALL {
        return None;
    }
    let mut picture = decode(data)?;
    if picture.width() > WIDTH || picture.height() > HEIGHT {
        picture = picture.resize(WIDTH, HEIGHT, FilterType::Triangle);
    }
    let picture = picture.into_rgba8();
    let mut result = Vec::new();
    let media = if suits_gif(&picture) {
        let mut encoder = GifEncoder::new_with_speed(&mut result, 10);
        encoder.encode_frame(Frame::new(picture)).ok()?;
        drop(encoder);
        "image/gif"
    } else {
        let picture = DynamicImage::ImageRgba8(picture).into_rgb8();
        let encoder = JpegEncoder::new_with_quality(&mut result, QUALITY);
        picture.write_with_encoder(encoder).ok()?;
        "image/jpeg"
    };
    // Other formats are changed also when they get larger
    (!is_old || result.len() < data.len()).then_some((result, media))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use image::{ImageFormat, Rgba};

    pub fn png(width: u32, height: u32, color: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let picture = RgbaImage::from_fn(width, height, |x, y| Rgba(color(x, y)));
        let mut data = Cursor::new(Vec::new());
        picture.write_to(&mut data, ImageFormat::Png).unwrap();
        data.into_inner()
    }

    #[test]
    fn photos_become_small_jpegs() {
        let noise = |x: u32, y: u32| (x * 7919 + y * 104_729).wrapping_mul(2_654_435_761) >> 28;
        let photo = png(1600, 1200, |x, y| {
            [(x / 7) as u8, (y / 5) as u8, 100 + noise(x, y) as u8, 255]
        });
        let (small, media) = shrink(&photo).unwrap();
        assert_eq!(
            (media, media_type(&small)),
            ("image/jpeg", Some("image/jpeg"))
        );
        assert!(small.len() < 40_000 && small.len() < photo.len());
        let picture = decode(&small).unwrap().into_rgb8();
        assert_eq!(picture.dimensions(), (640, 480));
        let [red, green, _] = picture.get_pixel(320, 240).0;
        assert!(red.abs_diff(114) < 6 && green.abs_diff(120) < 6);
        // A second time there is nothing to win
        assert!(shrink(&small).is_none_or(|(again, _)| again.len() < small.len()));
    }

    #[test]
    fn drawings_become_gifs_and_stay_transparent() {
        let drawing = png(
            40,
            30,
            |x, _| if x < 20 { [0; 4] } else { [200, 0, 50, 255] },
        );
        let (small, media) = shrink(&drawing).unwrap();
        assert_eq!(
            (media, media_type(&small)),
            ("image/gif", Some("image/gif"))
        );
        let picture = decode(&small).unwrap().into_rgba8();
        assert_eq!(picture.get_pixel(5, 5)[3], 0);
        assert_eq!(picture.get_pixel(30, 5).0, [200, 0, 50, 255]);
        assert!(shrink(&small).is_none(), "small ones stay as they are");
    }

    #[test]
    fn what_is_no_picture_is_left_alone() {
        assert!(shrink(b"<html>").is_none());
        assert_eq!(media_type(b"MZ\x90"), None);
        let mut broken = png(4, 4, |_, _| [1, 2, 3, 255]);
        broken.truncate(40);
        assert!(shrink(&broken).is_none());
    }
}
