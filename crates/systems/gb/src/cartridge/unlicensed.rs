//! Controllers of cartridges that were made without Nintendo
//!
//! Both kinds show a logo of their own when the console is switched on. A counter
//! on the cartridge then puts that of Nintendo in its place, just as the boot ROM
//! compares it. Without a boot ROM there is nothing to compare, so only the banks
//! are here.
//!
//! How they work is known from MAME, src/devices/bus/gameboy/rom.cpp (license:
//! BSD-3-Clause, copyright: Vas Crabb, Wilbert Pol).

use serde::{Deserialize, Serialize};

/// Controller of Rocket Games, on cartridges with one game or two
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rocket {
    /// Bank in the upper half
    bank: u8,
    /// Part of 256 KB with the running game, in both halves
    game: u8,
}

impl Rocket {
    pub fn new() -> Self {
        Self { bank: 1, game: 0 }
    }

    pub fn bank(&self, is_lower: bool) -> usize {
        let bank = if is_lower { 0 } else { self.bank as usize & 15 };
        (self.game as usize) << 4 | bank
    }

    pub fn write(&mut self, address: u16, val: u8) {
        match address {
            0x3F00 => self.bank = val.max(1),
            0x3FC0 => self.game = val,
            _ => {}
        }
    }
}

/// Controller MMC1 or MMC2 of Sachen
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sachen {
    bank: u8,
    /// First bank of the running game
    base: u8,
    /// Bits of the bank that come from `base`
    mask: u8,
}

impl Sachen {
    pub fn new() -> Self {
        Self {
            bank: 1,
            base: 0,
            mask: 0,
        }
    }

    pub fn bank(&self, is_lower: bool) -> usize {
        let own = if is_lower { 0 } else { self.bank & !self.mask };
        (self.base & self.mask | own) as usize
    }

    pub fn write(&mut self, address: u16, val: u8) {
        // The game is chosen while these bits of the bank are set.
        let is_open = self.bank & 0x30 == 0x30;
        match address >> 13 {
            0 if is_open => self.base = val,
            1 => self.bank = val.max(1),
            2 if is_open => self.mask = val,
            _ => {}
        }
    }
}

/// Place in the ROM for an address. Around the header, Sachen has swapped line 0
/// with line 6 and line 1 with line 4.
pub fn swap_lines(address: usize) -> usize {
    if address & 0xFF00 != 0x0100 {
        return address;
    }
    let differs = |a: u32, b: u32| (address >> a ^ address >> b) & 1;
    address ^ (differs(0, 6) * 0x41) ^ (differs(1, 4) * 0x12)
}

/// Whether the logo of Nintendo is where Sachen hides it, with swapped lines and
/// 128 bytes after the usual place
pub fn is_sachen(rom: &[u8]) -> bool {
    const LOGO: [u8; 8] = [0xCE, 0xED, 0x66, 0x66, 0xCC, 0x0D, 0x00, 0x0B];
    (0x184..)
        .zip(LOGO)
        .all(|(n, val)| rom[swap_lines(n)] == val)
}
