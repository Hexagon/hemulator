//! The picture of a machine, in the size and the colors that the client wants

use emu_core::types::Frame;
use emu_stream::Colors;

/// A picture with its brightness, and two colors with half as many pixels in both directions
pub struct Picture {
    pub width: usize,
    pub height: usize,
    /// One after the other
    pub data: Vec<u8>,
}

impl Picture {
    pub fn planes(&self) -> [&[u8]; 3] {
        let (light, colors) = self.data.split_at(self.width * self.height);
        let (blue, red) = colors.split_at(colors.len() / 2);
        [light, blue, red]
    }
}

/// How much red, green and blue give each value, in 1/65536, and what is added
struct Matrix([[i32; 4]; 3]);

impl Matrix {
    fn new(colors: Colors) -> Self {
        let (red, blue) = if colors.hd {
            (0.2126, 0.0722)
        } else {
            (0.299, 0.114)
        };
        let (light, color, black) = if colors.full {
            (1.0, 1.0, 0.0)
        } else {
            (219.0 / 255.0, 224.0 / 255.0, 16.0)
        };
        let row = |values: [f64; 3], add: f64| {
            let [r, g, b] = values.map(|value| (value * 65536.0).round() as i32);
            [r, g, b, ((add + 0.5) * 65536.0) as i32]
        };
        let green = 1.0 - red - blue;
        let to_blue = color / 2.0 / (1.0 - blue);
        let to_red = color / 2.0 / (1.0 - red);
        Self([
            row([red * light, green * light, blue * light], black),
            row(
                [-red * to_blue, -green * to_blue, (1.0 - blue) * to_blue],
                128.0,
            ),
            row(
                [(1.0 - red) * to_red, -green * to_red, -blue * to_red],
                128.0,
            ),
        ])
    }

    fn plane(&self, pixels: &[u32], index: usize) -> Vec<u8> {
        let [r, g, b, add] = self.0[index];
        let value = |&pixel: &u32| {
            let [blue, green, red, _] = pixel.to_le_bytes().map(i32::from);
            ((red * r + green * g + blue * b + add) >> 16).clamp(0, 255) as u8
        };
        pixels.iter().map(value).collect()
    }
}

/// Makes pictures for one client
pub struct Painter {
    width: usize,
    height: usize,
    matrix: Matrix,
    black: u8,
}

impl Painter {
    pub fn new(width: usize, height: usize, colors: Colors) -> Self {
        Self {
            width,
            height,
            matrix: Matrix::new(colors),
            black: if colors.full { 0 } else { 16 },
        }
    }

    /// As large as fits, with black beside it. `pixel_aspect` is the width of a pixel divided
    /// by its height.
    pub fn paint(&self, frame: &Frame, pixel_aspect: f64) -> Picture {
        let mut data = vec![128; self.width * self.height * 3 / 2];
        let (light, colors) = data.split_at_mut(self.width * self.height);
        light.fill(self.black);
        let (blue, red) = colors.split_at_mut(self.width * self.height / 4);

        let from = (frame.width as usize, frame.height as usize);
        if from.0 * from.1 > 0 && frame.pixels.len() >= from.0 * from.1 {
            let shape = from.0 as f64 * pixel_aspect / from.1 as f64;
            // Even numbers, since the colors have half the size
            let even = |size: f64, most: usize| ((size / 2.0).round() as usize * 2).clamp(2, most);
            let to = (
                even(self.height as f64 * shape, self.width),
                even(self.width as f64 / shape, self.height),
            );
            let pixels = &frame.pixels[..from.0 * from.1];
            for (index, (plane, half)) in [(light, 1), (blue, 2), (red, 2)].into_iter().enumerate()
            {
                let whole = (self.width / half, self.height / half);
                let to = (to.0 / half, to.1 / half);
                let source = self.matrix.plane(pixels, index);
                resize(&source, from, plane, whole, to);
            }
        }
        Picture {
            width: self.width,
            height: self.height,
            data,
        }
    }
}

/// Where a pixel of the result comes from: a pixel, and how much of the next one is in it,
/// of 256
fn steps(from: usize, to: usize) -> Vec<(usize, u32)> {
    // Pixels stay sharp when they get larger: only what is between two is mixed
    let sharpness = (to as f64 / from as f64).max(1.0);
    (0..to)
        .map(|at| {
            let place = (at as f64 + 0.5) * from as f64 / to as f64 - 0.5;
            let place = place.clamp(0.0, (from - 1) as f64);
            let part = (place.fract() - 0.5) * sharpness + 0.5;
            (place as usize, (part.clamp(0.0, 1.0) * 256.0) as u32)
        })
        .collect()
}

fn mix(a: u8, b: u8, part: u32) -> u8 {
    ((u32::from(a) * (256 - part) + u32::from(b) * part) >> 8) as u8
}

/// Put `source` in the middle of `target`, which is `whole` large, with the size `to`
fn resize(
    source: &[u8],
    from: (usize, usize),
    target: &mut [u8],
    whole: (usize, usize),
    to: (usize, usize),
) {
    let left = (whole.0 - to.0) / 2;
    let top = (whole.1 - to.1) / 2;
    let columns = steps(from.0, to.0);
    let wide = |row: usize| -> Vec<u8> {
        let row = &source[row * from.0..][..from.0];
        let value = |&(at, part): &(usize, u32)| {
            if part == 0 {
                row[at]
            } else {
                mix(row[at], row[(at + 1).min(from.0 - 1)], part)
            }
        };
        columns.iter().map(value).collect()
    };
    // The rows that the last one was mixed from
    let mut rows = (usize::MAX, Vec::new(), Vec::new());
    for (y, (at, part)) in steps(from.1, to.1).into_iter().enumerate() {
        if rows.0 != at {
            let first = if rows.0.wrapping_add(1) == at && !rows.2.is_empty() {
                std::mem::take(&mut rows.2)
            } else {
                wide(at)
            };
            rows = (at, first, Vec::new());
        }
        if part > 0 && rows.2.is_empty() {
            rows.2 = wide((at + 1).min(from.1 - 1));
        }
        let line = &mut target[(top + y) * whole.0 + left..][..to.0];
        if part == 0 {
            line.copy_from_slice(&rows.1);
        } else {
            for (pixel, (&a, &b)) in line.iter_mut().zip(rows.1.iter().zip(&rows.2)) {
                *pixel = mix(a, b, part);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TV: Colors = Colors {
        hd: true,
        full: false,
    };

    fn frame(width: u32, height: u32, pixels: Vec<u32>) -> Frame {
        Frame {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn colors_are_as_in_the_standard() {
        // White, black, red and blue in BT.709 with limited range
        for (color, expected) in [
            (0xff_ffff, [235, 128, 128]),
            (0x00_0000, [16, 128, 128]),
            (0xff_0000, [63, 102, 240]),
            (0x00_00ff, [32, 240, 118]),
        ] {
            let picture = Painter::new(64, 64, TV).paint(&frame(2, 2, vec![color; 4]), 1.0);
            let found = picture.planes().map(|plane| plane[plane.len() / 2]);
            assert_eq!(found, expected, "{color:06x}");
        }
        let full = Colors {
            hd: false,
            full: true,
        };
        let picture = Painter::new(64, 64, full).paint(&frame(1, 1, vec![0xff_0000]), 1.0);
        assert_eq!(picture.planes().map(|plane| plane[0]), [76, 85, 255]);
    }

    #[test]
    fn the_picture_keeps_its_shape_and_its_sharp_edges() {
        let pixels = vec![0xff_ffff, 0, 0xff_ffff, 0];
        let picture = Painter::new(320, 180, TV).paint(&frame(2, 2, pixels), 1.0);
        let row = &picture.planes()[0][100 * 320..][..320];
        // 180 wide in the middle
        assert!(row[..70]
            .iter()
            .chain(&row[250..])
            .all(|&light| light == 16));
        assert!(row[70..160].iter().all(|&light| light == 235));
        assert!(row[160..250].iter().all(|&light| light == 16));

        let high = Painter::new(320, 180, TV).paint(&frame(2, 2, vec![0xff_ffff; 4]), 4.0);
        let column: Vec<u8> = high.planes()[0].chunks(320).map(|row| row[9]).collect();
        assert_eq!(column.iter().filter(|&&light| light == 235).count(), 80);
    }

    #[test]
    fn any_size_works() {
        for (width, height) in [(1, 1), (3, 5), (256, 240), (1, 400), (1600, 1200)] {
            let pixels = vec![0x80_8080; (width * height) as usize];
            let picture = Painter::new(640, 360, TV).paint(&frame(width, height, pixels), 1.1);
            assert_eq!(picture.data.len(), 640 * 360 * 3 / 2);
        }
        Painter::new(64, 64, TV).paint(&frame(0, 0, vec![]), 1.0);
    }
}
