//! Screenshots as PNG files, and small pictures of them.

use crate::storage;
use emu_core::types::Frame;
use std::fs;

/// The picture as a small PNG of at most this height. `aspect` is the width of a pixel
/// divided by its height. `None` if it is all of one color, which shows nothing.
pub fn thumbnail(frame: &Frame, aspect: f64, height: u32) -> Option<Vec<u8>> {
    if !shows_something(frame) {
        return None;
    }
    let height = height.min(frame.height);
    let shape = f64::from(frame.width) * aspect / f64::from(frame.height);
    let width = ((f64::from(height) * shape).round() as u32).clamp(1, height * 4);
    // The part of the frame that one pixel stands for, at least one pixel of it
    let part = |at: u32, size: u32, of: u32| {
        let edge = |at: u32| (u64::from(at) * u64::from(of) / u64::from(size)) as usize;
        edge(at)..edge(at + 1).max(edge(at) + 1)
    };
    let mut data = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        for x in 0..width {
            let (columns, mut sum, mut count) = (part(x, width, frame.width), [0; 3], 0);
            for row in part(y, height, frame.height) {
                let row = &frame.pixels[row * frame.width as usize..];
                for pixel in &row[columns.clone()] {
                    for (sum, shift) in sum.iter_mut().zip([16, 8, 0]) {
                        *sum += pixel >> shift & 0xFF;
                    }
                    count += 1;
                }
            }
            data.extend(sum.map(|sum| (sum / count) as u8));
        }
    }
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&data).ok()?;
    writer.finish().ok()?;
    Some(file)
}

/// Whether a picture has more than one color
pub fn shows_something(frame: &Frame) -> bool {
    let color = |pixel: &u32| pixel & 0xFF_FFFF;
    let first = frame.pixels.first().map(color);
    frame.pixels.iter().any(|pixel| Some(color(pixel)) != first)
}

/// Save a screenshot to the screenshots directory
/// Format: screenshots/<system-name>/YYYYMMDDHHMMSSRRR.png
/// where RRR is a random number between 000 and 999
pub fn save_screenshot(
    frame: &Frame,
    system_name: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    use chrono::Local;
    use png::Encoder;
    // Get current local time
    let now = Local::now();

    // Generate random number 000-999
    let random = rand::random_range(0u32..1000);

    // Create filename: YYYYMMDDHHMMSSRRR.png
    let filename = format!("{}{:03}.png", now.format("%Y%m%d%H%M%S"), random);

    // Create screenshots directory structure
    let screenshots_dir = storage::data_dir().join("screenshots").join(system_name);
    fs::create_dir_all(&screenshots_dir)?;

    let filepath = screenshots_dir.join(&filename);

    // Convert RGBA buffer to RGB
    let mut rgb_data = Vec::with_capacity(frame.pixels.len() * 3);
    for pixel in &frame.pixels {
        let r = ((pixel >> 16) & 0xFF) as u8;
        let g = ((pixel >> 8) & 0xFF) as u8;
        let b = (pixel & 0xFF) as u8;
        rgb_data.push(r);
        rgb_data.push(g);
        rgb_data.push(b);
    }

    // Write PNG file
    let file = fs::File::create(&filepath)?;
    let mut encoder = Encoder::new(file, frame.width, frame.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);

    let mut writer = encoder.write_header()?;
    writer.write_image_data(&rgb_data)?;

    Ok(filepath.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32, color: impl Fn(u32, u32) -> u32) -> Frame {
        let mut frame = Frame::new(width, height);
        for (at, pixel) in frame.pixels.iter_mut().enumerate() {
            *pixel = color(at as u32 % width, at as u32 / width);
        }
        frame
    }

    #[test]
    fn a_thumbnail_has_the_shape_and_colors_of_the_picture() {
        // Red to the left and blue to the right, with pixels twice as high as wide
        let picture = frame(640, 200, |x, _| if x < 320 { 0xFF0000 } else { 0x0000FF });
        let file = thumbnail(&picture, 0.5, 100).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(file))
            .read_info()
            .unwrap();
        let mut data = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut data).unwrap();
        assert_eq!((info.width, info.height), (160, 100));
        assert_eq!(
            (&data[..3], &data[159 * 3..160 * 3]),
            (&[255, 0, 0][..], &[0, 0, 255][..])
        );

        // A small one is not made larger
        let small = frame(20, 10, |x, _| x);
        assert!(thumbnail(&small, 1.0, 100).is_some());
        assert_eq!(thumbnail(&frame(20, 10, |_, _| 5), 1.0, 100), None);
    }
}
