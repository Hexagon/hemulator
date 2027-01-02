//! Pictures in which each row is there twice.
//!
//! Many consoles draw 240 rows, and what shows them doubles each. Half of such a picture is as
//! good, and takes half the time to pack, send and unpack.

/// How many such pictures in a row are enough, at first and at most. A new size costs a whole
/// picture, so one that goes back and forth has to wait longer each time.
const FIRST_WAIT: u32 = 10;
const LONGEST_WAIT: u32 = 2400;

pub struct Rows {
    half: Vec<u32>,
    seen: u32,
    enough: u32,
}

impl Default for Rows {
    fn default() -> Self {
        Self {
            half: Vec::new(),
            seen: 0,
            enough: FIRST_WAIT,
        }
    }
}

impl Rows {
    /// Every other row, when the others have been the same for a while. Otherwise `None`.
    pub fn halve(&mut self, pixels: &[u32], (width, height): (usize, usize)) -> Option<&[u32]> {
        let pixels = pixels.get(..width * height)?;
        if width == 0 || height == 0 {
            return None;
        }
        let is_double = height % 2 == 0
            && pixels.chunks_exact(width * 2).all(|rows| {
                let (row, next) = rows.split_at(width);
                row == next
            });
        if !is_double {
            if self.seen >= self.enough {
                self.enough = (self.enough * 2).min(LONGEST_WAIT);
            }
            self.seen = 0;
            return None;
        }
        // One color says nothing, such as between two scenes
        if self.seen < self.enough {
            if pixels.iter().all(|&pixel| pixel == pixels[0]) {
                return None;
            }
            self.seen += 1;
            if self.seen < self.enough {
                return None;
            }
        }
        self.half.clear();
        for rows in pixels.chunks_exact(width * 2) {
            self.half.extend_from_slice(&rows[..width]);
        }
        Some(&self.half)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (usize, usize) = (3, 4);
    const DOUBLE: [u32; 12] = [1, 2, 3, 1, 2, 3, 4, 5, 6, 4, 5, 6];
    const SINGLE: [u32; 12] = [1, 2, 3, 1, 2, 3, 4, 5, 6, 4, 5, 7];

    /// How many pictures it takes until half is enough
    fn wait(rows: &mut Rows) -> usize {
        1 + (0..10_000)
            .take_while(|_| rows.halve(&DOUBLE, SIZE).is_none())
            .count()
    }

    #[test]
    fn double_rows_are_left_out_after_a_while() {
        let mut rows = Rows::default();
        assert_eq!(wait(&mut rows), 10);
        assert_eq!(
            rows.halve(&DOUBLE, SIZE),
            Some([1, 2, 3, 4, 5, 6].as_slice())
        );
        // One color is double too
        assert_eq!(rows.halve(&[7; 12], SIZE), Some([7; 6].as_slice()));
        // At once, as it would be wrong otherwise
        assert_eq!(rows.halve(&SINGLE, SIZE), None);
        assert_eq!(wait(&mut rows), 20);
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
