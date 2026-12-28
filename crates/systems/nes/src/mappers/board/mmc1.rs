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
    /// The timer of the Nintendo World Championships
    #[serde(default)]
    contest: Contest,
}

/// What the board of the Nintendo World Championships 1990 (105) adds: a timer for the
/// contest, and a ROM for each half of its games
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Contest {
    /// The bit that stops the timer has to go off and on again to leave the first bank.
    step: u8,
    counter: u32,
    irq: bool,
}

/// Six minutes and 15 seconds. The switches on the board are set so for a contest.
const CONTEST_CYCLES: u32 = 0x2800_0000;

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
            contest: Contest::default(),
        }
    }
}

impl Mmc1 {
    pub fn power_on(&mut self, board: (u16, u8), banks: &mut Banks, ppu: &mut Ppu) {
        if board.0 == 105 {
            self.chr[0] = 0x10;
        }
        self.select(board, banks, ppu);
    }

    /// `instruction` is the same for the writes of one instruction: the chip
    /// ignores a write that follows directly on another.
    pub fn write(
        &mut self,
        board: (u16, u8),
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
        self.select(board, banks, ppu);
    }

    pub fn clock(&mut self, cycles: u32) {
        let contest = &mut self.contest;
        if self.chr[0] & 0x10 == 0 && !contest.irq {
            contest.counter += cycles;
            contest.irq = contest.counter >= CONTEST_CYCLES;
        }
    }

    pub fn irq(&self) -> bool {
        self.contest.irq
    }

    fn select_for_contest(&mut self, banks: &mut Banks) {
        let [first, _] = self.chr;
        let is_stopped = first & 0x10 != 0;
        let contest = &mut self.contest;
        if is_stopped {
            contest.counter = 0;
            contest.irq = false;
        }
        match contest.step {
            0 if !is_stopped => contest.step = 1,
            1 if is_stopped => contest.step = 2,
            _ => {}
        }
        if contest.step < 2 {
            banks.set_prg(0x8000, 32, 0);
        } else if first & 8 == 0 {
            banks.set_prg(0x8000, 32, first as i32 >> 1 & 3);
        } else {
            let bank = |number: u8| (number & 7 | 8) as i32;
            let (first, second) = match self.control >> 2 & 3 {
                0 | 1 => (bank(self.prg & !1), bank(self.prg | 1)),
                2 => (bank(0), bank(self.prg)),
                _ => (bank(self.prg), bank(7)),
            };
            banks.set_prg(0x8000, 16, first);
            banks.set_prg(0xC000, 16, second);
        }
    }

    fn select(&mut self, (number, submapper): (u16, u8), banks: &mut Banks, ppu: &mut Ppu) {
        if number == 105 {
            self.select_for_contest(banks);
            return;
        }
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
        let off = self.prg & 0x10 != 0 || is_snrom && number != 105 && chr & 0x10 != 0;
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
