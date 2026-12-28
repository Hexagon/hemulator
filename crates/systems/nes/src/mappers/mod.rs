//! NES Mapper implementations
//!
//! This module contains implementations of various NES cartridge mappers
//! that handle PRG/CHR banking and other cartridge hardware features.

mod axrom;
mod bnrom;
pub mod board;
mod camerica;
mod cnrom;
mod colordreams;
pub mod mmc3;
mod mmc3_outer;
mod nrom;
mod uxrom;

pub use axrom::Axrom;
pub use bnrom::Bnrom;
use board::{Board, Low, CHIP_RAM_SIZE};
pub use camerica::Camerica;
pub use cnrom::Cnrom;
pub use colordreams::ColorDreams;
pub use mmc3::Mmc3;
pub use nrom::Nrom;
pub use uxrom::Uxrom;

use crate::cartridge::Cartridge;
use crate::ppu::Ppu;

/// Unified mapper enum that dispatches to specific implementations
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum Mapper {
    Nrom(Nrom),
    Uxrom(Uxrom),
    Cnrom(Cnrom),
    Mmc3(Mmc3),
    Axrom(Axrom),
    ColorDreams(ColorDreams),
    Camerica(Camerica),
    Bnrom(Bnrom),
    Board(Box<Board>),
}

/// The name of the board that a mapper number stands for
pub fn name(mapper: u16) -> &'static str {
    match mapper {
        0 => "NROM",
        1 | 155 => "MMC1/SxROM",
        6 | 8 | 17 => "Front Fareast copier",
        12 | 114 | 115 | 121 | 182 | 187 | 189 | 245 | 248 | 254 => "MMC3 (unlicensed)",
        44 | 45 | 49 | 52 | 205 => "MMC3 with several games",
        56 | 142 => "Kaiser",
        83 => "Yoko",
        90 | 209 | 211 => "J.Y. Company",
        91 | 117 | 193 | 222 => "Unlicensed",
        188 => "Bandai Karaoke Studio",
        105 => "Nintendo World Championships",
        133 | 149 | 150 | 243 => "Sachen",
        2 => "UxROM",
        3 => "CNROM",
        4 => "MMC3/TxROM",
        5 => "MMC5/ExROM",
        7 => "AxROM",
        9 => "MMC2/PxROM",
        10 => "MMC4/FxROM",
        11 => "Color Dreams",
        13 => "CPROM",
        15 => "K-1029 (multicart)",
        18 => "Jaleco SS 88006",
        28 => "Action 53",
        29 => "Sealie Computing",
        32 => "Irem G-101",
        33 => "Taito TC0190",
        37 | 47 => "MMC3 with several games",
        38 => "Bit Corp. PCI556",
        39 => "BNROM (Subor)",
        40 | 42 | 43 | 50 => "Super Mario Bros. 2 (disk game)",
        41 => "Caltron 6-in-1",
        46 => "Color Dreams Rumble Station",
        48 => "Taito TC0690",
        51
        | 53
        | 57..=62
        | 200..=204
        | 212
        | 213
        | 225..=227
        | 229..=231
        | 233..=235
        | 242
        | 255 => "Multicart",
        64 | 158 => "Tengen RAMBO-1",
        65 => "Irem H3001",
        67 => "Sunsoft-3",
        68 => "Sunsoft-4",
        74 | 192 | 194 | 195 => "MMC3 with ROM and RAM",
        80 | 207 => "Taito X1-005",
        82 => "Taito X1-017",
        85 => "VRC7",
        107 => "Magic Dragon",
        177 => "Henggedianzi",
        210 => "Namco 175/340",
        228 => "Active Enterprises",
        240 | 241 | 246 => "Waixing/Computer & Entertainment",
        16 | 153 | 159 => "Bandai FCG/LZ93D50",
        19 => "Namco 129/163",
        21 | 23 | 25 => "VRC2/VRC4",
        22 => "VRC2a",
        24 | 26 => "VRC6",
        30 => "UNROM 512",
        34 => "BNROM/NINA-001",
        66 => "GxROM",
        69 => "Sunsoft FME-7",
        70 | 152 => "Bandai 74161",
        71 => "Camerica",
        72 => "Jaleco JF-17",
        73 => "VRC3",
        75 | 151 => "VRC1",
        78 => "Irem 74161/Jaleco JF-16",
        79 | 146 => "NINA-03/06",
        99 => "Vs. System",
        86 => "Jaleco JF-13",
        87 | 101 => "Jaleco JF-xx",
        89 | 93 => "Sunsoft-2",
        92 => "Jaleco JF-19",
        94 => "UN1ROM",
        97 => "Irem TAM-S1",
        113 => "HES NTD-8",
        118 => "TxSROM",
        119 => "TQROM",
        140 => "Jaleco JF-11/14",
        144 => "Color Dreams (AGCI)",
        148 => "Sachen SA-008-A",
        180 => "UNROM (Crazy Climber)",
        184 => "Sunsoft-1",
        185 => "CNROM (copy protection)",
        76 => "Namco 3446",
        88 => "Namco 3443",
        95 => "Namco 3425",
        154 => "Namco 3453",
        206 => "Namco 108/118",
        232 => "Camerica Quattro",
        _ => "Unknown",
    }
}

impl Mapper {
    /// The contents of flash memory that the game can save in
    pub fn flash(&self) -> Option<&[u8]> {
        match self {
            Mapper::Board(board) => board.flash(),
            _ => None,
        }
    }

    /// Continue with the contents from a save file of the right size.
    pub fn load_flash(&mut self, contents: &[u8]) {
        if let Mapper::Board(board) = self {
            board.load_flash(contents);
        }
    }

    /// The contents of the EEPROM that the game saves in, if there is one
    pub fn eeprom(&self) -> Option<&[u8]> {
        match self {
            Mapper::Board(board) => board.eeprom(),
            _ => None,
        }
    }

    /// Continue with other contents of the same size.
    pub fn load_eeprom(&mut self, contents: &[u8]) {
        if let Mapper::Board(board) = self {
            board.load_eeprom(contents);
        }
    }

    /// RAM in a chip that the battery keeps with that at $6000
    pub fn chip_ram(&self) -> Option<[u8; CHIP_RAM_SIZE]> {
        match self {
            Mapper::Board(board) => board.chip_ram(),
            _ => None,
        }
    }

    pub fn load_chip_ram(&mut self, contents: &[u8]) {
        if let Mapper::Board(board) = self {
            board.load_chip_ram(contents);
        }
    }

    /// Create a mapper from a cartridge, configuring the PPU as needed
    ///
    /// The error is the number of a mapper that is not supported.
    pub fn from_cart(cart: Cartridge, ppu: &mut Ppu) -> Result<Self, u16> {
        Ok(match cart.mapper {
            0 => Mapper::Nrom(Nrom::new(cart)),
            2 => Mapper::Uxrom(Uxrom::new(cart, ppu)),
            3 => Mapper::Cnrom(Cnrom::new(cart, ppu)),
            number if mmc3::has_number(number) => Mapper::Mmc3(Mmc3::new(cart, ppu)),
            7 => Mapper::Axrom(Axrom::new(cart, ppu)),
            11 => Mapper::ColorDreams(ColorDreams::new(cart, ppu)),
            // NINA-001 is another board with the same number.
            34 if cart.submapper != 1 && cart.chr_rom.is_empty() => {
                Mapper::Bnrom(Bnrom::new(cart, ppu))
            }
            71 => Mapper::Camerica(Camerica::new(cart, ppu)),
            _ => Mapper::Board(Box::new(Board::new(cart, ppu)?)),
        })
    }

    /// Move the ROM from `old` into this mapper, which came from a save state.
    /// Returns false, and changes nothing, when they are of different kinds.
    pub fn adopt_rom(&mut self, old: &mut Mapper) -> bool {
        use std::mem::take;
        macro_rules! adopt {
            (prg: $($prg:ident),*; prg_chr: $($both:ident),*) => {
                match (self, old) {
                    $((Mapper::$prg(new), Mapper::$prg(old)) => {
                        new.prg_rom = take(&mut old.prg_rom);
                    })*
                    $((Mapper::$both(new), Mapper::$both(old)) => {
                        new.prg_rom = take(&mut old.prg_rom);
                        new.chr_rom = take(&mut old.chr_rom);
                    })*
                    (Mapper::Board(new), Mapper::Board(old)) => return new.adopt_rom(old),
                    _ => return false,
                }
            };
        }
        adopt!(
            prg: Nrom, Uxrom, Axrom, Camerica, Bnrom;
            prg_chr: Cnrom, Mmc3, ColorDreams
        );
        true
    }

    /// Copy the selected CHR ROM banks into the PPU again (no-op for CHR RAM
    /// and for boards without CHR banks).
    pub fn refresh_chr(&self, ppu: &mut Ppu) {
        match self {
            Mapper::Cnrom(m) => m.update_chr_mapping(ppu),
            Mapper::Mmc3(m) => m.update_chr_mapping(ppu),
            Mapper::ColorDreams(m) => m.update_chr_mapping(ppu),
            Mapper::Board(m) => m.show_chr(ppu),
            Mapper::Nrom(_)
            | Mapper::Uxrom(_)
            | Mapper::Axrom(_)
            | Mapper::Camerica(_)
            | Mapper::Bnrom(_) => {}
        }
    }

    /// Read from PRG ROM/RAM address space
    pub fn read_prg(&self, addr: u16) -> u8 {
        match self {
            Mapper::Nrom(m) => m.read_prg(addr),
            Mapper::Uxrom(m) => m.read_prg(addr),
            Mapper::Cnrom(m) => m.read_prg(addr),
            Mapper::Mmc3(m) => m.read_prg(addr),
            Mapper::Axrom(m) => m.read_prg(addr),
            Mapper::ColorDreams(m) => m.read_prg(addr),
            Mapper::Camerica(m) => m.read_prg(addr),
            Mapper::Bnrom(m) => m.read_prg(addr),
            Mapper::Board(m) => m.read_prg(addr),
        }
    }

    /// Write to PRG ROM/RAM address space (for mapper registers)
    /// `cpu_cycles` is the current CPU cycle count for mappers that need timing (e.g., MMC1)
    pub fn write_prg(&mut self, addr: u16, val: u8, ppu: &mut Ppu, cpu_cycles: u64) {
        match self {
            Mapper::Nrom(_) => {
                // NROM ignores PRG writes
                let _ = (addr, val, ppu, cpu_cycles);
            }
            Mapper::Uxrom(m) => m.write_prg(addr, val, ppu, cpu_cycles),
            Mapper::Cnrom(m) => m.write_prg(addr, val, ppu, cpu_cycles),
            Mapper::Mmc3(m) => m.write_prg(addr, val, ppu, cpu_cycles),
            Mapper::Axrom(m) => m.write_prg(addr, val, ppu, cpu_cycles),
            Mapper::ColorDreams(m) => m.write_prg(addr, val, ppu, cpu_cycles),
            Mapper::Camerica(m) => m.write_prg(addr, val, ppu, cpu_cycles),
            Mapper::Bnrom(m) => m.write_prg(addr, val, ppu, cpu_cycles),
            Mapper::Board(m) => m.write(addr, val, cpu_cycles, ppu),
        }
    }

    /// Get reference to the full PRG ROM
    pub fn prg_rom(&self) -> &[u8] {
        match self {
            Mapper::Nrom(m) => m.prg_rom(),
            Mapper::Uxrom(m) => m.prg_rom(),
            Mapper::Cnrom(m) => m.prg_rom(),
            Mapper::Mmc3(m) => m.prg_rom(),
            Mapper::Axrom(m) => m.prg_rom(),
            Mapper::ColorDreams(m) => m.prg_rom(),
            Mapper::Camerica(m) => m.prg_rom(),
            Mapper::Bnrom(m) => m.prg_rom(),
            Mapper::Board(m) => m.prg_rom(),
        }
    }

    /// Check and clear pending IRQ flag (for mappers with IRQ support)
    pub fn take_irq_pending(&mut self) -> bool {
        match self {
            Mapper::Mmc3(m) => m.take_irq_pending(),
            Mapper::Board(m) => m.irq(),
            _ => false,
        }
    }

    /// Let CPU cycles pass, for boards with a timer
    pub fn clock(&mut self, cycles: u32) {
        if let Mapper::Board(m) = self {
            m.clock(cycles);
        }
    }

    /// The mean level of the cartridge's own sound during a number of CPU
    /// cycles, on the scale of the console's
    pub fn sound(&mut self, cycles: u32) -> f64 {
        match self {
            Mapper::Board(m) => m.sound(cycles),
            _ => 0.0,
        }
    }

    /// What the cartridge does at $6000-$7FFF
    pub fn low(&self, addr: u16) -> Low {
        match self {
            Mapper::Board(m) => m.low(addr),
            _ => Low::Ram(0),
        }
    }

    /// The bits of the RAM at $6000 that the program reads inverted
    pub fn ram_mask(&self) -> u8 {
        match self {
            Mapper::Mmc3(m) => m.ram_mask(),
            _ => 0,
        }
    }

    /// The RAM that the cartridge has at an address in the program area, if any
    pub fn ram_in_program(&self, addr: u16) -> Option<Low> {
        match self {
            Mapper::Board(m) => m.ram_in_program(addr),
            _ => None,
        }
    }

    /// A read below $6000, of something other than RAM
    pub fn read_register(&mut self, addr: u16, open_bus: u8, ppu: &Ppu) -> Option<u8> {
        match self {
            Mapper::Board(m) => m.read_register(addr, open_bus, ppu),
            Mapper::Mmc3(m) => m.read_register(addr),
            _ => None,
        }
    }

    pub fn press_reset(&mut self, ppu: &mut Ppu) {
        match self {
            Mapper::Board(m) => m.press_reset(ppu),
            Mapper::Mmc3(m) => m.press_reset(ppu),
            _ => {}
        }
    }

    pub fn is_copier(&self) -> bool {
        matches!(self, Mapper::Board(m) if m.is_copier())
    }

    /// Put code of 512 bytes into the RAM of a copier.
    pub fn load_copier_code(&mut self, code: &[u8]) {
        if let Mapper::Board(m) = self {
            m.load_copier_code(code);
        }
    }

    /// The program has read from the upper part of its ROM. Returns true if
    /// [`Self::apply_chr_update`] has to follow.
    pub fn notice_read(&mut self, addr: u16, value: u8) -> bool {
        match self {
            Mapper::Board(m) => m.notice_read(addr, value),
            _ => false,
        }
    }

    /// Whether [`Self::dot`] has to be called
    pub fn watches_ppu(&self) -> bool {
        matches!(self, Mapper::Board(m) if m.watches_ppu())
    }

    /// The PPU has gone on by a dot.
    pub fn dot(&mut self, has_read: bool, is_a12_high: bool) {
        if let Mapper::Board(m) = self {
            m.dot(has_read, is_a12_high);
        }
    }

    /// The PPU begins a line of the picture, or has stopped drawing
    pub fn notify_line(&mut self, drawing: bool) {
        if let Mapper::Board(m) = self {
            m.line(drawing);
        }
    }

    /// Take back pattern RAM that the PPU works on a copy of
    pub fn store_chr_ram(&mut self, ppu: &Ppu) {
        match self {
            Mapper::Board(m) => m.store_chr_ram(ppu),
            Mapper::Mmc3(m) => m.store_chr_ram(ppu),
            _ => {}
        }
    }

    /// Notify mapper of PPU A12 line transitions (for IRQ timing)
    pub fn notify_a12(&mut self, a12_high: bool) {
        match self {
            Mapper::Mmc3(m) => m.notify_a12(a12_high),
            Mapper::Board(m) if a12_high => m.count_line(),
            _ => {}
        }
    }

    /// The PPU reads pattern memory. MMC2 and MMC4 answer themselves, since the
    /// tiles choose the bank in the middle of a line.
    pub fn notify_chr_read(&mut self, addr: u16) -> Option<u8> {
        match self {
            Mapper::Board(m) => m.chr_read(addr),
            _ => None,
        }
    }

    /// Show the pattern banks that MMC2/MMC4 have chosen since the last time
    pub fn apply_chr_update(&mut self, ppu: &mut Ppu) {
        if let Mapper::Board(m) = self {
            m.update_chr(ppu);
        }
    }

    /// Get mapper number
    pub fn mapper_number(&self) -> u16 {
        match self {
            Mapper::Nrom(_) => 0,
            Mapper::Uxrom(_) => 2,
            Mapper::Cnrom(_) => 3,
            Mapper::Mmc3(m) => m.number(),
            Mapper::Axrom(_) => 7,
            Mapper::ColorDreams(_) => 11,
            Mapper::Bnrom(_) => 34,
            Mapper::Camerica(_) => 71,
            Mapper::Board(m) => m.number(),
        }
    }

    /// Check if boards with this mapper have WRAM at $6000-$7FFF even when the
    /// header does not say so. A cartridge with a battery always has it.
    ///
    /// Most mappers don't have PRG RAM. Those that do include:
    /// - MMC1 (mapper 1): Optional 8KB PRG RAM
    /// - MMC3 (mapper 4): Optional 8KB PRG RAM
    /// - MMC5 (mapper 5): Up to 64KB PRG RAM
    ///
    /// Mappers without WRAM should return open bus for $6000-$7FFF reads.
    /// This is important for games like Battletoads which rely on open bus behavior.
    pub fn has_wram(&self) -> bool {
        match self {
            // Mappers with WRAM
            Mapper::Mmc3(_) => true,
            Mapper::Board(m) => m.has_wram(),
            // Mappers without WRAM
            Mapper::Nrom(_) => false,
            Mapper::Uxrom(_) => false,
            Mapper::Cnrom(_) => false,
            Mapper::Axrom(_) => false,
            Mapper::ColorDreams(_) => false,
            Mapper::Camerica(_) => false,
            Mapper::Bnrom(_) => false,
        }
    }
}
