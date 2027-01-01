//! What emulated cards share when they draw with a compute program: knowing what the card has
//! not seen of a memory, and dividing what is drawn among squares of the picture

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

/// Which parts of a memory have changed, in bits
pub struct Changed(Box<[AtomicU64]>);

impl Changed {
    /// Values in a part
    pub const PART: usize = 2048;

    /// For a memory with `len` values, which all have changed
    pub fn new(len: usize) -> Self {
        let words = len.div_ceil(Self::PART * 64).max(1);
        Self((0..words).map(|_| AtomicU64::new(u64::MAX)).collect())
    }

    #[inline]
    pub fn mark(&self, address: usize) {
        let part = address / Self::PART;
        let (word, bit) = (&self.0[part / 64 % self.0.len()], 1 << (part % 64));
        if word.load(Ordering::Relaxed) & bit == 0 {
            word.fetch_or(bit, Ordering::Relaxed);
        }
    }

    pub fn mark_all(&self, range: Range<usize>) {
        for part in range.start / Self::PART..range.end.div_ceil(Self::PART) {
            self.mark(part * Self::PART);
        }
    }

    /// The changed parts of a memory with `len` values, which then count as unchanged
    pub fn take(&self, len: usize) -> Vec<Range<usize>> {
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for (index, word) in self.0.iter().enumerate() {
            let mut bits = word.swap(0, Ordering::Relaxed);
            while bits != 0 {
                let start = (index * 64 + bits.trailing_zeros() as usize) * Self::PART;
                bits &= bits - 1;
                let range = start.min(len)..(start + Self::PART).min(len);
                match ranges.last_mut() {
                    Some(last) if last.end == range.start => last.end = range.end,
                    _ if range.is_empty() => {}
                    _ => ranges.push(range),
                }
            }
        }
        ranges
    }
}

/// Width and height of a square
pub const TILE: usize = 16;

/// Lists of what touches each square of the picture
#[derive(Default)]
pub struct Tiles(Vec<(u32, u32)>);

/// Where the lists are in the words for the card
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lists {
    /// Three words for each square: its row (upper half) and column, where its list begins
    /// after `lists`, and the length of the list
    pub start: usize,
    pub squares: usize,
    pub lists: usize,
}

impl Tiles {
    /// Put the thing `at` in the lists of the squares where it has pixels. Its rows, from
    /// `first`, have these columns. Returns the columns of all rows.
    pub fn touch(&mut self, at: u32, first: usize, rows: &[Range<i32>]) -> Range<usize> {
        let mut row = 0;
        let (mut left, mut right) = (i32::MAX, 0);
        while row < rows.len() {
            let tile = (first + row) / TILE;
            let end = ((tile + 1) * TILE - first).min(rows.len());
            let (mut from, mut to) = (i32::MAX, 0);
            for row in rows[row..end].iter().filter(|row| row.start < row.end) {
                (from, to) = (from.min(row.start), to.max(row.end));
            }
            if from < to {
                for column in from as usize / TILE..(to as usize).div_ceil(TILE) {
                    self.0.push(((tile as u32) << 16 | column as u32, at));
                }
            }
            (left, right) = (left.min(from), right.max(to));
            row = end;
        }
        if left < right {
            left as usize..right as usize
        } else {
            0..0
        }
    }

    /// Add the lists to the words, and start again
    pub fn finish(&mut self, words: &mut Vec<u32>) -> Lists {
        // The order within a square stays.
        self.0.sort_by_key(|(tile, _)| *tile);
        let squares = self.0.chunk_by(|a, b| a.0 == b.0);
        let start = words.len();
        let mut offset = 0;
        for square in squares {
            words.extend([square[0].0, offset, square.len() as u32]);
            offset += square.len() as u32;
        }
        let lists = Lists {
            start,
            squares: (words.len() - start) / 3,
            lists: words.len(),
        };
        words.extend(self.0.drain(..).map(|(_, at)| at));
        lists
    }
}

/// First and last column of a row in one word
pub fn span(row: Range<i32>) -> u32 {
    if row.start >= row.end {
        return 0;
    }
    row.start as u32 | (row.end as u32) << 16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_parts_are_taken_once() {
        const PART: usize = Changed::PART;
        let changed = Changed::new(PART * 100 + 5);
        let all = changed.take(PART * 100 + 5);
        assert_eq!((all.len(), all[0].clone()), (1, 0..PART * 100 + 5));
        assert!(changed.take(PART * 100 + 5).is_empty());
        changed.mark(PART * 3 + 7);
        changed.mark_all(PART * 64 - 1..PART * 65 + 1);
        let ranges = [PART * 3..PART * 4, PART * 63..PART * 66];
        assert_eq!(changed.take(PART * 100 + 5), ranges);
    }

    #[test]
    fn squares_have_their_things_in_order() {
        let mut tiles = Tiles::default();
        // Rows 15 and 16, the second one in two squares
        assert_eq!(tiles.touch(70, 15, &[0..4, 10..20]), 0..20);
        assert_eq!(tiles.touch(80, 16, &[17..18, 5..5]), 17..18);
        assert_eq!(tiles.touch(90, 0, &[3..3, 4..4]), 0..0);
        let mut words = vec![9];
        let lists = tiles.finish(&mut words);
        let (start, squares) = (1, 3);
        assert_eq!(
            lists,
            Lists {
                start,
                squares,
                lists: 10
            }
        );
        assert_eq!(words[1..10], [0, 0, 1, 0x1_0000, 1, 1, 0x1_0001, 2, 2]);
        assert_eq!(words[10..], [70, 70, 70, 80]);
    }
}
