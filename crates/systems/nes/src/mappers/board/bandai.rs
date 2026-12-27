//! Bandai FCG-1/2 and LZ93D50 (16, 153, 159). The LZ93D50 has its registers at
//! $8000 instead of $6000, a latch for its timer, and lines for an EEPROM.
//!
//! # References
//! - <https://www.nesdev.org/wiki/INES_Mapper_016>
//! - <https://www.nesdev.org/wiki/INES_Mapper_153>
//! - <https://www.nesdev.org/wiki/INES_Mapper_159>

use super::banks::Banks;
use super::{mirroring_of, Low};
use crate::ppu::Ppu;
use emu_core::eeprom_24c::{Eeprom24c, Kind};

/// Where the EEPROM is seen in a byte that the program reads
const EEPROM_BIT: u8 = 0x10;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Bandai {
    /// Mapper 153: RAM instead of the EEPROM, and up to 512 KB of program
    has_ram: bool,
    ram_on: bool,
    eeprom: Option<Eeprom24c>,
    prg: u8,
    /// The upper bit of the program bank, with mapper 153
    prg_high: u8,
    irq_on: bool,
    counter: u16,
    latch: u16,
    pub irq: bool,
}

impl Bandai {
    /// `is_battery_known` means that the header would name an EEPROM
    pub fn new(board: (u16, u8), prg_size: usize, is_battery_known: bool, battery: bool) -> Self {
        // Old headers give the one board with more than 256 KB as mapper 16
        let has_ram = board.0 == 153 || prg_size > 0x4_0000;
        let kind = match board {
            _ if has_ram => None,
            (159, _) => Some(Kind::X24c01),
            (_, 4) => None,
            _ => (battery || !is_battery_known).then_some(Kind::C02),
        };
        Self {
            has_ram,
            eeprom: kind.map(Eeprom24c::new),
            ..Self::default()
        }
    }

    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xC000, 16, self.last_bank());
    }

    /// The bank at $C000, the last one of 256 KB
    fn last_bank(&self) -> i32 {
        if self.has_ram {
            (self.prg_high << 4 | 0xF) as i32
        } else {
            -1
        }
    }

    pub fn eeprom(&self) -> Option<&Eeprom24c> {
        self.eeprom.as_ref()
    }

    pub fn eeprom_mut(&mut self) -> Option<&mut Eeprom24c> {
        self.eeprom.as_mut()
    }

    /// Whether this can come from a save state of the board `old`
    pub fn fits(&self, old: &Self) -> bool {
        let eeprom_fits = match (&self.eeprom, &old.eeprom) {
            (Some(new), Some(old)) => new.is_valid(old.kind()),
            (new, old) => new.is_none() && old.is_none(),
        };
        self.has_ram == old.has_ram && eeprom_fits
    }

    pub fn low(&self) -> Low {
        match &self.eeprom {
            Some(eeprom) => Low::Bits {
                value: if eeprom.output() { EEPROM_BIT } else { 0 },
                mask: EEPROM_BIT,
            },
            None if self.has_ram && self.ram_on => Low::Ram(0),
            None => Low::Nothing,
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
        // An old header does not say which chip it is, but no program writes to
        // the registers of the other one
        let is_fcg = address < 0x8000;
        if address < 0x6000 || is_fcg && (self.has_ram || submapper == 5) {
            return;
        }
        if !is_fcg && submapper == 4 {
            return;
        }
        match address & 0xF {
            register @ 0..=7 if self.has_ram => {
                if register < 4 {
                    self.prg_high = value & 1;
                    self.select_prg(banks);
                }
            }
            register @ 0..=7 => banks.set_chr(ppu, register as usize * 0x400, 1, value as i32),
            8 => {
                self.prg = value & 0xF;
                self.select_prg(banks);
            }
            9 => ppu.set_mirroring(mirroring_of(value)),
            0xA => {
                self.irq_on = value & 1 != 0;
                self.irq = false;
                if !is_fcg {
                    self.counter = self.latch;
                }
            }
            register @ (0xB | 0xC) => {
                self.latch = if register == 0xB {
                    self.latch & 0xFF00 | value as u16
                } else {
                    self.latch & 0xFF | (value as u16) << 8
                };
                if is_fcg {
                    self.counter = self.latch;
                }
            }
            0xD if self.has_ram => self.ram_on = value & 0x20 != 0,
            0xD => {
                if let Some(eeprom) = &mut self.eeprom {
                    // Bit 7 lets go of the data line, to read
                    eeprom.set_lines(value & 0x20 != 0, value & 0xC0 != 0);
                }
            }
            _ => {}
        }
    }

    fn select_prg(&self, banks: &mut Banks) {
        banks.set_prg(0x8000, 16, (self.prg_high << 4 | self.prg) as i32);
        banks.set_prg(0xC000, 16, self.last_bank());
    }

    pub fn clock(&mut self, cycles: u32) {
        if self.irq_on {
            // It goes on below 0, and that is when the interrupt comes
            self.irq |= cycles > self.counter as u32;
            self.counter = self.counter.wrapping_sub(cycles as u16);
        }
    }
}
