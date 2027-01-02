//! NES (Nintendo Entertainment System) emulation implementation.
//!
//! This module provides a complete NES system emulator using the reusable 6502 CPU core
//! from `emu_core`, along with NES-specific components:
//!
//! - **CPU**: Ricoh 2A03 (6502 without decimal mode)
//! - **PPU**: 2C02 Picture Processing Unit that draws dot by dot
//! - **APU**: Audio Processing Unit with 2 pulse channels (expandable)
//! - **Mappers**: 156 cartridge mappers
//! - **Controllers**: Pads for up to four players, light gun and paddle
//! - **Timing**: Both NTSC (1.789773 MHz) and PAL (1.662607 MHz) modes
//!
//! ## Supported Mappers
//!
//! See [`mappers::name`] and the README of the crate.
//!
//! ## PPU Features
//!
//! - 256x240 resolution
//! - 64-color master palette
//! - 8 background palettes (4 colors each)
//! - 8 sprite palettes (4 colors each)
//! - Scrolling with nametable switching
//! - Sprite rendering (8x8 and 8x16 modes)
//! - Sprite priority and flipping
//! - Sprite 0 hit detection
//! - Dot-by-dot rendering (handles register changes in the middle of a line)
//!
//! ## APU Features
//!
//! - 2 pulse channels with duty cycle control
//! - **Sweep units** for frequency modulation (pitch bending) on both pulse channels
//! - Triangle channel with 32-step waveform
//! - Noise channel with pseudo-random LFSR
//! - DMC channel with full sample playback support
//!   - Memory reads from CPU address space
//!   - IRQ generation on completion
//!   - Loop support
//! - Length counter and envelope support
//! - Frame counter (4-step and 5-step modes)
//! - APU IRQ support (frame counter and DMC)
//! - 44.1 kHz audio output with non-linear mixing
//!
//! ## Timing Model
//!
//! The emulator uses **cycle-accurate PPU execution** for precise NMI/VBlank timing:
//!
//! - **NTSC**: ~29,780 CPU cycles per frame (~60.1 Hz)
//! - **PAL**: ~33,247 CPU cycles per frame (~50.0 Hz)
//! - **PPU Clock**: 3x CPU clock (3 PPU dots per CPU cycle), 3.2x on PAL
//! - **VBlank**: Automatically set at scanline 241, dot 1
//! - **NMI**: Triggered precisely when VBlank flag set (if NMI enabled)
//! - **Scanline IRQs**: Synthesized for mappers like MMC3
//!
//! **Cycle-Accurate Features:**
//! - VBlank flag set at exact cycle (scanline 241, dot 1)
//! - $2002 read race condition handling (reading during VBlank transition)
//! - NMI suppression when reading $2002 at VBlank start
//! - Sprite flags cleared at scanline 261, dot 1 (pre-render scanline)
//! - Odd frame cycle skip (the last dot of the pre-render scanline, when rendering is enabled)
//!
//! This provides excellent accuracy for games with tight timing requirements
//! while maintaining good performance.

#![allow(clippy::upper_case_acronyms)]
#![allow(clippy::unnecessary_cast)]
#![allow(clippy::manual_range_contains)]
#![allow(clippy::let_and_return)]

mod apu;
mod bus;
mod cartridge;
mod cheats;
mod cpu;
mod debugger;
mod expansion;
pub mod input;
mod mappers;
mod picture_chip;
mod ppu;
pub mod ppu_renderer;
mod rom_corrections;
pub mod rom_db;
mod save_state;
#[cfg(test)]
mod smoke_tests;
#[cfg(test)]
mod testrom_harness;
mod unif;
mod vs;

// Re-export only the inspector-facing PPU types so the GUI doesn't accidentally
// depend on PPU internals as stable API.
pub use ppu::{Sprite0Config, Sprite0Status};

use crate::cartridge::Mirroring;
use apu::OutputFilter;
use bus::NesBus;
use cpu::NesCpu;
use emu_core::debug::Debugger;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::media::SaveFile;
use emu_core::options::{self, MachineOption, OptionError};
use emu_core::{apu::TimingMode, types::Frame, MountKind, MountPointInfo, System};
use input::Controllers;
use picture_chip::PictureChip;
use ppu::Ppu;
use ppu_renderer::{NesPpuRenderer, SoftwareNesPpuRenderer};
use std::borrow::Cow;
use std::collections::HashMap;
use std::rc::Rc;

/// Debug information for the NES system.
///
/// Provides runtime information about the loaded cartridge and system state
/// for display in debug overlays.
#[derive(Debug, Clone)]
pub struct DebugInfo {
    /// Current timing mode (NTSC or PAL)
    pub timing_mode: TimingMode,
    /// Human-readable mapper name (e.g., "MMC3/TxROM")
    pub mapper_name: String,
    /// iNES mapper number (0-4095 for iNES 2.0)
    pub mapper_number: u16,
    /// Number of 16KB PRG banks
    pub prg_banks: usize,
    /// Number of 8KB CHR banks (0 for CHR-RAM)
    pub chr_banks: usize,
}

/// Cartridge information for the inspector tab.
///
/// Contains metadata about the loaded cartridge including ROM database overrides.
#[derive(Debug, Clone)]
pub struct CartridgeInfo {
    /// Mapper number being used (after any DB overrides)
    pub mapper: u16,
    /// Submapper number from iNES 2.0 header (0-15)
    pub submapper: u8,
    /// Human-readable mapper name
    pub mapper_name: String,
    /// Mirroring mode being used (after any DB overrides)
    pub mirroring: String,
    /// Timing mode (NTSC or PAL)
    pub timing: TimingMode,
    /// CRC32 checksum of the entire ROM file (including header)
    pub crc32: u32,
    /// PRG ROM size in bytes
    pub prg_size: usize,
    /// CHR ROM size in bytes (0 for CHR-RAM)
    pub chr_size: usize,
    /// Mapper number from iNES header (before DB override)
    pub header_mapper: u16,
    /// Submapper number from iNES 2.0 header
    pub header_submapper: u8,
    /// Mirroring mode from iNES header (before DB override)
    pub header_mirroring: String,
    /// Whether mapper was overridden by ROM database
    pub db_mapper_override: bool,
    /// Whether mirroring was overridden by ROM database
    pub db_mirroring_override: bool,
    /// Board name from ROM database (if available)
    pub board_name: Option<String>,
}

/// Tile viewer data for debugging PPU graphics.
///
/// Contains CHR data, palettes, and PPU state for visualization.
#[derive(Debug, Clone)]
pub struct TileViewerData {
    /// CHR data (pattern tables) - typically 8KB for NES
    /// Uses Rc to avoid cloning the full CHR data on every call
    pub chr_data: Rc<Vec<u8>>,
    /// Palette data - 32 bytes (4 colors x 8 palettes)
    pub palette: Vec<u8>,
    /// NES master palette for color lookup (64 colors, RGB as 0xFFRRGGBB)
    pub master_palette: Vec<u32>,
    /// OAM data - 256 bytes (64 sprites x 4 bytes each)
    pub oam: Vec<u8>,
    /// VRAM data - 2KB nametables
    pub vram: Vec<u8>,
    /// Whether this is CHR-RAM (true) or CHR-ROM (false)
    pub chr_is_ram: bool,
    /// Current PPUCTRL value
    pub ppuctrl: u8,
    /// Current PPUMASK value
    pub ppumask: u8,
    /// Current X scroll value
    pub scroll_x: u8,
    /// Current Y scroll value
    pub scroll_y: u8,
    /// Current mirroring mode as string
    pub mirroring: String,
    /// Current sprite 0 hit status (for the inspector)
    pub sprite0_status: ppu::Sprite0Status,
    /// Current sprite 0 configuration (for the inspector)
    pub sprite0_config: ppu::Sprite0Config,
}

/// Program counter hotspot tracking for performance analysis.
///
/// Tracks the most frequently executed addresses to help identify
/// performance bottlenecks and infinite loops.
#[derive(Debug, Clone, Copy, Default)]
pub struct PcHotspot {
    /// Program counter address
    pub pc: u16,
    /// Number of times this address was executed in the frame
    pub count: u16,
}

/// Runtime statistics for debugging and performance monitoring.
///
/// Collected each frame and available via `get_runtime_stats()`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RuntimeStats {
    /// Current frame number (wraps at u64::MAX)
    pub frame_index: u64,
    /// Number of CPU instructions executed this frame
    pub cpu_steps: u32,
    /// Total CPU cycles used this frame
    pub cpu_cycles: u32,
    /// Number of IRQ interrupts fired this frame
    pub irqs: u32,
    /// Number of NMI interrupts fired this frame
    pub nmis: u32,
    /// Number of MMC3 A12 rising edges this frame (for IRQ timing)
    pub mmc3_a12_edges: u32,
    /// Current PPUCTRL register value
    pub ppu_ctrl: u8,
    /// Current PPUMASK register value
    pub ppu_mask: u8,
    /// Current VBlank flag state
    pub ppu_vblank: bool,
    /// Current program counter
    pub pc: u16,
    /// Reset vector ($FFFC)
    pub vec_reset: u16,
    /// NMI vector ($FFFA)
    pub vec_nmi: u16,
    /// IRQ vector ($FFFE)
    pub vec_irq: u16,
    /// Top 3 most frequently executed addresses this frame
    pub pc_hotspots: [PcHotspot; 3],
}

/// Whether this is the image of a cartridge, as iNES, NES 2.0 or UNIF
pub fn is_cartridge(data: &[u8]) -> bool {
    data.len() >= 16 && (data.starts_with(b"NES\x1A") || data.starts_with(unif::MAGIC))
}

/// Mount point of the save file of a cartridge with a battery
pub const SAVE_RAM: &str = "SaveRam";

/// Mount point of the ROMs for the other computer of an arcade machine with two, if they
/// are in a file of their own
pub const SECOND_COMPUTER: &str = "SecondComputer";

/// NES system implementation.
///
/// Combines the 6502 CPU, PPU, APU, and cartridge mappers into a complete
/// NES emulator. Implements the `System` trait from `emu_core` for integration
/// with the frontend.
#[derive(Debug)]
pub struct NesSystem {
    /// The cartridge has a battery that keeps its RAM
    has_battery: bool,
    save_file: SaveFile,
    cpu: NesCpu,
    timing: TimingMode,
    cartridge_loaded: bool,
    frame_index: u64,
    last_stats: RuntimeStats,
    renderer: Box<dyn NesPpuRenderer>,
    /// Instruction tracer for debugging
    instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    /// Breakpoint manager for debugging
    breakpoint_manager: emu_core::breakpoints::BreakpointManager,
    /// Total CPU cycles executed since reset
    total_cycles: u64,
    /// Cartridge information for inspector
    cartridge_info: Option<CartridgeInfo>,
    /// What the user has plugged in. Otherwise it is what the game needs.
    chosen_controllers: Option<Controllers>,
    game_controllers: Controllers,
    /// The codes that the user has given
    cheats: String,
    /// The picture chip of the arcade machine, if the user has chosen it
    chosen_chip: Option<PictureChip>,
    /// The switches in the arcade machine
    switches: u8,
    /// The second computer of an arcade machine with two
    second: Option<Box<NesSystem>>,
    /// The cartridge, if it has the ROMs of only one of the two computers
    half: Option<Box<cartridge::Cartridge>>,
    /// Leave out what a TV hid behind its frame
    hides_edges: bool,
}

/// The part of the picture that is left when its edges are hidden: X, Y, width and
/// height. The size of the hidden part differed from TV to TV. This one covers what
/// games leave there because it was not seen: 8 pixels at the sides, where columns of
/// tiles are changed, and the last 16 lines, which Micro Machines turns off to have
/// time for that, but not always.
const INNER: [usize; 4] = [8, 8, 240, 216];

/// What the CPU did during a frame
#[derive(Default)]
struct Counts {
    steps: u32,
    cycles: u32,
    irqs: u32,
    nmis: u32,
}

/// The switches in an arcade machine
const SWITCHES: [(&str, &str); 8] = [
    ("dip_switch_1", "DIP switch 1"),
    ("dip_switch_2", "DIP switch 2"),
    ("dip_switch_3", "DIP switch 3"),
    ("dip_switch_4", "DIP switch 4"),
    ("dip_switch_5", "DIP switch 5"),
    ("dip_switch_6", "DIP switch 6"),
    ("dip_switch_7", "DIP switch 7"),
    ("dip_switch_8", "DIP switch 8"),
];

impl NesSystem {
    /// Set the buttons of a player's pad, 0 to 3 (bits 0..7 correspond to controller buttons).
    pub fn set_controller(&mut self, idx: usize, state: u8) {
        if let (2.., Some(second)) = (idx, &mut self.second) {
            second.set_controller(idx - 2, state);
        } else if let Some(b) = self.cpu.bus_mut() {
            b.press(idx, state);
        }
    }

    fn controllers(&self) -> Controllers {
        self.chosen_controllers.unwrap_or(self.game_controllers)
    }

    fn connect_controllers(&mut self) {
        let kind = self.controllers();
        if let Some(bus) = self.cpu.bus_mut() {
            bus.ports.kind = kind;
        }
    }

    fn connect_cheats(&mut self) {
        if let (Some(bus), Ok(cheats)) = (self.cpu.bus_mut(), cheats::parse(&self.cheats)) {
            bus.cheats = cheats;
        }
    }

    /// Whether this is an arcade machine
    pub fn is_arcade(&self) -> bool {
        let bus = self.cpu.bus();
        bus.is_some_and(|bus| bus.cabinet.is_some())
    }

    /// Give the arcade machine what the user has chosen for it
    fn set_up_cabinet(&mut self) {
        let (chip, switches) = (self.chosen_chip, self.switches);
        let Some(bus) = self.cpu.bus_mut() else {
            return;
        };
        if let Some(cabinet) = &mut bus.cabinet {
            cabinet.switches = switches;
            bus.ppu.set_chip(chip.unwrap_or(cabinet.game.chip));
        }
        if let Some(second) = &mut self.second {
            (second.chosen_chip, second.switches) = (chip, switches);
            second.set_up_cabinet();
        }
    }

    /// Plug in what the game with this name needs, if its header did not say it
    pub fn set_game_name(&mut self, name: &str) {
        if self.game_controllers == Controllers::Pads {
            self.game_controllers = Controllers::from_name(name).unwrap_or_default();
            self.connect_controllers();
        }
    }

    pub fn pad_count(&self) -> usize {
        if self.controllers().has_four_pads() || self.second.is_some() {
            4
        } else {
            2
        }
    }

    /// Size of the picture of a game for the console
    pub fn resolution(&self) -> (usize, usize) {
        if self.crops() {
            (INNER[2], INNER[3])
        } else {
            (256, 240)
        }
    }

    /// Whether the edges are left out. The monitor of an arcade machine shows them.
    fn crops(&self) -> bool {
        self.hides_edges && !self.is_arcade()
    }

    /// Point the light gun at a position in the picture, from 0 to 1
    pub fn set_light_gun(&mut self, position: Option<[f32; 2]>, trigger: bool) {
        let position = position.map(|[x, y]| {
            if !self.crops() {
                return [x, y];
            }
            let [left, top, width, height] = INNER.map(|n| n as f32);
            [(left + x * width) / 256.0, (top + y * height) / 240.0]
        });
        if let Some(bus) = self.cpu.bus_mut() {
            if bus.ports.kind == Controllers::Zapper {
                bus.ports.aim(position, trigger);
            }
        }
    }

    /// Whether the game is for a light gun, which [`Self::set_light_gun`] points
    pub fn uses_light_gun(&self) -> bool {
        self.controllers() == Controllers::Zapper
    }

    /// Whether the mouse turns a knob
    pub fn uses_mouse(&self) -> bool {
        self.controllers().has_paddle()
    }

    /// Step on the spots 1 to 12 of the mat, from bit 0
    pub fn set_mat(&mut self, spots: u16) {
        if let Some(bus) = self.cpu.bus_mut() {
            bus.ports.mat = spots;
        }
    }

    /// Turn the knob of the paddle, to the right if `motion` is positive
    pub fn turn_paddle(&mut self, motion: f32, button: bool) {
        if let Some(bus) = self.cpu.bus_mut() {
            if bus.ports.kind.has_paddle() {
                bus.ports.turn(motion, button);
            }
        }
    }

    /// Set the PPU renderer
    pub fn set_renderer(&mut self, renderer: Box<dyn NesPpuRenderer>) {
        self.renderer = renderer;
    }

    /// Get audio samples from the APU
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        let Some(bus) = self.cpu.bus_mut() else {
            return vec![0; count];
        };
        let mut samples = bus.take_samples(count);
        if let Some(second) = &mut self.second {
            let others = second.get_audio_samples(count);
            for (sample, other) in samples.iter_mut().zip(others) {
                *sample = sample.saturating_add(other);
            }
        }
        samples
    }

    fn output_filter(&self) -> OutputFilter {
        let bus = self.cpu.bus();
        bus.map_or_else(OutputFilter::default, |b| b.apu.borrow().output_filter())
    }

    /// Set timing mode (NTSC/PAL)
    pub fn set_timing(&mut self, timing: TimingMode) {
        self.timing = timing;
        if let Some(b) = self.cpu.bus_mut() {
            b.apu.borrow_mut().set_timing(timing);
        }
    }

    /// Get current timing mode
    pub fn timing(&self) -> TimingMode {
        self.timing
    }

    /// Get debug information for the GUI overlay.
    pub fn get_debug_info(&self) -> DebugInfo {
        let mut mapper_name = "Unknown".to_string();
        let mut mapper_number = 0u16;
        let mut prg_banks = 0;
        let mut chr_banks = 0;

        if let Some(b) = self.cpu.bus() {
            if let Some(num) = b.mapper_number() {
                mapper_number = num;
                mapper_name = mappers::name(num).to_string();
                prg_banks = (b.prg_rom_size() / 16384).max(1); // 16KB banks
            }

            chr_banks = if b.ppu.chr.is_empty() {
                0 // CHR-RAM
            } else {
                (b.ppu.chr.len() / 8192).max(1) // 8KB banks
            };
        }

        DebugInfo {
            timing_mode: self.timing,
            mapper_name,
            mapper_number,
            prg_banks,
            chr_banks,
        }
    }

    /// Get tile viewer data for debugging PPU graphics.
    ///
    /// Returns CHR data, palette, and PPU state for visualization in a tile viewer.
    pub fn get_tile_viewer_data(&self) -> TileViewerData {
        if let Some(b) = self.cpu.bus() {
            let mirroring_str = format!("{:?}", b.ppu.get_mirroring());
            TileViewerData {
                chr_data: Rc::new(b.ppu.chr.clone()),
                palette: b.ppu.palette.to_vec(),
                master_palette: b.ppu.get_master_palette(),
                oam: b.ppu.oam.to_vec(),
                vram: b.ppu.vram.to_vec(),
                chr_is_ram: b.ppu.chr_is_ram(),
                ppuctrl: b.ppu.ctrl(),
                ppumask: b.ppu.mask(),
                scroll_x: b.ppu.scroll_x(),
                scroll_y: b.ppu.scroll_y(),
                mirroring: mirroring_str,
                sprite0_status: b.ppu.sprite0_status(),
                sprite0_config: b.ppu.sprite0_config.clone(),
            }
        } else {
            // Return empty data if no bus is available
            TileViewerData {
                chr_data: Rc::new(Vec::new()),
                palette: Vec::new(),
                master_palette: Vec::new(),
                oam: Vec::new(),
                vram: Vec::new(),
                chr_is_ram: false,
                ppuctrl: 0,
                ppumask: 0,
                scroll_x: 0,
                scroll_y: 0,
                mirroring: "Unknown".to_string(),
                sprite0_status: ppu::Sprite0Status::default(),
                sprite0_config: ppu::Sprite0Config::default(),
            }
        }
    }

    /// Get the current sprite 0 hit configuration.
    pub fn get_sprite0_config(&self) -> ppu::Sprite0Config {
        self.cpu
            .bus()
            .map(|b| b.ppu.sprite0_config.clone())
            .unwrap_or_default()
    }

    /// Update the sprite 0 hit configuration.
    pub fn set_sprite0_config(&mut self, config: ppu::Sprite0Config) {
        if let Some(b) = self.cpu.bus_mut() {
            b.ppu.sprite0_config = config;
        }
    }

    /// Get cartridge information for the inspector tab.
    ///
    /// Returns metadata about the loaded cartridge including ROM database overrides.
    pub fn get_cartridge_info(&self) -> Option<CartridgeInfo> {
        self.cartridge_info.clone()
    }

    /// Get runtime stats for debugging / overlays.
    pub fn get_runtime_stats(&self) -> RuntimeStats {
        self.last_stats
    }

    emu_core::impl_instruction_tracer_methods!();

    /// Check if instruction tracing is enabled
    pub fn is_instruction_tracing_enabled(&self) -> bool {
        self.instruction_tracer.is_enabled()
    }

    emu_core::impl_breakpoint_methods!();

    /// Enable or disable breakpoints
    pub fn set_breakpoints_enabled(&mut self, enabled: bool) {
        self.breakpoint_manager.set_enabled(enabled);
    }

    /// Get the breakpoint manager
    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }

    /// Get the name of the current renderer
    pub fn renderer_name(&self) -> &str {
        self.renderer.name()
    }
}

impl Default for NesSystem {
    fn default() -> Self {
        // create PPU with empty CHR and NesBus and attach to CPU
        let mut cpu = NesCpu::new();
        cpu.reset();
        let ppu = Ppu::new(vec![], Mirroring::Vertical, TimingMode::Ntsc);
        let bus = NesBus::new(ppu);
        cpu.set_bus(bus);
        Self {
            has_battery: false,
            save_file: SaveFile::default(),
            cpu,
            timing: TimingMode::Ntsc,
            cartridge_loaded: false,
            frame_index: 0,
            last_stats: RuntimeStats::default(),
            renderer: Box::new(SoftwareNesPpuRenderer::new()),
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
            total_cycles: 0,
            cartridge_info: None,
            chosen_controllers: None,
            game_controllers: Controllers::Pads,
            cheats: String::new(),
            chosen_chip: None,
            switches: 0,
            second: None,
            half: None,
            hides_edges: false,
        }
    }
}

impl NesSystem {
    /// Common cartridge setup logic
    fn setup_cartridge(&mut self, mut cart: cartridge::Cartridge) -> Result<(), NesError> {
        let second = cart.second.take();
        let second = second
            .map(|cart| Self::second_computer(*cart))
            .transpose()?;
        // The empty sockets of the other computer
        let is_half = second.is_none() && cart.place() != vs::Place::Alone;
        let half = is_half.then(|| Box::new(cart.clone()));

        // Build cartridge info for inspector before moving the cart
        let mapper_name = mappers::name(cart.mapper).to_string();

        let cartridge_info = CartridgeInfo {
            mapper: cart.mapper,
            submapper: cart.submapper,
            mapper_name,
            mirroring: format!("{:?}", cart.mirroring),
            timing: cart.timing,
            crc32: cart.crc32,
            prg_size: cart.prg_rom.len(),
            chr_size: cart.chr_rom.len(),
            header_mapper: cart.header_mapper,
            header_submapper: cart.header_submapper,
            header_mirroring: format!("{:?}", cart.header_mirroring),
            db_mapper_override: cart.db_mapper_override,
            db_mirroring_override: cart.db_mirroring_override,
            board_name: cart.board_name.clone(),
        };

        if cart.prg_rom.len() < 0x2000 {
            return Err(NesError::RomTooSmall {
                expected: 0x2000,
                actual: cart.prg_rom.len(),
            });
        }

        // For mappers with CHR banking (e.g., MMC3), provide a 8KB pattern slot the mapper fills.
        let chr_backing = if mappers::mmc3::has_number(cart.mapper) && !cart.chr_rom.is_empty() {
            vec![0u8; 0x2000]
        } else {
            cart.chr_rom.clone()
        };

        let ppu = Ppu::new(chr_backing, cart.mirroring, cart.timing);
        let mut nb = NesBus::new(ppu);
        // Set APU timing to match cartridge
        nb.apu.borrow_mut().set_timing(cart.timing);
        nb.apu.borrow_mut().set_output_filter(self.output_filter());
        if cart.needs_clone {
            nb.apu.borrow_mut().write_register(0x4017, 0x40);
        }
        let (timing, has_battery) = (cart.timing, cart.has_battery);
        let controllers = match cart.arcade {
            Some(game) if game.controls == vs::Controls::LightGun => Controllers::Zapper,
            _ => cart.controllers.unwrap_or_default(),
        };
        if let Some(game) = cart.arcade {
            nb.ppu.set_chip(game.chip);
            nb.cabinet = Some(vs::Cabinet::new(game));
        }
        nb.install_cart(cart).map_err(NesError::UnsupportedMapper)?;
        let start = [0xFFFC, 0xFFFD].map(|address| nb.peek(address));

        // Now nothing can go wrong
        self.timing = timing;
        self.has_battery = has_battery || nb.has_eeprom();
        self.cartridge_info = Some(cartridge_info);
        self.save_file.detach();
        self.cpu.set_pc(u16::from_le_bytes(start));
        self.cpu.set_bus(nb);
        self.cpu.run_copier_code();
        self.game_controllers = controllers;
        self.connect_controllers();
        self.connect_cheats();
        self.second = second;
        self.half = half;
        self.set_up_cabinet();
        self.cartridge_loaded = true;
        Ok(())
    }

    fn second_computer(cart: cartridge::Cartridge) -> Result<Box<Self>, NesError> {
        let mut computer = Box::<Self>::default();
        computer.setup_cartridge(cart)?;
        Ok(computer)
    }

    /// Start an arcade machine again with the ROMs for its other computer.
    fn add_computer(&mut self, data: &[u8]) -> Result<(), NesError> {
        let other = cartridge::Cartridge::from_bytes(data)?;
        let half = self.half.clone().ok_or(NesError::OneComputer)?;
        let (mut first, second) = match half.place() {
            vs::Place::Second => (other, *half.clone()),
            _ => (*half.clone(), other),
        };
        if !vs::are_halves(first.crc32, second.crc32) {
            return Err(NesError::WrongHalf);
        }
        first.second = Some(Box::new(second));
        self.setup_cartridge(first)?;
        self.half = Some(half);
        Ok(())
    }

    /// RAM that the battery of the cartridge keeps, or its flash memory or EEPROM
    fn save_ram(&self) -> Option<Cow<'_, [u8]>> {
        let bus = self.cpu.bus().filter(|_| self.has_battery)?;
        Some(bus.saved_memory())
    }

    /// Load a ROM from byte data
    pub fn load_rom(&mut self, data: &[u8]) -> Result<(), NesError> {
        self.setup_cartridge(cartridge::Cartridge::from_bytes(data)?)
    }

    /// Mount a cartridge whose image is known to be European (see
    /// [`cartridge::Cartridge::new_european`]).
    pub fn mount_european_cartridge(&mut self, data: &[u8]) -> Result<(), NesError> {
        self.setup_cartridge(cartridge::Cartridge::new_european(data)?)
    }

    /// Load a mapper-0 (NROM) iNES ROM into CPU memory. This writes PRG ROM
    /// into 0x8000.. and mirrors 16KB banks into 0xC000 when necessary.
    pub fn load_rom_from_path<P: AsRef<std::path::Path>>(
        &mut self,
        path: P,
    ) -> Result<(), std::io::Error> {
        let cart = cartridge::Cartridge::from_file(path)?;
        self.setup_cartridge(cart).map_err(std::io::Error::other)
    }

    /// Run one instruction, and the start of an interrupt if there is one
    #[inline]
    fn run_instruction(&mut self, counts: &mut Counts) {
        let mut irq_to_fire = false;
        let mut nmi_to_fire = false;
        let pc_before = self.cpu.pc();
        // The 6502 polls IRQ during an instruction's last cycle using the I
        // flag as it was *before* CLI/SEI/PLP change it.
        let i_flag_before = self.cpu.status() & 0x04 != 0;
        let opcode = self.cpu.bus().map(|b| b.peek(pc_before)).unwrap_or(0);
        if let Some(b) = self.cpu.bus() {
            b.begin_instruction();
        }
        let used = emu_core::watched_call!(self.breakpoint_manager, self.cpu.step());
        counts.steps = counts.steps.wrapping_add(1);

        let Some(b) = self.cpu.bus_mut() else {
            return;
        };
        let accesses = used;
        let used = used + b.stopped_cycles();

        // CYCLE-ACCURATE PPU EXECUTION
        //
        // PPU register accesses already ran the PPU up to the exact cycle of the
        // access (see NesBus::on_access). Finish the remaining dots of this
        // instruction here (3 PPU dots per CPU cycle, 3.2 on PAL).
        b.finish_ppu(used);

        // The 6502 samples the NMI line at the end of the penultimate cycle of
        // an instruction. An NMI raised during the final cycle is only taken
        // after the NEXT instruction.

        b.flush_deferred();
        b.run_apu_to(used);
        let total_cycles = used;
        counts.cycles = counts.cycles.wrapping_add(total_cycles);

        // Record instruction if tracing is enabled
        if self.instruction_tracer.is_enabled() {
            if let Some(instr) = self.disassemble_instruction(pc_before as u32) {
                let cpu_state = self.get_cpu_state();
                self.instruction_tracer.trace(instr, cpu_state);
            }
        }

        let Some(b) = self.cpu.bus_mut() else {
            return;
        };
        b.add_cycles(total_cycles);

        let irq_masked = if matches!(opcode, 0x58 | 0x78 | 0x28) {
            i_flag_before
        } else {
            self.cpu.status() & 0x04 != 0
        };
        let Some(b) = self.cpu.bus_mut() else {
            return;
        };
        // A taken branch that doesn't cross a page polls IRQ before its
        // final cycle, so it behaves like a 2-cycle instruction here. NMI is
        // left alone: delaying it changes the timing of Battletoads.
        let is_branch = opcode & 0x1F == 0x10;
        let poll_cycles = if is_branch && accesses == 3 {
            used - 1
        } else {
            used
        };
        if opcode == 0x00 {
            // BRK: an NMI detected before the vector fetch hijacks it (the
            // handler runs with B set on the stack). Like any interrupt
            // sequence, BRK doesn't poll at its end, so the first handler
            // instruction always runs before a later NMI/IRQ.
            if b.take_nmi_hijack() {
                let vec = u16::from_le_bytes([b.peek(0xFFFA), b.peek(0xFFFB)]);
                self.cpu.set_pc(vec);
            }
        } else {
            if b.irq_pending_for(poll_cycles) && !irq_masked {
                irq_to_fire = true;
            }
            if b.take_nmi(used) {
                nmi_to_fire = true;
            }
        }

        // Interrupt dispatch takes 7 CPU cycles (21 PPU dots); the PPU keeps
        // running during the sequence.
        if nmi_to_fire || irq_to_fire {
            let cycles_before = self.cpu.cycles();
            if let Some(b) = self.cpu.bus() {
                b.begin_instruction();
            }
            if nmi_to_fire {
                emu_core::watched_call!(self.breakpoint_manager, self.cpu.trigger_nmi());
            } else {
                emu_core::watched_call!(self.breakpoint_manager, self.cpu.trigger_irq_unmasked());
            }
            let int_cycles = (self.cpu.cycles().wrapping_sub(cycles_before)) as u32;
            if int_cycles > 0 {
                if nmi_to_fire {
                    counts.nmis = counts.nmis.wrapping_add(1);
                } else {
                    counts.irqs = counts.irqs.wrapping_add(1);
                }
                if let Some(b) = self.cpu.bus_mut() {
                    let int_cycles = int_cycles + b.stopped_cycles();
                    b.finish_ppu(int_cycles);
                    b.flush_deferred();
                    b.run_apu_to(int_cycles);
                    counts.cycles = counts.cycles.wrapping_add(int_cycles);
                    b.add_cycles(int_cycles);
                    // An NMI arriving early in an IRQ sequence hijacks it.
                    if !nmi_to_fire && b.take_nmi_hijack() {
                        let vec = u16::from_le_bytes([b.peek(0xFFFA), b.peek(0xFFFB)]);
                        self.cpu.set_pc(vec);
                        counts.nmis = counts.nmis.wrapping_add(1);
                    }
                }
            }
        }
    }

    /// Let the second computer of an arcade machine come as far as the first
    fn run_second_computer(&mut self) {
        let (Some(second), Some(bus)) = (&mut self.second, self.cpu.bus_mut()) else {
            return;
        };
        let now = bus.cycles();
        loop {
            let Some(other) = second.cpu.bus_mut() else {
                return;
            };
            bus.connect_computers(other);
            if other.cycles() >= now {
                return;
            }
            second.run_instruction(&mut Counts::default());
        }
    }

    /// The pictures of both computers of an arcade machine, next to each other
    fn both_pictures(&self, second: &Self) -> Frame {
        let mut both = Frame::new(512, 240);
        for (place, computer) in [self, second].into_iter().enumerate() {
            let Some(bus) = computer.cpu.bus() else {
                continue;
            };
            let picture = bus.frame.borrow();
            // The left and the right halves of the lines take turns.
            let (halves, _) = both.pixels.as_chunks_mut::<256>();
            let (lines, _) = picture.pixels.as_chunks::<256>();
            for (to, from) in halves.iter_mut().skip(place).step_by(2).zip(lines) {
                *to = *from;
            }
        }
        both
    }

    /// The picture without its edges
    fn inner_picture(&self) -> Frame {
        let [left, top, width, height] = INNER;
        let mut inner = Frame::new(width as u32, height as u32);
        if let Some(bus) = self.cpu.bus() {
            let picture = bus.frame.borrow();
            let (lines, _) = picture.pixels.as_chunks::<256>();
            let lines = lines.iter().skip(top);
            for (to, from) in inner.pixels.chunks_exact_mut(width).zip(lines) {
                to.copy_from_slice(&from[left..left + width]);
            }
        }
        inner
    }
}

#[derive(thiserror::Error, Debug)]
pub enum NesError {
    #[error("Invalid ROM format")]
    InvalidRom,
    #[error("The cartridge has a board that is not supported (mapper {0})")]
    UnsupportedMapper(u16),
    #[error("The cartridge has a board that is not supported ({0})")]
    UnsupportedBoard(String),
    #[error("The save file has {actual} bytes, not {expected}")]
    SaveSize { expected: usize, actual: usize },
    #[error("The machine has no place for a second computer")]
    OneComputer,
    #[error("These are not the ROMs of the other computer")]
    WrongHalf,
    #[error("The cartridge has no battery")]
    NoBattery,
    #[error("Invalid mount point: {0}")]
    InvalidMountPoint(String),
    #[error("ROM too small: expected at least {expected} bytes, got {actual}")]
    RomTooSmall { expected: usize, actual: usize },
}

/// Of reading a cartridge image
impl From<std::io::Error> for NesError {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::Unsupported => Self::UnsupportedBoard(error.to_string()),
            _ => Self::InvalidRom,
        }
    }
}

impl System for NesSystem {
    type Error = NesError;

    fn frame_rate_hz(&self) -> f64 {
        self.timing.frame_rate_hz()
    }

    fn pixel_aspect(&self, _frame: &Frame) -> f64 {
        let pixel_hz = match self.timing {
            TimingMode::Pal => 26_601_712.5 / 5.0,
            _ => 236.25e6 / 11.0 / 4.0,
        };
        emu_core::pixel_aspect::television(pixel_hz, self.timing)
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        EmulationInfo::new(vec![
            C::processor("CPU", "Ricoh 2A03 (6502)", Interpreter).with_note("cycle-accurate"),
            C::lle("Video", "2C02 PPU"),
            C::lle("Audio", "2A03 APU"),
            C::lle("Cartridge", "Mappers"),
        ])
    }

    /// Press the reset button. The memory stays as it is.
    fn reset(&mut self) {
        if let Some(bus) = self.cpu.bus_mut() {
            bus.press_reset();
        }
        self.cpu.press_reset();
        self.total_cycles = 0;
        if let Some(second) = &mut self.second {
            second.reset();
        }
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        self.frame_index = self.frame_index.wrapping_add(1);
        let debug_scanline_drift = self.frame_index.is_multiple_of(60);

        // Drive the frame boundary from the PPU itself.
        //
        // Rationale:
        // - NTSC has an odd-frame cycle skip when rendering is enabled, so "CPU cycles per frame"
        //   is not an integer constant.
        // - Using fixed CPU-cycle budgets causes the PPU (scanline/dot) phase to drift across
        //   frames, which shows up as rolling / HUD drift in scanline-based rendering.
        //
        // So we run until the PPU reports it completed one full frame.
        let start_ppu_frame = self
            .cpu
            .bus()
            .map(|b| b.ppu.get_frame_counter())
            .unwrap_or(0);
        let target_ppu_frame = start_ppu_frame.wrapping_add(1);

        let mut counts = Counts::default();
        if let Some(b) = self.cpu.bus() {
            b.a12_edges.set(0);
        }

        // Track PC histogram for trace logging (only allocate when tracing is enabled)
        let mut pc_hist: Option<HashMap<u16, u16>> = if self.instruction_tracer.is_enabled() {
            Some(HashMap::with_capacity(1024))
        } else {
            None
        };

        // NOTE: VBlank clearing is now handled by PPU.tick() at scanline 261, dot 1
        // No need to manually call set_vblank(false) here

        while self
            .cpu
            .bus()
            .map(|b| b.ppu.get_frame_counter() != target_ppu_frame)
            .unwrap_or(false)
        {
            if self.breakpoint_manager.stops_at(self.cpu.pc() as u32) {
                // The rest of the frame comes in the next call
                self.frame_index = self.frame_index.wrapping_sub(1);
                break;
            }

            if let Some(h) = pc_hist.as_mut() {
                let pc = self.cpu.pc();
                let e = h.entry(pc).or_insert(0);
                *e = e.saturating_add(1);
            }

            self.run_instruction(&mut counts);
            if self.second.is_some() {
                self.run_second_computer();
            }
        }

        // Note: CHR updates for MMC2/MMC4 are now applied after each scanline
        // in the rendering loop above, not once at the end of the frame.
        // This reduces latency from 240 scanlines to 1 scanline.

        if debug_scanline_drift {
            if let Some(b) = self.cpu.bus() {
                let ppu_sl = b.ppu.get_scanline();
                let ppu_dot = b.ppu.get_dot();
                let ppu_mask = b.ppu.mask();
                log(LogCategory::PPU, LogLevel::Info, || {
                    format!(
                        "NES: frame={} end_frame ppu=({}, {}) mask=0x{:02X}",
                        self.frame_index, ppu_sl, ppu_dot, ppu_mask
                    )
                });
            }
        }

        // Snapshot stats for overlay.
        let (ppu_ctrl, ppu_mask, ppu_vblank, vec_nmi, vec_reset, vec_irq) =
            if let Some(b) = self.cpu.bus() {
                let read_u16 = |a: u16| -> u16 {
                    let lo = b.peek(a) as u16;
                    let hi = b.peek(a.wrapping_add(1)) as u16;
                    (hi << 8) | lo
                };
                (
                    b.ppu.ctrl(),
                    b.ppu.mask(),
                    b.ppu.vblank_flag(),
                    read_u16(0xFFFA),
                    read_u16(0xFFFC),
                    read_u16(0xFFFE),
                )
            } else {
                (0, 0, false, 0, 0, 0)
            };
        let pc = self.cpu.pc();

        let mut hotspots = [
            PcHotspot::default(),
            PcHotspot::default(),
            PcHotspot::default(),
        ];
        if let Some(h) = pc_hist {
            for (pc, count) in h {
                let s = PcHotspot { pc, count };
                if s.count > hotspots[0].count {
                    hotspots[2] = hotspots[1];
                    hotspots[1] = hotspots[0];
                    hotspots[0] = s;
                } else if s.count > hotspots[1].count {
                    hotspots[2] = hotspots[1];
                    hotspots[1] = s;
                } else if s.count > hotspots[2].count {
                    hotspots[2] = s;
                }
            }
        }

        self.last_stats = RuntimeStats {
            frame_index: self.frame_index,
            cpu_steps: counts.steps,
            cpu_cycles: counts.cycles,
            irqs: counts.irqs,
            nmis: counts.nmis,
            mmc3_a12_edges: self.cpu.bus().map(|b| b.a12_edges.get()).unwrap_or(0),
            ppu_ctrl,
            ppu_mask,
            ppu_vblank,
            pc,
            vec_reset,
            vec_nmi,
            vec_irq,
            pc_hotspots: hotspots,
        };

        // Log frame statistics at trace level
        log(LogCategory::CPU, LogLevel::Trace, || {
            // Log occasionally to avoid overwhelming the output
            if self.frame_index.is_multiple_of(60) {
                format!(
                    "NES TRACE: frame={} pc=0x{:04X} steps={} cycles={} irq={} nmi={} a12_edges={} ppu_ctrl=0x{:02X} ppu_mask=0x{:02X} vec_reset=0x{:04X} vec_nmi=0x{:04X} vec_irq=0x{:04X}",
                    self.last_stats.frame_index,
                    self.last_stats.pc,
                    self.last_stats.cpu_steps,
                    self.last_stats.cpu_cycles,
                    self.last_stats.irqs,
                    self.last_stats.nmis,
                    self.last_stats.mmc3_a12_edges,
                    self.last_stats.ppu_ctrl,
                    self.last_stats.ppu_mask,
                    self.last_stats.vec_reset,
                    self.last_stats.vec_nmi,
                    self.last_stats.vec_irq
                )
            } else {
                String::new()
            }
        });

        // Log PC hotspots at trace level
        log(LogCategory::CPU, LogLevel::Trace, || {
            if self.frame_index.is_multiple_of(60) {
                let h0 = self.last_stats.pc_hotspots[0];
                let h1 = self.last_stats.pc_hotspots[1];
                let h2 = self.last_stats.pc_hotspots[2];
                format!(
                    "NES PC HOT: frame={} [0x{:04X} x{}] [0x{:04X} x{}] [0x{:04X} x{}]",
                    self.last_stats.frame_index, h0.pc, h0.count, h1.pc, h1.count, h2.pc, h2.count
                )
            } else {
                String::new()
            }
        });

        // Track total cycles
        self.total_cycles += counts.cycles as u64;

        if let Some(second) = &self.second {
            return Ok(self.both_pictures(second));
        }

        if self.crops() {
            return Ok(self.inner_picture());
        }

        // Return the rendered frame from the renderer by taking ownership
        // This avoids cloning 61,440 pixels (245KB) every frame (60 times/second)
        if let Some(b) = self.cpu.bus() {
            let src = b.frame.borrow();
            let dst = NesPpuRenderer::get_frame_mut(self.renderer.as_mut());
            if dst.pixels.len() == src.pixels.len() {
                dst.pixels.copy_from_slice(&src.pixels);
            }
        }
        Ok(self.renderer.take_frame())
    }

    fn save_state(&self) -> serde_json::Value {
        save_state::save(self).unwrap_or_default()
    }

    fn load_state(&mut self, v: &serde_json::Value) -> Result<(), serde_json::Error> {
        save_state::load(self, v)
    }

    fn supports_save_states(&self) -> bool {
        // Only support save states when a cartridge is loaded
        self.cartridge_loaded
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        let filter = self.output_filter();
        let controllers = self.chosen_controllers;
        let mut options = vec![
            MachineOption::new("audio_filter", "Audio filter", filter),
            MachineOption::new("controllers", "Controllers", controllers).per_game(),
            MachineOption::text("cheats", "Cheat codes", &self.cheats, "SXIOPO, 075A:09")
                .per_game(),
        ];
        if !self.is_arcade() {
            let hides_edges =
                MachineOption::new("hide_edges", "Hide picture edges", self.hides_edges);
            options.push(hides_edges);
        } else {
            let chip = MachineOption::new("picture_chip", "Picture chip", self.chosen_chip);
            options.push(chip.per_game());
            for (i, (id, label)) in SWITCHES.into_iter().enumerate() {
                let is_on = self.switches >> i & 1 != 0;
                options.push(MachineOption::new(id, label, is_on).per_game());
            }
        }
        options
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        match id {
            "audio_filter" => {
                let filter = options::parse(id, value)?;
                if let Some(bus) = self.cpu.bus_mut() {
                    bus.apu.borrow_mut().set_output_filter(filter);
                }
                Ok(())
            }
            "hide_edges" => {
                self.hides_edges = options::parse(id, value)?;
                Ok(())
            }
            "controllers" => {
                self.chosen_controllers = options::parse(id, value)?;
                self.connect_controllers();
                Ok(())
            }
            "cheats" => {
                cheats::parse(value).map_err(OptionError::NotACode)?;
                self.cheats = cheats::tidy(value);
                self.connect_cheats();
                Ok(())
            }
            "picture_chip" => {
                self.chosen_chip = options::parse(id, value)?;
                self.set_up_cabinet();
                Ok(())
            }
            _ => {
                let switch = SWITCHES.iter().position(|switch| switch.0 == id);
                let switch = switch.ok_or_else(|| OptionError::unknown_option(id))?;
                let is_on: bool = options::parse(id, value)?;
                self.switches = self.switches & !(1 << switch) | (is_on as u8) << switch;
                self.set_up_cabinet();
                Ok(())
            }
        }
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        let mut points = vec![
            MountPointInfo {
                id: "Cartridge".to_string(),
                name: "Cartridge Slot".to_string(),
                extensions: ["nes", "unf", "unif"].map(str::to_string).to_vec(),
                required: true,
                kind: MountKind::Game,
            },
            MountPointInfo {
                id: SAVE_RAM.to_string(),
                name: "Save RAM".to_string(),
                extensions: vec!["sav".to_string(), "srm".to_string()],
                required: false,
                kind: MountKind::Save,
            },
        ];
        if self.half.is_some() {
            let point = MountPointInfo {
                id: SECOND_COMPUTER.to_string(),
                name: "ROMs of the other computer".to_string(),
                extensions: vec!["nes".to_string()],
                required: true,
                kind: MountKind::Game,
            };
            points.insert(1, point);
        }
        points
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        if mount_point_id == SAVE_RAM {
            let bus = self.cpu.bus_mut().filter(|_| self.has_battery);
            let bus = bus.ok_or(NesError::NoBattery)?;
            let mut memory = bus.saved_memory().into_owned();
            // Part of a program would not run
            if bus.has_flash() && !data.is_empty() && data.len() != memory.len() {
                return Err(NesError::SaveSize {
                    expected: memory.len(),
                    actual: data.len(),
                });
            }
            let start = bus.saved_file_start(data.len());
            for (byte, &saved) in memory[start..].iter_mut().zip(data) {
                *byte = saved;
            }
            self.save_file.attach(&mut memory, &[]);
            bus.load_saved_memory(memory);
            return Ok(());
        }
        if mount_point_id == SECOND_COMPUTER {
            return self.add_computer(data);
        }
        if mount_point_id != "Cartridge" {
            return Err(NesError::InvalidMountPoint(mount_point_id.to_string()));
        }
        self.load_rom(data)
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        if mount_point_id == SAVE_RAM {
            self.save_file.detach();
            return Ok(());
        }
        if mount_point_id == SECOND_COMPUTER {
            let half = self.half.clone().ok_or(NesError::OneComputer)?;
            return self.setup_cartridge(*half);
        }
        if mount_point_id != "Cartridge" {
            return Err(NesError::InvalidMountPoint(mount_point_id.to_string()));
        }
        // Reset to default state (no cartridge)
        *self = Self::default();
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            "Cartridge" => self.cartridge_loaded,
            SAVE_RAM => self.save_file.is_attached(),
            SECOND_COMPUTER => self.half.is_some() && self.second.is_some(),
            _ => false,
        }
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        self.save_ram().map(|_| SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        let ram = self.save_ram().filter(|_| mount_point_id == SAVE_RAM)?;
        self.save_file.is_outdated(&ram).then_some(ram)
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if mount_point_id == SAVE_RAM {
            if let Some(ram) = self.save_ram().map(Cow::into_owned) {
                self.save_file.mark_saved(&ram);
            }
        }
    }

    fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger> {
        Some(self)
    }

    fn get_total_cycles(&self) -> u64 {
        self.total_cycles
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::Bus;

    /// A program that plays a sample the way games do without the DMC's own
    /// playback: it writes the level to $4011 at an even pace. The square wave
    /// is 1280 CPU cycles per half period, 699 Hz. (Issue #952: the sound of
    /// a frame was made at its end, which left one level per frame.)
    #[test]
    fn samples_written_to_4011_are_heard() {
        #[rustfmt::skip]
        let program = [
            0x78,             // sei
            0xA9, 0x00,       // lda #0
            // loop:
            0x49, 0x60,       // eor #$60
            0x8D, 0x11, 0x40, // sta $4011
            0xA2, 0xFE,       // ldx #254
            0xCA,             // dex
            0xD0, 0xFD,       // bne -3
            0x4C, 0x03, 0x80, // jmp loop
        ];
        let mut rom = vec![0u8; 16 + 0x8000 + 0x2000];
        rom[..6].copy_from_slice(&[b'N', b'E', b'S', 0x1A, 2, 1]);
        rom[16..16 + program.len()].copy_from_slice(&program);
        // Reset vector: $8000
        rom[16 + 0x7FFC..16 + 0x7FFE].copy_from_slice(&[0x00, 0x80]);
        let mut sys = NesSystem::default();
        sys.mount("Cartridge", &rom).unwrap();

        let mut samples = Vec::new();
        for _ in 0..70 {
            sys.step_frame().unwrap();
            samples.extend(sys.get_audio_samples(734));
        }
        // The last second, when the level without sound has settled
        let second = &samples[samples.len() - 44_100..];
        let mean = second.iter().map(|&s| s as i64).sum::<i64>() / 44_100;
        let periods = second
            .windows(2)
            .filter(|pair| (pair[0] as i64) < mean && pair[1] as i64 >= mean)
            .count();
        assert!((697..=701).contains(&periods), "{periods} Hz");
        let loudest = second.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!(loudest > 2000, "level {loudest}");
    }

    #[test]
    fn battery_ram_is_saved() {
        let machine = |mapper: u8, flags: u8| {
            let mut rom = vec![0u8; 16 + 0x8000 + 0x2000];
            rom[..7].copy_from_slice(&[b'N', b'E', b'S', 0x1A, 2, 1, (mapper << 4) | flags]);
            let mut sys = NesSystem::default();
            sys.mount("Cartridge", &rom).unwrap();
            sys
        };
        assert!(machine(1, 0).save_ram_mount().is_none());
        assert!(machine(1, 0).mount(SAVE_RAM, &[]).is_err());
        let write = |sys: &mut NesSystem, val| sys.cpu.bus_mut().unwrap().write(0x6123, val);
        // NROM, MMC1 and MMC4
        for mapper in [0, 1, 10] {
            emu_core::state_check::check_save_file(|| machine(mapper, 2), write).unwrap();
            let mut sys = machine(mapper, 2);
            sys.load_state(&sys.save_state()).unwrap();
            write(&mut sys, 7);
            assert_eq!(sys.cpu.bus().unwrap().read(0x6123), 7);
        }
        // Without RAM the bus is open
        let mut sys = machine(0, 0);
        write(&mut sys, 7);
        assert_ne!(sys.cpu.bus().unwrap().read(0x6123), 7);
    }
    fn image(mapper: u8, flags: u8, prg: u8, chr: u8) -> Vec<u8> {
        let mut rom = vec![0u8; 16 + prg as usize * 0x4000 + chr as usize * 0x2000];
        let mappers = [mapper << 4 | flags, mapper & 0xF0];
        rom[..8].copy_from_slice(&[b'N', b'E', b'S', 0x1A, prg, chr, mappers[0], mappers[1]]);
        rom
    }

    #[test]
    fn code_of_a_copier_runs_before_the_game() {
        let mut rom = image(6, 4, 16, 0);
        let jump = |target: u16| [0x4C, target as u8, (target >> 8) as u8];
        // In bank 7: a jump to itself, and the vector to it
        let bank = 16 + 7 * 0x4000;
        rom[bank..][..3].copy_from_slice(&jump(0xC000));
        rom[bank + 0x3FFC..][..2].copy_from_slice(&[0, 0xC0]);
        let mut trainer = vec![0; 512];
        trainer[3..6].copy_from_slice(&jump(0x7010));
        // inc $10; rts
        trainer[0x10..0x13].copy_from_slice(&[0xE6, 0x10, 0x60]);
        rom.splice(16..16, trainer);
        let mut sys = NesSystem::default();
        sys.mount("Cartridge", &rom).unwrap();
        for times in 1..3 {
            sys.step_frame().unwrap();
            assert_eq!(sys.cpu.bus().unwrap().read(0x10), times);
            assert_eq!(sys.cpu.pc(), 0xC000);
            sys.reset();
        }
    }

    /// Bandai boards, whose old headers may not mention a battery
    /// An arcade machine with two computers. The first asks the second one for a number
    /// with an interrupt. That one adds what it finds at $4016 to the number.
    #[test]
    fn two_computers_work_together() {
        #[rustfmt::skip]
        let first = [
            0xA9, 0x02, 0x8D, 0x16, 0x40, // LDA #2; STA $4016: no interrupt
            0xA9, 0x05, 0x8D, 0x00, 0x60, // LDA #5; STA $6000
            0xA9, 0x00, 0x8D, 0x16, 0x40, // LDA #0; STA $4016: an interrupt
            0x4C, 0x0F, 0x80, // JMP *
        ];
        #[rustfmt::skip]
        let second = [
            0x58, // CLI
            0x4C, 0x01, 0x80, // JMP *
            0xAD, 0x16, 0x40, 0x29, 0x80, // interrupt: LDA $4016; AND #$80
            0x18, 0x6D, 0x00, 0x60, // CLC; ADC $6000
            0x8D, 0x01, 0x60, // STA $6001
            0x4C, 0x10, 0x80, // JMP *
        ];
        let mut rom = b"NES\x1A".to_vec();
        rom.extend([4, 2, 0x30, 0x69, 0, 0, 0, 0, 0, 0x50, 0, 4]);
        for (program, interrupt) in [(&first[..], 0), (&second[..], 4)] {
            let mut half = program.to_vec();
            half.resize(0x8000, 0xEA);
            half[0x7FFC..].copy_from_slice(&[0, 0x80, interrupt, 0x80]);
            rom.extend(half);
        }
        rom.extend([0; 0x4000]);

        let mut nes = NesSystem::default();
        nes.load_rom(&rom).unwrap();
        assert_eq!(nes.pad_count(), 4);
        let picture = nes.step_frame().unwrap();
        assert_eq!((picture.width, picture.height), (512, 240));
        let ram = |nes: &NesSystem| {
            let computers = [nes, nes.second.as_deref().unwrap()];
            computers.map(|computer| computer.cpu.bus().unwrap().wram[..2].to_vec())
        };
        assert_eq!(ram(&nes), [[5, 0x85], [5, 0x85]]);

        let state = nes.save_state();
        let mut other = NesSystem::default();
        other.load_rom(&rom).unwrap();
        other.load_state(&state).unwrap();
        assert_eq!(ram(&other), ram(&nes));
        assert_eq!(other.save_state(), state);
        nes.step_frame().unwrap();
        other.step_frame().unwrap();
        assert_eq!(other.save_state(), nes.save_state());
        // Only half of the machine
        nes.load_rom(&[&rom[..16 + 0x8000], &[0; 0x2000]].concat())
            .unwrap_err();
    }

    #[test]
    fn eeprom_is_saved() {
        for (mapper, size) in [(16, 0x100), (159, 0x80)] {
            let machine = || {
                let mut sys = NesSystem::default();
                sys.mount("Cartridge", &image(mapper, 0, 16, 1)).unwrap();
                sys
            };
            let write = |sys: &mut NesSystem, value: u8| {
                let mut lines = |clock: u8, data: u8| {
                    let bus = sys.cpu.bus_mut().unwrap();
                    bus.write(0x800D, clock << 5 | data << 6);
                };
                for (clock, data) in [(0, 1), (1, 1), (1, 0), (0, 0)] {
                    lines(clock, data);
                }
                // At address 0, where the byte is its own mirror
                let control: &[u8] = if mapper == 16 { &[0xA0, 0] } else { &[0] };
                for byte in control.iter().chain([&value]) {
                    for place in (0..8).rev() {
                        let bit = byte >> place & 1;
                        for clock in [0, 1, 0] {
                            lines(clock, bit);
                        }
                    }
                    for clock in [0, 1, 0] {
                        lines(clock, 1);
                    }
                }
                for (clock, data) in [(0, 0), (1, 0), (1, 1)] {
                    lines(clock, data);
                }
            };
            emu_core::state_check::check_save_file(machine, write).unwrap();
            let mut sys = machine();
            assert_eq!(sys.save_ram().unwrap().len(), size);
            write(&mut sys, 0x5A);
            let state = sys.save_state();
            let mut other = machine();
            other.load_state(&state).unwrap();
            assert_eq!(other.save_ram(), sys.save_ram());
            assert_ne!(other.save_ram(), machine().save_ram());
            // A state with another chip does not fit
            let broken = state.to_string().replace("\"C02\"", "\"X24c01\"");
            if mapper == 16 {
                let broken = serde_json::from_str(&broken).unwrap();
                assert!(machine().load_state(&broken).is_err());
            }
        }
    }

    #[test]
    fn ram_in_the_namco_163_is_saved() {
        let machine = || {
            let mut sys = NesSystem::default();
            sys.mount("Cartridge", &image(19, 2, 16, 16)).unwrap();
            sys
        };
        let write = |address: u8| {
            move |sys: &mut NesSystem, value: u8| {
                let bus = sys.cpu.bus_mut().unwrap();
                for (register, value) in [(0xF800, address), (0x4800, value)] {
                    bus.write(register, value);
                }
            }
        };
        emu_core::state_check::check_save_file(machine, write(5)).unwrap();
        // In both kinds of memory
        let mut sys = machine();
        write(5)(&mut sys, 0x5A);
        let bus = sys.cpu.bus_mut().unwrap();
        bus.write(0x6001, 1);
        bus.write(0xF800, 0x40);
        bus.write(0x6001, 2);
        let saved = sys.save_ram().unwrap().into_owned();
        assert_eq!((saved.len(), saved[1], saved[0x2005]), (0x2080, 2, 0x5A));
        // A file with only the RAM in the chip, as other emulators make
        let mut sys = machine();
        sys.mount(SAVE_RAM, &saved[0x2000..]).unwrap();
        assert_eq!(sys.save_ram().unwrap()[0x2005], 0x5A);
        // States have it, and the nametables
        let mut other = machine();
        other.load_state(&sys.save_state()).unwrap();
        assert_eq!(other.save_ram(), sys.save_ram());
    }

    /// UNROM 512, where the battery flag stands for flash memory
    #[test]
    fn flash_memory_is_saved() {
        let machine = || {
            let mut rom = vec![0u8; 16 + 0x8_0000];
            rom[..8].copy_from_slice(&[b'N', b'E', b'S', 0x1A, 32, 0, 0xE2, 0x10]);
            let mut sys = NesSystem::default();
            sys.mount("Cartridge", &rom).unwrap();
            sys
        };
        let write = |sys: &mut NesSystem, val| {
            let bus = sys.cpu.bus_mut().unwrap();
            let mut put = |bank, address, val| {
                bus.write(0xC000, bank);
                bus.write(address, val);
            };
            // Erase 4 KB, and write a byte
            for (last, bank, address, val) in [
                (Some(0x80), 1, 0x9555, 0xAA),
                (None, 0, 0xAAAA, 0x55),
                (None, 30, 0x8000, 0x30),
                (Some(0xA0), 30, 0x8123, val),
            ] {
                if let Some(command) = last {
                    put(1, 0x9555, 0xAA);
                    put(0, 0xAAAA, 0x55);
                    put(1, 0x9555, command);
                }
                put(bank, address, val);
            }
        };
        let read = |sys: &NesSystem, address| sys.cpu.bus().unwrap().read(address);
        emu_core::state_check::check_save_file(machine, write).unwrap();

        let mut sys = machine();
        write(&mut sys, 0x5A);
        assert_eq!(
            [0x8123, 0x8124, 0x9000].map(|a| read(&sys, a)),
            [0x5A, 0xFF, 0]
        );
        let state = sys.save_state();
        write(&mut sys, 0xA5);
        // A byte cannot get bits back without erasing
        let bus = sys.cpu.bus_mut().unwrap();
        for (bank, address, val) in [
            (1, 0x9555, 0xAA),
            (0, 0xAAAA, 0x55),
            (1, 0x9555, 0xA0),
            (30, 0x8123, 0x0F),
            (30, 0x8123, 0x00), // Not a command
        ] {
            bus.write(0xC000, bank);
            bus.write(address, val);
        }
        assert_eq!(read(&sys, 0x8123), 0x05);
        sys.load_state(&state).unwrap();
        assert_eq!(read(&sys, 0x8123), 0x5A);
        let mut other = machine();
        other.load_state(&state).unwrap();
        assert_eq!(read(&other, 0x8123), 0x5A);

        // The start of a file of another size is not the start of the program
        assert!(sys.mount(SAVE_RAM, &[0; 0x2000]).is_err());
        assert_eq!(read(&sys, 0x8123), 0x5A);
    }

    use emu_core::System;

    #[test]
    fn test_nes_mount_points() {
        let sys = NesSystem::default();
        let mount_points = sys.mount_points();

        assert_eq!(mount_points.len(), 2);
        assert_eq!(mount_points[1].id, SAVE_RAM);
        assert!(!mount_points[1].required);
        assert_eq!(mount_points[0].id, "Cartridge");
        assert_eq!(mount_points[0].name, "Cartridge Slot");
        assert!(mount_points[0].required);
        assert!(mount_points[0].extensions.contains(&"nes".to_string()));
    }

    #[test]
    fn test_nes_save_state_support() {
        let sys = NesSystem::default();

        // Should not support save states without a cartridge
        assert!(!sys.supports_save_states());

        // After mounting a valid ROM, should support save states
        // Note: We'd need a valid test ROM to fully test this
    }

    #[test]
    fn test_nes_mount_unmount() {
        let mut sys = NesSystem::default();

        // Initially not mounted
        assert!(!sys.is_mounted("Cartridge"));

        // Trying to mount to wrong mount point should fail
        assert!(sys.mount("BIOS", &[]).is_err());

        // Trying to unmount wrong mount point should fail
        assert!(sys.unmount("BIOS").is_err());
    }

    #[test]
    fn test_nes_controller_input() {
        use crate::bus::Bus;

        let mut sys = NesSystem::default();

        // Set controller 0 state: A=1, B=1, others=0
        // NES button order: A, B, Select, Start, Up, Down, Left, Right
        let buttons = 0b00000011; // A and B pressed
        sys.set_controller(0, buttons);

        // Verify controller state was set in the bus
        if let Some(bus) = sys.cpu.bus() {
            assert_eq!(bus.ports.pad(0), buttons);
        }

        // Controller 1 should be unaffected
        if let Some(bus) = sys.cpu.bus() {
            assert_eq!(bus.ports.pad(1), 0);
        }

        // Set controller 1 state
        let buttons2 = 0b11110000; // D-pad all pressed
        sys.set_controller(1, buttons2);

        if let Some(bus) = sys.cpu.bus() {
            assert_eq!(bus.ports.pad(0), buttons);
            assert_eq!(bus.ports.pad(1), buttons2);
        }

        // Test controller strobe and shift behavior
        if let Some(bus) = sys.cpu.bus_mut() {
            // Strobe controller to latch state
            bus.write(0x4016, 1);
            bus.write(0x4016, 0);

            // Read 8 bits from controller 0
            assert_eq!(bus.read(0x4016) & 1, 1); // A button
            assert_eq!(bus.read(0x4016) & 1, 1); // B button
            assert_eq!(bus.read(0x4016) & 1, 0); // Select
            assert_eq!(bus.read(0x4016) & 1, 0); // Start
            assert_eq!(bus.read(0x4016) & 1, 0); // Up
            assert_eq!(bus.read(0x4016) & 1, 0); // Down
            assert_eq!(bus.read(0x4016) & 1, 0); // Left
            assert_eq!(bus.read(0x4016) & 1, 0); // Right
        }
    }

    #[test]
    fn test_nes_controller_reads_beyond_8_bits() {
        // Edge case: Reading beyond the standard 8 button bits
        // Hardware behavior: After 8 reads, subsequent reads should return 1 (open bus)
        use crate::bus::Bus;

        let mut sys = NesSystem::default();
        let buttons = 0b11111111; // All buttons pressed

        sys.set_controller(0, buttons);

        if let Some(bus) = sys.cpu.bus_mut() {
            // Strobe controller to latch state
            bus.write(0x4016, 1);
            bus.write(0x4016, 0);

            // Read 8 bits (should match button state)
            for i in 0..8 {
                let expected = (buttons >> i) & 1;
                assert_eq!(bus.read(0x4016) & 1, expected, "Bit {} mismatch", i);
            }

            // Read beyond 8 bits - should return 1 (open bus behavior)
            for i in 8..16 {
                let val = bus.read(0x4016) & 1;
                assert_eq!(
                    val, 1,
                    "Bit {} beyond valid range should return 1 (open bus)",
                    i
                );
            }
        }
    }

    #[test]
    fn test_nes_controller_ninth_read_is_open_bus() {
        // Specific test for the 9th read to verify off-by-one handling
        // When all buttons are released (0), first 8 reads return 0, 9th returns 1
        use crate::bus::Bus;

        let mut sys = NesSystem::default();
        sys.set_controller(0, 0); // No buttons pressed

        if let Some(bus) = sys.cpu.bus_mut() {
            bus.write(0x4016, 1);
            bus.write(0x4016, 0);

            // First 8 reads should return 0 (no buttons pressed)
            for i in 0..8 {
                assert_eq!(
                    bus.read(0x4016) & 1,
                    0,
                    "Read {} should return 0 (button not pressed)",
                    i + 1
                );
            }

            // 9th read should return 1 (open bus), not 0
            assert_eq!(
                bus.read(0x4016) & 1,
                1,
                "9th read should return 1 (open bus)"
            );

            // 10th read should also return 1 (open bus)
            assert_eq!(
                bus.read(0x4016) & 1,
                1,
                "10th read should return 1 (open bus)"
            );
        }
    }

    #[test]
    fn test_nes_controller_strobe_during_reads() {
        // Edge case: Strobing controller during reads should reset the shift register
        use crate::bus::Bus;

        let mut sys = NesSystem::default();
        let buttons = 0b10101010;

        sys.set_controller(0, buttons);

        if let Some(bus) = sys.cpu.bus_mut() {
            // Strobe to latch
            bus.write(0x4016, 1);
            bus.write(0x4016, 0);

            // Read first 3 bits
            assert_eq!(bus.read(0x4016) & 1, 0); // bit 0
            assert_eq!(bus.read(0x4016) & 1, 1); // bit 1
            assert_eq!(bus.read(0x4016) & 1, 0); // bit 2

            // Re-strobe (reset shift register)
            bus.write(0x4016, 1);
            bus.write(0x4016, 0);

            // Should start from bit 0 again
            assert_eq!(bus.read(0x4016) & 1, 0); // bit 0
            assert_eq!(bus.read(0x4016) & 1, 1); // bit 1
        }
    }

    #[test]
    fn test_nes_controller_read_while_strobed() {
        // Edge case: Reading while strobe is high should always return button A state
        use crate::bus::Bus;

        let mut sys = NesSystem::default();
        let buttons = 0b00000001; // Only A button pressed

        sys.set_controller(0, buttons);

        if let Some(bus) = sys.cpu.bus_mut() {
            // Set strobe high
            bus.write(0x4016, 1);

            // Multiple reads while strobed should all return A button state
            for _ in 0..10 {
                assert_eq!(
                    bus.read(0x4016) & 1,
                    1,
                    "While strobed, should return A button state"
                );
            }

            // Disable strobe
            bus.write(0x4016, 0);

            // Now should shift normally
            assert_eq!(bus.read(0x4016) & 1, 1); // A
            assert_eq!(bus.read(0x4016) & 1, 0); // B (not pressed)
        }
    }

    #[test]
    fn test_nes_audio_no_dc_offset() {
        // Test that audio doesn't have a DC offset when no sound is being played
        // This was a bug where the triangle channel always output its current
        // waveform value even when disabled, causing a DC offset
        let mut sys = NesSystem::default();

        // Load the test ROM
        let test_rom = include_bytes!("../../../../test_roms/nes/test.nes");
        assert!(sys.mount("Cartridge", test_rom).is_ok());

        // Run a few frames to initialize
        for _ in 0..5 {
            let _ = sys.step_frame();
        }

        // Get audio samples
        let audio_samples = sys.get_audio_samples(735);
        assert_eq!(audio_samples.len(), 735);

        // Calculate average to detect DC offset
        let sum: i64 = audio_samples.iter().map(|&s| s as i64).sum();
        let avg = sum / audio_samples.len() as i64;

        // The average should be close to 0 (no DC offset)
        // Allow small variation due to normal audio content, but not 2048 which was the bug
        assert!(
            avg.abs() < 500,
            "Audio has DC offset of {}, expected close to 0",
            avg
        );
    }

    #[test]
    fn test_nes_ram_mirroring_boundaries() {
        // Edge case: Internal RAM is 2KB (0x0000-0x07FF) but mirrored 4 times
        // Writing to 0x0800, 0x1000, 0x1800 should all mirror to 0x0000-0x07FF
        use crate::bus::Bus;

        let mut sys = NesSystem::default();

        if let Some(bus) = sys.cpu.bus_mut() {
            // Write to base address
            bus.write(0x0042, 0xAA);
            assert_eq!(bus.read(0x0042), 0xAA);

            // Verify mirroring at 0x0800 boundary
            assert_eq!(bus.read(0x0842), 0xAA, "RAM should mirror at 0x0800");

            // Verify mirroring at 0x1000 boundary
            assert_eq!(bus.read(0x1042), 0xAA, "RAM should mirror at 0x1000");

            // Verify mirroring at 0x1800 boundary
            assert_eq!(bus.read(0x1842), 0xAA, "RAM should mirror at 0x1800");

            // Write through mirror
            bus.write(0x1543, 0x55);
            assert_eq!(
                bus.read(0x0543),
                0x55,
                "Write through mirror should affect base"
            );
            assert_eq!(bus.read(0x0D43), 0x55, "Mirror should be consistent");
        }
    }

    #[test]
    fn test_nes_wram_boundaries() {
        // Edge case: WRAM is at 0x6000-0x7FFF (8KB)
        // Verify no mirroring/wrapping within this range
        // NOTE: WRAM is only present for mappers that support it (MMC1, MMC3, MMC5)
        use crate::bus::Bus;
        use crate::cartridge::{Cartridge, Mirroring};
        use emu_core::apu::TimingMode;

        let mut sys = NesSystem::default();

        // Create a minimal MMC1 cartridge (mapper 1) which has WRAM
        let cart = Cartridge::new_test(
            vec![0; 0x8000], // 32KB PRG ROM
            vec![0; 0x2000], // 8KB CHR ROM
            1,               // MMC1 mapper
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );
        sys.setup_cartridge(cart)
            .expect("Failed to load test cartridge");

        if let Some(bus) = sys.cpu.bus_mut() {
            // Write to start and end of WRAM
            bus.write(0x6000, 0x11);
            bus.write(0x7FFF, 0x22);

            assert_eq!(bus.read(0x6000), 0x11);
            assert_eq!(bus.read(0x7FFF), 0x22);

            // Verify they don't interfere
            assert_ne!(bus.read(0x6000), 0x22);
            assert_ne!(bus.read(0x7FFF), 0x11);

            // Test boundary between RAM and WRAM
            bus.write(0x1FFF, 0x33); // Last mirrored RAM address
            bus.write(0x6000, 0x44); // First WRAM address

            // They should be different regions
            assert_eq!(bus.read(0x1FFF), 0x33);
            assert_eq!(bus.read(0x6000), 0x44);
        }
    }

    #[test]
    fn test_nes_wram_not_present_for_axrom() {
        // Verify WRAM is NOT present for mappers without PRG RAM (e.g., AxROM)
        // This is important for games like Battletoads that rely on open bus behavior
        // Open bus returns the last value read from the data bus
        // Reference: https://www.nesdev.org/wiki/Open_bus_behavior
        use crate::bus::Bus;
        use crate::cartridge::{Cartridge, Mirroring};
        use emu_core::apu::TimingMode;

        let mut sys = NesSystem::default();

        // Create a minimal AxROM cartridge (mapper 7) which does NOT have WRAM
        let cart = Cartridge::new_test(
            vec![0xAB; 0x8000], // 32KB PRG ROM filled with 0xAB
            vec![0; 0x2000],    // 8KB CHR ROM
            7,                  // AxROM mapper
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );
        sys.setup_cartridge(cart)
            .expect("Failed to load test cartridge");

        if let Some(bus) = sys.cpu.bus_mut() {
            // First read from PRG ROM to set the open bus value
            let prg_value = bus.read(0x8000);
            assert_eq!(prg_value, 0xAB, "PRG ROM should return 0xAB");

            // Write to WRAM area should be ignored (no WRAM present)
            bus.write(0x6000, 0x42);

            // Read from WRAM area should return open bus (last value read = 0xAB)
            assert_eq!(
                bus.read(0x6000),
                0xAB,
                "AxROM should not have WRAM - reads should return open bus (last value read)"
            );
        }
    }

    #[test]
    fn test_nes_ppu_register_mirroring() {
        // Edge case: PPU registers (0x2000-0x2007) are mirrored throughout 0x2008-0x3FFF
        use crate::bus::Bus;

        let mut sys = NesSystem::default();

        if let Some(bus) = sys.cpu.bus_mut() {
            // Write to PPUCTRL (0x2000)
            bus.write(0x2000, 0x80);

            // Read from mirrored addresses
            // Note: PPUCTRL is write-only, so we test with PPUSTATUS (0x2002) which is readable
            bus.write(0x2006, 0x3F); // PPUADDR high byte
            bus.write(0x2006, 0x00); // PPUADDR low byte

            // Test mirroring at various boundaries
            let status1 = bus.read(0x2002); // Base address
            let status2 = bus.read(0x200A); // +8 (first mirror)
            let status3 = bus.read(0x2102); // +256
            let status4 = bus.read(0x3FFE); // Near end of range (0x3FFE % 8 = 6, but should map to 2)

            // All should return status (even though values might differ due to side effects)
            // The important thing is they all access the PPU, not crash
            // We can't assert equality because reading PPUSTATUS has side effects
            let _ = (status1, status2, status3, status4);
        }
    }

    #[test]
    fn smoke_graphics() {
        // Load the test ROM
        let test_rom = include_bytes!("../../../../test_roms/nes/test.nes");

        let mut sys = NesSystem::default();

        // Mount the test ROM
        assert!(sys.mount("Cartridge", test_rom).is_ok());
        assert!(sys.is_mounted("Cartridge"));

        // Run a few frames to let the ROM initialize and render
        let mut frame = sys.step_frame().unwrap();
        for _ in 0..9 {
            frame = sys.step_frame().unwrap();
        }

        // Verify frame dimensions
        assert_eq!(frame.width, 256);
        assert_eq!(frame.height, 240);
        assert_eq!(frame.pixels.len(), 256 * 240);

        // The test ROM displays a checkerboard pattern with two alternating colors.
        // Verify that:
        // 1. Exactly 2 distinct colors are present
        // 2. The distribution is approximately 50/50

        use std::collections::HashMap;
        let mut color_counts: HashMap<u32, usize> = HashMap::new();
        for &pixel in &frame.pixels {
            *color_counts.entry(pixel).or_insert(0) += 1;
        }

        assert_eq!(
            color_counts.len(),
            2,
            "Expected exactly 2 colors for checkerboard pattern, got {}",
            color_counts.len()
        );

        // Check that both colors have roughly equal distribution (45-55% each)
        let total_pixels = frame.pixels.len();
        for (color, count) in color_counts.iter() {
            let percentage = (*count as f64 / total_pixels as f64) * 100.0;
            assert!(
                percentage >= 45.0 && percentage <= 55.0,
                "Color 0x{:08X} has {:.1}% of pixels, expected 45-55% for checkerboard",
                color,
                percentage
            );
        }
    }

    #[test]
    fn test_nes_pal_timing_detection() {
        // Create a minimal PAL ROM using NES 2.0 format
        let mut data = vec![
            0x4E, 0x45, 0x53, 0x1A, // NES<EOF>
            0x01, 0x00, // 16KB PRG, no CHR
            0x00, // Flags 6: NROM, horizontal mirroring
            0x08, // Flags 7: NES 2.0 format (bits 2-3 = 10)
            0x00, 0x00, 0x00, 0x00, 0x01, // Byte 12: PAL timing (bits 0-1 = 01)
            0x00, 0x00, 0x00,
        ];
        // Add PRG ROM (16KB) with proper reset vector
        let mut prg = vec![0; 16 * 1024];
        prg[0x1FFC] = 0x00;
        prg[0x1FFD] = 0x80;
        data.extend(prg);

        let mut sys = NesSystem::default();
        sys.load_rom(&data).expect("Failed to load PAL ROM");

        // Verify timing mode was set to PAL
        assert_eq!(sys.timing(), TimingMode::Pal);
    }

    #[test]
    fn test_nes_ntsc_timing_detection() {
        // Create a minimal NTSC ROM using NES 2.0 format
        let mut data = vec![
            0x4E, 0x45, 0x53, 0x1A, // NES<EOF>
            0x01, 0x00, // 16KB PRG, no CHR
            0x00, // Flags 6: NROM, horizontal mirroring
            0x08, // Flags 7: NES 2.0 format (bits 2-3 = 10)
            0x00, 0x00, 0x00, 0x00, 0x00, // Byte 12: NTSC timing (bits 0-1 = 00)
            0x00, 0x00, 0x00,
        ];
        // Add PRG ROM (16KB) with proper reset vector
        let mut prg = vec![0; 16 * 1024];
        prg[0x1FFC] = 0x00;
        prg[0x1FFD] = 0x80;
        data.extend(prg);

        let mut sys = NesSystem::default();
        sys.load_rom(&data).expect("Failed to load NTSC ROM");

        // Verify timing mode was set to NTSC
        assert_eq!(sys.timing(), TimingMode::Ntsc);
    }

    #[test]
    fn test_nes_timing_propagates_to_apu() {
        // Create a PAL ROM
        let mut data = vec![
            0x4E, 0x45, 0x53, 0x1A, // NES<EOF>
            0x01, 0x00, // 16KB PRG, no CHR
            0x00, 0x08, // NES 2.0 format
            0x00, 0x00, 0x00, 0x00, 0x01, // PAL timing
            0x00, 0x00, 0x00,
        ];
        let mut prg = vec![0; 16 * 1024];
        prg[0x1FFC] = 0x00;
        prg[0x1FFD] = 0x80;
        data.extend(prg);

        let mut sys = NesSystem::default();
        sys.load_rom(&data).expect("Failed to load PAL ROM");

        // Verify we can change timing mode dynamically
        sys.set_timing(TimingMode::Ntsc);
        assert_eq!(sys.timing(), TimingMode::Ntsc);
        sys.set_timing(TimingMode::Pal);
        assert_eq!(sys.timing(), TimingMode::Pal);
    }

    /// 3 dots for each cycle on NTSC and 3.2 on PAL, where what is left of a dot goes on
    /// to the next instruction
    #[test]
    fn picture_chip_keeps_the_ratio_of_its_clock() {
        for (timing, expected) in [
            (TimingMode::Ntsc, [3, 6, 9, 12, 15, 30]),
            (TimingMode::Pal, [3, 6, 9, 12, 16, 32]),
        ] {
            let bus = NesBus::new(Ppu::new(vec![], Mirroring::Vertical, timing));
            let start = bus.ppu.get_dot();
            let dots = [1, 1, 1, 1, 1, 5].map(|cycles| {
                bus.begin_instruction();
                bus.finish_ppu(cycles);
                bus.ppu.get_dot() - start
            });
            assert_eq!(dots, expected, "{timing:?}");
        }
    }

    #[test]
    fn test_nes_first_frame_register_protection() {
        // Test that PPU registers are properly write-protected during the first frame after reset
        // Reference: problemkaputt.de everynes.htm - PPU Reset section
        use crate::bus::Bus;
        use crate::cartridge::{Cartridge, Mirroring};
        use emu_core::apu::TimingMode;

        let mut sys = NesSystem::default();

        // Create a minimal test cartridge
        let cart = Cartridge::new_test(
            vec![0; 0x8000], // 32KB PRG ROM
            vec![0; 0x2000], // 8KB CHR ROM
            0,               // NROM mapper
            Mirroring::Horizontal,
            TimingMode::Ntsc,
        );
        sys.setup_cartridge(cart)
            .expect("Failed to load test cartridge");

        if let Some(bus) = sys.cpu.bus_mut() {
            // During first frame, these writes should be blocked:
            // - $2000 (PPUCTRL)
            // - $2001 (PPUMASK)
            // - $2005 (PPUSCROLL)
            // - $2006 (PPUADDR)
            // And PPUDATA ($2007) reads should return 0

            // Test PPUCTRL ($2000) write protection
            bus.write(0x2000, 0xFF);
            // PPUCTRL should remain 0 (can't read it directly, but we can verify side effects)

            // Test PPUMASK ($2001) write protection
            bus.write(0x2001, 0xFF);
            // PPUMASK should remain 0 (can't read directly)

            // Test PPUSCROLL ($2005) write protection
            bus.write(0x2005, 0x12);
            bus.write(0x2005, 0x34);
            // Scroll should not be affected (can't verify directly without reading internal state)

            // Test PPUADDR ($2006) write protection
            bus.write(0x2006, 0x20);
            bus.write(0x2006, 0x00);
            // VRAM address should not be set

            // Test PPUDATA ($2007) read protection - should return 0
            let data = bus.read(0x2007);
            assert_eq!(
                data, 0x00,
                "PPUDATA read during first frame should return 0x00"
            );

            // Now advance past the first frame by simulating VBlank end
            // The first frame protection is cleared at the end of the first VBlank
            // For this test, we'll manually clear it
            bus.ppu.clear_first_frame_lock();

            // After first frame, writes should work
            bus.write(0x2000, 0x80); // Enable NMI
            bus.write(0x2001, 0x00); // While it draws, $2007 moves the address in another way
            bus.write(0x2006, 0x20); // Set VRAM address high
            bus.write(0x2006, 0x00); // Set VRAM address low

            // Write some data to VRAM
            bus.write(0x2007, 0x42);

            // Reset address and read back
            bus.write(0x2006, 0x20);
            bus.write(0x2006, 0x00);
            // Skip buffered read
            let _ = bus.read(0x2007);
            // Read actual data
            let read_data = bus.read(0x2007);
            assert_eq!(
                read_data, 0x42,
                "After first frame, PPUDATA should be readable"
            );
        }
    }

    #[test]
    fn hidden_edges_only_change_the_picture() {
        let rom = include_bytes!("../../../../test_roms/nes/test.nes");
        let mut systems = [NesSystem::default(), NesSystem::default()];
        for sys in &mut systems {
            sys.load_rom(rom).unwrap();
        }
        let [whole, inner] = &mut systems;
        let option = |sys: &NesSystem| {
            let mut options = sys.machine_options().into_iter();
            options.find(|option| option.id == "hide_edges").unwrap()
        };
        assert_eq!(option(inner).value, options::OFF);
        inner.set_machine_option("hide_edges", options::ON).unwrap();
        assert_eq!(option(inner).value, options::ON);
        for _ in 0..10 {
            let (all, part) = (whole.step_frame().unwrap(), inner.step_frame().unwrap());
            assert_eq!((all.width, all.height), (256, 240));
            assert_eq!((part.width, part.height), (240, 216));
            for (y, line) in part.pixels.as_chunks::<240>().0.iter().enumerate() {
                assert_eq!(line[..], all.pixels[(y + 8) * 256 + 8..][..240]);
            }
        }
        assert_eq!(whole.save_state(), inner.save_state());
    }

    #[test]
    fn light_gun_points_at_the_same_spot_without_the_edges() {
        let mut sys = NesSystem::default();
        sys.set_machine_option("controllers", "Zapper").unwrap();
        sys.set_machine_option("hide_edges", options::ON).unwrap();
        // Pixel 0, 0 and the middle of what is shown
        for (seen, pixel) in [([0.0, 0.0], [8.0, 8.0]), ([0.5, 0.5], [128.0, 116.0])] {
            sys.set_light_gun(Some(seen), false);
            let ports = &sys.cpu.bus().unwrap().ports;
            let aimed = std::cell::Cell::new([0.0; 2]);
            ports.light_gun(|at| {
                aimed.set(at);
                true
            });
            let aim = aimed.get();
            assert_eq!([aim[0] * 256.0, aim[1] * 240.0].map(f32::round), pixel);
        }
    }
}
