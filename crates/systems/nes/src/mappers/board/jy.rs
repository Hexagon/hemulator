//! The chip of J.Y. Company (90, 209 and 211), with many modes, a counter that can
//! count four different things, and a multiplier

use super::banks::Banks;
use super::{mirroring_of, Low};
use crate::ppu::{Ppu, Table};

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct JyCompany {
    prg: [u8; 4],
    /// The banks for the patterns
    chr: [u16; 8],
    /// Banks in place of the nametables
    tables: [u16; 4],
    /// $D000 to $D003
    modes: [u8; 4],
    factors: [u8; 2],
    ram: u8,
    irq_on: bool,
    irq_mode: u8,
    prescaler: u8,
    counter: u8,
    /// A mask for writes to the two counters
    scramble: u8,
    was_a12_high: bool,
    pub irq: bool,
}

/// What the counter counts, in the lower two bits of $C001
const CYCLES: u8 = 0;
const A12_RISES: u8 = 1;
const PPU_READS: u8 = 2;

impl JyCompany {
    pub fn power_on(&mut self, number: u16, banks: &mut Banks, ppu: &mut Ppu) {
        self.select(number, banks, ppu);
    }

    pub fn write(
        &mut self,
        number: u16,
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        let low = |old: u16| old & 0xFF00 | value as u16;
        let high = |old: u16| old & 0xFF | (value as u16) << 8;
        let window = address as usize & 7;
        match address & 0xF803 {
            0x5800 => self.factors[0] = value,
            0x5801 => self.factors[1] = value,
            0x5803 => self.ram = value,
            _ => {}
        }
        match address & 0xF007 {
            0x8000..=0x8007 => self.prg[window & 3] = value & 0x7F,
            0x9000..=0x9007 => self.chr[window] = low(self.chr[window]),
            0xA000..=0xA007 => self.chr[window] = high(self.chr[window]),
            0xB000..=0xB003 => self.tables[window] = low(self.tables[window]),
            0xB004..=0xB007 => self.tables[window & 3] = high(self.tables[window & 3]),
            0xC000 => self.turn_irq(value & 1 != 0),
            0xC001 => self.irq_mode = value,
            0xC002 => self.turn_irq(false),
            0xC003 => self.turn_irq(true),
            0xC004 => self.prescaler = value ^ self.scramble,
            0xC005 => self.counter = value ^ self.scramble,
            0xC006 => self.scramble = value,
            0xD000..=0xD003 => self.modes[window] = value,
            _ => return,
        }
        if address < 0xC000 || address >= 0xD000 {
            self.select(number, banks, ppu);
        }
    }

    fn turn_irq(&mut self, on: bool) {
        self.irq_on = on;
        self.irq &= on;
    }

    /// In mode 3 the lines of the program banks are in the opposite order.
    fn program_bank(&self, register: usize) -> i32 {
        let bank = self.prg[register];
        if self.modes[0] & 3 == 3 {
            (bank.reverse_bits() >> 1) as i32
        } else {
            bank as i32
        }
    }

    /// The bank for $6000, in 8 KB, if there is ROM
    fn low_bank(&self) -> Option<usize> {
        let bank = self.program_bank(3) as usize;
        (self.modes[0] & 0x80 != 0).then_some(match self.modes[0] & 3 {
            0 => bank * 4 + 3,
            1 => bank * 2 + 1,
            _ => bank,
        })
    }

    fn pattern_bank(&self, register: usize) -> i32 {
        let [mode, _, _, block] = self.modes;
        let size = mode >> 3 & 3;
        let shows_first_twice = size >= 2 && block & 0x80 != 0;
        let register = match register {
            2 | 3 if shows_first_twice => register - 2,
            _ => register,
        };
        let bank = self.chr[register];
        if block & 0x20 != 0 {
            return bank as i32;
        }
        let part = (block & 0x18) >> 2 | block & 1;
        let bits = 5 + size;
        (bank & ((1 << bits) - 1) | (part as u16) << bits) as i32
    }

    fn select(&self, number: u16, banks: &mut Banks, ppu: &mut Ppu) {
        let mode = self.modes[0];
        let last = if mode & 4 != 0 {
            self.program_bank(3)
        } else {
            -1
        };
        match mode & 3 {
            0 => banks.set_prg(0x8000, 32, last),
            1 => {
                banks.set_prg(0x8000, 16, self.program_bank(1));
                banks.set_prg(0xC000, 16, last);
            }
            _ => {
                for window in 0..3 {
                    let address = 0x8000 + window as u16 * 0x2000;
                    banks.set_prg(address, 8, self.program_bank(window));
                }
                banks.set_prg(0xE000, 8, last);
            }
        }
        let windows = 1 << (mode >> 3 & 3);
        for window in 0..windows {
            let bank = self.pattern_bank(window * 8 / windows);
            banks.set_chr(ppu, window * 0x2000 / windows, 8 / windows, bank);
        }
        self.connect(number, banks, ppu);
        if number == 90 || number == 209 && mode & 0x20 == 0 {
            ppu.set_mirroring(mirroring_of(self.modes[1]));
        }
    }

    /// Show pattern ROM as nametables
    pub fn connect(&self, number: u16, banks: &Banks, ppu: &mut Ppu) {
        let mode = self.modes[0];
        if number == 90 {
            return;
        }
        if number == 209 && mode & 0x20 == 0 {
            return ppu.reserve_tables();
        }
        let tables = self.tables.map(|bank| {
            let is_rom = mode & 0x40 != 0 || (bank as u8 ^ self.modes[2]) & 0x80 != 0;
            if is_rom {
                Table::Rom(banks.chr_bank(bank as usize))
            } else {
                Table::Screen(bank as u8 & 1)
            }
        });
        ppu.connect_tables(tables, [None; 8]);
    }

    pub fn read(&self, address: u16) -> Option<u8> {
        let product = (self.factors[0] as u16 * self.factors[1] as u16).to_le_bytes();
        Some(match address & 0xF803 {
            // Switches
            0x5000 => 0,
            0x5800 => product[0],
            0x5801 => product[1],
            0x5803 => self.ram,
            _ => return None,
        })
    }

    pub fn low(&self, address: u16, banks: &Banks) -> Low {
        match self.low_bank() {
            Some(bank) => Low::Rom(banks.prg_byte(bank, address)),
            None => Low::Nothing,
        }
    }

    pub fn clock(&mut self, cycles: u32) {
        if self.irq_mode & 3 == CYCLES {
            for _ in 0..cycles {
                self.count();
            }
        }
    }

    /// The PPU has gone on by a dot.
    pub fn dot(&mut self, has_read: bool, is_a12_high: bool) {
        let has_risen = is_a12_high && !self.was_a12_high;
        self.was_a12_high = is_a12_high;
        match self.irq_mode & 3 {
            A12_RISES if has_risen => self.count(),
            PPU_READS if has_read => self.count(),
            _ => {}
        }
    }

    fn count(&mut self) {
        let mask = if self.irq_mode & 4 != 0 { 7 } else { 0xFF };
        let is_up = match self.irq_mode >> 6 {
            1 => true,
            2 => false,
            _ => return,
        };
        let step = |number: u8| {
            if is_up {
                number.wrapping_add(1)
            } else {
                number.wrapping_sub(1)
            }
        };
        let lower = step(self.prescaler & mask) & mask;
        self.prescaler = self.prescaler & !mask | lower;
        if lower != 0 {
            return;
        }
        self.counter = step(self.counter);
        let end = if is_up { 0 } else { 0xFF };
        self.irq |= self.irq_on && self.counter == end;
    }
}
