//! Namco 175 and 340 (210): Namco 163 without most of what is in it

use super::banks::Banks;
use super::Low;
use crate::cartridge::Mirroring;
use crate::ppu::Ppu;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Kind {
    /// The header does not say it. What the game writes does.
    #[default]
    Unknown,
    /// Has RAM
    Namco175,
    /// Chooses the nametables
    Namco340,
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Namco340 {
    kind: Kind,
    can_write: bool,
}

impl Namco340 {
    pub fn power_on(&mut self, submapper: u8, banks: &mut Banks) {
        self.kind = match submapper {
            1 => Kind::Namco175,
            2 => Kind::Namco340,
            _ => Kind::Unknown,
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
            0xC000 if self.kind != Kind::Namco340 => {
                self.kind = Kind::Namco175;
                self.can_write = value & 1 != 0;
            }
            0xE000 => {
                banks.set_prg(0x8000, 8, bank);
                if self.kind == Kind::Unknown && value & 0xC0 != 0 {
                    self.kind = Kind::Namco340;
                }
                if self.kind == Kind::Namco340 {
                    ppu.set_mirroring(match value >> 6 {
                        0 => Mirroring::SingleScreenLower,
                        1 => Mirroring::Vertical,
                        2 => Mirroring::Horizontal,
                        _ => Mirroring::SingleScreenUpper,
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
            _ => Low::Ram(0),
        }
    }
}
