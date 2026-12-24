//! The chip 108 by Namco (also 109, 118 and 119, and MIMIC-1 by Tengen), which
//! MMC3 was made from: it selects banks, and nothing else.
//!
//! Boards differ in what they do with the upper bits of the pattern banks: 206
//! uses them all for banks, 76 has larger banks, 88 and 154 give the sprites and
//! the background a half each of the pattern ROM, and 95 connects the nametables
//! with one of them.

use super::banks::Banks;
use crate::cartridge::Mirroring;
use crate::ppu::Ppu;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Namco108 {
    selected: u8,
    registers: [u8; 8],
}

impl Namco108 {
    pub fn power_on(&mut self, board: (u16, u8), banks: &mut Banks, ppu: &mut Ppu) {
        self.registers = [0, 2, 4, 5, 6, 7, 0, 1];
        banks.set_prg(0xC000, 16, -1);
        if board.0 == 154 {
            ppu.set_mirroring(Mirroring::SingleScreenLower);
        }
        self.apply(board, banks, ppu);
    }

    pub fn write(
        &mut self,
        board: (u16, u8),
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        if board.0 == 154 {
            ppu.set_mirroring(if value & 0x40 != 0 {
                Mirroring::SingleScreenUpper
            } else {
                Mirroring::SingleScreenLower
            });
        }
        match address & 0xE001 {
            0x8000 => self.selected = value & 7,
            0x8001 => {
                self.registers[self.selected as usize] = value & 0x3F;
                self.apply(board, banks, ppu);
            }
            _ => {}
        }
    }

    fn apply(&self, (number, submapper): (u16, u8), banks: &mut Banks, ppu: &mut Ppu) {
        let r = self.registers.map(i32::from);
        // Submapper 1 is the boards that have 32 KB of program, not switched
        if (number, submapper) != (206, 1) {
            banks.set_prg(0x8000, 8, r[6] & 0xF);
            banks.set_prg(0xA000, 8, r[7] & 0xF);
        }
        if number == 76 {
            for (window, &bank) in r[2..6].iter().enumerate() {
                banks.set_chr(ppu, window * 0x800, 2, bank);
            }
            return;
        }
        let (bank_bits, upper_half) = match number {
            95 => (0x1F, 0),
            88 | 154 => (0x3F, 0x40),
            _ => (0x3F, 0),
        };
        for (window, &bank) in r[..2].iter().enumerate() {
            banks.set_chr(ppu, window * 0x800, 2, (bank & bank_bits) >> 1);
        }
        for (window, &bank) in r[2..6].iter().enumerate() {
            banks.set_chr(
                ppu,
                0x1000 + window * 0x400,
                1,
                bank & bank_bits | upper_half,
            );
        }
        if number == 95 {
            let table = |register: usize| (self.registers[register] >> 5) & 1;
            ppu.set_mirroring(Mirroring::PerTable([
                table(0),
                table(0),
                table(1),
                table(1),
            ]));
        }
    }
}
