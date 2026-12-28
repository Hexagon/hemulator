//! SS 88006 by Jaleco (18). The CPU writes four bits at a time. Some boards also
//! have a chip that plays samples, which is not here.

use super::banks::Banks;
use super::mirroring_of;
use crate::ppu::Ppu;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Ss88006 {
    prg: [u8; 3],
    chr: [u8; 8],
    latch: u16,
    counter: u16,
    /// The bits of the counter that do not count
    still: u16,
    on: bool,
    pub irq: bool,
}

impl Ss88006 {
    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xE000, 8, -1);
    }

    pub fn write(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        let value = value & 0xF;
        let register = address & 3;
        let set_half = |byte: &mut u8| {
            *byte = if address & 1 == 0 {
                *byte & 0xF0 | value
            } else {
                *byte & 0xF | value << 4
            };
            *byte as i32
        };
        // Two banks in each 4 KB from $8000
        let index = ((address as usize >> 12) - 8) * 2 + (register as usize >> 1);
        match (address & 0xF000, register) {
            (0x8000 | 0x9000, _) if index < 3 => {
                let bank = set_half(&mut self.prg[index]);
                banks.set_prg(0x8000 + index as u16 * 0x2000, 8, bank);
            }
            (0xA000..=0xD000, _) => {
                let window = index - 4;
                let bank = set_half(&mut self.chr[window]);
                banks.set_chr(ppu, window * 0x400, 1, bank);
            }
            (0xE000, _) => {
                let shift = register * 4;
                self.latch = self.latch & !(0xF << shift) | (value as u16) << shift;
            }
            (0xF000, 0) => {
                self.irq = false;
                self.counter = self.latch;
            }
            (0xF000, 1) => {
                self.irq = false;
                self.on = value & 1 != 0;
                self.still = match value {
                    8.. => 0xFFF0,
                    4.. => 0xFF00,
                    2.. => 0xF000,
                    _ => 0,
                };
            }
            // The first two are the other way round than on most chips
            (0xF000, 2) => {
                ppu.set_mirroring(mirroring_of(if value & 2 == 0 { value ^ 1 } else { value }))
            }
            _ => {}
        }
    }

    pub fn clock(&mut self, cycles: u32) {
        if !self.on {
            return;
        }
        for _ in 0..cycles {
            let next = self.counter.wrapping_sub(1) & !self.still;
            self.irq |= next == 0;
            self.counter = self.counter & self.still | next;
        }
    }
}
