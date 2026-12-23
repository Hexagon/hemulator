//! Cartridges with nothing but ROM

use super::{read_bank, Board, Images, Mapping, BANK_SIZE};
use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};

/// Clock cycles until the capacitor of an Epyx FastLoad has charged
const EPYX_CYCLES: u64 = 512;

/// How the bank is selected
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// 8 KB, 16 KB or Ultimax ROM without registers
    Normal,
    SimonsBasic,
    /// Ocean and compatible boards: bank number at $DE00
    Ocean,
    /// Fun Play and Power Play
    FunPlay,
    SuperGames,
    EpyxFastLoad,
    /// C64 Game System, System 3: the address of the access is the bank
    GameSystem,
    WarpSpeed,
    /// Dinamic: like the Game System's, but for reads
    Dinamic,
    /// Zaxxon and Super Zaxxon: reads at $8000 or $9000 select the bank
    Zaxxon,
    /// Magic Desk, Domark, HES Australia
    MagicDesk,
    /// RGCD and Hucky
    Rgcd,
}

impl Kind {
    pub fn from_id(id: u16) -> Option<Self> {
        Some(match id {
            0 => Self::Normal,
            4 => Self::SimonsBasic,
            5 => Self::Ocean,
            7 => Self::FunPlay,
            8 => Self::SuperGames,
            10 => Self::EpyxFastLoad,
            15 => Self::GameSystem,
            16 => Self::WarpSpeed,
            17 => Self::Dinamic,
            18 => Self::Zaxxon,
            19 => Self::MagicDesk,
            57 => Self::Rgcd,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "Standard cartridge",
            Self::SimonsBasic => "Simons' BASIC",
            Self::Ocean => "Ocean",
            Self::FunPlay => "Fun Play",
            Self::SuperGames => "Super Games",
            Self::EpyxFastLoad => "Epyx FastLoad",
            Self::GameSystem => "C64 Game System",
            Self::WarpSpeed => "Warp Speed",
            Self::Dinamic => "Dinamic",
            Self::Zaxxon => "Zaxxon",
            Self::MagicDesk => "Magic Desk",
            Self::Rgcd => "RGCD",
        }
    }
}

/// A ROM cartridge
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Banked {
    kind: Kind,
    /// 8 KB banks for ROML and ROMH, one after the other
    #[serde(with = "blob")]
    low: Vec<u8>,
    #[serde(with = "blob")]
    high: Vec<u8>,
    /// Lines after a reset, and now
    initial: Mapping,
    mapping: Mapping,
    low_bank: usize,
    high_bank: usize,
    /// The registers are switched off until the next reset
    locked: bool,
    /// Epyx FastLoad: cycle in which the ROM disappears
    expires: u64,
}

impl Banked {
    /// `lines` are for boards without registers.
    pub fn new(kind: Kind, images: Images, lines: Mapping) -> Self {
        let Images { mut low, mut high } = images;
        let initial = match kind {
            Kind::Normal => lines,
            Kind::SimonsBasic
            | Kind::EpyxFastLoad
            | Kind::FunPlay
            | Kind::GameSystem
            | Kind::Dinamic
            | Kind::MagicDesk
            | Kind::Rgcd => Mapping::ROM_8K,
            Kind::SuperGames | Kind::WarpSpeed | Kind::Zaxxon => Mapping::ROM_16K,
            // Boards with 512 KB appear at $8000 only, others twice
            Kind::Ocean if low.len() >= 64 * BANK_SIZE => Mapping::ROM_8K,
            Kind::Ocean => {
                // Some banks are marked as ROMH, but there is only one set
                for (bank, rom) in high.chunks(BANK_SIZE).enumerate() {
                    if rom.iter().any(|&b| b != 0xFF) {
                        super::put(&mut low, bank * BANK_SIZE, rom);
                    }
                }
                high.clone_from(&low);
                Mapping::ROM_16K
            }
        };
        Self {
            kind,
            low,
            high,
            initial,
            mapping: initial,
            low_bank: 0,
            high_bank: 0,
            locked: false,
            expires: 0,
        }
    }

    pub fn name(&self) -> &'static str {
        self.kind.name()
    }

    fn select(&mut self, bank: usize) {
        self.low_bank = bank;
        self.high_bank = bank;
    }
}

impl Board for Banked {
    fn mapping(&self) -> Mapping {
        self.mapping
    }

    fn reset(&mut self, now: u64) {
        self.mapping = self.initial;
        self.select(0);
        self.locked = false;
        self.expires = now + EPYX_CYCLES;
    }

    #[inline]
    fn low(&self, addr: u16) -> Option<u8> {
        Some(read_bank(&self.low, self.low_bank, addr))
    }

    #[inline]
    fn high(&self, addr: u16) -> Option<u8> {
        Some(read_bank(&self.high, self.high_bank, addr))
    }

    #[inline]
    fn needs_ticks(&self) -> bool {
        self.kind == Kind::EpyxFastLoad
    }

    fn tick(&mut self, now: u64) {
        if self.kind == Kind::EpyxFastLoad {
            self.mapping = if now < self.expires {
                Mapping::ROM_8K
            } else {
                Mapping::OFF
            };
        }
    }

    #[inline]
    fn low_accessed(&mut self, addr: u16, now: u64) {
        match self.kind {
            Kind::EpyxFastLoad => self.expires = now + EPYX_CYCLES,
            Kind::Zaxxon => self.high_bank = (addr >> 12 & 1) as usize,
            _ => {}
        }
    }

    fn io_peek(&self, addr: u16) -> Option<u8> {
        match self.kind {
            // The last page of the ROM, which switches it on again
            Kind::EpyxFastLoad if addr >= 0xDF00 => self.low(addr),
            Kind::WarpSpeed => self.low(addr),
            _ => None,
        }
    }

    fn io_accessed(&mut self, addr: u16, _open_bus: u8, now: u64) {
        let first = addr < 0xDF00;
        match self.kind {
            Kind::SimonsBasic if first => self.mapping = Mapping::ROM_8K,
            Kind::EpyxFastLoad if first => self.expires = now + EPYX_CYCLES,
            Kind::GameSystem if first => self.select(0),
            Kind::Dinamic if first => self.select(addr as usize & 0x0F),
            _ => {}
        }
    }

    fn io_write(&mut self, addr: u16, val: u8, _now: u64) {
        let first = addr < 0xDF00;
        let val_bank = val as usize;
        match self.kind {
            Kind::SimonsBasic if first => self.mapping = Mapping::ROM_16K,
            Kind::Ocean if first => self.select(val_bank & 0x3F),
            Kind::FunPlay if first => {
                self.select(val_bank >> 3 & 7 | (val_bank & 1) << 3);
                self.mapping = if val & 0xC6 == 0x86 {
                    Mapping::OFF
                } else {
                    Mapping::ROM_8K
                };
            }
            Kind::SuperGames if !first && !self.locked => {
                self.select(val_bank & 3);
                self.mapping = if val & 4 != 0 {
                    Mapping::OFF
                } else {
                    Mapping::ROM_16K
                };
                self.locked = val & 8 != 0;
            }
            Kind::GameSystem if first => self.select(addr as usize & 0x3F),
            Kind::WarpSpeed => {
                self.mapping = if first {
                    Mapping::ROM_16K
                } else {
                    Mapping::OFF
                };
            }
            Kind::MagicDesk if first => {
                self.select(val_bank & 0x7F);
                self.mapping = if val & 0x80 != 0 {
                    Mapping::OFF
                } else {
                    Mapping::ROM_8K
                };
            }
            Kind::Rgcd if first && !self.locked => {
                self.select(val_bank & 7);
                if val & 8 != 0 {
                    self.mapping = Mapping::OFF;
                    self.locked = true;
                }
            }
            _ => {}
        }
    }
}
