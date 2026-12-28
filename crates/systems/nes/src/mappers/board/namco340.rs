//! Namco 175 and 340 (210): Namco 163 without most of what is in it
//!
//! Sources: the page "INES Mapper 210" of the NESdev wiki, and MAME (BSD-3-Clause),
//! src/devices/bus/nes/namcot.cpp, copyright Fabio Priuli.

use super::banks::Banks;
use super::Low;
use crate::cartridge::Mirroring;
use crate::ppu::Ppu;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Kind {
    /// Has RAM
    Namco175,
    /// Chooses the nametables
    #[default]
    Namco340,
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Namco340 {
    kind: Kind,
    can_write: bool,
}

impl Namco340 {
    /// Without a submapper, a battery tells the two apart: only the 175 has RAM.
    pub fn power_on(&mut self, submapper: u8, has_battery: bool, banks: &mut Banks) {
        self.kind = match submapper {
            1 => Kind::Namco175,
            2 => Kind::Namco340,
            _ if has_battery => Kind::Namco175,
            _ => Kind::Namco340,
        };
        banks.set_prg(0xE000, 8, -1);
    }

    pub fn write(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        let bank = value as i32 & 0x3F;
        match address & 0xF800 {
            0x8000..=0xB800 => {
                let window = (address as usize - 0x8000) >> 11;
                banks.set_chr(ppu, window * 0x400, 1, value as i32);
            }
            0xC000 => self.can_write = value & 1 != 0,
            0xE000 => {
                banks.set_prg(0x8000, 8, bank);
                if self.kind == Kind::Namco340 {
                    ppu.set_mirroring(match value >> 6 {
                        0 => Mirroring::SingleScreenLower,
                        1 => Mirroring::Vertical,
                        2 => Mirroring::SingleScreenUpper,
                        _ => Mirroring::Horizontal,
                    });
                }
            }
            0xE800 => banks.set_prg(0xA000, 8, bank),
            0xF000 => banks.set_prg(0xC000, 8, bank),
            _ => {}
        }
    }

    pub fn low(&self) -> Low {
        match self.kind {
            Kind::Namco340 => Low::Nothing,
            Kind::Namco175 if !self.can_write => Low::ReadOnlyRam(0),
            Kind::Namco175 => Low::Ram(0),
        }
    }
}
