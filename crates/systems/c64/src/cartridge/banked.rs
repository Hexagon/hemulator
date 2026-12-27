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
    Westermann,
    /// Rex Utility
    Rex,
    /// Final Cartridge I and II
    FinalCartridge,
    /// COMAL 80, the black cartridge from Commodore
    Comal,
    /// COMAL 80, the grey cartridge of the American users' group
    ComalGrey,
    StructuredBasic,
    Ross,
    /// EPROM boards of Dela
    DelaEp7x8,
    DelaEp256,
    MikroAssembler,
    Prophet64,
    Mach5,
    EasyCalc,
    BlackBox8,
    BlackBox3,
    BlackBox4,
    /// H.E.R.O. from Argentina
    Drean,
    TurtleGraphics,
    BmpDataTurbo,
    MagicDesk16,
    /// EPROM board of Dela with a base EPROM and two of 32 KB
    DelaEp64,
    /// EPROM board of Rex with a base EPROM and eight sockets, see [`socket_banks`]
    RexEp256,
    /// Silverrock: the games of Hugo, and the Kalas Puffs and Guldkorn Expressen
    Silverrock,
}

/// The banks of a chip on boards where chips have different sizes: where the
/// first one is, and how many there are. The board repeats smaller chips.
pub fn socket_banks(id: u16, socket: usize, size: usize) -> Option<(usize, usize)> {
    let banks = size / BANK_SIZE;
    match (id, socket) {
        (24 | 27, 0) => Some((0, 1)),
        (24, socket) => Some((1 + (socket - 1) * banks, banks)),
        (27, socket) => Some((1 + (socket - 1) * 4, 4)),
        _ => None,
    }
}

impl Kind {
    /// Kind for the type in a CRT file, which some boards share
    pub fn from_id(id: u16, revision: u8) -> Option<Self> {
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
            11 => Self::Westermann,
            12 => Self::Rex,
            13 => Self::FinalCartridge,
            21 if revision == 1 => Self::ComalGrey,
            21 => Self::Comal,
            22 => Self::StructuredBasic,
            23 => Self::Ross,
            25 => Self::DelaEp7x8,
            26 => Self::DelaEp256,
            28 => Self::MikroAssembler,
            43 => Self::Prophet64,
            51 => Self::Mach5,
            57 => Self::Rgcd,
            59 => Self::EasyCalc,
            64 => Self::BlackBox8,
            65 => Self::BlackBox3,
            66 => Self::BlackBox4,
            74 => Self::Drean,
            76 => Self::TurtleGraphics,
            83 => Self::BmpDataTurbo,
            85 => Self::MagicDesk16,
            24 => Self::DelaEp64,
            27 => Self::RexEp256,
            55 => Self::Silverrock,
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
            Self::Westermann => "Westermann",
            Self::Rex => "Rex Utility",
            Self::FinalCartridge => "Final Cartridge",
            Self::Comal | Self::ComalGrey => "COMAL 80",
            Self::StructuredBasic => "Structured BASIC",
            Self::Ross => "Ross",
            Self::DelaEp7x8 => "Dela EP7x8",
            Self::DelaEp256 => "Dela EP256",
            Self::MikroAssembler => "Mikro Assembler",
            Self::Prophet64 => "Prophet64",
            Self::Mach5 => "MACH 5",
            Self::EasyCalc => "Easy Calc",
            Self::BlackBox8 => "Black Box V8",
            Self::BlackBox3 => "Black Box V3",
            Self::BlackBox4 => "Black Box V4",
            Self::Drean => "Drean",
            Self::TurtleGraphics => "Turtle Graphics II",
            Self::BmpDataTurbo => "BMP-Data Turbo 2000",
            Self::MagicDesk16 => "Magic Desk 16K",
            Self::DelaEp64 => "Dela EP64",
            Self::RexEp256 => "Rex EP256",
            Self::Silverrock => "Silverrock",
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
            | Kind::Rgcd
            | Kind::Rex
            | Kind::StructuredBasic
            | Kind::DelaEp7x8
            | Kind::DelaEp256
            | Kind::MikroAssembler
            | Kind::Prophet64
            | Kind::Mach5
            | Kind::BlackBox3
            | Kind::Drean
            | Kind::DelaEp64
            | Kind::RexEp256
            | Kind::Silverrock
            | Kind::TurtleGraphics => Mapping::ROM_8K,
            Kind::SuperGames
            | Kind::WarpSpeed
            | Kind::Zaxxon
            | Kind::Westermann
            | Kind::FinalCartridge
            | Kind::Comal
            | Kind::ComalGrey
            | Kind::Ross
            | Kind::EasyCalc
            | Kind::BlackBox8
            | Kind::BlackBox4
            | Kind::BmpDataTurbo
            | Kind::MagicDesk16 => Mapping::ROM_16K,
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
        let mut board = Self {
            kind,
            low,
            high,
            initial,
            mapping: initial,
            low_bank: 0,
            high_bank: 0,
            locked: false,
            expires: 0,
        };
        board.reset(0);
        board
    }

    pub fn name(&self) -> &'static str {
        self.kind.name()
    }

    fn select(&mut self, bank: usize) {
        self.low_bank = bank;
        self.high_bank = bank;
    }

    /// Show or hide the ROM.
    fn enable(&mut self, on: bool) {
        self.mapping = if on { self.initial } else { Mapping::OFF };
    }

    /// Registers that react to reads and writes alike
    fn io_touched(&mut self, addr: u16) {
        let first = addr < 0xDF00;
        match self.kind {
            Kind::FinalCartridge => self.enable(!first),
            Kind::StructuredBasic if first => {
                self.enable(addr & 3 != 3);
                if addr & 3 != 3 {
                    self.select(addr as usize >> 1 & 1);
                }
            }
            Kind::TurtleGraphics if first => self.select(1),
            _ => {}
        }
    }

    /// The register of the Dela EP64, which takes over the data lines at every
    /// access. Only 8 of the 16 bank numbers have a chip.
    fn write_dela_ep64(&mut self, val: u8) {
        self.enable(val & 0x80 == 0);
        self.select(match val >> 4 & 3 | (val & 3) << 2 {
            bank @ 4..=11 => bank as usize - 3,
            _ => 0,
        });
    }
}

impl Board for Banked {
    fn mapping(&self) -> Mapping {
        self.mapping
    }

    fn reset(&mut self, now: u64) {
        self.mapping = self.initial;
        self.select(match self.kind {
            Kind::BlackBox8 => 3,
            _ => 0,
        });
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
            Kind::WarpSpeed | Kind::FinalCartridge | Kind::MikroAssembler | Kind::Mach5 => {
                self.low(addr)
            }
            _ => None,
        }
    }

    fn io_accessed(&mut self, addr: u16, open_bus: u8, now: u64) {
        self.io_touched(addr);
        let first = addr < 0xDF00;
        match self.kind {
            Kind::SimonsBasic if first => self.mapping = Mapping::ROM_8K,
            Kind::EpyxFastLoad if first => self.expires = now + EPYX_CYCLES,
            Kind::GameSystem if first => self.select(0),
            Kind::Dinamic if first => self.select(addr as usize & 0x0F),
            Kind::Westermann if !first => self.mapping = Mapping::ROM_8K,
            Kind::Rex if !first => self.enable(addr & 0xFF >= 0xC0),
            Kind::Ross if first => self.select(1),
            Kind::Ross => self.enable(false),
            Kind::BlackBox4 => self.enable(first),
            Kind::DelaEp64 if first => self.write_dela_ep64(open_bus),
            Kind::RexEp256 if addr == 0xDFC0 => self.enable(false),
            Kind::RexEp256 if addr == 0xDFE0 => self.enable(true),
            _ => {}
        }
    }

    fn io_write(&mut self, addr: u16, val: u8, _now: u64) {
        self.io_touched(addr);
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
            Kind::Comal if first => {
                self.select(val_bank & 7);
                self.enable(val & 0x40 == 0);
            }
            Kind::ComalGrey if first => {
                self.select(val_bank & 3);
                self.mapping = Mapping {
                    game: val & 0x40 != 0,
                    exrom: val & 0x20 != 0,
                };
            }
            // Every bit is the select line of an EPROM, active low
            Kind::DelaEp7x8 if first => {
                self.enable(val != 0xFF);
                if val != 0xFF {
                    self.select((!val).ilog2() as usize);
                }
            }
            // The base EPROM, and four groups of eight banks
            Kind::DelaEp256 if first => {
                self.enable(val & 0x80 == 0);
                self.select((3 - (val_bank >> 4 & 3)) * 8 + (val_bank & 7) + 1);
            }
            Kind::Prophet64 if !first => {
                self.select(val_bank & 0x1F);
                self.enable(val & 0x20 == 0);
            }
            Kind::Mach5 | Kind::BmpDataTurbo => self.enable(first),
            Kind::BlackBox3 => self.enable(!first),
            Kind::EasyCalc if first => self.high_bank = addr as usize & 1,
            Kind::BlackBox8 if !first => {
                self.select(!addr as usize >> 2 & 3);
                self.mapping = Mapping {
                    game: addr & 1 != 0,
                    exrom: addr & 2 != 0,
                };
            }
            Kind::Drean if !first => {
                self.select(val_bank & 3);
                self.enable(val & 0x20 == 0);
            }
            Kind::MagicDesk16 if first => {
                self.select(val_bank & 0x7F);
                self.enable(val & 0x80 == 0);
            }
            Kind::DelaEp64 if first => self.write_dela_ep64(val),
            // Socket and bank in it
            Kind::RexEp256 if addr == 0xDFA0 && val & 0xC8 == 0 => {
                self.select(1 + (val_bank & 7) * 4 + (val_bank >> 4));
            }
            // The first board takes the bank from the data, with its lowest bit
            // in bit 7, and the second one from the address
            Kind::Silverrock if addr == 0xDE00 => {
                self.select(val_bank >> 3 & 0x0E | val_bank >> 7);
            }
            Kind::Silverrock if first => self.select(addr as usize & 0x0F),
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
