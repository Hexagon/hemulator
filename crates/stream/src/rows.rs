//! Pictures that are larger than what was drawn.
//!
//! Many consoles draw 240 rows, and what shows them doubles each. The N64 also puts a column
//! halfway between each two that the game drew. The client makes a picture larger anyway, and in
//! the same way. So what was drawn is as good, and takes half or a quarter of the time to pack,
//! send and unpack.

/// How many such pictures in a row are enough, at first and at most. A new size costs a whole
/// picture, so one that goes back and forth has to wait longer each time.
const FIRST_WAIT: u32 = 10;
const LONGEST_WAIT: u32 = 2400;

/// Waits until the pictures have been such for a while
struct Wait {
    seen: u32,
    enough: u32,
}

impl Default for Wait {
    fn default() -> Self {
        Self {
            seen: 0,
            enough: FIRST_WAIT,
        }
    }
}

impl Wait {
    /// Whether it has been so long enough. `says_something` is false for a picture that may be
    /// such by chance.
    fn is_over(&mut self, is_such: bool, says_something: impl FnOnce() -> bool) -> bool {
        if !is_such {
            if self.seen >= self.enough {
                self.enough = (self.enough * 2).min(LONGEST_WAIT);
            }
            self.seen = 0;
        } else if self.seen < self.enough && says_something() {
            self.seen += 1;
        }
        self.seen >= self.enough
    }
}

/// A picture, and its size in pixels
type Sized<'a> = (&'a [u32], (usize, usize));

#[derive(Default)]
pub struct Rows {
    half: Vec<u32>,
    rows: Wait,
    columns: Wait,
    /// Whether the rows are doubled from the second one on, below one that is empty
    is_lower: bool,
}

impl Rows {
    /// The picture as it was drawn, when it has been larger than that for a while
    pub fn halve<'a>(
        &'a mut self,
        pixels: &'a [u32],
        (width, height): (usize, usize),
    ) -> Option<Sized<'a>> {
        let pixels = pixels.get(..width * height)?;
        if width == 0 || height == 0 {
            return None;
        }
        // The one of the last picture first, as both fit for a picture with one color
        let first = self.is_lower;
        let is_double = height % 2 == 0
            && [first, !first].into_iter().any(|is_lower| {
                let is_double = is_double(pixels, width, is_lower);
                if is_double && is_lower != self.is_lower {
                    self.is_lower = is_lower;
                    self.rows.seen = 0;
                }
                is_double
            });
        // One color says nothing, such as between two scenes
        let many = || pixels.iter().any(|&pixel| pixel != pixels[0]);
        let has_rows = self.rows.is_over(is_double, many);
        let (from, step) = match has_rows {
            true => (usize::from(self.is_lower), 2),
            false => (0, 1),
        };
        let rows = || pixels.chunks_exact(width).skip(from).step_by(step);

        let is_between = width % 2 == 0 && rows().all(is_between);
        let drawn = || rows().any(|row| row.iter().step_by(2).any(|&pixel| pixel != row[0]));
        let has_columns = self.columns.is_over(is_between, drawn);
        if !has_rows && !has_columns {
            return None;
        }
        self.half.clear();
        for row in rows() {
            if has_columns {
                self.half.extend(row.iter().step_by(2));
            } else {
                self.half.extend_from_slice(row);
            }
        }
        let size = (width / (1 + usize::from(has_columns)), height / step);
        Some((&self.half, size))
    }
}

fn is_double(pixels: &[u32], width: usize, is_lower: bool) -> bool {
    let mut pairs = pixels;
    if is_lower {
        let (first, rest) = pixels.split_at(width);
        if first.iter().any(|&pixel| pixel != first[0]) {
            return false;
        }
        pairs = rest;
    }
    pairs.chunks_exact(width * 2).all(|rows| {
        let (row, next) = rows.split_at(width);
        row == next
    })
}

/// Whether every other pixel is halfway between those beside it, rounded up or down
fn is_between(row: &[u32]) -> bool {
    const LOWEST: u32 = 0x01_0101;
    // Eight at a time, without leaving the loop, is much faster
    row.windows(3).step_by(2).fold(true, |so_far, three| {
        let (a, b) = (three[0] & 0xff_ffff, three[2] & 0xff_ffff);
        // All three colors at once
        let odd = (a ^ b) & LOWEST;
        let down = (a & b) + (((a ^ b) & !LOWEST) >> 1);
        let now = three[1] & 0xff_ffff;
        so_far & (now.wrapping_sub(down) & !odd == 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (usize, usize) = (3, 4);
    const DOUBLE: [u32; 12] = [1, 2, 9, 1, 2, 9, 4, 5, 6, 4, 5, 6];
    const SINGLE: [u32; 12] = [1, 2, 9, 1, 2, 9, 4, 5, 6, 4, 5, 7];

    /// How many pictures it takes until half is enough
    fn wait(rows: &mut Rows, pixels: &[u32], size: (usize, usize)) -> usize {
        1 + (0..10_000)
            .take_while(|_| rows.halve(pixels, size).is_none())
            .count()
    }

    #[test]
    fn double_rows_are_left_out_after_a_while() {
        let mut rows = Rows::default();
        assert_eq!(wait(&mut rows, &DOUBLE, SIZE), 10);
        let half = [1, 2, 9, 4, 5, 6];
        assert_eq!(rows.halve(&DOUBLE, SIZE), Some((half.as_slice(), (3, 2))));
        // One color is double too
        assert_eq!(
            rows.halve(&[7; 12], SIZE),
            Some(([7; 6].as_slice(), (3, 2)))
        );
        // At once, as it would be wrong otherwise
        assert_eq!(rows.halve(&SINGLE, SIZE), None);
        assert_eq!(wait(&mut rows, &DOUBLE, SIZE), 20);
    }

    #[test]
    fn rows_may_be_doubled_below_an_empty_one() {
        let pixels = [0, 0, 0, 1, 2, 9, 1, 2, 9, 4, 5, 6, 4, 5, 6, 7, 8, 8];
        let mut rows = Rows::default();
        assert_eq!(wait(&mut rows, &pixels, (3, 6)), 10);
        let half = [1, 2, 9, 4, 5, 6, 7, 8, 8];
        assert_eq!(rows.halve(&pixels, (3, 6)), Some((half.as_slice(), (3, 3))));
        // The first row is needed when there is something in it
        let mut pixels = pixels;
        pixels[1] = 1;
        assert_eq!(rows.halve(&pixels, (3, 6)), None);
    }

    #[test]
    fn columns_halfway_are_left_out_after_a_while() {
        // Each color is rounded on its own, and the last column has nothing after it
        let pixels = [0x10_2030, 0x11_2231, 0x12_2533, 0x9_1219, 0, 5];
        let mut rows = Rows::default();
        assert_eq!(wait(&mut rows, &pixels, (6, 1)), 10);
        let half = [0x10_2030, 0x12_2533, 0];
        assert_eq!(rows.halve(&pixels, (6, 1)), Some((half.as_slice(), (3, 1))));
        for other in [0x11_2331, 0x10_2231, 0x11_2230] {
            let mut pixels = pixels;
            pixels[1] = other;
            let is_near = other == 0x11_2331;
            assert_eq!(is_between(&pixels), is_near, "{other:x}");
        }
    }

    #[test]
    fn one_color_or_an_odd_height_says_nothing() {
        let mut rows = Rows::default();
        for _ in 0..50 {
            assert_eq!(rows.halve(&[7; 12], SIZE), None);
            assert_eq!(rows.halve(&[1, 2, 3, 4, 5], (1, 5)), None);
            assert_eq!(rows.halve(&[], (0, 0)), None);
        }
    }
}
