/// ROM detection and system selection
use emu_atari2600::cartridge::is_common_size as is_atari_2600_size;
use std::error::Error;
use std::fmt;

/// Standard floppy disk image sizes in bytes.
///
/// Re-exported from `emu_pc` so the GUI and the PC mount validation use a
/// single authoritative list and can never drift apart.
use emu_pc::is_floppy_size;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::upper_case_acronyms)]
pub enum SystemType {
    NES,
    GameBoy,
    GBA,
    Atari2600,
    PC,
    PC64,
    SNES,
    N64,
    SMS,
    GameGear,
    Chip8,
    ColecoVision,
    SG1000,
    SC3000,
    MSX,
    MSX2,
    PS1,
    Saturn,
    GameAndWatch,
    Atari5200,
    Atari800,
    Atari7800,
    MegaDrive,
    PcEngine,
    C64,
    NDS,
    Starling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Console,
    Handheld,
    Computer,
    /// Made-up machines
    Other,
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Console, Self::Handheld, Self::Computer, Self::Other];

    pub fn name(self) -> &'static str {
        match self {
            Self::Console => "Consoles",
            Self::Handheld => "Handhelds",
            Self::Computer => "Computers",
            Self::Other => "Other",
        }
    }
}

impl SystemType {
    pub const ALL: [Self; 27] = [
        Self::NES,
        Self::GameBoy,
        Self::GBA,
        Self::NDS,
        Self::Atari2600,
        Self::Atari5200,
        Self::Atari800,
        Self::Atari7800,
        Self::PC,
        Self::PC64,
        Self::SNES,
        Self::N64,
        Self::SMS,
        Self::GameGear,
        Self::SG1000,
        Self::SC3000,
        Self::MSX,
        Self::MSX2,
        Self::MegaDrive,
        Self::PcEngine,
        Self::PS1,
        Self::Saturn,
        Self::ColecoVision,
        Self::C64,
        Self::Chip8,
        Self::GameAndWatch,
        Self::Starling,
    ];

    /// Name for the user, also in the menus
    pub fn name(self) -> &'static str {
        match self {
            Self::NES => "NES",
            Self::GameBoy => "Game Boy",
            Self::GBA => "GBA",
            Self::Atari2600 => "Atari 2600",
            Self::Atari5200 => "Atari 5200",
            Self::Atari800 => "Atari 8-bit",
            Self::Atari7800 => "Atari 7800",
            Self::PC => "PC",
            Self::PC64 => "PC (64-bit)",
            Self::SNES => "SNES",
            Self::N64 => "N64",
            Self::SMS => "SMS",
            Self::GameGear => "Game Gear",
            Self::SG1000 => "SG-1000",
            Self::SC3000 => "SC-3000",
            Self::MSX => "MSX",
            Self::MSX2 => "MSX2",
            Self::MegaDrive => "Mega Drive",
            Self::PcEngine => "PC Engine",
            Self::PS1 => "PS1",
            Self::Saturn => "Saturn",
            Self::ColecoVision => "ColecoVision",
            Self::C64 => "C64",
            Self::Chip8 => "CHIP-8",
            Self::GameAndWatch => "Game & Watch",
            Self::NDS => "Nintendo DS",
            Self::Starling => "Starling-16",
        }
    }

    /// Full name
    pub fn description(self) -> &'static str {
        match self {
            Self::NES => "Nintendo Entertainment System",
            Self::GameBoy => "Game Boy / Game Boy Color",
            Self::GBA => "Game Boy Advance",
            Self::Atari2600 => "Atari 2600",
            Self::Atari5200 => "Atari 5200 SuperSystem",
            Self::Atari7800 => "Atari 7800 ProSystem",
            Self::Atari800 => "Atari 400/800, XL and XE home computers",
            Self::SMS => "Sega Master System",
            Self::GameGear => "Sega Game Gear",
            Self::MegaDrive => "Sega Mega Drive / Genesis",
            Self::PcEngine => "PC Engine / TurboGrafx-16 and SuperGrafx",
            Self::Saturn => "Sega Saturn",
            Self::C64 => "Commodore 64",
            Self::ColecoVision => "ColecoVision",
            Self::SG1000 => "Sega SG-1000",
            Self::SC3000 => "Sega SC-3000 home computer",
            Self::MSX => "MSX home computer",
            Self::MSX2 => "MSX2 home computer",
            Self::Chip8 => "CHIP-8 / Super-CHIP / XO-CHIP",
            Self::GameAndWatch => "Nintendo Game & Watch and other LCD handhelds (Sharp SM5xx)",
            Self::SNES => "Super Nintendo Entertainment System",
            Self::N64 => "Nintendo 64",
            Self::PS1 => "Sony PlayStation",
            Self::PC => "IBM PC/XT Compatible",
            Self::PC64 => "PC of today for 64-bit systems, in development",
            Self::NDS => "Nintendo DS",
            Self::Starling => {
                "Preview of a made-up console. Its games may need changes in later versions"
            }
        }
    }

    pub fn kind(self) -> Kind {
        match self {
            Self::GameBoy | Self::GBA | Self::NDS | Self::GameGear | Self::GameAndWatch => {
                Kind::Handheld
            }
            Self::PC
            | Self::PC64
            | Self::C64
            | Self::Atari800
            | Self::SC3000
            | Self::MSX
            | Self::MSX2
            | Self::Chip8 => Kind::Computer,
            Self::Starling => Kind::Other,
            _ => Kind::Console,
        }
    }

    /// Name in project files and on the command line
    pub fn id(self) -> &'static str {
        match self {
            Self::NES => "nes",
            Self::GameBoy => "gameboy",
            Self::GBA => "gba",
            Self::Atari2600 => "atari2600",
            Self::Atari5200 => "atari5200",
            Self::Atari800 => "atari800",
            Self::Atari7800 => "atari7800",
            Self::PC => "pc",
            Self::PC64 => "pc64",
            Self::SNES => "snes",
            Self::N64 => "n64",
            Self::SMS => "sms",
            Self::GameGear => "gamegear",
            Self::SG1000 => "sg1000",
            Self::SC3000 => "sc3000",
            Self::MSX => "msx",
            Self::MSX2 => "msx2",
            Self::MegaDrive => "megadrive",
            Self::PcEngine => "pcengine",
            Self::PS1 => "ps1",
            Self::Saturn => "saturn",
            Self::ColecoVision => "colecovision",
            Self::C64 => "c64",
            Self::Chip8 => "chip8",
            Self::GameAndWatch => "gameandwatch",
            Self::NDS => "nds",
            Self::Starling => "starling16",
        }
    }

    /// The system with a [`name`](Self::name), an [`id`](Self::id) or another
    /// common name, in any case and with or without spaces.
    pub fn from_name(name: &str) -> Option<Self> {
        let id: String = name
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        Some(match id.as_str() {
            "gb" => Self::GameBoy,
            "gameboyadvance" => Self::GBA,
            "atari" => Self::Atari2600,
            "atari52" => Self::Atari5200,
            "atari78" => Self::Atari7800,
            "atari8bit" | "atari400" | "atari800xl" | "atarixl" | "atari130xe" | "atarixe" => {
                Self::Atari800
            }
            "pc64bit" => Self::PC64,
            "gg" => Self::GameGear,
            "genesis" | "md" | "gen" => Self::MegaDrive,
            "pce" | "tg16" | "turbografx" | "turbografx16" | "sgx" | "supergrafx" => Self::PcEngine,
            "segasaturn" => Self::Saturn,
            "commodore64" => Self::C64,
            "gamewatch" | "gw" => Self::GameAndWatch,
            "ds" | "nintendods" => Self::NDS,
            "starling" => Self::Starling,
            id => return Self::ALL.into_iter().find(|system| system.id() == id),
        })
    }
}

#[derive(Debug)]
pub struct UnsupportedRomError {
    pub reason: String,
}

impl fmt::Display for UnsupportedRomError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Unsupported ROM: {}", self.reason)
    }
}

impl Error for UnsupportedRomError {}

/// Whether an image with an Atari `CART` header is for the 5200; `None` without
/// the header.
fn cart_header_is_5200(data: &[u8]) -> Option<bool> {
    let kind = data.strip_prefix(b"CART")?.first_chunk::<4>()?;
    Some(matches!(
        u32::from_be_bytes(*kind),
        4 | 6 | 7 | 16 | 19 | 20 | 71..=74 | 159
    ))
}

/// Whether a headerless image is an Atari 5200 cartridge.
///
/// The start vector must point into the cartridge, and the code must access
/// the registers of GTIA ($C0xx), ANTIC ($D4xx) and POKEY ($E8xx) with absolute
/// addresses. No other system with raw images of these sizes has them there: on
/// the Atari 2600, everything above $1FFF is a mirror.
fn is_atari_5200_rom(data: &[u8]) -> bool {
    let kb = data.len() / 1024;
    if !data.len().is_multiple_of(1024)
        || !matches!(kb, 4 | 8 | 16 | 32 | 40 | 64 | 128 | 256 | 512)
    {
        return false;
    }
    let vector = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
    // Bounty Bob dumps can have the fixed bank first
    let has_start = (0x4000..0xBFFE).contains(&vector(data.len() - 2))
        || kb == 40 && (0x4000..0xBFFE).contains(&vector(0x1FFE));
    // Loads and stores of the first 32 registers
    let accesses = data
        .windows(3)
        .filter(|op| {
            matches!(op[0], 0x8C | 0x8D | 0x8E | 0x9D | 0xAD)
                && op[1] < 0x20
                && matches!(op[2], 0xC0 | 0xD4 | 0xE8)
        })
        .count();
    // Random data has one match in 35 KB
    has_start && accesses >= 5 + kb / 8
}

/// Whether a headerless image is a cartridge with 8 or 16 KB for the Atari
/// 400/800, XL or XE.
///
/// The OS looks for a zero byte before the end and finds the addresses to start
/// at next to it. The code must access GTIA ($D0xx), POKEY ($D2xx) or the PIA
/// ($D3xx).
fn is_atari_800_rom(data: &[u8]) -> bool {
    if !matches!(data.len(), 0x2000 | 0x4000) {
        return false;
    }
    let end = data.len();
    let first = 0xC000 - end;
    let is_inside = |at: usize| {
        let vector = u16::from_le_bytes([data[at], data[at + 1]]) as usize;
        (first..0xBFFA).contains(&vector)
    };
    let accesses = |pages: [u8; 3]| {
        let is_access = |op: &&[u8]| {
            matches!(op[0], 0x8C | 0x8D | 0x8E | 0x9D | 0xAD)
                && op[1] < 0x20
                && pages.contains(&op[2])
        };
        data.windows(3).filter(is_access).count()
    };
    // The 5200 has the same chips, but only ANTIC at the same address
    let computer = accesses([0xD0, 0xD2, 0xD3]);
    data[end - 4] == 0
        && is_inside(end - 6)
        && is_inside(end - 2)
        && computer >= 4
        && computer > accesses([0xC0, 0xE8, 0xE8])
}

/// ColecoVision cartridges start with one of two marks, which tell the BIOS whether to
/// show its title, and have the address of the program at 800Ah.
///
/// Reference: "ColecoVision Coding Guide", cartridge header
fn is_colecovision_rom(data: &[u8]) -> bool {
    matches!(data, [0xAA, 0x55, ..] | [0x55, 0xAA, ..])
        && (0x1000..=0x8000).contains(&data.len())
        && data[11] & 0x80 != 0
}

/// Archives that are not opened, which could be taken for the ROM of a small system
fn check_archive(data: &[u8]) -> Result<(), UnsupportedRomError> {
    let kind = match data {
        [b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C, ..] => "7z",
        [b'R', b'a', b'r', b'!', 0x1A, 0x07, ..] => "RAR",
        _ => return Ok(()),
    };
    let reason = format!("{kind} archives are not supported. Unpack it, or make a zip archive");
    Err(UnsupportedRomError { reason })
}

/// Detect ROM type with file extension hint and optional preferred system
/// This function first checks the file extension for unambiguous cases (like .ch8 for CHIP-8),
/// then uses the preferred system for ambiguous extensions (like .bin),
/// and finally falls back to content-based detection
pub fn detect_rom_type_with_extension(
    data: &[u8],
    extension: Option<&str>,
    preferred_system: Option<SystemType>,
) -> Result<SystemType, UnsupportedRomError> {
    check_archive(data)?;
    if is_saturn_disc(data) {
        return Ok(SystemType::Saturn);
    }
    if is_pc_engine_disc(data) {
        return Ok(SystemType::PcEngine);
    }
    // Atari CART container: the type tells the machine
    if let Some(is_5200) = cart_header_is_5200(data) {
        return Ok(if is_5200 {
            SystemType::Atari5200
        } else {
            SystemType::Atari800
        });
    }
    // Tapes for the Atari computers and for the MSX have the same extension
    if emu_atari800::tape::is_tape(data) || emu_atari800::disk::is_atr(data) {
        return Ok(SystemType::Atari800);
    }

    if emu_atari7800::cartridge::has_header(data) {
        return Ok(SystemType::Atari7800);
    }

    // Check file extension first for unambiguous cases
    // CHIP-8 files (.ch8, .c8) have no header and overlap in size with PC COM files
    if let Some(ext) = extension {
        let ext_lower = ext.to_lowercase();
        match ext_lower.as_str() {
            "ch8" | "c8" => return Ok(SystemType::Chip8),
            "gw" | "gnw" | "mgw" => return Ok(SystemType::GameAndWatch),
            "zip" => {
                return if emu_gameandwatch::mame::is_set(data) {
                    Ok(SystemType::GameAndWatch)
                } else {
                    Err(UnsupportedRomError {
                        reason: "not a ROM set for a Game & Watch".to_string(),
                    })
                };
            }
            "nds" => return Ok(SystemType::NDS),
            "s16" => return Ok(SystemType::Starling),
            "a52" => return Ok(SystemType::Atari5200),
            "a78" => return Ok(SystemType::Atari7800),
            "md" | "gen" | "smd" => return Ok(SystemType::MegaDrive),
            "pce" | "sgx" => return Ok(SystemType::PcEngine),
            "prg" | "p00" | "crt" | "d64" | "g64" | "t64" | "tap" => return Ok(SystemType::C64),
            "nes" | "unf" | "unif" => {
                // For these extensions, still verify it has the header
                if emu_nes::is_cartridge(data) {
                    return Ok(SystemType::NES);
                }
                // If no header, fall through to content detection
            }
            "gb" | "gbc" => {
                // Unlicensed games can have a logo of their own, so the header is enough
                if data.len() >= 0x150 {
                    return Ok(SystemType::GameBoy);
                }
                // Fall through to content detection
            }
            "gba" | "agb" => {
                return Ok(SystemType::GBA);
            }
            "sms" => {
                // Prefer SMS for .sms extension even without header
                return Ok(SystemType::SMS);
            }
            "gg" => {
                // Game Gear cartridge
                return Ok(SystemType::GameGear);
            }
            "col" => {
                // ColecoVision cartridge
                return Ok(SystemType::ColecoVision);
            }
            "xex" | "atr" | "xfd" => return Ok(SystemType::Atari800),
            // DOS programs do not begin with $FFFF
            "com" | "exe" | "obx" if emu_atari800::program::is_program(data) => {
                return Ok(SystemType::Atari800);
            }
            "sg" => return Ok(SystemType::SG1000),
            "sc" => return Ok(SystemType::SC3000),
            "mx1" | "cas" | "dsk" | "di1" => return Ok(SystemType::MSX),
            "mx2" => return Ok(SystemType::MSX2),
            // An MSX2 runs the cartridges of both
            "rom" | "bin" if is_msx_rom(data) => {
                return Ok(match preferred_system {
                    Some(SystemType::MSX) => SystemType::MSX,
                    _ => SystemType::MSX2,
                });
            }
            "a26" => {
                return Ok(SystemType::Atari2600);
            }
            "bin" | "iso" | "img" | "ima" | "vhd" => {
                // Check for PS1 BIOS first (512KB .bin files)
                if is_ps1_bios(data) {
                    return Ok(SystemType::PS1);
                }
                // Check for PS1 disc image
                if is_ps1_disc_image(data) {
                    return Ok(SystemType::PS1);
                }
                // .img and .ima are PC disk image extensions: detect floppy/hard-drive sizes
                if matches!(ext_lower.as_str(), "img" | "ima") {
                    if is_floppy_size(data.len()) {
                        return Ok(SystemType::PC);
                    }
                    // Hard drive: >= 1 MB and not a recognised floppy size
                    if data.len() >= 1024 * 1024 {
                        return Ok(SystemType::PC);
                    }
                }
                // .vhd is a PC virtual hard drive format (Virtual PC / VirtualBox)
                if ext_lower == "vhd" && data.len() >= 1024 * 1024 {
                    return Ok(SystemType::PC);
                }
                // .iso that is not a PS1 image is treated as a PC CD-ROM image
                // (minimum 32 KB for ISO 9660 system area, already checked PS1 above)
                if ext_lower == "iso" && data.len() >= 32 * 1024 {
                    return Ok(SystemType::PC);
                }
                if emu_atari7800::cartridge::has_signature(data) {
                    return Ok(SystemType::Atari7800);
                }
                if is_colecovision_rom(data) {
                    return Ok(SystemType::ColecoVision);
                }
                if emu_atari2600::cartridge::has_signature(data) {
                    return Ok(SystemType::Atari2600);
                }
                if is_atari_800_rom(data) {
                    return Ok(SystemType::Atari800);
                }
                if is_atari_5200_rom(data) {
                    return Ok(SystemType::Atari5200);
                }
                // For .bin extension (ambiguous), use preferred system if provided
                if let Some(preferred) = preferred_system {
                    // Validate the size matches the preferred system's expectations
                    match preferred {
                        SystemType::Atari5200 => {
                            if matches!(
                                data.len() / 1024,
                                4 | 8 | 16 | 32 | 40 | 64 | 128 | 256 | 512
                            ) && data.len().is_multiple_of(1024)
                            {
                                return Ok(SystemType::Atari5200);
                            }
                        }
                        SystemType::Atari2600 => {
                            if is_atari_2600_size(data.len())
                                || (data.len() <= 512 * 1024 && data.len().is_multiple_of(2048))
                            {
                                return Ok(SystemType::Atari2600);
                            }
                        }
                        SystemType::GameBoy => {
                            // Check for Game Boy logo
                            if data.len() >= 0x150 {
                                let logo_start = &data[0x104..0x108];
                                if logo_start == [0xCE, 0xED, 0x66, 0x66] {
                                    return Ok(SystemType::GameBoy);
                                }
                            }
                        }
                        SystemType::SNES => {
                            // SNES ROMs are power-of-2 sizes
                            let header_offset = if data.len() % 1024 == 512 { 512 } else { 0 };
                            let rom_size = data.len() - header_offset;
                            if rom_size >= 0x8000
                                && rom_size.is_power_of_two()
                                && rom_size <= 0x400000
                            {
                                return Ok(SystemType::SNES);
                            }
                        }
                        SystemType::N64 => {
                            // N64 has magic bytes, check those
                            if emu_n64::is_n64_rom(data) {
                                return Ok(SystemType::N64);
                            }
                        }
                        _ => {
                            // For other systems, fall through to content detection
                        }
                    }
                }
                // If no preferred system or validation failed, check Atari first (common .bin use)
                if is_atari_2600_size(data.len()) {
                    return Ok(SystemType::Atari2600);
                }
                // Fall through to content detection
            }
            "smc" | "sfc" => {
                // Prefer SNES for .smc/.sfc extensions
                return Ok(SystemType::SNES);
            }
            "z64" | "n64" | "v64" => {
                // Prefer N64 for these extensions
                return Ok(SystemType::N64);
            }
            "com" => {
                // PC COM executable
                return Ok(SystemType::PC);
            }
            "exe" => {
                // Could be PC EXE or PS-X EXE
                if data.len() >= 8 && &data[0..8] == b"PS-X EXE" {
                    return Ok(SystemType::PS1);
                }
                return Ok(SystemType::PC);
            }
            "psexe" | "psx" | "cue" => {
                return Ok(SystemType::PS1);
            }
            _ => {
                if emu_atari7800::cartridge::has_signature(data) {
                    return Ok(SystemType::Atari7800);
                }
                if is_colecovision_rom(data) {
                    return Ok(SystemType::ColecoVision);
                }
                if is_atari_800_rom(data) {
                    return Ok(SystemType::Atari800);
                }
                if is_atari_5200_rom(data) {
                    return Ok(SystemType::Atari5200);
                }
                // Unknown extension - use preferred system if provided
                if let Some(preferred) = preferred_system {
                    // For unknown extensions, trust the preferred system
                    // but still do basic validation
                    match preferred {
                        SystemType::NES => {
                            if emu_nes::is_cartridge(data) {
                                return Ok(SystemType::NES);
                            }
                        }
                        SystemType::GameBoy => {
                            if data.len() >= 0x150 {
                                let logo_start = &data[0x104..0x108];
                                if logo_start == [0xCE, 0xED, 0x66, 0x66] {
                                    return Ok(SystemType::GameBoy);
                                }
                            }
                        }
                        SystemType::N64 => {
                            if emu_n64::is_n64_rom(data) {
                                return Ok(SystemType::N64);
                            }
                        }
                        // For other preferred systems, just return them
                        // (they don't have strict headers we can validate)
                        _ => return Ok(preferred),
                    }
                }
                // Fall through to content detection
            }
        }
    }

    // Fall back to content-based detection
    detect_rom_type(data)
}

pub fn detect_rom_type(data: &[u8]) -> Result<SystemType, UnsupportedRomError> {
    check_archive(data)?;
    // Check for Mega Drive / Genesis
    // "SEGA" string at offset 0x100 in the ROM header
    if data.len() >= 0x200 && &data[0x100..0x104] == b"SEGA" {
        return Ok(SystemType::MegaDrive);
    }

    if is_saturn_disc(data) {
        return Ok(SystemType::Saturn);
    }
    if emu_atari7800::cartridge::has_header(data) {
        return Ok(SystemType::Atari7800);
    }

    // Check for NES (iNES or UNIF format)
    if emu_nes::is_cartridge(data) {
        return Ok(SystemType::NES);
    }

    // Check for N64 (magic bytes)
    if emu_n64::is_n64_rom(data) {
        return Ok(SystemType::N64);
    }

    // Check for Game Boy (check BEFORE SNES due to overlapping size ranges)
    // Game Boy ROMs have a Nintendo logo at 0x104-0x133 and a header checksum at 0x14D
    if data.len() >= 0x150 {
        // Check for the Nintendo logo bytes (partial check for first few bytes)
        let logo_start = &data[0x104..0x108];
        // Standard GB/GBC logo starts with 0xCE 0xED 0x66 0x66
        if logo_start == [0xCE, 0xED, 0x66, 0x66] {
            return Ok(SystemType::GameBoy);
        }
    }

    // Check for Sega Master System (check BEFORE SNES due to overlapping size ranges)
    // SMS ROMs can have optional TMR SEGA header at 0x7FF0
    // Common sizes: 8KB to 512KB (power of 2, or with 512-byte header)
    if data.len() >= 0x7FF0 + 16 {
        // Check for TMR SEGA header
        let header_offset = if data.len() % 1024 == 512 { 512 } else { 0 };
        let sig_offset = header_offset + 0x7FF0;

        if sig_offset + 8 <= data.len() {
            let signature = &data[sig_offset..sig_offset + 8];
            if signature == b"TMR SEGA" {
                return Ok(SystemType::SMS);
            }
        }
    }

    if emu_atari7800::cartridge::has_signature(data) {
        return Ok(SystemType::Atari7800);
    }
    if is_colecovision_rom(data) {
        return Ok(SystemType::ColecoVision);
    }

    // Some Atari 2600 cartridges have a driver with a name
    if emu_atari2600::cartridge::has_signature(data) {
        return Ok(SystemType::Atari2600);
    }

    // Check for Atari 5200 (before SNES and Atari 2600, which go by size alone)
    if is_atari_800_rom(data) {
        return Ok(SystemType::Atari800);
    }
    if is_atari_5200_rom(data) {
        return Ok(SystemType::Atari5200);
    }

    // Also check common SMS ROM sizes (headerless) that don't overlap with common SNES sizes
    // SMS-specific sizes: 48KB is common for SMS, less so for SNES
    // We'll be conservative and only auto-detect SMS for sizes that are distinctly SMS
    if matches!(data.len(), 49152) {
        // 48KB is a common SMS size but not a standard SNES size
        return Ok(SystemType::SMS);
    }

    // Check for SNES (SMC header or size-based detection)
    // SNES ROMs are typically multiples of 32KB (with optional 512-byte SMC header)
    if data.len() >= 0x8000 {
        // Check for SMC header (512 bytes)
        let header_offset = if data.len() % 1024 == 512 { 512 } else { 0 };
        let rom_size = data.len() - header_offset;

        // SNES ROMs are typically 32KB, 64KB, 128KB, 256KB, 512KB, 1MB, 2MB, 4MB
        if rom_size >= 0x8000 && rom_size.is_power_of_two() && rom_size <= 0x400000 {
            // Additional validation: check for valid SNES header at known locations
            // LoROM: $7FC0-$7FFF, HiROM: $FFC0-$FFFF
            // For now, we'll accept any power-of-2 sized ROM >= 32KB as potentially SNES
            // This is a heuristic and may need refinement
            return Ok(SystemType::SNES);
        }
    }

    // Check for PS-X EXE
    if data.len() >= 8 && &data[0..8] == b"PS-X EXE" {
        return Ok(SystemType::PS1);
    }

    // Check for PS1 BIOS (512KB, contains "Sony Computer Entertainment")
    if is_ps1_bios(data) {
        return Ok(SystemType::PS1);
    }

    // Check for PS1 disc image (BIN/IMG format with CD sync pattern)
    if is_ps1_disc_image(data) {
        return Ok(SystemType::PS1);
    }

    // Check for DOS executable (MZ header)
    if data.len() >= 2 && &data[0..2] == b"MZ" {
        return Ok(SystemType::PC);
    }

    // Check for Atari 2600 FIRST (before CHIP-8 and COM files)
    // They have no header, so we detect by size and lack of other formats
    if is_atari_2600_size(data.len()) {
        return Ok(SystemType::Atari2600);
    }

    // Check for DOS COM file (no header, typically small)
    // COM files are 64KB or less and have no specific signature
    // Note: CHIP-8 files (.ch8, .c8) overlap in size range with COM files,
    // but are detected via file extension in the calling code (main.rs)
    // This function only does content-based detection, so small files default to PC/COM
    if data.len() <= 0xFF00 && data.len() >= 16 {
        return Ok(SystemType::PC);
    }

    // Try to provide a helpful error message
    if data.len() < 16 {
        return Err(UnsupportedRomError {
            reason: "File too small to be a valid ROM".to_string(),
        });
    }

    // Check if it might be a raw binary
    if data.len().is_multiple_of(1024) {
        return Err(UnsupportedRomError {
            reason: "Unrecognized ROM format. Supported formats: iNES (.nes), Game Boy (.gb/.gbc), GBA (.gba), Atari 2600 (.a26/.bin), Atari 5200 (.a52/.car/.bin), Atari 7800 (.a78), Atari 8-bit (.xex/.atr/.xfd/.cas/.car), DOS (.com/.exe), SNES (.smc/.sfc), N64 (.z64/.n64/.v64), SMS (.sms), Game Gear (.gg), CHIP-8 (.ch8/.c8), ColecoVision (.col), SG-1000 (.sg/.sc), MSX (.rom/.mx1/.mx2/.cas/.dsk), PS1 (.exe/.psexe/.cue/.chd/.bin/.iso), Saturn (.cue/.chd/.bin/.iso), Game & Watch (.gw/.gnw/.mgw)".to_string(),
        });
    }

    Err(UnsupportedRomError {
        reason: "Unknown ROM format. Supported formats: iNES (.nes), Game Boy (.gb/.gbc), GBA (.gba), Atari 2600 (.a26/.bin), Atari 5200 (.a52/.car/.bin), Atari 7800 (.a78), Atari 8-bit (.xex/.atr/.xfd/.cas/.car), DOS (.com/.exe), SNES (.smc/.sfc), N64 (.z64/.n64/.v64), SMS (.sms), Game Gear (.gg), CHIP-8 (.ch8/.c8), ColecoVision (.col), SG-1000 (.sg/.sc), MSX (.rom/.mx1/.mx2/.cas/.dsk), PS1 (.exe/.psexe/.cue/.chd/.bin/.iso), Saturn (.cue/.chd/.bin/.iso), Game & Watch (.gw/.gnw/.mgw)"
            .to_string(),
    })
}

/// Whether an image starts with the header of a Saturn disc. It is at the start
/// of the first sector, or behind the 16 bytes of its sync pattern and header.
pub fn is_saturn_disc(data: &[u8]) -> bool {
    const HARDWARE: &[u8] = b"SEGA SEGASATURN ";
    [0, 0x10]
        .iter()
        .any(|&start| data.get(start..).is_some_and(|d| d.starts_with(HARDWARE)))
}

/// Whether an image is the data track of a disc for the PC Engine, with sectors of
/// 2048 or 2352 bytes
pub fn is_pc_engine_disc(data: &[u8]) -> bool {
    [2048, 2352 + 0x10]
        .iter()
        .any(|&start| data.get(start..).is_some_and(is_pc_engine_sector))
}

/// Whether a sector is the second one of the data track of a disc for the PC Engine:
/// the program of the system card looks for the name of the console there.
pub fn is_pc_engine_sector(data: &[u8]) -> bool {
    data.get(0x20..)
        .is_some_and(|d| d.starts_with(b"PC Engine CD-ROM SYSTEM"))
}

/// Check if data is a PS1 BIOS ROM.
/// PS1 BIOS files are exactly 512KB and contain known Sony strings.
fn is_ps1_bios(data: &[u8]) -> bool {
    // Must be exactly 512KB
    if data.len() != 512 * 1024 {
        return false;
    }
    // Search for known BIOS strings
    let search_strings: &[&[u8]] = &[
        b"Sony Computer Entertainment",
        b"PlayStation",
        b"PS-X Realtime Kernel",
        b"System ROM Version",
    ];
    for needle in search_strings {
        if data.windows(needle.len()).any(|w| w == *needle) {
            return true;
        }
    }
    false
}

/// Check if data is a PS1 disc image (BIN/CUE raw format).
/// PS1 disc BIN files use 2352-byte sectors starting with a CD sync pattern.
fn is_ps1_disc_image(data: &[u8]) -> bool {
    // CD-ROM sync pattern (12 bytes at start of each 2352-byte sector)
    const CD_SYNC: [u8; 12] = [
        0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00,
    ];

    // Must be large enough (at least a few sectors) and a multiple of 2352
    if data.len() < 2352 * 16 {
        return false;
    }

    // Check for CD sync pattern at start
    if data.len() >= 12 && data[..12] == CD_SYNC {
        // Also check that file size is a multiple of 2352 (raw sector size)
        // or 2336 (Mode 2 without sync)
        if data.len().is_multiple_of(2352) || data.len().is_multiple_of(2336) {
            // Look for "PlayStation" or "PLAYSTATION" in the first few sectors
            let search_area = &data[..data.len().min(2352 * 20)];
            if search_area
                .windows(11)
                .any(|w| w == b"PlayStation" || w == b"PLAYSTATION")
                || search_area.windows(8).any(|w| w == b"Sony Com")
            {
                return true;
            }
            // Even without string, CD sync + correct sector size + large enough = likely PS1 disc
            if data.len() > 1024 * 1024 {
                return true;
            }
        }
    }
    false
}

/// Public check if data appears to be a PS1 BIOS
pub fn is_ps1_bios_file(data: &[u8]) -> bool {
    is_ps1_bios(data)
}

/// Determine the PC mount-point and a short status message for a file.
///
/// Returns the appropriate mount-point ID and message:
/// - `"FloppyA"` for standard floppy image sizes (`.img`/`.ima`)
/// - `"HardDrive"` for images ≥ 1 MB that are not floppy-sized (`.img`/`.ima`/`.vhd`)
/// - `"CDROM"` for CD-ROM images (`.iso`/`.cue`/`.chd`)
/// - `("", "<descriptive message>")` when no automatic mount is appropriate
///   (unrecognised size, or a non-disk-image file like `.com`/`.exe`)
///
/// `extension` must be supplied in lower-case.
pub fn pc_disk_mount_target(extension: &str, size: usize) -> (&'static str, &'static str) {
    match extension {
        "img" | "ima" => {
            if is_floppy_size(size) {
                ("FloppyA", "PC floppy A: loaded")
            } else if size >= 1024 * 1024 {
                ("HardDrive", "PC hard drive loaded")
            } else {
                ("", "PC disk image size not recognised")
            }
        }
        "vhd" => {
            if size >= 1024 * 1024 {
                ("HardDrive", "PC hard drive loaded")
            } else {
                ("", "PC disk image size not recognised")
            }
        }
        "iso" | "cue" | "chd" => ("CDROM", "PC CD-ROM loaded"),
        _ => ("", "PC system started – use mount points to add disks"),
    }
}

/// Whether the file is an MSX cartridge: "AB" and the addresses of its routines,
/// at the start or, for a ROM that begins at 0000h, 16 KB in.
fn is_msx_rom(data: &[u8]) -> bool {
    data.len() >= 0x2000
        && [0, 0x4000].iter().any(|&start| {
            let Some(header) = data.get(start..start + 10) else {
                return false;
            };
            // INIT, STATEMENT, DEVICE and TEXT, 0 if there is none
            let mut routines = header[2..]
                .as_chunks()
                .0
                .iter()
                .map(|address| u16::from_le_bytes(*address))
                .filter(|address| *address != 0)
                .peekable();
            header.starts_with(b"AB")
                && routines.peek().is_some()
                && routines.all(|address| (0x4000..0xC000).contains(&address))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_nes_rom() {
        let mut data = vec![0u8; 1024];
        data[0..4].copy_from_slice(b"NES\x1A");
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::NES);
    }

    #[test]
    fn msx_cartridges_are_found_by_their_header() {
        let detect = |data: &[u8], extension, current| {
            detect_rom_type_with_extension(data, Some(extension), current).unwrap()
        };
        for start in [0, 0x4000] {
            let mut data = vec![0u8; 0x8000];
            data[start..start + 4].copy_from_slice(b"AB\x10\x40");
            assert_eq!(detect(&data, "rom", None), SystemType::MSX2);
            assert_eq!(detect(&data, "bin", None), SystemType::MSX2);
            let current = Some(SystemType::MSX);
            assert_eq!(detect(&data, "rom", current), SystemType::MSX);
            assert_eq!(detect(&data, "mx1", None), SystemType::MSX);
            // Text that begins the same way
            data[start + 2..start + 4].copy_from_slice(b"CD");
            data[start + 4..start + 6].copy_from_slice(b"\xFF\xFF");
            assert_ne!(detect(&data, "rom", None), SystemType::MSX2);
        }
    }

    #[test]
    fn test_detect_gb_rom() {
        let mut data = vec![0u8; 0x150];
        data[0x104..0x108].copy_from_slice(&[0xCE, 0xED, 0x66, 0x66]);
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::GameBoy);
    }

    #[test]
    fn test_detect_too_small() {
        let data = vec![0u8; 8];
        assert!(detect_rom_type(&data).is_err());
    }

    #[test]
    fn test_detect_atari2600_rom() {
        // 4K ROM
        let data = vec![0u8; 4096];
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::Atari2600);

        // 2K ROM
        let data = vec![0u8; 2048];
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::Atari2600);

        // 8K ROM
        let data = vec![0u8; 8192];
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::Atari2600);
    }

    #[test]
    fn test_detect_pc_exe() {
        // DOS EXE with MZ header
        let mut data = vec![0u8; 1024];
        data[0..2].copy_from_slice(b"MZ");
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::PC);
    }

    #[test]
    fn test_detect_pc_com() {
        // Small COM file (no header) - needs to be at least 16 bytes
        let mut data = vec![0xB8, 0x00, 0x4C, 0xCD, 0x21]; // Simple DOS program
        data.resize(20, 0x90); // Pad with NOP instructions to 20 bytes
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::PC);

        // Larger COM file
        let data = vec![0u8; 1000];
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::PC);
    }

    #[test]
    fn test_detect_snes_rom() {
        // 32KB SNES ROM (minimum size)
        let data = vec![0u8; 0x8000];
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::SNES);

        // 64KB SNES ROM
        let data = vec![0u8; 0x10000];
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::SNES);

        // 1MB SNES ROM
        let data = vec![0u8; 0x100000];
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::SNES);

        // SNES ROM with SMC header (512 bytes + 32KB)
        let data = vec![0u8; 512 + 0x8000];
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::SNES);
    }

    #[test]
    fn test_detect_n64_z64() {
        let mut data = vec![0u8; 0x100000]; // 1MB ROM
        data[0..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::N64);
    }

    #[test]
    fn test_detect_n64_n64() {
        let mut data = vec![0u8; 0x100000]; // 1MB ROM
        data[0..4].copy_from_slice(&[0x40, 0x12, 0x37, 0x80]);
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::N64);
    }

    #[test]
    fn test_detect_n64_v64() {
        let mut data = vec![0u8; 0x100000]; // 1MB ROM
        data[0..4].copy_from_slice(&[0x37, 0x80, 0x40, 0x12]);
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::N64);
    }

    #[test]
    fn test_detect_sms_with_header() {
        // SMS ROM with TMR SEGA header
        let mut data = vec![0u8; 0x10000]; // 64KB
                                           // Add TMR SEGA signature at 0x7FF0
        data[0x7FF0..0x7FF8].copy_from_slice(b"TMR SEGA");
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::SMS);
    }

    #[test]
    fn test_detect_sms_headerless() {
        // 48KB SMS ROM (this size is more distinctly SMS)
        let data = vec![0u8; 49152];
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::SMS);
    }

    // Tests for extension-aware detection
    #[test]
    fn test_chip8_extension_detection() {
        // Small file that could be PC COM or CHIP-8
        let data = vec![0u8; 512];

        // Without extension, should detect as PC
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::PC);

        // With .ch8 extension, should detect as CHIP-8
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("ch8"), None).unwrap(),
            SystemType::Chip8
        );

        // With .c8 extension, should detect as CHIP-8
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("c8"), None).unwrap(),
            SystemType::Chip8
        );
    }

    #[test]
    fn atari_2600_cartridges_of_all_sizes() {
        let detect = |len: usize, ext| {
            detect_rom_type_with_extension(&vec![0xEA; len], Some(ext), None).unwrap()
        };
        // Up to 512 KB, Supercharger tapes and Pitfall II
        for len in [2048, 6144, 8448, 3 * 8448, 10240, 10495, 65536, 524288] {
            assert_eq!(detect(len, "a26"), SystemType::Atari2600);
        }
        for len in [6144, 8448, 3 * 8448, 10240, 10495] {
            assert_eq!(detect(len, "bin"), SystemType::Atari2600);
        }
        let large = vec![0xEA; 65536];
        let preferred = Some(SystemType::Atari2600);
        assert_eq!(
            detect_rom_type_with_extension(&large, Some("bin"), preferred).unwrap(),
            SystemType::Atari2600
        );
    }

    #[test]
    fn atari_2600_cartridges_with_a_driver() {
        let mut data = vec![0xEA; 0x20000];
        data[0x400..0x40C].copy_from_slice(b"PLUSCDFJ\x01\0\0\0");
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::Atari2600);
        for preferred in [None, Some(SystemType::Atari5200)] {
            assert_eq!(
                detect_rom_type_with_extension(&data, Some("bin"), preferred).unwrap(),
                SystemType::Atari2600
            );
        }
    }

    #[test]
    fn test_atari2600_extension_detection() {
        // 32KB file could be Atari 2600 or SNES
        let data = vec![0u8; 32768];

        // Without extension, currently detects as SNES (ambiguous)
        assert_eq!(detect_rom_type(&data).unwrap(), SystemType::SNES);

        // With .a26 extension, should detect as Atari 2600
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("a26"), None).unwrap(),
            SystemType::Atari2600
        );

        // With .bin extension (no preferred system), should detect as Atari 2600
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("bin"), None).unwrap(),
            SystemType::Atari2600
        );
    }

    #[test]
    fn test_snes_extension_detection() {
        // 32KB file with SNES extension
        let data = vec![0u8; 32768];

        // With .smc extension, should detect as SNES
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("smc"), None).unwrap(),
            SystemType::SNES
        );

        // With .sfc extension, should detect as SNES
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("sfc"), None).unwrap(),
            SystemType::SNES
        );
    }

    #[test]
    fn test_pc_extension_detection() {
        // Small file with PC executable extension
        let data = vec![0u8; 100];

        // With .com extension, should detect as PC
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("com"), None).unwrap(),
            SystemType::PC
        );

        // With .exe extension, should detect as PC
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("exe"), None).unwrap(),
            SystemType::PC
        );
    }

    #[test]
    fn test_extension_case_insensitive() {
        let data = vec![0u8; 512];

        // Extensions should be case-insensitive
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("CH8"), None).unwrap(),
            SystemType::Chip8
        );
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("Ch8"), None).unwrap(),
            SystemType::Chip8
        );
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("C8"), None).unwrap(),
            SystemType::Chip8
        );
    }

    #[test]
    fn test_gba_extension_detection() {
        let data = vec![0u8; 1024];
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("gba"), None).unwrap(),
            SystemType::GBA
        );
    }

    #[test]
    fn test_bin_with_preferred_system() {
        // 32KB .bin file should use preferred system
        let data = vec![0u8; 32768];

        // With SNES preferred, should detect as SNES
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("bin"), Some(SystemType::SNES)).unwrap(),
            SystemType::SNES
        );

        // With Atari2600 preferred, should detect as Atari2600
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("bin"), Some(SystemType::Atari2600))
                .unwrap(),
            SystemType::Atari2600
        );

        // Without preferred system, defaults to Atari2600 (most common .bin use)
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("bin"), None).unwrap(),
            SystemType::Atari2600
        );
    }

    #[test]
    fn test_unknown_extension_with_preferred_system() {
        // File with unknown extension should use preferred system
        let data = vec![0u8; 4096];

        // With Atari2600 preferred and matching size, should detect as Atari2600
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("xyz"), Some(SystemType::Atari2600))
                .unwrap(),
            SystemType::Atari2600
        );

        // With CHIP-8 preferred, should detect as CHIP-8 (no strict validation)
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("xyz"), Some(SystemType::Chip8)).unwrap(),
            SystemType::Chip8
        );

        // Without preferred system, falls back to content detection (Atari2600 by size)
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("xyz"), None).unwrap(),
            SystemType::Atari2600
        );
    }
}

#[cfg(test)]
mod edge_case_tests {
    use super::*;

    #[test]
    fn test_32kb_file_ambiguity() {
        // A 32KB file with no headers could be Atari 2600 or SNES
        // Currently this will incorrectly detect as SNES
        let data = vec![0u8; 32768];
        let result = detect_rom_type(&data).unwrap();

        // This test will fail because 32KB is detected as SNES, not Atari2600
        // This is the bug!
        println!("32KB file detected as: {:?}", result);

        // The current logic detects this as SNES because SNES check comes first
        assert_eq!(
            result,
            SystemType::SNES,
            "BUG: 32KB files are ambiguous - could be Atari 2600 or SNES"
        );
    }

    #[test]
    fn test_8kb_file_ambiguity() {
        // An 8KB file with no headers could be Atari 2600 or small PC COM
        let data = vec![0u8; 8192];
        let result = detect_rom_type(&data).unwrap();

        println!("8KB file detected as: {:?}", result);
        // Currently detected as Atari2600 (line 110 matches 8192)
        assert_eq!(result, SystemType::Atari2600);
    }

    #[test]
    fn test_4kb_file_ambiguity() {
        // A 4KB file with no headers could be Atari 2600 or PC COM
        let data = vec![0u8; 4096];
        let result = detect_rom_type(&data).unwrap();

        println!("4KB file detected as: {:?}", result);
        // Currently detected as Atari2600 (line 110 matches 4096)
        assert_eq!(result, SystemType::Atari2600);
    }

    #[test]
    fn test_img_floppy_detection() {
        // 1.44 MB floppy image (.img) should be detected as PC
        let data = vec![0u8; 1474560];
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("img"), None).unwrap(),
            SystemType::PC
        );

        // 720 KB floppy image (.img)
        let data = vec![0u8; 737280];
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("img"), None).unwrap(),
            SystemType::PC
        );

        // .ima extension also detected as PC floppy
        let data = vec![0u8; 1474560];
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("ima"), None).unwrap(),
            SystemType::PC
        );
    }

    #[test]
    fn test_img_hard_drive_detection() {
        // Any .img file >= 1 MB that is not a standard floppy size should be
        // detected as a PC hard drive image.  Use the smallest possible size
        // above 1 MB to keep the test fast and memory-efficient.
        let data = vec![0u8; 1024 * 1024 + 1];
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("img"), None).unwrap(),
            SystemType::PC
        );
    }

    #[test]
    fn test_pc_disk_mount_target_floppy() {
        // Standard 1.44 MB floppy image → FloppyA
        let (mount, msg) = pc_disk_mount_target("img", 1_474_560);
        assert_eq!(mount, "FloppyA");
        assert!(!msg.is_empty());

        // .ima extension also maps to FloppyA
        let (mount, _) = pc_disk_mount_target("ima", 737_280);
        assert_eq!(mount, "FloppyA");
    }

    #[test]
    fn test_pc_disk_mount_target_hard_drive() {
        // Image >= 1 MB but not a standard floppy size → HardDrive
        let (mount, msg) = pc_disk_mount_target("img", 1024 * 1024 + 1);
        assert_eq!(mount, "HardDrive");
        assert!(!msg.is_empty());

        // .vhd always maps to HardDrive when >= 1 MB
        let (mount, msg) = pc_disk_mount_target("vhd", 1024 * 1024 + 1);
        assert_eq!(mount, "HardDrive");
        assert!(!msg.is_empty());
    }

    #[test]
    fn test_pc_disk_mount_target_cdrom() {
        // .iso → CDROM regardless of size
        let (mount, msg) = pc_disk_mount_target("iso", 32 * 1024 * 1024);
        assert_eq!(mount, "CDROM");
        assert!(!msg.is_empty());

        // .cue → CDROM
        let (mount, _) = pc_disk_mount_target("cue", 1024);
        assert_eq!(mount, "CDROM");
    }

    #[test]
    fn test_pc_disk_mount_target_unrecognised_size() {
        // .img file that is neither a floppy size nor >= 1 MB → no mount
        let (mount, _) = pc_disk_mount_target("img", 1024);
        assert_eq!(mount, "");

        // .vhd below 1 MB → no mount
        let (mount, _) = pc_disk_mount_target("vhd", 512 * 1024);
        assert_eq!(mount, "");
    }

    #[test]
    fn test_pc_disk_mount_target_non_disk_file() {
        // .com / .exe or other extension → no mount, just start PC
        let (mount, _) = pc_disk_mount_target("com", 4096);
        assert_eq!(mount, "");
        let (mount, _) = pc_disk_mount_target("exe", 65536);
        assert_eq!(mount, "");
        let (mount, _) = pc_disk_mount_target("", 0);
        assert_eq!(mount, "");
    }

    #[test]
    fn test_vhd_detected_as_pc() {
        // .vhd >= 1 MB → PC hard drive
        let data = vec![0u8; 1024 * 1024 + 1];
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("vhd"), None).unwrap(),
            SystemType::PC
        );
    }

    #[test]
    fn test_iso_non_ps1_detected_as_pc() {
        // A non-PS1 .iso >= 32 KB → PC CD-ROM
        let data = vec![0u8; 32 * 1024];
        assert_eq!(
            detect_rom_type_with_extension(&data, Some("iso"), None).unwrap(),
            SystemType::PC
        );
    }

    #[test]
    fn test_other_zip_is_rejected() {
        let result = detect_rom_type_with_extension(b"PK\x03\x04", Some("zip"), None);
        assert!(result.unwrap_err().to_string().contains("not a ROM set"));
    }

    #[test]
    fn test_atari_cart_header() {
        let image = |kind: u8| {
            let mut data = b"CART\0\0\0".to_vec();
            data.push(kind);
            data.resize(16 + 32 * 1024, 0);
            data
        };
        assert_eq!(
            detect_rom_type_with_extension(&image(4), Some("car"), None).unwrap(),
            SystemType::Atari5200
        );
        // Type 1 is an 8 KB cartridge for the Atari 400/800
        assert_eq!(
            detect_rom_type_with_extension(&image(1), Some("car"), None).unwrap(),
            SystemType::Atari800
        );
    }

    #[test]
    fn atari_computer_files_are_told_from_msx_and_dos() {
        let detect = |data: &[u8], extension| {
            detect_rom_type_with_extension(data, Some(extension), None).unwrap()
        };
        let program = include_bytes!("../../../../test_roms/atari800/test.xex");
        let tape = include_bytes!("../../../../test_roms/atari800/test.cas");
        for (data, extension) in [
            (&program[..], "xex"),
            (program, "com"),
            (program, "exe"),
            (tape, "cas"),
        ] {
            assert_eq!(detect(data, extension), SystemType::Atari800, "{extension}");
        }
        let msx = emu_core::cassette::cas::SIGNATURE;
        assert_eq!(detect(&msx, "cas"), SystemType::MSX);
        assert_eq!(detect(&[0xB4, 0x4C, 0xCD, 0x21], "com"), SystemType::PC);
        // A cartridge without a header
        let mut rom = vec![0xFF; 0x2000];
        for (i, op) in rom.as_chunks_mut::<3>().0.iter_mut().take(20).enumerate() {
            *op = [0x8D, i as u8, [0xD0, 0xD2, 0xD4][i % 3]];
        }
        rom[0x1FFA..].copy_from_slice(&[0x00, 0xA0, 0x00, 0x04, 0x40, 0xA0]);
        assert_eq!(detect(&rom, "rom"), SystemType::Atari800);
        rom[0x1FFC] = 1;
        assert_ne!(detect(&rom, "rom"), SystemType::Atari800);
    }

    #[test]
    fn test_atari_7800_detected_by_header_or_extension() {
        let rom = include_bytes!("../../../../test_roms/atari7800/test.a78");
        assert_eq!(detect_rom_type(rom).unwrap(), SystemType::Atari7800);
        for (data, ext) in [(&rom[..], "bin"), (&rom[..], "a78"), (&rom[128..], "a78")] {
            assert_eq!(
                detect_rom_type_with_extension(data, Some(ext), Some(SystemType::Atari2600))
                    .unwrap(),
                SystemType::Atari7800
            );
        }
    }

    /// Images without a header were taken for the SNES or the Master System.
    #[test]
    fn test_raw_atari_7800_images_detected_by_signature() {
        for size in [32, 48, 128] {
            let mut rom = vec![0x60; size * 1024];
            let end = [0xFF, 0xC7, 0x00, 0xD0, 0x00, 0xC0, 0x00, 0xD0];
            let start = rom.len() - end.len();
            rom[start..].copy_from_slice(&end);
            assert_eq!(detect_rom_type(&rom).unwrap(), SystemType::Atari7800);
            for ext in ["bin", "rom"] {
                let system = detect_rom_type_with_extension(&rom, Some(ext), None);
                assert_eq!(system.unwrap(), SystemType::Atari7800);
            }
            rom[start + 1] = 0xFF;
            assert_ne!(detect_rom_type(&rom).unwrap(), SystemType::Atari7800);
        }
    }

    /// They were taken for Atari 2600 games.
    #[test]
    fn test_colecovision_bin_detected_by_content() {
        for mark in [[0xAA, 0x55], [0x55, 0xAA]] {
            for size in [0x2000, 0x4000, 0x8000] {
                let mut rom = vec![0x3E; size];
                rom[..2].copy_from_slice(&mark);
                rom[10..12].copy_from_slice(&[0x24, 0x80]);
                assert_eq!(detect_rom_type(&rom).unwrap(), SystemType::ColecoVision);
                for ext in ["bin", "rom"] {
                    let system = detect_rom_type_with_extension(&rom, Some(ext), None);
                    assert_eq!(system.unwrap(), SystemType::ColecoVision);
                }
                rom[11] = 0x40; // Not in the cartridge
                assert_ne!(detect_rom_type(&rom).unwrap(), SystemType::ColecoVision);
            }
        }
    }

    /// ATV Racing has its own logo in place of that of Nintendo.
    #[test]
    fn test_game_boy_detected_by_extension_without_the_logo() {
        let mut rom = vec![0; 0x4_0000];
        rom[0x100..0x104].copy_from_slice(&[0x00, 0xC3, 0x50, 0x01]);
        for ext in ["gb", "gbc"] {
            let system = detect_rom_type_with_extension(&rom, Some(ext), None);
            assert_eq!(system.unwrap(), SystemType::GameBoy);
        }
    }

    /// Archives of up to 64 KB were taken for DOS programs.
    #[test]
    fn test_other_archives_are_refused() {
        for (mark, name) in [(&b"7z\xBC\xAF\x27\x1C"[..], "7z"), (b"Rar!\x1A\x07", "RAR")] {
            let mut data = vec![0; 0x3000];
            data[..mark.len()].copy_from_slice(mark);
            let extension = name.to_lowercase();
            for result in [
                detect_rom_type(&data),
                detect_rom_type_with_extension(&data, Some(&extension), None),
            ] {
                assert!(result.unwrap_err().reason.starts_with(name));
            }
        }
    }

    #[test]
    fn test_atari_5200_bin_detected_by_content() {
        // test.a52 is 8 KB, a size that Atari 2600 cartridges have too
        let rom = include_bytes!("../../../../test_roms/atari5200/test.a52");
        for ext in ["bin", "rom"] {
            assert_eq!(
                detect_rom_type_with_extension(rom, Some(ext), Some(SystemType::Atari2600))
                    .unwrap(),
                SystemType::Atari5200
            );
        }
        let atari_2600 = include_bytes!("../../../../test_roms/atari2600/test.bin");
        assert_eq!(
            detect_rom_type_with_extension(atari_2600, Some("bin"), None).unwrap(),
            SystemType::Atari2600
        );
    }

    #[test]
    fn saturn_discs_are_found_by_their_header() {
        let iso = include_bytes!("../../../../test_roms/saturn/test.iso");
        assert_eq!(detect_rom_type(iso).unwrap(), SystemType::Saturn);
        // Raw sectors have a sync pattern and a header first
        let mut raw = vec![0u8; 2352 * 16];
        raw[1..11].fill(0xFF);
        raw[0x10..0x810].copy_from_slice(&iso[..0x800]);
        for (data, extension) in [(&iso[..], "iso"), (&raw, "bin"), (&raw, "img")] {
            for preferred in [None, Some(SystemType::PS1), Some(SystemType::PC)] {
                assert_eq!(
                    detect_rom_type_with_extension(data, Some(extension), preferred).unwrap(),
                    SystemType::Saturn
                );
            }
        }
        assert_eq!(
            SystemType::from_name("Sega Saturn"),
            Some(SystemType::Saturn)
        );
    }
}
