//! Battery-backed cartridge SRAM on the PI bus (domain 2).
//!
//! Nearly all cartridges with SRAM have one 32 KiB chip, which repeats over
//! the whole domain. A 96 KiB cartridge (Dezaemon 3D) has three such banks,
//! selected by address bits 19..18; the fourth bank is empty.

use serde::{Deserialize, Serialize};

/// Size of one SRAM chip.
pub const BANK_SIZE: usize = 32 * 1024;

/// SRAM of a cartridge.
#[derive(Clone, Serialize, Deserialize)]
pub struct Sram {
    #[serde(with = "emu_core::serde_state::blob")]
    data: Vec<u8>,
    dirty: bool,
}

impl Sram {
    /// Chips holding `data` (one or three banks).
    pub fn new(data: Vec<u8>) -> Self {
        debug_assert!(matches!(data.len() / BANK_SIZE, 1 | 3));
        Self { data, dirty: false }
    }

    /// Blank chips.
    pub fn blank(size: usize) -> Self {
        Self::new(vec![0xFF; size])
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The game changed the contents since they were last saved.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_saved(&mut self) {
        self.dirty = false;
    }

    /// The contents were replaced and are not saved yet.
    pub fn mark_changed(&mut self) {
        self.dirty = true;
    }

    /// Offset into the data of the halfword at domain offset `offset`.
    fn index(&self, offset: u32) -> Option<usize> {
        let bank = if self.data.len() > BANK_SIZE {
            (offset >> 18) as usize & 3
        } else {
            0
        };
        let i = bank * BANK_SIZE + (offset as usize & (BANK_SIZE - 1) & !1);
        (i < self.data.len()).then_some(i)
    }

    pub fn read_half(&self, offset: u32) -> Option<u16> {
        let i = self.index(offset)?;
        Some(u16::from_be_bytes([self.data[i], self.data[i + 1]]))
    }

    pub fn write_half(&mut self, offset: u32, value: u16) {
        if let Some(i) = self.index(offset) {
            let bytes = value.to_be_bytes();
            if self.data[i..i + 2] != bytes {
                self.data[i..i + 2].copy_from_slice(&bytes);
                self.dirty = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_chip_repeats_and_three_are_banked() {
        let mut one = Sram::blank(BANK_SIZE);
        assert!(!one.is_dirty());
        one.write_half(0x10, 0x1234);
        assert!(one.is_dirty());
        assert_eq!(one.read_half(0x4_8010), Some(0x1234));

        let mut three = Sram::blank(3 * BANK_SIZE);
        three.write_half(0x8_0010, 0x5678);
        assert_eq!(three.read_half(0x10), Some(0xFFFF));
        assert_eq!(three.read_half(0x8_0010), Some(0x5678));
        assert_eq!(three.read_half(0xC_0010), None);
        assert_eq!(three.data()[2 * BANK_SIZE + 0x10], 0x56);
    }
}
