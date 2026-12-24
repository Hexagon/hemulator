//! Freezer cartridges with a register that sets the lines directly
//!
//! In contrast to the later Action Replays in [`super::freezer`], the button
//! only shows the ROM in the Ultimax map, and the program in it does the rest.
//!
//! # References
//!
//! - Schematics and measurements described in the VICE manual, "Cartridges"

use super::{read_bank, Board, Images, Mapping, BANK_SIZE};
use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// Bit 0 bank, bit 2 off until the next reset or freeze, bit 3 pull EXROM
    /// low
    ActionReplay3,
    /// As above, and bit 1 leave GAME high, bit 4 upper bit of the bank. Also
    /// in the Action Replay 5 with 32 KB.
    ActionReplay4,
    /// Accesses at $DE00 set the lines: address bit 1 is EXROM, and writes pull
    /// GAME low. 128 bytes of RAM at $DF00, and the state of the lines above.
    KcsPower,
    /// Bit 0 leave GAME high, bit 1 pull EXROM low and switch the RAM off, bit
    /// 2, 4 and 5 bank, bit 3 off until the next reset or freeze
    SuperSnapshot5,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlainFreezer {
    kind: Kind,
    #[serde(with = "blob")]
    low: Vec<u8>,
    #[serde(with = "blob")]
    high: Vec<u8>,
    #[serde(with = "blob")]
    ram: Vec<u8>,
    mapping: Mapping,
    bank: usize,
    /// The register listens
    enabled: bool,
    /// The NMI line is held since the freeze
    holding: bool,
}

impl PlainFreezer {
    pub fn new(kind: Kind, images: Images) -> Self {
        let Images { low, mut high } = images;
        if matches!(kind, Kind::ActionReplay3 | Kind::ActionReplay4) {
            // One chip answers in both places.
            high.clone_from(&low);
        }
        let ram = match kind {
            Kind::KcsPower => 0x80,
            Kind::SuperSnapshot5 => BANK_SIZE,
            _ => 0,
        };
        let mut freezer = Self {
            kind,
            low,
            high,
            ram: vec![0; ram],
            mapping: Mapping::OFF,
            bank: 0,
            enabled: true,
            holding: false,
        };
        freezer.reset(0);
        freezer
    }

    pub fn name(&self) -> &'static str {
        match self.kind {
            Kind::ActionReplay3 => "Action Replay 3",
            Kind::ActionReplay4 => "Action Replay 4",
            Kind::KcsPower => "KCS Power",
            Kind::SuperSnapshot5 => "Super Snapshot 5",
        }
    }

    /// RAM is in place of the ROM at $8000
    fn has_low_ram(&self) -> bool {
        self.kind == Kind::SuperSnapshot5 && self.mapping.exrom
    }
}

impl Board for PlainFreezer {
    fn mapping(&self) -> Mapping {
        self.mapping
    }

    fn reset(&mut self, _now: u64) {
        self.enabled = true;
        self.holding = false;
        (self.mapping, self.bank) = match self.kind {
            Kind::ActionReplay3 | Kind::ActionReplay4 => (Mapping::ROM_8K, 1),
            Kind::KcsPower => (Mapping::ROM_16K, 0),
            Kind::SuperSnapshot5 => (Mapping::ULTIMAX, 0),
        };
    }

    #[inline]
    fn low(&self, addr: u16) -> Option<u8> {
        if self.has_low_ram() {
            Some(read_bank(&self.ram, 0, addr))
        } else if self.kind == Kind::SuperSnapshot5 && !self.enabled {
            None
        } else {
            Some(read_bank(&self.low, self.bank, addr))
        }
    }

    #[inline]
    fn high(&self, addr: u16) -> Option<u8> {
        Some(read_bank(&self.high, self.bank, addr))
    }

    fn low_write(&mut self, addr: u16, val: u8, _now: u64) -> bool {
        if self.has_low_ram() {
            self.ram[addr as usize & (BANK_SIZE - 1)] = val;
        }
        false
    }

    fn io_peek(&self, addr: u16) -> Option<u8> {
        let first = addr < 0xDF00;
        // The address lines are the same as at $9E00 or $9F00
        let rom = || Some(read_bank(&self.low, self.bank, addr));
        match self.kind {
            Kind::ActionReplay3 | Kind::ActionReplay4 if !first && self.enabled => rom(),
            Kind::KcsPower if first => rom(),
            Kind::KcsPower if addr & 0x80 == 0 => Some(self.ram[addr as usize & 0x7F]),
            // Nothing drives the lower bits. The program ignores them.
            Kind::KcsPower => {
                Some((self.mapping.exrom as u8) << 7 | (self.mapping.game as u8) << 6)
            }
            Kind::SuperSnapshot5 if first && self.enabled => rom(),
            _ => None,
        }
    }

    fn io_accessed(&mut self, addr: u16, _open_bus: u8, _now: u64) {
        if self.kind == Kind::KcsPower && addr < 0xDF00 {
            self.mapping = Mapping {
                game: true,
                exrom: addr & 2 != 0,
            };
        }
    }

    fn io_write(&mut self, addr: u16, val: u8, _now: u64) {
        let first = addr < 0xDF00;
        match self.kind {
            Kind::KcsPower if first => {
                self.mapping = Mapping {
                    game: false,
                    exrom: addr & 2 != 0,
                };
            }
            Kind::KcsPower if addr & 0x80 == 0 => self.ram[addr as usize & 0x7F] = val,
            Kind::ActionReplay3 | Kind::ActionReplay4 if first && self.enabled => {
                let is_newer = self.kind == Kind::ActionReplay4;
                self.mapping = Mapping {
                    game: !is_newer || val & 2 != 0,
                    exrom: val & 8 == 0,
                };
                self.bank = (val & 1) as usize;
                if is_newer {
                    self.bank |= (val >> 3 & 2) as usize;
                }
                self.enabled = val & 4 == 0;
            }
            Kind::SuperSnapshot5 if first && self.enabled => {
                self.mapping = Mapping {
                    game: val & 1 != 0,
                    exrom: val & 2 == 0,
                };
                self.bank = (val >> 2 & 1 | val >> 3 & 6) as usize;
                self.enabled = val & 8 == 0;
                if val & 1 != 0 {
                    self.holding = false;
                }
            }
            _ => {}
        }
    }

    fn has_freeze_button(&self) -> bool {
        true
    }

    fn freeze(&mut self) {
        self.enabled = true;
        self.mapping = Mapping::ULTIMAX;
        self.bank = 0;
        self.holding = self.kind == Kind::SuperSnapshot5;
    }

    fn nmi_line(&self) -> bool {
        self.holding
    }
}
