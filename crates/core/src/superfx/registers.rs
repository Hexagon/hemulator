//! GSU register file and control registers.
//!
//! Bit layouts follow fullsnes ("SNES Cart GSU-n I/O Map") and the ares GSU
//! core (ISC licence), which this implementation is modelled on.

use serde::{Deserialize, Serialize};

/// SFR (status/flag register, $3030-$3031) bit masks.
pub mod sfr {
    pub const Z: u16 = 1 << 1;
    pub const CY: u16 = 1 << 2;
    pub const S: u16 = 1 << 3;
    pub const OV: u16 = 1 << 4;
    pub const G: u16 = 1 << 5;
    pub const R: u16 = 1 << 6;
    pub const ALT1: u16 = 1 << 8;
    pub const ALT2: u16 = 1 << 9;
    pub const IL: u16 = 1 << 10;
    pub const IH: u16 = 1 << 11;
    pub const B: u16 = 1 << 12;
    pub const IRQ: u16 = 1 << 15;
    /// Bits that exist in hardware (the others read back as 0).
    pub const MASK: u16 = 0x9F7E;
}

/// SCMR (screen mode register, $303A).
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize)]
pub struct Scmr {
    /// Screen height mode (HT1:HT0): 0=128, 1=160, 2=192, 3=OBJ mode.
    pub ht: u8,
    /// GSU owns the game pak ROM bus.
    pub ron: bool,
    /// GSU owns the game pak RAM bus.
    pub ran: bool,
    /// Colour depth: 0=2bpp, 1=4bpp, 2=invalid(4bpp), 3=8bpp.
    pub md: u8,
}

impl Scmr {
    pub fn to_byte(self) -> u8 {
        ((self.ht >> 1) << 5)
            | ((self.ron as u8) << 4)
            | ((self.ran as u8) << 3)
            | ((self.ht & 1) << 2)
            | self.md
    }

    pub fn from_byte(data: u8) -> Self {
        Self {
            ht: (((data & 0x20) != 0) as u8) << 1 | ((data & 0x04) != 0) as u8,
            ron: data & 0x10 != 0,
            ran: data & 0x08 != 0,
            md: data & 0x03,
        }
    }

    /// Bits per pixel for the current colour depth.
    pub fn bpp(self) -> u32 {
        // md: 0 -> 2, 1 -> 4, 2 -> 4, 3 -> 8
        2 << (self.md - (self.md >> 1))
    }
}

/// POR (plot option register, set by CMODE).
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize)]
pub struct Por {
    pub obj: bool,
    pub freeze_high: bool,
    pub high_nibble: bool,
    pub dither: bool,
    pub transparent: bool,
}

impl Por {
    pub fn to_byte(self) -> u8 {
        ((self.obj as u8) << 4)
            | ((self.freeze_high as u8) << 3)
            | ((self.high_nibble as u8) << 2)
            | ((self.dither as u8) << 1)
            | (self.transparent as u8)
    }

    pub fn from_byte(data: u8) -> Self {
        Self {
            obj: data & 0x10 != 0,
            freeze_high: data & 0x08 != 0,
            high_nibble: data & 0x04 != 0,
            dither: data & 0x02 != 0,
            transparent: data & 0x01 != 0,
        }
    }
}

/// CFGR (config register, $3037).
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize)]
pub struct Cfgr {
    /// IRQ mask: when set, STOP does not raise an IRQ on the SNES CPU.
    pub irq: bool,
    /// MS0: high-speed multiplier.
    pub ms0: bool,
}

impl Cfgr {
    pub fn to_byte(self) -> u8 {
        ((self.irq as u8) << 7) | ((self.ms0 as u8) << 5)
    }

    pub fn from_byte(data: u8) -> Self {
        Self {
            irq: data & 0x80 != 0,
            ms0: data & 0x20 != 0,
        }
    }
}

/// Complete GSU register state.
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Registers {
    /// One-byte instruction prefetch (the opcode executed next).
    pub pipeline: u8,
    /// Last RAM address used by a load/store (for SBK).
    pub ramaddr: u16,
    /// General purpose registers R0-R15 (R15 = program counter).
    pub r: [u16; 16],
    /// Set when an instruction wrote R14 (starts a ROM buffer fetch).
    pub r14_modified: bool,
    /// Set when an instruction wrote R15 (suppresses the PC increment).
    pub r15_modified: bool,
    pub sfr: u16,
    /// Program bank register.
    pub pbr: u8,
    /// Game pak ROM bank register.
    pub rombr: u8,
    /// Game pak RAM bank register.
    pub rambr: u8,
    /// Cache base register.
    pub cbr: u16,
    /// Screen base register (1 KB units).
    pub scbr: u8,
    pub scmr: Scmr,
    /// Colour register.
    pub colr: u8,
    pub por: Por,
    /// Backup RAM write enable.
    pub bramr: bool,
    /// Version code register.
    pub vcr: u8,
    pub cfgr: Cfgr,
    /// Clock select: false = 10.7 MHz, true = 21.4 MHz.
    pub clsr: bool,
    /// Clocks until the ROM buffer (romdr) is valid.
    pub romcl: u32,
    /// ROM buffer data.
    pub romdr: u8,
    /// Clocks until the pending RAM buffer write completes.
    pub ramcl: u32,
    /// RAM buffer address.
    pub ramar: u16,
    /// RAM buffer data.
    pub ramdr: u8,
    /// Source register index (FROM / WITH).
    pub sreg: usize,
    /// Destination register index (TO / WITH).
    pub dreg: usize,
}

impl Registers {
    #[inline]
    pub fn flag(&self, mask: u16) -> bool {
        self.sfr & mask != 0
    }

    #[inline]
    pub fn set_flag(&mut self, mask: u16, value: bool) {
        if value {
            self.sfr |= mask;
        } else {
            self.sfr &= !mask;
        }
    }

    /// Write a general purpose register from an instruction.
    #[inline]
    pub fn set_r(&mut self, n: usize, value: u16) {
        self.r[n] = value;
        if n == 14 {
            self.r14_modified = true;
        } else if n == 15 {
            self.r15_modified = true;
        }
    }

    #[inline]
    pub fn sr(&self) -> u16 {
        self.r[self.sreg]
    }

    #[inline]
    pub fn dr(&self) -> u16 {
        self.r[self.dreg]
    }

    #[inline]
    pub fn set_dr(&mut self, value: u16) {
        self.set_r(self.dreg, value);
    }

    /// Set S and Z from a 16-bit result.
    #[inline]
    pub fn set_sz(&mut self, value: u16) {
        self.set_flag(sfr::S, value & 0x8000 != 0);
        self.set_flag(sfr::Z, value == 0);
    }

    /// Clear the prefix state (B, ALT1, ALT2, FROM/TO) after an instruction.
    #[inline]
    pub fn reset_prefix(&mut self) {
        self.sfr &= !(sfr::B | sfr::ALT1 | sfr::ALT2);
        self.sreg = 0;
        self.dreg = 0;
    }

    /// GSU clocks per cycle at the current clock speed.
    #[inline]
    pub fn cycle(&self) -> u32 {
        if self.clsr {
            1
        } else {
            2
        }
    }

    /// GSU clocks for a game pak ROM/RAM bus access.
    #[inline]
    pub fn bus_cycle(&self) -> u32 {
        if self.clsr {
            5
        } else {
            6
        }
    }
}

/// One of the two 8-pixel plot caches.
#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize)]
pub struct PixelCache {
    /// (y << 5) + (x >> 3) of the cached 8-pixel row.
    pub offset: u16,
    /// Bit n set = pixel n holds a pending plot.
    pub bitpend: u8,
    pub data: [u8; 8],
}
