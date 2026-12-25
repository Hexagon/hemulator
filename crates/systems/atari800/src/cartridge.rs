//! Cartridges of the 400, 800, XL and XE.
//!
//! A cartridge can take the address range $8000-$9FFF, $A000-$BFFF or both from
//! the RAM, and page $D5 is for its bank switching. Images are raw dumps or have
//! the 16-byte `CART` header (`.car`) that names the board. A raw dump does not,
//! so the board is guessed from the size and from where the cartridge has the
//! start address that the OS looks for; the user can choose another one.

use emu_core::options::OptionValue;
use serde::{Deserialize, Serialize};
use thiserror::Error;

const KB: usize = 1024;
/// Banks are put together from pieces of this size
const PIECE: usize = 4 * KB;

#[derive(Debug, Error)]
pub enum CartridgeError {
    #[error("a cartridge cannot have {0} bytes")]
    InvalidSize(usize),
    #[error("cartridge type {0} is not supported")]
    UnsupportedType(u32),
    #[error("the cartridge is for the Atari 5200")]
    Atari5200,
}

/// Cartridge board
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mapper {
    /// 2 to 16 KB that end at $BFFF
    Standard,
    /// 4 or 8 KB that end at $9FFF, as in the right slot of the 800
    Right,
    Xegs,
    SwitchableXegs,
    MegaCart,
    /// Two chips with the banks in the order 0, 2, 1 of the hardware (043M)
    OssTwoChips,
    /// The same with the banks in order (034M)
    OssTwoChipsOld,
    OssOneChip,
    Williams,
    Express,
    Diamond,
    SpartaDosX,
    Atrax,
    BountyBob,
    Db32,
    Atarimax,
    /// 1 MB Atarimax that starts with the last bank
    AtarimaxLast,
    Phoenix,
    Blizzard,
    Turbosoft,
    Ultracart,
    Sic,
    MegaMax,
    FlashMegaCart,
}

use Mapper as M;

impl OptionValue for Mapper {
    fn choices() -> Vec<Self> {
        vec![
            M::Standard,
            M::Right,
            M::Xegs,
            M::SwitchableXegs,
            M::MegaCart,
            M::OssTwoChips,
            M::OssTwoChipsOld,
            M::OssOneChip,
            M::Williams,
            M::Express,
            M::Diamond,
            M::SpartaDosX,
            M::Atrax,
            M::BountyBob,
            M::Db32,
            M::Atarimax,
            M::AtarimaxLast,
            M::Phoenix,
            M::Blizzard,
            M::Turbosoft,
            M::Ultracart,
            M::Sic,
            M::MegaMax,
            M::FlashMegaCart,
        ]
    }

    fn label(self) -> String {
        match self {
            M::Standard => "Standard (2-16 KB)",
            M::Right => "Right slot (4-8 KB)",
            M::Xegs => "XEGS",
            M::SwitchableXegs => "XEGS, switchable",
            M::MegaCart => "MegaCart",
            M::OssTwoChips => "OSS, two chips (043M)",
            M::OssTwoChipsOld => "OSS, two chips (034M)",
            M::OssOneChip => "OSS, one chip",
            M::Williams => "Williams",
            M::Express => "Express",
            M::Diamond => "Diamond",
            M::SpartaDosX => "SpartaDOS X",
            M::Atrax => "Atrax",
            M::BountyBob => "Bounty Bob",
            M::Db32 => "DB 32 KB",
            M::Atarimax => "Atarimax",
            M::AtarimaxLast => "Atarimax, last bank first",
            M::Phoenix => "Phoenix",
            M::Blizzard => "Blizzard",
            M::Turbosoft => "Turbosoft",
            M::Ultracart => "Ultracart",
            M::Sic => "SIC!",
            M::MegaMax => "MegaMax",
            M::FlashMegaCart => "Flash MegaCart",
        }
        .into()
    }
}

/// What a 4 KB piece of $8000-$BFFF shows
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Slot {
    /// Nothing: the memory of the computer is there
    Off,
    /// The cartridge, but no chip answers
    Open,
    Rom(u32),
}

/// Cartridge in the slot
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cartridge {
    #[serde(skip)]
    rom: Vec<u8>,
    mapper: Mapper,
    /// Selected bank, or the value of the control register
    bank: u8,
    /// Second bank (Bounty Bob)
    bank2: u8,
    enabled: bool,
    slots: [Slot; 4],
}

impl Cartridge {
    /// Create a cartridge from a raw or `CART` image, on a board of the user's
    /// choice or on the one that it is made for.
    pub fn new(image: &[u8], mapper: Option<Mapper>) -> Result<Self, CartridgeError> {
        let (detected, rom) = Self::identify(image)?;
        // Small chips are at the end of the 8 KB
        let mut data = rom.to_vec();
        if data.len() < 8 * KB {
            data = vec![0xFF; 8 * KB - rom.len()];
            data.extend_from_slice(rom);
        }
        let mut cartridge = Self {
            rom: data,
            mapper: mapper.unwrap_or(detected),
            bank: 0,
            bank2: 0,
            enabled: true,
            slots: [Slot::Off; 4],
        };
        cartridge.power_on();
        Ok(cartridge)
    }

    /// Board and contents of an image
    pub fn identify(image: &[u8]) -> Result<(Mapper, &[u8]), CartridgeError> {
        let (mapper, rom) = match image.strip_prefix(b"CART") {
            Some(rest) if image.len() > 16 => {
                let kind = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]);
                (Some(from_type(kind)?), &image[16..])
            }
            _ => (None, image),
        };
        let kb = rom.len() / KB;
        if !rom.len().is_multiple_of(KB) || !matches!(kb, 2..=4096) || kb == 3 {
            return Err(CartridgeError::InvalidSize(rom.len()));
        }
        if kb != 40 && !kb.is_power_of_two() {
            return Err(CartridgeError::InvalidSize(rom.len()));
        }
        Ok((mapper.unwrap_or_else(|| guess(rom)), rom))
    }

    /// State after turning the computer on
    pub fn power_on(&mut self) {
        self.enabled = true;
        self.bank2 = 0;
        self.bank = match self.mapper {
            M::AtarimaxLast => 0x7F,
            M::FlashMegaCart => 254,
            M::OssOneChip => 0,
            _ => 0,
        };
        self.update();
    }

    pub fn mapper(&self) -> Mapper {
        self.mapper
    }

    pub fn size(&self) -> usize {
        self.rom.len()
    }

    /// Selected bank, for the debugger
    pub fn bank(&self) -> u8 {
        self.bank
    }

    /// The cartridge has the range $A000-$BFFF. The XL computers have this
    /// signal in TRIG3.
    #[inline]
    pub fn has_upper(&self) -> bool {
        self.slots[2] != Slot::Off
    }

    /// Take the ROM contents from `other` (they are not in save states).
    pub fn restore_rom(&mut self, other: Cartridge) {
        self.rom = other.rom;
    }

    /// Read $8000-$BFFF; `None` where the computer has its own memory.
    #[inline]
    pub fn read(&self, addr: u16) -> Option<u8> {
        match self.slots[(addr >> 12 & 3) as usize] {
            Slot::Off => None,
            Slot::Open => Some(0xFF),
            Slot::Rom(at) => {
                let at = at as usize + (addr as usize & (PIECE - 1));
                Some(self.rom.get(at).copied().unwrap_or(0xFF))
            }
        }
    }

    /// A read of $8000-$BFFF, for boards that watch it. Says whether the
    /// mapping has changed.
    #[inline]
    pub fn access(&mut self, addr: u16) {
        if self.mapper != M::BountyBob {
            return;
        }
        match addr {
            0x8FF6..=0x8FF9 => self.bank = (addr - 0x8FF6) as u8,
            0x9FF6..=0x9FF9 => self.bank2 = (addr - 0x9FF6) as u8,
            _ => return,
        }
        self.update();
    }

    /// Value of page $D5
    pub fn read_control(&self, addr: u16) -> u8 {
        match self.mapper {
            M::Sic | M::FlashMegaCart if addr & 0xFF < 0x20 => self.bank,
            _ => 0xFF,
        }
    }

    /// Any access to page $D5; `write` has the value of a write.
    pub fn control(&mut self, addr: u16, write: Option<u8>) {
        let a = (addr & 0xFF) as u8;
        // Boards that look at the address
        match self.mapper {
            M::OssTwoChips | M::OssTwoChipsOld => self.select(a, a & 8 == 0),
            M::OssOneChip => self.select(a, a & 9 != 8),
            M::Williams => self.select(a & 7, a & 8 == 0),
            M::Express if a & 0xF0 == 0x70 => self.select(!a & 7, a & 8 == 0),
            M::Diamond if a & 0xF0 == 0xD0 => self.select(!a & 7, a & 8 == 0),
            M::SpartaDosX if self.rom.len() <= 64 * KB => {
                if a & 0xF0 == 0xE0 {
                    self.select(!a & 7, a & 8 == 0);
                }
            }
            M::SpartaDosX if a & 0xE0 == 0xE0 => {
                self.select(!a & 7 | if a & 0x10 == 0 { 8 } else { 0 }, a & 8 == 0);
            }
            M::Db32 => self.select(a & 3, true),
            M::Turbosoft => self.select(a & 0x0F, a & 0x10 == 0),
            M::Phoenix => self.select(0, false),
            M::Blizzard if self.enabled => {
                let next = self.bank + 1;
                self.select(next, self.rom.len() == 32 * KB && next < 4);
            }
            M::Ultracart => {
                let next = if self.enabled { self.bank + 1 } else { 0 };
                self.select(next, next < 4);
            }
            M::MegaMax => self.select(a & 0x7F, a & 0x80 == 0),
            _ => {}
        }
        let Some(val) = write else { return };
        match self.mapper {
            M::Xegs => self.select(val, true),
            M::SwitchableXegs | M::MegaCart | M::Atrax => self.select(val & 0x7F, val & 0x80 == 0),
            M::Atarimax if self.rom.len() <= 128 * KB => {
                if a < 0x20 {
                    self.select(a & 0x0F, a & 0x10 == 0);
                }
            }
            M::Atarimax | M::AtarimaxLast => self.select(a & 0x7F, a & 0x80 == 0),
            M::Sic if a < 0x20 => self.select(val, true),
            M::FlashMegaCart if a < 0x20 => self.select(val, val != 0xFF),
            _ => {}
        }
    }

    fn select(&mut self, bank: u8, enabled: bool) {
        self.bank = bank;
        self.enabled = enabled;
        self.update();
    }

    /// Work out what is visible.
    fn update(&mut self) {
        use Slot::*;
        if !self.enabled {
            self.slots = [Off; 4];
            return;
        }
        let size = self.rom.len();
        let piece = |n: usize| Rom((n * PIECE % size) as u32);
        let last8 = size / PIECE - 2;
        let bank = self.bank as usize;
        let lower = |n: usize| [piece(n), piece(n + 1), Off, Off];
        let upper = |n: usize| [Off, Off, piece(n), piece(n + 1)];
        let both = |n: usize| [piece(n), piece(n + 1), piece(n + 2), piece(n + 3)];
        self.slots = match self.mapper {
            M::Standard if size >= 16 * KB => both(0),
            M::Standard | M::Phoenix => upper(0),
            M::Right => lower(0),
            M::Xegs | M::SwitchableXegs | M::Db32 => {
                let bank = bank * 2 % (size / PIECE);
                [piece(bank), piece(bank + 1), piece(last8), piece(last8 + 1)]
            }
            M::MegaCart | M::MegaMax | M::FlashMegaCart => both(bank * 4),
            M::OssTwoChips | M::OssTwoChipsOld => {
                let (second, third) = if self.mapper == M::OssTwoChips {
                    (2, 1)
                } else {
                    (1, 2)
                };
                let selected = match bank & 7 {
                    0 => piece(0),
                    3 | 7 => piece(second),
                    4 => piece(third),
                    // No chip, or two at the same time
                    _ => Open,
                };
                [Off, Off, selected, piece(3)]
            }
            M::OssOneChip => {
                let selected = match bank & 9 {
                    0 => 1,
                    1 => 3,
                    _ => 2,
                };
                [Off, Off, piece(selected), piece(0)]
            }
            M::BountyBob => [
                piece(bank),
                piece(4 + self.bank2 as usize),
                piece(8),
                piece(9),
            ],
            M::Blizzard if size == 16 * KB => both(0),
            // The 4 KB chip is there twice
            M::Blizzard if size == 8 * KB => [Off, Off, piece(1), piece(1)],
            M::Sic => {
                let n = (bank & 0x1F) * 4;
                let [a, b, c, d] = both(n);
                let (low, high) = (bank & 0x20 != 0, bank & 0x40 == 0);
                [
                    if low { a } else { Off },
                    if low { b } else { Off },
                    if high { c } else { Off },
                    if high { d } else { Off },
                ]
            }
            M::Williams
            | M::Express
            | M::Diamond
            | M::SpartaDosX
            | M::Atrax
            | M::Atarimax
            | M::AtarimaxLast
            | M::Blizzard
            | M::Turbosoft
            | M::Ultracart => upper(bank * 2),
        };
    }
}

/// Board of a type in the `CART` header
fn from_type(kind: u32) -> Result<Mapper, CartridgeError> {
    Ok(match kind {
        1 | 2 | 57 | 58 => M::Standard,
        3 => M::OssTwoChipsOld,
        5 => M::Db32,
        8 | 22 => M::Williams,
        9 => M::Express,
        10 => M::Diamond,
        11 | 43 => M::SpartaDosX,
        12..=14 | 23..=25 | 67 => M::Xegs,
        15 | 44 => M::OssOneChip,
        17 => M::Atrax,
        18 => M::BountyBob,
        21 | 53 | 59 => M::Right,
        26..=32 | 64 => M::MegaCart,
        33..=38 => M::SwitchableXegs,
        39 => M::Phoenix,
        40 | 46 | 60 => M::Blizzard,
        41 | 75 => M::Atarimax,
        42 => M::AtarimaxLast,
        45 => M::OssTwoChips,
        50 | 51 => M::Turbosoft,
        52 => M::Ultracart,
        54..=56 => M::Sic,
        61 => M::MegaMax,
        63 => M::FlashMegaCart,
        4 | 6 | 7 | 16 | 19 | 20 | 71..=74 | 159 => return Err(CartridgeError::Atari5200),
        // TODO: AST, interleaved Atrax, aDawliah and The!Cart boards (see TODO.md)
        other => return Err(CartridgeError::UnsupportedType(other)),
    })
}

/// Whether 8 KB have what the OS wants at the end of a cartridge: a zero, and a
/// start or initialization address within the cartridge range.
fn is_start_bank(bank: &[u8]) -> bool {
    let at = bank.len() - 6;
    let in_cartridge = |i: usize| (0x80..0xC0).contains(&bank[at + i]);
    bank[at + 2] == 0 && (in_cartridge(1) || in_cartridge(5))
}

/// Board of an image without a header
fn guess(rom: &[u8]) -> Mapper {
    let kb = rom.len() / KB;
    if kb <= 8 {
        // The start address tells which range the code is for
        let at = rom.len() - 6;
        let lower = |i: usize| (0x80..0xA0).contains(&rom[at + i]);
        return if rom[at + 2] == 0 && lower(1) && lower(5) {
            M::Right
        } else {
            M::Standard
        };
    }
    let first = is_start_bank(&rom[..8 * KB]);
    let last = is_start_bank(&rom[rom.len() - 8 * KB..]);
    match kb {
        // OSS has the fixed 4 KB first, or in the second chip
        16 if !last && is_start_bank(&rom[..4 * KB]) => M::OssOneChip,
        16 => M::Standard,
        40 => M::BountyBob,
        32 | 64 if first && !last => M::Williams,
        128 if first && !last => M::Atarimax,
        1024 if first && !last => M::Atarimax,
        1024 => M::AtarimaxLast,
        2048 => M::MegaCart,
        4096 => M::FlashMegaCart,
        _ => M::Xegs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every 4 KB start with their number, and every byte of them has it
    fn rom(kb: usize) -> Vec<u8> {
        (0..kb * KB).map(|i| (i / PIECE) as u8).collect()
    }

    fn cart(kb: usize, mapper: Mapper) -> Cartridge {
        Cartridge::new(&rom(kb), Some(mapper)).unwrap()
    }

    fn pieces(c: &Cartridge) -> [Option<u8>; 4] {
        [0x8000, 0x9000, 0xA000, 0xBFFF].map(|a| c.read(a))
    }

    #[test]
    fn plain_cartridges() {
        let c = cart(8, M::Standard);
        assert_eq!(pieces(&c), [None, None, Some(0), Some(1)]);
        assert!(c.has_upper());
        let c = cart(16, M::Standard);
        assert_eq!(pieces(&c), [Some(0), Some(1), Some(2), Some(3)]);
        let c = cart(8, M::Right);
        assert_eq!(pieces(&c), [Some(0), Some(1), None, None]);
        assert!(!c.has_upper());
        // 2 KB are at $B800
        let c = Cartridge::new(&[7; 2 * KB], None).unwrap();
        assert_eq!((c.read(0xB7FF), c.read(0xB800)), (Some(0xFF), Some(7)));
    }

    #[test]
    fn banks_by_value() {
        let mut c = cart(64, M::Xegs);
        c.control(0xD500, None);
        assert_eq!(pieces(&c), [Some(0), Some(1), Some(14), Some(15)]);
        c.control(0xD5FF, Some(3));
        assert_eq!(pieces(&c), [Some(6), Some(7), Some(14), Some(15)]);
        let mut c = cart(64, M::SwitchableXegs);
        c.control(0xD500, Some(0x82));
        assert_eq!(pieces(&c), [None; 4]);
        c.control(0xD500, Some(0x02));
        assert_eq!(pieces(&c)[0], Some(4));
        let mut c = cart(64, M::MegaCart);
        c.control(0xD500, Some(2));
        assert_eq!(pieces(&c), [Some(8), Some(9), Some(10), Some(11)]);
        let mut c = cart(128, M::Sic);
        assert_eq!(pieces(&c), [None, None, Some(2), Some(3)]);
        c.control(0xD500, Some(0x61));
        assert_eq!(pieces(&c), [Some(4), Some(5), None, None]);
        assert_eq!(c.read_control(0xD51F), 0x61);
    }

    #[test]
    fn banks_by_address() {
        let mut c = cart(64, M::Williams);
        c.control(0xD503, None);
        assert_eq!(pieces(&c), [None, None, Some(6), Some(7)]);
        c.control(0xD508, None);
        assert!(!c.has_upper());
        let mut c = cart(64, M::SpartaDosX);
        c.control(0xD5E6, None);
        assert_eq!(pieces(&c)[2], Some(2));
        c.control(0xD508, None);
        assert_eq!(pieces(&c)[2], Some(2));
        let mut c = cart(128, M::Atarimax);
        c.control(0xD505, None);
        assert_eq!(pieces(&c)[2], Some(0));
        c.control(0xD505, Some(0));
        assert_eq!(pieces(&c)[2], Some(10));
        c.control(0xD510, Some(0));
        assert_eq!(pieces(&c)[2], None);
        let c = cart(1024, M::AtarimaxLast);
        assert_eq!(pieces(&c)[2], Some(254));
    }

    #[test]
    fn oss_boards() {
        let mut c = cart(16, M::OssTwoChips);
        assert_eq!(pieces(&c), [None, None, Some(0), Some(3)]);
        c.control(0xD503, None);
        assert_eq!(pieces(&c)[2], Some(2));
        c.control(0xD504, None);
        assert_eq!(pieces(&c)[2], Some(1));
        c.control(0xD502, None);
        assert_eq!(pieces(&c)[2], Some(0xFF));
        c.control(0xD508, None);
        assert_eq!(pieces(&c)[2], None);
        let mut c = cart(16, M::OssOneChip);
        for (addr, piece) in [(0xD500, 1), (0xD501, 3), (0xD509, 2)] {
            c.control(addr, None);
            assert_eq!(pieces(&c), [None, None, Some(piece), Some(0)]);
        }
        c.control(0xD508, None);
        assert_eq!(pieces(&c)[3], None);
    }

    #[test]
    fn sequences_and_windows() {
        let mut c = cart(32, M::Blizzard);
        for bank in 1..4 {
            c.control(0xD500, None);
            assert_eq!(pieces(&c)[2], Some(bank * 2));
        }
        c.control(0xD500, None);
        c.control(0xD500, None);
        assert_eq!(pieces(&c)[2], None);
        let mut c = cart(32, M::Ultracart);
        for _ in 0..5 {
            c.control(0xD500, None);
        }
        assert_eq!(pieces(&c)[2], Some(0));
        let mut c = cart(40, M::BountyBob);
        c.access(0x8FF8);
        c.access(0x9FF9);
        assert_eq!(pieces(&c), [Some(2), Some(7), Some(8), Some(9)]);
        c.power_on();
        assert_eq!(pieces(&c)[0], Some(0));
    }

    #[test]
    fn boards_are_recognized() {
        let with_start = |kb: usize, bank: usize| {
            let mut rom = vec![0xEA; kb * KB];
            let end = (bank + 1) * 8 * KB;
            rom[end - 6..end].copy_from_slice(&[0x00, 0xA0, 0x00, 0x04, 0x00, 0xA0]);
            Cartridge::new(&rom, None).unwrap().mapper()
        };
        assert_eq!(with_start(8, 0), M::Standard);
        assert_eq!(with_start(64, 7), M::Xegs);
        assert_eq!(with_start(64, 0), M::Williams);
        assert_eq!(with_start(128, 0), M::Atarimax);
        assert_eq!(with_start(1024, 127), M::AtarimaxLast);

        let mut image = b"CART\0\0\0\x1C".to_vec();
        image.resize(16, 0);
        image.extend(rom(64));
        assert_eq!(Cartridge::new(&image, None).unwrap().mapper(), M::MegaCart);
        image[7] = 4;
        assert!(matches!(
            Cartridge::new(&image, None),
            Err(CartridgeError::Atari5200)
        ));
        assert!(Cartridge::new(&[0; 3 * KB], None).is_err());
        assert!(Cartridge::new(&[0; 100], None).is_err());
    }
}
