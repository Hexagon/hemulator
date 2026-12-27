//! The display: up to four colors in two planes of one bit per pixel

use emu_core::serde_state::Blob;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Display {
    #[serde(serialize_with = "save_planes", deserialize_with = "load_planes")]
    planes: [Vec<bool>; 2],
    width: usize,
    height: usize,
    /// Width and height of what the program sees as a pixel. SUPER-CHIP 1.1 has the
    /// same picture for both resolutions and draws larger pixels in the low one.
    /// Not in states of version 0.0.47 and older.
    #[serde(default = "small")]
    pixel_size: usize,
}

fn small() -> usize {
    1
}

fn save_planes<S: Serializer>(planes: &[Vec<bool>; 2], s: S) -> Result<S::Ok, S::Error> {
    planes
        .each_ref()
        .map(|plane| Blob(plane.iter().map(|&lit| lit as u8).collect()))
        .serialize(s)
}

fn load_planes<'de, D: Deserializer<'de>>(d: D) -> Result<[Vec<bool>; 2], D::Error> {
    let planes = <[Blob<u8>; 2]>::deserialize(d)?;
    Ok(planes.map(|plane| plane.0.into_iter().map(|lit| lit != 0).collect()))
}

impl Display {
    pub fn new((width, height): (usize, usize)) -> Self {
        let pixels = width * height;
        Self {
            planes: [vec![false; pixels], vec![false; pixels]],
            width,
            height,
            pixel_size: small(),
        }
    }

    pub fn pixel_size(&self) -> usize {
        self.pixel_size
    }

    /// Change the size of the pixels that sprites are drawn with. The picture stays.
    pub fn set_pixel_size(&mut self, size: usize) {
        self.pixel_size = size;
    }

    /// Show the same picture with twice the width and height.
    pub fn double(&mut self) {
        let width = self.width;
        for plane in &mut self.planes {
            let rows = plane.chunks(width).flat_map(|row| [row, row]);
            *plane = rows.flatten().flat_map(|&lit| [lit, lit]).collect();
        }
        self.width *= 2;
        self.height *= 2;
        self.pixel_size *= 2;
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    pub fn plane(&self, index: usize) -> &[bool] {
        &self.planes[index]
    }

    /// Whether a display from a save state can be used
    pub fn is_valid(&self) -> bool {
        let kinds = matches!(
            (self.width, self.height, self.pixel_size),
            (64, 32, 1) | (64, 64, 1) | (128, 64, 1 | 2)
        );
        kinds
            && self
                .planes
                .iter()
                .all(|plane| plane.len() == self.width * self.height)
    }

    fn selected(&mut self, planes: u8) -> impl Iterator<Item = &mut Vec<bool>> {
        self.planes
            .iter_mut()
            .enumerate()
            .filter(move |(index, _)| planes & (1 << index) != 0)
            .map(|(_, plane)| plane)
    }

    /// Clear the planes in the bit mask
    pub fn clear(&mut self, planes: u8) {
        self.selected(planes).for_each(|plane| plane.fill(false));
    }

    /// Move the picture, always by the smallest pixels. Those that leave it are lost.
    pub fn scroll(&mut self, planes: u8, right: isize, down: isize) {
        let (width, height) = (self.width as isize, self.height as isize);
        for plane in self.selected(planes) {
            let old = std::mem::take(plane);
            *plane = (0..height)
                .flat_map(|y| (0..width).map(move |x| (x - right, y - down)))
                .map(|(x, y)| {
                    (0..width).contains(&x)
                        && (0..height).contains(&y)
                        && old[(y * width + x) as usize]
                })
                .collect();
        }
    }

    /// Flip the pixels of a sprite in one plane. The position wraps around the
    /// screen; what sticks out is cut off, or continues on the other side if
    /// `wrap` is set. `rows` holds the pixels from bit 15 down.
    /// Returns the number of rows in which a lit pixel was put out.
    pub fn draw(
        &mut self,
        plane: usize,
        (x, y): (u8, u8),
        sprite_width: usize,
        rows: impl Iterator<Item = u16>,
        wrap: bool,
    ) -> u8 {
        let size = self.pixel_size;
        let (width, height) = (self.width / size, self.height / size);
        let (left, top) = (x as usize % width, y as usize % height);
        let mut rows_hit = 0;
        for (row, bits) in rows.enumerate() {
            let mut hit = false;
            for column in 0..sprite_width {
                if bits & (0x8000 >> column) == 0 {
                    continue;
                }
                let (mut x, mut y) = (left + column, top + row);
                if wrap {
                    x %= width;
                    y %= height;
                } else if x >= width || y >= height {
                    continue;
                }
                for part in 0..size * size {
                    let (x, y) = (x * size + part % size, y * size + part / size);
                    let pixel = &mut self.planes[plane][y * self.width + x];
                    hit |= *pixel;
                    *pixel = !*pixel;
                }
            }
            rows_hit += hit as u8;
        }
        rows_hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(display: &Display, plane: usize) -> Vec<(usize, usize)> {
        let pixels = display.plane(plane).iter().enumerate();
        pixels
            .filter(|(_, &lit)| lit)
            .map(|(i, _)| (i % display.width, i / display.width))
            .collect()
    }

    fn dot(display: &mut Display, plane: usize, x: u8, y: u8) -> bool {
        display.draw(plane, (x, y), 8, [0x8000].into_iter(), false) > 0
    }

    #[test]
    fn sprites_toggle_pixels() {
        let mut display = Display::new((64, 32));
        assert!(!dot(&mut display, 0, 3, 4));
        assert!(!dot(&mut display, 1, 3, 4), "planes are independent");
        assert!(dot(&mut display, 0, 3, 4));
        assert!(lit(&display, 0).is_empty());
        assert_eq!(lit(&display, 1), [(3, 4)]);
        // The position wraps
        dot(&mut display, 0, 64 + 5, 32 + 6);
        assert_eq!(lit(&display, 0), [(5, 6)]);
    }

    #[test]
    fn sprites_at_the_edge() {
        let rows = [0xC000, 0xC000];
        let mut display = Display::new((64, 32));
        display.draw(0, (63, 31), 8, rows.into_iter(), false);
        assert_eq!(lit(&display, 0), [(63, 31)]);
        display.clear(1);
        display.draw(0, (63, 31), 8, rows.into_iter(), true);
        assert_eq!(lit(&display, 0), [(0, 0), (63, 0), (0, 31), (63, 31)]);
    }

    #[test]
    fn scrolling() {
        let mut display = Display::new((128, 64));
        for plane in 0..2 {
            dot(&mut display, plane, 0, 0);
            dot(&mut display, plane, 124, 60);
        }
        display.scroll(1, 0, 3);
        assert_eq!(lit(&display, 0), [(0, 3), (124, 63)]);
        display.scroll(1, 4, 0);
        assert_eq!(lit(&display, 0), [(4, 3)]);
        display.scroll(1, -4, -3);
        assert_eq!(lit(&display, 0), [(0, 0)]);
        display.scroll(1, -4, 0);
        assert!(lit(&display, 0).is_empty());
        assert_eq!(lit(&display, 1), [(0, 0), (124, 60)], "not selected");
    }
}
