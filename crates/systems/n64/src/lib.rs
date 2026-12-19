//! N64 (Nintendo 64) emulation implementation.
//!
//! This module provides a basic N64 system emulator using the MIPS R4300i CPU core
//! from `emu_core`, along with N64-specific components:
//!
//! - **CPU**: MIPS R4300i (64-bit processor running at 93.75 MHz)
//! - **RCP**: Reality Co-Processor (graphics and audio)
//!   - **RDP**: Reality Display Processor (graphics rasterization)
//!   - **RSP**: Reality Signal Processor (geometry/audio processing - stub)
//! - **Memory**: 4MB RDRAM + cartridge ROM
//! - **Timing**: NTSC (~60 Hz frame rate)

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
/// TEMP debug trace
mod memory;
mod mi;
mod pi;
mod pif;
mod rdp;
mod rdram;
mod rsp;

mod vi;

use bus::N64Bus;
use cpu::N64Cpu;
use emu_core::debug::Debugger;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::{types::Frame, MountPointInfo, System};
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

/// N64 system implementation
pub struct N64System {
    cpu: N64Cpu,
    frame_cycles: u32,
    current_cycles: u32,
    /// Instruction tracer for debugging
    instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    /// Breakpoint manager for debugging
    breakpoint_manager: emu_core::breakpoints::BreakpointManager,
    /// Frontend label of the Controller Pak image in controller 1 (e.g. the
    /// game it was loaded for), so the frontend can tell when to attach one.
    controller_pak_tag: Option<String>,
}

// Re-export controller types for convenience
pub use accessory::{Accessory, ControllerPak, CONTROLLER_PAK_SIZE};
pub use pif::{ControllerButtons, ControllerState};
// Re-export save type for use by the frontend
pub use cartridge::SaveType;

/// CPU clocks fast-forwarded per step while the CPU idles (`b .` loop).
const IDLE_SKIP_CHUNK: u32 = 64;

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
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
            controller_pak_tag: None,
        }
    }

    /// Label of the Controller Pak image attached by the frontend, if any.
    pub fn controller_pak_tag(&self) -> Option<&str> {
        self.controller_pak_tag.as_deref()
    }

    /// Set the label of the attached Controller Pak image.
    pub fn set_controller_pak_tag(&mut self, tag: Option<String>) {
        self.controller_pak_tag = tag;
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

    /// Check if the current PC is at an execute breakpoint.
    /// Returns `Some(pc)` if a breakpoint is hit, `None` otherwise.
    pub fn check_breakpoint(&self) -> Option<u32> {
        let pc = self.cpu.cpu.pc as u32;
        if self.breakpoint_manager.should_break_execute(pc) {
            Some(pc)
        } else {
            None
        }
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

    /// Get debugger interface for this system
    pub fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger> {
        Some(self)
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

    /// Export the cartridge save data (SRAM, EEPROM, or FlashRAM) for persistence.
    ///
    /// Returns `None` when no save storage is configured for the loaded cartridge.
    /// The format matches what [`Self::set_save_data`] expects, making round-trips
    /// lossless:
    ///
    /// ```no_run
    /// # use emu_n64::N64System;
    /// # fn f(sys: &mut N64System, saved: Vec<u8>) {
    /// // Save
    /// if let Some(data) = sys.get_save_data() {
    ///     std::fs::write("save.bin", &data).ok();
    /// }
    /// // Load
    /// if let Ok(data) = std::fs::read("save.bin") {
    ///     sys.set_save_data(data).ok();
    /// }
    /// # }
    /// ```
    pub fn get_save_data(&self) -> Option<Vec<u8>> {
        self.cpu.bus().get_save_data()
    }

    /// Import previously persisted save data.
    ///
    /// Returns `Err` if the data length does not match the configured save storage,
    /// if no save storage is configured for the current cartridge, or if another
    /// underlying error occurs.
    pub fn set_save_data(&mut self, data: Vec<u8>) -> Result<(), String> {
        self.cpu.bus_mut().set_save_data(data)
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

/// Mount point id of the Controller Pak in controller 1's accessory slot.
/// The pak image (32 KB `.mpk`) is writable media: the frontend persists it
/// through [`System::modified_media`].
pub const CONTROLLER_PAK1_MOUNT: &str = "ControllerPak1";

impl System for N64System {
    type Error = N64Error;

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        let rsp = if self.cpu.bus().rsp().jit_active() {
            C::processor("RSP", "Reality Signal Processor", Jit)
                .with_note("hot blocks recompiled with Cranelift, microcode runs as on hardware")
        } else {
            C::processor("RSP", "Reality Signal Processor", Interpreter)
                .with_note("microcode runs as on hardware")
        };
        EmulationInfo::new(vec![
            if self.cpu.cpu.blocks.jit_active() {
                C::processor("CPU", "NEC VR4300", Jit)
                    .with_note("hot blocks recompiled with Cranelift")
            } else {
                C::processor("CPU", "NEC VR4300", Interpreter)
            },
            rsp,
            C::lle("Video", "RDP").with_note("pixel-accurate software rasterizer"),
            C::lle("Video out", "VI"),
            C::lle("Audio", "AI"),
            C::hle("Boot", "PIF ROM (IPL1/IPL2)")
                .with_note("built-in: emulator sets up the boot state, the cartridge's IPL3 runs as on hardware"),
        ])
    }

    fn reset(&mut self) {
        self.cpu.reset();
        self.cpu.bus_mut().rdp_mut().reset();
        self.current_cycles = 0;
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        self.current_cycles = 0;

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

        // Lines per field come from VI_V_SYNC (263 for NTSC progressive).
        let scanlines_per_frame = self.cpu.bus().vi().lines_per_field();
        let cycles_per_scanline = self.frame_cycles / scanlines_per_frame;

        // Execute CPU cycles for one frame, updating VI scanline
        for scanline in 0..scanlines_per_frame {
            let target_cycles = (scanline + 1) * cycles_per_scanline;

            // Execute CPU until we reach the cycles for this scanline
            while self.current_cycles < target_cycles {
                let pc_before = self.cpu.cpu.pc as u32;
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
                let block = if tracing || ip2_stale {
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
                        // RSP/RDP, PI, SI and AI catch up in batches (and
                        // before any CPU I/O access, see N64Bus::add_cycles).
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
                } else if self.cpu.cpu.in_idle_loop() {
                    // libultra idle loop (`b .`): fast-forward it in small
                    // chunks, keeping the RCP in step, until an interrupt is
                    // due or the scanline ends.
                    while self.current_cycles < target_cycles
                        && !self.cpu.cpu.cop0.interrupt_ready()
                    {
                        let chunk = (target_cycles - self.current_cycles).min(IDLE_SKIP_CHUNK) & !1;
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
        }

        self.cpu.bus_mut().sync();
        let frame = self.cpu.bus_mut().render_vi();
        Ok(frame)
    }

    fn save_state(&self) -> serde_json::Value {
        serde_json::json!({
            "version": 1,
            "cpu": {
                "gpr": self.cpu.cpu.gpr,
                "pc": self.cpu.cpu.pc,
                "hi": self.cpu.cpu.hi,
                "lo": self.cpu.cpu.lo,
                "cycles": self.cpu.cpu.cycles,
            }
        })
    }

    fn load_state(&mut self, v: &serde_json::Value) -> Result<(), serde_json::Error> {
        if let Some(cpu_state) = v.get("cpu") {
            if let Some(gpr_array) = cpu_state["gpr"].as_array() {
                for (i, val) in gpr_array.iter().enumerate() {
                    if i < 32 {
                        self.cpu.cpu.gpr[i] = val.as_u64().unwrap_or(0);
                    }
                }
            }
            self.cpu.cpu.pc = cpu_state["pc"].as_u64().unwrap_or(0);
            self.cpu.cpu.hi = cpu_state["hi"].as_u64().unwrap_or(0);
            self.cpu.cpu.lo = cpu_state["lo"].as_u64().unwrap_or(0);
            self.cpu.cpu.cycles = cpu_state["cycles"].as_u64().unwrap_or(0);
        }
        Ok(())
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        vec![
            MountPointInfo {
                id: "Cartridge".to_string(),
                name: "Cartridge Slot".to_string(),
                extensions: vec!["z64".to_string(), "n64".to_string(), "v64".to_string()],
                required: true,
            },
            // TODO: Controller Pak mount points for controllers 2-4 (see TODO.md)
            MountPointInfo {
                id: CONTROLLER_PAK1_MOUNT.to_string(),
                name: "Controller Pak (Controller 1)".to_string(),
                extensions: vec!["mpk".to_string()],
                required: false,
            },
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        if mount_point_id == CONTROLLER_PAK1_MOUNT {
            return self
                .set_mempak_data(0, data.to_vec())
                .map_err(N64Error::InvalidMedia);
        }
        if mount_point_id != "Cartridge" {
            return Err(N64Error::InvalidMountPoint(mount_point_id.to_string()));
        }

        self.cpu.bus_mut().load_cartridge(data)?;
        self.reset();
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        if mount_point_id == CONTROLLER_PAK1_MOUNT {
            self.set_mempak_enabled(0, false);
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
            CONTROLLER_PAK1_MOUNT => self.cpu.bus().pif().controller_pak(0).is_some(),
            _ => false,
        }
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<&[u8]> {
        if mount_point_id != CONTROLLER_PAK1_MOUNT {
            return None;
        }
        self.cpu
            .bus()
            .pif()
            .controller_pak(0)
            .filter(|p| p.is_dirty())
            .map(|p| p.image())
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if mount_point_id == CONTROLLER_PAK1_MOUNT {
            if let Some(p) = self.cpu.bus_mut().pif_mut().controller_pak_mut(0) {
                p.mark_saved();
            }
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
        assert_eq!(mounts.len(), 2);
        assert_eq!(mounts[0].id, "Cartridge");
        assert_eq!(mounts[1].id, CONTROLLER_PAK1_MOUNT);
        assert_eq!(mounts[0].extensions.len(), 3);
    }

    #[test]
    fn test_controller_pak_mount_and_persist() {
        let mut sys = N64System::new_for_test();
        assert!(sys.is_mounted(CONTROLLER_PAK1_MOUNT));
        assert!(sys.modified_media(CONTROLLER_PAK1_MOUNT).is_none());

        let image = vec![0x5Au8; CONTROLLER_PAK_SIZE];
        sys.mount(CONTROLLER_PAK1_MOUNT, &image).unwrap();
        assert_eq!(sys.get_mempak_data(0).unwrap(), image);
        assert!(sys.mount(CONTROLLER_PAK1_MOUNT, &[0u8; 100]).is_err());

        // A guest write marks the pak modified until the frontend saved it
        let pif = sys.cpu.bus_mut().pif_mut();
        pif.controller_pak_mut(0).unwrap().mark_saved();
        sys.unmount(CONTROLLER_PAK1_MOUNT).unwrap();
        assert!(!sys.is_mounted(CONTROLLER_PAK1_MOUNT));
        assert!(sys.modified_media(CONTROLLER_PAK1_MOUNT).is_none());
    }

    #[test]
    fn test_reset() {
        let mut sys = N64System::new_for_test();
        sys.reset();
        // Should not panic
    }

    #[test]
    fn test_save_load_state() {
        let sys = N64System::new_for_test();
        let state = sys.save_state();

        let mut sys2 = N64System::new_for_test();
        assert!(sys2.load_state(&state).is_ok());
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

    // N64 smoke tests have been removed as the simple test ROMs don't work in known-good emulators.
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
}
