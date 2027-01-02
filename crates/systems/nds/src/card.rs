//! The cartridge bus: commands to the cartridge's ROM chip through ROMCTRL
//! ($040001A4) and the command bytes ($040001A8), data from $04100010.
//!
//! The console starts as the BIOS leaves it, with the cartridge in KEY2
//! mode, and the commands come in plain: KEY1 and KEY2 encryption are not
//! emulated. Done: data read ($B7) and chip ID ($B8, also $90 in the
//! unencrypted mode); other commands answer $FF bytes. The save chip on the
//! AUXSPI bus is not there yet.

use std::cell::Cell;
use std::sync::Arc;

/// ROMCTRL bits
mod control {
    pub const DATA_READY: u32 = 1 << 23;
    pub const BUSY: u32 = 1 << 31;
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Card {
    #[serde(skip)]
    rom: Option<Arc<[u8]>>,
    #[serde(skip)]
    chip_id: u32,
    /// ROMCTRL as written, without the status bits
    control: u32,
    /// The answer to the last command, and how much of it has been read
    #[serde(with = "emu_core::serde_state::blob")]
    data: Vec<u8>,
    position: Cell<usize>,
    /// A transfer ended and its interrupt is waiting to go to the CPU
    done: Cell<bool>,
}

impl Card {
    pub fn new(rom: Arc<[u8]>, chip_id: u32) -> Self {
        Self {
            rom: Some(rom),
            chip_id,
            ..Self::default()
        }
    }

    pub(crate) fn prepare_state(&mut self, rom: Option<Arc<[u8]>>) -> bool {
        self.chip_id = rom
            .as_ref()
            .map_or(0, |rom| crate::cartridge_chip_id(rom.len()));
        self.rom = rom;
        self.data.len() <= 0x4000
            && self.data.len().is_multiple_of(4)
            && self.position.get().is_multiple_of(4)
            && self.position.get() <= self.data.len()
    }

    fn busy(&self) -> bool {
        self.position.get() < self.data.len()
    }

    /// ROMCTRL with the transfer's status
    pub fn control(&self) -> u32 {
        let status = if self.busy() {
            control::BUSY | control::DATA_READY
        } else {
            0
        };
        self.control & !(control::BUSY | control::DATA_READY) | status
    }

    /// A write to ROMCTRL; `command` is the 8 command bytes. Bit 31 starts a
    /// transfer.
    pub fn write_control(&mut self, val: u32, command: [u8; 8]) {
        self.control = val;
        if val & control::BUSY == 0 {
            return;
        }
        let size = match (val >> 24) & 7 {
            0 => 0,
            7 => 4,
            n => 0x100 << n,
        };
        self.data = self.answer(command, size);
        self.position.set(0);
        if size == 0 {
            self.done.set(true);
        }
    }

    fn answer(&self, command: [u8; 8], size: usize) -> Vec<u8> {
        let Some(rom) = &self.rom else {
            return vec![0xFF; size];
        };
        match command[0] {
            0xB7 => {
                let mut addr =
                    u32::from_be_bytes([command[1], command[2], command[3], command[4]]) as usize;
                // The secure area cannot be read again: $8000 and on instead
                if addr < 0x8000 {
                    addr = 0x8000 + (addr & 0x1FF);
                }
                // Reads wrap at 4 KB pages
                let page = addr & !0xFFF;
                (0..size)
                    .map(|i| {
                        let at = page | ((addr + i) & 0xFFF);
                        rom.get(at % rom.len().next_power_of_two())
                            .copied()
                            .unwrap_or(0xFF)
                    })
                    .collect()
            }
            0xB8 | 0x90 => (0..size)
                .map(|i| self.chip_id.to_le_bytes()[i % 4])
                .collect(),
            0x00 => (0..size).map(|i| rom[i % 0x1000.min(rom.len())]).collect(),
            _ => vec![0xFF; size],
        }
    }

    /// Read a word of the answer from $04100010
    pub fn read_data(&self) -> u32 {
        let word = self.peek_data();
        if self.busy() {
            self.position.set(self.position.get() + 4);
            if !self.busy() {
                self.done.set(true);
            }
        }
        word
    }

    /// The word that the next [`Card::read_data`] gives
    pub fn peek_data(&self) -> u32 {
        let at = self.position.get();
        let word = self.data.get(at..at + 4);
        word.map_or(0xFFFF_FFFF, |word| {
            u32::from_le_bytes(word.try_into().unwrap())
        })
    }

    /// Words of the answer wait to be read
    pub fn data_ready(&self) -> bool {
        self.busy()
    }

    /// A transfer has ended since the last call
    pub fn take_done(&mut self) -> bool {
        self.done.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(card: &mut Card, command: [u8; 8], size_bits: u32) {
        card.write_control(control::BUSY | size_bits << 24, command);
    }

    #[test]
    fn data_read_chip_id_and_status() {
        let rom: Vec<u8> = (0..0x2_0000u32)
            .map(|i| (i >> 2) as u8 ^ (i as u8))
            .collect();
        let mut card = Card::new(rom.clone().into(), 0x0000_1FC2);
        // $200 bytes from $9000
        start(&mut card, [0xB7, 0, 0, 0x90, 0, 0, 0, 0], 1);
        assert_ne!(card.control() & control::BUSY, 0);
        let first = card.read_data();
        assert_eq!(first.to_le_bytes(), rom[0x9000..0x9004]);
        for _ in 1..0x80 {
            card.read_data();
        }
        assert_eq!(card.control() & (control::BUSY | control::DATA_READY), 0);
        assert!(card.take_done());
        assert!(!card.take_done());
        // The secure area reads as $8000 and on
        start(&mut card, [0xB7, 0, 0, 0x40, 0x10, 0, 0, 0], 7);
        assert_eq!(card.read_data().to_le_bytes(), rom[0x8010..0x8014]);
        // Chip ID
        start(&mut card, [0xB8, 0, 0, 0, 0, 0, 0, 0], 7);
        assert_eq!(card.read_data(), 0x0000_1FC2);
    }
}
