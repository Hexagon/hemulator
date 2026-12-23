//! Cartridges in the expansion port, from CRT files
//!
//! A cartridge pulls the GAME and EXROM lines to place its ROM in the memory
//! map (see [`crate::memory`]), and most have registers in the I/O areas
//! $DE00-$DEFF and $DF00-$DFFF that select a bank.
//!
//! # References
//!
//! - "CRT cartridge image format", VICE manual
//! - Expansion port chapter of the Commodore 64 Programmer's Reference Guide

use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};
use thiserror::Error;

const BANK_SIZE: usize = 0x2000;
/// Clock cycles until the capacitor of an Epyx FastLoad has charged
const EPYX_CYCLES: u64 = 512;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CrtError {
    #[error("Not a CRT file")]
    NotCrt,
    #[error("The CRT file is damaged")]
    Damaged,
    #[error("Unsupported cartridge type {0} ({1})")]
    Unsupported(u16, String),
}

/// Hardware on the board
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
    fn from_id(id: u16) -> Option<Self> {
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

/// Levels on the GAME and EXROM lines, `true` is high (inactive)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mapping {
    pub game: bool,
    pub exrom: bool,
}

impl Mapping {
    const OFF: Self = Self {
        game: true,
        exrom: true,
    };
    const ROM_8K: Self = Self {
        game: true,
        exrom: false,
    };
    const ROM_16K: Self = Self {
        game: false,
        exrom: false,
    };
}

/// A cartridge in the expansion port
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cartridge {
    kind: Kind,
    name: String,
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

impl Cartridge {
    /// Read a CRT file.
    pub fn from_crt(data: &[u8]) -> Result<Self, CrtError> {
        if !data.starts_with(b"C64 CARTRIDGE   ") || data.len() < 0x40 {
            return Err(CrtError::NotCrt);
        }
        let word = |at: usize| u16::from_be_bytes([data[at], data[at + 1]]);
        let long = |at: usize| (word(at) as usize) << 16 | word(at + 2) as usize;
        let name = data[0x20..0x40]
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as char)
            .collect::<String>();
        let name = name.trim().to_string();
        let id = word(0x16);
        let kind = Kind::from_id(id).ok_or_else(|| CrtError::Unsupported(id, name.clone()))?;
        // The lines in the header are wrong in many files, and boards with
        // registers set them anyway
        let header = Mapping {
            exrom: data[0x18] != 0,
            game: data[0x19] != 0,
        };

        let (mut low, mut high) = (Vec::new(), Vec::new());
        let mut at = long(0x10);
        while at + 0x10 <= data.len() {
            if &data[at..at + 4] != b"CHIP" {
                return Err(CrtError::Damaged);
            }
            let bank = word(at + 0x0A) as usize;
            let address = word(at + 0x0C);
            let size = word(at + 0x0E) as usize;
            let rom = data
                .get(at + 0x10..at + 0x10 + size)
                .ok_or(CrtError::Damaged)?;
            place(&mut low, &mut high, bank, address, rom)?;
            // Some tools do not count the header
            at += long(at + 4).max(size + 0x10);
        }
        if low.is_empty() && high.is_empty() {
            return Err(CrtError::Damaged);
        }

        let initial = match kind {
            Kind::Normal => header,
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
                if high.is_empty() {
                    high.clone_from(&low);
                } else {
                    // Banks 16 to 31 are marked as ROMH, but there is one set
                    // of banks only
                    for bank in 0..high.len() / BANK_SIZE {
                        let range = bank * BANK_SIZE..(bank + 1) * BANK_SIZE;
                        if high[range.clone()].iter().any(|&b| b != 0xFF) {
                            let rom = high[range].to_vec();
                            put(&mut low, bank * BANK_SIZE, &rom);
                        }
                    }
                    high.clone_from(&low);
                }
                Mapping::ROM_16K
            }
        };
        let mut cartridge = Self {
            kind,
            name,
            low,
            high,
            initial,
            mapping: initial,
            low_bank: 0,
            high_bank: 0,
            locked: false,
            expires: 0,
        };
        cartridge.reset(0);
        Ok(cartridge)
    }

    /// A plain ROM image: 4 or 8 KB at $8000, 16 KB from $8000 on.
    pub fn from_rom(data: &[u8]) -> Result<Self, CrtError> {
        let (mapping, split) = match data.len() {
            0x1000 | 0x2000 => (Mapping::ROM_8K, data.len()),
            0x4000 => (Mapping::ROM_16K, 0x2000),
            _ => return Err(CrtError::NotCrt),
        };
        let (mut low, mut high) = (Vec::new(), Vec::new());
        place(&mut low, &mut high, 0, 0x8000, &data[..split])?;
        if split < data.len() {
            place(&mut low, &mut high, 0, 0xA000, &data[split..])?;
        }
        Ok(Self {
            kind: Kind::Normal,
            name: String::new(),
            low,
            high,
            initial: mapping,
            mapping,
            low_bank: 0,
            high_bank: 0,
            locked: false,
            expires: 0,
        })
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// Title from the file
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Lines that the cartridge drives now
    pub fn mapping(&self) -> Mapping {
        self.mapping
    }

    /// The reset line. `now` is the current clock cycle.
    pub fn reset(&mut self, now: u64) {
        self.mapping = self.initial;
        self.select(0);
        self.locked = false;
        self.expires = now + EPYX_CYCLES;
    }

    fn select(&mut self, bank: usize) {
        self.low_bank = bank;
        self.high_bank = bank;
    }

    /// Byte of the ROM at $8000
    #[inline]
    pub fn low(&self, addr: u16) -> u8 {
        read_bank(&self.low, self.low_bank, addr)
    }

    /// Byte of the ROM at $A000 or $E000
    #[inline]
    pub fn high(&self, addr: u16) -> u8 {
        read_bank(&self.high, self.high_bank, addr)
    }

    /// Whether [`Cartridge::tick`] has something to do
    #[inline]
    pub fn needs_ticks(&self) -> bool {
        self.kind == Kind::EpyxFastLoad
    }

    /// One clock cycle, for boards that keep time
    pub fn tick(&mut self, now: u64) {
        if self.kind == Kind::EpyxFastLoad {
            self.mapping = if now < self.expires {
                Mapping::ROM_8K
            } else {
                Mapping::OFF
            };
        }
    }

    /// The CPU reads the ROM at $8000, which some boards notice.
    #[inline]
    pub fn low_accessed(&mut self, addr: u16, now: u64) {
        match self.kind {
            Kind::EpyxFastLoad => self.expires = now + EPYX_CYCLES,
            Kind::Zaxxon => self.high_bank = (addr >> 12 & 1) as usize,
            _ => {}
        }
    }

    /// Value at $DE00-$DFFF, if the cartridge answers
    pub fn io_peek(&self, addr: u16) -> Option<u8> {
        match self.kind {
            // The last page of the ROM, which switches it on again
            Kind::EpyxFastLoad if addr >= 0xDF00 => Some(self.low(addr)),
            Kind::WarpSpeed => Some(self.low(addr)),
            _ => None,
        }
    }

    /// Side effects of a read at $DE00-$DFFF
    pub fn io_accessed(&mut self, addr: u16, now: u64) {
        let first = addr < 0xDF00;
        match self.kind {
            Kind::SimonsBasic if first => self.mapping = Mapping::ROM_8K,
            Kind::EpyxFastLoad if first => self.expires = now + EPYX_CYCLES,
            Kind::GameSystem if first => self.select(0),
            Kind::Dinamic if first => self.select(addr as usize & 0x0F),
            _ => {}
        }
    }

    pub fn io_write(&mut self, addr: u16, val: u8) {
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

/// Banks repeat if there are fewer than the register can select.
#[inline]
fn read_bank(rom: &[u8], bank: usize, addr: u16) -> u8 {
    if rom.is_empty() {
        return 0xFF;
    }
    let banks = rom.len() / BANK_SIZE;
    let bank = if bank < banks { bank } else { bank % banks };
    rom[bank * BANK_SIZE | addr as usize & (BANK_SIZE - 1)]
}

fn put(target: &mut Vec<u8>, at: usize, data: &[u8]) {
    let end = (at + data.len()).next_multiple_of(BANK_SIZE);
    if target.len() < end {
        target.resize(end, 0xFF);
    }
    target[at..at + data.len()].copy_from_slice(data);
}

/// Put a chip of a CRT file into the banks.
fn place(
    low: &mut Vec<u8>,
    high: &mut Vec<u8>,
    bank: usize,
    address: u16,
    rom: &[u8],
) -> Result<(), CrtError> {
    if rom.is_empty() || rom.len() > 0x4000 || bank >= 0x100 {
        return Err(CrtError::Damaged);
    }
    let offset = address as usize & (BANK_SIZE - 1);
    if offset + rom.len() > 0x4000 {
        return Err(CrtError::Damaged);
    }
    let base = bank * BANK_SIZE;
    match address {
        0x8000..=0x9FFF => {
            let split = rom.len().min(BANK_SIZE - offset);
            put(low, base + offset, &rom[..split]);
            if rom.len() == 0x1000 && offset == 0 {
                // Half a bank appears twice
                put(low, base + 0x1000, rom);
            }
            if split < rom.len() {
                put(high, base, &rom[split..]);
            }
        }
        0xA000..=0xBFFF | 0xE000..=0xFFFF => {
            let split = rom.len().min(BANK_SIZE - offset);
            put(high, base + offset, &rom[..split]);
        }
        _ => return Err(CrtError::Damaged),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crt(id: u16, exrom: u8, game: u8, chips: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
        let mut file = b"C64 CARTRIDGE   \0\0\0\x40\x01\x00".to_vec();
        file.extend(id.to_be_bytes());
        file.extend([exrom, game]);
        file.resize(0x20, 0);
        file.extend(b"TEST");
        file.resize(0x40, 0);
        for (bank, address, rom) in chips {
            file.extend(b"CHIP");
            file.extend((rom.len() as u32 + 0x10).to_be_bytes());
            file.extend([0, 0]);
            file.extend(bank.to_be_bytes());
            file.extend(address.to_be_bytes());
            file.extend((rom.len() as u16).to_be_bytes());
            file.extend(rom);
        }
        file
    }

    #[test]
    fn standard_16k() {
        let mut rom = vec![1; 0x2000];
        rom.extend(vec![2; 0x2000]);
        let cartridge = Cartridge::from_crt(&crt(0, 0, 0, &[(0, 0x8000, rom.clone())])).unwrap();
        assert_eq!(cartridge.mapping(), Mapping::ROM_16K);
        assert_eq!((cartridge.low(0x8000), cartridge.high(0xBFFF)), (1, 2));
        assert_eq!(cartridge.name(), "TEST");
        let plain = Cartridge::from_rom(&rom).unwrap();
        assert_eq!((plain.low(0x9000), plain.high(0xA000)), (1, 2));
    }

    #[test]
    fn banks() {
        let chips: Vec<_> = (0..16u16)
            .map(|b| (b, 0x8000, vec![b as u8; 0x2000]))
            .collect();
        let mut ocean = Cartridge::from_crt(&crt(5, 0, 0, &chips)).unwrap();
        ocean.io_write(0xDE00, 0x80 | 11);
        assert_eq!((ocean.low(0x8000), ocean.high(0xA000)), (11, 11));

        let mut desk = Cartridge::from_crt(&crt(19, 0, 1, &chips)).unwrap();
        desk.io_write(0xDE00, 3);
        assert_eq!((desk.low(0x8000), desk.mapping()), (3, Mapping::ROM_8K));
        desk.io_write(0xDE00, 0x80);
        assert_eq!(desk.mapping(), Mapping::OFF);

        let mut console = Cartridge::from_crt(&crt(15, 0, 1, &chips)).unwrap();
        console.io_write(0xDE07, 0);
        assert_eq!(console.low(0x8000), 7);
        console.reset(0);
        assert_eq!(console.low(0x8000), 0);
    }

    #[test]
    fn epyx_disappears() {
        let file = crt(10, 0, 1, &[(0, 0x8000, vec![5; 0x2000])]);
        let mut epyx = Cartridge::from_crt(&file).unwrap();
        epyx.tick(EPYX_CYCLES);
        assert_eq!(epyx.mapping(), Mapping::OFF);
        epyx.io_accessed(0xDE00, 1000);
        epyx.tick(1001);
        assert_eq!(epyx.mapping(), Mapping::ROM_8K);
        assert_eq!(epyx.io_peek(0xDF10), Some(5));
    }

    #[test]
    fn damaged_files() {
        assert_eq!(Cartridge::from_crt(b"nothing").unwrap_err(), CrtError::NotCrt);
        let mut file = crt(0, 0, 1, &[(0, 0x8000, vec![0; 0x2000])]);
        file.truncate(0x1000);
        assert_eq!(Cartridge::from_crt(&file).unwrap_err(), CrtError::Damaged);
        let file = crt(99, 0, 1, &[]);
        assert!(matches!(
            Cartridge::from_crt(&file),
            Err(CrtError::Unsupported(99, _))
        ));
    }
}
