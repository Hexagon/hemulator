//! Atari 5200 cartridges.
//!
//! The cartridge has the address range $4000-$BFFF to itself:
//!
//! | Mapper       | Size       | Layout |
//! |--------------|------------|--------|
//! | One chip     | 4/8/16 KB  | mirrored through $8000-$BFFF |
//! | Two chips    | 16 KB      | first half at $4000-$7FFF, second at $8000-$BFFF |
//! | Flat         | 32 KB      | $4000-$BFFF |
//! | Bounty Bob   | 40 KB      | two 4 KB windows at $4000 and $5000 with four banks each, selected by $4FF6-$4FF9 and $5FF6-$5FF9; fixed 8 KB at $8000 and $A000 |
//! | Super Cart   | 64-512 KB  | 32 KB banks, selected by $BFC0-$BFFF |
//!
//! Banks are switched by any access, read or write. Images are raw dumps
//! (`.a52`, `.bin`) or have the 16-byte `CART` header (`.car`) that names the
//! mapper. A raw 16 KB dump does not tell how many chips the board has: known
//! two-chip games are recognized by checksum and others by where their calls and
//! jumps lead.

use serde::{Deserialize, Serialize};
use thiserror::Error;

const KB: usize = 1024;

#[derive(Debug, Error)]
pub enum CartridgeError {
    #[error("Invalid ROM size: {0} bytes (expected 4, 8, 16, 32, 40, 64, 128, 256 or 512 KB)")]
    InvalidSize(usize),
    #[error("CART image type {0} is not an Atari 5200 cartridge")]
    UnsupportedType(u32),
    #[error("CART image is {actual} bytes, but its type needs {expected}")]
    SizeMismatch { expected: usize, actual: usize },
}

/// Cartridge board
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mapper {
    OneChip,
    TwoChips,
    Flat32K,
    BountyBob {
        /// The fixed 8 KB come first in the image instead of last
        fixed_first: bool,
    },
    SuperCart,
}

impl Mapper {
    pub fn name(self) -> &'static str {
        match self {
            Mapper::OneChip => "One chip",
            Mapper::TwoChips => "Two chips (16 KB)",
            Mapper::Flat32K => "32 KB",
            Mapper::BountyBob { .. } => "Bounty Bob (40 KB)",
            Mapper::SuperCart => "Super Cart",
        }
    }
}

/// Atari 5200 cartridge
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cartridge {
    #[serde(skip)]
    rom: Vec<u8>,
    mapper: Mapper,
    /// Bounty Bob: bank of each window. Super Cart: 32 KB bank in `[0]`.
    banks: [u8; 2],
}

impl Cartridge {
    /// Create a cartridge from a raw or `CART` image.
    pub fn new(image: &[u8]) -> Result<Self, CartridgeError> {
        let (mapper, rom) = if image.starts_with(b"CART") && image.len() > 16 {
            Self::parse_cart_header(image)?
        } else {
            (Self::detect(image)?, image)
        };
        let mut cartridge = Self {
            rom: rom.to_vec(),
            mapper,
            banks: [0; 2],
        };
        cartridge.reset();
        Ok(cartridge)
    }

    fn parse_cart_header(image: &[u8]) -> Result<(Mapper, &[u8]), CartridgeError> {
        let kind = u32::from_be_bytes([image[4], image[5], image[6], image[7]]);
        let (mapper, size) = match kind {
            4 => (Mapper::Flat32K, 32),
            6 => (Mapper::TwoChips, 16),
            7 => (Mapper::BountyBob { fixed_first: false }, 40),
            16 => (Mapper::OneChip, 16),
            19 => (Mapper::OneChip, 8),
            20 => (Mapper::OneChip, 4),
            71 => (Mapper::SuperCart, 64),
            72 => (Mapper::SuperCart, 128),
            73 => (Mapper::SuperCart, 256),
            74 => (Mapper::SuperCart, 512),
            159 => (Mapper::BountyBob { fixed_first: true }, 40),
            other => return Err(CartridgeError::UnsupportedType(other)),
        };
        let rom = &image[16..];
        if rom.len() != size * KB {
            return Err(CartridgeError::SizeMismatch {
                expected: size * KB,
                actual: rom.len(),
            });
        }
        Ok((mapper, rom))
    }

    fn detect(rom: &[u8]) -> Result<Mapper, CartridgeError> {
        if !rom.len().is_multiple_of(KB) {
            return Err(CartridgeError::InvalidSize(rom.len()));
        }
        Ok(match rom.len() / KB {
            4 | 8 => Mapper::OneChip,
            16 if has_two_chips(rom) => Mapper::TwoChips,
            16 => Mapper::OneChip,
            32 => Mapper::Flat32K,
            40 => {
                // The start address is at the end of the fixed 8 KB
                let start_ok = |at: usize| {
                    (0x4000..0xC000).contains(&u16::from_le_bytes([rom[at], rom[at + 1]]))
                };
                Mapper::BountyBob {
                    fixed_first: !start_ok(0x9FFE) && start_ok(0x1FFE),
                }
            }
            64 | 128 | 256 | 512 => Mapper::SuperCart,
            _ => return Err(CartridgeError::InvalidSize(rom.len())),
        })
    }

    /// Select the power-on banks.
    pub fn reset(&mut self) {
        self.banks = [0; 2];
        if self.mapper == Mapper::SuperCart {
            self.banks[0] = self.last_super_bank();
        }
    }

    fn last_super_bank(&self) -> u8 {
        (self.rom.len() / (32 * KB)).saturating_sub(1) as u8
    }

    pub fn size(&self) -> usize {
        self.rom.len()
    }

    pub fn mapper(&self) -> Mapper {
        self.mapper
    }

    /// Selected banks: two for Bounty Bob, one for the Super Cart.
    pub fn banks(&self) -> &[u8] {
        match self.mapper {
            Mapper::BountyBob { .. } => &self.banks,
            Mapper::SuperCart => &self.banks[..1],
            _ => &[],
        }
    }

    /// Take the ROM contents from `other` (they are not in save states).
    pub fn restore_rom(&mut self, other: &mut Cartridge) {
        self.rom = std::mem::take(&mut other.rom);
        self.mapper = other.mapper;
    }

    /// Read without side effects; `None` where the cartridge drives nothing.
    pub fn read(&self, addr: u16) -> Option<u8> {
        let a = addr as usize;
        let offset = match self.mapper {
            Mapper::OneChip if a >= 0x8000 => (a - 0x8000) & (self.rom.len() - 1),
            Mapper::OneChip => return None,
            Mapper::TwoChips => (a & 0x1FFF) + if a >= 0x8000 { 8 * KB } else { 0 },
            Mapper::Flat32K => a - 0x4000,
            Mapper::BountyBob { fixed_first } => {
                let (fixed, banked) = if fixed_first {
                    (0, 8 * KB)
                } else {
                    (32 * KB, 0)
                };
                match a {
                    0x4000..=0x4FFF => banked + self.banks[0] as usize * 4 * KB + (a & 0xFFF),
                    0x5000..=0x5FFF => banked + (4 + self.banks[1] as usize) * 4 * KB + (a & 0xFFF),
                    0x8000.. => fixed + (a & 0x1FFF),
                    _ => return None,
                }
            }
            Mapper::SuperCart => self.banks[0] as usize * 32 * KB + (a - 0x4000),
        };
        self.rom.get(offset).copied()
    }

    /// Bank switching, on any access to $4000-$BFFF.
    pub fn access(&mut self, addr: u16) {
        match self.mapper {
            Mapper::BountyBob { .. } => match addr {
                0x4FF6..=0x4FF9 => self.banks[0] = (addr - 0x4FF6) as u8,
                0x5FF6..=0x5FF9 => self.banks[1] = (addr - 0x5FF6) as u8,
                _ => {}
            },
            Mapper::SuperCart => {
                let select = (addr >> 2 & 3) as u8;
                let bank = match addr {
                    0xBFC0..=0xBFCF => (self.banks[0] & 0x03) | select << 2,
                    0xBFD0..=0xBFDF => (self.banks[0] & 0x0C) | select,
                    0xBFE0..=0xBFFF => 0x0F,
                    _ => return,
                };
                self.banks[0] = bank & self.last_super_bank();
            }
            _ => {}
        }
    }
}

fn has_two_chips(rom: &[u8]) -> bool {
    if TWO_CHIP_GAMES.contains(&crc32(rom)) {
        return true;
    }
    // $4000-$7FFF is only there on two-chip boards
    let start = u16::from_le_bytes([rom[0x3FFE], rom[0x3FFF]]);
    if (0x4000..0x8000).contains(&start) {
        return true;
    }
    // Otherwise see on which board the calls and jumps land on the start of a
    // routine, which is right after the end of another one. Targets in
    // $A000-$BFFF are the same on both boards.
    let starts_routine = |at: usize| {
        at >= 3 && (matches!(rom[at - 1], 0x40 | 0x60) || matches!(rom[at - 3], 0x4C | 0x6C))
    };
    let (mut one_chip, mut two_chips) = (0, 0);
    for op in rom.windows(3).filter(|op| matches!(op[0], 0x20 | 0x4C)) {
        let target = u16::from_le_bytes([op[1], op[2]]) as usize;
        let offset = target & 0x1FFF;
        match target {
            0x4000..=0x7FFF => two_chips += starts_routine(offset) as u32,
            0x8000..=0x9FFF => {
                one_chip += starts_routine(offset) as u32;
                two_chips += starts_routine(8 * KB + offset) as u32;
            }
            _ => {}
        }
    }
    two_chips > 16 && two_chips > 2 * one_chip
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, &byte| {
        (0..8).fold(crc ^ byte as u32, |c, _| {
            c >> 1 ^ if c & 1 != 0 { 0xEDB8_8320 } else { 0 }
        })
    })
}

/// CRC-32 of the known 16 KB games on two-chip boards (MAME's software list)
const TWO_CHIP_GAMES: &[u32] = &[
    0x4019ECEC, // Astro Chase
    0xB3B8E314, // Battlezone (prototype)
    0x04807705, // Buck Rogers - Planet of Zoom
    0x536A70FE, // Centipede
    0xF1F42BBD, // Congo Bongo
    0xFD541C80, // Countermeasure
    0xBD52623B, // Defender
    0x6A687F9C, // Dig Dug
    0x04B299A4, // Frisky Tom (prototype)
    0x0AF19345, // Frogger II: Threeedeep!
    0xCFD4A7F9, // Gyruss
    0xD9AE4518, // James Bond
    0xBFD30C01, // Joust
    0x59983C40, // Jr Pacman (prototype)
    0x2C676662, // Jungle Hunt
    0xECFA624F, // Kangaroo
    0x84DF4925, // Looney Tunes Hotel (prototype)
    0x931A454A, // Microgammon SB (prototype)
    0xC597C087, // Miniature Golf (prototype)
    0x2A640143, // Montezuma's Revenge
    0x752F5EFD, // Ms. Pac-Man
    0x8873EF51, // Pac-Man
    0xABC2D1E4, // Pole Position
    0xA18A9A40, // Popeye
    0xAEA6D2C2, // Qix
    0x0F996184, // RealSports Basketball (prototype, 19821105)
    0x4336C2CC, // RealSports Football
    0xECBD1853, // RealSports Soccer
    0x10F33C90, // RealSports Tennis
    0xA97606AB, // Road Runner (prototype)
    0xB68D61E8, // Space Dungeon
    0x73B5B6FB, // Sport Goofy (prototype)
    0x7D819A9F, // Star Raiders
    0x69F23548, // Star Trek
    0x75F566DF, // Star Wars - The Arcade Game
    0x1D1CEE27, // Stargate (prototype)
    0xB8FAAEC3, // Xari Arena (prototype)
    0xE8B130C4, // PAM Diag 2.0
    0xCE07D9AD, // Atari PAM Diagnostics (rev 2.3)
];

#[cfg(test)]
mod tests {
    use super::*;

    /// ROM where every 4 KB block is filled with its number, apart from the
    /// start vector.
    fn rom(kb: usize) -> Vec<u8> {
        let mut rom: Vec<u8> = (0..kb * KB).map(|i| (i / (4 * KB)) as u8).collect();
        let end = rom.len();
        rom[end - 2..].copy_from_slice(&[0x00, 0x80]);
        rom
    }

    fn map(cart: &Cartridge) -> Vec<Option<u8>> {
        (4..12).map(|page| cart.read(page << 12)).collect()
    }

    fn with_header(kind: u32, rom: &[u8]) -> Vec<u8> {
        let mut image = b"CART".to_vec();
        image.extend(kind.to_be_bytes());
        image.extend([0; 8]);
        image.extend(rom);
        image
    }

    #[test]
    fn small_cartridges_are_mirrored() {
        let n = None;
        let cases = [
            (4, [n, n, n, n, Some(0), Some(0), Some(0), Some(0)]),
            (8, [n, n, n, n, Some(0), Some(1), Some(0), Some(1)]),
            (16, [n, n, n, n, Some(0), Some(1), Some(2), Some(3)]),
        ];
        for (size, expected) in cases {
            let cart = Cartridge::new(&rom(size)).unwrap();
            assert_eq!(cart.mapper(), Mapper::OneChip);
            assert_eq!(map(&cart), expected);
        }
    }

    #[test]
    fn two_chip_and_flat_layout() {
        let cart = Cartridge::new(&with_header(6, &rom(16))).unwrap();
        assert_eq!(map(&cart), [0, 1, 0, 1, 2, 3, 2, 3].map(Some));
        let cart = Cartridge::new(&rom(32)).unwrap();
        assert_eq!(map(&cart), [0, 1, 2, 3, 4, 5, 6, 7].map(Some));
    }

    #[test]
    fn two_chip_heuristic() {
        // Calls of a routine that follows an RTS at offset $2100, which is
        // $A100 on a one-chip board and $8100 on a two-chip board
        let image_calling = |target: u16| {
            let mut image = rom(16);
            image[0x20FF] = 0x60;
            for call in image[0x3000..].chunks_exact_mut(3).take(20) {
                call[0] = 0x20;
                call[1..].copy_from_slice(&target.to_le_bytes());
            }
            image
        };
        assert!(!has_two_chips(&image_calling(0xA100)));
        assert!(has_two_chips(&image_calling(0x8100)));
        // Nothing starts there on a two-chip board
        assert!(!has_two_chips(&image_calling(0x8200)));
    }

    #[test]
    fn bounty_bob_banks() {
        for (kind, base, fixed) in [(7, 0, 8), (159, 2, 0)] {
            let mut cart = Cartridge::new(&with_header(kind, &rom(40))).unwrap();
            for bank in 0..4 {
                cart.access(0x4FF6 + bank);
                cart.access(0x5FF9 - bank);
                assert_eq!(cart.read(0x4000), Some(base + bank as u8));
                assert_eq!(cart.read(0x5000), Some(base + 7 - bank as u8));
                assert_eq!(cart.read(0x6000), None);
                assert_eq!(cart.read(0x8000), Some(fixed));
                assert_eq!(cart.read(0xA000), Some(fixed));
            }
        }
    }

    #[test]
    fn super_cart_banks() {
        let mut cart = Cartridge::new(&rom(512)).unwrap();
        assert_eq!(cart.banks(), [15]);
        cart.access(0xBFC4); // bank 4-7
        cart.access(0xBFD8); // third of the group
        assert_eq!(cart.banks(), [6]);
        assert_eq!(cart.read(0x4000), Some(6 * 8));
        cart.access(0xBFE0);
        assert_eq!(cart.banks(), [15]);

        let mut cart = Cartridge::new(&rom(64)).unwrap();
        assert_eq!(cart.banks(), [1]);
        cart.access(0xBFD0);
        assert_eq!(cart.banks(), [0]);
    }

    #[test]
    fn rejects_bad_images() {
        assert!(Cartridge::new(&[0; 1000]).is_err());
        assert!(Cartridge::new(&[0; 12 * KB]).is_err());
        assert!(Cartridge::new(&with_header(1, &rom(8))).is_err());
        assert!(Cartridge::new(&with_header(4, &rom(8))).is_err());
    }

    #[test]
    fn crc32_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
