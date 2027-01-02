//! Sega Master System main system implementation

use crate::bus::SmsMemory;
use crate::light_phaser::ControllerKind;
use crate::psg::SmsPsg;
use crate::vdp::Vdp;
use emu_core::cpu_z80::{CpuZ80, MemoryZ80};
use emu_core::debug::Debugger;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::media::SaveFile;
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::renderer::Renderer;
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use serde_json::Value;
use std::borrow::Cow;
use thiserror::Error;

/// SMS emulator errors
#[derive(Debug, Error)]
pub enum SmsError {
    #[error("Invalid mount point")]
    InvalidMountPoint,
    #[error("No cartridge")]
    NoCartridge,
}

/// Data for the tile viewer tab (SMS)
#[derive(Clone)]
pub struct TileViewerData {
    /// VRAM data (16KB)
    pub vram: Vec<u8>,
    /// Color RAM (32 bytes for palette)
    pub cram: Vec<u8>,
    /// Palette colors as RGB (32 colors)
    pub palette: Vec<u32>,
    /// VDP registers
    pub registers: Vec<u8>,
}

/// Mount point of the save file of a cartridge with a battery
pub const SAVE_RAM: &str = "SaveRam";

/// Sega Master System emulator
pub struct SmsSystem {
    save_file: SaveFile,
    // CPU
    pub(crate) cpu: CpuZ80<SmsMemory>,

    // Timing
    cycles: u64,
    total_cycles: u64,
    timing_mode: emu_core::apu::TimingMode,

    // State
    /// Whether a cartridge is loaded
    cartridge_loaded: bool,
    /// Whether a BIOS is loaded
    bios_loaded: bool,
    /// Whether this is a Game Gear system
    is_game_gear: bool,
    /// The PAUSE button is down
    pause_pressed: bool,
    /// The PAUSE button went down and the CPU has not seen it
    nmi_pending: bool,

    // Debugging
    /// Instruction tracer for debugging
    pub(crate) instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    /// Breakpoint manager for debugging
    pub(crate) breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

/// Version 1 lacked the picture and was never offered to users.
const SAVE_STATE_VERSION: u32 = 2;

impl SmsSystem {
    /// Create a new SMS system
    pub fn new() -> Self {
        let vdp = Vdp::new();
        let mut psg = SmsPsg::new();
        psg.set_fm(true);

        // Create empty ROM
        let rom = vec![0; 0x8000];
        let memory = SmsMemory::new(rom, vdp, psg);

        // Create CPU
        let cpu = CpuZ80::new(memory);

        Self {
            cpu,
            cycles: 0,
            total_cycles: 0,
            timing_mode: emu_core::apu::TimingMode::Ntsc,
            cartridge_loaded: false,
            bios_loaded: false,
            save_file: SaveFile::default(),
            is_game_gear: false,
            pause_pressed: false,
            nmi_pending: false,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        }
    }

    /// Create a new Game Gear system
    pub fn new_game_gear() -> Self {
        let vdp = Vdp::new_game_gear();
        let psg = SmsPsg::new_game_gear();

        let rom = vec![0; 0x8000];
        let memory = SmsMemory::new_game_gear(rom, vdp, psg);
        let cpu = CpuZ80::new(memory);

        Self {
            cpu,
            cycles: 0,
            total_cycles: 0,
            timing_mode: emu_core::apu::TimingMode::Ntsc, // GG is always NTSC
            cartridge_loaded: false,
            bios_loaded: false,
            save_file: SaveFile::default(),
            is_game_gear: true,
            pause_pressed: false,
            nmi_pending: false,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        }
    }

    /// Check if this is a Game Gear system
    pub fn is_game_gear(&self) -> bool {
        self.is_game_gear
    }

    /// Load a ROM
    pub fn load_rom(&mut self, rom_data: Vec<u8>) {
        // Log first few bytes for debugging
        log(LogCategory::CPU, LogLevel::Debug, || {
            format!(
                "SMS ROM: First 16 bytes: {:02X?}",
                &rom_data[0..16.min(rom_data.len())]
            )
        });

        // The header has a region code, but it is the same for America and Europe,
        // so it does not tell the television standard.
        self.set_timing(emu_core::apu::TimingMode::Ntsc);

        // Load ROM into existing memory (preserves BIOS)
        self.cpu.memory.load_rom(rom_data);

        // Log detected mapper
        log(LogCategory::CPU, LogLevel::Info, || {
            format!("SMS: Mapper={}", self.cpu.memory.mapper_type().name())
        });

        self.reset();
    }

    /// Insert a cartridge for European (PAL) consoles
    pub fn mount_european_cartridge(&mut self, data: &[u8]) -> Result<(), SmsError> {
        self.mount("cartridge", data)?;
        if !self.is_game_gear {
            self.set_timing(emu_core::apu::TimingMode::Pal);
        }
        Ok(())
    }

    /// Set the buttons of controller 1, 0 = pressed: up, down, left, right, 1, 2
    /// from bit 0 up
    pub fn set_controller_1(&mut self, state: u8) {
        self.cpu.memory.set_controller_1(state);
    }

    /// Set the buttons of controller 2, in the same order
    pub fn set_controller_2(&mut self, state: u8) {
        self.cpu.memory.set_controller_2(state);
    }

    /// Point the Light Phaser at a place in the picture, from 0.0 to 1.0 from the left
    /// and the top, or beside it. Does nothing if it is not connected.
    pub fn set_light_phaser(&mut self, aim: Option<[f32; 2]>, trigger: bool) {
        let (width, height) = {
            let vdp = &self.cpu.memory.vdp;
            let frame = vdp.get_frame();
            (frame.width as f32, frame.height as f32)
        };
        if let Some(phaser) = &mut self.cpu.memory.light_phaser {
            phaser.aim = aim.map(|[x, y]| ((x * width) as i32, (y * height) as i32));
            phaser.trigger = trigger;
        }
    }

    /// Whether the Light Phaser is connected
    pub fn uses_light_phaser(&self) -> bool {
        self.cpu.memory.light_phaser.is_some()
    }

    /// A paddle is connected, which the frontend turns with the mouse.
    pub fn uses_mouse(&self) -> bool {
        self.cpu.memory.paddle.is_some()
    }

    /// Turn the paddle by a number of its 256 steps to the right, and set its button.
    pub fn turn_paddle(&mut self, steps: f32, button: bool) {
        if let Some(paddle) = &mut self.cpu.memory.paddle {
            paddle.turn(steps);
            paddle.button = button;
        }
    }

    /// Set the PAUSE button of the Master System, which causes a NMI when it goes
    /// down. The Game Gear has none.
    pub fn set_pause_button(&mut self, pressed: bool) {
        self.nmi_pending |= pressed && !self.pause_pressed && !self.is_game_gear;
        self.pause_pressed = pressed;
    }

    /// Set Game Gear Start button state
    pub fn set_gg_start_button(&mut self, pressed: bool) {
        self.cpu.memory.set_gg_start_button(pressed);
    }
}

impl Default for SmsSystem {
    fn default() -> Self {
        Self::new()
    }
}

/// CPU cycles per line, on NTSC and PAL
pub(crate) const CYCLES_PER_LINE: u64 = 228;

impl SmsSystem {
    /// Clock of the CPU
    fn cpu_hz(&self) -> f64 {
        crate::psg::cpu_hz(self.timing_mode)
    }

    /// Lines per frame
    fn lines(&self) -> u64 {
        match self.timing_mode {
            emu_core::apu::TimingMode::Pal => 313,
            _ => 262,
        }
    }
}

impl System for SmsSystem {
    type Error = SmsError;

    fn frame_rate_hz(&self) -> f64 {
        self.cpu_hz() / (CYCLES_PER_LINE * self.lines()) as f64
    }

    fn pixel_aspect(&self, _frame: &Frame) -> f64 {
        if self.is_game_gear {
            // 160x144 pixels on a 4:3 LCD
            return emu_core::pixel_aspect::monitor(160, 144);
        }
        // The CPU runs at two thirds of the speed of the pixels
        emu_core::pixel_aspect::television(self.cpu_hz() * 1.5, self.timing_mode)
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        EmulationInfo::new(vec![
            C::processor("CPU", "Zilog Z80A", Interpreter),
            C::lle("Video", "VDP 315-5124/5246"),
            C::lle(
                "Audio",
                if self.cpu.memory.psg.has_fm() {
                    "SN76489, YM2413"
                } else {
                    "SN76489"
                },
            ),
            C::firmware("BIOS", "SMS BIOS", self.bios_loaded),
        ])
    }

    fn reset(&mut self) {
        log(LogCategory::CPU, LogLevel::Info, || {
            "SMS: System reset".to_string()
        });
        self.cpu.reset();
        self.cpu.memory.power_on();
        {
            let vdp = &mut self.cpu.memory.vdp;
            vdp.set_pal(matches!(self.timing_mode, emu_core::apu::TimingMode::Pal));
            vdp.reset();
        }
        self.cpu.memory.psg.reset();
        self.cycles = 0;
        self.nmi_pending = false;
        self.total_cycles = 0;

        log(LogCategory::CPU, LogLevel::Debug, || {
            format!(
                "SMS CPU: PC=${:04X}, SP=${:04X}, A=${:02X}, F=${:02X}",
                self.cpu.pc, self.cpu.sp, self.cpu.a, self.cpu.f
            )
        });
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        let target_cycles = CYCLES_PER_LINE * self.lines();

        let mut finished = true;
        while self.cycles < target_cycles {
            // Log CPU state on first few cycles (using cycles count directly)
            if self.cycles < 100 {
                let opcode = self.cpu.memory.read(self.cpu.pc);
                log(LogCategory::CPU, LogLevel::Debug, || {
                    format!(
                        "SMS CPU: PC=${:04X} opcode=${:02X}, SP=${:04X}, A=${:02X}, BC=${:04X}, DE=${:04X}, HL=${:04X}",
                        self.cpu.pc, opcode, self.cpu.sp, self.cpu.a,
                        ((self.cpu.b as u16) << 8) | self.cpu.c as u16,
                        ((self.cpu.d as u16) << 8) | self.cpu.e as u16,
                        ((self.cpu.h as u16) << 8) | self.cpu.l as u16
                    )
                });
            }

            if std::mem::take(&mut self.nmi_pending) {
                let nmi_cycles = emu_core::watched_call!(self.breakpoint_manager, self.cpu.nmi());
                self.cycles += nmi_cycles as u64;
                self.total_cycles += nmi_cycles as u64;
                self.cpu.memory.psg.run(nmi_cycles);
            }

            if !self.cpu.halted && self.breakpoint_manager.stops_at(self.cpu.pc as u32) {
                finished = false;
                break;
            }

            // Execute one CPU instruction
            let pc_before = self.cpu.pc as u32;
            let cpu_cycles =
                emu_core::watched_call!(self.breakpoint_manager, self.cpu.step()) as u64;
            self.cycles += cpu_cycles;
            self.total_cycles += cpu_cycles;
            self.cpu.memory.psg.run(cpu_cycles as u32);

            // Record instruction if tracing is enabled
            if self.instruction_tracer.is_enabled() {
                if let Some(instr) = self.disassemble_instruction(pc_before) {
                    let cpu_state = self.get_cpu_state();
                    self.instruction_tracer.trace(instr, cpu_state);
                }
            }

            let scanline = (self.cycles / CYCLES_PER_LINE) % self.lines();
            self.cpu.memory.vdp.set_scanline(scanline as u16);

            // Update cycle-in-scanline on the bus so TH transitions can latch H-counter
            let cycle_in_scanline = (self.cycles % CYCLES_PER_LINE) as u32;
            self.cpu.memory.set_cycle_in_scanline(cycle_in_scanline);
            self.cpu.memory.run_controllers(scanline as i32);

            // Check if VDP /INT line is active (any enabled interrupt pending).
            // On real SMS hardware, the Z80 has a single /IRQ line driven by
            // the VDP:  /INT = (frame_pending AND IE0) OR (line_pending AND IE1).
            // The ISR reads the status register to identify the interrupt type,
            // which clears ALL pending flags and de-asserts /INT.
            if self.cpu.memory.vdp.irq_line_active() {
                let irq_cycles =
                    emu_core::watched_call!(self.breakpoint_manager, self.cpu.interrupt(0xFF));
                self.cycles += irq_cycles as u64;
                self.total_cycles += irq_cycles as u64;
                self.cpu.memory.psg.run(irq_cycles);
            }
        }

        if finished {
            self.cycles -= target_cycles;
        }

        // Get frame from VDP
        let frame = self.cpu.memory.vdp.get_frame().clone();

        Ok(frame)
    }

    fn save_state(&self) -> Value {
        let state = || -> Result<Value, serde_json::Error> {
            Ok(serde_json::json!({
                "system": "sms",
                "version": SAVE_STATE_VERSION,
                "cycles": self.cycles,
                "total_cycles": self.total_cycles,
                "timing_mode": self.timing_mode,
                "cpu": self.cpu.save_state(),
                "memory": serde_json::to_value(&self.cpu.memory)?,
                "vdp": serde_json::to_value(&self.cpu.memory.vdp)?,
                "psg": self.cpu.memory.psg.get_state(),
            }))
        };
        state().unwrap_or_default()
    }

    fn load_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        use serde::de::{Deserialize, Error};
        if state["system"] != "sms" || state["version"] != SAVE_STATE_VERSION {
            return Err(serde_json::Error::custom(format!(
                "not an SMS save state of version {SAVE_STATE_VERSION}"
            )));
        }
        // Decode and check everything before touching the running machine, so
        // a bad state leaves it unchanged.
        let cycles = u64::deserialize(&state["cycles"])?;
        let total_cycles = u64::deserialize(&state["total_cycles"])?;
        let timing_mode = emu_core::apu::TimingMode::deserialize(&state["timing_mode"])?;
        let memory = SmsMemory::deserialize(&state["memory"])?;
        let vdp = Vdp::deserialize(&state["vdp"])?;
        if !memory.fits(&self.cpu.memory) || !vdp.fits(&self.cpu.memory.vdp) {
            return Err(serde_json::Error::custom(
                "the save state is for another cartridge",
            ));
        }
        self.cpu.memory.psg.set_state(&state["psg"])?;
        self.cpu.load_state(&state["cpu"]);
        self.cpu.memory.restore(memory);
        self.cpu.memory.vdp = vdp;
        self.cycles = cycles;
        self.nmi_pending = false;
        self.total_cycles = total_cycles;
        self.timing_mode = timing_mode;
        Ok(())
    }

    fn supports_save_states(&self) -> bool {
        self.cartridge_loaded
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        if self.is_game_gear {
            return Vec::new();
        }
        let has_fm = self.cpu.memory.psg.has_fm();
        let memory = &self.cpu.memory;
        let controller = if memory.light_phaser.is_some() {
            ControllerKind::LightPhaser
        } else if memory.paddle.is_some() {
            ControllerKind::Paddle
        } else {
            ControllerKind::ControlPad
        };
        vec![
            MachineOption::new("fm_sound", "FM sound unit", has_fm).restarts(),
            MachineOption::new("controller1", "Controller 1", controller).per_game(),
        ]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        match id {
            "fm_sound" if !self.is_game_gear => {
                let has_fm = parse(id, value)?;
                // Games look for it when they start
                if has_fm != self.cpu.memory.psg.has_fm() {
                    self.cpu.memory.psg.set_fm(has_fm);
                    self.reset();
                }
            }
            "controller1" if !self.is_game_gear => {
                let kind: ControllerKind = parse(id, value)?;
                let memory = &mut self.cpu.memory;
                let phaser = memory.light_phaser.unwrap_or_default();
                let paddle = memory.paddle.unwrap_or_default();
                memory.light_phaser = (kind == ControllerKind::LightPhaser).then_some(phaser);
                memory.paddle = (kind == ControllerKind::Paddle).then_some(paddle);
            }
            _ => return Err(OptionError::unknown_option(id)),
        }
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        let cart_extensions = if self.is_game_gear {
            vec!["gg".to_string()]
        } else {
            vec!["sms".to_string()]
        };

        vec![
            MountPointInfo {
                id: "bios".to_string(),
                name: "BIOS ROM".to_string(),
                extensions: vec!["sms".to_string(), "bin".to_string(), "rom".to_string()],
                required: false,
                kind: MountKind::Firmware,
            },
            MountPointInfo {
                id: "cartridge".to_string(),
                name: "Cartridge".to_string(),
                extensions: cart_extensions,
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
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        match mount_point_id {
            "bios" => {
                if data.is_empty() {
                    return Err(SmsError::InvalidMountPoint);
                }

                log(LogCategory::CPU, LogLevel::Info, || {
                    format!("SMS: Loading BIOS ({} bytes)", data.len())
                });

                // Load BIOS into memory
                self.cpu.memory.load_bios(data.to_vec());
                self.bios_loaded = true;
                Ok(())
            }
            "cartridge" => {
                self.load_rom(data.to_vec());
                self.cartridge_loaded = true;
                self.save_file.detach();
                Ok(())
            }
            SAVE_RAM if !self.cartridge_loaded => Err(SmsError::NoCartridge),
            SAVE_RAM => {
                // The RAM takes part once it has something in it.
                if data.is_empty() {
                    self.save_file.attach(&mut [], &[]);
                } else {
                    self.save_file.attach(self.cpu.memory.cart_ram_mut(), data);
                }
                Ok(())
            }
            _ => Err(SmsError::InvalidMountPoint),
        }
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        match mount_point_id {
            "bios" => {
                log(LogCategory::CPU, LogLevel::Info, || {
                    "SMS: Unloading BIOS".to_string()
                });

                // Clear BIOS (no default BIOS)
                self.cpu.memory.load_bios(Vec::new());
                self.bios_loaded = false;
                Ok(())
            }
            "cartridge" => {
                self.load_rom(vec![0; 0x8000]);
                self.cartridge_loaded = false;
                self.save_file.detach();
                Ok(())
            }
            SAVE_RAM => {
                self.save_file.detach();
                Ok(())
            }
            _ => Err(SmsError::InvalidMountPoint),
        }
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            "bios" => self.bios_loaded,
            "cartridge" => self.cartridge_loaded,
            SAVE_RAM => self.save_file.is_attached(),
            _ => false,
        }
    }

    /// The header does not tell which cartridges have a battery, so any may save.
    /// Nothing is written unless the game uses the RAM.
    fn save_ram_mount(&self) -> Option<&'static str> {
        self.cartridge_loaded.then_some(SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        let ram = self.cpu.memory.cart_ram();
        let outdated =
            mount_point_id == SAVE_RAM && !ram.is_empty() && self.save_file.is_outdated(ram);
        outdated.then_some(Cow::Borrowed(ram))
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if mount_point_id == SAVE_RAM {
            self.save_file.mark_saved(self.cpu.memory.cart_ram());
        }
    }

    fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger> {
        Some(self)
    }

    fn get_total_cycles(&self) -> u64 {
        self.total_cycles
    }
}

impl SmsSystem {
    /// Get audio samples from the PSG
    ///
    /// This method generates the requested number of audio samples by clocking
    /// the SN76489 PSG audio chip.
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.cpu.memory.psg.generate_samples(count)
    }

    /// Set timing mode (NTSC/PAL) for the system
    ///
    /// This updates both the system timing and PSG's clock rate to match the selected mode.
    pub fn set_timing(&mut self, timing: emu_core::apu::TimingMode) {
        self.timing_mode = timing;
        self.cpu.memory.psg.set_timing(timing);
        self.cpu
            .memory
            .vdp
            .set_pal(matches!(timing, emu_core::apu::TimingMode::Pal));
    }

    /// Get current timing mode
    pub fn get_timing(&self) -> emu_core::apu::TimingMode {
        self.timing_mode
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

    /// Get tile viewer data for debugging
    pub fn get_tile_viewer_data(&self) -> TileViewerData {
        self.cpu.memory.vdp.get_tile_viewer_data()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cartridge_ram_is_saved() {
        use emu_core::cpu_z80::MemoryZ80;
        let machine = || {
            let mut sys = SmsSystem::new();
            sys.mount("cartridge", &[0; 0x20000]).unwrap();
            sys
        };
        let write = |sys: &mut SmsSystem, val| {
            sys.cpu.memory.write(0xFFFC, 0x08);
            sys.cpu.memory.write(0x8123, val);
        };
        emu_core::state_check::check_save_file(machine, write).unwrap();

        // A state from before the game used the RAM can still be loaded.
        let mut sys = machine();
        let state = sys.save_state();
        write(&mut sys, 1);
        sys.load_state(&state).unwrap();

        // Another game does not get the RAM of the last one.
        write(&mut sys, 1);
        sys.mount("cartridge", &[0; 0x20000]).unwrap();
        assert!(sys.cpu.memory.cart_ram().is_empty());
    }
    use emu_core::cpu_z80::MemoryZ80;

    #[test]
    fn games_find_and_hear_the_fm_unit() {
        let mut sys = SmsSystem::new();
        let found = |sys: &mut SmsSystem| {
            let memory = &mut sys.cpu.memory;
            memory.io_write(0x3E, 0x04); // controller ports off
            let found = (0..4).all(|val| {
                memory.io_write(0xF2, val);
                memory.io_read(0xF2) == val
            });
            memory.io_write(0x3E, 0);
            found
        };
        let loudness = |sys: &mut SmsSystem, control| {
            sys.cpu.memory.io_write(0xF2, control);
            sys.get_audio_samples(2000);
            let samples = sys.get_audio_samples(2000);
            samples.iter().map(|&s| (s as i32).abs()).max().unwrap()
        };
        assert!(found(&mut sys));
        for (register, val) in [(0x30, 0x20), (0x10, 0x80), (0x20, 0x18)] {
            sys.cpu.memory.io_write(0xF0, register);
            sys.cpu.memory.io_write(0xF1, val);
        }
        assert!(loudness(&mut sys, 1) > 500);
        assert_eq!(loudness(&mut sys, 0), 0);

        // The state has the sound in it
        let state = sys.save_state();
        let mut other = SmsSystem::new();
        other.load_state(&state).unwrap();
        assert_eq!(loudness(&mut other, 1), loudness(&mut sys, 1));

        sys.set_machine_option("fm_sound", "off").unwrap();
        assert!(!found(&mut sys));
        assert_eq!(loudness(&mut sys, 1), 0);
        assert!(SmsSystem::new_game_gear().machine_options().is_empty());
    }

    #[test]
    fn test_system_creation() {
        let system = SmsSystem::new();
        let mount_points = system.mount_points();
        assert_eq!(mount_points.len(), 3);
        assert_eq!(mount_points[2].id, SAVE_RAM);
        assert!(!mount_points[2].required);
        assert_eq!(mount_points[0].name, "BIOS ROM");
        assert!(!mount_points[0].required);
        assert_eq!(mount_points[1].name, "Cartridge");
        assert!(mount_points[1].required);

        // BIOS should not be loaded by default
        assert!(!system.is_mounted("bios"));
    }

    #[test]
    fn test_system_reset() {
        let mut system = SmsSystem::new();
        system.cycles = 12345;
        system.reset();
        assert_eq!(system.cycles, 0);
    }

    #[test]
    fn test_rom_loading() {
        let mut system = SmsSystem::new();
        let rom = vec![0xAB; 0x8000];
        system.load_rom(rom);

        // Verify ROM was loaded
        assert_eq!(system.cpu.memory.read(0x100), 0xAB);
    }

    #[test]
    fn test_step_frame() {
        let mut system = SmsSystem::new();

        // Load a simple ROM that just loops
        let mut rom = vec![0; 0x8000];
        rom[0] = 0x18; // JR opcode (not yet implemented in Z80, but ROM is loaded)
        rom[1] = 0xFE; // -2 (infinite loop)

        system.load_rom(rom);

        let frame = system.step_frame().unwrap();

        // Verify frame dimensions
        assert_eq!(frame.width, 256);
        assert_eq!(frame.height, 192);
    }

    #[test]
    fn smoke_graphics() {
        // Load the test ROM
        let rom = include_bytes!("../../../../test_roms/sms/test.sms");
        let mut system = SmsSystem::new();
        system.load_rom(rom.to_vec());

        system.reset();

        // Run for several frames to allow initialization
        for _ in 0..10 {
            let _ = system.step_frame();
        }

        // Get a frame
        let frame = system.step_frame().unwrap();

        // Verify frame dimensions
        assert_eq!(frame.width, 256);
        assert_eq!(frame.height, 192);

        // The test ROM should produce a checkerboard pattern
        // Count unique colors and their distribution
        use std::collections::HashMap;
        let mut color_counts: HashMap<u32, usize> = HashMap::new();
        for &pixel in &frame.pixels {
            *color_counts.entry(pixel).or_insert(0) += 1;
        }

        // We expect exactly 2 colors: white (0xFFFFFFFF) and black (0xFF000000)
        assert_eq!(
            color_counts.len(),
            2,
            "Expected 2 colors (checkerboard), got {}",
            color_counts.len()
        );

        // Count white and black pixels
        let white_count = *color_counts.get(&0xFFFFFFFF).unwrap_or(&0);
        let black_count = *color_counts.get(&0xFF000000).unwrap_or(&0);
        let total_pixels = frame.pixels.len();

        let white_percentage = (white_count as f32 / total_pixels as f32) * 100.0;
        let black_percentage = (black_count as f32 / total_pixels as f32) * 100.0;

        println!(
            "Test ROM: {:.1}% white, {:.1}% black (expected ~50% each for checkerboard)",
            white_percentage, black_percentage
        );

        // For a perfect checkerboard, we expect exactly 50% white and 50% black
        // Allow small tolerance for rounding
        assert!(
            (white_percentage - 50.0).abs() < 1.0,
            "Expected ~50% white pixels, got {:.1}%",
            white_percentage
        );
        assert!(
            (black_percentage - 50.0).abs() < 1.0,
            "Expected ~50% black pixels, got {:.1}%",
            black_percentage
        );
    }

    #[test]
    fn test_enhanced_rom() {
        // Load the enhanced test ROM
        let rom = include_bytes!("../../../../test_roms/sms/test_enhanced.sms");
        let mut system = SmsSystem::new();
        system.load_rom(rom.to_vec());
        system.reset();

        // Run for several frames
        for _ in 0..20 {
            let _ = system.step_frame();
        }

        // Get a frame
        let frame = system.step_frame().unwrap();

        // Verify we have multiple colors (should have white, red, green, blue backdrop)
        use std::collections::HashMap;
        let mut color_counts: HashMap<u32, usize> = HashMap::new();
        for &pixel in &frame.pixels {
            *color_counts.entry(pixel).or_insert(0) += 1;
        }

        println!(
            "Enhanced ROM produced {} unique colors:",
            color_counts.len()
        );
        for (color, count) in &color_counts {
            println!(
                "  Color {:08X}: {} pixels ({:.2}%)",
                color,
                count,
                (*count as f32 / frame.pixels.len() as f32) * 100.0
            );
        }

        // Should have at least 3 colors (backdrop + multiple tile colors)
        assert!(
            color_counts.len() >= 3,
            "Expected at least 3 colors, got {}",
            color_counts.len()
        );
    }

    #[test]
    fn test_vdp_interrupt_triggers() {
        let mut system = SmsSystem::new();

        // Load a simple ROM that enables interrupts
        let mut rom = vec![0; 0x8000];

        // At 0x0000: Enable interrupts and loop
        rom[0x0000] = 0xFB; // EI - Enable interrupts
        rom[0x0001] = 0xED; // IM 1 (prefix)
        rom[0x0002] = 0x56; // IM 1 (opcode)
        rom[0x0003] = 0x76; // HALT - Wait for interrupt

        // At 0x0038: Interrupt handler (IM 1 jumps here)
        rom[0x0038] = 0xFB; // EI - Re-enable interrupts
        rom[0x0039] = 0xED; // RETI (prefix)
        rom[0x003A] = 0x4D; // RETI (opcode)

        system.load_rom(rom);
        system.reset();

        // Enable VDP frame interrupts by setting bit 5 of register 1
        // Use VDP control port to write register 1
        system.cpu.memory.vdp.write_control(0x20); // First byte: value
        system.cpu.memory.vdp.write_control(0x81); // Second byte: register 1

        // Execute initial instructions
        system.cpu.step(); // EI
        system.cpu.step(); // IM 1 (prefix)
        system.cpu.step(); // IM 1 (opcode)

        // Verify state after EI and IM 1
        assert!(system.cpu.iff1, "Interrupts should be enabled after EI");
        assert_eq!(system.cpu.im, 1, "Should be in interrupt mode 1");

        // CPU should now be in HALT state
        system.cpu.step(); // HALT
        assert!(system.cpu.halted, "CPU should be halted");

        let initial_pc = system.cpu.pc;

        // Execute step_frame which should trigger the interrupt via VDP
        // Set scanline to 192 to trigger frame interrupt
        system.cpu.memory.vdp.set_scanline(192);

        // Check if interrupt is pending
        let interrupt_pending = system.cpu.memory.vdp.frame_interrupt_pending();
        assert!(
            interrupt_pending,
            "Frame interrupt should be pending at scanline 192"
        );

        // Manually trigger the interrupt like step_frame does
        system.cpu.interrupt(0xFF);

        // Verify interrupt was triggered
        assert!(!system.cpu.halted, "CPU should exit halt on interrupt");
        assert_eq!(
            system.cpu.pc, 0x0038,
            "PC should jump to IM 1 interrupt vector"
        );
        assert!(
            !system.cpu.iff1,
            "Interrupts should be disabled during handler"
        );

        println!(
            "Interrupt test passed: PC jumped from 0x{:04X} to 0x{:04X}",
            initial_pc, system.cpu.pc
        );
    }

    #[test]
    fn test_interrupt_with_disabled_iff1() {
        let mut system = SmsSystem::new();

        // Load a simple ROM
        let mut rom = vec![0; 0x8000];
        rom[0] = 0xF3; // DI - Disable interrupts
        rom[1] = 0x00; // NOP

        system.load_rom(rom);
        system.reset();

        system.cpu.step(); // DI

        let initial_pc = system.cpu.pc;

        // Try to trigger interrupt
        system.cpu.interrupt(0xFF);

        // PC should not change because interrupts are disabled
        assert_eq!(system.cpu.pc, initial_pc);
        assert!(!system.cpu.iff1, "Interrupts should remain disabled");
    }

    #[test]
    fn test_nmi_functionality() {
        let mut system = SmsSystem::new();

        // Load a simple ROM with NMI handler
        let mut rom = vec![0; 0x8000];

        // Main program
        rom[0x0000] = 0xFB; // EI
        rom[0x0001] = 0x76; // HALT

        // NMI handler at 0x0066
        rom[0x0066] = 0xED; // RETN
        rom[0x0067] = 0x45; // RETN

        system.load_rom(rom);
        system.reset();

        system.cpu.step(); // EI (sets delay, doesn't enable yet)
        system.cpu.step(); // HALT (EI delay expires, iff1/iff2 now enabled)
        assert!(
            system.cpu.iff1,
            "Interrupts should be enabled after EI delay"
        );

        let initial_pc = system.cpu.pc;

        // Trigger NMI
        system.cpu.nmi();

        // Verify NMI behavior
        assert_eq!(system.cpu.pc, 0x0066, "PC should jump to NMI vector");
        assert!(!system.cpu.iff1, "IFF1 should be disabled");
        assert!(system.cpu.iff2, "IFF2 should preserve previous IFF1 state");

        println!(
            "NMI test passed: PC jumped from 0x{:04X} to 0x{:04X}",
            initial_pc, system.cpu.pc
        );
    }

    #[test]
    fn test_audio_generation_integration() {
        let mut system = SmsSystem::new();

        // Generate audio samples
        let samples = system.get_audio_samples(1000);

        // Should generate exactly the requested number of samples
        assert_eq!(samples.len(), 1000);

        // With default muted state, samples should be near zero
        let max_sample = samples.iter().map(|&s| s.abs()).max().unwrap_or(0);
        assert!(
            max_sample <= 100,
            "Expected near-silent output by default, got max sample: {}",
            max_sample
        );

        // Now write to PSG to enable a tone
        // Set channel 0 to max volume
        system.cpu.memory.io_write(0x7F, 0x90); // Volume 0 (max)

        // Set a frequency
        system.cpu.memory.io_write(0x7F, 0x80 | 0x04); // Low bits
        system.cpu.memory.io_write(0x7F, 0x01); // High bits

        // Generate more samples
        let samples_with_tone = system.get_audio_samples(1000);
        assert_eq!(samples_with_tone.len(), 1000);

        // Should now have audible output
        let non_zero_count = samples_with_tone.iter().filter(|&&s| s != 0).count();
        assert!(
            non_zero_count > 0,
            "Expected audio output after enabling tone"
        );
    }

    #[test]
    fn test_set_timing_mode() {
        use emu_core::apu::TimingMode;

        let mut system = SmsSystem::new();

        // Change to PAL timing
        system.set_timing(TimingMode::Pal);

        // Should still be able to generate audio
        let samples = system.get_audio_samples(100);
        assert_eq!(samples.len(), 100);

        // Change back to NTSC
        system.set_timing(TimingMode::Ntsc);

        let samples = system.get_audio_samples(100);
        assert_eq!(samples.len(), 100);
    }

    #[test]
    fn test_cycle_counting() {
        let mut system = SmsSystem::new();

        // Load a simple ROM with known instruction cycles
        let mut rom = vec![0; 0x8000];
        rom[0x0000] = 0x00; // NOP (4 cycles)
        rom[0x0001] = 0x00; // NOP (4 cycles)
        rom[0x0002] = 0xC3; // JP 0x0000 (10 cycles)
        rom[0x0003] = 0x00;
        rom[0x0004] = 0x00;

        system.load_rom(rom);
        system.reset();

        // Initial cycles should be 0
        assert_eq!(system.cycles, 0, "Initial cycles should be 0");

        // Execute one NOP (4 cycles)
        let cycles = system.cpu.step() as u64;
        system.cycles += cycles;
        assert_eq!(cycles, 4, "NOP should take 4 cycles");
        assert_eq!(system.cycles, 4, "Total cycles should be 4 after one NOP");

        // Execute another NOP (4 cycles)
        let cycles = system.cpu.step() as u64;
        system.cycles += cycles;
        assert_eq!(system.cycles, 8, "Total cycles should be 8 after two NOPs");

        // Execute JP instruction (10 cycles)
        let cycles = system.cpu.step() as u64;
        system.cycles += cycles;
        assert_eq!(cycles, 10, "JP should take 10 cycles");
        assert_eq!(system.cycles, 18, "Total cycles should be 18");
    }

    #[test]
    fn frames_have_whole_lines() {
        use emu_core::apu::TimingMode;

        for (timing, lines, rate) in [
            (TimingMode::Ntsc, 262, 59.9227),
            (TimingMode::Pal, 313, 49.7015),
        ] {
            let mut system = SmsSystem::new();
            // Endless loop
            system
                .mount("cartridge", &[0x18, 0xFE].repeat(0x4000))
                .unwrap();
            system.set_timing(timing);
            for _ in 0..10 {
                system.step_frame().unwrap();
            }
            let cycles = 10 * 228 * lines;
            assert!(system.total_cycles.abs_diff(cycles) < 30);
            assert!((system.frame_rate_hz() - rate).abs() < 0.001);
        }
    }

    #[test]
    fn test_save_load_state() {
        let mut system = SmsSystem::new();

        // Load a ROM and run for a bit
        let mut rom = vec![0; 0x8000];
        rom[0] = 0x3E; // LD A, n
        rom[1] = 0x42;
        rom[2] = 0x06; // LD B, n
        rom[3] = 0x12;
        rom[4] = 0x76; // HALT

        system.load_rom(rom);
        system.reset();

        // Execute a few instructions
        system.cpu.step(); // LD A, 0x42
        system.cpu.step(); // LD B, 0x12

        // Verify CPU state before save
        assert_eq!(system.cpu.a, 0x42);
        assert_eq!(system.cpu.b, 0x12);

        // Save state
        let state = system.save_state();

        // Modify system state
        system.cpu.a = 0xFF;
        system.cpu.b = 0xFF;
        system.cycles = 99999;

        // Verify state was modified
        assert_eq!(system.cpu.a, 0xFF);
        assert_eq!(system.cpu.b, 0xFF);

        // Load state
        system.load_state(&state).unwrap();

        // Verify state was restored
        assert_eq!(system.cpu.a, 0x42);
        assert_eq!(system.cpu.b, 0x12);
    }

    #[test]
    fn test_save_load_state_cpu_registers() {
        let mut system = SmsSystem::new();
        system.load_rom(vec![0; 0x8000]);

        // Set various CPU registers
        system.cpu.a = 0xAA;
        system.cpu.f = 0x55;
        system.cpu.b = 0x11;
        system.cpu.c = 0x22;
        system.cpu.d = 0x33;
        system.cpu.e = 0x44;
        system.cpu.h = 0x55;
        system.cpu.l = 0x66;
        system.cpu.ix = 0x1234;
        system.cpu.iy = 0x5678;
        system.cpu.sp = 0xFFFE;
        system.cpu.pc = 0x8000;
        system.cpu.iff1 = true;
        system.cpu.iff2 = false;
        system.cpu.im = 2;
        system.cycles = 12345;

        // Save and restore
        let state = system.save_state();
        system.cpu.a = 0;
        system.cpu.f = 0;
        system.load_state(&state).unwrap();

        // Verify all registers restored
        assert_eq!(system.cpu.a, 0xAA);
        assert_eq!(system.cpu.f, 0x55);
        assert_eq!(system.cpu.b, 0x11);
        assert_eq!(system.cpu.c, 0x22);
        assert_eq!(system.cpu.d, 0x33);
        assert_eq!(system.cpu.e, 0x44);
        assert_eq!(system.cpu.h, 0x55);
        assert_eq!(system.cpu.l, 0x66);
        assert_eq!(system.cpu.ix, 0x1234);
        assert_eq!(system.cpu.iy, 0x5678);
        assert_eq!(system.cpu.sp, 0xFFFE);
        assert_eq!(system.cpu.pc, 0x8000);
        assert!(system.cpu.iff1);
        assert!(!system.cpu.iff2);
        assert_eq!(system.cpu.im, 2);
        assert_eq!(system.cycles, 12345);
    }

    #[test]
    fn test_save_load_state_memory() {
        let mut system = SmsSystem::new();
        system.load_rom(vec![0; 0x8000]);

        // Write some data to RAM
        system.cpu.memory.write(0xC000, 0xAB);
        system.cpu.memory.write(0xC100, 0xCD);
        system.cpu.memory.write(0xDFFF, 0xEF);

        // Save state
        let state = system.save_state();

        // Clear RAM
        system.cpu.memory.write(0xC000, 0);
        system.cpu.memory.write(0xC100, 0);
        system.cpu.memory.write(0xDFFF, 0);

        // Load state
        system.load_state(&state).unwrap();

        // Verify RAM was restored
        assert_eq!(system.cpu.memory.read(0xC000), 0xAB);
        assert_eq!(system.cpu.memory.read(0xC100), 0xCD);
        assert_eq!(system.cpu.memory.read(0xDFFF), 0xEF);
    }

    #[test]
    fn test_save_load_state_vdp() {
        let mut system = SmsSystem::new();
        system.load_rom(vec![0; 0x8000]);

        // Write to VDP registers and VRAM
        system.cpu.memory.vdp.write_control(0x20); // Register value
        system.cpu.memory.vdp.write_control(0x81); // Write to register 1

        // Write to VRAM
        system.cpu.memory.vdp.write_control(0x00); // Address low
        system.cpu.memory.vdp.write_control(0x40); // Address high (VRAM write)
        system.cpu.memory.vdp.write_data(0x42);

        // Get tile viewer data to verify state
        let data_before = system.get_tile_viewer_data();

        // Save state
        let state = system.save_state();

        // Modify VDP state
        system.cpu.memory.vdp.reset();

        // Load state
        system.load_state(&state).unwrap();

        // Verify VDP state was restored
        let data_after = system.get_tile_viewer_data();
        assert_eq!(data_after.registers[1], data_before.registers[1]);
        assert_eq!(data_after.vram[0], data_before.vram[0]);
        assert_eq!(data_after.registers[1], 0x20);
        assert_eq!(data_after.vram[0], 0x42);
    }

    #[test]
    fn save_state_continues_exactly() {
        use emu_core::state_check::{check_reset, check_save_state};

        for rom in [
            &include_bytes!("../../../../test_roms/sms/test_enhanced.sms")[..],
            &include_bytes!("../../../../test_roms/sms/SMSTestSuite.sms")[..],
        ] {
            for game_gear in [false, true] {
                let machine = |frames| {
                    let mut system = if game_gear {
                        SmsSystem::new_game_gear()
                    } else {
                        SmsSystem::new()
                    };
                    system.mount("cartridge", rom).unwrap();
                    system.reset();
                    // A tone and noise, since the ROMs may be silent
                    for data in [0x84, 0x1A, 0x92, 0xE5, 0xF4] {
                        system.cpu.memory.psg.write(data);
                    }
                    for frame in 0..frames {
                        step(&mut system, frame);
                        system.step_frame().unwrap();
                    }
                    system
                };
                fn step(system: &mut SmsSystem, frame: usize) -> Vec<i16> {
                    system.set_controller_1(if frame % 20 < 5 { 0x10 } else { 0 });
                    system.get_audio_samples(735)
                }
                check_save_state(&mut machine(25), &mut machine(7), 25, step).unwrap();
                let new = || {
                    let mut system = machine(0);
                    system.reset();
                    system
                };
                check_reset(new, 25, 25, step).unwrap();
            }
        }
    }

    #[test]
    fn game_gear_plays_channels_on_the_chosen_side() {
        let loudness = |stereo: Option<u8>| {
            let mut system = SmsSystem::new_game_gear();
            system
                .mount("cartridge", &[0x18, 0xFE].repeat(0x4000))
                .unwrap();
            // A tone on channel 1
            for data in [0xA4, 0x0A, 0xB0] {
                system.cpu.memory.io_write(0x7F, data);
            }
            if let Some(stereo) = stereo {
                system.cpu.memory.io_write(0x06, stereo);
            }
            system.step_frame().unwrap();
            let samples = system.get_audio_samples(735);
            assert_eq!(samples.len(), 2 * 735);
            [0, 1].map(|side| {
                let samples = samples.iter().skip(side).step_by(2);
                samples.map(|sample| sample.unsigned_abs()).max().unwrap() > 1000
            })
        };
        assert_eq!(loudness(None), [true, true]);
        assert_eq!(loudness(Some(0x20)), [true, false]);
        assert_eq!(loudness(Some(0x02)), [false, true]);
        assert_eq!(loudness(Some(0xDD)), [false, false]);
    }

    #[test]
    fn game_gear_registers_are_not_those_of_the_master_system() {
        let mut system = SmsSystem::new_game_gear();
        let bus = &mut system.cpu.memory;
        // Start is not pressed; an NTSC console sold outside Japan
        assert_eq!(bus.io_read(0x00), 0xC0);
        // Without a cable the inputs are high, and outputs keep their level
        assert_eq!(bus.io_read(0x01) & 0x7F, 0x7F);
        bus.io_write(0x02, 0xF0);
        bus.io_write(0x01, 0x05);
        assert_eq!(bus.io_read(0x01) & 0x7F, 0x75);
        // Nothing is on its way over the cable
        bus.io_write(0x05, 0x3F);
        bus.io_write(0x03, 0x12);
        assert_eq!(
            [0x02, 0x03, 0x04, 0x05].map(|port| bus.io_read(port)),
            [0xF0, 0x12, 0xFF, 0x38]
        );
        // The controller still answers
        assert_eq!(bus.io_read(0xDC), 0xFF);
    }

    #[test]
    fn reset_returns_to_the_first_banks_and_keeps_saved_data() {
        let mut system = SmsSystem::new();
        system.mount("cartridge", &vec![0; 8 * 0x4000]).unwrap();
        let fresh = system.save_state();
        for (addr, value) in [(0xFFFC, 0x08), (0x8000, 0x5A), (0xFFFF, 5), (0xFFFD, 3)] {
            system.cpu.memory.write(addr, value);
        }
        system.cpu.memory.io_write(0x3E, 0x40);
        system.cpu.memory.io_write(0x3F, 0x00);
        system.reset();
        assert_eq!(system.cpu.memory.cart_ram()[0], 0x5A);
        system.cpu.memory.cart_ram_mut().fill(0);
        let mut fresh = fresh["memory"].clone();
        let mut reset = system.save_state()["memory"].clone();
        fresh["cart_ram"].take();
        reset["cart_ram"].take();
        assert_eq!(reset, fresh);
    }

    #[test]
    fn wrong_save_states_change_nothing() {
        let machine = |banks: usize| {
            let mut system = SmsSystem::new();
            system.mount("cartridge", &vec![0; banks * 0x4000]).unwrap();
            system
        };
        let mut system = machine(4);
        let before = system.save_state();
        let mut old = before.clone();
        old["version"] = 1.into();
        let mut broken = before.clone();
        broken["vdp"]["frame"]["pixels"] = "z:AwA=".into();
        let mut no_psg = before.clone();
        no_psg["psg"]["psg"] = 1.into();
        for state in [old, broken, no_psg, machine(8).save_state()] {
            assert!(system.load_state(&state).is_err());
            assert_eq!(system.save_state(), before);
        }
    }

    #[test]
    fn test_save_load_state_invalid_system() {
        let mut system = SmsSystem::new();
        system.load_rom(vec![0; 0x8000]);

        // Try to load a state from a different system
        let invalid_state = serde_json::json!({
            "system": "nes",
            "version": 1,
        });

        let result = system.load_state(&invalid_state);
        assert!(result.is_err(), "Should reject state from different system");
    }

    #[test]
    fn the_second_controller_is_split_over_both_ports() {
        let mut system = SmsSystem::new();
        let mut ports = |buttons: [u8; 2]| {
            system.set_controller_1(!buttons[0]);
            system.set_controller_2(!buttons[1]);
            let memory = &mut system.cpu.memory;
            (!memory.io_read(0xDC), !memory.io_read(0xDD) & 0x3F)
        };
        assert_eq!(ports([0, 0]), (0, 0));
        assert_eq!(ports([0x3F, 0]), (0x3F, 0));
        for (button, expected) in [
            (0, (0x40, 0)), // Up
            (1, (0x80, 0)), // Down
            (2, (0, 0x01)), // Left
            (3, (0, 0x02)), // Right
            (4, (0, 0x04)), // 1
            (5, (0, 0x08)), // 2
        ] {
            assert_eq!(ports([0, 1 << button]), expected, "button {button}");
        }
    }

    #[test]
    fn pause_causes_one_nmi_per_press() {
        use emu_core::cpu_z80::MemoryZ80;
        let mut rom = vec![0; 0x8000];
        rom[..4].copy_from_slice(&[0x31, 0xF0, 0xDF, 0x18]); // LD SP,$DFF0; JR to itself
        rom[4] = 0xFE;
        rom[0x66..0x6B].copy_from_slice(&[0x21, 0x00, 0xC1, 0x34, 0xC9]); // INC ($C100); RET
        for (mut system, expected) in [
            (SmsSystem::new(), [0, 1, 1, 1, 2]),
            (SmsSystem::new_game_gear(), [0; 5]),
        ] {
            system.mount("cartridge", &rom).unwrap();
            let counts = [false, true, true, false, true].map(|pressed| {
                system.set_pause_button(pressed);
                system.step_frame().unwrap();
                system.cpu.memory.read(0xC100)
            });
            assert_eq!(counts, expected);
        }
    }

    #[test]
    fn only_european_cartridges_run_at_50_hz() {
        use emu_core::apu::TimingMode;
        let mut rom = vec![0; 0x8000];
        rom[0x7FF0..0x7FF8].copy_from_slice(b"TMR SEGA");
        for region in [0x3C, 0x4C] {
            rom[0x7FFF] = region;
            let mut system = SmsSystem::new();
            system.mount("cartridge", &rom).unwrap();
            assert_eq!(system.get_timing(), TimingMode::Ntsc);
            system.mount_european_cartridge(&rom).unwrap();
            assert_eq!(system.get_timing(), TimingMode::Pal);
            system.reset();
            assert_eq!(system.get_timing(), TimingMode::Pal);
            system.mount("cartridge", &rom).unwrap();
            assert_eq!(system.get_timing(), TimingMode::Ntsc);

            let mut game_gear = SmsSystem::new_game_gear();
            game_gear.mount_european_cartridge(&rom).unwrap();
            assert_eq!(game_gear.get_timing(), TimingMode::Ntsc);
        }
    }

    #[test]
    fn test_save_load_state_timing_mode() {
        use emu_core::apu::TimingMode;
        let mut system = SmsSystem::new();
        system.load_rom(vec![0; 0x8000]);

        // Set to PAL mode
        system.set_timing(TimingMode::Pal);
        assert_eq!(system.get_timing(), TimingMode::Pal);

        // Save state
        let state = system.save_state();

        // Change to NTSC
        system.set_timing(TimingMode::Ntsc);
        assert_eq!(system.get_timing(), TimingMode::Ntsc);

        // Load state - should restore PAL
        system.load_state(&state).unwrap();
        assert_eq!(system.get_timing(), TimingMode::Pal);
        // VDP is_pal must match the restored timing mode
        assert!(
            system.cpu.memory.vdp.get_pal(),
            "VDP is_pal should be true after restoring PAL save state"
        );
    }

    /// Verifies that the VDP follows the timing mode of the save state.
    #[test]
    fn test_save_load_state_vdp_is_pal_roundtrip() {
        use emu_core::apu::TimingMode;
        let mut system = SmsSystem::new();
        system.load_rom(vec![0; 0x8000]);

        // Switch to PAL so is_pal=true propagates to VDP
        system.set_timing(TimingMode::Pal);
        assert!(system.cpu.memory.vdp.get_pal());

        // Full round-trip: save → NTSC → load
        let state = system.save_state();
        system.set_timing(TimingMode::Ntsc);
        assert!(!system.cpu.memory.vdp.get_pal());
        system.load_state(&state).unwrap();
        assert!(
            system.cpu.memory.vdp.get_pal(),
            "VDP is_pal must be restored to true after load"
        );
    }

    #[test]
    fn test_bios_mount_unmount() {
        let mut system = SmsSystem::new();

        // System should NOT have BIOS loaded by default
        assert!(!system.is_mounted("bios"));

        // Create a test BIOS (1KB)
        let test_bios = vec![0x42; 0x400];

        // Mount custom BIOS
        system.mount("bios", &test_bios).unwrap();
        assert!(system.is_mounted("bios"));

        // Unmount BIOS
        system.unmount("bios").unwrap();
        assert!(!system.is_mounted("bios"));
    }

    #[test]
    fn test_bios_disabled_by_default() {
        let system = SmsSystem::new();

        // Without BIOS loaded, it should be disabled
        assert!(!system.cpu.memory.is_bios_enabled());
    }

    #[test]
    fn test_bios_rom_reads() {
        let mut system = SmsSystem::new();

        // Create a test BIOS with known data
        let mut test_bios = vec![0; 0x400];
        test_bios[0] = 0xAB;
        test_bios[0x100] = 0xCD;
        test_bios[0x3FF] = 0xEF;

        system.mount("bios", &test_bios).unwrap();

        // Enable BIOS via memory control (clear bit 3)
        system.cpu.memory.io_write(0x3E, 0x00);

        // Verify BIOS is readable when enabled
        assert_eq!(system.cpu.memory.read(0x0000), 0xAB);
        assert_eq!(system.cpu.memory.read(0x0100), 0xCD);
        assert_eq!(system.cpu.memory.read(0x03FF), 0xEF);
    }

    #[test]
    fn test_bios_disable_via_memory_control() {
        let mut system = SmsSystem::new();

        // Load test BIOS and cartridge ROM
        let test_bios = vec![0xAA; 0x400];
        system.mount("bios", &test_bios).unwrap();

        let rom = vec![0xBB; 0x8000];
        system.load_rom(rom);

        // With BIOS enabled, should read BIOS
        assert!(system.cpu.memory.is_bios_enabled());
        assert_eq!(system.cpu.memory.read(0x0000), 0xAA);

        // Disable BIOS via memory control register (set bit 3)
        system.cpu.memory.io_write(0x3E, 0x08);

        // Now should read cartridge ROM
        assert!(!system.cpu.memory.is_bios_enabled());
        assert_eq!(system.cpu.memory.read(0x0000), 0xBB);

        // Re-enable BIOS (clear bit 3)
        system.cpu.memory.io_write(0x3E, 0x00);

        // Should read BIOS again
        assert!(system.cpu.memory.is_bios_enabled());
        assert_eq!(system.cpu.memory.read(0x0000), 0xAA);
    }

    /// Smoke test for the SMSTestSuite ROM (v0.37 by sverx).
    /// Verifies the ROM boots, executes past crt0/SMS_init, and produces valid frames.
    ///
    /// ROM source: https://github.com/sverx/SMSTestSuite
    #[test]
    fn sms_test_suite_draws() {
        let rom = include_bytes!("../../../../test_roms/sms/SMSTestSuite.sms");
        let mut system = SmsSystem::new();
        system.load_rom(rom.to_vec());
        system.reset();

        // Run enough frames to get past crt0 + SMS_init
        for _ in 0..10 {
            let _ = system.step_frame();
        }

        let frame = system.step_frame().unwrap();

        // Verify basic frame dimensions
        assert_eq!(frame.width, 256);
        assert_eq!(frame.height, 192);

        // All pixels must carry a fully-opaque alpha channel (0xFF in bits 31-24)
        for &pixel in &frame.pixels {
            assert_eq!(
                pixel >> 24,
                0xFF,
                "Pixel {pixel:#010X} is missing alpha channel"
            );
        }

        // CPU must have advanced past reset vector and be executing game code
        assert!(
            system.cpu.pc > 0x0010,
            "CPU PC={:04X} — looks like crt0 never ran",
            system.cpu.pc
        );
    }
}
