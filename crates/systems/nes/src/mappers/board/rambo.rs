//! RAMBO-1 by Tengen (64), and the board that uses it for the nametables too
//! (158). It is like MMC3, with more banks and a counter that can also count CPU
//! cycles.
//!
//! Sources: the pages "RAMBO-1" and "INES Mapper 158" of the NESdev wiki, and MAME
//! (BSD-3-Clause), src/devices/bus/nes/tengen.cpp, copyright Fabio Priuli.

use super::banks::Banks;
use super::horizontal_if;
use crate::cartridge::Mirroring;
use crate::ppu::Ppu;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Rambo {
    pub irq: bool,
    /// The last value written to $8000: a register, and the modes
    select: u8,
    registers: [u8; 16],
    latch: u8,
    counter: u8,
    /// The next clock loads the counter.
    is_reloading: bool,
    on: bool,
    counts_cycles: bool,
    divider: u8,
    /// Cycles until the interrupt that the counter has asked for
    delay: u8,
}

/// The register that only the program banks have
const THIRD_BANK: usize = 0xF;
/// Cycles for each count, in the mode that counts them
const CYCLES: u8 = 4;
/// Cycles from the end of the count to the interrupt
const DELAY: u8 = 4;

impl Rambo {
    pub fn power_on(&mut self, number: u16, banks: &mut Banks, ppu: &mut Ppu) {
        // The chip starts with anything here. This shows all of 8 KB.
        self.registers = [0, 2, 4, 5, 6, 7, 0, 1, 1, 3, 0, 0, 0, 0, 0, 2];
        banks.set_prg(0xE000, 8, -1);
        self.select_prg(banks);
        self.select_chr(number, banks, ppu);
    }

    fn select_prg(&self, banks: &mut Banks) {
        let mut order = [6, 7, THIRD_BANK];
        if self.select & 0x40 != 0 {
            order.swap(0, 2);
        }
        for (address, register) in [0x8000, 0xA000, 0xC000].into_iter().zip(order) {
            banks.set_prg(address, 8, self.registers[register] as i32);
        }
    }

    fn select_chr(&self, number: u16, banks: &mut Banks, ppu: &mut Ppu) {
        let r = self.registers;
        let mut chr = if self.select & 0x20 != 0 {
            [r[0], r[8], r[1], r[9], r[2], r[3], r[4], r[5]]
        } else {
            [
                r[0] & !1,
                r[0] | 1,
                r[1] & !1,
                r[1] | 1,
                r[2],
                r[3],
                r[4],
                r[5],
            ]
        };
        if self.select & 0x80 != 0 {
            chr.rotate_left(4);
        }
        if number == 158 {
            // The highest line is connected to the nametables.
            let tables = std::array::from_fn(|table| chr[table] >> 7);
            ppu.set_mirroring(Mirroring::PerTable(tables));
            chr = chr.map(|bank| bank & 0x7F);
        }
        for (window, bank) in chr.into_iter().enumerate() {
            banks.set_chr(ppu, window * 0x400, 1, bank as i32);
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
        match address & 0xE001 {
            0x8000 | 0x8001 => {
                if address & 1 == 0 {
                    self.select = value;
                } else {
                    self.registers[self.select as usize & 0xF] = value;
                }
                self.select_prg(banks);
                self.select_chr(number, banks, ppu);
            }
            0xA000 if number != 158 => ppu.set_mirroring(horizontal_if(value & 1 != 0)),
            0xC000 => self.latch = value,
            0xC001 => {
                self.counts_cycles = value & 1 != 0;
                self.is_reloading = true;
                self.divider = 0;
            }
            0xE000 => {
                (self.on, self.irq) = (false, false);
                self.delay = 0;
            }
            0xE001 => self.on = true,
            _ => {}
        }
    }

    pub fn count_line(&mut self) {
        if !self.counts_cycles {
            self.count();
        }
    }

    pub fn clock(&mut self, cycles: u32) {
        for _ in 0..cycles {
            if self.delay > 0 {
                self.delay -= 1;
                self.irq |= self.delay == 0;
            }
            if self.counts_cycles {
                self.divider += 1;
                if self.divider >= CYCLES {
                    self.divider = 0;
                    self.count();
                }
            }
        }
    }

    fn count(&mut self) {
        if std::mem::take(&mut self.is_reloading) {
            // One more, if it would be an even number
            self.counter = self.latch | (self.latch != 0) as u8;
        } else if self.counter == 0 {
            self.counter = self.latch;
        } else {
            self.counter -= 1;
        }
        if self.counter == 0 && self.on && self.delay == 0 {
            self.delay = DELAY;
        }
    }
}
