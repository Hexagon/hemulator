//! SG-1000 and SC-3000 main system implementation

use crate::bus::{buttons, Sg1000Memory};
use crate::cartridge::CartridgeKind;
use crate::psg::Sg1000Psg;
use emu_core::apu::TimingMode;
use emu_core::cassette::CassetteError;
use emu_core::cpu_z80::CpuZ80;
use emu_core::debug::Debugger;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::renderer::Renderer;
use emu_core::tms9918a::{Tms9918a, LINES_PER_FRAME, LINES_PER_FRAME_PAL};
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use serde_json::Value;
use std::borrow::Cow;
use thiserror::Error;

/// SG-1000 emulator errors
#[derive(Debug, Error)]
pub enum Sg1000Error {
    #[error("Invalid mount point")]
    InvalidMountPoint,
    #[error("Cartridge not loaded")]
    CartridgeNotLoaded,
    #[error("Tape image not supported: {0}")]
    Tape(#[from] CassetteError),
}

/// Machine to emulate
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Model {
    /// SG-1000 console
    #[default]
    Sg1000,
    /// SC-3000 home computer: the same hardware with a keyboard, a cassette port
    /// and more RAM
    Sc3000,
}

impl Model {
    /// Built-in work RAM in bytes
    pub fn work_ram(self) -> usize {
        match self {
            Self::Sg1000 => 0x400,
            Self::Sc3000 => 0x800,
        }
    }
}

/// CPU cycles per scanline (342 VDP pixel clocks / 1.5)
const CYCLES_PER_LINE: u32 = 228;

/// Data for the tile viewer tab (SG-1000)
#[derive(Clone)]
pub struct TileViewerData {
    /// VRAM data (16KB)
    pub vram: Vec<u8>,
    /// Palette colors as RGB (16 colors)
    pub palette: Vec<u32>,
    /// VDP registers
    pub registers: Vec<u8>,
}

/// SG-1000 emulator
pub struct Sg1000System {
    // CPU
    pub(crate) cpu: CpuZ80<Sg1000Memory>,

    model: Model,
    /// Video standard: TMS9918A (NTSC) or TMS9929A (PAL). The CPU clock is the same.
    timing: TimingMode,
    cycles: u64,
    /// CPU cycles since the start of the frame
    frame_cycles: u32,
    /// PAUSE button of the console, or a NMI that has not been taken yet
    pause_pressed: bool,
    nmi_pending: bool,

    // Debugging
    /// Instruction tracer for debugging
    pub instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    /// Breakpoint manager for debugging
    pub breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

impl Sg1000System {
    /// Create a new SG-1000 system
    pub fn new() -> Self {
        Self::with_model(Model::Sg1000)
    }

    /// Create a given machine
    pub fn with_model(model: Model) -> Self {
        let vdp = Tms9918a::new();
        let psg = Sg1000Psg::new();
        let memory = Sg1000Memory::new(model, vdp, psg);

        Self {
            cpu: CpuZ80::new(memory),
            model,
            timing: TimingMode::Ntsc,
            cycles: 0,
            frame_cycles: 0,
            pause_pressed: false,
            nmi_pending: false,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        }
    }

    /// The emulated machine
    pub fn model(&self) -> Model {
        self.model
    }

    /// Video standard
    pub fn timing(&self) -> TimingMode {
        self.timing
    }

    /// Select the video standard: PAL machines draw 313 lines instead of 262
    pub fn set_timing(&mut self, timing: TimingMode) {
        self.timing = timing;
        self.cpu.memory.vdp.set_lines_per_frame(self.lines());
        self.frame_cycles %= self.cycles_per_frame();
    }

    fn lines(&self) -> u16 {
        match self.timing {
            TimingMode::Pal => LINES_PER_FRAME_PAL,
            _ => LINES_PER_FRAME,
        }
    }

    fn cycles_per_frame(&self) -> u32 {
        CYCLES_PER_LINE * self.lines() as u32
    }

    /// Hardware found on the cartridge, and the size of the work RAM in bytes
    pub fn memory_info(&self) -> (Option<CartridgeKind>, usize) {
        let memory = &self.cpu.memory;
        let kind = memory.cartridge.as_ref().map(|c| c.kind());
        (kind, memory.work_ram_len())
    }

    /// Set the joystick on port 0 or 1 from pressed buttons, active high:
    /// bit 0 left trigger, 1 right trigger, 4 up, 5 down, 6 left, 7 right.
    pub fn set_controller(&mut self, port: usize, state: u8) {
        let lines = [
            buttons::FIRE_LEFT,
            buttons::FIRE_RIGHT,
            0,
            0,
            buttons::UP,
            buttons::DOWN,
            buttons::LEFT,
            buttons::RIGHT,
        ];
        let pressed = (0..8)
            .filter(|bit| state & (1 << bit) != 0)
            .fold(0, |pressed, bit| pressed | lines[bit]);
        self.cpu.memory.set_controller(port, pressed);
    }

    /// Set the PAUSE button of the console, which causes a NMI
    pub fn set_pause_button(&mut self, pressed: bool) {
        self.nmi_pending |= pressed && !self.pause_pressed;
        self.pause_pressed = pressed;
    }

    /// Press or release a key of the SC-3000 keyboard, given by its USB HID usage
    /// (the SDL scancode)
    pub fn key_event(&mut self, usage: u32, pressed: bool) {
        if self.model == Model::Sc3000 {
            self.cpu.memory.keyboard.key_event(usage, pressed);
            let reset = self.cpu.memory.keyboard.reset_pressed();
            self.set_pause_button(reset);
        }
    }

    /// Release all keys, for when the window loses the focus
    pub fn release_all_keys(&mut self) {
        self.cpu.memory.keyboard.release_all();
        self.pause_pressed = false;
    }

    /// Whether the cartridge has the Terebi Oekaki graphic board, for [`Self::set_pen`]
    pub fn uses_pen(&self) -> bool {
        let cartridge = self.cpu.memory.cartridge.as_ref();
        cartridge.is_some_and(|cartridge| cartridge.kind() == CartridgeKind::GraphicBoard)
    }

    /// Put the pen of the Terebi Oekaki graphic board on a position of the
    /// 256×192 surface, or lift it with `None`
    pub fn set_pen(&mut self, pen: Option<(u8, u8)>) {
        if let Some(cartridge) = &mut self.cpu.memory.cartridge {
            cartridge.set_pen(pen);
        }
    }

    /// Account for time spent by the CPU
    fn advance(&mut self, cycles: u32) {
        self.cycles += cycles as u64;
        self.frame_cycles += cycles;
        self.cpu.memory.now = self.cycles;
        self.cpu.memory.psg.run(cycles);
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

impl System for Sg1000System {
    type Error = Sg1000Error;

    fn frame_rate_hz(&self) -> f64 {
        crate::psg::CPU_HZ / self.cycles_per_frame() as f64
    }

    fn pixel_aspect(&self, _frame: &Frame) -> f64 {
        // The CPU runs at two thirds of the speed of the pixels
        emu_core::pixel_aspect::television(crate::psg::CPU_HZ * 1.5, self.timing)
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        EmulationInfo::new(vec![
            C::processor("CPU", "Zilog Z80A", Interpreter),
            C::lle("Video", "TMS9918A"),
            C::lle("Audio", "SN76489AN"),
            match self.model {
                Model::Sg1000 => C::lle("I/O", "Joystick ports, PAUSE"),
                Model::Sc3000 => C::lle("I/O", "8255 PPI, keyboard, cassette port"),
            },
        ])
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        let cycles_per_frame = self.cycles_per_frame();

        while self.frame_cycles < cycles_per_frame {
            if !self.cpu.halted && self.breakpoint_manager.stops_at(self.cpu.pc as u32) {
                return Ok(self.cpu.memory.vdp.get_frame().clone());
            }
            let pc_before = self.cpu.pc as u32;
            let cycles = emu_core::watched_call!(self.breakpoint_manager, self.cpu.step());
            self.advance(cycles);

            // Record instruction if tracing is enabled
            if self.instruction_tracer.is_enabled() {
                if let Some(instr) = self.disassemble_instruction(pc_before) {
                    let cpu_state = self.get_cpu_state();
                    self.instruction_tracer.trace(instr, cpu_state);
                }
            }

            // Advance the VDP beam (renders lines as they complete)
            let line = (self.frame_cycles / CYCLES_PER_LINE) as u16 % self.lines();
            self.cpu.memory.vdp.set_scanline(line);

            if std::mem::take(&mut self.nmi_pending) {
                let cycles = emu_core::watched_call!(self.breakpoint_manager, self.cpu.nmi());
                self.advance(cycles);
            }
            // The VDP holds /INT low until the program reads its status
            if self.cpu.memory.vdp.interrupt_line() {
                let cycles =
                    emu_core::watched_call!(self.breakpoint_manager, self.cpu.interrupt(0xFF));
                self.advance(cycles);
            }
        }
        self.frame_cycles -= cycles_per_frame;
        self.cpu.memory.recorder.update(self.cycles);

        Ok(self.cpu.memory.vdp.get_frame().clone())
    }

    fn reset(&mut self) {
        self.cpu.reset();
        self.cpu.memory.reset();
        self.cpu.memory.vdp.reset();
        self.cpu.memory.psg.reset();
        self.cycles = 0;
        self.frame_cycles = 0;
        self.nmi_pending = false;
        log(LogCategory::Bus, LogLevel::Info, || {
            "SG-1000: System reset".to_string()
        });
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        let is_pal = self.timing == TimingMode::Pal;
        vec![MachineOption::new("pal", "PAL television (50 Hz)", is_pal)]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        match id {
            "pal" if parse(id, value)? => self.set_timing(TimingMode::Pal),
            "pal" => self.set_timing(TimingMode::Ntsc),
            _ => return Err(OptionError::unknown_option(id)),
        }
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        let extensions = |list: &[&str]| list.iter().map(|e| e.to_string()).collect();
        let mut mounts = vec![MountPointInfo {
            id: "Cartridge".to_string(),
            name: "Cartridge".to_string(),
            extensions: extensions(&["sg", "sc", "bin"]),
            required: true,
            kind: MountKind::Game,
        }];
        if self.model == Model::Sc3000 {
            mounts.push(MountPointInfo {
                id: "Tape".to_string(),
                name: "Cassette tape".to_string(),
                extensions: extensions(&["wav", "bit"]),
                required: false,
                kind: MountKind::Disk,
            });
        }
        mounts
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        match mount_point_id {
            "Cartridge" => {
                if data.is_empty() {
                    return Err(Sg1000Error::CartridgeNotLoaded);
                }
                self.cpu.memory.set_cartridge(Some(data.to_vec()));
                self.reset();
                log(LogCategory::Bus, LogLevel::Info, || {
                    let (kind, ram) = self.memory_info();
                    format!(
                        "SG-1000: Cartridge loaded ({} bytes, {:?}, {} bytes work RAM)",
                        data.len(),
                        kind,
                        ram
                    )
                });
                Ok(())
            }
            "Tape" if self.model == Model::Sc3000 => Ok(self.cpu.memory.recorder.insert(data)?),
            _ => Err(Sg1000Error::InvalidMountPoint),
        }
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        match mount_point_id {
            "Cartridge" => self.cpu.memory.set_cartridge(None),
            "Tape" => self.cpu.memory.recorder.eject(),
            _ => return Err(Sg1000Error::InvalidMountPoint),
        }
        Ok(())
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        match mount_point_id {
            "Tape" => self.cpu.memory.recorder.modified().map(Cow::Borrowed),
            _ => None,
        }
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if mount_point_id == "Tape" {
            self.cpu.memory.recorder.mark_saved();
        }
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            "Cartridge" => self.cpu.memory.cartridge.is_some(),
            "Tape" => self.cpu.memory.recorder.is_loaded(),
            _ => false,
        }
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn save_state(&self) -> Value {
        serde_json::json!({
            "system": "sg1000",
            "version": 2,
            "cycles": self.cycles,
            "frame_cycles": self.frame_cycles,
            "cpu": self.cpu.save_state(),
            "vdp": self.cpu.memory.vdp.get_state(),
            "psg": self.cpu.memory.psg.get_state(),
            "memory": self.cpu.memory.get_state(),
        })
    }

    fn load_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        // Validate system type
        if let Some(system) = state.get("system").and_then(|s| s.as_str()) {
            if system != "sg1000" {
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
            self.cpu.memory.now = cycles;
        }
        if let Some(cycles) = state.get("frame_cycles").and_then(|v| v.as_u64()) {
            self.frame_cycles = cycles as u32 % self.cycles_per_frame();
        }
        self.nmi_pending = false;

        Ok(())
    }

    fn get_total_cycles(&self) -> u64 {
        self.cycles
    }

    fn debugger(&self) -> Option<&dyn Debugger> {
        Some(self)
    }
}

impl Sg1000System {
    /// Get audio samples from the PSG
    ///
    /// This method generates the requested number of audio samples by clocking
    /// the SN76489 PSG audio chip.
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.cpu.memory.psg.generate_samples(count)
    }

    /// Get resolution for the renderer
    pub fn resolution(&self) -> (usize, usize) {
        (256, 192) // TMS9918A resolution
    }
}

impl Default for Sg1000System {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::cpu_z80::MemoryZ80;
    use emu_core::System;

    #[test]
    fn test_system_creation() {
        let system = Sg1000System::new();
        assert_eq!(system.cycles, 0);
        assert!(!system.is_mounted("Cartridge"));
    }

    #[test]
    fn test_system_reset() {
        let mut system = Sg1000System::new();

        // Execute some cycles
        let _ = system.step_frame();
        assert!(system.cycles > 0);

        // Reset
        system.reset();
        assert_eq!(system.cycles, 0);
    }

    #[test]
    fn test_audio_generation() {
        let mut system = Sg1000System::new();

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
    }

    #[test]
    fn test_audio_with_tone() {
        let mut system = Sg1000System::new();

        // Write to PSG to enable a tone
        // SG-1000 PSG is at I/O ports 0x40-0x7F (all mirrored)
        system.cpu.memory.io_write(0x7F, 0x90); // Channel 0, Volume 0 (max)
        system.cpu.memory.io_write(0x7F, 0x80 | 0x04); // Channel 0, Tone low bits
        system.cpu.memory.io_write(0x7F, 0x01); // Tone high bits

        // Generate samples
        let samples = system.get_audio_samples(1000);
        assert_eq!(samples.len(), 1000);

        // Should now have audible output
        let non_zero_count = samples.iter().filter(|&&s| s != 0).count();
        assert!(
            non_zero_count > 0,
            "Expected audio output after enabling tone"
        );
    }

    #[test]
    fn test_psg_reset() {
        let mut system = Sg1000System::new();

        // Enable a tone
        system.cpu.memory.io_write(0x7F, 0x90); // Max volume
        system.cpu.memory.io_write(0x7F, 0x84); // Tone frequency

        // Reset system
        system.reset();

        // PSG should be reset - audio should be silent again
        let samples = system.get_audio_samples(100);
        let max_sample = samples.iter().map(|&s| s.abs()).max().unwrap_or(0);
        assert!(
            max_sample <= 100,
            "Expected near-silent output after reset, got max sample: {}",
            max_sample
        );
    }

    #[test]
    fn test_resolution() {
        let system = Sg1000System::new();
        let (width, height) = system.resolution();
        assert_eq!(width, 256);
        assert_eq!(height, 192);
    }

    #[test]
    fn test_mount_cartridge() {
        let mut system = Sg1000System::new();

        // Create a dummy cartridge
        let cartridge = vec![0x00, 0xC3, 0x00, 0x00]; // JP 0x0000

        // Mount cartridge
        let result = system.mount("Cartridge", &cartridge);
        assert!(result.is_ok());
        assert!(system.is_mounted("Cartridge"));
    }

    /// Program that counts frames at $C000 with the VDP interrupt, and presses of
    /// PAUSE at $C001
    fn counter_program() -> Vec<u8> {
        let mut rom = vec![0; 0x4000];
        let mut put = |addr: usize, code: &[u8]| rom[addr..addr + code.len()].copy_from_slice(code);
        // JP $0100
        put(0x0000, &[0xC3, 0x00, 0x01]);
        // PUSH AF; IN A,($BF); LD A,($C000); INC A; LD ($C000),A; POP AF; EI; RET
        put(
            0x0038,
            &[
                0xF5, 0xDB, 0xBF, 0x3A, 0x00, 0xC0, 0x3C, 0x32, 0x00, 0xC0, 0xF1, 0xFB, 0xC9,
            ],
        );
        // PUSH AF; LD A,($C001); INC A; LD ($C001),A; POP AF; RETN
        put(
            0x0066,
            &[
                0xF5, 0x3A, 0x01, 0xC0, 0x3C, 0x32, 0x01, 0xC0, 0xF1, 0xED, 0x45,
            ],
        );
        // LD SP,$C400; LD A,$E0; OUT ($BF),A; LD A,$81; OUT ($BF),A; IM 1; EI
        put(
            0x0100,
            &[
                0x31, 0x00, 0xC4, 0x3E, 0xE0, 0xD3, 0xBF, 0x3E, 0x81, 0xD3, 0xBF, 0xED, 0x56, 0xFB,
            ],
        );
        // loop: LD HL,($C002); INC HL; LD ($C002),HL; JR loop
        put(
            0x010E,
            &[0x2A, 0x02, 0xC0, 0x23, 0x22, 0x02, 0xC0, 0x18, 0xF7],
        );
        rom
    }

    fn run(system: &mut Sg1000System, frames: usize) {
        for _ in 0..frames {
            system.step_frame().unwrap();
        }
    }

    #[test]
    fn frame_interrupt_and_timing() {
        for (timing, lines) in [(TimingMode::Ntsc, 262), (TimingMode::Pal, 313)] {
            let mut system = Sg1000System::new();
            system.set_timing(timing);
            system.mount("Cartridge", &counter_program()).unwrap();
            run(&mut system, 50);
            assert_eq!(system.cpu.memory.read(0xC000), 50);
            let cycles = 50 * 228 * lines;
            assert!(system.cycles.abs_diff(cycles) < 40, "{}", system.cycles);
        }
    }

    #[test]
    fn pause_causes_one_nmi_per_press() {
        let mut system = Sg1000System::new();
        system.mount("Cartridge", &counter_program()).unwrap();
        run(&mut system, 2);
        for presses in 1..=3 {
            system.set_pause_button(true);
            run(&mut system, 5);
            system.set_pause_button(false);
            run(&mut system, 2);
            assert_eq!(system.cpu.memory.read(0xC001), presses);
        }

        // The key next to the keyboard of the SC-3000 does the same
        let mut system = Sg1000System::with_model(Model::Sc3000);
        system.mount("Cartridge", &counter_program()).unwrap();
        run(&mut system, 2);
        system.key_event(72, true);
        run(&mut system, 2);
        assert_eq!(system.cpu.memory.read(0xC001), 1);
    }

    #[test]
    fn controller_bits_reach_the_ports() {
        let mut system = Sg1000System::new();
        system.set_controller(0, 0x01 | 0x40); // left trigger, left
        system.set_controller(1, 0x02 | 0x10); // right trigger, up
        assert_eq!(system.cpu.memory.io_read(0xDC), !(0x10 | 0x04 | 0x40));
        assert_eq!(system.cpu.memory.io_read(0xDD), !0x08);
    }

    #[test]
    fn save_state_continues_identically() {
        use emu_core::state_check::{check_reset, check_save_state};
        for model in [Model::Sg1000, Model::Sc3000] {
            for rom in [
                counter_program(),
                include_bytes!("../../../../test_roms/sg1000/test.sg").to_vec(),
            ] {
                let machine = |frames| {
                    let mut system = Sg1000System::with_model(model);
                    system.mount("Cartridge", &rom).unwrap();
                    for data in [0x84, 0x1A, 0x92, 0xE5, 0xF4] {
                        system.cpu.memory.psg.write(data);
                    }
                    run(&mut system, frames);
                    system
                };
                check_save_state(&mut machine(7), &mut machine(3), 20, |system, frame| {
                    system.set_controller(0, frame as u8 & 0x41);
                    system.get_audio_samples(735)
                })
                .unwrap();
                let new = || {
                    let mut system = Sg1000System::with_model(model);
                    system.mount("Cartridge", &rom).unwrap();
                    system
                };
                check_reset(new, 7, 20, |system, _| system.get_audio_samples(735)).unwrap();
            }
        }
    }

    #[test]
    fn only_the_computer_has_a_tape_port() {
        let blank = emu_core::cassette::Cassette::default().to_wav();
        assert!(Sg1000System::new().mount("Tape", &blank).is_err());
        let mut computer = Sg1000System::with_model(Model::Sc3000);
        assert!(computer.mount("Tape", &blank).is_ok());
        let ids = |model| {
            let system = Sg1000System::with_model(model);
            let mounts = system.mount_points();
            mounts.into_iter().map(|m| m.id).collect::<Vec<_>>()
        };
        assert_eq!(ids(Model::Sg1000), ["Cartridge"]);
        assert_eq!(ids(Model::Sc3000), ["Cartridge", "Tape"]);
    }
}
