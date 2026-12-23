//! The picture on the LCD glass: a background and one image per segment.

use crate::cpu::SegmentBits;

/// Premultiplied RGBA pixels.
pub type Rgba = [u8; 4];

/// The image of one LCD segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Segment number, see [`SegmentBits`].
    pub index: usize,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub pixels: Vec<Rgba>,
}

/// Everything needed to draw the display of a handheld.
#[derive(Debug, Clone)]
pub struct Artwork {
    pub width: u32,
    pub height: u32,
    /// 0xAARRGGBB pixels shown where no segment is on.
    pub background: Vec<u32>,
    /// In drawing order. Several entries may share a number.
    pub segments: Vec<Segment>,
}

impl Artwork {
    /// Draw the background and the segments that are on.
    pub fn render(&self, on: &SegmentBits, pixels: &mut [u32]) {
        pixels.copy_from_slice(&self.background);
        for segment in &self.segments {
            if on[segment.index / 64] >> (segment.index % 64) & 1 != 0 {
                self.draw(segment, pixels);
            }
        }
    }

    fn draw(&self, segment: &Segment, pixels: &mut [u32]) {
        if segment.width == 0 || segment.x >= self.width {
            return;
        }
        let visible = (self.width - segment.x).min(segment.width) as usize;
        let rows = segment.pixels.chunks_exact(segment.width as usize);
        for (y, row) in (segment.y..self.height).zip(rows) {
            let start = (y * self.width + segment.x) as usize;
            for (dst, src) in pixels[start..start + visible].iter_mut().zip(row) {
                if src[3] != 0 {
                    *dst = blend(*dst, *src);
                }
            }
        }
    }
}

/// Draw a premultiplied pixel over an opaque one.
pub fn blend(below: u32, above: Rgba) -> u32 {
    let through = 255 - u32::from(above[3]);
    let channel = |shift: u32, value: u8| {
        let mixed = u32::from(value) + ((below >> shift & 0xFF) * through + 127) / 255;
        mixed.min(255) << shift
    };
    0xFF00_0000 | channel(16, above[0]) | channel(8, above[1]) | channel(0, above[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_only_active_segments_and_clips() {
        let art = Artwork {
            width: 3,
            height: 2,
            background: vec![0xFFFF_FFFF; 6],
            segments: vec![
                Segment {
                    index: 65,
                    x: 2,
                    y: 1,
                    width: 2,
                    pixels: vec![[0, 0, 0, 255]; 4],
                },
                Segment {
                    index: 3,
                    x: 0,
                    y: 0,
                    width: 1,
                    pixels: vec![[0, 0, 0, 128]],
                },
            ],
        };
        let mut out = vec![0; 6];
        art.render(&[0, 2, 0, 0], &mut out);
        assert_eq!(out[5], 0xFF00_0000);
        assert!(out[..5].iter().all(|p| *p == 0xFFFF_FFFF));
        art.render(&[8, 0, 0, 0], &mut out);
        assert_eq!(out[0], 0xFF7F_7F7F);
        assert_eq!(out[5], 0xFFFF_FFFF);
    }
}
