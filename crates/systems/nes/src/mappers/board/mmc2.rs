//! MMC2 and MMC4 by Nintendo (9 and 10): each half of the pattern memory has two
//! banks, and the tiles $FD and $FE in the picture choose between them

use super::banks::Banks;
use super::mirroring_of;
use crate::ppu::Ppu;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Mmc2 {
    /// For each half, the bank after tile $FD and after tile $FE
    chr: [[u8; 2]; 2],
    after_fe: [bool; 2],
    /// A tile has chosen another bank, which the PPU does not show yet
    changed: bool,
}

impl Mmc2 {
    pub fn power_on(&mut self, number: u16, banks: &mut Banks, ppu: &mut Ppu) {
        self.after_fe = [true; 2];
        if number == 9 {
            banks.set_prg(0xA000, 8, -3);
        }
        banks.set_prg(0xC000, 16, -1);
        self.show(banks, ppu);
    }

    pub fn write(
        &mut self,
        number: u16,
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        match address >> 12 {
            0xA => {
                let size = if number == 9 { 8 } else { 16 };
                banks.set_prg(0x8000, size, value as i32 & 0xF);
            }
            register @ 0xB..=0xE => {
                let register = register as usize - 0xB;
                self.chr[register / 2][register % 2] = value & 0x1F;
                self.show(banks, ppu);
            }
            0xF => ppu.set_mirroring(mirroring_of(value & 1)),
            _ => {}
        }
    }

    /// The byte that the PPU reads from the pattern memory. A tile chooses the
    /// bank of the tiles after it, so its own patterns still come from the old one.
    pub fn chr_read(&mut self, number: u16, address: u16, banks: &Banks) -> u8 {
        let half = (address >> 12 & 1) as usize;
        let bank = self.chr[half][self.after_fe[half] as usize];
        let value = banks.chr_byte(bank as usize * 0x1000 + address as usize % 0x1000);
        self.look_at(number, address);
        value
    }

    fn look_at(&mut self, number: u16, address: u16) {
        let half = (address >> 12 & 1) as usize;
        let after_fe = match address & 0xFF8 {
            0xFD8 => false,
            0xFE8 => true,
            _ => return,
        };
        // The left half of MMC2 looks only at the first line of the tile
        if number == 9 && half == 0 && address & 7 != 0 {
            return;
        }
        self.changed |= self.after_fe[half] != after_fe;
        self.after_fe[half] = after_fe;
    }

    /// Show the banks that tiles have chosen
    pub fn update(&mut self, banks: &mut Banks, ppu: &mut Ppu) {
        if std::mem::take(&mut self.changed) {
            self.show(banks, ppu);
        }
    }

    fn show(&self, banks: &mut Banks, ppu: &mut Ppu) {
        for half in 0..2 {
            let bank = self.chr[half][self.after_fe[half] as usize];
            banks.set_chr(ppu, half * 0x1000, 4, bank as i32);
        }
    }
}
