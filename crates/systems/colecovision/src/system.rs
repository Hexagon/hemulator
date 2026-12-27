//! ColecoVision main system implementation

use crate::bus::ColecoVisionMemory;
use crate::psg::{ColecoVisionPsg, CPU_HZ};
use crate::spinner::ControllerKind;
use emu_core::cpu_z80::CpuZ80;
use emu_core::debug::Debugger;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::renderer::Renderer;
use emu_core::tms9918a::Tms9918a;
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use serde_json::Value;
use thiserror::Error;

/// ColecoVision emulator errors
#[derive(Debug, Error)]
pub enum ColecoVisionError {
    #[error("Invalid mount point")]
    InvalidMountPoint,
    #[error("BIOS not loaded")]
    BiosNotLoaded,
    #[error("Cartridge not loaded")]
    CartridgeNotLoaded,
}

/// CPU cycles per scanline (342 VDP pixel clocks / 1.5)
const CYCLES_PER_LINE: u64 = 228;
/// CPU cycles per frame (262 NTSC scanlines)
const CYCLES_PER_FRAME: u64 = CYCLES_PER_LINE * 262;

/// Data for the tile viewer tab (ColecoVision)
#[derive(Clone)]
pub struct TileViewerData {
    /// VRAM data (16KB)
    pub vram: Vec<u8>,
    /// Palette colors as RGB (16 colors)
    pub palette: Vec<u32>,
    /// VDP registers
    pub registers: Vec<u8>,
}

/// ColecoVision emulator
pub struct ColecoVisionSystem {
    // CPU
    pub(crate) cpu: CpuZ80<ColecoVisionMemory>,

    // Timing
    cycles: u64,
    /// Previous level of the VDP /INT output (for NMI edge detection)
    vdp_int_prev: bool,

    // Loaded media
    bios_loaded: bool,
    cartridge_loaded: bool,

    // Debugging
    /// Instruction tracer for debugging
    pub instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    /// Breakpoint manager for debugging
    pub breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

impl ColecoVisionSystem {
    /// Create a new ColecoVision system
    pub fn new() -> Self {
        let vdp = Tms9918a::new();
        let psg = ColecoVisionPsg::new();

        // Create empty BIOS and ROM
        let bios = vec![0; 0x2000]; // 8KB BIOS
        let rom = vec![0; 0x8000]; // 32KB default ROM size
        let memory = ColecoVisionMemory::new(bios, rom, vdp, psg);

        // Create CPU
        let cpu = CpuZ80::new(memory);

        Self {
            cpu,
            cycles: 0,
            vdp_int_prev: false,
            bios_loaded: false,
            cartridge_loaded: false,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        }
    }

    /// Load BIOS ROM
    pub fn load_bios(&mut self, bios_data: Vec<u8>) {
        log(LogCategory::CPU, LogLevel::Info, || {
            format!("ColecoVision: Loading BIOS ({} bytes)", bios_data.len())
        });

        self.bios_loaded = true;

        // Create new memory with BIOS
        let rom = if self.cartridge_loaded {
            // Keep existing ROM
            self.cpu.memory.rom.clone()
        } else {
            vec![0; 0x8000]
        };

        let vdp = std::mem::replace(&mut self.cpu.memory.vdp, Tms9918a::new());
        let psg = std::mem::take(&mut self.cpu.memory.psg);
        let mut memory = ColecoVisionMemory::new(bios_data, rom, vdp, psg);
        memory.controller_kind = self.cpu.memory.controller_kind;
        self.cpu = CpuZ80::new(memory);
        self.reset();
    }

    /// Load a cartridge ROM
    pub fn load_cartridge(&mut self, rom_data: Vec<u8>) {
        log(LogCategory::CPU, LogLevel::Info, || {
            format!("ColecoVision: Loading cartridge ({} bytes)", rom_data.len())
        });

        self.cartridge_loaded = true;

        // Create new memory with cartridge
        let bios = if self.bios_loaded {
            // Keep existing BIOS
            self.cpu.memory.bios.clone()
        } else {
            vec![0; 0x2000]
        };

        let vdp = std::mem::replace(&mut self.cpu.memory.vdp, Tms9918a::new());
        let psg = std::mem::take(&mut self.cpu.memory.psg);
        let mut memory = ColecoVisionMemory::new(bios, rom_data, vdp, psg);
        memory.controller_kind = self.cpu.memory.controller_kind;
        self.cpu = CpuZ80::new(memory);
        self.reset();
    }

    /// Both sound chips run along with the CPU.
    fn run_sound(&mut self, cycles: u32) {
        let memory = &mut self.cpu.memory;
        let module = &mut memory.module;
        memory.psg.run(cycles, |clocks| module.run_sound(clocks));
    }

    /// Get audio samples from the SN76489, and from the sound chip of the Super Game
    /// Module if the game uses it.
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.cpu.memory.psg.generate_samples(count)
    }

    /// Get tile viewer data for debugging
    pub fn get_tile_viewer_data(&self) -> TileViewerData {
        let (vram, palette, registers) = self.cpu.memory.vdp.get_tile_viewer_data();
        TileViewerData {
            vram,
            palette,
            registers,
        }
    }

    /// Set joystick/fire button state for controller 1 or 2
    ///
    /// Bits: 0 = left fire, 1 = right fire, 4 = up, 5 = down, 6 = left, 7 = right.
    pub fn set_controller(&mut self, controller: u8, state: u8) {
        if (1..=2).contains(&controller) {
            self.cpu
                .memory
                .set_controller(controller as usize - 1, state);
        }
    }

    /// A wheel or ball is connected, which the frontend turns with the mouse.
    pub fn uses_mouse(&self) -> bool {
        self.cpu.memory.controller_kind != ControllerKind::HandController
    }

    /// Turn the steering wheel, or roll the ball, by a number of steps to the right and
    /// down. The buttons are the left and right fire button of controller 1. Call it
    /// after [`Self::set_controller`].
    pub fn turn(&mut self, steps: [f32; 2], buttons: [bool; 2]) {
        self.cpu.memory.turn(steps, buttons);
    }

    /// Set pressed keypad keys for controller 1 or 2
    ///
    /// Bit n = key n for 0-9, bit 10 = `*`, bit 11 = `#`.
    pub fn set_keypad(&mut self, controller: u8, keys: u16) {
        if (1..=2).contains(&controller) {
            self.cpu.memory.set_keypad(controller as usize - 1, keys);
        }
    }

    // Use standard instruction tracer helper methods
    emu_core::impl_instruction_tracer_methods!();

    /// Check if instruction tracing is enabled
    pub fn is_instruction_tracing_enabled(&self) -> bool {
        self.instruction_tracer.is_enabled()
    }

    // Use standard breakpoint management helper methods
    emu_core::impl_breakpoint_methods!();

    /// Enable or disable breakpoints
    pub fn set_breakpoints_enabled(&mut self, enabled: bool) {
        self.breakpoint_manager.set_enabled(enabled);
    }

    /// Get the breakpoint manager
    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }
}

impl Default for ColecoVisionSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl System for ColecoVisionSystem {
    type Error = ColecoVisionError;

    fn frame_rate_hz(&self) -> f64 {
        CPU_HZ / CYCLES_PER_FRAME as f64
    }

    fn pixel_aspect(&self, _frame: &Frame) -> f64 {
        use emu_core::apu::TimingMode;

        // The CPU runs at two thirds of the speed of the pixels
        emu_core::pixel_aspect::television(CPU_HZ * 1.5, TimingMode::Ntsc)
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        EmulationInfo::new(vec![
            C::processor("CPU", "Zilog Z80A", Interpreter),
            C::lle("Video", "TMS9918A"),
            C::lle("Audio", "SN76489"),
            if self.bios_loaded {
                C::lle("BIOS", "ColecoVision BIOS").with_note("real ROM")
            } else {
                C::stub("BIOS", "ColecoVision BIOS").with_note("not mounted (required)")
            },
        ])
    }

    fn reset(&mut self) {
        self.cpu.memory.module = Default::default();
        self.cpu.reset();
        self.cpu.memory.vdp.reset();
        self.cpu.memory.psg.reset(); // Reset PSG without replacing the shared reference
        self.cycles = 0;
        self.vdp_int_prev = false;
        log(LogCategory::Bus, LogLevel::Info, || {
            "ColecoVision: System reset".to_string()
        });
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        // Run up to the next frame boundary so frames stay aligned with the VDP
        let target_cycles = (self.cycles / CYCLES_PER_FRAME + 1) * CYCLES_PER_FRAME;

        while self.cycles < target_cycles {
            if !self.cpu.halted && self.breakpoint_manager.stops_at(self.cpu.pc as u32) {
                break;
            }
            let pc_before = self.cpu.pc as u32;
            let cpu_cycles = emu_core::watched_call!(self.breakpoint_manager, self.cpu.step());
            self.cycles += cpu_cycles as u64;
            self.run_sound(cpu_cycles);
            if self.cpu.memory.run_spinners(cpu_cycles) {
                // Their line stays for a moment, until the CPU allows interrupts.
                let cycles =
                    emu_core::watched_call!(self.breakpoint_manager, self.cpu.interrupt(0xFF));
                self.cycles += cycles as u64;
                self.run_sound(cycles);
            }

            if self.instruction_tracer.is_enabled() {
                if let Some(instr) = self.disassemble_instruction(pc_before) {
                    let cpu_state = self.get_cpu_state();
                    self.instruction_tracer.trace(instr, cpu_state);
                }
            }

            // Advance the VDP beam (renders lines as they complete)
            let scanline = ((self.cycles % CYCLES_PER_FRAME) / CYCLES_PER_LINE) as u16;
            let int_line = {
                let vdp = &mut self.cpu.memory.vdp;
                vdp.set_scanline(scanline);
                vdp.interrupt_line()
            };

            // The VDP /INT output is wired to the Z80 /NMI pin, which is edge-triggered
            if int_line && !self.vdp_int_prev {
                let nmi_cycles = emu_core::watched_call!(self.breakpoint_manager, self.cpu.nmi());
                self.cycles += nmi_cycles as u64;
                self.run_sound(nmi_cycles);
            }
            self.vdp_int_prev = int_line;
        }

        Ok(self.cpu.memory.vdp.get_frame().clone())
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        let kind = self.cpu.memory.controller_kind;
        vec![MachineOption::new("controller1", "Controller 1", kind).per_game()]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        match id {
            "controller1" => self.cpu.memory.controller_kind = parse(id, value)?,
            _ => return Err(OptionError::unknown_option(id)),
        }
        Ok(())
    }

    fn save_state(&self) -> Value {
        serde_json::json!({
            "system": "colecovision",
            "version": 1,
            "cycles": self.cycles,
            "vdp_int_prev": self.vdp_int_prev,
            "cpu": self.cpu.save_state(),
            "vdp": self.cpu.memory.vdp.get_state(),
            "psg": self.cpu.memory.psg.get_state(),
            "memory": self.cpu.memory.get_state(),
        })
    }

    fn load_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        // Validate system type
        if let Some(system) = state.get("system").and_then(|s| s.as_str()) {
            if system != "colecovision" {
                // Return error by trying to deserialize incompatible data
                let _: () = serde_json::from_value(serde_json::json!({
                    "error": "Incompatible system type"
                }))?;
                return Ok(()); // Will never reach here
            }
        }

        // Load CPU state
        if let Some(cpu_state) = state.get("cpu") {
            self.cpu.load_state(cpu_state);
        }

        // Load VDP state
        if let Some(vdp_state) = state.get("vdp") {
            self.cpu.memory.vdp.set_state(vdp_state)?;
        }

        // Load PSG state
        if let Some(psg_state) = state.get("psg") {
            self.cpu.memory.psg.set_state(psg_state)?;
        }

        // Load memory state
        if let Some(memory_state) = state.get("memory") {
            self.cpu.memory.set_state(memory_state)?;
        }

        // Load cycles
        if let Some(cycles) = state.get("cycles").and_then(|v| v.as_u64()) {
            self.cycles = cycles;
        }
        if let Some(prev) = state.get("vdp_int_prev").and_then(|v| v.as_bool()) {
            self.vdp_int_prev = prev;
        }

        Ok(())
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        vec![
            MountPointInfo {
                id: "BIOS".to_string(),
                name: "BIOS ROM".to_string(),
                extensions: vec!["rom".to_string(), "bin".to_string()],
                required: true,
                kind: MountKind::Firmware,
            },
            MountPointInfo {
                id: "Cartridge".to_string(),
                name: "Cartridge".to_string(),
                extensions: vec!["col".to_string(), "bin".to_string()],
                required: true,
                kind: MountKind::Game,
            },
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        match mount_point_id {
            "BIOS" => {
                self.load_bios(data.to_vec());
                Ok(())
            }
            "Cartridge" => {
                self.load_cartridge(data.to_vec());
                Ok(())
            }
            _ => Err(ColecoVisionError::InvalidMountPoint),
        }
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        match mount_point_id {
            "BIOS" => {
                self.bios_loaded = false;
                Ok(())
            }
            "Cartridge" => {
                self.cartridge_loaded = false;
                Ok(())
            }
            _ => Err(ColecoVisionError::InvalidMountPoint),
        }
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            "BIOS" => self.bios_loaded,
            "Cartridge" => self.cartridge_loaded,
            _ => false,
        }
    }

    fn debugger(&self) -> Option<&dyn Debugger> {
        Some(self)
    }

    fn get_total_cycles(&self) -> u64 {
        self.cycles
    }
}
