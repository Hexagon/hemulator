//! Sunsoft-3 (67) and Sunsoft-4 (68)

use super::banks::Banks;
use super::{mirroring_of, Low};
use crate::cartridge::Mirroring;
use crate::ppu::{Ppu, Table};

/// Sunsoft-3, with a timer of 16 bits
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Sunsoft3 {
    counter: u16,
    /// The next write to the counter is its lower half.
    low_next: bool,
    on: bool,
    pub irq: bool,
}

impl Sunsoft3 {
    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xC000, 16, -1);
    }

    pub fn write(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        match address & 0xF800 {
            register @ (0x8800 | 0x9800 | 0xA800 | 0xB800) => {
                let window = (register as usize >> 12) - 8;
                banks.set_chr(ppu, window * 0x800, 2, value as i32);
            }
            0xC800 => {
                self.counter = if self.low_next {
                    self.counter & 0xFF00 | value as u16
                } else {
                    self.counter & 0xFF | (value as u16) << 8
                };
                self.low_next = !self.low_next;
            }
            0xD800 => {
                self.on = value & 0x10 != 0;
                self.low_next = false;
                self.irq = false;
            }
            0xE800 => ppu.set_mirroring(mirroring_of(value)),
            0xF800 => banks.set_prg(0x8000, 16, value as i32),
            _ => {}
        }
    }

    pub fn clock(&mut self, cycles: u32) {
        if self.on {
            // It stops below 0
            let is_over = cycles > self.counter as u32;
            self.counter = self.counter.wrapping_sub(cycles as u16);
            if is_over {
                self.counter = 0xFFFF;
                self.on = false;
                self.irq = true;
            }
        }
    }
}

/// Sunsoft-4, which can show pattern ROM as nametables (After Burner)
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Sunsoft4 {
    /// The two banks of ROM in place of the screens
    tables: [u8; 2],
    shows_rom: bool,
    /// Which of the two each nametable is
    screens: [u8; 4],
    has_ram: bool,
}

impl Sunsoft4 {
    pub fn power_on(&mut self, banks: &mut Banks, ppu: &mut Ppu) {
        banks.set_prg(0xC000, 16, 7);
        self.screens = match banks.header_mirroring {
            Mirroring::Horizontal => [0, 0, 1, 1],
            _ => [0, 1, 0, 1],
        };
        self.connect(banks, ppu);
    }

    pub fn write(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        match address & 0xF000 {
            register @ 0x8000..=0xB000 => {
                let window = (register as usize >> 12) - 8;
                banks.set_chr(ppu, window * 0x800, 2, value as i32);
            }
            // These are in the upper half of the ROM
            0xC000 => self.tables[0] = value | 0x80,
            0xD000 => self.tables[1] = value | 0x80,
            0xE000 => {
                self.screens = match value & 3 {
                    0 => [0, 1, 0, 1],
                    1 => [0, 0, 1, 1],
                    2 => [0; 4],
                    _ => [1; 4],
                };
                self.shows_rom = value & 0x10 != 0;
            }
            _ => {
                banks.set_prg(0x8000, 16, value as i32 & 7);
                self.has_ram = value & 0x10 != 0;
            }
        }
        if (0xC000..0xF000).contains(&address) {
            self.connect(banks, ppu);
        }
    }

    pub fn connect(&self, banks: &Banks, ppu: &mut Ppu) {
        let table = |screen: u8| {
            if self.shows_rom {
                Table::Rom(banks.chr_bank(self.tables[screen as usize] as usize))
            } else {
                Table::Screen(screen)
            }
        };
        ppu.connect_tables(self.screens.map(table), [None; 8]);
    }

    pub fn low(&self) -> Low {
        if self.has_ram {
            Low::Ram(0)
        } else {
            Low::Nothing
        }
    }
}
