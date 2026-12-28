//! The chips by Irem: G-101 (32) and H3001 (65)

use super::banks::Banks;
use super::horizontal_if;
use crate::cartridge::Mirroring;
use crate::ppu::Ppu;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct G101 {
    prg: [u8; 2],
    swapped: bool,
}

impl G101 {
    pub fn power_on(&self, submapper: u8, banks: &mut Banks, ppu: &mut Ppu) {
        banks.set_prg(0xC000, 16, -1);
        if submapper == 1 {
            // Major League
            ppu.set_mirroring(Mirroring::SingleScreenLower);
        }
    }

    pub fn write(
        &mut self,
        submapper: u8,
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        match address & 0xF000 {
            0x8000 => self.prg[0] = value & 0x1F,
            0xA000 => self.prg[1] = value & 0x1F,
            // Not connected on the board of Major League
            0x9000 if submapper != 1 => {
                self.swapped = value & 2 != 0;
                ppu.set_mirroring(horizontal_if(value & 1 != 0));
            }
            0xB000 => {
                let window = address as usize & 7;
                banks.set_chr(ppu, window * 0x400, 1, value as i32);
            }
            _ => {}
        }
        let (moving, fixed) = if self.swapped {
            (0xC000, 0x8000)
        } else {
            (0x8000, 0xC000)
        };
        banks.set_prg(moving, 8, self.prg[0] as i32);
        banks.set_prg(fixed, 8, -2);
        banks.set_prg(0xA000, 8, self.prg[1] as i32);
    }
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct H3001 {
    latch: u16,
    counter: u16,
    on: bool,
    pub irq: bool,
}

impl H3001 {
    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xC000, 16, -1);
    }

    pub fn write(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        let bank = value as i32;
        match address {
            0x8000 | 0xA000 | 0xC000 => banks.set_prg(address, 8, bank),
            0x9001 => ppu.set_mirroring(horizontal_if(value & 0x80 != 0)),
            0x9003 => {
                self.on = value & 0x80 != 0;
                self.irq = false;
            }
            0x9004 => {
                self.counter = self.latch;
                self.irq = false;
            }
            0x9005 => self.latch = self.latch & 0xFF | (value as u16) << 8,
            0x9006 => self.latch = self.latch & 0xFF00 | value as u16,
            0xB000..=0xB007 => banks.set_chr(ppu, (address as usize & 7) * 0x400, 1, bank),
            _ => {}
        }
    }

    pub fn clock(&mut self, cycles: u32) {
        for _ in 0..cycles {
            if !self.on {
                return;
            }
            self.counter = self.counter.wrapping_sub(1);
            if self.counter == 0 {
                self.on = false;
                self.irq = true;
            }
        }
    }
}
