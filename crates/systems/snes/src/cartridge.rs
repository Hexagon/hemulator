//! SNES cartridge implementation

use crate::coprocessors::{
    dsp1::Dsp1,
    sa1::Sa1,
    superfx::{GsuRevision, SuperFx},
    ChipType, EnhancementChip,
};
use crate::SnesError;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::serde_state::Blob;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cell::RefCell;

/// ROM mapping mode
#[derive(Debug, Clone, Copy, PartialEq)]
enum MappingMode {
    LoROM,
    HiROM,
    ExHiROM,
}

/// SNES cartridge
pub struct Cartridge {
    /// ROM data
    rom: Vec<u8>,
    /// RAM (if present)
    ram: Vec<u8>,
    /// A battery keeps the RAM
    has_battery: bool,
    pal: bool,
    /// Header offset (512 bytes if SMC header present)
    header_offset: usize,
    /// Mapping mode (LoROM or HiROM)
    mapping_mode: MappingMode,
    /// Enhancement chip type
    chip_type: ChipType,
    /// Enhancement chip instance (if present and supported)
    chip: Option<RefCell<Box<dyn EnhancementChip + Send>>>,
}

/// What a save state holds of the cartridge.
#[derive(Serialize, Deserialize)]
pub struct CartridgeState {
    ram: Blob<u8>,
    chip_type: ChipType,
    chip: Option<Value>,
}

impl Cartridge {
    pub fn save_state(&self) -> Result<CartridgeState, serde_json::Error> {
        Ok(CartridgeState {
            ram: Blob(self.ram.clone()),
            chip_type: self.chip_type,
            chip: self
                .chip
                .as_ref()
                .map(|chip| chip.borrow().save_state())
                .transpose()?,
        })
    }

    /// Continue from [`Self::save_state`]. Nothing changes on an error.
    pub fn load_state(&mut self, state: CartridgeState) -> Result<(), String> {
        if state.ram.0.len() != self.ram.len() || state.chip_type != self.chip_type {
            return Err("the state is from a different cartridge".to_string());
        }
        match (&self.chip, &state.chip) {
            (Some(chip), Some(state)) => chip.borrow_mut().load_state(state)?,
            (None, None) => {}
            _ => return Err("the state is from a different cartridge".to_string()),
        }
        self.ram = state.ram.0;
        Ok(())
    }

    pub fn load(data: &[u8]) -> Result<Self, SnesError> {
        if data.len() < 0x8000 {
            log(LogCategory::Bus, LogLevel::Error, || {
                format!(
                    "SNES Cartridge: ROM too small ({} bytes, minimum 32KB)",
                    data.len()
                )
            });
            return Err(SnesError::InvalidRom(
                "ROM too small (minimum 32KB)".to_string(),
            ));
        }

        // Check for SMC header (512 bytes)
        let header_offset = if data.len() % 1024 == 512 { 512 } else { 0 };

        let rom_data = &data[header_offset..];

        // Validate minimum ROM size
        if rom_data.len() < 0x8000 {
            log(LogCategory::Bus, LogLevel::Error, || {
                format!(
                    "SNES Cartridge: ROM data too small after header ({} bytes)",
                    rom_data.len()
                )
            });
            return Err(SnesError::InvalidRom(
                "ROM data too small after header".to_string(),
            ));
        }

        // Detect mapping mode from header
        // SNES ROM header is at $7FC0 (LoROM) or $FFC0 (HiROM)
        let mapping_mode = Self::detect_mapping_mode(rom_data);

        // Detect enhancement chip from header
        let (chip_type, chip) = Self::detect_chip(rom_data, mapping_mode);

        // Read SRAM size from ROM header (offset +$18 from header base)
        let header_base = match mapping_mode {
            MappingMode::LoROM => 0x7FC0,
            MappingMode::HiROM | MappingMode::ExHiROM => 0xFFC0,
        };
        let sram_size = if header_base + 0x18 < rom_data.len() {
            let sram_byte = rom_data[header_base + 0x18];
            if sram_byte > 0 && sram_byte <= 8 {
                0x400usize << sram_byte // 1KB << value (e.g., 5 = 32KB)
            } else {
                0
            }
        } else {
            0
        };

        // Destination: Europe, most of Asia and Australia have PAL
        let pal = rom_data
            .get(header_base + 0x19)
            .is_some_and(|country| matches!(country, 0x02..=0x0C | 0x11));

        // ROM type: the low digit tells what is on the board besides the ROM
        let has_battery = rom_data
            .get(header_base + 0x16)
            .is_some_and(|rom_type| matches!(rom_type & 0x0F, 0x2 | 0x5 | 0x6 | 0x9 | 0xA));

        log(LogCategory::Bus, LogLevel::Info, || {
            format!(
                "SNES Cartridge: Loaded ROM - Size: {} KB, SRAM: {} KB, SMC Header: {}, Mapping: {:?}, Chip: {}",
                rom_data.len() / 1024,
                sram_size / 1024,
                if header_offset > 0 { "Yes" } else { "No" },
                mapping_mode,
                chip_type.name()
            )
        });

        Ok(Self {
            rom: rom_data.to_vec(),
            ram: vec![0; sram_size],
            has_battery,
            pal,
            header_offset,
            mapping_mode,
            chip_type,
            chip,
        })
    }

    /// The state after the power is switched on. Only what the battery keeps stays.
    pub fn power_on(&mut self) {
        let saved = self.with_save_ram(<[u8]>::to_vec);
        self.ram.fill(0);
        self.chip = Self::detect_chip(&self.rom, self.mapping_mode).1;
        if let Some(saved) = saved {
            self.with_save_ram_mut(|ram| ram.copy_from_slice(&saved));
        }
    }

    /// Whether the cartridge is made for consoles with PAL (50 Hz)
    pub fn is_pal(&self) -> bool {
        self.pal
    }

    /// Work with the RAM that the battery keeps. `None` without such RAM.
    pub fn with_save_ram<T>(&self, f: impl FnOnce(&[u8]) -> T) -> Option<T> {
        if !self.has_battery {
            return None;
        }
        let chip = self.chip.as_ref().map(|chip| chip.borrow());
        let ram = match chip.as_ref().and_then(|chip| chip.board_ram()) {
            Some(ram) => &ram[..self.board_save_size(ram.len())],
            None => &self.ram,
        };
        (!ram.is_empty()).then(|| f(ram))
    }

    /// Like [`Self::with_save_ram`], to change it
    pub fn with_save_ram_mut<T>(&mut self, f: impl FnOnce(&mut [u8]) -> T) -> Option<T> {
        self.with_save_ram(|_| ())?;
        let mut chip = self.chip.as_ref().map(|chip| chip.borrow_mut());
        if let Some(ram) = chip.as_mut().and_then(|chip| chip.board_ram_mut()) {
            let size = self.board_save_size(ram.len());
            return Some(f(&mut ram[..size]));
        }
        drop(chip);
        Some(f(&mut self.ram))
    }

    /// Bytes of the RAM on a chip's board that are in the save file: the size
    /// in the ROM header, if it has one
    fn board_save_size(&self, board_ram: usize) -> usize {
        match self.ram.len() {
            0 => board_ram,
            size => size.min(board_ram),
        }
    }

    /// Detect mapping mode by checking ROM headers
    fn detect_mapping_mode(rom: &[u8]) -> MappingMode {
        // Try LoROM header at $7FC0 (offset in ROM)
        let lorom_header_offset = 0x7FC0;
        // Try HiROM header at $FFC0 (offset in ROM)
        let hirom_header_offset = 0xFFC0;

        // Prefer the header's map mode byte when it contains a known value.
        // This avoids false positives where the alternate header location happens
        // to look valid and makes LoROM games map as HiROM (causing ROM reads to
        // go out-of-bounds and return 0).
        let lorom_map_mode = rom
            .get(lorom_header_offset + 0x15)
            .copied()
            .and_then(Self::map_mode_byte_to_mapping);
        let hirom_map_mode = rom
            .get(hirom_header_offset + 0x15)
            .copied()
            .and_then(Self::map_mode_byte_to_mapping);

        match (lorom_map_mode, hirom_map_mode) {
            (Some(MappingMode::LoROM), Some(MappingMode::HiROM)) => {
                // Ambiguous: both locations claim different mappings. Fall back to scoring.
            }
            (Some(mode), None) => return mode,
            (None, Some(mode)) => return mode,
            (Some(mode), Some(_same_mode)) => return mode,
            (None, None) => {
                // Fall back to heuristic scoring.
            }
        }

        let lorom_score = if lorom_header_offset < rom.len() {
            Self::score_header(rom, lorom_header_offset)
        } else {
            0
        };

        let hirom_score = if hirom_header_offset < rom.len() {
            Self::score_header(rom, hirom_header_offset)
        } else {
            0
        };

        // If HiROM score is higher, use HiROM, otherwise default to LoROM
        if hirom_score > lorom_score {
            MappingMode::HiROM
        } else {
            MappingMode::LoROM
        }
    }

    fn map_mode_byte_to_mapping(map_mode: u8) -> Option<MappingMode> {
        // Common values:
        // - 0x20 = LoROM
        // - 0x21 = HiROM
        // - 0x25 = ExHiROM
        // - 0x30 = LoROM + FastROM
        // - 0x31 = HiROM + FastROM
        // - 0x35 = ExHiROM + FastROM
        match map_mode {
            0x20 | 0x30 => Some(MappingMode::LoROM),
            0x21 | 0x31 => Some(MappingMode::HiROM),
            0x25 | 0x35 => Some(MappingMode::ExHiROM),
            _ => None,
        }
    }

    /// Score a potential header location (higher = more likely valid)
    fn score_header(rom: &[u8], offset: usize) -> u32 {
        if offset + 0x40 > rom.len() {
            return 0;
        }

        let mut score = 0u32;

        // Check mapper type byte at +$15 (valid values are $20,$21,$25,$30,$31,$35)
        let mapper_type = rom[offset + 0x15];
        if Self::map_mode_byte_to_mapping(mapper_type).is_some() {
            score += 2; // Valid mapper type
        }

        // Check ROM size byte at +$17 (should be 0x07-0x0D typically)
        let rom_size = rom[offset + 0x17];
        if (0x07..=0x0D).contains(&rom_size) {
            score += 2; // Reasonable ROM size
        }

        // Check checksum complement at +$1C-$1D and checksum at +$1E-$1F
        let checksum_comp = u16::from_le_bytes([rom[offset + 0x1C], rom[offset + 0x1D]]);
        let checksum = u16::from_le_bytes([rom[offset + 0x1E], rom[offset + 0x1F]]);
        if checksum_comp == !checksum {
            score += 4; // Valid checksum pair
        }

        // Check reset vector at +$3C-$3D (should be reasonable address)
        let reset_vector = u16::from_le_bytes([rom[offset + 0x3C], rom[offset + 0x3D]]);
        if reset_vector >= 0x8000 {
            score += 2; // Valid reset vector (in ROM area)
        }

        score
    }

    /// Build a Super FX board from the ROM header.
    ///
    /// Game pak RAM size comes from the expansion RAM size byte ($FFBD) of the
    /// extended header (present when the maker code byte $FFDA is $33),
    /// otherwise from the SRAM size byte ($FFD8); 64 KB if neither is set.
    /// ROMs larger than 1 MB need a GSU-2.
    fn create_superfx(rom: &[u8], header: usize) -> SuperFx {
        let size_from = |byte: u8| (1..=8).contains(&byte).then(|| 0x400usize << byte);
        let extended = rom.get(header + 0x1A) == Some(&0x33);
        let ram_size = extended
            .then(|| rom.get(header - 0x03).copied().and_then(size_from))
            .flatten()
            .or_else(|| rom.get(header + 0x18).copied().and_then(size_from))
            .unwrap_or(0x10000);
        let revision = if rom.len() > 0x10_0000 {
            GsuRevision::Gsu2
        } else {
            GsuRevision::Gsu1
        };
        SuperFx::new(revision, rom.to_vec(), ram_size)
    }

    /// Detect enhancement chip from ROM header
    fn detect_chip(
        rom: &[u8],
        mapping_mode: MappingMode,
    ) -> (ChipType, Option<RefCell<Box<dyn EnhancementChip + Send>>>) {
        // Determine header offset based on mapping mode
        let header_offset = match mapping_mode {
            MappingMode::LoROM => 0x7FC0,
            MappingMode::HiROM | MappingMode::ExHiROM => 0xFFC0,
        };

        if header_offset + 0x16 >= rom.len() {
            return (ChipType::None, None);
        }

        // Read ROM type byte (offset +$16 from header)
        let rom_type = rom[header_offset + 0x16];
        let map_mode = rom[header_offset + 0x15];

        // Detect chip type from ROM header
        let chip_type = ChipType::detect(rom_type, map_mode);

        // Create chip instance if supported
        let chip: Option<RefCell<Box<dyn EnhancementChip + Send>>> = match chip_type {
            ChipType::Dsp1 => {
                log(LogCategory::Bus, LogLevel::Info, || {
                    "SNES Cartridge: DSP-1 coprocessor detected".to_string()
                });
                Some(RefCell::new(Box::new(Dsp1::new())))
            }
            ChipType::SuperFx | ChipType::SuperFx2 => {
                let sfx = Self::create_superfx(rom, header_offset);
                log(LogCategory::Bus, LogLevel::Info, || {
                    format!(
                        "SNES Cartridge: {} coprocessor detected, {} KB game pak RAM",
                        sfx.chip_type().name(),
                        sfx.ram().len() / 1024
                    )
                });
                return (sfx.chip_type(), Some(RefCell::new(Box::new(sfx))));
            }
            ChipType::Sa1 => {
                log(LogCategory::Bus, LogLevel::Info, || {
                    format!("SNES Cartridge: {} coprocessor detected", chip_type.name())
                });
                Some(RefCell::new(Box::new(Sa1::new())))
            }
            ChipType::None => None,
            _ => {
                log(LogCategory::Bus, LogLevel::Warn, || {
                    format!(
                        "SNES Cartridge: Enhancement chip {} detected but not implemented",
                        chip_type.name()
                    )
                });
                None
            }
        };

        (chip_type, chip)
    }

    pub fn read(&self, addr: u32) -> u8 {
        // Check if this address should be handled by the enhancement chip
        // DSP-1 in LoROM: two common PCB mappings (both supported):
        //   - Banks $00-$1F / $80-$9F at $6000-$7FFF (DR at $6xxx, SR at $7xxx)
        //   - Banks $20-$3F / $A0-$BF at $8000-$FFFF (DR bit14=0, SR bit14=1)
        // DSP-1 in HiROM: banks $00-$1F at $6000-$7FFF
        if let Some(ref chip) = self.chip {
            // Chips that own their memory map (e.g. Super FX)
            if chip.borrow().maps_address(addr) {
                return chip.borrow_mut().read(addr);
            }

            let bank = (addr >> 16) as u8;
            let offset = (addr & 0xFFFF) as u16;

            match (self.chip_type, self.mapping_mode) {
                (ChipType::Dsp1, MappingMode::LoROM) => {
                    // DSP-1 LoROM mapping - support both PCB variants:
                    //
                    // Variant 1 (SHVC-1DSP-01, used by Super Mario Kart):
                    //   Banks $00-$1F / $80-$9F at $6000-$7FFF
                    //   DR (Data Register):   $6000-$6FFF (bit 12 = 0)
                    //   SR (Status Register): $7000-$7FFF (bit 12 = 1)
                    if matches!(bank, 0x00..=0x1F | 0x80..=0x9F)
                        && (0x6000..=0x7FFF).contains(&offset)
                    {
                        return chip.borrow_mut().read(addr);
                    }
                    // Variant 2 (SHVC-1A3M, used by some Pilotwings revisions):
                    //   Banks $20-$3F / $A0-$BF at $8000-$FFFF
                    //   DR (Data Register):   offset bit 14 = 0 ($8000-$BFFF)
                    //   SR (Status Register): offset bit 14 = 1 ($C000-$FFFF)
                    if matches!(bank, 0x20..=0x3F | 0xA0..=0xBF) && offset >= 0x8000 {
                        return chip.borrow_mut().read(addr);
                    }
                }
                (ChipType::Dsp1, MappingMode::HiROM) => {
                    // DSP-1 HiROM mapping
                    if matches!(bank, 0x00..=0x1F) && (0x6000..=0x7FFF).contains(&offset) {
                        return chip.borrow_mut().read(addr);
                    }
                }
                (ChipType::Sa1, _) => {
                    // SA-1 Register space: $2200-$23FF in all banks
                    if (0x2200..=0x23FF).contains(&offset) {
                        return chip.borrow_mut().read(addr);
                    }
                    // SA-1 I-RAM: $3000-$37FF in banks $00-$1F, $80-$9F
                    if matches!(bank, 0x00..=0x1F | 0x80..=0x9F)
                        && (0x3000..=0x37FF).contains(&offset)
                    {
                        return chip.borrow_mut().read(addr);
                    }
                    // SA-1 BW-RAM: banks $40-$4F, $60-$6F
                    if matches!(bank, 0x40..=0x4F | 0x60..=0x6F) {
                        return chip.borrow_mut().read(addr);
                    }
                }
                _ => {}
            }
        }

        match self.mapping_mode {
            MappingMode::LoROM => self.read_lorom(addr),
            MappingMode::HiROM => self.read_hirom(addr),
            MappingMode::ExHiROM => self.read_exhirom(addr),
        }
    }

    fn read_lorom(&self, addr: u32) -> u8 {
        let bank = (addr >> 16) as u8;
        let offset = (addr & 0xFFFF) as u16;

        // LoROM mapping: $8000-$FFFF in each bank maps to 32KB chunks
        match bank {
            0x00..=0x7D => {
                if offset >= 0x8000 {
                    let rom_offset =
                        ((bank as usize) << 15) | ((offset as usize - 0x8000) & 0x7FFF);
                    self.read_rom_mirrored(rom_offset)
                } else if matches!(bank, 0x70..=0x7D) && offset < 0x8000 {
                    // SRAM in banks $70-$7D at $0000-$7FFF
                    // Each bank maps to a different 32KB region for large SRAM
                    let sram_offset = ((bank as usize - 0x70) * 0x8000) | (offset as usize);
                    if self.ram.is_empty() {
                        0
                    } else {
                        self.ram[sram_offset % self.ram.len()]
                    }
                } else {
                    0
                }
            }
            0x80..=0xFF => {
                if offset >= 0x8000 {
                    let rom_offset =
                        (((bank as usize) - 0x80) << 15) | ((offset as usize - 0x8000) & 0x7FFF);
                    self.read_rom_mirrored(rom_offset)
                } else if matches!(bank, 0xF0..=0xFF) && offset < 0x8000 {
                    // SRAM in banks $F0-$FF at $0000-$7FFF (mirror of $70-$7D)
                    let sram_offset = ((bank as usize - 0xF0) * 0x8000) | (offset as usize);
                    if self.ram.is_empty() {
                        0
                    } else {
                        self.ram[sram_offset % self.ram.len()]
                    }
                } else {
                    0
                }
            }
            _ => 0,
        }
    }

    fn read_hirom(&self, addr: u32) -> u8 {
        let bank = (addr >> 16) as u8;
        let offset = (addr & 0xFFFF) as u16;

        // HiROM mapping: Full 64KB per bank
        match bank {
            // Banks $00-$1F: ROM at $8000-$FFFF, no SRAM
            0x00..=0x1F => {
                if offset >= 0x8000 {
                    // ROM mirror
                    let rom_offset = ((bank as usize) << 16) | (offset as usize);
                    self.read_rom_mirrored(rom_offset)
                } else {
                    0
                }
            }
            // Banks $20-$3F: SRAM at $6000-$7FFF, ROM at $8000-$FFFF
            0x20..=0x3F => {
                if (0x6000..0x8000).contains(&offset) {
                    // SRAM - each bank maps to a different 8KB region for large SRAM
                    let sram_offset =
                        ((bank as usize - 0x20) & 0x1F) * 0x2000 + (offset as usize - 0x6000);
                    if self.ram.is_empty() {
                        0
                    } else {
                        self.ram[sram_offset % self.ram.len()]
                    }
                } else if offset >= 0x8000 {
                    // ROM mirror
                    let rom_offset = ((bank as usize) << 16) | (offset as usize);
                    self.read_rom_mirrored(rom_offset)
                } else {
                    0
                }
            }
            // Banks $40-$7D: Full ROM access
            0x40..=0x7D => {
                let rom_offset = ((bank as usize) << 16) | (offset as usize);
                self.read_rom_mirrored(rom_offset)
            }
            // Banks $80-$BF: Mirror of $00-$3F
            0x80..=0xBF => {
                if (0x6000..0x8000).contains(&offset) {
                    // SRAM (mirror) - each bank maps to a different 8KB region
                    let sram_offset =
                        ((bank as usize - 0x80) & 0x1F) * 0x2000 + (offset as usize - 0x6000);
                    if self.ram.is_empty() {
                        0
                    } else {
                        self.ram[sram_offset % self.ram.len()]
                    }
                } else if offset >= 0x8000 {
                    // ROM mirror
                    let rom_offset = (((bank - 0x80) as usize) << 16) | (offset as usize);
                    self.read_rom_mirrored(rom_offset)
                } else {
                    0
                }
            }
            // Banks $C0-$FF: Full ROM access (primary area)
            0xC0..=0xFF => {
                let rom_offset = (((bank - 0xC0) as usize) << 16) | (offset as usize);
                self.read_rom_mirrored(rom_offset)
            }
            _ => 0,
        }
    }

    fn read_exhirom(&self, addr: u32) -> u8 {
        let bank = (addr >> 16) as u8;
        let offset = (addr & 0xFFFF) as u16;

        // ExHiROM mapping: Extended HiROM for ROMs up to 8MB
        // Per bsnes board XML (SHVC-1CA0N8S):
        // $C0-$FF:$0000-$FFFF → First 4MB of ROM (offset 0, standard HiROM)
        // $40-$7D:$0000-$FFFF → First 4MB of ROM (offset 0, overlaps $C0-$FF)
        // $00-$3F:$8000-$FFFF → Extended ROM at offset 0x400000 (32KB stride)
        // $80-$BF:$8000-$FFFF → Mirror of $00-$3F
        match bank {
            // Banks $00-$1F: ROM at $8000-$FFFF (extended area, 32KB stride)
            0x00..=0x1F => {
                if offset >= 0x8000 {
                    // Maps to ROM[0x400000 + bank * 0x8000 + (offset - 0x8000)]
                    let rom_offset =
                        0x400000 + (bank as usize) * 0x8000 + (offset as usize - 0x8000);
                    self.read_rom_mirrored(rom_offset)
                } else {
                    0
                }
            }
            // Banks $20-$3F: SRAM at $6000-$7FFF, ROM at $8000-$FFFF (extended area)
            0x20..=0x3F => {
                if (0x6000..0x8000).contains(&offset) {
                    // SRAM - each bank maps to a different 8KB region
                    let sram_offset =
                        ((bank as usize - 0x20) & 0x1F) * 0x2000 + (offset as usize - 0x6000);
                    if self.ram.is_empty() {
                        0
                    } else {
                        self.ram[sram_offset % self.ram.len()]
                    }
                } else if offset >= 0x8000 {
                    // Maps to ROM[0x400000 + bank * 0x8000 + (offset - 0x8000)]
                    let rom_offset =
                        0x400000 + (bank as usize) * 0x8000 + (offset as usize - 0x8000);
                    self.read_rom_mirrored(rom_offset)
                } else {
                    0
                }
            }
            // Banks $40-$7D: First 4MB ROM area (same as $C0-$FF, standard HiROM)
            0x40..=0x7D => {
                let rom_offset = (((bank - 0x40) as usize) << 16) | (offset as usize);
                self.read_rom_mirrored(rom_offset)
            }
            // Banks $80-$9F: Mirror of $00-$1F (extended area)
            0x80..=0x9F => {
                if offset >= 0x8000 {
                    let rom_offset =
                        0x400000 + ((bank - 0x80) as usize) * 0x8000 + (offset as usize - 0x8000);
                    self.read_rom_mirrored(rom_offset)
                } else {
                    0
                }
            }
            // Banks $A0-$BF: Mirror of $20-$3F (extended area)
            0xA0..=0xBF => {
                if (0x6000..0x8000).contains(&offset) {
                    // SRAM (mirror) - each bank maps to a different 8KB region
                    let sram_offset =
                        ((bank as usize - 0xA0) & 0x1F) * 0x2000 + (offset as usize - 0x6000);
                    if self.ram.is_empty() {
                        0
                    } else {
                        self.ram[sram_offset % self.ram.len()]
                    }
                } else if offset >= 0x8000 {
                    let rom_offset =
                        0x400000 + ((bank - 0x80) as usize) * 0x8000 + (offset as usize - 0x8000);
                    self.read_rom_mirrored(rom_offset)
                } else {
                    0
                }
            }
            // Banks $C0-$FF: Primary ROM area (first 4MB)
            0xC0..=0xFF => {
                let rom_offset = (((bank - 0xC0) as usize) << 16) | (offset as usize);
                self.read_rom_mirrored(rom_offset)
            }
            _ => 0,
        }
    }

    fn read_rom_mirrored(&self, rom_offset: usize) -> u8 {
        if self.rom.is_empty() {
            return 0;
        }
        let mirrored = rom_offset % self.rom.len();
        self.rom[mirrored]
    }

    pub fn write(&mut self, addr: u32, val: u8) {
        // Check if this address should be handled by the enhancement chip
        if let Some(ref chip) = self.chip {
            // Chips that own their memory map (e.g. Super FX)
            if chip.borrow().maps_address(addr) {
                chip.borrow_mut().write(addr, val);
                return;
            }

            let bank = (addr >> 16) as u8;
            let offset = (addr & 0xFFFF) as u16;

            match (self.chip_type, self.mapping_mode) {
                (ChipType::Dsp1, MappingMode::LoROM) => {
                    // DSP-1 LoROM mapping - support both PCB variants:
                    // Variant 1: Banks $00-$1F / $80-$9F at $6000-$6FFF (DR writable)
                    if matches!(bank, 0x00..=0x1F | 0x80..=0x9F)
                        && (0x6000..=0x6FFF).contains(&offset)
                    {
                        chip.borrow_mut().write(addr, val);
                        return;
                    }
                    // Variant 2: Banks $20-$3F / $A0-$BF at $8000-$BFFF (DR writable)
                    //   SR at $C000-$FFFF is read-only
                    if matches!(bank, 0x20..=0x3F | 0xA0..=0xBF) && offset >= 0x8000 {
                        chip.borrow_mut().write(addr, val);
                        return;
                    }
                }
                (ChipType::Dsp1, MappingMode::HiROM) => {
                    // DSP-1 HiROM mapping
                    if matches!(bank, 0x00..=0x1F) && (0x6000..=0x7FFF).contains(&offset) {
                        chip.borrow_mut().write(addr, val);
                        return;
                    }
                }
                (ChipType::Sa1, _) => {
                    // SA-1 Register space: $2200-$23FF in all banks
                    if (0x2200..=0x23FF).contains(&offset) {
                        chip.borrow_mut().write(addr, val);
                        return;
                    }
                    // SA-1 I-RAM: $3000-$37FF in banks $00-$1F, $80-$9F
                    if matches!(bank, 0x00..=0x1F | 0x80..=0x9F)
                        && (0x3000..=0x37FF).contains(&offset)
                    {
                        chip.borrow_mut().write(addr, val);
                        return;
                    }
                    // SA-1 BW-RAM: banks $40-$4F, $60-$6F
                    if matches!(bank, 0x40..=0x4F | 0x60..=0x6F) {
                        chip.borrow_mut().write(addr, val);
                        return;
                    }
                }
                _ => {}
            }
        }

        match self.mapping_mode {
            MappingMode::LoROM => self.write_lorom(addr, val),
            MappingMode::HiROM => self.write_hirom(addr, val),
            MappingMode::ExHiROM => self.write_exhirom(addr, val),
        }
    }

    fn write_lorom(&mut self, addr: u32, val: u8) {
        let bank = (addr >> 16) as u8;
        let offset = (addr & 0xFFFF) as u16;

        // SRAM mapping (banks $70-$7D, $F0-$FF at $0000-$7FFF)
        if matches!(bank, 0x70..=0x7D | 0xF0..=0xFF) && offset < 0x8000 && !self.ram.is_empty() {
            let base_bank = if bank >= 0xF0 {
                bank as usize - 0xF0
            } else {
                bank as usize - 0x70
            };
            let ram_offset = (base_bank * 0x8000 + offset as usize) % self.ram.len();
            log(LogCategory::Bus, LogLevel::Trace, || {
                format!(
                    "SNES Cartridge: LoROM SRAM Write ${:06X} = ${:02X}",
                    addr, val
                )
            });
            self.ram[ram_offset] = val;
        }
    }

    fn write_hirom(&mut self, addr: u32, val: u8) {
        let bank = (addr >> 16) as u8;
        let offset = (addr & 0xFFFF) as u16;

        // SRAM mapping (banks $20-$3F, $A0-$BF at $6000-$7FFF)
        if matches!(bank, 0x20..=0x3F | 0xA0..=0xBF)
            && (0x6000..0x8000).contains(&offset)
            && !self.ram.is_empty()
        {
            let base_bank = if bank >= 0xA0 {
                (bank as usize - 0xA0) & 0x1F
            } else {
                (bank as usize - 0x20) & 0x1F
            };
            let ram_offset = (base_bank * 0x2000 + (offset as usize - 0x6000)) % self.ram.len();
            log(LogCategory::Bus, LogLevel::Trace, || {
                format!(
                    "SNES Cartridge: HiROM SRAM Write ${:06X} = ${:02X}",
                    addr, val
                )
            });
            self.ram[ram_offset] = val;
        }
    }

    fn write_exhirom(&mut self, addr: u32, val: u8) {
        let bank = (addr >> 16) as u8;
        let offset = (addr & 0xFFFF) as u16;

        // SRAM mapping (banks $20-$3F, $A0-$BF at $6000-$7FFF, same as HiROM)
        if matches!(bank, 0x20..=0x3F | 0xA0..=0xBF)
            && (0x6000..0x8000).contains(&offset)
            && !self.ram.is_empty()
        {
            let base_bank = if bank >= 0xA0 {
                (bank as usize - 0xA0) & 0x1F
            } else {
                (bank as usize - 0x20) & 0x1F
            };
            let ram_offset = (base_bank * 0x2000 + (offset as usize - 0x6000)) % self.ram.len();
            log(LogCategory::Bus, LogLevel::Trace, || {
                format!(
                    "SNES Cartridge: ExHiROM SRAM Write ${:06X} = ${:02X}",
                    addr, val
                )
            });
            self.ram[ram_offset] = val;
        }
    }

    pub fn rom_size(&self) -> usize {
        self.rom.len()
    }

    pub fn has_smc_header(&self) -> bool {
        self.header_offset == 512
    }

    /// Get the enhancement chip type
    #[allow(dead_code)]
    pub fn chip_type(&self) -> ChipType {
        self.chip_type
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_hirom(&self) -> bool {
        self.mapping_mode == MappingMode::HiROM
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_exhirom(&self) -> bool {
        self.mapping_mode == MappingMode::ExHiROM
    }

    /// Tick the enhancement chip (if present) for the given number of master cycles.
    /// Chips that run asynchronously (Super FX) catch up to the SNES CPU here.
    pub fn tick_chip(&mut self, master_cycles: u32) {
        if let Some(ref chip) = self.chip {
            chip.borrow_mut().tick(master_cycles as u64);
        }
    }

    /// Whether the enhancement chip decodes this address itself (used by the
    /// bus for the $2000-$5FFF expansion area).
    pub fn chip_maps_address(&self, addr: u32) -> bool {
        self.chip
            .as_ref()
            .is_some_and(|chip| chip.borrow().maps_address(addr))
    }

    /// Level of the enhancement chip's IRQ output.
    pub fn chip_irq(&self) -> bool {
        self.chip
            .as_ref()
            .is_some_and(|chip| chip.borrow().irq_line())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_load_too_small() {
        let data = vec![0; 1024];
        assert!(Cartridge::load(&data).is_err());
    }

    #[test]
    fn test_load_with_smc_header() {
        let mut data = vec![0; 512 + 0x8000]; // 512-byte header + 32KB ROM
                                              // SMC header
        data.iter_mut().take(512).for_each(|x| *x = 0xFF);

        let cart = Cartridge::load(&data).unwrap();
        assert_eq!(cart.header_offset, 512);
        assert_eq!(cart.rom.len(), 0x8000);
    }

    #[test]
    fn test_load_without_header() {
        let data = vec![0; 0x8000]; // 32KB ROM, no header

        let cart = Cartridge::load(&data).unwrap();
        assert_eq!(cart.header_offset, 0);
        assert_eq!(cart.rom.len(), 0x8000);
    }

    #[test]
    fn test_read_rom_lorom() {
        let mut data = vec![0; 0x8000];
        data[0] = 0x42; // First byte

        let cart = Cartridge::load(&data).unwrap();

        // Bank 0, offset $8000 should read first ROM byte (LoROM)
        assert_eq!(cart.read(0x008000), 0x42);
        // Bank 0x80, offset $8000 should also read first ROM byte (mirror)
        assert_eq!(cart.read(0x808000), 0x42);
    }

    #[test]
    fn test_read_rom_hirom() {
        // Create a ROM large enough for HiROM with valid header
        let mut data = vec![0; 0x10000];

        // Set up HiROM header at $FFC0
        let header_offset = 0xFFC0;
        data[header_offset + 0x15] = 0x01; // Mapper type
        data[header_offset + 0x17] = 0x09; // ROM size
        data[header_offset + 0x1C] = 0x00; // Checksum complement low
        data[header_offset + 0x1D] = 0x00; // Checksum complement high
        data[header_offset + 0x1E] = 0xFF; // Checksum low
        data[header_offset + 0x1F] = 0xFF; // Checksum high
        data[header_offset + 0x3C] = 0x00; // Reset vector low
        data[header_offset + 0x3D] = 0x80; // Reset vector high

        // Put test data at ROM start
        data[0] = 0x42;

        let cart = Cartridge::load(&data).unwrap();
        assert!(cart.is_hirom());

        // In HiROM, bank $C0 maps directly to ROM start
        assert_eq!(cart.read(0xC00000), 0x42);
    }

    #[test]
    fn test_write_read_ram_lorom() {
        let mut data = vec![0; 0x8000];
        // Set SRAM size byte at LoROM header + $18 = $7FD8
        data[0x7FD8] = 0x05; // 32KB SRAM
        let mut cart = Cartridge::load(&data).unwrap();
        assert!(!cart.is_hirom()); // Should be LoROM

        // Write to SRAM (bank $70, offset $0000)
        cart.write(0x700000, 0x55);

        // Read back
        assert_eq!(cart.ram[0], 0x55);
        assert_eq!(cart.read(0x700000), 0x55);
    }

    #[test]
    fn test_no_sram_when_header_says_none() {
        let data = vec![0; 0x8000]; // SRAM size byte is 0
        let cart = Cartridge::load(&data).unwrap();
        assert!(cart.ram.is_empty());

        // Reading SRAM region should return 0
        assert_eq!(cart.read(0x700000), 0);

        // Writing should have no effect
        let mut cart = cart;
        cart.write(0x700000, 0x55);
        assert_eq!(cart.read(0x700000), 0);
    }

    #[test]
    fn test_write_read_ram_hirom() {
        // Create HiROM ROM with valid header
        let mut data = vec![0; 0x10000];

        // Set up HiROM header at $FFC0
        let header_offset = 0xFFC0;
        data[header_offset + 0x15] = 0x01; // Mapper type
        data[header_offset + 0x17] = 0x09; // ROM size
        data[header_offset + 0x18] = 0x05; // SRAM size: 32KB
        data[header_offset + 0x1C] = 0x00; // Checksum complement low
        data[header_offset + 0x1D] = 0x00; // Checksum complement high
        data[header_offset + 0x1E] = 0xFF; // Checksum low
        data[header_offset + 0x1F] = 0xFF; // Checksum high
        data[header_offset + 0x3C] = 0x00; // Reset vector low
        data[header_offset + 0x3D] = 0x80; // Reset vector high

        let mut cart = Cartridge::load(&data).unwrap();
        assert!(cart.is_hirom());

        // Write to SRAM (bank $20, offset $6000-$7FFF)
        cart.write(0x206000, 0xAA);

        // Read back
        assert_eq!(cart.ram[0], 0xAA);
        assert_eq!(cart.read(0x206000), 0xAA);
    }

    #[test]
    fn test_mapping_mode_detection() {
        // LoROM: header at $7FC0 should score higher
        let mut lorom_data = vec![0; 0x8000];
        lorom_data[0x7FC0 + 0x15] = 0x01; // Valid mapper
        lorom_data[0x7FC0 + 0x17] = 0x09; // Valid size
        lorom_data[0x7FC0 + 0x3C] = 0x00; // Reset vector
        lorom_data[0x7FC0 + 0x3D] = 0x80;

        let lorom_cart = Cartridge::load(&lorom_data).unwrap();
        assert!(!lorom_cart.is_hirom());

        // HiROM: header at $FFC0 should score higher
        let mut hirom_data = vec![0; 0x10000];
        hirom_data[0xFFC0 + 0x15] = 0x01; // Valid mapper
        hirom_data[0xFFC0 + 0x17] = 0x09; // Valid size
        hirom_data[0xFFC0 + 0x1C] = 0x00; // Checksum complement
        hirom_data[0xFFC0 + 0x1D] = 0x00;
        hirom_data[0xFFC0 + 0x1E] = 0xFF; // Checksum
        hirom_data[0xFFC0 + 0x1F] = 0xFF;
        hirom_data[0xFFC0 + 0x3C] = 0x00; // Reset vector
        hirom_data[0xFFC0 + 0x3D] = 0x80;

        let hirom_cart = Cartridge::load(&hirom_data).unwrap();
        assert!(hirom_cart.is_hirom());
    }

    #[test]
    fn test_exhirom_detection_0x25() {
        // Create an ExHiROM ROM with map mode byte $25
        let mut data = vec![0; 0x10000];

        // Set up ExHiROM header at $FFC0
        let header_offset = 0xFFC0;
        data[header_offset + 0x15] = 0x25; // ExHiROM map mode
        data[header_offset + 0x17] = 0x0A; // ROM size (8MB)
        data[header_offset + 0x1C] = 0x00; // Checksum complement
        data[header_offset + 0x1D] = 0x00;
        data[header_offset + 0x1E] = 0xFF; // Checksum
        data[header_offset + 0x1F] = 0xFF;
        data[header_offset + 0x3C] = 0x00; // Reset vector
        data[header_offset + 0x3D] = 0x80;

        let cart = Cartridge::load(&data).unwrap();
        assert!(cart.is_exhirom());
        assert!(!cart.is_hirom());
    }

    #[test]
    fn test_exhirom_detection_0x35() {
        // Create an ExHiROM ROM with map mode byte $35 (FastROM)
        let mut data = vec![0; 0x10000];

        // Set up ExHiROM header at $FFC0
        let header_offset = 0xFFC0;
        data[header_offset + 0x15] = 0x35; // ExHiROM + FastROM map mode
        data[header_offset + 0x17] = 0x0A; // ROM size (8MB)
        data[header_offset + 0x1C] = 0x00; // Checksum complement
        data[header_offset + 0x1D] = 0x00;
        data[header_offset + 0x1E] = 0xFF; // Checksum
        data[header_offset + 0x1F] = 0xFF;
        data[header_offset + 0x3C] = 0x00; // Reset vector
        data[header_offset + 0x3D] = 0x80;

        let cart = Cartridge::load(&data).unwrap();
        assert!(cart.is_exhirom());
    }

    #[test]
    fn test_exhirom_read_banks_00_3f() {
        // Create an ExHiROM ROM
        let mut data = vec![0; 0x800000]; // 8MB ROM for proper testing

        // Set up ExHiROM header at $FFC0
        let header_offset = 0xFFC0;
        data[header_offset + 0x15] = 0x25; // ExHiROM
        data[header_offset + 0x17] = 0x0C; // ROM size (8MB)
        data[header_offset + 0x1C] = 0x00; // Checksum complement
        data[header_offset + 0x1D] = 0x00;
        data[header_offset + 0x1E] = 0xFF; // Checksum
        data[header_offset + 0x1F] = 0xFF;
        data[header_offset + 0x3C] = 0x00; // Reset vector
        data[header_offset + 0x3D] = 0x80;

        // $00-$3F:$8000-$FFFF maps to extended ROM area at offset 0x400000
        // 32KB stride: $00:$8000 → ROM[0x400000], $01:$8000 → ROM[0x408000]
        data[0x400000] = 0xAB;
        // $01:$8000 → ROM[0x400000 + 1 * 0x8000] = ROM[0x408000]
        data[0x408000] = 0xCD;

        let cart = Cartridge::load(&data).unwrap();
        assert!(cart.is_exhirom());

        // Bank $00:$8000 → ROM[0x400000] (extended area)
        assert_eq!(cart.read(0x008000), 0xAB);
        // Bank $01:$8000 → ROM[0x408000] (32KB stride)
        assert_eq!(cart.read(0x018000), 0xCD);
    }

    #[test]
    fn test_exhirom_read_banks_40_7d() {
        // Create an ExHiROM ROM large enough to test banks $40-$7D
        let mut data = vec![0; 0x800000]; // 8MB ROM

        // For ExHiROM, the header is at $40FFC0 for large ROMs
        // But detection looks at $FFC0 first, so put a valid ExHiROM header there
        let header_offset = 0xFFC0;
        data[header_offset + 0x15] = 0x25; // ExHiROM
        data[header_offset + 0x17] = 0x0C; // ROM size (8MB)
        data[header_offset + 0x1C] = 0x00; // Checksum complement
        data[header_offset + 0x1D] = 0x00;
        data[header_offset + 0x1E] = 0xFF; // Checksum
        data[header_offset + 0x1F] = 0xFF;
        data[header_offset + 0x3C] = 0x00; // Reset vector
        data[header_offset + 0x3D] = 0x80;

        // Put test data - $40-$7D maps to first 4MB (offset 0)
        // $40:$0000 → ROM[((0x40-0x40) << 16) | 0] = ROM[0]
        data[0x000000] = 0xCD; // Bank $40:$0000
        data[0x001234] = 0xEF; // Bank $40:$1234

        let cart = Cartridge::load(&data).unwrap();
        assert!(cart.is_exhirom());

        // Banks $40-$7D map to first 4MB of ROM (same area as $C0-$FF)
        assert_eq!(cart.read(0x400000), 0xCD);
        assert_eq!(cart.read(0x401234), 0xEF);
    }

    #[test]
    fn test_exhirom_read_banks_c0_ff() {
        // Create an ExHiROM ROM
        let mut data = vec![0; 0x10000];

        // Set up ExHiROM header at $FFC0
        let header_offset = 0xFFC0;
        data[header_offset + 0x15] = 0x25; // ExHiROM
        data[header_offset + 0x17] = 0x0A; // ROM size

        // Put test data
        data[0xC000] = 0x12;
        data[0xC001] = 0x34;

        let cart = Cartridge::load(&data).unwrap();

        // Banks $C0-$FF map directly to ROM
        assert_eq!(cart.read(0xC0C000), 0x12);
        assert_eq!(cart.read(0xC0C001), 0x34);
    }

    #[test]
    fn test_exhirom_sram_write_read() {
        // Create an ExHiROM ROM
        let mut data = vec![0; 0x10000];

        // Set up ExHiROM header at $FFC0
        let header_offset = 0xFFC0;
        data[header_offset + 0x15] = 0x25; // ExHiROM
        data[header_offset + 0x17] = 0x0A; // ROM size
        data[header_offset + 0x18] = 0x05; // SRAM size: 32KB

        let mut cart = Cartridge::load(&data).unwrap();
        assert!(cart.is_exhirom());

        // Write to SRAM (bank $20, offset $6000-$7FFF, same as HiROM)
        cart.write(0x206000, 0x55);
        cart.write(0x207FFF, 0xAA);

        // Read back
        assert_eq!(cart.ram[0], 0x55);
        assert_eq!(cart.ram[0x1FFF], 0xAA);
        assert_eq!(cart.read(0x206000), 0x55);
        assert_eq!(cart.read(0x207FFF), 0xAA);

        // Test mirror in $A0-$BF range (bank $A0 mirrors bank $20, bank $A1 mirrors bank $21)
        assert_eq!(cart.read(0xA06000), 0x55);
        cart.write(0xA16001, 0x77);
        // Bank $A1 mirrors bank $21 (second 8KB SRAM page), not bank $20
        assert_eq!(cart.read(0x216001), 0x77);
    }

    #[test]
    fn test_exhirom_mirror_banks_80_bf() {
        // Create an ExHiROM ROM
        let mut data = vec![0; 0x800000]; // 8MB ROM

        // Set up ExHiROM header at $FFC0
        let header_offset = 0xFFC0;
        data[header_offset + 0x15] = 0x25; // ExHiROM
        data[header_offset + 0x17] = 0x0C; // ROM size (8MB)
        data[header_offset + 0x1C] = 0x00; // Checksum complement
        data[header_offset + 0x1D] = 0x00;
        data[header_offset + 0x1E] = 0xFF; // Checksum
        data[header_offset + 0x1F] = 0xFF;
        data[header_offset + 0x3C] = 0x00; // Reset vector
        data[header_offset + 0x3D] = 0x80;

        // $80-$BF mirrors $00-$3F (extended area at ROM[0x400000+])
        // $80:$8000 → ROM[0x400000 + 0 * 0x8000] = ROM[0x400000]
        data[0x400000] = 0x99;
        // Also check that $00:$8000 maps to the same place (mirrors $80-$9F)
        // And $C0:$8000 maps to first 4MB: ROM[0x8000]
        data[0x8000] = 0x88;

        let cart = Cartridge::load(&data).unwrap();

        // Banks $80-$BF at $8000-$FFFF mirror $00-$3F (extended area)
        // $80:$8000 → ROM[0x400000]
        assert_eq!(cart.read(0x808000), 0x99);
        // $00:$8000 → ROM[0x400000] (same as $80:$8000)
        assert_eq!(cart.read(0x008000), 0x99);
        // $C0:$8000 → ROM[0x8000] (first 4MB, different from $00/$80)
        assert_eq!(cart.read(0xC08000), 0x88);
    }
}
