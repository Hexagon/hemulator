//! N64 cartridge implementation

use crate::N64Error;
use emu_core::apu::TimingMode;
use serde::{Deserialize, Serialize};

/// N64 ROM magic number (big-endian format)
#[allow(dead_code)] // Used in tests
pub const N64_ROM_MAGIC: [u8; 4] = [0x80, 0x37, 0x12, 0x40];

/// Save type used by a cartridge
///
/// N64 games use different non-volatile storage chips for save data:
/// - EEPROM (4Kbit or 16Kbit): Most common; accessed via PIF serial commands
/// - SRAM (256Kbit): Battery-backed RAM at 0x08000000
/// - FlashRAM (1Mbit): Larger storage accessed via serial commands
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SaveType {
    /// No save chip present (game has no saves or uses password system)
    None,
    /// 4Kbit EEPROM (512 bytes) - accessed via PIF serial commands
    Eeprom4K,
    /// 16Kbit EEPROM (2048 bytes) - accessed via PIF serial commands
    Eeprom16K,
    /// 256Kbit SRAM (32768 bytes) - battery-backed RAM at 0x08000000
    Sram,
    /// 768Kbit SRAM (98304 bytes) - three banks of 32 KiB
    Sram768K,
    /// 1Mbit FlashRAM (131072 bytes) - accessed via serial commands
    FlashRam,
    /// Not known: found out from what the game does. Until it writes to the
    /// PI bus the cartridge answers as one with an EEPROM.
    Unknown,
}

impl SaveType {
    /// The storage whose contents are `size` bytes.
    pub fn from_size(size: usize) -> Option<Self> {
        Some(match size {
            512 => SaveType::Eeprom4K,
            2048 => SaveType::Eeprom16K,
            0x8000 => SaveType::Sram,
            0x1_8000 => SaveType::Sram768K,
            0x2_0000 => SaveType::FlashRam,
            _ => return None,
        })
    }
}

/// What tells a ROM from others in a save state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RomId {
    size: usize,
    hash: u64,
}

impl RomId {
    fn of(rom: &[u8]) -> Self {
        // FNV-1a over 64-bit words
        let hash = rom.chunks(8).fold(0xCBF2_9CE4_8422_2325, |h, c| {
            let mut word = [0; 8];
            word[..c.len()].copy_from_slice(c);
            (h ^ u64::from_le_bytes(word)).wrapping_mul(0x100_0000_01B3)
        });
        Self {
            size: rom.len(),
            hash,
        }
    }
}

/// N64 ROM byte order formats
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(clippy::enum_variant_names)]
enum ByteOrder {
    /// Big-endian (native N64 format, .z64)
    BigEndian,
    /// Little-endian (byte-swapped, .n64)
    LittleEndian,
    /// Middle-endian (word-swapped, .v64)
    MiddleEndian,
}

/// N64 cartridge
pub struct Cartridge {
    /// ROM data (converted to big-endian)
    rom: Vec<u8>,
    id: RomId,
}

/// Whether `data` starts like an N64 ROM image, in any byte order.
pub fn is_n64_rom(data: &[u8]) -> bool {
    Cartridge::byte_order(data).is_some()
}

impl Cartridge {
    pub fn load(data: &[u8]) -> Result<Self, N64Error> {
        if data.len() < 0x1000 {
            return Err(N64Error::InvalidRom(
                "ROM too small (minimum 4KB)".to_string(),
            ));
        }

        // Detect byte order from header
        let byte_order = Self::detect_byte_order(data)?;

        // Convert to big-endian if necessary
        let rom = match byte_order {
            ByteOrder::BigEndian => data.to_vec(),
            ByteOrder::LittleEndian => Self::convert_little_endian(data),
            ByteOrder::MiddleEndian => Self::convert_middle_endian(data),
        };

        let id = RomId::of(&rom);
        Ok(Self { rom, id })
    }

    /// Byte order of a ROM image, from its first word. The word sets up the
    /// ROM's bus timing (0x80371240 for nearly every cartridge); its last
    /// byte, the latency, may differ.
    fn byte_order(data: &[u8]) -> Option<ByteOrder> {
        match data.get(..4)? {
            [0x80, 0x37, 0x12, _] => Some(ByteOrder::BigEndian), // .z64
            [_, 0x12, 0x37, 0x80] => Some(ByteOrder::LittleEndian), // .n64
            [0x37, 0x80, _, 0x12] => Some(ByteOrder::MiddleEndian), // .v64
            _ => None,
        }
    }

    fn detect_byte_order(data: &[u8]) -> Result<ByteOrder, N64Error> {
        if data.len() < 4 {
            return Err(N64Error::InvalidRom("ROM too small".to_string()));
        }
        Self::byte_order(data).ok_or_else(|| {
            N64Error::InvalidRom("Unrecognized N64 ROM format (bad magic)".to_string())
        })
    }

    fn convert_little_endian(data: &[u8]) -> Vec<u8> {
        let mut result = data.to_vec();
        for chunk in result.as_chunks_mut::<4>().0 {
            chunk.swap(0, 3);
            chunk.swap(1, 2);
        }
        result
    }

    fn convert_middle_endian(data: &[u8]) -> Vec<u8> {
        let mut result = data.to_vec();
        for chunk in result.as_chunks_mut::<4>().0 {
            chunk.swap(0, 1);
            chunk.swap(2, 3);
        }
        result
    }

    pub fn read(&self, offset: u32) -> u8 {
        *self.rom.get(offset as usize).unwrap_or(&0)
    }

    /// Read a range of bytes from ROM
    pub fn read_range(&self, offset: u32, len: usize) -> Vec<u8> {
        let start = offset as usize;
        let end = (start + len).min(self.rom.len());
        self.rom.get(start..end).unwrap_or(&[]).to_vec()
    }

    /// Get ROM size in bytes
    pub fn size(&self) -> usize {
        self.rom.len()
    }

    /// Identification for save states.
    pub fn rom_id(&self) -> RomId {
        self.id
    }

    /// The cartridge ID in the ROM header (0x3B-0x3E): media type ('N' for a
    /// cartridge), two characters for the game (e.g. "SM" for Super Mario 64)
    /// and the region ('E' = USA, 'J' = Japan, 'P' = Europe). The version
    /// follows at 0x3F.
    pub fn game_id(&self) -> [u8; 4] {
        std::array::from_fn(|i| self.read(0x3B + i as u32))
    }

    /// The television standard of the consoles this cartridge is made for,
    /// from the region letter (the list follows ares).
    pub fn timing(&self) -> TimingMode {
        match self.game_id()[3] {
            // Germany, France, Netherlands, Italy, Gateway 64, Europe, Spain,
            // Australia, Scandinavia, and three more for Europe
            b'D' | b'F' | b'H' | b'I' | b'L' | b'P' | b'S' | b'U' | b'W'..=b'Z' => TimingMode::Pal,
            _ => TimingMode::Ntsc,
        }
    }

    /// The storage this cartridge has for saves, as far as the ROM tells.
    ///
    /// Commercial ROMs do not say it. Which bus the storage is on and what
    /// kind it is shows as soon as the game uses it ([`SaveType::Unknown`]);
    /// the only thing it cannot show is the size of an EEPROM, which games
    /// ask the cartridge for. Homebrew ROMs can say it in the header.
    pub fn save_type(&self) -> SaveType {
        let id = self.game_id();
        if &id[1..3] == b"ED" {
            // "Advanced Homebrew ROM Header": save type in the high nibble
            // of the version byte.
            return match self.read(0x3F) >> 4 {
                0 => SaveType::None,
                1 => SaveType::Eeprom4K,
                2 => SaveType::Eeprom16K,
                3 => SaveType::Sram,
                4 => SaveType::Sram768K,
                5 => SaveType::FlashRam,
                _ => SaveType::Unknown,
            };
        }
        if EEPROM_16K_GAMES.contains(&[id[1], id[2]]) {
            SaveType::Eeprom16K
        } else {
            SaveType::Unknown
        }
    }

    /// Whether the cartridge has a clock: Animal Forest, and homebrew that says so
    /// in the header
    pub fn has_rtc(&self) -> bool {
        let id = self.game_id();
        match &id[1..3] {
            b"ED" => self.read(0x3F) & 1 != 0,
            code => code == b"AF",
        }
    }
}

/// Game codes (cartridge ID without media type and region) of the cartridges
/// with a 16 Kbit EEPROM.
#[rustfmt::skip]
const EEPROM_16K_GAMES: [[u8; 2]; 27] = [
    *b"3D", // Doraemon 3
    *b"B7", // Banjo-Tooie
    *b"CW", // Cruis'n World
    *b"CZ", // Custom Robo V2
    *b"D2", // Doraemon 2
    *b"D3", // Castlevania (the Japanese release)
    *b"D4", // Castlevania: Legacy of Darkness (the Japanese release)
    *b"D6", // Densha de Go! 64
    *b"DO", // Donkey Kong 64
    *b"DP", // Donkey Kong 64 (demo)
    *b"EP", // Star Wars Episode I: Racer
    *b"EV", // Neon Genesis Evangelion
    *b"FU", // Conker's Bad Fur Day
    *b"GT", // GT 64: Championship Edition
    *b"IM", // Ide Yousuke no Mahjong Juku
    *b"K4", // Kirby 64: The Crystal Shards
    *b"M8", // Mario Tennis
    *b"MV", // Mario Party 3
    *b"MX", // Excitebike 64
    *b"NB", // Kobe Bryant in NBA Courtside
    *b"NX", // Excitebike 64 (demo)
    *b"PD", // Perfect Dark
    *b"PP", // Parlor! Pro 64
    *b"R7", // Robot Ponkottsu 64
    *b"RZ", // Ridge Racer 64
    *b"UB", // PD Ultraman Battle Collection 64
    *b"YS", // Yoshi's Story
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_letter_decides_the_television() {
        let mut data = vec![0; 0x1000];
        data[0..4].copy_from_slice(&N64_ROM_MAGIC);
        for (letters, timing) in [
            (&b"EJBKN\0"[..], TimingMode::Ntsc),
            (&b"PDFISUXY"[..], TimingMode::Pal),
        ] {
            for &letter in letters {
                data[0x3E] = letter;
                let cartridge = Cartridge::load(&data).unwrap();
                assert_eq!(cartridge.timing(), timing, "{}", letter as char);
            }
        }
    }

    #[test]
    fn test_load_too_small() {
        let data = vec![0; 1024];
        assert!(Cartridge::load(&data).is_err());
    }

    #[test]
    fn test_detect_big_endian() {
        let mut data = vec![0; 0x1000];
        data[0..4].copy_from_slice(&N64_ROM_MAGIC);

        let cart = Cartridge::load(&data).unwrap();
        assert_eq!(cart.rom[0..4], N64_ROM_MAGIC);
    }

    #[test]
    fn test_detect_little_endian() {
        let mut data = vec![0; 0x1000];
        data[0..4].copy_from_slice(&[0x40, 0x12, 0x37, 0x80]);

        let cart = Cartridge::load(&data).unwrap();
        // Should be converted to big-endian
        assert_eq!(cart.rom[0..4], N64_ROM_MAGIC);
    }

    #[test]
    fn test_detect_middle_endian() {
        let mut data = vec![0; 0x1000];
        data[0..4].copy_from_slice(&[0x37, 0x80, 0x40, 0x12]);

        let cart = Cartridge::load(&data).unwrap();
        // Should be converted to big-endian
        assert_eq!(cart.rom[0..4], N64_ROM_MAGIC);
    }

    /// A homebrew ROM with another bus latency in its first word.
    #[test]
    fn test_other_latency() {
        for first in [
            [0x80, 0x37, 0x12, 0x41],
            [0x41, 0x12, 0x37, 0x80],
            [0x37, 0x80, 0x41, 0x12],
        ] {
            let mut data = vec![0; 0x1000];
            data[0..4].copy_from_slice(&first);
            assert!(is_n64_rom(&data));
            let cart = Cartridge::load(&data).unwrap();
            assert_eq!(cart.rom[0..4], [0x80, 0x37, 0x12, 0x41]);
        }
        assert!(!is_n64_rom(&[0x80, 0x37, 0x13, 0x40]));
        assert!(!is_n64_rom(&[0x80]));
    }

    #[test]
    fn test_read_rom() {
        let mut data = vec![0; 0x1000];
        data[0..4].copy_from_slice(&N64_ROM_MAGIC);
        data[4] = 0x42;

        let cart = Cartridge::load(&data).unwrap();
        assert_eq!(cart.read(4), 0x42);
    }

    #[test]
    fn test_read_out_of_bounds() {
        let mut data = vec![0; 0x1000];
        data[0..4].copy_from_slice(&N64_ROM_MAGIC);

        let cart = Cartridge::load(&data).unwrap();
        assert_eq!(cart.read(0x10000), 0);
    }

    #[test]
    fn test_save_type_from_header() {
        let save_type = |id: &[u8; 4], version: u8| {
            let mut data = vec![0u8; 0x1000];
            data[0..4].copy_from_slice(&N64_ROM_MAGIC);
            data[0x3B..0x3F].copy_from_slice(id);
            data[0x3F] = version;
            let cart = Cartridge::load(&data).unwrap();
            assert_eq!(cart.game_id(), *id);
            cart.save_type()
        };
        assert_eq!(save_type(b"NDOE", 0), SaveType::Eeprom16K);
        assert_eq!(save_type(b"NSME", 0), SaveType::Unknown);
        assert_eq!(save_type(b"NSME", 0x51), SaveType::Unknown);
        assert_eq!(save_type(b"NED\0", 0x51), SaveType::FlashRam);
        assert_eq!(save_type(b"NED\0", 0x02), SaveType::None);
    }

    #[test]
    fn test_save_type_from_size() {
        assert_eq!(SaveType::from_size(512), Some(SaveType::Eeprom4K));
        assert_eq!(SaveType::from_size(2048), Some(SaveType::Eeprom16K));
        assert_eq!(SaveType::from_size(32768), Some(SaveType::Sram));
        assert_eq!(SaveType::from_size(98304), Some(SaveType::Sram768K));
        assert_eq!(SaveType::from_size(131072), Some(SaveType::FlashRam));
        assert_eq!(SaveType::from_size(100), None);
    }
}
