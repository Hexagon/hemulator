//! Freezer cartridges of the Action Replay family
//!
//! They have 32 or 64 KB of ROM and 8 or 32 KB of RAM. The register at $DE00
//! is almost the same in all of them:
//!
//! ```text
//! bit 0    pull GAME low
//! bit 1    leave EXROM high
//! bit 2    switch the cartridge off until the next reset or freeze
//! bit 3-4  bank
//! bit 5    RAM in place of the ROM at $8000 and in the I/O window
//! bit 6    leave the freeze mode
//! bit 7    bank, third bit (Retro Replay)
//! ```
//!
//! The value $22 is special in every model.
//!
//! # References
//!
//! - Retro Replay manual, chapter "Programmers' reference"
//! - Measurements in the "nordicpower" test programs of the VICE project

use super::{read_bank, Board, Images, Mapping, BANK_SIZE};
use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};

const RAM: u8 = 0x20;
const SPECIAL: u8 = 0x22;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Model {
    /// Action Replay 4.2, 5 and 6
    ActionReplay,
    /// Atomic Power and Nordic Power: $22 maps RAM at $A000
    AtomicPower,
    /// Four RAM banks and a second register
    RetroReplay,
    /// Retro Replay with Nordic Power's mode
    NordicReplay,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Freezer {
    model: Model,
    #[serde(with = "blob")]
    rom: Vec<u8>,
    #[serde(with = "blob")]
    ram: Vec<u8>,
    control: u8,
    /// Retro Replay's second register: bit 1 "allow bank", bit 2 "no
    /// freeze", bit 6 "REU compatible"
    extended: u8,
    extended_written: bool,
    enabled: bool,
    /// Between the freeze and the first write that releases it
    frozen: bool,
    /// The NMI line is held since the freeze
    holding: bool,
}

impl Freezer {
    pub fn new(model: Model, images: Images) -> Self {
        let is_replay = matches!(model, Model::RetroReplay | Model::NordicReplay);
        Self {
            model,
            rom: images.low,
            ram: vec![0; if is_replay { 4 } else { 1 } * BANK_SIZE],
            control: 0,
            extended: 0,
            extended_written: false,
            enabled: true,
            frozen: false,
            holding: false,
        }
    }

    pub fn name(&self) -> &'static str {
        match self.model {
            Model::ActionReplay => "Action Replay",
            Model::AtomicPower => "Atomic/Nordic Power",
            Model::RetroReplay => "Retro Replay",
            Model::NordicReplay => "Nordic Replay",
        }
    }

    fn is_replay(&self) -> bool {
        matches!(self.model, Model::RetroReplay | Model::NordicReplay)
    }

    fn is_special(&self) -> bool {
        let mask = match self.model {
            Model::AtomicPower => 0xE7,
            Model::ActionReplay => 0x23,
            _ => 0x67,
        };
        self.control & mask == SPECIAL
    }

    /// RAM is mapped at $A000 by the special mode
    fn has_high_ram(&self) -> bool {
        matches!(self.model, Model::AtomicPower | Model::NordicReplay) && self.is_special()
    }

    /// RAM is mapped at $8000
    fn has_low_ram(&self) -> bool {
        self.control & RAM != 0 && !self.has_high_ram()
    }

    fn bank(&self) -> usize {
        let bank = self.control as usize >> 3 & 3;
        if self.is_replay() {
            bank | (self.control as usize >> 5 & 4)
        } else {
            bank
        }
    }

    /// Bank where Retro Replay only allows banking of the RAM on request
    fn restricted_bank(&self) -> usize {
        if self.extended & 0x02 != 0 {
            self.bank()
        } else {
            self.bank() & !3
        }
    }

    /// Whether $DE00 or $DF00 is a window to the last pages of a bank, and
    /// RAM is there
    fn window(&self, addr: u16) -> Option<bool> {
        if !self.enabled {
            return None;
        }
        let ram = self.control & RAM != 0;
        if !self.is_replay() {
            return (addr >= 0xDF00).then_some(ram);
        }
        let first = self.extended & 0x40 != 0;
        if self.frozen || first != (addr < 0xDF00) {
            return None;
        }
        // Without RAM the window needs GAME to be high
        (ram || self.control & 1 == 0).then_some(ram)
    }
}

impl Board for Freezer {
    fn mapping(&self) -> Mapping {
        if self.frozen {
            Mapping::ULTIMAX
        } else if !self.enabled {
            Mapping::OFF
        } else if self.has_high_ram() {
            Mapping::ROM_16K
        } else if self.conflicts_with_ram() {
            // The RAM answers at $8000 without the help of the PLA
            Mapping::ROM_8K
        } else {
            Mapping {
                game: self.control & 1 == 0,
                exrom: self.control & 2 != 0,
            }
        }
    }

    fn reset(&mut self, _now: u64) {
        self.control = 0;
        self.extended = 0;
        self.extended_written = false;
        self.enabled = true;
        self.frozen = false;
        self.holding = false;
    }

    #[inline]
    fn low(&self, addr: u16) -> Option<u8> {
        if self.is_replay() && self.frozen {
            None
        } else if self.has_low_ram() {
            Some(read_bank(&self.ram, self.bank(), addr))
        } else if self.is_replay() && self.control & 3 == 1 {
            None
        } else {
            Some(read_bank(&self.rom, self.bank(), addr))
        }
    }

    #[inline]
    fn high(&self, addr: u16) -> Option<u8> {
        if self.has_high_ram() && !self.frozen {
            return Some(read_bank(&self.ram, self.restricted_bank(), addr));
        }
        let bank = if self.is_replay() && self.control & RAM != 0 {
            self.restricted_bank()
        } else {
            self.bank()
        };
        Some(read_bank(&self.rom, bank, addr))
    }

    fn low_write(&mut self, addr: u16, val: u8, _now: u64) -> bool {
        // Only Retro Replay waits for the ROML line, which the PLA does not
        // use for writes outside of Ultimax mode
        let selected = self.model != Model::RetroReplay || self.mapping() == Mapping::ULTIMAX;
        if self.has_low_ram() && selected {
            let at = write_location(self.ram.len(), self.bank(), addr);
            self.ram[at] = val;
        }
        false
    }

    fn is_seen_by_vic(&self) -> bool {
        self.model != Model::RetroReplay
    }

    fn conflicts_with_ram(&self) -> bool {
        self.model == Model::ActionReplay && self.is_special()
    }

    fn high_write(&mut self, addr: u16, val: u8, _now: u64) -> bool {
        if !self.has_high_ram() || self.frozen {
            return false;
        }
        let at = write_location(self.ram.len(), self.restricted_bank(), addr);
        self.ram[at] = val;
        true
    }

    fn io_peek(&self, addr: u16) -> Option<u8> {
        if self.is_replay() && self.enabled && matches!(addr, 0xDE00 | 0xDE01) {
            return Some(self.control & 0x98 | self.extended & 0x42);
        }
        let ram = self.window(addr)?;
        // The address lines are the same as at $9E00 or $9F00
        Some(if ram {
            let bank = if self.is_replay() {
                self.restricted_bank()
            } else {
                0
            };
            read_bank(&self.ram, bank, addr)
        } else {
            read_bank(&self.rom, self.bank(), addr)
        })
    }

    fn io_accessed(&mut self, addr: u16, open_bus: u8, now: u64) {
        // The register does not look at the read/write line
        if !self.is_replay() && addr < 0xDF00 {
            self.io_write(addr, open_bus, now);
        }
    }

    fn io_write(&mut self, addr: u16, val: u8, _now: u64) {
        if !self.enabled {
            return;
        }
        let is_register = if self.is_replay() {
            addr == 0xDE00
        } else {
            addr < 0xDF00
        };
        if is_register {
            self.control = val;
            if val & 0x40 != 0 {
                self.holding = false;
            }
            if !self.is_replay() || val & 0x40 != 0 {
                self.frozen = false;
            }
            self.enabled = val & 4 == 0;
        } else if self.is_replay() && addr == 0xDE01 {
            if !self.extended_written {
                self.extended = val & 0x46;
                self.extended_written = true;
            }
            self.control = self.control & !0x98 | val & 0x98;
        } else if self.window(addr) == Some(true) {
            let bank = if self.is_replay() {
                self.restricted_bank()
            } else {
                0
            };
            let at = write_location(self.ram.len(), bank, addr);
            self.ram[at] = val;
        }
    }

    fn has_freeze_button(&self) -> bool {
        self.extended & 0x04 == 0
    }

    fn freeze(&mut self) {
        self.enabled = true;
        self.frozen = true;
        self.holding = true;
        self.control = if self.is_replay() { 0 } else { RAM };
    }

    fn nmi_line(&self) -> bool {
        self.holding
    }
}

fn write_location(size: usize, bank: usize, addr: u16) -> usize {
    ((bank * BANK_SIZE) | (addr as usize & (BANK_SIZE - 1))) & (size - 1)
}

/// The Final Cartridge III: 64 KB of ROM (256 KB in the "III+") and no RAM
///
/// Its register is the last byte of the I/O area, and can hide itself:
///
/// ```text
/// bit 0-1  bank (bit 0-3 in the "III+")
/// bit 4    EXROM line
/// bit 5    GAME line
/// bit 6    NMI line
/// bit 7    hide the register
/// ```
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FinalCartridge {
    #[serde(with = "blob")]
    low: Vec<u8>,
    #[serde(with = "blob")]
    high: Vec<u8>,
    register: u8,
    frozen: bool,
}

impl FinalCartridge {
    pub fn new(images: Images) -> Self {
        Self {
            low: images.low,
            high: images.high,
            register: 0x40,
            frozen: false,
        }
    }

    fn bank(&self) -> usize {
        self.register as usize & 0x0F
    }
}

impl Board for FinalCartridge {
    fn mapping(&self) -> Mapping {
        if self.frozen {
            return Mapping::ULTIMAX;
        }
        Mapping {
            game: self.register & 0x20 != 0,
            exrom: self.register & 0x10 != 0,
        }
    }

    fn reset(&mut self, _now: u64) {
        self.register = 0x40;
        self.frozen = false;
    }

    fn low(&self, addr: u16) -> Option<u8> {
        Some(read_bank(&self.low, self.bank(), addr))
    }

    fn high(&self, addr: u16) -> Option<u8> {
        Some(read_bank(&self.high, self.bank(), addr))
    }

    fn io_peek(&self, addr: u16) -> Option<u8> {
        self.low(addr)
    }

    fn io_write(&mut self, addr: u16, val: u8, _now: u64) {
        if addr == 0xDFFF && self.register & 0x80 == 0 {
            self.register = val;
            self.frozen = false;
        }
    }

    fn has_freeze_button(&self) -> bool {
        true
    }

    fn freeze(&mut self) {
        self.register &= 0x3F;
        self.frozen = true;
    }

    fn nmi_line(&self) -> bool {
        self.register & 0x40 == 0
    }
}
