//! MMC1 by Nintendo (1, and 155 for its first version)
//!
//! It is written one bit at a time. The pattern banks have five bits, and boards
//! with only 8 KB of patterns use the bits that are left for other things: the
//! upper half of a program of 512 KB (SUROM, SXROM), a bank of RAM (SOROM, SXROM)
//! or to turn the RAM off (SNROM).

use super::banks::Banks;
use super::Low;
use crate::cartridge::Mirroring;
use crate::ppu::Ppu;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Mmc1 {
    /// The bits that have come, below a one that shows how many
    shift: u8,
    control: u8,
    chr: [u8; 2],
    prg: u8,
    /// When the last write was
    written: Option<u64>,
}

/// The one when no bits have come
const EMPTY: u8 = 0x10;
/// The last bank fixed at $C000, which is how the chip starts
const LAST_FIXED: u8 = 0x0C;
const KB_256: usize = 0x4_0000;

impl Default for Mmc1 {
    fn default() -> Self {
        Self {
            shift: EMPTY,
            control: LAST_FIXED,
            chr: [0; 2],
            prg: 0,
            written: None,
        }
    }
}

impl Mmc1 {
    pub fn power_on(&self, submapper: u8, banks: &mut Banks, ppu: &mut Ppu) {
        self.select(submapper, banks, ppu);
    }

    /// `instruction` is the same for the writes of one instruction: the chip
    /// ignores a write that follows directly on another.
    pub fn write(
        &mut self,
        submapper: u8,
        address: u16,
        value: u8,
        instruction: u64,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        if self.written.replace(instruction) == Some(instruction) {
            return;
        }
        if value & 0x80 != 0 {
            self.shift = EMPTY;
            self.control |= LAST_FIXED;
        } else {
            let full = self.shift & 1 != 0;
            self.shift = self.shift >> 1 | (value & 1) << 4;
            if !full {
                return;
            }
            let register = match address >> 13 & 3 {
                0 => &mut self.control,
                1 => &mut self.chr[0],
                2 => &mut self.chr[1],
                _ => &mut self.prg,
            };
            *register = std::mem::replace(&mut self.shift, EMPTY);
            ppu.set_mirroring(match self.control & 3 {
                0 => Mirroring::SingleScreenLower,
                1 => Mirroring::SingleScreenUpper,
                2 => Mirroring::Vertical,
                _ => Mirroring::Horizontal,
            });
        }
        self.select(submapper, banks, ppu);
    }

    fn select(&self, submapper: u8, banks: &mut Banks, ppu: &mut Ppu) {
        let upper_half = match banks.prg_rom.len() > KB_256 {
            true => self.chr[0] & 0x10,
            false => 0,
        };
        let bank = |number: u8| (upper_half | number & 0xF) as i32;
        let (first, second) = match self.control >> 2 & 3 {
            // SEROM and its like have 32 KB that the chip does not switch
            _ if submapper == 5 => (0, 1),
            0 | 1 => (bank(self.prg & !1), bank(self.prg | 1)),
            2 => (bank(0), bank(self.prg)),
            _ => (bank(self.prg), bank(0xF)),
        };
        banks.set_prg(0x8000, 16, first);
        banks.set_prg(0xC000, 16, second);

        let [first, second] = self.chr.map(i32::from);
        if self.control & 0x10 != 0 {
            banks.set_chr(ppu, 0, 4, first);
            banks.set_chr(ppu, 0x1000, 4, second);
        } else {
            banks.set_chr(ppu, 0, 8, first >> 1);
        }
    }

    pub fn low(&self, number: u16, banks: &Banks) -> Low {
        let (chr, ram_banks) = (self.chr[0], banks.ram_size / 0x2000);
        let is_snrom =
            banks.has_chr_ram() && banks.prg_rom.len() <= KB_256 && banks.ram_size <= 0x2000;
        let off = self.prg & 0x10 != 0 || is_snrom && chr & 0x10 != 0;
        if off && number != 155 {
            return Low::Nothing;
        }
        Low::Ram(match ram_banks {
            0 | 1 => 0,
            2 => chr >> 3 & 1,
            _ => chr >> 2 & 3,
        })
    }
}
