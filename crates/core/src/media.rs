//! What a frontend needs to know to save media that the guest writes to.

use std::collections::BTreeSet;
use std::ops::Range;

/// Bytes that are saved together
const BLOCK: usize = 0x1_0000;

/// The parts of an image that the guest has written since it was saved, so that
/// a large hard disk does not have to be saved as a whole.
#[derive(Debug, Clone, Default)]
pub struct MediaChanges {
    blocks: BTreeSet<usize>,
    everything: bool,
}

impl MediaChanges {
    /// The bytes in `range` were written.
    pub fn mark(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            self.blocks
                .extend(range.start / BLOCK..=(range.end - 1) / BLOCK);
        }
    }

    /// Any part may have been written.
    pub fn mark_all(&mut self) {
        self.everything = true;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty() && !self.everything
    }

    /// The changed parts of an image of `len` bytes, in order.
    pub fn ranges(&self, len: usize) -> Vec<Range<usize>> {
        if self.everything {
            return std::iter::once(0..len).collect();
        }
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for block in &self.blocks {
            let start = (block * BLOCK).min(len);
            let end = (start + BLOCK).min(len);
            match ranges.last_mut() {
                Some(last) if last.end == start => last.end = end,
                _ => ranges.push(start..end),
            }
        }
        ranges.retain(|r| !r.is_empty());
        ranges
    }
}

/// The save file of RAM that a battery keeps. It holds what was last saved, so
/// that writes to the RAM cost nothing extra.
#[derive(Debug, Clone, Default)]
pub struct SaveFile {
    saved: Option<Vec<u8>>,
}

impl SaveFile {
    /// Fill `ram` from a save file. Without data the RAM stays as it is.
    pub fn attach(&mut self, ram: &mut [u8], data: &[u8]) {
        let len = ram.len().min(data.len());
        ram[..len].copy_from_slice(&data[..len]);
        self.saved = Some(ram.to_vec());
    }

    pub fn detach(&mut self) {
        self.saved = None;
    }

    pub fn is_attached(&self) -> bool {
        self.saved.is_some()
    }

    /// There is a save file, and `ram` has something else.
    pub fn is_outdated(&self, ram: &[u8]) -> bool {
        self.saved.as_deref().is_some_and(|saved| saved != ram)
    }

    /// `ram` has been written to the save file.
    pub fn mark_saved(&mut self, ram: &[u8]) {
        if let Some(saved) = &mut self.saved {
            saved.clear();
            saved.extend_from_slice(ram);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_file_follows_the_ram() {
        let mut file = SaveFile::default();
        let mut ram = [0u8; 4];
        assert!(!file.is_outdated(&ram));
        file.attach(&mut ram, &[1, 2]);
        assert_eq!(ram, [1, 2, 0, 0]);
        assert!(!file.is_outdated(&ram));
        ram[3] = 9;
        assert!(file.is_outdated(&ram));
        file.mark_saved(&ram);
        assert!(!file.is_outdated(&ram));
        file.detach();
        assert!(!file.is_attached() && !file.is_outdated(&[]));
    }

    #[test]
    fn neighbours_are_joined_and_the_end_is_cut() {
        let mut changes = MediaChanges::default();
        assert!(changes.is_empty());
        changes.mark(5..5);
        assert!(changes.is_empty());
        changes.mark(BLOCK - 1..BLOCK + 1);
        changes.mark(5 * BLOCK..5 * BLOCK + 512);
        assert_eq!(
            changes.ranges(5 * BLOCK + 512),
            [0..2 * BLOCK, 5 * BLOCK..5 * BLOCK + 512]
        );
        changes.mark_all();
        assert_eq!(
            changes.ranges(1000).as_slice(),
            std::slice::from_ref(&(0..1000))
        );
        changes.clear();
        assert!(changes.is_empty());
    }
}
