//! N64 (Nintendo 64) emulation implementation.
//!
//! - **CPU**: NEC VR4300 at 93.75 MHz (`emu_core::cpu_vr4300`), with TLB,
//!   caches and a recompiler for hot code
//! - **RSP**: runs the game's microcode on an emulated scalar and vector unit,
//!   with a recompiler
//! - **RDP**: pixel-accurate software rasterizer, on worker threads
//! - **VI/AI/PI/SI/MI/RI**: video and audio output, cartridge and controller
//!   DMA, interrupts and RDRAM configuration
//! - **PIF**: controllers, Controller Paks and cartridge EEPROM. Its boot ROM
//!   is replaced by the state it leaves behind
//! - **Cartridge**: ROM, SRAM, FlashRAM and the IS-Viewer debug console
//! - **Memory**: 8 MiB RDRAM (with the Expansion Pak)

#![allow(clippy::upper_case_acronyms)]

mod accessory;
mod ai;
mod bus;
mod cartridge;
mod cpu;
mod debugger;
mod dpc;
mod flashram;
mod isviewer;
mod memory;
mod mi;
mod pi;
mod pif;
#[cfg(test)]
mod random;
mod rdp;
mod rdram;
mod rsp;
mod sharpness;
#[cfg(test)]
mod smoke_tests;
mod sram;
mod vi;

use bus::{BusState, N64Bus};
use cpu::N64Cpu;
use emu_core::apu::TimingMode;
use emu_core::cpu_vr4300::Vr4300State;
use emu_core::debug::Debugger;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::{types::Frame, MountKind, MountPointInfo, System};
use serde::Deserialize;
use serde_json::Value;
use sharpness::Sharpness;
use std::borrow::Cow;
use thiserror::Error;

#[derive(Error, Debug)]
pub enum N64Error {
    #[error("Invalid ROM format: {0}")]
    InvalidRom(String),
    #[error("No cartridge mounted")]
    NoCartridge,
    #[error("Invalid mount point: {0}")]
    InvalidMountPoint(String),
    #[error("Invalid media: {0}")]
    InvalidMedia(String),
}

/// Debug information for N64 system
///
/// Provides runtime information about the loaded ROM and system state
/// for display in debug overlays.
#[derive(Debug, Clone)]
pub struct DebugInfo {
    /// ROM name from cartridge header (20 bytes)
    pub rom_name: String,
    /// ROM size in megabytes
    pub rom_size_mb: f32,
    /// Current PC (program counter)
    pub pc: u64,
    /// RSP state ("running" / "halted")
    pub rsp_state: String,
    /// Number of vertices in RSP vertex buffer
    pub rsp_pc: u32,
    /// RDP status flags
    pub rdp_status: u32,
    /// Frame buffer resolution
    pub framebuffer_resolution: String,
    /// CPU cycle count
    pub cpu_cycles: u64,
    /// Current frame cycles
    pub frame_cycles: u32,
}

/// How far the CPU has come in a field that a breakpoint has stopped
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct FieldProgress {
    scanline: u32,
    scanlines: u32,
    cycles_per_scanline: u32,
    cycles: u32,
}

/// N64 system implementation
pub struct N64System {
    cpu: N64Cpu,
    frame_cycles: u32,
    current_cycles: u32,
    /// Only while a breakpoint has stopped the machine inside a field
    stopped_field: Option<FieldProgress>,
    /// Instruction tracer for debugging
    instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    /// Breakpoint manager for debugging
    breakpoint_manager: emu_core::breakpoints::BreakpointManager,
    /// Frontend labels of the Controller Pak images in the controllers (e.g.
    /// the game they were loaded for), so the frontend can tell when to attach
    /// one.
    controller_pak_tags: [Option<String>; 4],
    /// The frontend mounted a file for the cartridge's save storage.
    has_save_file: bool,
    /// Fast-forward idle loops (`HEMU_N64_IDLE_SKIP=0` turns it off, to
    /// check that skipping changes nothing).
    idle_skip: bool,
    sharpness: Sharpness,
    /// The graphics card, if it is not the one for all emulated cards
    gpu: Option<std::sync::Arc<emu_gpu::Gpu>>,
}

// Re-export controller types for convenience
pub use accessory::{Accessory, AccessoryKind, ControllerPak, CONTROLLER_PAK_SIZE};
pub use pif::{ControllerButtons, ControllerState};
// Re-export save type for use by the frontend
pub use cartridge::{is_n64_rom, SaveType};

impl Default for N64System {
    fn default() -> Self {
        Self::new()
    }
}

impl N64System {
    /// Create a new N64 system.
    pub fn new() -> Self {
        Self {
            cpu: N64Cpu::new(N64Bus::new()),
            // The N64 CPU runs at 93.75MHz with 60fps NTSC = 1,562,500 cycles/frame
            frame_cycles: 1_562_500,
            current_cycles: 0,
            stopped_field: None,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
            controller_pak_tags: Default::default(),
            has_save_file: false,
            idle_skip: std::env::var("HEMU_N64_IDLE_SKIP").map_or(true, |v| v.trim() != "0"),
            sharpness: Sharpness::Original,
            gpu: None,
        }
    }

    /// Label of the Controller Pak image that the frontend attached to a
    /// controller (0-3), if any.
    pub fn controller_pak_tag(&self, channel: usize) -> Option<&str> {
        self.controller_pak_tags[channel].as_deref()
    }

    /// Set the label of the Controller Pak image in a controller (0-3).
    pub fn set_controller_pak_tag(&mut self, channel: usize, tag: Option<String>) {
        self.controller_pak_tags[channel] = tag;
    }

    /// Alias of [`N64System::new`] kept for tests and tools.
    pub fn new_for_test() -> Self {
        Self::new()
    }

    /// Update controller 1 state
    pub fn set_controller1(&mut self, state: ControllerState) {
        self.cpu.bus_mut().set_controller1(state);
    }

    /// Update controller 2 state
    pub fn set_controller2(&mut self, state: ControllerState) {
        self.cpu.bus_mut().set_controller2(state);
    }

    /// Update controller 3 state
    pub fn set_controller3(&mut self, state: ControllerState) {
        self.cpu.bus_mut().set_controller3(state);
    }

    /// Update controller 4 state
    pub fn set_controller4(&mut self, state: ControllerState) {
        self.cpu.bus_mut().set_controller4(state);
    }

    /// Whether the picture may have the noise of the VI, which is another one in
    /// each field. It is on from the start, as on the console.
    pub fn set_noise(&mut self, on: bool) {
        self.cpu.bus_mut().vi_mut().noise = on;
    }

    /// Plug a controller into (or remove it from) port `port` (0-3).
    /// Only port 1 has a controller by default; empty ports do not answer
    /// joybus commands, so games see how many players are connected.
    pub fn set_controller_connected(&mut self, port: usize, connected: bool) {
        self.cpu.bus_mut().set_controller_connected(port, connected);
    }

    /// Get audio samples from the AI (Audio Interface)
    /// Returns stereo 16-bit PCM samples at the configured sample rate
    ///
    /// # Arguments
    /// * `count` - Number of stereo samples to retrieve
    ///
    /// # Notes
    /// - N64 audio is generated by the game and transferred to AI via DMA
    /// - Sample rate is configured via AI_DACRATE register (typically 44.1kHz)
    /// - Returns silence if buffer is empty
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.cpu.bus_mut().ai_mut().get_audio_samples(count)
    }

    /// Get the name of the current renderer backend
    pub fn renderer_name(&self) -> &str {
        self.cpu.bus().rdp().renderer_name()
    }

    /// Get debug information for the GUI overlay
    pub fn get_debug_info(&self) -> DebugInfo {
        let bus = self.cpu.bus();

        // Get ROM name from cartridge header (if available)
        let rom_name = if let Some(cart) = bus.cartridge() {
            // N64 ROM header has game name at offset 0x20 (32 bytes into ROM)
            let name_bytes = cart.read_range(0x20, 20);
            String::from_utf8_lossy(&name_bytes)
                .trim_end_matches('\0')
                .trim()
                .to_string()
        } else {
            "No ROM".to_string()
        };

        // Get ROM size
        let rom_size_mb = if let Some(cart) = bus.cartridge() {
            cart.size() as f32 / (1024.0 * 1024.0)
        } else {
            0.0
        };

        let rsp_state = if bus.rsp().is_halted() {
            "halted".to_string()
        } else {
            "running".to_string()
        };
        let rsp_pc = bus.rsp().pc();

        // Get RDP status
        let rdp_status = bus.rdp().read_register(0x0C); // DPC_STATUS register

        // Colour image (render target) width as set by SET_COLOR_IMAGE
        let framebuffer_resolution = format!("{} px wide", bus.rdp().color_image_width_val());

        DebugInfo {
            rom_name,
            rom_size_mb,
            pc: self.cpu.cpu.pc,
            rsp_state,
            rsp_pc,
            rdp_status,
            framebuffer_resolution,
            cpu_cycles: self.cpu.cpu.cycles,
            frame_cycles: self.current_cycles,
        }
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

    /// Get Video Interface inspector data for the inspector tab.
    /// Raw RDRAM contents (big-endian bytes), for debugging tools.
    pub fn rdram(&self) -> &[u8] {
        self.cpu.bus().rdram()
    }

    pub fn get_vi_inspector_data(&self) -> crate::vi::ViInspectorData {
        self.cpu.bus().vi().inspector_data()
    }

    /// Get RDP inspector data for the inspector tab.
    pub fn get_rdp_inspector_data(&self) -> crate::rdp::RdpInspectorData {
        let bus = self.cpu.bus();
        let rdp = bus.rdp();
        let rsp = bus.rsp();
        crate::rdp::RdpInspectorData {
            status: rdp.read_register(0x0C),
            color_image_addr: rdp.color_image_address(),
            color_image_width: rdp.color_image_width_val(),
            color_image_size: rdp.get_color_image_size(),
            zbuffer_enabled: rdp.is_zbuffer_enabled(),
            renderer_name: rdp.renderer_name(),
            rsp_halted: rsp.is_halted(),
            rsp_pc: rsp.pc(),
            dpc_start: rdp.read_register(0x00),
            dpc_end: rdp.read_register(0x04),
        }
    }

    /// Take text printed by the ROM to the IS-Viewer 64 debug console.
    pub fn take_debug_output(&mut self) -> String {
        self.cpu.bus_mut().take_isviewer_output()
    }

    /// Number of RDP rasterizer threads (0: the RDP runs on the emulation
    /// thread). The default comes from `HEMU_N64_RDP_THREADS` or the host's
    /// core count. Rendering is bit-identical for every setting.
    pub fn rdp_threads(&self) -> usize {
        self.cpu.bus().rdp().threads()
    }

    /// Time for collecting the draws, for the card and for the picture since the start
    pub fn sharp_times(&self) -> [std::time::Duration; 3] {
        (self.cpu.bus().rdp().sharp.as_ref()).map_or_else(Default::default, |sharp| sharp.times)
    }

    /// Set the number of RDP rasterizer threads (see [`Self::rdp_threads`]).
    pub fn set_rdp_threads(&mut self, threads: usize) {
        self.cpu.bus_mut().rdp_mut().set_threads(threads);
    }

    /// Get the current frame_cycles setting
    pub fn get_frame_cycles(&self) -> u32 {
        self.frame_cycles
    }

    /// Set the frame_cycles for performance tuning
    ///
    /// # Arguments
    /// * `cycles` - Number of CPU cycles to execute per frame (recommended: 50,000 - 200,000)
    ///
    /// # Notes
    /// - Lower values: Better performance, less accurate timing
    /// - Higher values: Worse performance, more accurate timing
    /// - Hardware accurate: 1,562,500 cycles/frame (93.75MHz / 60Hz)
    /// - Default: 50,000 cycles/frame for good performance
    pub fn set_frame_cycles(&mut self, cycles: u32) {
        self.frame_cycles = cycles;
        log(LogCategory::CPU, LogLevel::Info, || {
            format!(
                "N64: Frame cycles set to {} (~{:.2} MHz effective at 60fps)",
                cycles,
                (cycles as f64 * 60.0) / 1_000_000.0
            )
        });
    }

    /// Whether the game's cartridge has storage for saves, or may have
    /// ([`SAVE_RAM`]).
    pub fn can_save(&self) -> bool {
        self.cpu.bus().can_save()
    }

    /// The Rumble Pak in a controller (0-3) shakes it.
    pub fn is_rumbling(&self, channel: usize) -> bool {
        self.cpu.bus().pif().is_rumbling(channel)
    }

    /// Export controller pak (mempak) data for the given controller slot (0-based).
    ///
    /// Returns `None` when no pak is currently inserted in that slot.
    pub fn get_mempak_data(&self, channel: usize) -> Option<Vec<u8>> {
        self.cpu.bus().get_mempak_data(channel)
    }

    /// Import previously persisted controller pak data for a controller slot.
    pub fn set_mempak_data(&mut self, channel: usize, data: Vec<u8>) -> Result<(), String> {
        self.cpu.bus_mut().set_mempak_data(channel, data)
    }

    /// Enable or disable the controller pak in a given controller slot.
    ///
    /// Slot 0 (controller 1) is enabled by default.
    pub fn set_mempak_enabled(&mut self, channel: usize, enabled: bool) {
        self.cpu.bus_mut().set_mempak_enabled(channel, enabled);
    }
}

/// Mount point ids of the Controller Paks in the accessory slots of the four
/// controllers. The pak image (32 KB `.mpk`) is writable media: the frontend
/// persists it through [`System::modified_media`].
pub const CONTROLLER_PAK_MOUNTS: [&str; 4] = [
    "ControllerPak1",
    "ControllerPak2",
    "ControllerPak3",
    "ControllerPak4",
];

/// Machine options for what is plugged into the controllers
const ACCESSORY_OPTIONS: [(&str, &str); 4] = [
    ("accessory1", "Accessory of controller 1"),
    ("accessory2", "Accessory of controller 2"),
    ("accessory3", "Accessory of controller 3"),
    ("accessory4", "Accessory of controller 4"),
];

/// Machine option for what the VI does to the picture on its way out
const FILTERS_OPTION: &str = "picture_filters";
/// Machine option for the resolution of the picture
const RESOLUTION_OPTION: &str = "resolution";

/// The controller (0-3) with the Controller Pak of a mount point
fn controller_pak_channel(mount_point_id: &str) -> Option<usize> {
    CONTROLLER_PAK_MOUNTS
        .iter()
        .position(|id| *id == mount_point_id)
}

/// Mount point id of the save storage in the cartridge: SRAM, EEPROM or
/// FlashRAM, as the bare contents of the chip. Writable media like the
/// Controller Pak.
pub const SAVE_RAM: &str = "SaveRam";

/// Version of the save state format.
const SAVE_STATE_VERSION: u64 = 2;

impl System for N64System {
    type Error = N64Error;

    fn frame_rate_hz(&self) -> f64 {
        if self.cpu.bus().vi().is_pal() {
            50.0
        } else {
            60.0
        }
    }

    fn pixel_aspect(&self, frame: &Frame) -> f64 {
        // Pictures of the graphics card are larger in both directions.
        if frame.height * 640 <= 480 * frame.width {
            return 1.0;
        }
        // A PAL picture, with the lines of both fields
        let pixel_hz = ai::VIDEO_CLOCK_PAL as f64 / 4.0;
        emu_core::pixel_aspect::television(pixel_hz, TimingMode::Pal) * 2.0
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        let rsp = if self.cpu.bus().rsp().jit_active() {
            C::processor("RSP", "Reality Signal Processor", Jit)
                .with_note("hot blocks recompiled with Cranelift, microcode runs as on hardware")
        } else {
            C::processor("RSP", "Reality Signal Processor", Interpreter)
                .with_note("microcode runs as on hardware")
        };
        let (note, problem) = self.sharpness_info();
        let components = vec![
            if self.cpu.cpu.blocks.jit_active() {
                C::processor("CPU", "NEC VR4300", Jit)
                    .with_note("hot blocks recompiled with Cranelift")
            } else {
                C::processor("CPU", "NEC VR4300", Interpreter)
            },
            rsp,
            C::lle("Video", "RDP").with_note(note),
            C::lle("Video out", "VI"),
            C::lle("Audio", "AI"),
            C::hle("Boot", "PIF ROM (IPL1/IPL2)")
                .with_note("built-in: emulator sets up the boot state, the cartridge's IPL3 runs as on hardware"),
        ];
        EmulationInfo::new(components).with_problem(problem)
    }

    fn reset(&mut self) {
        self.cpu.bus_mut().power_on();
        self.cpu.reset();
        self.current_cycles = 0;
        self.stopped_field = None;
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        // Log every 60th frame (once per second at 60fps)
        static mut FRAME_COUNTER: u32 = 0;
        unsafe {
            FRAME_COUNTER += 1;
            if FRAME_COUNTER.is_multiple_of(60) {
                let counter = FRAME_COUNTER; // Copy to avoid shared reference
                log(LogCategory::PPU, LogLevel::Info, || {
                    format!("N64: Frame {} complete", counter)
                });
            }
        }

        self.choose_gpu();

        // Go on after a breakpoint, or start a new field. Lines per field come
        // from VI_V_SYNC (263 for NTSC, 313 for PAL).
        let stopped_field = self.stopped_field.take();
        let scanlines_per_frame = match stopped_field {
            Some(field) => field.scanlines,
            None => self.cpu.bus().vi().lines_per_field(),
        };
        // `frame_cycles` holds a sixtieth of a second, unless it is set lower
        // to give the CPU less to do.
        let field_cycles = f64::from(self.frame_cycles) * 60.0 / self.frame_rate_hz();
        let (first_scanline, cycles_per_scanline) = match stopped_field {
            Some(field) => (field.scanline, field.cycles_per_scanline),
            None => (0, field_cycles as u32 / scanlines_per_frame),
        };
        self.current_cycles = stopped_field.map_or(0, |field| field.cycles);
        let has_breakpoints = self.breakpoint_manager.is_armed();

        // Execute CPU cycles for one frame, updating VI scanline
        for scanline in first_scanline..scanlines_per_frame {
            let target_cycles = (scanline + 1) * cycles_per_scanline;

            // Execute CPU until we reach the cycles for this scanline
            while self.current_cycles < target_cycles {
                let pc_before = self.cpu.cpu.pc as u32;
                if has_breakpoints && self.breakpoint_manager.stops_at(pc_before) {
                    self.stopped_field = Some(FieldProgress {
                        scanline,
                        scanlines: scanlines_per_frame,
                        cycles_per_scanline,
                        cycles: self.current_cycles,
                    });
                    return Ok(self.cpu.bus_mut().finish_field(scanline));
                }
                let tracing = self.instruction_tracer.is_enabled();
                // A block of instructions stops at the instruction that
                // reaches the next RCP catch-up or the end of the scanline,
                // so everything below happens at the same instruction as
                // with single steps.
                let budget =
                    (target_cycles - self.current_cycles).min(self.cpu.bus().cycles_until_sync());
                // The MI line reaches IP2 only after the next instruction
                // (see below); a block may start only once it has.
                let ip2_stale = (self.cpu.bus().mi().get_pending_interrupts() != 0)
                    != (self.cpu.cpu.cop0.cause & (1 << 10) != 0);
                let block = if tracing || has_breakpoints || ip2_stale {
                    None
                } else {
                    self.cpu.cpu.run_block(budget)
                };
                let cycles = match block {
                    Some(cycles) => {
                        self.cpu.bus_mut().sync_if_due();
                        cycles
                    }
                    None => {
                        let cycles = self.cpu.step();
                        // The RSP, RDP, PI, SI and AI catch up when one of
                        // them is due (see N64Bus::add_cycles).
                        self.cpu.bus_mut().add_cycles(cycles);
                        cycles
                    }
                };
                self.current_cycles += cycles;

                // Propagate MI interrupts to CPU IP2 after every step.
                // Bus operations (RSP task, RDP display list) can set MI interrupts
                // during a CPU write, so we must update IP2 promptly.
                let pending = self.cpu.bus().mi().get_pending_interrupts();
                self.cpu.cpu.set_interrupt_line(2, pending != 0);

                // Record instruction in tracer if enabled
                if tracing {
                    if let Some(instruction) = self.disassemble_instruction(pc_before) {
                        let cpu_state = self.get_cpu_state();
                        self.instruction_tracer.trace(instruction, cpu_state);
                    }
                } else if self.idle_skip && !has_breakpoints && self.cpu.cpu.in_idle_loop() {
                    // libultra idle loop (`b .`): fast-forward it from one
                    // RCP catch-up to the next, until an interrupt is due or
                    // the scanline ends.
                    while self.current_cycles < target_cycles
                        && !self.cpu.cpu.cop0.interrupt_ready()
                    {
                        // Whole iterations: a catch-up in the middle of one
                        // is for the code above.
                        let left = target_cycles - self.current_cycles;
                        let left = left.min(self.cpu.bus().cycles_until_sync());
                        let timer = self.cpu.cpu.cycles_until_timer();
                        let chunk = u64::from(left).min(timer) as u32 & !1;
                        if chunk == 0 {
                            break;
                        }
                        self.cpu.cpu.skip_idle(chunk as u64);
                        self.current_cycles += chunk;
                        self.cpu.bus_mut().add_cycles(chunk);
                        let pending = self.cpu.bus().mi().get_pending_interrupts();
                        self.cpu.cpu.set_interrupt_line(2, pending != 0);
                    }
                }
            }

            // Update VI scanline and check for interrupt
            let bus = self.cpu.bus_mut();
            if bus.vi_mut().update_scanline(scanline) {
                // VI interrupt triggered - set interrupt in MI (only if not already set)
                let mi_status = bus.mi().get_interrupt_status();
                if (mi_status & crate::mi::MI_INTR_VI) == 0 {
                    bus.mi_mut().set_interrupt(crate::mi::MI_INTR_VI);

                    log(LogCategory::Interrupts, LogLevel::Info, || {
                        format!("N64: VI interrupt triggered at scanline {}", scanline)
                    });
                }
            }
            bus.scan_out_line(scanline);
        }

        self.cpu.bus_mut().sync();
        let frame = self.cpu.bus_mut().finish_field(scanlines_per_frame);
        Ok(frame)
    }

    fn save_state(&self) -> Value {
        let state = || -> Result<Value, serde_json::Error> {
            Ok(serde_json::json!({
                "system": "n64",
                "version": SAVE_STATE_VERSION,
                "cpu": serde_json::to_value(self.cpu.cpu.save_state())?,
                "bus": serde_json::to_value(self.cpu.bus().save_state())?,
                "stopped_field": self.stopped_field,
            }))
        };
        state().unwrap_or(Value::Null)
    }

    fn load_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        use serde::de::Error;
        if state.get("system").and_then(Value::as_str) != Some("n64") {
            return Err(serde_json::Error::custom("not an N64 save state"));
        }
        let version = state.get("version").and_then(Value::as_u64).unwrap_or(0);
        if version != SAVE_STATE_VERSION {
            return Err(serde_json::Error::custom(format!(
                "unsupported N64 save state version {version} (expected {SAVE_STATE_VERSION})"
            )));
        }
        // Decode everything before touching the running machine, so a bad
        // state leaves it unchanged.
        let cpu = Vr4300State::deserialize(&state["cpu"])?;
        let bus = BusState::deserialize(&state["bus"])?;
        // States of older versions lack it
        let stopped_field = Option::deserialize(&state["stopped_field"])?;
        self.cpu
            .bus()
            .check_state(&bus)
            .map_err(serde_json::Error::custom)?;

        self.stopped_field = stopped_field;
        self.cpu.cpu.load_state(cpu);
        self.cpu.bus_mut().load_state(bus);
        Ok(())
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger> {
        Some(self)
    }

    fn get_total_cycles(&self) -> u64 {
        self.cpu.cpu.cycles
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        let pif = self.cpu.bus().pif();
        let slots = ACCESSORY_OPTIONS.iter().enumerate();
        let accessories = slots.map(|(channel, (id, label))| {
            MachineOption::new(id, label, pif.accessory(channel)).per_game()
        });
        let filters = self.cpu.bus().vi().filters;
        let filters = MachineOption::new(FILTERS_OPTION, "Picture filters", filters);
        let resolution = MachineOption::new(RESOLUTION_OPTION, "Resolution", self.sharpness);
        let resolution = resolution.unused(self.sharpness_unused());
        accessories.chain([filters, resolution]).collect()
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        if id == FILTERS_OPTION {
            self.cpu.bus_mut().vi_mut().filters = parse(id, value)?;
            return Ok(());
        }
        if id == RESOLUTION_OPTION {
            self.sharpness = parse(id, value)?;
            return Ok(());
        }
        let channel = ACCESSORY_OPTIONS
            .iter()
            .position(|(option, _)| *option == id);
        let channel = channel.ok_or_else(|| OptionError::unknown_option(id))?;
        let accessory = parse(id, value)?;
        self.cpu
            .bus_mut()
            .pif_mut()
            .set_accessory(channel, accessory);
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        let mut mounts = vec![
            MountPointInfo {
                id: "Cartridge".to_string(),
                name: "Cartridge Slot".to_string(),
                extensions: vec!["z64".to_string(), "n64".to_string(), "v64".to_string()],
                required: true,
                kind: MountKind::Game,
            },
            MountPointInfo {
                id: SAVE_RAM.to_string(),
                name: "Cartridge Save".to_string(),
                extensions: ["srm", "sav", "eep", "sra", "fla"]
                    .map(str::to_string)
                    .to_vec(),
                required: false,
                kind: MountKind::Save,
            },
        ];
        for (id, controller) in CONTROLLER_PAK_MOUNTS.iter().zip(1..) {
            mounts.push(MountPointInfo {
                id: id.to_string(),
                name: format!("Controller Pak (Controller {controller})"),
                extensions: vec!["mpk".to_string()],
                required: false,
                kind: MountKind::Save,
            });
        }
        mounts
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        if let Some(channel) = controller_pak_channel(mount_point_id) {
            return self
                .set_mempak_data(channel, data.to_vec())
                .map_err(N64Error::InvalidMedia);
        }
        if mount_point_id == SAVE_RAM {
            // No data keeps the storage as it is.
            if !data.is_empty() {
                self.cpu
                    .bus_mut()
                    .set_save_data(data.to_vec())
                    .map_err(N64Error::InvalidMedia)?;
            }
            self.has_save_file = true;
            return Ok(());
        }
        if mount_point_id != "Cartridge" {
            return Err(N64Error::InvalidMountPoint(mount_point_id.to_string()));
        }

        self.cpu.bus_mut().load_cartridge(data)?;
        self.has_save_file = false;
        self.reset();
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        if let Some(channel) = controller_pak_channel(mount_point_id) {
            self.set_mempak_enabled(channel, false);
            return Ok(());
        }
        if mount_point_id == SAVE_RAM {
            self.has_save_file = false;
            return Ok(());
        }
        if mount_point_id != "Cartridge" {
            return Err(N64Error::InvalidMountPoint(mount_point_id.to_string()));
        }

        self.cpu.bus_mut().unload_cartridge();
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            "Cartridge" => self.cpu.bus().has_cartridge(),
            SAVE_RAM => self.has_save_file,
            _ => controller_pak_channel(mount_point_id)
                .is_some_and(|channel| self.cpu.bus().pif().controller_pak(channel).is_some()),
        }
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        self.can_save().then_some(SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        if mount_point_id == SAVE_RAM {
            let bus = self.cpu.bus();
            return bus
                .save_data()
                .filter(|_| bus.save_data_dirty())
                .map(Cow::Borrowed);
        }
        self.cpu
            .bus()
            .pif()
            .controller_pak(controller_pak_channel(mount_point_id)?)
            .filter(|p| p.is_dirty())
            .map(|p| Cow::Borrowed(p.image()))
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if let Some(channel) = controller_pak_channel(mount_point_id) {
            if let Some(p) = self.cpu.bus_mut().pif_mut().controller_pak_mut(channel) {
                p.mark_saved();
            }
        } else if mount_point_id == SAVE_RAM {
            self.cpu.bus_mut().mark_save_data_saved();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // N64 tests use the software renderer (no OpenGL required) so they run in CI.

    #[test]
    fn test_system_creation() {
        let sys = N64System::new_for_test();
        assert!(!sys.is_mounted("Cartridge"));
    }

    #[test]
    fn test_mount_points() {
        let sys = N64System::new_for_test();
        let mounts = sys.mount_points();
        assert_eq!(mounts.len(), 6);
        assert_eq!(mounts[0].id, "Cartridge");
        assert_eq!(mounts[1].id, SAVE_RAM);
        assert_eq!(mounts[2].id, CONTROLLER_PAK_MOUNTS[0]);
        assert_eq!(mounts[5].name, "Controller Pak (Controller 4)");
        assert_eq!(mounts[0].extensions.len(), 3);
    }

    #[test]
    fn test_controller_pak_mount_and_persist() {
        let mut sys = N64System::new_for_test();
        for (channel, id) in CONTROLLER_PAK_MOUNTS.into_iter().enumerate() {
            assert!(sys.is_mounted(id));
            assert!(sys.modified_media(id).is_none());

            let image = vec![0x5A + channel as u8; CONTROLLER_PAK_SIZE];
            sys.mount(id, &image).unwrap();
            assert_eq!(sys.get_mempak_data(channel).unwrap(), image);
            assert!(sys.mount(id, &[0u8; 100]).is_err());
        }
        // Each controller has a pak of its own
        assert_eq!(sys.get_mempak_data(0).unwrap()[0], 0x5A);

        // A pak is modified until the frontend has saved it
        let [_, pak2, pak3, _] = CONTROLLER_PAK_MOUNTS;
        let pif = sys.cpu.bus_mut().pif_mut();
        pif.controller_pak_mut(1).unwrap().mark_changed();
        assert!(sys.modified_media(pak2).is_some());
        assert!(sys.modified_media(pak3).is_none());
        sys.mark_media_saved(pak2);
        assert!(sys.modified_media(pak2).is_none());

        sys.unmount(pak3).unwrap();
        assert!(!sys.is_mounted(pak3) && sys.is_mounted(pak2));
        assert!(sys.modified_media(pak3).is_none());
        assert!(!sys.is_mounted("ControllerPak5"));
    }

    #[test]
    fn old_states_leave_the_paks_plugged_in() {
        let mut old = N64System::new_for_test();
        let [_, pak2, _, _] = CONTROLLER_PAK_MOUNTS;
        old.unmount(pak2).unwrap();
        let state = old.save_state();
        let mut sys = N64System::new_for_test();
        let image = vec![0x5A; CONTROLLER_PAK_SIZE];
        sys.mount(pak2, &image).unwrap();
        sys.load_state(&state).unwrap();
        assert_eq!(sys.get_mempak_data(1).unwrap(), image);
    }

    #[test]
    fn test_reset() {
        let mut sys = N64System::new_for_test();
        sys.reset();
        // Should not panic
    }

    /// A ROM whose boot code runs `program` from SP DMEM.
    fn rom(program: &[u32]) -> Vec<u8> {
        let mut rom = vec![0u8; 0x1000];
        rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        for (i, w) in program.iter().enumerate() {
            rom[0x40 + 4 * i..][..4].copy_from_slice(&w.to_be_bytes());
        }
        rom
    }

    /// Copies itself to RDRAM, then keeps counting there from cached code
    /// and writes the count to memory, SRAM and the FPU.
    const COUNTER: [u32; 20] = [
        0x3C08_A400, // lui   t0, 0xA400
        0x3C09_A000, // lui   t1, 0xA000
        0x240A_0020, // addiu t2, zero, 32
        0x8D0B_0060, // copy: lw t3, 0x60(t0)
        0xAD2B_1000, // sw    t3, 0x1000(t1)
        0x2508_0004, // addiu t0, t0, 4
        0x254A_FFFF, // addiu t2, t2, -1
        0x1540_FFFB, // bne   t2, zero, copy
        0x2529_0004, // addiu t1, t1, 4  (from here on also run in RDRAM)
        0x3C09_8000, // lui   t1, 0x8000
        0x3529_1010, // ori   t1, t1, 0x1010
        0x0120_0008, // jr    t1
        0x3C0C_A800, // lui   t4, 0xA800
        0x3C0D_A000, // lui   t5, 0xA000
        0x254A_0001, // loop: addiu t2, t2, 1
        0xADAA_2000, // sw    t2, 0x2000(t5)
        0x448A_0000, // mtc1  t2, f0
        0xAD8A_0000, // sw    t2, 0(t4)
        0x1000_FFFB, // b     loop
        0x4680_0020, // cvt.s.w f0, f0
    ];

    /// A machine with `rom` in it and RDRAM set up as after a normal boot.
    fn booted(rom: &[u8]) -> N64System {
        let mut sys = N64System::new_for_test();
        sys.mount("Cartridge", rom).unwrap();
        sys.cpu.bus_mut().configure_rdram();
        sys
    }

    #[test]
    fn loaded_state_continues_the_same_way() {
        let rom = rom(&COUNTER);
        let mut sys = booted(&rom);
        for _ in 0..3 {
            sys.step_frame().unwrap();
        }
        let count =
            |sys: &N64System| u32::from_be_bytes(sys.rdram()[0x2000..0x2004].try_into().unwrap());
        // Through text, as the frontend stores it
        let text = sys.save_state().to_string();
        let state: Value = serde_json::from_str(&text).unwrap();

        // A machine in the middle of something else
        let mut other = N64System::new_for_test();
        other.mount("Cartridge", &rom).unwrap();
        other.step_frame().unwrap();
        other.load_state(&state).unwrap();
        let before = count(&other);
        for _ in 0..3 {
            sys.step_frame().unwrap();
            other.step_frame().unwrap();
        }
        assert!(count(&other) > before.max(1000));
        assert!(sys.save_state() == other.save_state());
        assert_eq!(other.modified_media(SAVE_RAM).unwrap().len(), 0x8000);
    }

    #[test]
    fn reset_is_like_power_on_with_the_same_save() {
        use emu_core::state_check::compare;

        let rom = rom(&COUNTER);
        let mut reset = booted(&rom);
        for _ in 0..3 {
            reset.step_frame().unwrap();
        }
        reset.reset();
        let save = reset.modified_media(SAVE_RAM).unwrap().to_vec();
        assert_ne!(save[..4], [0xFF; 4]);
        reset.mark_media_saved(SAVE_RAM);

        let mut fresh = N64System::new_for_test();
        fresh.mount("Cartridge", &rom).unwrap();
        fresh.mount(SAVE_RAM, &save).unwrap();
        compare("after reset", &fresh.save_state(), &reset.save_state()).unwrap();

        for sys in [&mut fresh, &mut reset] {
            sys.cpu.bus_mut().configure_rdram();
            sys.step_frame().unwrap();
            sys.step_frame().unwrap();
        }
        compare("later", &fresh.save_state(), &reset.save_state()).unwrap();
    }

    /// A European cartridge gets a European console: the boot code hands the
    /// game that TV type, and the video timing the game then sets up gives 50
    /// fields per second and a higher picture.
    #[test]
    fn the_cartridge_decides_the_region() {
        for (region, tv_type, v_sync, rate, height) in
            [(b'E', 1, 525, 60.0, 480), (b'P', 0, 625, 50.0, 576)]
        {
            let mut rom = rom(&[
                0x3C08_A000,          // lui   t0, 0xA000
                0x268A_0010,          // addiu t2, s4, 0x10
                0xAD0A_0300,          // sw    t2, 0x300(t0)
                0x3C09_A440,          // lui   t1, 0xA440
                0x240A_0000 | v_sync, // addiu t2, zero, v_sync
                0xAD2A_0018,          // sw    t2, 0x18(t1)
                0x1000_FFFF,          // b     .
                0,
            ]);
            rom[0x3E] = region;
            let mut sys = booted(&rom);
            sys.step_frame().unwrap();
            assert_eq!(sys.rdram()[0x300..0x304], [0, 0, 0, 0x10 + tv_type]);
            assert_eq!(sys.frame_rate_hz(), rate);

            let before = sys.get_total_cycles();
            let frame = sys.step_frame().unwrap();
            let seconds = (sys.get_total_cycles() - before) as f64 / 93_750_000.0;
            assert!((seconds * rate - 1.0).abs() < 0.001, "{seconds}");
            assert_eq!((frame.width, frame.height), (640, height));
            // Both fill a 4:3 television
            let shape = 640.0 * sys.pixel_aspect(&frame) / f64::from(height);
            assert!((shape * 3.0 / 4.0 - 1.0).abs() < 0.02, "{shape}");
        }
    }

    #[test]
    fn unusable_state_changes_nothing() {
        let mut sys = N64System::new_for_test();
        sys.mount("Cartridge", &rom(&COUNTER)).unwrap();
        sys.step_frame().unwrap();
        let state = sys.save_state();

        let mut other_game = N64System::new_for_test();
        other_game
            .mount("Cartridge", &rom(&[0x1000_FFFF, 0]))
            .unwrap();
        let mut old_version = state.clone();
        old_version["version"] = 1.into();
        let mut damaged = state.clone();
        damaged["bus"]["rdram"] = "".into();
        assert!(other_game.load_state(&state).is_err());
        assert!(sys.load_state(&old_version).is_err());
        assert!(sys.load_state(&damaged).is_err());
        assert!(sys.load_state(&Value::Null).is_err());
        assert!(sys.save_state() == state);
    }

    #[test]
    fn cartridge_save_is_a_file() {
        let mut rom = rom(&COUNTER);
        rom[0x3B..0x3F].copy_from_slice(b"NDOE");
        let mut sys = booted(&rom);
        assert!(sys.can_save());
        assert!(!sys.is_mounted(SAVE_RAM));
        assert!(sys.mount(SAVE_RAM, &[0; 100]).is_err());
        // No file yet
        sys.mount(SAVE_RAM, &[]).unwrap();
        assert!(sys.is_mounted(SAVE_RAM));
        assert!(sys.modified_media(SAVE_RAM).is_none());
        // The size of the file decides which chip the cartridge has
        sys.mount(SAVE_RAM, &[0x5A; 0x8000]).unwrap();
        for _ in 0..2 {
            sys.step_frame().unwrap();
        }
        let save = sys.modified_media(SAVE_RAM).unwrap().to_vec();
        assert_eq!((save.len(), save[4]), (0x8000, 0x5A));
        assert_ne!(save[..4], [0x5A; 4]);
        sys.mark_media_saved(SAVE_RAM);
        assert!(sys.modified_media(SAVE_RAM).is_none());
    }

    #[test]
    fn test_rdp_register_access() {
        let mut sys = N64System::new_for_test();
        let bus = sys.cpu.bus_mut();

        // DPC_START / DPC_END are 8-byte aligned 24-bit addresses
        bus.write_word(0x04100000, 0x00123456);
        assert_eq!(bus.read_word(0x04100000), 0x00123450);

        bus.write_word(0x04100004, 0x00789ABC);
        assert_eq!(bus.read_word(0x04100004), 0x00789AB8);

        // Read STATUS register
        let status = bus.read_word(0x0410000C);
        assert_ne!(status, 0); // Should have CBUF_READY bit set
    }

    #[test]
    fn test_step_frame_returns_vi_frame() {
        let mut sys = N64System::new_for_test();
        let result = sys.step_frame();
        assert!(result.is_ok());

        let frame = result.unwrap();
        // VI scanout always produces the full 640x480 output raster
        assert_eq!(frame.width, 640);
        assert_eq!(frame.height, 480);
    }

    // The smoke tests are in smoke_tests.rs.
    // For comprehensive N64 testing, use n64-systemtest: https://github.com/lemmy-64/n64-systemtest
    // See test_roms/n64/README.md for details on building and running n64-systemtest.

    #[test]
    fn test_mi_register_access() {
        // Test that MI registers can be accessed through memory bus
        let mut sys = N64System::new_for_test();
        let bus = sys.cpu.bus_mut();

        // Test reading MI_VERSION
        let version = bus.read_word(0x04300004);
        assert_eq!(version, 0x02020102);

        // Test writing to MI_INTR_MASK (enable VI interrupt)
        // MI_INTR_MASK uses alternating clear/set bit pairs:
        //   bit 7 (0x0080) sets the VI mask (mask bit 3 = 0x08)
        bus.write_word(0x0430000C, 0x0080); // Set VI interrupt mask
        let mask = bus.read_word(0x0430000C);
        assert_eq!(mask, 0x08); // VI interrupt bit should be set

        // Test reading MI_INTR (should be 0 initially)
        let intr = bus.read_word(0x04300008);
        assert_eq!(intr, 0);
    }

    #[test]
    fn test_vi_interrupt_generation() {
        // Test that VI generates interrupts when scanline matches VI_INTR
        let mut sys = N64System::new_for_test();

        // Enable VI interrupt in MI_INTR_MASK
        // bit 7 (0x0080) sets the VI mask
        sys.cpu.bus_mut().write_word(0x0430000C, 0x0080);

        // Set VI_INTR to trigger on scanline 100 (stored as 200)
        sys.cpu.bus_mut().write_word(0x0440000C, 200);

        // Initially no interrupt
        let intr = sys.cpu.bus().read_word(0x04300008);
        assert_eq!(intr, 0, "No interrupt should be pending initially");

        // Manually trigger VI interrupt by updating scanline
        let should_trigger = sys.cpu.bus_mut().vi_mut().update_scanline(100);
        assert!(should_trigger, "VI should signal interrupt on scanline 100");

        // Set the interrupt in MI
        if should_trigger {
            sys.cpu
                .bus_mut()
                .mi_mut()
                .set_interrupt(crate::mi::MI_INTR_VI);
        }

        // Verify interrupt is now pending
        let intr = sys.cpu.bus().read_word(0x04300008);
        assert_eq!(intr, 0x08, "VI interrupt should be pending");

        // Verify MI reports pending interrupt
        assert!(sys.cpu.bus().mi().has_pending_interrupt());
    }

    #[test]
    fn test_interrupt_acknowledge() {
        // Test that writing to MI_INTR clears the interrupt
        let mut sys = N64System::new_for_test();

        // Set VI interrupt
        sys.cpu
            .bus_mut()
            .mi_mut()
            .set_interrupt(crate::mi::MI_INTR_VI);
        let intr = sys.cpu.bus().read_word(0x04300008);
        assert_eq!(intr, 0x08);

        // MI_INTR is read-only; the VI interrupt is acknowledged by
        // writing VI_V_CURRENT.
        sys.cpu.bus_mut().write_word(0x04300008, 0x08);
        assert_eq!(sys.cpu.bus().read_word(0x04300008), 0x08);
        sys.cpu.bus_mut().write_word(0x04400010, 0);
        let intr = sys.cpu.bus().read_word(0x04300008);
        assert_eq!(intr, 0, "Interrupt should be cleared");
    }

    #[test]
    fn test_cpu_interrupt_handling() {
        // Test that CPU responds to interrupts
        let mut sys = N64System::new_for_test();

        // Enable interrupts in CPU Status register: IE (bit 0) and IM2
        // (bit 10, the RCP/MI interrupt line). Clear ERL/BEV from reset.
        sys.cpu.cpu.cop0.status = 0x3400_0000 | 0x01 | (1 << 10);
        sys.cpu.cpu.update_mode_public();

        // Set a known PC
        sys.cpu.cpu.set_pc(0xFFFF_FFFF_8000_0000);

        // Raise the RCP interrupt line (IP2)
        sys.cpu.cpu.set_interrupt_line(2, true);

        // Check that interrupt is pending in Cause register
        let cause = sys.cpu.cpu.cop0.cause;
        assert_ne!(cause & (1 << 10), 0, "IP2 should be pending in Cause");

        // Execute one instruction - should handle interrupt
        let old_pc = sys.cpu.cpu.pc;
        sys.cpu.step();

        // After interrupt, PC should be at exception vector
        assert_eq!(
            sys.cpu.cpu.pc, 0xFFFF_FFFF_8000_0180,
            "PC should jump to exception vector"
        );

        // EPC should contain the return address
        let epc = sys.cpu.cpu.cop0.epc;
        assert_eq!(epc, old_pc, "EPC should contain return address");

        // EXL bit should be set in Status
        let status = sys.cpu.cpu.cop0.status;
        assert_ne!(status & 0x02, 0, "EXL bit should be set in Status");
    }

    #[test]
    fn test_full_interrupt_flow() {
        // Integration test: VI generates interrupt, MI propagates it, CPU handles it
        let mut sys = N64System::new_for_test();

        // Setup: Enable interrupts in CPU and MI
        sys.cpu.cpu.cop0.status = 0x3400_0000 | 0x01 | (1 << 10); // IE, IM2
        sys.cpu.cpu.update_mode_public();
        sys.cpu.bus_mut().write_word(0x0430000C, 0x0080); // Enable VI in MI

        // Set VI_INTR to trigger on scanline 50
        sys.cpu.bus_mut().write_word(0x0440000C, 100); // Scanline 50 * 2

        // Set a known PC
        sys.cpu.cpu.set_pc(0xFFFF_FFFF_8000_0000);
        let old_pc = sys.cpu.cpu.pc;

        // Trigger VI interrupt manually (simulating what happens during frame execution)
        let should_trigger = sys.cpu.bus_mut().vi_mut().update_scanline(50);
        assert!(should_trigger);

        sys.cpu
            .bus_mut()
            .mi_mut()
            .set_interrupt(crate::mi::MI_INTR_VI);
        sys.cpu.cpu.set_interrupt_line(2, true);

        // Execute instruction - should handle interrupt
        sys.cpu.step();

        // Verify interrupt was handled
        assert_eq!(
            sys.cpu.cpu.pc, 0xFFFF_FFFF_8000_0180,
            "PC should be at exception vector"
        );
        assert_eq!(
            sys.cpu.cpu.cop0.epc, old_pc,
            "EPC should contain return address"
        );
    }

    /// Run the joybus command block in PIF RAM, as an SI write DMA with
    /// the command bit set does.
    fn run_joybus(bus: &mut crate::bus::N64Bus) {
        let pif = bus.pif_mut();
        pif.write_ram(0x7FF, pif.read_ram(0x7FF) | 1);
        pif.process_commands();
        // The PIF runs the latched commands on the next SI read
        pif.dma_read();
    }

    #[test]
    fn test_controller_input_integration() {
        // Test that controller input flows from system to PIF correctly

        let mut sys = N64System::new_for_test();

        // Create a controller state with some buttons pressed
        let mut controller_state = crate::pif::ControllerState::default();
        controller_state.buttons.a = true;
        controller_state.buttons.start = true;
        controller_state.buttons.d_up = true;
        controller_state.stick_x = 64;
        controller_state.stick_y = -32;

        // Set controller 1 state
        sys.set_controller1(controller_state);

        // Simulate game reading controller via PIF RAM (at 0x1FC007C0)
        let bus = sys.cpu.bus_mut();

        // Write controller read command
        bus.write_byte(0x1FC007C0, 0x01); // T=1 byte
        bus.write_byte(0x1FC007C1, 0x04); // R=4 bytes
        bus.write_byte(0x1FC007C2, 0x01); // Command 0x01 (read controller)

        run_joybus(bus);

        // Read response
        let buttons_hi = bus.read_byte(0x1FC007C3);
        let buttons_lo = bus.read_byte(0x1FC007C4);
        let stick_x = bus.read_byte(0x1FC007C5) as i8;
        let stick_y = bus.read_byte(0x1FC007C6) as i8;

        // Verify button bits (A=bit 15, Start=bit 12, D-Up=bit 11)
        let buttons = u16::from_be_bytes([buttons_hi, buttons_lo]);
        assert_ne!(buttons & (1 << 15), 0, "A button should be pressed");
        assert_ne!(buttons & (1 << 12), 0, "Start button should be pressed");
        assert_ne!(buttons & (1 << 11), 0, "D-Up should be pressed");
        assert_eq!(buttons & (1 << 14), 0, "B button should not be pressed");

        // Verify analog stick
        assert_eq!(stick_x, 64);
        assert_eq!(stick_y, -32);
    }

    #[test]
    fn test_controller_multi_player() {
        // Test that multiple controllers work independently

        let mut sys = N64System::new_for_test();

        // Set different states for controllers 1 and 2
        let mut state1 = crate::pif::ControllerState::default();
        state1.buttons.a = true;
        sys.set_controller1(state1);

        let mut state2 = crate::pif::ControllerState::default();
        state2.buttons.b = true;
        sys.set_controller2(state2);
        sys.set_controller_connected(1, true);

        let bus = sys.cpu.bus_mut();

        // Read controller 1 (at 0x1FC007C0)
        bus.write_byte(0x1FC007C0, 0x01);
        bus.write_byte(0x1FC007C1, 0x04);
        bus.write_byte(0x1FC007C2, 0x01);
        run_joybus(bus);
        let buttons1 = u16::from_be_bytes([bus.read_byte(0x1FC007C3), bus.read_byte(0x1FC007C4)]);

        // Read controller 2: channel 1 command starts at 0x7C7
        // (immediately after the 7-byte channel-0 block that ends at 0x7C6)
        bus.write_byte(0x1FC007C7, 0x01);
        bus.write_byte(0x1FC007C8, 0x04);
        bus.write_byte(0x1FC007C9, 0x01);
        run_joybus(bus);
        let buttons2 = u16::from_be_bytes([bus.read_byte(0x1FC007CA), bus.read_byte(0x1FC007CB)]);

        // Verify controller 1 has A pressed
        assert_ne!(buttons1 & (1 << 15), 0);
        assert_eq!(buttons1 & (1 << 14), 0);

        // Verify controller 2 has B pressed
        assert_eq!(buttons2 & (1 << 15), 0);
        assert_ne!(buttons2 & (1 << 14), 0);
    }

    #[test]
    fn test_n64_renderer_name() {
        // Test that renderer_name() returns a non-empty string.
        // In tests, the software renderer is used; in production, OpenGL is used.
        let sys = N64System::new_for_test();
        let renderer_name = sys.renderer_name();
        assert!(
            !renderer_name.is_empty(),
            "Expected a non-empty renderer name, got empty string"
        );
    }

    /// The machine runs one instruction at a time with a breakpoint, and otherwise
    /// blocks from the recompiler.
    #[test]
    fn stops_at_breakpoints() {
        let rom = rom(&COUNTER);
        // The first sw in the loop
        let stop = N64System::breakpoint_manager_mut;
        emu_core::breakpoint_check::check_breakpoint(|| booted(&rom), stop, 0x8000_101C, 3)
            .unwrap();
    }
}
