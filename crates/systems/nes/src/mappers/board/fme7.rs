//! Sunsoft FME-7 and 5B (69). The sound of the 5B is not emulated.

use super::banks::Banks;
use super::{mirroring_of, Low};
use crate::ppu::Ppu;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Fme7 {
    command: u8,
    /// What is at $6000: bit 7 turns RAM on, bit 6 chooses RAM instead of ROM
    low_bank: u8,
    irq_on: bool,
    counting: bool,
    counter: u16,
    pub irq: bool,
}

impl Fme7 {
    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xE000, 8, -1);
    }

    pub fn write(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        match address {
            0x8000..=0x9FFF => self.command = value & 0xF,
            0xA000..=0xBFFF => self.set_parameter(value, banks, ppu),
            _ => {} // TODO: sound of the 5B (see TODO.md)
        }
    }

    fn set_parameter(&mut self, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        match self.command {
            command @ 0..=7 => banks.set_chr(ppu, command as usize * 0x400, 1, value as i32),
            8 => self.low_bank = value,
            command @ 9..=0xB => {
                let address = 0x8000 + (command as u16 - 9) * 0x2000;
                banks.set_prg(address, 8, value as i32 & 0x3F);
            }
            0xC => ppu.set_mirroring(mirroring_of(value)),
            0xD => {
                self.irq_on = value & 1 != 0;
                self.counting = value & 0x80 != 0;
                self.irq = false;
            }
            0xE => self.counter = self.counter & 0xFF00 | value as u16,
            _ => self.counter = self.counter & 0xFF | (value as u16) << 8,
        }
    }

    pub fn low(&self, address: u16, banks: &Banks) -> Low {
        match self.low_bank >> 6 {
            0 | 2 => Low::Rom(banks.prg_byte(self.low_bank as usize & 0x3F, address)),
            3 => Low::Ram(0),
            _ => Low::Nothing,
        }
    }

    pub fn clock(&mut self, cycles: u32) {
        if self.counting {
            // It goes on below 0, and that is when the interrupt comes
            self.irq |= self.irq_on && cycles > self.counter as u32;
            self.counter = self.counter.wrapping_sub(cycles as u16);
        }
    }
}
