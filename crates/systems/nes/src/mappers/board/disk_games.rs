//! Boards for copies of Super Mario Bros. 2 from Japan, which came on a disk: 40,
//! 42, 43 and 50. They have ROM at $6000 and a timer.

use super::banks::Banks;
use super::{horizontal_if, Low};
use crate::ppu::Ppu;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DiskGame {
    /// The bank at $6000
    low_bank: u8,
    counter: u16,
    on: bool,
    pub irq: bool,
}

impl DiskGame {
    pub fn power_on(&mut self, number: u16, banks: &mut Banks) {
        let (low_bank, windows) = match number {
            40 => (6, [4, 5, 0, 7]),
            42 => (0, [-4, -3, -2, -1]),
            43 => (2, [1, 0, 0, 9]),
            _ => (0xF, [8, 9, 0, 0xB]),
        };
        self.low_bank = low_bank;
        for (window, bank) in windows.into_iter().enumerate() {
            banks.set_prg(0x8000 + window as u16 * 0x2000, 8, bank);
        }
    }

    fn count(&mut self, on: bool) {
        self.on = on;
        if !on {
            self.counter = 0;
            self.irq = false;
        }
    }

    pub fn write(
        &mut self,
        number: u16,
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        let v = value as i32;
        match (number, address) {
            (40, 0x8000..=0x9FFF) => self.count(false),
            (40, 0xA000..=0xBFFF) => self.count(true),
            (40, 0xE000..) => banks.set_prg(0xC000, 8, v),
            (42, 0x8000..) => match address & 0xE003 {
                0x8000 if !banks.has_chr_ram() => banks.set_chr(ppu, 0, 8, v & 0xF),
                0xE000 => self.low_bank = value & 0xF,
                0xE001 => ppu.set_mirroring(horizontal_if(value & 8 != 0)),
                0xE002 => self.count(value == 2),
                _ => {}
            },
            (43, 0x4020..) => match address & 0xF1FF {
                0x4022 => banks.set_prg(0xC000, 8, [4, 3, 5, 3, 6, 3, 7, 3][value as usize & 7]),
                0x4120 => {
                    self.low_bank = if value & 1 != 0 { 0 } else { 2 };
                    banks.set_prg(0xE000, 8, if value & 1 != 0 { 8 } else { 9 });
                }
                0x4122 | 0x8122 => {
                    self.count(false);
                    self.on = value & 1 != 0;
                }
                _ => {}
            },
            (50, 0x4020..=0x5FFF) => match address & 0x4120 {
                // The lines of the bank are mixed up.
                0x4020 => banks.set_prg(0xC000, 8, v & 8 | (v & 1) << 2 | v >> 1 & 3),
                0x4120 => self.count(value & 1 != 0),
                _ => {}
            },
            _ => {}
        }
    }

    pub fn clock(&mut self, number: u16, cycles: u32) {
        if !self.on {
            return;
        }
        self.counter = self.counter.wrapping_add(cycles as u16) & 0x7FFF;
        if number == 42 {
            // It goes round, and asks for an interrupt in the last quarter.
            self.irq = self.counter >= 0x6000;
        } else if self.counter >= 0x1000 {
            self.on = false;
            self.irq = true;
        }
    }

    /// 43 has 4 KB more of ROM at $5000.
    pub fn read(&self, number: u16, address: u16, banks: &Banks) -> Option<u8> {
        let is_rom = number == 43 && address >= 0x5000;
        is_rom.then(|| banks.prg_byte(8, address & 0xFFF))
    }

    pub fn low(&self, address: u16, banks: &Banks) -> Low {
        Low::Rom(banks.prg_byte(self.low_bank as usize, address))
    }
}
