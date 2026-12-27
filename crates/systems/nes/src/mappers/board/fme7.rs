//! Sunsoft FME-7 and 5B (69). The 5B also has the sound chip YM2149 (Gimmick!).

use super::banks::Banks;
use super::{mirroring_of, Low};
use crate::ppu::Ppu;
use emu_core::apu::{Ay38910, AyVariant};

/// CPU cycles per step of the sound counters
const SOUND_DIVIDER: u32 = 16;
/// Volume of a channel at its loudest, 7.5 dB above a pulse wave of the console
const SOUND_LEVEL: f64 = 0.354;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Fme7 {
    command: u8,
    /// What is at $6000: bit 7 turns RAM on, bit 6 chooses RAM instead of ROM
    low_bank: u8,
    irq_on: bool,
    counting: bool,
    counter: u16,
    pub irq: bool,
    /// From when the game first uses it: boards with the FME-7 have none.
    /// Not in states of version 0.0.47 and older.
    #[serde(default)]
    sound: Option<Ay38910>,
    #[serde(default)]
    sound_register: u8,
}

impl Fme7 {
    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xE000, 8, -1);
    }

    pub fn write(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        match address {
            0x8000..=0x9FFF => self.command = value & 0xF,
            0xA000..=0xBFFF => self.set_parameter(value, banks, ppu),
            0xC000..=0xDFFF => self.sound_register = value,
            // The upper bits of the register number turn writing off.
            0xE000.. if self.sound_register < 0x10 => self
                .sound
                .get_or_insert_with(|| Ay38910::new(AyVariant::Ym2149, SOUND_DIVIDER))
                .write(self.sound_register, value),
            _ => {}
        }
    }

    fn set_parameter(&mut self, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        match self.command {
            command @ 0..=7 => banks.set_chr(ppu, command as usize * 0x400, 1, value as i32),
            8 => self.low_bank = value,
            command @ 9..=0xB => {
                let address = 0x8000 + (command as u16 - 9) * 0x2000;
                banks.set_prg(address, 8, value as i32 & 0x3F);
            }
            0xC => ppu.set_mirroring(mirroring_of(value)),
            0xD => {
                self.irq_on = value & 1 != 0;
                self.counting = value & 0x80 != 0;
                self.irq = false;
            }
            0xE => self.counter = self.counter & 0xFF00 | value as u16,
            _ => self.counter = self.counter & 0xFF | (value as u16) << 8,
        }
    }

    /// The mean level during a number of CPU cycles
    pub fn sound(&mut self, cycles: u32) -> f64 {
        let Some(chip) = &mut self.sound else {
            return 0.0;
        };
        chip.run(cycles) as f64 / cycles.max(1) as f64 * SOUND_LEVEL
    }

    pub fn low(&self, address: u16, banks: &Banks) -> Low {
        match self.low_bank >> 6 {
            0 | 2 => Low::Rom(banks.prg_byte(self.low_bank as usize & 0x3F, address)),
            3 => Low::Ram(0),
            _ => Low::Nothing,
        }
    }

    pub fn clock(&mut self, cycles: u32) {
        if self.counting {
            // It goes on below 0, and that is when the interrupt comes
            self.irq |= self.irq_on && cycles > self.counter as u32;
            self.counter = self.counter.wrapping_sub(cycles as u16);
        }
    }
}
