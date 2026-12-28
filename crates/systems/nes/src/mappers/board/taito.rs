//! The chips by Taito: TC0190 (33) and TC0690 (48), and X1-005 (80, 207) and
//! X1-017 (82), which have RAM of their own

use super::banks::Banks;
use super::{horizontal_if, Low};
use crate::cartridge::Mirroring;
use crate::ppu::Ppu;

/// TC0190, and TC0690, which has a counter of lines like that of MMC3
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Tc0190 {
    latch: u8,
    counter: u8,
    reload: bool,
    on: bool,
    /// CPU cycles until the interrupt that the counter has asked for
    delay: u32,
    pub irq: bool,
}

impl Tc0190 {
    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xC000, 16, -1);
    }

    pub fn write(
        &mut self,
        (number, submapper): (u16, u8),
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        let bank = value as i32;
        // TC0190 does not see the line that tells its registers from others.
        let has_counter = number == 48;
        let register = address & if has_counter { 0xE003 } else { 0xA003 };
        match register {
            0x8000 => {
                banks.set_prg(0x8000, 8, bank & 0x3F);
                if !has_counter {
                    ppu.set_mirroring(horizontal_if(value & 0x40 != 0));
                }
            }
            0x8001 => banks.set_prg(0xA000, 8, bank & 0x3F),
            0x8002 => banks.set_chr(ppu, 0x0000, 2, bank),
            0x8003 => banks.set_chr(ppu, 0x0800, 2, bank),
            0xA000..=0xA003 => {
                let window = register as usize & 3;
                banks.set_chr(ppu, 0x1000 + window * 0x400, 1, bank);
            }
            0xC000 => {
                self.irq = false;
                self.latch = (!value).wrapping_add(submapper & 1);
            }
            0xC001 => {
                self.irq = false;
                self.counter = 0;
                self.reload = true;
            }
            0xC002 => self.on = true,
            0xC003 => {
                self.on = false;
                self.irq = false;
            }
            0xE000 => ppu.set_mirroring(horizontal_if(value & 0x40 != 0)),
            _ => {}
        }
    }

    /// The line that the counter counts has gone up.
    pub fn count_line(&mut self, submapper: u8) {
        if self.counter == 0 || self.reload {
            self.counter = self.latch;
            self.reload = false;
        } else {
            self.counter -= 1;
        }
        if self.counter == 0 && self.on {
            // Later than MMC3. The boards differ.
            self.delay = if submapper == 1 { 6 } else { 22 };
        }
    }

    pub fn clock(&mut self, cycles: u32) {
        if self.delay > 0 {
            self.delay = self.delay.saturating_sub(cycles);
            self.irq |= self.delay == 0;
        }
    }
}

/// X1-005. On 207 the upper bit of the first two pattern banks chooses the
/// nametables.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct X1005 {
    ram_key: u8,
    tables: [u8; 2],
}

impl X1005 {
    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xE000, 8, -1);
    }

    pub fn write(
        &mut self,
        number: u16,
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        let has_tables = number == 207;
        match address {
            0x7EF0 | 0x7EF1 => {
                let window = address as usize & 1;
                let bank = if has_tables { value & 0x7F } else { value };
                banks.set_chr(ppu, window * 0x800, 2, bank as i32 >> 1);
                if has_tables {
                    self.tables[window] = value >> 7;
                    let [upper, lower] = self.tables;
                    ppu.set_mirroring(Mirroring::PerTable([upper, upper, lower, lower]));
                }
            }
            0x7EF2..=0x7EF5 => {
                let window = address as usize - 0x7EF2;
                banks.set_chr(ppu, 0x1000 + window * 0x400, 1, value as i32);
            }
            0x7EF6 | 0x7EF7 if !has_tables => ppu.set_mirroring(horizontal_if(value & 1 == 0)),
            0x7EF8 | 0x7EF9 => self.ram_key = value,
            0x7EFA..=0x7EFF => {
                let window = (address - 0x7EFA) / 2;
                banks.set_prg(0x8000 + window * 0x2000, 8, value as i32);
            }
            _ => {}
        }
    }

    pub fn low(&self, address: u16) -> Low {
        match address {
            // 128 bytes, seen twice
            0x7F00.. if self.ram_key == 0xA3 => Low::RamAt(0x1F00 | address & 0x7F),
            _ => Low::Nothing,
        }
    }
}

/// X1-017, with 5 KB of RAM in three parts that have a key each
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct X1017 {
    chr: [u8; 6],
    swapped: bool,
    ram_keys: [u8; 3],
}

impl X1017 {
    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xE000, 8, -1);
    }

    pub fn write(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        match address {
            0x7EF0..=0x7EF5 => {
                self.chr[address as usize - 0x7EF0] = value;
                self.select_chr(banks, ppu);
            }
            0x7EF6 => {
                ppu.set_mirroring(horizontal_if(value & 1 == 0));
                self.swapped = value & 2 != 0;
                self.select_chr(banks, ppu);
            }
            0x7EF7..=0x7EF9 => self.ram_keys[address as usize - 0x7EF7] = value,
            0x7EFA..=0x7EFC => {
                let window = address - 0x7EFA;
                banks.set_prg(0x8000 + window * 0x2000, 8, value as i32 >> 2);
            }
            _ => {}
        }
    }

    fn select_chr(&self, banks: &mut Banks, ppu: &mut Ppu) {
        let (large, small) = if self.swapped {
            (0x1000, 0)
        } else {
            (0, 0x1000)
        };
        for (window, &bank) in self.chr.iter().enumerate() {
            match window {
                0 | 1 => banks.set_chr(ppu, large + window * 0x800, 2, bank as i32 >> 1),
                _ => banks.set_chr(ppu, small + (window - 2) * 0x400, 1, bank as i32),
            }
        }
    }

    pub fn low(&self, address: u16) -> Low {
        let is_unlocked = match address {
            0x6000..=0x67FF => self.ram_keys[0] == 0xCA,
            0x6800..=0x6FFF => self.ram_keys[1] == 0x69,
            0x7000..=0x73FF => self.ram_keys[2] == 0x84,
            _ => false,
        };
        if is_unlocked {
            Low::Ram(0)
        } else {
            Low::Nothing
        }
    }
}
