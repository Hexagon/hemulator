//! Keeps track of which RAM holds decoded instructions
//!
//! A processor core that keeps decoded instructions has to notice when the
//! memory they came from is written, by itself, by DMA or by firmware. The
//! owner of the RAM calls [`CodeWatch::written`] for every write; the core
//! marks what it has decoded and collects the pages that changed.

/// Bytes per page
pub const PAGE_SIZE: usize = 4096;
/// Bytes per tracked piece of a page (64 pieces, one bit each)
const PIECE_SHIFT: usize = 6;

/// Marks for a RAM array, by offset in the array
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct CodeWatch {
    /// Per page: which 64-byte pieces hold decoded instructions
    pieces: Vec<u64>,
    /// Marked pieces that have been written since [`CodeWatch::take_changes`]
    changes: Vec<(u32, u64)>,
}

impl CodeWatch {
    /// Whether it watches as much memory as `other`
    pub fn has_size_of(&self, other: &CodeWatch) -> bool {
        self.pieces.len() == other.pieces.len()
    }

    /// For `size` bytes of RAM
    pub fn new(size: usize) -> Self {
        Self {
            pieces: vec![0; size.div_ceil(PAGE_SIZE)],
            changes: Vec::new(),
        }
    }

    /// The pieces that `len` bytes from `offset` touch, within the page
    pub fn mask(offset: usize, len: usize) -> u64 {
        let first = (offset % PAGE_SIZE) >> PIECE_SHIFT;
        let last = ((offset % PAGE_SIZE + len.max(1) - 1) >> PIECE_SHIFT).min(63);
        (u64::MAX >> (63 - (last - first))) << first
    }

    /// Whether the page with `offset` holds decoded instructions
    #[inline]
    pub fn is_marked(&self, offset: usize) -> bool {
        self.pieces[offset / PAGE_SIZE] != 0
    }

    /// Add to the marks of page number `page`
    pub fn mark_more(&mut self, page: usize, pieces: u64) {
        self.pieces[page] |= pieces;
    }

    /// Set the marks of page number `page`
    pub fn mark(&mut self, page: usize, pieces: u64) {
        self.pieces[page] = pieces;
    }

    /// A byte at `offset` was written. Returns whether it held instructions.
    #[inline]
    pub fn written(&mut self, offset: usize) -> bool {
        let page = offset / PAGE_SIZE;
        let bit = 1 << ((offset % PAGE_SIZE) >> PIECE_SHIFT);
        if self.pieces[page] & bit == 0 {
            return false;
        }
        self.pieces[page] &= !bit;
        self.changes.push((page as u32, bit));
        true
    }

    /// `len` bytes from `offset` were written.
    pub fn block_written(&mut self, offset: usize, len: usize) {
        const PIECE: usize = 1 << PIECE_SHIFT;
        for piece in offset / PIECE..(offset + len).div_ceil(PIECE) {
            self.written(piece * PIECE);
        }
    }

    /// Everything was written (memory cleared or exchanged)
    pub fn all_written(&mut self) {
        for (page, pieces) in self.pieces.iter_mut().enumerate() {
            if *pieces != 0 {
                self.changes.push((page as u32, std::mem::take(pieces)));
            }
        }
    }

    /// Whether marked memory has been written
    #[inline]
    pub fn has_changes(&self) -> bool {
        !self.changes.is_empty()
    }

    /// Page number and pieces of the marked memory that has been written
    pub fn take_changes(&mut self) -> Vec<(u32, u64)> {
        std::mem::take(&mut self.changes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_to_marked_memory_are_changes() {
        let mut watch = CodeWatch::new(3 * PAGE_SIZE);
        assert_eq!(CodeWatch::mask(PAGE_SIZE + 60, 8), 0b11);
        assert_eq!(CodeWatch::mask(PAGE_SIZE - 1, 1), 1 << 63);
        assert_eq!(CodeWatch::mask(0, PAGE_SIZE), u64::MAX);
        watch.mark(1, CodeWatch::mask(PAGE_SIZE + 60, 8));
        assert!(watch.is_marked(PAGE_SIZE) && !watch.is_marked(0));
        assert!(!watch.written(PAGE_SIZE + 128));
        assert!(!watch.has_changes());
        assert!(watch.written(PAGE_SIZE + 64));
        assert_eq!(watch.take_changes(), [(1, 0b10)]);
        watch.all_written();
        assert_eq!(watch.take_changes(), [(1, 0b01)]);

        // Blocks: the pieces that they touch, also in the next page
        watch.mark(0, u64::MAX);
        watch.mark(1, u64::MAX);
        watch.block_written(PAGE_SIZE - 65, 130);
        let changes = [(0, 1 << 62), (0, 1 << 63), (1, 0b01), (1, 0b10)];
        assert_eq!(watch.take_changes(), changes);
        watch.block_written(PAGE_SIZE + 128, 64);
        watch.block_written(0, 0);
        assert_eq!(watch.take_changes(), [(1, 0b100)]);
    }
}
