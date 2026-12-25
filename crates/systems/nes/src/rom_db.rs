//! NES ROM Database
//!
//! This module provides a database of known NES ROMs with incorrect or missing header information.
//! The database allows overriding the mapper number and mirroring mode based on the ROM's CRC32 checksum.
//!
//! ## Use Cases
//!
//! - ROMs with corrupted iNES headers (e.g., DiskDude! corruption)
//! - ROMs with incorrect mapper assignments in the header
//! - ROMs with incorrect mirroring flags in the header
//! - Homebrew ROMs that don't follow iNES conventions
//!
//! ## Database Format
//!
//! Each entry in the database contains:
//! - CRC32 checksum of the ROM file (including header)
//! - Optional mapper number override
//! - Optional mirroring mode override
//! - Optional board name for documentation purposes
//!
//! ## Adding Entries
//!
//! To add a new ROM to the database:
//! 1. Calculate the CRC32 of the entire ROM file (including header)
//! 2. Determine the correct mapper and mirroring from hardware documentation
//! 3. Add an entry to the `ROM_DATABASE` array
//!
//! Example:
//! ```rust,ignore
//! RomDbEntry::new(
//!     0x12345678,                      // CRC32 of full ROM file
//!     Some(4),                          // Override to mapper 4 (MMC3)
//!     Some(Mirroring::Horizontal),      // Override to horizontal mirroring
//!     None,                             // No timing override
//!     Some("TLSROM"),                   // Board type (optional, for documentation)
//! ),
//! ```
//!
//! ## References
//!
//! - NESdev Wiki: https://www.nesdev.org/wiki/NES_2.0
//! - BootGod's Database: http://bootgod.dyndns.org:7777/
//! - NesCartDB: https://nescartdb.com/

use crate::cartridge::Mirroring;
use emu_core::apu::TimingMode;

/// ROM database entry containing override information for a specific ROM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RomDbEntry {
    /// CRC32 checksum of the entire ROM file (including iNES header)
    pub crc32: u32,
    /// Optional mapper number override (if None, use header value)
    pub mapper: Option<u16>,
    /// Optional mirroring mode override (if None, use header value)
    pub mirroring: Option<Mirroring>,
    /// Optional timing mode override (if None, use header value)
    /// Many European ROMs in iNES 1.0 format don't set the PAL flag in byte 9,
    /// causing them to be misdetected as NTSC. This field allows correcting that.
    pub timing: Option<TimingMode>,
    /// Optional board name for documentation purposes
    pub board: Option<&'static str>,
}

impl RomDbEntry {
    /// Create a new database entry with all fields
    ///
    /// This method is used when populating the ROM database with known ROMs.
    /// It's currently unused because the database is empty, but will be needed
    /// when adding actual ROM entries.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// RomDbEntry::new(
    ///     0x12345678,                      // CRC32 of full ROM file
    ///     Some(4),                          // Override to mapper 4 (MMC3)
    ///     Some(Mirroring::Horizontal),      // Override to horizontal mirroring
    ///     None,                             // No timing override
    ///     Some("TLSROM"),                   // Board type (optional)
    /// )
    /// ```
    pub const fn new(
        crc32: u32,
        mapper: Option<u16>,
        mirroring: Option<Mirroring>,
        timing: Option<TimingMode>,
        board: Option<&'static str>,
    ) -> Self {
        Self {
            crc32,
            mapper,
            mirroring,
            timing,
            board,
        }
    }
}

/// ROM database containing known ROMs with override information.
///
/// This is a static array to avoid heap allocations and enable compile-time verification.
/// Entries are sorted by CRC32 for potential binary search optimization in the future.
static ROM_DATABASE: &[RomDbEntry] = &[
    // Bad Dudes (USA) - MMC3/TLROM board with horizontal mirroring
    // Some dumps have corrupted headers that may misidentify mapper or mirroring
    RomDbEntry::new(
        0x161D717B,                  // CRC32 of full ROM file
        Some(4),                     // Override to mapper 4 (MMC3)
        Some(Mirroring::Horizontal), // TLROM uses horizontal mirroring
        None,                        // No timing override
        Some("TLROM"),               // Board type
    ),
    // Dragon Ninja (Japan) - Same game as Bad Dudes, MMC3/TLROM
    RomDbEntry::new(
        0x2A7D3ADF,                  // CRC32 of full ROM file
        Some(4),                     // Override to mapper 4 (MMC3)
        Some(Mirroring::Horizontal), // TLROM uses horizontal mirroring
        None,                        // No timing override
        Some("TLROM"),               // Board type
    ),
    // Dragon Ninja (Japan, Rev A) - Revised version, MMC3/TLROM
    RomDbEntry::new(
        0x2AE535CA,                  // CRC32 of full ROM file
        Some(4),                     // Override to mapper 4 (MMC3)
        Some(Mirroring::Horizontal), // TLROM uses horizontal mirroring
        None,                        // No timing override
        Some("TLROM"),               // Board type
    ),
    // Bad Dudes vs Dragon Ninja (Europe) - MMC3/TLROM
    RomDbEntry::new(
        0x8C252AC4,                  // CRC32 of full ROM file
        Some(4),                     // Override to mapper 4 (MMC3)
        Some(Mirroring::Horizontal), // TLROM uses horizontal mirroring
        Some(TimingMode::Pal),       // European release - PAL timing
        Some("TLROM"),               // Board type
    ),
    // Aladdin (Europe) - AxROM/AOROM with CHR-RAM
    // iNES 1.0 header byte 9 does not set PAL flag, causing NTSC misdetection.
    // Running with NTSC timing (20 VBlank scanlines) doesn't give enough time
    // for the game's CHR-RAM uploads during VBlank, breaking gameplay graphics.
    // PAL timing (70 VBlank scanlines) is required for correct operation.
    RomDbEntry::new(
        0xDCD55BEC,            // CRC32 of full ROM file
        None,                  // Use header mapper (7 - AxROM)
        None, // Use default mirroring (SingleScreenLower via get_initial_mirroring)
        Some(TimingMode::Pal), // Override to PAL timing
        Some("AOROM"), // Board type
    ),
];

/// Database keyed by the CRC32 of the ROM data alone (PRG-ROM followed by
/// CHR-ROM, no header or trainer), the same checksum No-Intro and the NES 2.0
/// header database use. Unlike `ROM_DATABASE` it still matches when the header
/// is wrong, which is exactly the case these overrides exist for, so new
/// entries should go here.
static ROM_DATA_DATABASE: &[RomDbEntry] = &[
    // Bee 52 (USA) (Unl) - Camerica BF9093, mirroring hardwired to vertical.
    // Common dumps carry a horizontal header (byte 6 = $70); the verified dump
    // is identical except for byte 6 = $71. The game picks its boot path by
    // testing nametable mirroring: with horizontal mirroring it skips the
    // Camerica splash and draws the title credits with the wrong pattern table.
    RomDbEntry::new(
        0x6C93377C,                // CRC32 of PRG-ROM (64 KB, CHR-RAM board)
        Some(71),                  // Camerica
        Some(Mirroring::Vertical), // Hardwired on the BF9093 board
        None,                      // No timing override
        Some("BF9093"),            // Board type
    ),
    // Micro Machines (USA) (Unl) - same board and same header error ($70 for
    // $71). The race scrolls sideways over two nametables and waits for a
    // sprite 0 hit on a tile of the right one, so with horizontal mirroring
    // the hit never comes and the first race freezes (issue #584).
    RomDbEntry::new(
        0x9235B57B,                // CRC32 of PRG-ROM (256 KB, CHR-RAM board)
        Some(71),                  // Camerica
        Some(Mirroring::Vertical), // Hardwired on the board
        None,                      // No timing override
        Some("BF9093"),            // Board type
    ),
];

/// Calculate CRC32 checksum of the ROM data without header: PRG-ROM followed
/// by CHR-ROM.
pub fn calculate_data_crc32(prg_rom: &[u8], chr_rom: &[u8]) -> u32 {
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(prg_rom);
    hasher.update(chr_rom);
    hasher.finalize()
}

/// Look up a ROM in the header-independent database by the CRC32 of its
/// PRG-ROM + CHR-ROM data (see [`calculate_data_crc32`]).
pub fn lookup_rom_data(crc32: u32) -> Option<&'static RomDbEntry> {
    ROM_DATA_DATABASE.iter().find(|entry| entry.crc32 == crc32)
}

/// Calculate CRC32 checksum of ROM data.
///
/// This includes the entire ROM file, including the iNES header.
///
/// # Arguments
///
/// * `data` - The complete ROM file data (header + PRG + CHR)
///
/// # Returns
///
/// The CRC32 checksum as a 32-bit unsigned integer.
pub fn calculate_crc32(data: &[u8]) -> u32 {
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(data);
    hasher.finalize()
}

/// Look up a ROM in the database by its CRC32 checksum.
///
/// # Arguments
///
/// * `crc32` - The CRC32 checksum of the ROM file
///
/// # Returns
///
/// An `Option` containing a reference to the database entry if found, or `None` if not found.
pub fn lookup_rom(crc32: u32) -> Option<&'static RomDbEntry> {
    ROM_DATABASE.iter().find(|entry| entry.crc32 == crc32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_data_crc_lookup_ignores_header() {
        let prg = vec![0x5Au8; 0x4000];
        let chr = vec![0xA5u8; 0x2000];
        let crc = calculate_data_crc32(&prg, &chr);
        // Same as hashing the concatenated data
        let mut joined = prg.clone();
        joined.extend_from_slice(&chr);
        assert_eq!(crc, calculate_crc32(&joined));
        // Bee 52 is found by its data CRC alone
        let e = lookup_rom_data(0x6C93377C).expect("Bee 52 entry");
        assert_eq!(e.mapper, Some(71));
        assert_eq!(e.mirroring, Some(Mirroring::Vertical));
        // and so is Micro Machines
        let e = lookup_rom_data(0x9235B57B).expect("Micro Machines entry");
        assert_eq!(e.mapper, Some(71));
        assert_eq!(e.mirroring, Some(Mirroring::Vertical));
    }

    #[test]
    fn test_crc32_calculation() {
        // Test with a known CRC32 value
        // "NES\x1A" is the iNES header magic
        let test_data = b"NES\x1A";
        let crc = calculate_crc32(test_data);

        // Verify the CRC is calculated (non-zero for this input)
        assert_ne!(crc, 0);

        // Verify consistency - same input should give same output
        let crc2 = calculate_crc32(test_data);
        assert_eq!(crc, crc2);
    }

    #[test]
    fn test_crc32_different_data() {
        // Different data should give different CRC32 values
        let data1 = b"NES\x1A\x01\x01\x00\x00";
        let data2 = b"NES\x1A\x02\x01\x00\x00";

        let crc1 = calculate_crc32(data1);
        let crc2 = calculate_crc32(data2);

        assert_ne!(crc1, crc2);
    }

    #[test]
    fn test_lookup_rom_not_found() {
        // Looking up a non-existent CRC32 should return None
        let result = lookup_rom(0xDEADBEEF);
        assert!(result.is_none());
    }

    #[test]
    fn test_lookup_rom_found() {
        // Verify that an existing entry can be found by its CRC32.
        // Using ROM_DATABASE[0] keeps the test database-agnostic — it does not
        // hardcode any specific game's CRC and won't break if entries are reordered.
        assert!(!ROM_DATABASE.is_empty());

        let first_entry = &ROM_DATABASE[0];
        let result = lookup_rom(first_entry.crc32);
        assert!(result.is_some());
        let entry = result.unwrap();
        assert_eq!(entry.crc32, first_entry.crc32);
        assert_eq!(entry.mapper, first_entry.mapper);
        assert_eq!(entry.mirroring, first_entry.mirroring);
        assert_eq!(entry.timing, first_entry.timing);
        assert_eq!(entry.board, first_entry.board);
    }

    #[test]
    fn test_rom_db_entry_creation() {
        // Test creating a database entry
        let entry = RomDbEntry::new(
            0x12345678,
            Some(4),
            Some(Mirroring::Horizontal),
            None,
            Some("TEST"),
        );

        assert_eq!(entry.crc32, 0x12345678);
        assert_eq!(entry.mapper, Some(4));
        assert_eq!(entry.mirroring, Some(Mirroring::Horizontal));
        assert_eq!(entry.timing, None);
        assert_eq!(entry.board, Some("TEST"));
    }

    #[test]
    fn test_rom_db_entry_optional_fields() {
        // Test creating an entry with only CRC32 (no overrides)
        let entry = RomDbEntry::new(0xABCDEF00, None, None, None, None);

        assert_eq!(entry.crc32, 0xABCDEF00);
        assert_eq!(entry.mapper, None);
        assert_eq!(entry.mirroring, None);
        assert_eq!(entry.timing, None);
        assert_eq!(entry.board, None);
    }
}
