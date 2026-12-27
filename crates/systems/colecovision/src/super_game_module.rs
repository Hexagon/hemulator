//! Super Game Module: more RAM and a second sound chip
//!
//! An expansion of 2012 that many newer games need. It does nothing until a program
//! writes to its ports, so it is always connected.
//!
//! | Port | Function |
//! |------|----------|
//! | $50, $51 | Write: register number and value of the AY-3-8910 |
//! | $52 | Read: the register |
//! | $53 | Write: bit 0 puts 24 KB of RAM at $2000-$7FFF |
//! | $7F | Write: bit 1 off puts 8 KB of RAM in place of the BIOS |
//!
//! # References
//!
//! - Opcode Games, "Super Game Module" for programmers
//! - Gearcoleco

use emu_core::apu::{Ay38910, AyVariant};
use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};

const RAM_SIZE: usize = 0x8000;

#[derive(Serialize, Deserialize)]
pub struct SuperGameModule {
    #[serde(with = "blob")]
    ram: Vec<u8>,
    /// RAM at $2000-$7FFF
    has_upper_ram: bool,
    /// RAM in place of the BIOS
    has_lower_ram: bool,
    ay: Ay38910,
    ay_register: u8,
    /// The program has used the sound chip.
    has_sound: bool,
}

impl Default for SuperGameModule {
    fn default() -> Self {
        Self {
            ram: vec![0; RAM_SIZE],
            has_upper_ram: false,
            has_lower_ram: false,
            ay: Ay38910::new(AyVariant::Ay38910, 16),
            ay_register: 0,
            has_sound: false,
        }
    }
}

impl SuperGameModule {
    /// Whether this can come from a save state
    pub fn is_valid(&self) -> bool {
        self.ram.len() == RAM_SIZE
    }

    fn index(&self, addr: u16) -> Option<usize> {
        let is_ram = match addr {
            0x0000..=0x1FFF => self.has_lower_ram,
            0x2000..=0x7FFF => self.has_upper_ram,
            _ => false,
        };
        is_ram.then_some(addr as usize)
    }

    /// Read memory, or `None` where the console's own is
    #[inline]
    pub fn read(&self, addr: u16) -> Option<u8> {
        self.index(addr).map(|index| self.ram[index])
    }

    /// Write to memory. False where the console's own is.
    #[inline]
    pub fn write(&mut self, addr: u16, value: u8) -> bool {
        let index = self.index(addr);
        if let Some(index) = index {
            self.ram[index] = value;
        }
        index.is_some()
    }

    pub fn io_read(&self, port: u8) -> Option<u8> {
        (port == 0x52).then(|| self.ay.read(self.ay_register, [0xFF; 2]))
    }

    /// Write to a port. False if it is not one of the module.
    pub fn io_write(&mut self, port: u8, value: u8) -> bool {
        match port {
            0x50 => self.ay_register = value & 0x0F,
            0x51 => {
                self.has_sound = true;
                self.ay.write(self.ay_register, value);
            }
            0x53 => self.has_upper_ram = value & 0x01 != 0,
            0x7F => self.has_lower_ram = value & 0x02 == 0,
            _ => return false,
        }
        true
    }

    /// Let the sound chip run along with the CPU. Returns the sum of its level over
    /// the cycles.
    #[inline]
    pub fn run_sound(&mut self, cycles: u32) -> f32 {
        if self.has_sound {
            self.ay.run(cycles)
        } else {
            0.0
        }
    }
}
