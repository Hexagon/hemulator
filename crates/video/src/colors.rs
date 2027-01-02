//! Pixels as an encoder takes them: the brightness of each, and then a color for each four
//! (NV12), by BT.709 with 16 to 235

/// `planes` has room for one and a half bytes for each pixel. The width and the height are even.
pub fn to_planes(pixels: &[u32], width: usize, planes: &mut [u8]) {
    let (light, color) = planes.split_at_mut(pixels.len());
    for (light, &pixel) in light.iter_mut().zip(pixels) {
        let [b, g, r, _] = pixel.to_le_bytes().map(i32::from);
        *light = ((11_966 * r + 40_254 * g + 4_064 * b + (16 << 16) + 32_768) >> 16) as u8;
    }
    let rows = pixels.chunks_exact(width * 2);
    for (rows, color) in rows.zip(color.chunks_exact_mut(width)) {
        let (above, below) = rows.split_at(width);
        let pairs = above
            .as_chunks::<2>()
            .0
            .iter()
            .zip(below.as_chunks::<2>().0);
        for (([a, b], [c, d]), color) in pairs.zip(color.as_chunks_mut::<2>().0) {
            // The sums of four, for red and blue at once
            let red_blue: u32 = [a, b, c, d].iter().map(|&p| p & 0xff_00ff).sum();
            let green: u32 = [a, b, c, d].iter().map(|&p| p >> 8 & 0xff).sum();
            let (r, g, b) = (red_blue >> 16, green, red_blue & 0xffff);
            let (r, g, b) = (r as i32, g as i32, b as i32);
            let middle = (128 << 18) + (1 << 17);
            *color = [
                ((-6_596 * r - 22_189 * g + 28_785 * b + middle) >> 18) as u8,
                ((28_785 * r - 26_145 * g - 2_640 * b + middle) >> 18) as u8,
            ];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_colors_are_right() {
        // White, black, red, green and blue by BT.709
        for (pixel, expected) in [
            (0xff_ffff, [235, 128, 128]),
            (0, [16, 128, 128]),
            (0xff_0000, [63, 102, 240]),
            (0x00_ff00, [173, 42, 26]),
            (0x00_00ff, [32, 240, 118]),
        ] {
            let mut planes = [0; 6];
            to_planes(&[pixel; 4], 2, &mut planes);
            let [a, b, c, d, blue, red] = planes;
            assert!(a == b && b == c && c == d);
            for (got, wanted) in [a, blue, red].into_iter().zip(expected) {
                assert!(got.abs_diff(wanted) <= 1, "{pixel:x}: {got} {wanted}");
            }
        }
    }

    #[test]
    fn the_color_is_the_middle_of_four() {
        let mut planes = [0; 6];
        to_planes(&[0xff_ffff, 0, 0, 0xff_ffff], 2, &mut planes);
        assert_eq!(planes, [235, 16, 16, 235, 128, 128]);
    }
}
