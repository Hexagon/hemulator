//! RAMBO-1 by Tengen (64), and the board that uses it for the nametables too
//! (158). It is like MMC3, with more banks and a counter that can also count CPU
//! cycles.

use super::banks::Banks;
use super::horizontal_if;
use crate::cartridge::Mirroring;
use crate::ppu::Ppu;

/// CPU cycles from when the counter ends to the interrupt, when it counts lines
/// and when it counts cycles
const LINE_DELAY: u8 = 2;
const CYCLE_DELAY: u8 = 1;
/// How many CPU cycles are one step
const DIVIDER: u8 = 4;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Rambo {
    selected: u8,
    registers: [u8; 16],
    tables: [u8; 4],
    latch: u8,
    counter: u8,
    reload: bool,
    counts_cycles: bool,
    /// One more step of cycles follows after the change to lines.
    last_step: bool,
    divider: u8,
    on: bool,
    delay: u8,
    pub irq: bool,
}

impl Rambo {
    pub fn power_on(&mut self, number: u16, banks: &mut Banks, ppu: &mut Ppu) {
        self.registers[..8].copy_from_slice(&[0, 2, 4, 5, 6, 7, 0, 1]);
        self.registers[15] = 0xFE;
        banks.set_prg(0xE000, 8, -1);
        self.apply(banks, ppu);
        if number == 158 {
            ppu.set_mirroring(Mirroring::PerTable(self.tables));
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
            0x8000 => self.selected = value,
            0x8001 => {
                if number == 158 {
                    self.set_table(value >> 7, ppu);
                }
                self.registers[self.selected as usize & 0xF] = value;
            }
            0xA000 if number != 158 => ppu.set_mirroring(horizontal_if(value & 1 != 0)),
            0xC000 => self.latch = value,
            0xC001 => {
                let counts_cycles = value & 1 != 0;
                self.last_step |= self.counts_cycles && !counts_cycles;
                self.counts_cycles = counts_cycles;
                if counts_cycles {
                    self.divider = 0;
                }
                self.reload = true;
            }
            0xE000 => {
                self.on = false;
                self.irq = false;
            }
            0xE001 => self.on = true,
            _ => {}
        }
        if address < 0xA000 {
            self.apply(banks, ppu);
        }
    }

    /// The upper bit of a pattern bank chooses the nametable at the same place.
    fn set_table(&mut self, screen: u8, ppu: &mut Ppu) {
        match (self.selected & 0x80 != 0, self.selected & 7) {
            (true, register @ 2..=5) => self.tables[register as usize - 2] = screen,
            (false, 0) => self.tables[..2].fill(screen),
            (false, 1) => self.tables[2..].fill(screen),
            _ => {}
        }
        ppu.set_mirroring(Mirroring::PerTable(self.tables));
    }

    fn apply(&self, banks: &mut Banks, ppu: &mut Ppu) {
        let r = self.registers.map(i32::from);
        let prg = if self.selected & 0x40 != 0 {
            [r[15], r[6], r[7]]
        } else {
            [r[6], r[7], r[15]]
        };
        for (window, bank) in prg.into_iter().enumerate() {
            banks.set_prg(0x8000 + window as u16 * 0x2000, 8, bank);
        }
        // The first two are banks of 2 KB, or four of 1 KB
        let (second, fourth) = if self.selected & 0x20 != 0 {
            (r[8], r[9])
        } else {
            (r[0] | 1, r[1] | 1)
        };
        let is_large = self.selected & 0x20 == 0;
        let first = |bank: i32| if is_large { bank & !1 } else { bank };
        let chr = [
            first(r[0]),
            second,
            first(r[1]),
            fourth,
            r[2],
            r[3],
            r[4],
            r[5],
        ];
        let swap = if self.selected & 0x80 != 0 { 4 } else { 0 };
        for (window, bank) in chr.into_iter().enumerate() {
            banks.set_chr(ppu, (window ^ swap) * 0x400, 1, bank);
        }
    }

    pub fn count_line(&mut self) {
        if !self.counts_cycles {
            self.count(LINE_DELAY);
        }
    }

    fn count(&mut self, delay: u8) {
        if self.reload {
            self.counter = self
                .latch
                .saturating_add(if self.latch <= 1 { 1 } else { 2 });
            self.reload = false;
        } else if self.counter == 0 {
            self.counter = self.latch.saturating_add(1);
        }
        self.counter -= 1;
        if self.counter == 0 && self.on {
            self.delay = delay;
        }
    }

    pub fn clock(&mut self, cycles: u32) {
        for _ in 0..cycles {
            if self.delay > 0 {
                self.delay -= 1;
                self.irq |= self.delay == 0;
            }
            if self.counts_cycles || self.last_step {
                self.divider = (self.divider + 1) % DIVIDER;
                if self.divider == 0 {
                    self.count(CYCLE_DELAY);
                    self.last_step = false;
                }
            }
        }
    }
}
