//! Cartridges with many games, and others made of simple logic, mostly without a
//! license. Often the address of a write says which bank to use, not the value.
//!
//! Sources for 15, 51, 53, 188, 230, 234 and 235: the pages "INES Mapper 015", "188",
//! "230", "234" and "235" of the NESdev wiki, and MAME (BSD-3-Clause),
//! src/devices/bus/nes/multigame.cpp, ave.cpp and karastudio.cpp, copyright Fabio Priuli.

use super::banks::Banks;
use super::{horizontal_if, Low};
use crate::cartridge::Mirroring;
use crate::ppu::Ppu;

/// The numbers of the boards in this file
pub const NUMBERS: [u16; 46] = [
    15, 28, 29, 34, 38, 39, 41, 46, 51, 53, 57, 58, 59, 60, 61, 62, 99, 107, 133, 149, 150, 177,
    188, 200, 201, 202, 203, 204, 212, 213, 225, 226, 227, 228, 229, 230, 231, 233, 234, 235, 240,
    241, 242, 243, 246, 255,
];

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Multi {
    registers: [u8; 8],
    selected: u8,
    /// The nametable that the register for the banks chooses on 28
    screen: u8,
    /// How often the reset button was pressed
    #[serde(default)]
    resets: u8,
}

/// The addresses that the registers of a board are at
fn is_register(number: u16, address: u16) -> bool {
    match number {
        28 => address >= 0x8000 || (0x5000..0x6000).contains(&address),
        34 => (0x7FFD..=0x7FFF).contains(&address),
        38 => (0x7000..0x8000).contains(&address),
        41 => address >= 0x8000 || (0x6000..0x6800).contains(&address),
        46 | 51 | 53 => address >= 0x6000,
        // One of the lines to the controllers
        99 => address == 0x4016,
        133 => address & 0x6100 == 0x4100,
        150 | 243 => address & 0xC100 == 0x4100,
        // Only the reset button chooses the game
        60 => false,
        234 => is_seen_by_234(address),
        240 => (0x4020..0x6000).contains(&address),
        246 => (0x6000..0x6800).contains(&address),
        _ => address >= 0x8000,
    }
}

/// Maxi 15 also takes the numbers that the program reads here.
fn is_seen_by_234(address: u16) -> bool {
    matches!(address, 0xFF80..=0xFF9F | 0xFFE8..=0xFFF7)
}

/// Two banks of 16 KB
fn set_pair(banks: &mut Banks, first: i32, second: i32) {
    banks.set_prg(0x8000, 16, first);
    banks.set_prg(0xC000, 16, second);
}

/// One bank of 16 KB twice, or two that follow each other
fn set_16_or_32(banks: &mut Banks, bank: i32, is_twice: bool) {
    if is_twice {
        set_pair(banks, bank, bank);
    } else {
        banks.set_prg(0x8000, 32, bank >> 1);
    }
}

/// Which part of 1 MB of the file is in one of the four sockets of 235. The second and
/// the fourth are empty if there are only two ROMs.
fn chip_235(size: usize, socket: i32) -> Option<i32> {
    let is_every_second = size <= 0x20_0000;
    let chip = if is_every_second { socket >> 1 } else { socket };
    let is_empty = is_every_second && socket & 1 != 0 || chip as usize * 0x10_0000 >= size;
    (!is_empty || socket == 0).then_some(chip)
}

/// The Karaoke Studio has 128 KB itself, and room for more.
fn has_expansion_188(banks: &Banks) -> bool {
    banks.prg_rom.len() > 0x20000
}

impl Multi {
    /// Pattern RAM that a board has if it has no pattern ROM
    pub fn chr_ram(number: u16) -> usize {
        match number {
            28 | 29 => 0x8000,
            _ => 0x2000,
        }
    }

    pub fn has_wram(number: u16) -> bool {
        matches!(
            number,
            15 | 28 | 29 | 34 | 99 | 177 | 227 | 240 | 241 | 242 | 246
        )
    }

    pub fn power_on(&mut self, number: u16, banks: &mut Banks, ppu: &mut Ppu) {
        match number {
            28 | 29 => banks.set_prg(0xC000, 16, -1),
            246 => banks.set_prg(0xE000, 8, -1),
            51 => {
                self.registers[0] = 2;
                self.select_51(banks);
            }
            53 => banks.set_prg(0x8000, 32, 0),
            60 | 149 => set_pair(banks, 0, (number == 149) as i32),
            230 => self.press_reset(number, banks, ppu),
            188 => {
                let last = if has_expansion_188(banks) { 7 } else { -1 };
                set_pair(banks, 0, last);
            }
            34 | 99 | 133 | 150 | 234 | 240 | 243 => {}
            _ => self.write(number, 0x8000, 0, banks, ppu),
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
        if !is_register(number, address) {
            return;
        }
        let v = value as i32;
        let a = address as i32;
        let bit = |number: u32| a >> number & 1 != 0;
        match number {
            15 => {
                let bank = v & 0x3F;
                match a & 3 {
                    0 => banks.set_prg(0x8000, 32, bank >> 1),
                    1 => set_pair(banks, bank, bank | 7),
                    2 => {
                        for address in [0x8000, 0xA000, 0xC000, 0xE000] {
                            banks.set_prg(address, 8, bank << 1 | v >> 7);
                        }
                    }
                    _ => set_pair(banks, bank, bank),
                }
                ppu.set_mirroring(horizontal_if(v & 0x40 != 0));
                banks.set_chr_writable(ppu, matches!(a & 3, 1 | 2));
            }
            28 if address < 0x8000 => self.selected = value >> 6 & 2 | value & 1,
            28 => self.write_action_53(value, banks, ppu),
            29 => {
                banks.set_chr(ppu, 0, 8, v & 3);
                banks.set_prg(0x8000, 16, v >> 2 & 7);
            }
            // NINA-001
            34 => match address {
                0x7FFD => banks.set_prg(0x8000, 32, v & 1),
                _ => banks.set_chr(ppu, (address as usize - 0x7FFE) * 0x1000, 4, v & 0xF),
            },
            38 => {
                banks.set_prg(0x8000, 32, v & 3);
                banks.set_chr(ppu, 0, 8, v >> 2 & 3);
            }
            39 | 241 => banks.set_prg(0x8000, 32, v),
            41 => {
                // The pattern bank can be changed only in the games from 4 on.
                let [prg, chr, ..] = &mut self.registers;
                if address < 0x8000 {
                    *prg = address as u8 & 7;
                    *chr = *chr & 3 | (address >> 1) as u8 & 0xC;
                    banks.set_prg(0x8000, 32, *prg as i32);
                    ppu.set_mirroring(horizontal_if(bit(5)));
                } else if *prg >= 4 {
                    *chr = *chr & 0xC | value & 3;
                }
                banks.set_chr(ppu, 0, 8, *chr as i32);
            }
            46 => {
                self.registers[(address >= 0x8000) as usize] = value;
                let [outer, inner, ..] = self.registers.map(i32::from);
                banks.set_prg(0x8000, 32, (outer & 0xF) << 1 | inner & 1);
                banks.set_chr(ppu, 0, 8, (outer & 0xF0) >> 1 | inner >> 4 & 7);
            }
            51 => {
                if address < 0x8000 {
                    self.registers[0] = value & 2;
                    ppu.set_mirroring(horizontal_if(v & 0x10 != 0));
                } else {
                    self.registers[1] = value & 0x1F;
                }
                self.select_51(banks);
            }
            53 => {
                // The menu cannot be left twice.
                if address >= 0x8000 {
                    self.registers[1] = value & 7;
                } else if self.registers[0] & 0x10 == 0 {
                    self.registers[0] = value;
                    ppu.set_mirroring(horizontal_if(v & 0x20 != 0));
                }
                let [game, bank, ..] = self.registers.map(i32::from);
                if game & 0x10 != 0 {
                    // After the 32 KB of the menu
                    let first = 2 + ((game & 0xF) << 3);
                    set_pair(banks, first + bank, first + 7);
                }
            }
            57 => {
                self.registers[(a >> 11 & 1) as usize] = value;
                let [first, second, ..] = self.registers.map(i32::from);
                set_16_or_32(banks, second >> 5 & 7, second & 0x10 == 0);
                banks.set_chr(ppu, 0, 8, (first & 0x40) >> 3 | (first | second) & 7);
                ppu.set_mirroring(horizontal_if(second & 8 != 0));
            }
            58 => {
                set_16_or_32(banks, a & 7, bit(6));
                banks.set_chr(ppu, 0, 8, a >> 3 & 7);
                ppu.set_mirroring(horizontal_if(bit(7)));
            }
            59 => {
                set_16_or_32(banks, a >> 4 & 7, bit(7));
                banks.set_chr(ppu, 0, 8, a & 7);
                ppu.set_mirroring(horizontal_if(bit(3)));
            }
            61 => {
                set_16_or_32(banks, (a & 0xF) << 1 | a >> 5 & 1, bit(4));
                ppu.set_mirroring(horizontal_if(bit(7)));
            }
            62 => {
                set_16_or_32(banks, a >> 8 & 0x3F | a & 0x40, bit(5));
                banks.set_chr(ppu, 0, 8, (a & 0x1F) << 2 | v & 3);
                ppu.set_mirroring(horizontal_if(bit(7)));
            }
            99 => {
                let bank = v >> 2 & 1;
                banks.set_chr(ppu, 0, 8, bank);
                // Gumshoe has another 8 KB of program after the others.
                if banks.prg_rom.len() > 0x8000 {
                    banks.set_prg(0x8000, 8, bank << 2);
                }
            }
            107 => {
                banks.set_prg(0x8000, 32, v >> 1);
                banks.set_chr(ppu, 0, 8, v);
            }
            133 => {
                banks.set_prg(0x8000, 32, v >> 2 & 1);
                banks.set_chr(ppu, 0, 8, v & 3);
            }
            149 => banks.set_chr(ppu, 0, 8, v >> 7),
            // A chip by Sachen with eight registers of three bits
            150 | 243 => {
                if address & 1 == 0 {
                    self.selected = value & 7;
                    return;
                }
                self.registers[self.selected as usize] = value & 7;
                let r = self.registers.map(i32::from);
                banks.set_prg(0x8000, 32, r[5] & 3);
                let chr = match number {
                    150 => (r[4] & 1) << 2 | r[6] & 3,
                    _ => r[2] & 1 | (r[4] & 1) << 1 | (r[6] & 3) << 2,
                };
                banks.set_chr(ppu, 0, 8, chr);
                ppu.set_mirroring(match r[7] >> 1 & 3 {
                    0 => Mirroring::PerTable([0, 0, 0, 1]),
                    1 => Mirroring::Horizontal,
                    2 => Mirroring::Vertical,
                    _ => Mirroring::SingleScreenLower,
                });
            }
            177 => {
                banks.set_prg(0x8000, 32, v & 0x1F);
                ppu.set_mirroring(horizontal_if(v & 0x20 != 0));
            }
            188 => {
                // The ROM of the unit comes before that of its expansion.
                let is_expansion = v & 0x10 == 0;
                banks.set_prg(0x8000, 16, v & 7 | (is_expansion as i32) << 3);
                if is_expansion && !has_expansion_188(banks) {
                    banks.remove_prg(0x8000, 16);
                }
                ppu.set_mirroring(horizontal_if(v & 0x20 != 0));
            }
            200 => {
                set_16_or_32(banks, a & 7, true);
                banks.set_chr(ppu, 0, 8, a & 7);
                ppu.set_mirroring(horizontal_if(!bit(3)));
            }
            201 => {
                banks.set_prg(0x8000, 32, a & 3);
                banks.set_chr(ppu, 0, 8, a & 7);
            }
            202 => {
                let bank = a >> 1 & 7;
                set_pair(banks, bank, bank + (a & 9 == 9) as i32);
                banks.set_chr(ppu, 0, 8, bank);
                ppu.set_mirroring(horizontal_if(bit(0)));
            }
            203 => {
                set_16_or_32(banks, v >> 2, true);
                banks.set_chr(ppu, 0, 8, v & 3);
            }
            204 => {
                let game = a & 6;
                let [first, second] = if game == 6 { [0, 1] } else { [a & 1; 2] };
                set_pair(banks, game + first, game + second);
                banks.set_chr(ppu, 0, 8, game + first);
                ppu.set_mirroring(horizontal_if(bit(4)));
            }
            212 => {
                set_16_or_32(banks, a & 7, !bit(14));
                banks.set_chr(ppu, 0, 8, a & 7);
                ppu.set_mirroring(horizontal_if(bit(3)));
            }
            213 => {
                banks.set_prg(0x8000, 32, a >> 1 & 3);
                banks.set_chr(ppu, 0, 8, a >> 3 & 7);
            }
            225 | 255 => {
                let high = a >> 8 & 0x40;
                set_16_or_32(banks, a >> 6 & 0x3F | high, bit(12));
                banks.set_chr(ppu, 0, 8, a & 0x3F | high);
                ppu.set_mirroring(horizontal_if(bit(13)));
            }
            226 | 233 => {
                self.registers[(a & 1) as usize] = value;
                let [first, second, ..] = self.registers.map(i32::from);
                // The reset button chooses the half on 233.
                let half = match number {
                    226 => (first & 0x80) >> 2,
                    _ => (self.resets as i32 & 1) << 5,
                };
                let bank = first & 0x1F | half | (second & 1) << 6;
                set_16_or_32(banks, bank, first & 0x20 != 0);
                ppu.set_mirroring(horizontal_if(first & 0x40 == 0));
            }
            227 => {
                let bank = a >> 2 & 0x1F | (a & 0x100) >> 3;
                if bit(7) {
                    set_16_or_32(banks, bank, !bit(0));
                } else {
                    let first = if bit(0) { bank & 0x3E } else { bank };
                    let second = if bit(9) { bank | 7 } else { bank & 0x38 };
                    set_pair(banks, first, second);
                }
                ppu.set_mirroring(horizontal_if(bit(1)));
            }
            // Action 52, with three ROMs. The third is the chip 3.
            228 => {
                let chip = (a >> 11 & 3).min(2);
                set_16_or_32(banks, chip << 5 | a >> 6 & 0x1F, bit(5));
                banks.set_chr(ppu, 0, 8, (a & 0xF) << 2 | v & 3);
                ppu.set_mirroring(horizontal_if(bit(13)));
            }
            229 => {
                set_16_or_32(banks, a & 0x1F, a & 0x1E != 0);
                banks.set_chr(ppu, 0, 8, a & 0xFF);
                ppu.set_mirroring(horizontal_if(bit(5)));
            }
            // Contra, and a ROM with many games after it
            230 if self.has_contra() => banks.set_prg(0x8000, 16, v & 7),
            230 => {
                set_16_or_32(banks, 8 + (v & 0x1F), v & 0x20 != 0);
                ppu.set_mirroring(horizontal_if(v & 0x40 == 0));
            }
            // The ROM answers too, and the lines that either pulls down are 0.
            234 => {
                if self.take_234(address, value & banks.read_prg(address)) {
                    self.apply_read(number, banks, ppu);
                }
            }
            235 => {
                let bank = (a & 0x1F) << 1 | a >> 12 & 1;
                let chip = chip_235(banks.prg_rom.len(), a >> 8 & 3);
                set_16_or_32(banks, chip.unwrap_or(0) << 6 | bank, bit(11));
                if chip.is_none() {
                    banks.remove_prg(0x8000, 32);
                }
                ppu.set_mirroring(if bit(10) {
                    Mirroring::SingleScreenLower
                } else {
                    horizontal_if(bit(13))
                });
            }
            231 => {
                let bank = a & 0x1E;
                set_pair(banks, bank, bank | a >> 5 & 1);
                ppu.set_mirroring(horizontal_if(bit(7)));
            }
            240 => {
                banks.set_prg(0x8000, 32, v >> 4);
                banks.set_chr(ppu, 0, 8, v & 0xF);
            }
            242 => {
                banks.set_prg(0x8000, 32, a >> 3 & 0xF);
                ppu.set_mirroring(horizontal_if(bit(1)));
            }
            246 => {
                let window = address & 3;
                if address & 4 == 0 {
                    banks.set_prg(0x8000 + window * 0x2000, 8, v);
                } else {
                    banks.set_chr(ppu, window as usize * 0x800, 2, v);
                }
            }
            _ => unreachable!("mapper {number} is not in NUMBERS"),
        }
    }

    /// What is at $6000, on boards that do not have usual RAM there
    pub fn low(&self, number: u16, address: u16, banks: &Banks) -> Low {
        let [first, second, ..] = self.registers.map(usize::from);
        let bank = match number {
            // Arcade machines have 2 KB.
            99 => return Low::RamAt(address & 0x7FF),
            51 => second << 2 | if first == 0 { 0x2F } else { 0x23 },
            // The microphone, with silence and its two buttons up
            188 => return Low::Bits { value: 3, mask: 7 },
            // The last bank of the game, after the menu
            53 => ((first & 0xF) << 4 | 0xF) + 4,
            _ => return Low::Ram(0),
        };
        Low::Rom(banks.prg_byte(bank, address))
    }

    pub fn press_reset(&mut self, number: u16, banks: &mut Banks, ppu: &mut Ppu) {
        self.resets = self.resets.wrapping_add(1);
        let game = self.resets as i32 & 3;
        match number {
            // Each reset starts the next of four games.
            60 => {
                set_pair(banks, game, game);
                banks.set_chr(ppu, 0, 8, game);
            }
            226 | 233 => {
                self.registers = [0; 8];
                self.write(number, 0x8000, 0, banks, ppu);
            }
            230 if self.has_contra() => {
                set_pair(banks, 0, 7);
                ppu.set_mirroring(Mirroring::Vertical);
            }
            230 => self.write(number, 0x8000, 0, banks, ppu),
            15 | 51 | 53 | 188 | 234 | 235 => {
                self.registers = [0; 8];
                self.power_on(number, banks, ppu);
                self.apply_read(number, banks, ppu);
            }
            _ => {}
        }
    }

    /// The program has read a number that the board takes too. Returns true if the board
    /// has to change its banks.
    pub fn notice_read(&mut self, number: u16, address: u16, value: u8) -> bool {
        number == 234 && self.take_234(address, value)
    }

    pub fn apply_read(&mut self, number: u16, banks: &mut Banks, ppu: &mut Ppu) {
        if number != 234 {
            return;
        }
        let [outer, inner, ..] = self.registers.map(i32::from);
        // There can be two pairs of ROMs.
        let block = outer & 0xF | (outer & 0x20) >> 1;
        // As on NINA-03, a game can choose more, but blocks are twice as large then.
        let (prg, chr) = if outer & 0x40 != 0 {
            (block & !1 | inner & 1, (block & !1) << 2 | inner >> 4 & 7)
        } else {
            (block, block << 2 | inner >> 4 & 3)
        };
        banks.set_prg(0x8000, 32, prg);
        banks.set_chr(ppu, 0, 8, chr);
        ppu.set_mirroring(horizontal_if(outer & 0x80 != 0));
    }

    /// The register for the block can be set only once. Returns true if anything changed.
    fn take_234(&mut self, address: u16, value: u8) -> bool {
        let register = match address {
            0xFF80..=0xFF9F if self.registers[0] & 0x3F == 0 => &mut self.registers[0],
            0xFFE8..=0xFFF7 => &mut self.registers[1],
            _ => return false,
        };
        std::mem::replace(register, value) != value
    }

    /// Every second time, 230 starts with Contra.
    fn has_contra(&self) -> bool {
        self.resets & 1 == 1
    }

    fn select_51(&self, banks: &mut Banks) {
        let [has_large_banks, bank, ..] = self.registers.map(i32::from);
        if has_large_banks != 0 {
            banks.set_prg(0x8000, 32, bank);
        } else {
            set_pair(banks, bank << 1 | bank >> 4, bank << 1 | 7);
        }
    }

    /// A read below $6000
    pub fn read(&self, number: u16, address: u16, open_bus: u8) -> Option<u8> {
        let is_chip = matches!(number, 150 | 243) && address & 0xC101 == 0x4101;
        is_chip.then(|| open_bus & 0xF8 | self.registers[self.selected as usize])
    }

    /// Action 53 (28), which can look like the boards of its games
    fn write_action_53(&mut self, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        match self.selected {
            0 | 1 => self.screen = value >> 4 & 1,
            2 => self.screen = value & 1,
            _ => {}
        }
        self.registers[self.selected as usize] = value;
        let [chr, inner, mode, outer, ..] = self.registers.map(i32::from);
        banks.set_chr(ppu, 0, 8, chr & 3);
        ppu.set_mirroring(match (mode & 3, self.screen) {
            (2, _) => Mirroring::Vertical,
            (3, _) => Mirroring::Horizontal,
            (_, 0) => Mirroring::SingleScreenLower,
            _ => Mirroring::SingleScreenUpper,
        });
        // The lines that the game chooses. The others say which game it is.
        let size = (2 << (mode >> 4 & 3)) - 1;
        let game = outer << 1;
        let bank = |inner: i32| game & !size | inner & size;
        match mode >> 2 & 3 {
            0 | 1 => set_pair(banks, bank(inner << 1), bank(inner << 1 | 1)),
            2 => set_pair(banks, game, bank(inner)),
            _ => set_pair(banks, bank(inner), game | 1),
        }
    }
}
