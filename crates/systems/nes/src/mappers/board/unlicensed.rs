//! Boards made for one or a few games without a license: 83 (Yoko), 56 and 142
//! (Kaiser), 91 (J.Y. Company), 117 and 193 (NTDEC)
//!
//! Sources: the pages "INES Mapper 056", "083", "091", "117", "142", "193" and "VRC3" of
//! the NESdev wiki, and MAME (BSD-3-Clause), src/devices/bus/nes/kaiser.cpp, cony.cpp,
//! pirate.cpp and ntdec.cpp, copyright Fabio Priuli.

use super::banks::Banks;
use super::{horizontal_if, mirroring_of, Low};
use crate::ppu::Ppu;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Unlicensed {
    pub irq: bool,
    submapper: u8,
    /// The banks of 8 KB at $8000, $A000 and $C000, and at $6000
    prg: [u8; 4],
    /// The fifth line of the banks of 56, which another chip has
    upper: [u8; 4],
    chr: [u8; 8],
    /// The register that the next value goes to (56 and 142)
    selected: u8,
    /// The game, on boards that can have several
    outer: u8,
    mode: u8,
    scratch: [u8; 4],
    latch: u16,
    counter: u16,
    on: bool,
    /// 83 can count what the PPU reads in place of cycles.
    counts_reads: bool,
    divider: u8,
    was_a12_high: bool,
}

/// How often 91 lets A12 rise before it interrupts: 8 lines
const RISES_91: u16 = 64;

impl Unlicensed {
    pub fn power_on(&mut self, (number, submapper): (u16, u8), banks: &mut Banks, ppu: &mut Ppu) {
        self.submapper = submapper;
        match number {
            56 | 142 => {
                // The game expects these lines to be on.
                self.upper = [if number == 56 { 0x10 } else { 0 }; 4];
                banks.set_prg(0xE000, 8, -1);
                self.select_kaiser(banks);
            }
            83 => self.select_83(banks, ppu),
            91 => self.select_91(banks, ppu),
            117 => banks.set_prg(0xC000, 16, -1),
            _ => banks.set_prg(0x8000, 32, -1),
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
        match number {
            56 | 142 => self.write_kaiser(number, address, value, banks, ppu),
            83 => self.write_83(address, value, banks, ppu),
            91 => self.write_91(address, value, banks, ppu),
            117 => self.write_117(address, value, banks, ppu),
            _ => {
                let v = value as i32;
                match address & 0xE007 {
                    0x6000 => banks.set_chr(ppu, 0, 4, v >> 2),
                    0x6001 => banks.set_chr(ppu, 0x1000, 2, v >> 1),
                    0x6002 => banks.set_chr(ppu, 0x1800, 2, v >> 1),
                    0x6003 => banks.set_prg(0x8000, 8, v & 0xF),
                    0x6004 => ppu.set_mirroring(horizontal_if(v & 1 != 0)),
                    _ => {}
                }
            }
        }
    }

    fn select_kaiser(&self, banks: &mut Banks) {
        for window in 0..3 {
            let bank = self.prg[window] | self.upper[window];
            banks.set_prg(0x8000 + window as u16 * 0x2000, 8, bank as i32);
        }
    }

    /// KS202, which is like VRC3 with more banks. 56 has another chip beside it.
    fn write_kaiser(
        &mut self,
        number: u16,
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        match address & 0xF000 {
            0x8000..=0xB000 => {
                let shift = (address >> 12 & 3) * 4;
                self.latch = self.latch & !(0xF << shift) | (value as u16 & 0xF) << shift;
            }
            0xC000 => {
                self.on = value & 2 != 0;
                if self.on {
                    self.counter = self.latch;
                }
                self.irq = false;
            }
            0xD000 => self.irq = false,
            0xE000 => self.selected = value & 7,
            0xF000 => {
                if number == 56 {
                    self.write_56(address, value, banks, ppu);
                }
                if let register @ 1..=4 = self.selected {
                    self.prg[register as usize - 1] = value & 0xF;
                }
                self.select_kaiser(banks);
            }
            _ => {}
        }
    }

    fn write_56(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        match address & 0xFC00 {
            0xF000 => {
                self.upper[address as usize & 3] = value & 0x10;
                banks.set_prg(0xE000, 8, (self.upper[3] | 0xF) as i32);
            }
            0xF800 => ppu.set_mirroring(horizontal_if(value & 1 == 0)),
            0xFC00 => {
                let window = address as usize & 7;
                banks.set_chr(ppu, window * 0x400, 1, value as i32 & 0x7F);
            }
            _ => {}
        }
    }

    /// The bank of 8 KB that a register of 83 chooses within its game
    fn bank_83(&self, bank: u8) -> i32 {
        let base = match self.submapper {
            2 | 3 => self.outer & 0x3F,
            _ => self.outer,
        };
        let mask = self.inner_banks_83();
        (base as i32) << 1 & !mask | bank as i32 & mask
    }

    /// The lines of the bank that do not choose the game
    fn inner_banks_83(&self) -> i32 {
        if self.submapper == 3 {
            0xF
        } else {
            0x1F
        }
    }

    fn select_83(&self, banks: &mut Banks, ppu: &mut Ppu) {
        let mask = self.inner_banks_83();
        match self.mode >> 3 & 3 {
            mode @ (0 | 1) => {
                let bank = match self.submapper {
                    2 | 3 => self.outer & 0x3F,
                    _ => self.outer,
                } as i32;
                banks.set_prg(0x8000, 16, bank);
                banks.set_prg(0xC000, 16, if mode == 0 { bank | mask >> 1 } else { bank });
            }
            _ => {
                for window in 0..3 {
                    let bank = self.bank_83(self.prg[window]);
                    banks.set_prg(0x8000 + window as u16 * 0x2000, 8, bank);
                }
                banks.set_prg(0xE000, 8, self.bank_83(0xFF));
            }
        }
        // Boards with more patterns than eight lines reach have larger banks.
        let has_large_banks =
            self.submapper == 1 || self.submapper == 0 && banks.chr_rom.len() > 0x40000;
        if has_large_banks {
            for (window, register) in [0, 1, 6, 7].into_iter().enumerate() {
                banks.set_chr(ppu, window * 0x800, 2, self.chr[register] as i32);
            }
            return;
        }
        let game = match self.submapper {
            2 => self.outer >> 4 & 3,
            3 => self.outer >> 6,
            _ => 0,
        } as i32;
        for (window, &bank) in self.chr.iter().enumerate() {
            banks.set_chr(ppu, window * 0x400, 1, game << 8 | bank as i32);
        }
    }

    fn write_83(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        if address < 0x8000 {
            if address & 0xF100 == 0x5100 {
                self.scratch[address as usize & 3] = value;
            }
            return;
        }
        match address & 0x318 {
            0x000..=0x018 => self.outer = value,
            0x100..=0x118 => {
                self.mode = value;
                ppu.set_mirroring(mirroring_of(value));
            }
            0x200..=0x218 if address & 1 == 0 => {
                self.counter = self.counter & 0xFF00 | value as u16;
                self.irq = false;
                return;
            }
            0x200..=0x218 => {
                self.counter = self.counter & 0xFF | (value as u16) << 8;
                self.on = self.mode & 0x80 != 0;
                return;
            }
            0x300 | 0x308 => self.prg[address as usize & 3] = value,
            0x310 => self.chr[address as usize & 7] = value,
            _ => {
                // It is not known which of the bits is connected.
                self.counts_reads = value != 0;
                return;
            }
        }
        self.select_83(banks, ppu);
    }

    fn select_91(&self, banks: &mut Banks, ppu: &mut Ppu) {
        // The board of submapper 1 has only one game.
        let outer = self.outer as i32;
        let game = (outer >> 1 & 3) << 4;
        for window in 0..2 {
            let bank = game | self.prg[window] as i32;
            banks.set_prg(0x8000 + window as u16 * 0x2000, 8, bank);
        }
        let last = if self.submapper == 1 {
            -1
        } else {
            game >> 1 | 7
        };
        banks.set_prg(0xC000, 16, last);
        for (window, &bank) in self.chr[..4].iter().enumerate() {
            banks.set_chr(ppu, window * 0x800, 2, (outer & 1) << 8 | bank as i32);
        }
    }

    fn write_91(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        let has_timer = self.submapper == 1;
        let mask = if has_timer { 0xF007 } else { 0xF003 };
        match address & mask {
            register @ 0x6000..=0x6003 => self.chr[register as usize & 3] = value,
            register @ (0x7000 | 0x7001) => self.prg[register as usize & 1] = value,
            0x6004 => return ppu.set_mirroring(horizontal_if(true)),
            0x6005 => return ppu.set_mirroring(horizontal_if(false)),
            0x6006 => self.latch = self.latch & 0xFF00 | value as u16,
            0x6007 => self.latch = self.latch & 0xFF | (value as u16) << 8,
            0x7002 | 0x7006 => (self.on, self.irq) = (false, false),
            0x7003 | 0x7007 => {
                self.on = true;
                self.counter = if has_timer { self.latch } else { RISES_91 };
                self.divider = 0;
            }
            0x8000..=0x9FFF if !has_timer => self.outer = address as u8 & 7,
            _ => return,
        }
        self.select_91(banks, ppu);
    }

    fn write_117(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        let v = value as i32;
        match address {
            0x8000..=0x8002 => banks.set_prg(0x8000 + (address & 3) * 0x2000, 8, v),
            0xA000..=0xA007 => banks.set_chr(ppu, (address as usize & 7) * 0x400, 1, v),
            0xC001 => self.latch = value as u16,
            0xC002 => self.irq = false,
            0xC003 => self.counter = self.latch,
            0xD000 => ppu.set_mirroring(horizontal_if(v & 1 != 0)),
            0xE000 => (self.on, self.irq) = (v & 1 != 0, false),
            _ => {}
        }
    }

    pub fn read(&self, number: u16, address: u16, open_bus: u8) -> Option<u8> {
        match address & 0xF100 {
            // Two solder pads, both open
            0x5000 if number == 83 => Some(open_bus & 0xFC),
            0x5100 if number == 83 => Some(self.scratch[address as usize & 3]),
            _ => None,
        }
    }

    pub fn low(&self, number: u16, address: u16, banks: &Banks) -> Low {
        let rom = |bank: i32| Low::Rom(banks.prg_byte(bank as usize, address));
        match (number, self.submapper) {
            (142, _) => rom(self.prg[3] as i32),
            (83, 2) => Low::Ram(self.outer >> 6),
            (83, _) if self.mode & 0x20 != 0 => rom(self.bank_83(self.prg[3])),
            // The registers are here.
            (91 | 193, _) => Low::Nothing,
            _ => Low::Ram(0),
        }
    }

    /// The PPU has read the patterns of another line.
    pub fn count_line(&mut self, number: u16) {
        if number == 117 && self.on && self.counter > 0 {
            self.counter -= 1;
            self.irq |= self.counter == 0;
        }
    }

    /// Whether [`Self::dot`] has to be called
    pub fn watches_ppu(number: u16) -> bool {
        matches!(number, 83 | 91)
    }

    /// The PPU has gone on by a dot.
    pub fn dot(&mut self, number: u16, is_a12_high: bool) {
        let has_risen = is_a12_high && !self.was_a12_high;
        self.was_a12_high = is_a12_high;
        let counts = match number {
            83 => self.counts_reads,
            _ => self.submapper != 1,
        };
        if has_risen && counts {
            self.count(number == 83 && self.mode & 0x40 == 0);
        }
    }

    pub fn clock(&mut self, number: u16, cycles: u32) {
        for _ in 0..cycles {
            match number {
                56 | 142 if self.on => {
                    let (counter, is_over) = self.counter.overflowing_add(1);
                    self.counter = counter;
                    if is_over {
                        self.counter = self.latch;
                        (self.on, self.irq) = (false, true);
                    }
                }
                83 if !self.counts_reads => self.count(self.mode & 0x40 == 0),
                91 if self.submapper == 1 && self.on => {
                    self.divider = (self.divider + 1) & 3;
                    if self.divider == 0 {
                        // Five steps in four cycles
                        self.counter = self.counter.saturating_sub(5);
                        if self.counter == 0 {
                            (self.on, self.irq) = (false, true);
                        }
                    }
                }
                _ => return,
            }
        }
    }

    /// One step of a counter that stops at 0
    fn count(&mut self, is_up: bool) {
        if !self.on || self.counter == 0 {
            return;
        }
        self.counter = if is_up {
            self.counter.wrapping_add(1)
        } else {
            self.counter - 1
        };
        if self.counter == 0 {
            (self.on, self.irq) = (false, true);
        }
    }
}
