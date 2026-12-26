//! Boards without a mapper chip: one register, made of simple logic chips

use super::banks::Banks;
use crate::cartridge::Mirroring;
use crate::ppu::Ppu;

/// The numbers of the boards in this file
pub const NUMBERS: [u16; 25] = [
    13, 30, 66, 70, 72, 78, 79, 86, 87, 89, 92, 93, 94, 97, 101, 113, 140, 144, 146, 148, 152, 180,
    184, 185, 232,
];

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Latch {
    value: u8,
}

/// The addresses that the register of a board is at
fn is_register(number: u16, address: u16) -> bool {
    match number {
        86 => (0x6000..0x7000).contains(&address),
        87 | 101 | 140 | 184 => (0x6000..0x8000).contains(&address),
        79 | 113 | 146 => address & 0xE100 == 0x4100,
        _ => address >= 0x8000,
    }
}

impl Latch {
    /// Pattern RAM that a board has if it has no pattern ROM
    pub fn chr_ram(number: u16) -> usize {
        match number {
            13 => 0x4000,
            30 => 0x8000,
            _ => 0x2000,
        }
    }

    pub fn power_on(&self, number: u16, banks: &mut Banks, ppu: &mut Ppu) {
        match number {
            97 => {
                banks.set_prg(0x8000, 16, -1);
                banks.set_prg(0xC000, 16, 0);
            }
            13 | 66 | 79 | 86 | 101 | 113 | 140 | 144 | 146 | 148 | 184 => {}
            // The last bank, where the program starts, does not change. On 180
            // and 92 it is the first one.
            92 | 180 => {}
            232 => banks.set_prg(0xC000, 16, 3),
            87 | 185 => {}
            _ => banks.set_prg(0xC000, 16, -1),
        }
        ppu.set_mirroring(match (number, banks.header_mirroring) {
            // The flag means that the board can switch
            (30, Mirroring::FourScreen) | (89 | 152, _) => Mirroring::SingleScreenLower,
            (78, Mirroring::FourScreen) => Mirroring::Horizontal,
            (_, mirroring) => mirroring,
        });
    }

    pub fn write(
        &mut self,
        (number, submapper): (u16, u8),
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        if !is_register(number, address) {
            return;
        }
        // With flash memory, the register has only the upper half
        if banks.flash.is_some() && address < 0xC000 {
            banks.write_flash(address, value);
            return;
        }
        let before = std::mem::replace(&mut self.value, value);
        let v = value as i32;
        let single_screen = |upper: bool| {
            if upper {
                Mirroring::SingleScreenUpper
            } else {
                Mirroring::SingleScreenLower
            }
        };
        match number {
            13 => banks.set_chr(ppu, 0x1000, 4, v & 3),
            30 => {
                banks.set_prg(0x8000, 16, v & 0x1F);
                banks.set_chr(ppu, 0, 8, v >> 5 & 3);
                if banks.header_mirroring == Mirroring::FourScreen {
                    ppu.set_mirroring(single_screen(v & 0x80 != 0));
                }
            }
            66 => {
                banks.set_prg(0x8000, 32, v >> 4 & 3);
                banks.set_chr(ppu, 0, 8, v & 3);
            }
            70 | 152 => {
                let banks_of_board = if number == 70 { 0xF } else { 7 };
                banks.set_prg(0x8000, 16, v >> 4 & banks_of_board);
                banks.set_chr(ppu, 0, 8, v & 0xF);
                if number == 152 {
                    ppu.set_mirroring(single_screen(v & 0x80 != 0));
                }
            }
            // A bank is taken over when its bit goes from 0 to 1
            72 | 92 => {
                let risen = value & !before;
                if risen & 0x80 != 0 {
                    let address = if number == 72 { 0x8000 } else { 0xC000 };
                    banks.set_prg(address, 16, v & 0xF);
                }
                if risen & 0x40 != 0 {
                    banks.set_chr(ppu, 0, 8, v & 0xF);
                }
            }
            78 => {
                banks.set_prg(0x8000, 16, v & 7);
                banks.set_chr(ppu, 0, 8, v >> 4);
                let turns = submapper == 3 || banks.header_mirroring == Mirroring::FourScreen;
                ppu.set_mirroring(match (turns, v & 8 != 0) {
                    (true, true) => Mirroring::Vertical,
                    (true, false) => Mirroring::Horizontal,
                    (false, upper) => single_screen(upper),
                });
            }
            86 => {
                banks.set_prg(0x8000, 32, v >> 4 & 3);
                banks.set_chr(ppu, 0, 8, v & 3 | v >> 4 & 4);
            }
            87 => banks.set_chr(ppu, 0, 8, (v & 1) << 1 | v >> 1 & 1),
            101 => banks.set_chr(ppu, 0, 8, v),
            89 => {
                banks.set_prg(0x8000, 16, v >> 4 & 7);
                banks.set_chr(ppu, 0, 8, v & 7 | v >> 4 & 8);
                ppu.set_mirroring(single_screen(v & 8 != 0));
            }
            93 => banks.set_prg(0x8000, 16, v >> 4 & 7),
            94 => banks.set_prg(0x8000, 16, v >> 2 & 7),
            97 => {
                banks.set_prg(0xC000, 16, v & 0xF);
                ppu.set_mirroring(match v >> 6 {
                    0 => Mirroring::SingleScreenLower,
                    1 => Mirroring::Horizontal,
                    2 => Mirroring::Vertical,
                    _ => Mirroring::SingleScreenUpper,
                });
            }
            113 => {
                banks.set_prg(0x8000, 32, v >> 3 & 7);
                banks.set_chr(ppu, 0, 8, v & 7 | v >> 3 & 8);
                ppu.set_mirroring(if v & 0x80 != 0 {
                    Mirroring::Vertical
                } else {
                    Mirroring::Horizontal
                });
            }
            140 => {
                banks.set_prg(0x8000, 32, v >> 4 & 3);
                banks.set_chr(ppu, 0, 8, v & 0xF);
            }
            144 => {
                banks.set_prg(0x8000, 32, v & 3);
                banks.set_chr(ppu, 0, 8, v >> 4);
            }
            79 | 146 | 148 => {
                banks.set_prg(0x8000, 32, v >> 3 & 1);
                banks.set_chr(ppu, 0, 8, v & 7);
            }
            180 => banks.set_prg(0xC000, 16, v & 0xF),
            184 => {
                banks.set_chr(ppu, 0, 4, v & 7);
                banks.set_chr(ppu, 0x1000, 4, v >> 4 & 3 | 4);
            }
            // The pattern ROM answers only to the right value: a copy
            // protection
            185 => {
                let right = match submapper {
                    4..=7 => value & 3 == submapper & 3,
                    // It is not known which one, but these are used for wrong
                    _ => value & 0xF != 0 && value != 0x13,
                };
                banks.set_chr_on(ppu, right);
            }
            232 => {
                // Four games of 64 KB
                let selected = banks.prg_bank(0x8000) as i32 / 2;
                let (game, bank) = if address < 0xC000 {
                    let game = match submapper {
                        // The Aladdin Deck Enhancer has the lines swapped
                        1 => v >> 4 & 1 | v >> 2 & 2,
                        _ => v >> 3 & 3,
                    };
                    (game, selected & 3)
                } else {
                    (selected >> 2, v & 3)
                };
                banks.set_prg(0x8000, 16, game << 2 | bank);
                banks.set_prg(0xC000, 16, game << 2 | 3);
            }
            _ => unreachable!("mapper {number} is not in NUMBERS"),
        }
    }
}
