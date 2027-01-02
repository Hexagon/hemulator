//! Atari 7800 cartridges.
//!
//! | Board      | Size         | Layout |
//! |------------|--------------|--------|
//! | Flat       | up to 52 KB  | ends at $FFFF |
//! | SuperGame  | 32 KB and up | 16 KB banks at $8000, selected by a write there; the last bank at $C000 |
//! | Activision | 128 KB       | 16 KB banks at $A000, selected by a write to $FF80-$FF87; the rest fixed |
//! | Absolute   | 64 KB        | two 16 KB banks at $4000, selected by a write to $8000; the rest fixed |
//! | Souper     | up to 512 KB | 16 KB banks at $8000, selected by a write to $8000; the last bank at $C000; 16 KB RAM at $4000 |
//!
//! Flat and SuperGame boards can have more at $4000-$7FFF: RAM, a POKEY or
//! another ROM bank. A POKEY can also be at $0440, $0450 or $0800.
//!
//! The Souper board has registers at $8001-$8007 too, for RAM in banks, other ROM
//! banks for MARIA than for the CPU, and sound. They are not emulated: a game that
//! uses them is stopped.
//!
//! `.a78` images have a 128-byte header that names the board and the TV
//! standard. Raw images are judged by their size; a raw SuperGame image that
//! writes to $4000-$7FFF gets 16 KB of RAM there from that write on (Epyx's
//! games need it). Raw images are NTSC unless known to be European
//! ([`Cartridge::new_european`]).

use crate::controller::ControllerKind;
use crate::maria::Standard;
use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};
use thiserror::Error;

const KB: usize = 1024;
const BANK: usize = 16 * KB;
const HEADER_SIZE: usize = 128;
const MAX_FLAT: usize = 52 * KB;

#[derive(Debug, Error)]
pub enum CartridgeError {
    #[error("Invalid ROM size: {0} bytes")]
    InvalidSize(usize),
    #[error("Unsupported cartridge board: {0}")]
    UnsupportedBoard(&'static str),
    #[error("The game uses functions of the Souper board that are not emulated")]
    UnsupportedSouper,
}

/// How the ROM is mapped
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Board {
    Flat,
    SuperGame,
    Activision,
    Absolute,
    Souper,
}

/// What a flat or SuperGame board has at $4000-$7FFF
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Lower {
    /// The ROM if it reaches down there, or else nothing
    Rom,
    /// 16 KB RAM
    Ram,
    /// RAM without address line 8
    MirrorRam,
    /// Two 16 KB banks of RAM, selected by bit 5 of the bank number
    BankedRam,
    /// A fixed ROM bank
    Bank(usize),
}

/// Bits of the cartridge type in the header
mod flag {
    pub const POKEY_4000: u16 = 1 << 0;
    pub const SUPERGAME: u16 = 1 << 1;
    pub const RAM_4000: u16 = 1 << 2;
    pub const ROM_4000: u16 = 1 << 3;
    pub const BANK_6_4000: u16 = 1 << 4;
    pub const BANKED_RAM: u16 = 1 << 5;
    pub const POKEY_0450: u16 = 1 << 6;
    pub const MIRROR_RAM: u16 = 1 << 7;
    pub const ACTIVISION: u16 = 1 << 8;
    pub const ABSOLUTE: u16 = 1 << 9;
    pub const POKEY_0440: u16 = 1 << 10;
    pub const SOUPER: u16 = 1 << 12;
    pub const BANKSETS: u16 = 1 << 13;
    pub const HALT_BANKED_RAM: u16 = 1 << 14;
    pub const POKEY_0800: u16 = 1 << 15;
}

/// Whether an image has the `.a78` header.
pub fn has_header(image: &[u8]) -> bool {
    image.len() > HEADER_SIZE && image[1..].starts_with(b"ATARI7800")
}

/// Whether an image without a header ends as the ROM of a cartridge must, or the console
/// takes it for one of the Atari 2600: with $FF at $FFF8, and at $FFF9 the page where the
/// signed part of the ROM begins (4 to 15) and 3 or 7. The vectors follow.
///
/// Reference: "7800 Software Guide", cartridge signature
pub fn has_signature(rom: &[u8]) -> bool {
    if rom.len() < 16 * KB || !rom.len().is_multiple_of(4 * KB) {
        return false;
    }
    let [.., 0xFF, start, nmi_low, nmi, reset_low, reset, irq_low, irq] = *rom else {
        return false;
    };
    let is_in_rom = |low: u8, high: u8| {
        let address = usize::from(u16::from_le_bytes([low, high]));
        address >= 0x4000 && address + rom.len() >= 0x1_0000
    };
    matches!(start & 0x0F, 3 | 7)
        && start >= 0x40
        && is_in_rom(nmi_low, nmi)
        && is_in_rom(reset_low, reset)
        && is_in_rom(irq_low, irq)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cartridge {
    #[serde(skip)]
    rom: Vec<u8>,
    board: Board,
    lower: Lower,
    pokey: Option<u16>,
    standard: Standard,
    bank: usize,
    ram_bank: usize,
    #[serde(with = "blob")]
    ram: Vec<u8>,
    /// Raw image whose $4000-$7FFF was guessed (a ROM bank nobody reads):
    /// the first write there shows the board has 16 KB of RAM instead, as
    /// Epyx's Summer Games, Winter Games and Impossible Mission do.
    #[serde(default)]
    ram_if_written: bool,
    /// What the header names for both ports
    #[serde(skip)]
    controllers: [ControllerKind; 2],
    /// The game has written to a register that is not emulated
    #[serde(default)]
    uses_unsupported: bool,
}

impl Cartridge {
    /// Create a cartridge from an `.a78` or raw image.
    pub fn new(image: &[u8]) -> Result<Self, CartridgeError> {
        if !has_header(image) {
            let kind = match image.len() {
                len if len <= MAX_FLAT => 0,
                len if len == 64 * KB => flag::ABSOLUTE,
                _ => flag::SUPERGAME,
            };
            let mut cart = Self::build(image, kind, Standard::Ntsc)?;
            let banks = cart.rom.len() / BANK;
            cart.ram_if_written =
                cart.board == Board::SuperGame && cart.lower == Lower::Bank(banks - 2);
            return Ok(cart);
        }
        let (header, rom) = image.split_at(HEADER_SIZE);
        let size = u32::from_be_bytes([header[49], header[50], header[51], header[52]]) as usize;
        // Some headers have no or a wrong size
        let rom = rom.get(..size).filter(|r| !r.is_empty()).unwrap_or(rom);
        let kind = u16::from_be_bytes([header[53], header[54]]);
        let standard = if header[57] & 1 != 0 {
            Standard::Pal
        } else {
            Standard::Ntsc
        };
        let mut cart = Self::build(rom, kind, standard)?;
        cart.controllers = [header[55], header[56]].map(ControllerKind::from_header);
        Ok(cart)
    }

    /// Create a cartridge from an image known to be European. A raw image
    /// has no header to say so and runs as PAL; a header still decides.
    pub fn new_european(image: &[u8]) -> Result<Self, CartridgeError> {
        let mut cart = Self::new(image)?;
        if !has_header(image) {
            cart.standard = Standard::Pal;
        }
        Ok(cart)
    }

    fn build(rom: &[u8], kind: u16, standard: Standard) -> Result<Self, CartridgeError> {
        let has = |bit: u16| kind & bit != 0;
        for (bit, name) in [
            (flag::BANKSETS, "Banksets"),
            (flag::HALT_BANKED_RAM, "HALT banked RAM"),
        ] {
            // TODO: these boards of recent homebrew, and the YM2151 (see TODO.md)
            if has(bit) {
                return Err(CartridgeError::UnsupportedBoard(name));
            }
        }

        // Some headers have only a flag for what is at $4000
        const SUPERGAME: u16 =
            flag::SUPERGAME | flag::ROM_4000 | flag::BANK_6_4000 | flag::BANKED_RAM;
        let board = if has(flag::SOUPER) {
            Board::Souper
        } else if has(flag::ACTIVISION) {
            Board::Activision
        } else if has(flag::ABSOLUTE) {
            Board::Absolute
        } else if has(SUPERGAME) && rom.len() > 48 * KB || rom.len() > MAX_FLAT {
            Board::SuperGame
        } else {
            Board::Flat
        };
        let size_ok = match board {
            Board::Flat => rom.len() >= KB && rom.len() <= MAX_FLAT && rom.len().is_multiple_of(KB),
            Board::SuperGame => rom.len().is_multiple_of(BANK) && rom.len() <= 256 * BANK,
            Board::Souper => {
                rom.len().is_multiple_of(BANK) && (1..=32).contains(&(rom.len() / BANK))
            }
            Board::Activision => rom.len() == 128 * KB,
            Board::Absolute => rom.len() == 64 * KB,
        };
        if !size_ok {
            return Err(CartridgeError::InvalidSize(rom.len()));
        }

        let banks = rom.len() / BANK;
        let supergame = board == Board::SuperGame;
        let lower = if matches!(board, Board::Activision | Board::Absolute) {
            Lower::Rom
        } else if board == Board::Souper {
            Lower::Ram
        } else if has(flag::BANKED_RAM) {
            Lower::BankedRam
        } else if has(flag::RAM_4000) {
            Lower::Ram
        } else if has(flag::MIRROR_RAM) {
            Lower::MirrorRam
        } else if supergame && banks & 1 != 0 {
            // One bank more than can be selected
            Lower::Bank(0)
        } else if supergame {
            // Games without anything there do not mind
            Lower::Bank(banks - 2)
        } else {
            Lower::Rom
        };
        let pokey = [
            (flag::POKEY_4000, 0x4000),
            (flag::POKEY_0450, 0x0450),
            (flag::POKEY_0440, 0x0440),
            (flag::POKEY_0800, 0x0800),
        ]
        .into_iter()
        .find_map(|(bit, addr)| has(bit).then_some(addr));
        let ram = match lower {
            Lower::Ram | Lower::MirrorRam => BANK,
            Lower::BankedRam => 2 * BANK,
            _ => 0,
        };
        Ok(Self {
            rom: rom.to_vec(),
            board,
            lower,
            pokey,
            standard,
            bank: 0,
            ram_bank: 0,
            ram: vec![0; ram],
            ram_if_written: false,
            controllers: Default::default(),
            uses_unsupported: false,
        })
    }

    /// Fails if the game uses something of the board that is not emulated.
    pub fn check(&self) -> Result<(), CartridgeError> {
        if self.uses_unsupported {
            return Err(CartridgeError::UnsupportedSouper);
        }
        Ok(())
    }

    pub fn reset(&mut self) {
        self.uses_unsupported = false;
        self.bank = 0;
        self.ram_bank = 0;
        self.ram.fill(0);
    }

    /// Take over the ROM of the cartridge that is replaced by a saved state.
    pub fn restore_rom(&mut self, other: &mut Cartridge) {
        self.rom = std::mem::take(&mut other.rom);
        self.controllers = other.controllers;
    }

    /// Whether a saved cartridge can continue with this one's ROM
    pub fn fits(&self, saved: &Cartridge) -> bool {
        // A guessed board may have found its RAM since
        let found_ram = self.ram_if_written && saved.lower == Lower::Ram;
        self.board == saved.board
            && (self.lower == saved.lower || found_ram)
            && self.pokey == saved.pokey
            && (self.ram.len() == saved.ram.len() || found_ram && saved.ram.len() == BANK)
            && saved.bank < self.rom.len().div_ceil(BANK)
            && saved.ram_bank < 2
    }

    pub fn board(&self) -> Board {
        self.board
    }

    pub fn size(&self) -> usize {
        self.rom.len()
    }

    pub fn ram_size(&self) -> usize {
        self.ram.len()
    }

    pub fn bank(&self) -> usize {
        self.bank
    }

    /// Television standard that the header asks for
    pub fn standard(&self) -> Standard {
        self.standard
    }

    /// What the game wants in a port
    pub fn controller(&self, port: usize) -> ControllerKind {
        self.controllers[port]
    }

    /// Address of the POKEY on the board
    pub fn pokey(&self) -> Option<u16> {
        self.pokey
    }

    /// Register of the POKEY at an address
    pub fn pokey_register(&self, addr: u16) -> Option<u8> {
        let base = self.pokey?;
        let size = if base == 0x4000 { 0x4000 } else { 0x10 };
        // RAM and POKEY cannot both be at $4000
        let free = base != 0x4000 || self.ram.is_empty();
        (free && addr & !(size - 1) == base).then_some(addr as u8 & 0x0F)
    }

    fn ram_offset(&self, addr: usize) -> Option<usize> {
        if !(0x4000..0x8000).contains(&addr) {
            return None;
        }
        match self.lower {
            Lower::Ram => Some(addr & 0x3FFF),
            Lower::MirrorRam => Some(addr & 0x3EFF),
            Lower::BankedRam => Some(self.ram_bank * BANK + (addr & 0x3FFF)),
            Lower::Rom | Lower::Bank(_) => None,
        }
    }

    /// Read ($3000 and up); `None` where the cartridge drives nothing.
    pub fn read(&self, addr: u16) -> Option<u8> {
        let a = addr as usize;
        if let Some(offset) = self.ram_offset(a) {
            return Some(self.ram[offset]);
        }
        let in_bank = |bank: usize| bank * BANK + (a & 0x3FFF);
        let offset = match (self.board, a) {
            (Board::Flat, _) => a.checked_sub(0x10000 - self.rom.len())?,
            (_, ..0x4000) => return None,
            (Board::SuperGame, 0x4000..0x8000) => match self.lower {
                Lower::Bank(bank) => in_bank(bank),
                _ => return None,
            },
            (Board::SuperGame | Board::Souper, 0x8000..0xC000) => in_bank(self.bank),
            (Board::SuperGame | Board::Souper, 0xC000..) => in_bank(self.rom.len() / BANK - 1),
            (Board::Souper, _) => return None,
            // Bank 6, both halves of bank 7 at the ends, and the window
            (Board::Activision, 0x4000..0x8000) => in_bank(6),
            (Board::Activision, 0xA000..0xE000) => in_bank(self.bank),
            (Board::Activision, _) => in_bank(7),
            (Board::Absolute, 0x4000..0x8000) => in_bank(self.bank),
            (Board::Absolute, _) => a,
        };
        self.rom.get(offset).copied()
    }

    pub fn write(&mut self, addr: u16, val: u8) {
        let a = addr as usize;
        if self.ram_if_written && (0x4000..0x8000).contains(&a) {
            self.ram_if_written = false;
            self.lower = Lower::Ram;
            self.ram = vec![0; BANK];
        }
        if let Some(offset) = self.ram_offset(a) {
            self.ram[offset] = val;
            return;
        }
        match self.board {
            Board::SuperGame if (0x8000..0xC000).contains(&a) => {
                let banks = self.rom.len() / BANK;
                self.ram_bank = 0;
                let mut bank = val as usize;
                if self.lower == Lower::BankedRam {
                    self.ram_bank = bank >> 5 & 1;
                    bank &= 0x1F;
                }
                self.bank = if self.lower == Lower::Bank(0) {
                    // The bank at $4000 is not counted
                    bank % (banks - 1) + 1
                } else {
                    bank % banks
                };
            }
            Board::Souper if a == 0x8000 => self.bank = val as usize % (self.rom.len() / BANK),
            Board::Souper if (0x8001..0x8008).contains(&a) && val != 0 => {
                self.uses_unsupported = true
            }
            Board::Activision if a >= 0xE000 => self.bank = a & 7,
            Board::Absolute if a == 0x8000 => match val & 3 {
                1 => self.bank = 0,
                2 => self.bank = 1,
                _ => {}
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every 8 KB block is filled with its number
    fn rom(kb: usize) -> Vec<u8> {
        (0..kb * KB).map(|i| (i / (8 * KB)) as u8).collect()
    }

    fn a78(kb: usize, kind: u16) -> Vec<u8> {
        let mut image = vec![0; HEADER_SIZE];
        image[0] = 1;
        image[1..10].copy_from_slice(b"ATARI7800");
        image[49..53].copy_from_slice(&((kb * KB) as u32).to_be_bytes());
        image[53..55].copy_from_slice(&kind.to_be_bytes());
        image.extend(rom(kb));
        image
    }

    fn map(c: &Cartridge) -> Vec<Option<u8>> {
        (2..8).map(|block| c.read(block * 0x2000)).collect()
    }

    fn blocks(list: [u8; 6]) -> Vec<Option<u8>> {
        list.map(|b| (b != 255).then_some(b)).to_vec()
    }

    #[test]
    fn raw_supergame_finds_ram_at_4000_when_written() {
        // Winter Games: a raw 128 KB image that keeps data in RAM at $4000
        let mut c = Cartridge::new(&rom(128)).unwrap();
        assert_eq!(c.ram_size(), 0);
        assert_eq!(c.read(0x4000), Some(12), "bank 6 until written");
        c.write(0x4123, 0xAB);
        assert_eq!(c.ram_size(), BANK);
        assert_eq!(c.read(0x4123), Some(0xAB));
        assert_eq!(c.read(0x4000), Some(0));
        // A saved state from after the switch fits a freshly loaded cartridge
        let fresh = Cartridge::new(&rom(128)).unwrap();
        assert!(fresh.fits(&c));

        // A header says what is there; an odd bank count is real ROM there
        let mut c = Cartridge::new(&a78(128, flag::SUPERGAME | flag::BANK_6_4000)).unwrap();
        c.write(0x4123, 0xAB);
        assert_eq!((c.ram_size(), c.read(0x4123)), (0, Some(12)));
        let mut c = Cartridge::new(&rom(144)).unwrap();
        c.write(0x4123, 0xAB);
        assert_eq!((c.ram_size(), c.read(0x4123)), (0, Some(0)));
    }

    #[test]
    fn flat() {
        const NO: u8 = 255;
        for (kb, expected) in [
            (16, [NO, NO, NO, NO, 0, 1]),
            (32, [NO, NO, 0, 1, 2, 3]),
            (48, [0, 1, 2, 3, 4, 5]),
        ] {
            assert_eq!(map(&Cartridge::new(&a78(kb, 0)).unwrap()), blocks(expected));
            assert_eq!(map(&Cartridge::new(&rom(kb)).unwrap()), blocks(expected));
        }
        let c = Cartridge::new(&a78(52, 0)).unwrap();
        assert_eq!((c.read(0x3000), c.read(0x2FFF)), (Some(0), None));
    }

    #[test]
    fn supergame() {
        let mut c = Cartridge::new(&a78(128, flag::SUPERGAME)).unwrap();
        c.write(0x8000, 3);
        assert_eq!(map(&c), blocks([12, 13, 6, 7, 14, 15]));
        c.write(0xC000, 1);
        assert_eq!(c.bank(), 3);
        // Nine banks
        let mut c = Cartridge::new(&a78(144, flag::SUPERGAME | flag::ROM_4000)).unwrap();
        c.write(0xBFFF, 7);
        assert_eq!(map(&c), blocks([0, 1, 16, 17, 16, 17]));
        c.write(0x8000, 0);
        assert_eq!(map(&c), blocks([0, 1, 2, 3, 16, 17]));
    }

    #[test]
    fn supergame_with_ram() {
        let mut c = Cartridge::new(&a78(128, flag::SUPERGAME | flag::RAM_4000)).unwrap();
        c.write(0x4000, 0x12);
        c.write(0x7FFF, 0x34);
        assert_eq!((c.read(0x4000), c.read(0x7FFF)), (Some(0x12), Some(0x34)));

        let mut c = Cartridge::new(&a78(256, flag::SUPERGAME | flag::BANKED_RAM)).unwrap();
        c.write(0x4000, 0x12);
        c.write(0x8000, 0x25);
        assert_eq!((c.bank(), c.read(0x4000)), (5, Some(0)));
        c.write(0x8000, 0x05);
        assert_eq!(c.read(0x4000), Some(0x12));

        let mut c = Cartridge::new(&a78(32, flag::MIRROR_RAM)).unwrap();
        c.write(0x4123, 0x56);
        assert_eq!(c.read(0x4023), Some(0x56));
        assert_eq!(c.read(0x8000), Some(0));
    }

    #[test]
    fn activision() {
        let mut c = Cartridge::new(&a78(128, flag::ACTIVISION)).unwrap();
        c.write(0xFF82, 0);
        // The window shows the second half of the bank first
        assert_eq!(map(&c), blocks([12, 13, 14, 5, 4, 15]));
    }

    #[test]
    fn absolute() {
        let mut c = Cartridge::new(&a78(64, flag::ABSOLUTE)).unwrap();
        assert_eq!(map(&c), blocks([0, 1, 4, 5, 6, 7]));
        c.write(0x8000, 2);
        assert_eq!(map(&c), blocks([2, 3, 4, 5, 6, 7]));
        c.write(0x8000, 1);
        assert_eq!(map(&c), blocks([0, 1, 4, 5, 6, 7]));
    }

    #[test]
    fn souper() {
        let mut c = Cartridge::new(&a78(512, flag::SOUPER)).unwrap();
        c.write(0x4000, 0x12);
        c.write(0x8000, 3);
        c.write(0x8123, 4); // Only $8000 selects
        assert_eq!((c.read(0x4000), c.read(0x6000)), (Some(0x12), Some(0)));
        assert_eq!(map(&c)[2..], blocks([0, 0, 6, 7, 62, 63])[2..]);
        assert!(c.check().is_ok());
        c.write(0x8003, 1);
        assert!(c.check().is_err());
        c.reset();
        assert!(c.check().is_ok());
    }

    #[test]
    fn pokey_addresses() {
        for (bit, inside, outside) in [
            (flag::POKEY_4000, 0x7FFA, 0x800A),
            (flag::POKEY_0450, 0x045A, 0x044A),
            (flag::POKEY_0440, 0x044A, 0x045A),
            (flag::POKEY_0800, 0x080A, 0x081A),
        ] {
            let c = Cartridge::new(&a78(32, bit)).unwrap();
            assert_eq!(c.pokey_register(inside), Some(0x0A));
            assert_eq!(c.pokey_register(outside), None);
        }
    }

    #[test]
    fn bad_images() {
        assert!(Cartridge::new(&[]).is_err());
        assert!(Cartridge::new(&[0; 1000]).is_err());
        assert!(Cartridge::new(&a78(64, flag::ACTIVISION)).is_err());
        assert!(Cartridge::new(&a78(1024, flag::SOUPER)).is_err());
        assert!(Cartridge::new(&a78(128, flag::BANKSETS)).is_err());
        let mut cut = a78(32, 0);
        cut.pop();
        assert!(Cartridge::new(&cut).is_err());
        // The header is wrong, the ROM is fine
        let mut wrong = a78(32, 0);
        wrong[49..53].copy_from_slice(&[0, 1, 0, 0]);
        assert_eq!(Cartridge::new(&wrong).unwrap().size(), 32 * KB);
    }

    #[test]
    fn raw_images_have_a_signature() {
        // Donkey Kong, Fatal Run, Scrapyard Dog and Winter Games
        for (kb, end) in [
            (48, [0xFF, 0xF7, 0x93, 0xF9, 0x0C, 0xF2, 0xA9, 0xFA]),
            (128, [0xFF, 0xD7, 0x1F, 0xFD, 0x00, 0xD0, 0x00, 0xD0]),
            (128, [0xFF, 0xF7, 0x29, 0xF0, 0xA5, 0xF7, 0xDC, 0xF0]),
            (128, [0xFF, 0xC7, 0x03, 0x80, 0xC5, 0xFE, 0x1B, 0xFF]),
        ] {
            let mut rom = rom(kb);
            let start = rom.len() - end.len();
            rom[start..].copy_from_slice(&end);
            assert!(has_signature(&rom));
            assert!(!has_signature(&rom[1..]));
            // An address outside of the ROM
            *rom.last_mut().unwrap() = 0x3F;
            assert!(!has_signature(&rom));
        }
        assert!(!has_signature(&[0xFF; 32 * KB]));
        assert!(!has_signature(&[0; 32 * KB]));
        assert!(!has_signature(&[]));
    }

    #[test]
    fn pal_flag() {
        let mut image = a78(32, 0);
        image[57] = 1;
        assert_eq!(Cartridge::new(&image).unwrap().standard(), Standard::Pal);
    }

    #[test]
    fn european_raw_image_is_pal_unless_the_header_says_otherwise() {
        let raw = vec![0u8; 128 * KB];
        assert_eq!(Cartridge::new(&raw).unwrap().standard(), Standard::Ntsc);
        let cart = Cartridge::new_european(&raw).unwrap();
        assert_eq!(cart.standard(), Standard::Pal);
        assert_eq!(cart.board(), Cartridge::new(&raw).unwrap().board());
        let ntsc = a78(32, 0);
        assert_eq!(
            Cartridge::new_european(&ntsc).unwrap().standard(),
            Standard::Ntsc
        );
    }
}
