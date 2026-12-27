//! HuCards: ROM, and what a few of them have besides
//!
//! A card has the first 128 pages of 8 KB of the memory for itself.

use serde::{Deserialize, Serialize};
use thiserror::Error;

const PAGE: usize = 0x2000;
/// Header that some copiers put before the ROM
const HEADER: usize = 0x200;

/// The most that fits in the pages of a card. Larger ROMs have a register for banks:
/// Street Fighter II' with 2.5 MB, and homebrew cards with 2 MB.
const UNBANKED_SIZE: usize = 0x10_0000;
/// All that the register can reach
const MAX_SIZE: usize = 0x28_0000;
/// Its banks of 512 KB, all behind the first one
const BANK: usize = 0x8_0000;

/// Where the game Populous has its name. Its card has battery-backed RAM.
const POPULOUS_NAME: (usize, &[u8]) = (0x1F26, b"POPULOUS");
const RAM_SIZE: usize = 0x8000;
const RAM_PAGES: std::ops::Range<u8> = 0x40..0x44;

#[derive(Debug, Error)]
pub enum CardError {
    #[error("The HuCard image has {0} bytes, and does not have the size of a HuCard")]
    Size(usize),
}

/// What changes in a card
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CardState {
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    bank: u8,
}

/// A HuCard
#[derive(Debug, Clone)]
pub struct HuCard {
    rom: Vec<u8>,
    state: CardState,
    ram_modified: bool,
}

impl HuCard {
    pub fn new(data: &[u8]) -> Result<Self, CardError> {
        let header = if data.len() % PAGE == HEADER {
            HEADER
        } else {
            0
        };
        let mut rom = data[header..].to_vec();
        if rom.len() < PAGE || rom.len() > MAX_SIZE {
            return Err(CardError::Size(data.len()));
        }
        if Self::is_reversed(&rom) {
            rom.iter_mut().for_each(|val| *val = val.reverse_bits());
        }
        let (at, name) = POPULOUS_NAME;
        let has_ram = rom[at..].starts_with(name);
        Ok(Self {
            rom,
            state: CardState {
                ram: vec![0; if has_ram { RAM_SIZE } else { 0 }],
                bank: 0,
            },
            ram_modified: false,
        })
    }

    /// Cards for the TurboGrafx-16 have their data lines in the opposite order, and
    /// some images are as they were read on the other console. The program starts in the
    /// last page, whose address is $E000 or more.
    fn is_reversed(rom: &[u8]) -> bool {
        let high = rom[PAGE - 1];
        high < 0xE0 && high.reverse_bits() >= 0xE0
    }

    pub fn size(&self) -> usize {
        self.rom.len()
    }

    /// Position in the ROM of a page
    fn page_position(&self, page: u8) -> usize {
        let page = page as usize & 0x7F;
        let size = self.rom.len();
        if size > UNBANKED_SIZE {
            return match page {
                0..=0x3F => page * PAGE,
                _ => (self.state.bank as usize + 1) * BANK + (page & 0x3F) * PAGE,
            };
        }
        // The two ROMs of these cards are each repeated in their half.
        let page = match (size, page) {
            (0x6_0000, 0..=0x3F) => page & 0x1F,
            (0x6_0000, _) => 0x20 | page & 0xF,
            (0x8_0000, 0x40..) => 0x20 | page & 0x1F,
            (0xC_0000, 0x40..) => 0x40 | page & 0x1F,
            _ => page & (size.div_ceil(PAGE).next_power_of_two() - 1),
        };
        page * PAGE
    }

    pub fn read(&self, address: u32) -> u8 {
        let page = (address >> 13) as u8;
        let offset = address as usize & (PAGE - 1);
        if !self.state.ram.is_empty() && RAM_PAGES.contains(&page) {
            return self.state.ram[address as usize & (RAM_SIZE - 1)];
        }
        let at = self.page_position(page) + offset;
        self.rom.get(at).copied().unwrap_or(0xFF)
    }

    pub fn write(&mut self, address: u32, val: u8) {
        let page = (address >> 13) as u8;
        if !self.state.ram.is_empty() && RAM_PAGES.contains(&page) {
            let cell = &mut self.state.ram[address as usize & (RAM_SIZE - 1)];
            self.ram_modified |= *cell != val;
            *cell = val;
        } else if self.rom.len() > UNBANKED_SIZE && address & 0x1FFC == 0x1FF0 {
            self.state.bank = address as u8 & 3;
        }
    }

    /// Turn the console off and on.
    pub fn reset(&mut self) {
        self.state.bank = 0;
    }

    pub fn has_ram(&self) -> bool {
        !self.state.ram.is_empty()
    }

    pub fn ram(&self) -> &[u8] {
        &self.state.ram
    }

    pub fn load_ram(&mut self, data: &[u8]) {
        let count = data.len().min(self.state.ram.len());
        self.state.ram[..count].copy_from_slice(&data[..count]);
        self.ram_modified = false;
    }

    pub fn is_ram_modified(&self) -> bool {
        self.ram_modified
    }

    pub fn mark_saved(&mut self) {
        self.ram_modified = false;
    }

    pub fn state(&self) -> &CardState {
        &self.state
    }

    /// Continue from a state, if it is one of a card like this.
    pub fn set_state(&mut self, state: CardState) -> bool {
        let is_valid = state.ram.len() == self.state.ram.len() && state.bank < 4;
        if is_valid {
            self.ram_modified |= state.ram != self.state.ram;
            self.state = state;
        }
        is_valid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ROM where every page has its number, and starts at $E000
    fn rom(pages: usize) -> Vec<u8> {
        let mut rom: Vec<u8> = (0..pages).flat_map(|n| [n as u8; PAGE]).collect();
        rom[PAGE - 1] = 0xE0;
        rom
    }

    fn pages(card: &HuCard, pages: &[u8]) -> Vec<u8> {
        let address = |page: u8| (page as u32) << 13;
        pages.iter().map(|&page| card.read(address(page))).collect()
    }

    #[test]
    fn layouts() {
        for (size, wanted) in [
            (32, [0, 0x1F, 0x00, 0x1F, 0, 0x10, 0x1F]),
            (48, [0, 0x1F, 0x00, 0x1F, 0x20, 0x20, 0x2F]),
            (64, [0, 0x1F, 0x20, 0x3F, 0x20, 0x30, 0x3F]),
            (96, [0, 0x1F, 0x20, 0x3F, 0x40, 0x50, 0x5F]),
            (128, [0, 0x1F, 0x20, 0x3F, 0x40, 0x50, 0x7F]),
        ] {
            let card = HuCard::new(&rom(size)).unwrap();
            let read = pages(&card, &[0, 0x1F, 0x20, 0x3F, 0x40, 0x50, 0x7F]);
            assert_eq!(read, wanted, "{size} pages");
        }
    }

    #[test]
    fn header_and_order_of_the_bits() {
        let mut data = vec![0xAA; HEADER];
        data.extend(rom(16).iter().map(|val| val.reverse_bits()));
        let card = HuCard::new(&data).unwrap();
        assert_eq!(card.size(), 16 * PAGE);
        assert_eq!(pages(&card, &[1, 15]), [1, 15]);
        assert!(HuCard::new(&[0; 100]).is_err());
    }

    #[test]
    fn banks() {
        // The register chooses one of four banks, the last of which is missing in a card
        // with 2 MB.
        for (size, last) in [(0x140, 4), (0x100, 0xFF)] {
            let mut data = rom(size);
            for (n, bank) in data.chunks_mut(BANK).enumerate() {
                bank[1] = n as u8;
            }
            let mut card = HuCard::new(&data).unwrap();
            assert_eq!(card.read(0x8_0001), 1);
            for (n, wanted) in [1, 2, 3, last].into_iter().enumerate() {
                card.write(0x1FF0 + n as u32, 0);
                assert_eq!([card.read(1), card.read(0x8_0001)], [0, wanted]);
            }
            card.reset();
            assert_eq!(card.read(0x8_0001), 1);
        }
    }

    #[test]
    fn ram() {
        let mut data = rom(64);
        data[0x1F26..0x1F2E].copy_from_slice(b"POPULOUS");
        let mut card = HuCard::new(&data).unwrap();
        assert!(card.has_ram() && !card.is_ram_modified());
        card.write(0x8_1234, 5);
        assert_eq!(card.read(0x8_1234), 5);
        assert!(card.is_ram_modified());
        let mut other = HuCard::new(&data).unwrap();
        other.load_ram(card.ram());
        assert_eq!(other.read(0x8_1234), 5);
        assert!(!other.is_ram_modified());
        assert!(!HuCard::new(&rom(64))
            .unwrap()
            .set_state(card.state().clone()));
    }
}
