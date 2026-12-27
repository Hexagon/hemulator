//! System-specific debug information and configuration
//!
//! This module provides a unified interface for different system types,
//! exposing their specific debug information and configuration options
//! to the egui UI in a type-safe and modular way.

use emu_core::debug::{CpuState, DisassembledInstruction, MemoryRegion};

/// Enhanced debug state with rich debugging information
#[derive(Clone)]
pub struct EnhancedDebugState {
    /// System type name
    pub system_type: String,
    /// CPU state (registers, flags, PC)
    pub cpu_state: Option<CpuState>,
    /// Memory regions available for inspection
    pub memory_regions: Vec<MemoryRegion>,
    /// Disassembled instructions around current PC
    pub disassembly: Vec<DisassembledInstruction>,
    /// Current PC for highlighting
    pub current_pc: u32,
    /// Active breakpoints, with the processors they belong to
    pub breakpoints: Vec<(usize, emu_core::breakpoints::Breakpoint)>,
    /// Names of the processors, if there are several to choose from
    pub processors: &'static [&'static str],
    /// The one that the state is of
    pub processor: usize,
}

impl EnhancedDebugState {
    pub fn new(system_type: impl Into<String>) -> Self {
        Self {
            system_type: system_type.into(),
            cpu_state: None,
            memory_regions: Vec::new(),
            disassembly: Vec::new(),
            current_pc: 0,
            breakpoints: Vec::new(),
            processors: &[],
            processor: 0,
        }
    }
}

/// Unified debug information for all systems (legacy format for property pane)
#[derive(Clone)]
pub struct SystemDebugInfo {
    pub system_type: String,
    pub fields: Vec<(String, String)>,
}

impl SystemDebugInfo {
    pub fn new(system_type: String) -> Self {
        Self {
            system_type,
            fields: Vec::new(),
        }
    }

    pub fn add_field(&mut self, label: String, value: String) {
        self.fields.push((label, value));
    }

    pub fn from_nes(info: &emu_nes::DebugInfo) -> Self {
        let mut debug_info = Self::new("NES".to_string());
        debug_info.add_field(
            "Mapper".to_string(),
            format!("{} ({})", info.mapper_name, info.mapper_number),
        );
        debug_info.add_field("Timing".to_string(), format!("{:?}", info.timing_mode));
        debug_info.add_field("PRG Banks".to_string(), format!("{}", info.prg_banks));
        debug_info.add_field("CHR Banks".to_string(), format!("{}", info.chr_banks));
        debug_info
    }

    pub fn from_gb(info: &emu_gb::DebugInfo) -> Self {
        let mut debug_info = Self::new("Game Boy".to_string());
        debug_info.add_field("PC".to_string(), format!("${:04X}", info.pc));
        debug_info.add_field("SP".to_string(), format!("${:04X}", info.sp));
        debug_info.add_field("AF".to_string(), format!("${:04X}", info.af));
        debug_info.add_field("BC".to_string(), format!("${:04X}", info.bc));
        debug_info.add_field("DE".to_string(), format!("${:04X}", info.de));
        debug_info.add_field("HL".to_string(), format!("${:04X}", info.hl));
        debug_info.add_field("IME".to_string(), format!("{}", info.ime));
        debug_info.add_field("Halted".to_string(), format!("{}", info.halted));
        debug_info.add_field("LY".to_string(), format!("{}", info.ly));
        debug_info.add_field("LCDC".to_string(), format!("${:02X}", info.lcdc));
        debug_info
    }

    pub fn from_atari2600(info: &emu_atari2600::DebugInfo) -> Self {
        let mut debug_info = Self::new("Atari 2600".to_string());
        let mut add = |name: &str, value: String| debug_info.add_field(name.to_string(), value);
        match &info.cartridge {
            Some(cart) => {
                add("ROM Size", format!("{} bytes", cart.size));
                add("Banking Scheme", cart.scheme.clone());
                add("Current Bank", cart.bank.to_string());
            }
            None => add("Cartridge", "none".to_string()),
        }
        add("Standard", info.standard.to_string());
        add("Lines per frame", info.scanlines.to_string());
        add("Scanline", info.scanline.to_string());
        add("Color clock", info.clock.to_string());
        add("Left port", info.controllers[0].to_string());
        add("Right port", info.controllers[1].to_string());
        debug_info
    }

    pub fn from_atari5200(info: &emu_atari5200::DebugInfo) -> Self {
        let mut debug_info = Self::new("Atari 5200".to_string());
        let mut add = |name: &str, value: String| debug_info.add_field(name.to_string(), value);
        let hex = |bytes: &[u8]| {
            let digits: Vec<String> = bytes.iter().map(|b| format!("{b:02X}")).collect();
            digits.join(" ")
        };
        match &info.cartridge {
            Some(cart) => {
                add("Cartridge", format!("{} KB", cart.size / 1024));
                add("Board", cart.mapper.to_string());
                if !cart.banks.is_empty() {
                    add("Banks", hex(&cart.banks));
                }
            }
            None => add("Cartridge", "none".to_string()),
        }
        let blank = if info.in_vblank { " (blank)" } else { "" };
        add("Scanline", format!("{}{}", info.scanline, blank));
        add("Cycle", info.cycle.to_string());
        add("Display list", format!("${:04X}", info.display_list));
        add(
            "Instruction",
            format!("${:02X}", info.display_list_instruction),
        );
        add("DMACTL", format!("${:02X}", info.dma_control));
        add("PRIOR", format!("${:02X}", info.priority));
        add("COLPM0-3", hex(&info.colors[..4]));
        add("COLPF0-3", hex(&info.colors[4..8]));
        add("COLBK", hex(&info.colors[8..]));
        add("HPOSP0-3", hex(&info.positions[..4]));
        add("HPOSM0-3", hex(&info.positions[4..]));
        debug_info
    }

    pub fn from_atari7800(info: &emu_atari7800::DebugInfo) -> Self {
        let mut debug_info = Self::new("Atari 7800".to_string());
        let mut add = |name: &str, value: String| debug_info.add_field(name.to_string(), value);
        match &info.cartridge {
            Some(cart) => {
                add("Cartridge", format!("{} KB", cart.size / 1024));
                add("Board", format!("{:?}", cart.board));
                add("Bank", cart.bank.to_string());
                if cart.ram_size != 0 {
                    add("Cartridge RAM", format!("{} KB", cart.ram_size / 1024));
                }
                if let Some(address) = cart.pokey {
                    add("POKEY", format!("${address:04X}"));
                }
            }
            None => add("Cartridge", "none".to_string()),
        }
        add("Standard", info.standard.to_string());
        let blank = if info.in_vblank { " (blank)" } else { "" };
        add("Scanline", format!("{}{}", info.scanline, blank));
        add("Clock", info.clock.to_string());
        let enabled = if info.maria_enabled { "on" } else { "off" };
        add("MARIA", enabled.to_string());
        add("CTRL", format!("${:02X}", info.control));
        let [dpp, dll, list] = info.lists;
        add("Display list list", format!("${dpp:04X}"));
        add("DLL entry", format!("${dll:04X}"));
        add("Display list", format!("${list:04X}"));
        add("BACKGRND", format!("${:02X}", info.colors[0]));
        for (i, palette) in info.colors.as_chunks::<4>().0.iter().enumerate() {
            let [_, c1, c2, c3] = palette;
            add(
                &format!("Palette {i}"),
                format!("{c1:02X} {c2:02X} {c3:02X}"),
            );
        }
        debug_info
    }

    pub fn from_pcengine(info: &emu_pcengine::DebugInfo) -> Self {
        let mut debug_info = Self::new("PC Engine".to_string());
        let mut add = |name: &str, value: String| debug_info.add_field(name.to_string(), value);
        add("Console", format!("{:?}, {:?}", info.model, info.region));
        match info.card_size {
            Some(size) => add("HuCard", format!("{} KB", size / 1024)),
            None => add("HuCard", "none".to_string()),
        }
        if info.card_ram != 0 {
            add("HuCard RAM", format!("{} KB", info.card_ram / 1024));
        }
        add("Scanline", info.scanline.to_string());
        add("VCE control", format!("${:02X}", info.vce_control));
        for (n, vdc) in info.vdcs.iter().enumerate() {
            let mut add = |name: &str, value: String| add(&format!("VDC {} {name}", n + 1), value);
            add("line", format!("{} ({:?})", vdc.line, vdc.phase));
            add("status", format!("${:02X}", vdc.status));
            // The fourth and the fifth do not exist.
            for (n, value) in vdc.registers.iter().enumerate() {
                if !matches!(n, 3 | 4) {
                    add(&format!("R{n:02X}"), format!("${value:04X}"));
                }
            }
        }
        debug_info
    }

    pub fn from_pc(info: &emu_pc::DebugInfo) -> Self {
        let mut debug_info = Self::new("PC".to_string());
        debug_info.add_field(
            "CS:IP".to_string(),
            format!("{:04X}:{:04X}", info.cs, info.ip),
        );
        debug_info.add_field("AX".to_string(), format!("${:04X}", info.ax));
        debug_info.add_field("BX".to_string(), format!("${:04X}", info.bx));
        debug_info.add_field("CX".to_string(), format!("${:04X}", info.cx));
        debug_info.add_field("DX".to_string(), format!("${:04X}", info.dx));
        debug_info.add_field("SP".to_string(), format!("${:04X}", info.sp));
        debug_info.add_field("BP".to_string(), format!("${:04X}", info.bp));
        debug_info.add_field("SI".to_string(), format!("${:04X}", info.si));
        debug_info.add_field("DI".to_string(), format!("${:04X}", info.di));
        debug_info.add_field("Flags".to_string(), format!("${:04X}", info.flags));
        debug_info.add_field("Cycles".to_string(), format!("{}", info.cycles));
        debug_info
    }

    pub fn from_snes(info: &emu_snes::DebugInfo) -> Self {
        let mut debug_info = Self::new("SNES".to_string());
        debug_info.add_field("ROM Size".to_string(), format!("{} bytes", info.rom_size));
        debug_info.add_field("SMC Header".to_string(), format!("{}", info.has_smc_header));
        debug_info.add_field(
            "PBR:PC".to_string(),
            format!("{:02X}:{:04X}", info.pbr, info.pc),
        );
        debug_info.add_field(
            "Emulation Mode".to_string(),
            format!("{}", info.emulation_mode),
        );
        debug_info
    }

    pub fn from_n64(info: &emu_n64::DebugInfo) -> Self {
        let mut debug_info = Self::new("N64".to_string());
        debug_info.add_field("ROM Name".to_string(), info.rom_name.clone());
        debug_info.add_field("ROM Size".to_string(), format!("{} MB", info.rom_size_mb));
        debug_info.add_field("PC".to_string(), format!("${:016X}", info.pc));
        debug_info.add_field("RSP".to_string(), info.rsp_state.clone());
        debug_info.add_field("RSP PC".to_string(), format!("0x{:03X}", info.rsp_pc));
        debug_info.add_field("RDP Status".to_string(), format!("{:?}", info.rdp_status));
        debug_info.add_field(
            "Framebuffer".to_string(),
            info.framebuffer_resolution.clone(),
        );
        debug_info
    }

    pub fn from_chip8(info: &emu_chip8::DebugInfo) -> Self {
        let mut debug_info = Self::new("CHIP-8".to_string());
        debug_info.add_field("Mode".to_string(), info.mode.clone());
        debug_info.add_field("Resolution".to_string(), info.resolution.clone());
        debug_info.add_field("PC".to_string(), format!("${:04X}", info.pc));
        debug_info.add_field("I".to_string(), format!("${:04X}", info.i));
        debug_info.add_field("SP".to_string(), format!("{}", info.sp));
        debug_info.add_field("V0".to_string(), format!("${:02X}", info.v0));
        debug_info.add_field("VF".to_string(), format!("${:02X}", info.vf));
        debug_info.add_field("Delay Timer".to_string(), format!("{}", info.delay_timer));
        debug_info.add_field("Sound Timer".to_string(), format!("{}", info.sound_timer));
        debug_info
    }

    /// Create debug info from a system implementing the Debugger trait
    /// This is a fallback for systems that don't have a custom DebugInfo struct
    pub fn from_debugger(
        system_name: impl Into<String>,
        debugger: &dyn emu_core::debug::Debugger,
    ) -> Self {
        let mut debug_info = Self::new(system_name.into());
        let cpu_state = debugger.get_cpu_state();

        // Add PC
        debug_info.add_field("PC".to_string(), format!("${:04X}", cpu_state.pc));

        // Add all registers
        for reg in &cpu_state.registers {
            let formatted_value = match reg.width {
                8 => format!("${:02X}", reg.value),
                16 => format!("${:04X}", reg.value),
                32 => format!("${:08X}", reg.value),
                64 => format!("${:016X}", reg.value),
                _ => format!("${:X}", reg.value),
            };
            debug_info.add_field(reg.name.clone(), formatted_value);
        }

        debug_info
    }
}

/// Configuration options for different system types
#[allow(clippy::upper_case_acronyms)]
#[allow(dead_code)]
pub enum SystemConfig {
    NES(NesConfig),
    GameBoy(GameBoyConfig),
    Atari2600(Atari2600Config),
    PC(PcConfig),
    SNES(SnesConfig),
    N64(N64Config),
}

#[allow(dead_code)]
#[derive(Default)]
pub struct NesConfig {
    pub ppu_show_sprites: bool,
    pub ppu_show_background: bool,
    pub apu_channels_enabled: [bool; 5], // Pulse1, Pulse2, Triangle, Noise, DMC
}

#[allow(dead_code)]
#[derive(Default)]
pub struct GameBoyConfig {
    pub ppu_show_sprites: bool,
    pub ppu_show_background: bool,
    pub ppu_show_window: bool,
}

#[allow(dead_code)]
#[derive(Default)]
pub struct Atari2600Config {
    pub tia_show_playfield: bool,
    pub tia_show_sprites: bool,
}

#[allow(dead_code)]
#[derive(Default)]
pub struct PcConfig {
    pub show_bda_inspector: bool,
    pub video_adapter: String,
}

#[allow(dead_code)]
#[derive(Default)]
pub struct SnesConfig {
    pub ppu_mode: u8,
}

#[allow(dead_code)]
#[derive(Default)]
pub struct N64Config {
    pub rdp_enable_texturing: bool,
    pub rsp_show_microcode: bool,
}

impl SystemConfig {
    #[allow(dead_code)]
    pub fn system_name(&self) -> &str {
        match self {
            SystemConfig::NES(_) => "NES",
            SystemConfig::GameBoy(_) => "Game Boy",
            SystemConfig::Atari2600(_) => "Atari 2600",
            SystemConfig::PC(_) => "PC",
            SystemConfig::SNES(_) => "SNES",
            SystemConfig::N64(_) => "N64",
        }
    }
}
