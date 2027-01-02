//! PlayStation 1 (PS1/PSX) Emulator
//!
//! ## Hardware Overview
//! - **CPU**: MIPS R3000A @ 33.8688 MHz (MIPS I ISA, 32-bit)
//! - **GPU**: Custom 2D/3D graphics processor, 1 MB VRAM
//! - **SPU**: 24-channel ADPCM audio, 512 KB sound RAM
//! - **RAM**: 2 MB main RAM
//! - **BIOS**: 512 KB ROM
//! - **CD-ROM**: 2x speed CD drive
//! - **GTE**: Geometry Transform Engine (COP2) — hardware 3D math
//! - **MDEC**: Macroblock decoder (FMV pictures), DMA0/DMA1
//!
//! ## Memory Map (Physical)
//! | Address Range       | Size   | Description          |
//! |---------------------|--------|----------------------|
//! | 0x00000000-0x001FFFFF | 2 MB  | Main RAM             |
//! | 0x1F000000-0x1F7FFFFF | 8 MB  | Expansion Region 1  |
//! | 0x1F800000-0x1F8003FF | 1 KB  | Scratchpad (D-Cache) |
//! | 0x1F801000-0x1F801FFF | 4 KB  | I/O Ports            |
//! | 0x1F802000-0x1F802FFF | 4 KB  | Expansion Region 2  |
//! | 0x1FC00000-0x1FC7FFFF | 512 KB | BIOS ROM            |
//!
//! ## References
//! - nocash PSX specifications: https://problemkaputt.de/psx-spx.htm
//! - Avocado PS1 emulator
//! - Rustation PS1 emulator

pub mod bus;
pub mod cdrom;
pub mod debugger;
mod dma;
pub mod exe;
pub mod gpu;
mod irq;
pub mod mdec;
pub mod memcard;
pub mod pad;
pub mod sio;
#[cfg(test)]
mod smoke_tests;
pub mod spu;
mod timers;
pub mod xa;

use emu_core::cpu_mips_r3000a::CpuR3000A;
use emu_core::debug::Debugger;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::renderer::Renderer;
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use serde::Deserialize;
use serde_json::Value;
use std::borrow::Cow;
use thiserror::Error;

pub use bus::Ps1Bus;

// ============================================================================
// Constants
// ============================================================================

/// CPU clock frequency: 33.8688 MHz
const CPU_CLOCK_HZ: u64 = 33_868_800;

/// Upper bound on CPU cycles in one `step_frame` (two PAL frames).
const MAX_CYCLES_PER_FRAME: u32 = (CPU_CLOCK_HZ / 25) as u32;

/// Main RAM size: 2 MB
pub(crate) const RAM_SIZE: usize = 2 * 1024 * 1024;
/// BIOS ROM size: 512 KB
pub(crate) const BIOS_SIZE: usize = 512 * 1024;
/// Scratchpad size: 1 KB
pub(crate) const SCRATCHPAD_SIZE: usize = 1024;
/// Expansion 1 size
#[allow(dead_code)]
const EXP1_SIZE: usize = 8 * 1024 * 1024;

// ============================================================================
// Error type
// ============================================================================

#[derive(Debug, Error)]
pub enum Ps1Error {
    #[error("No BIOS loaded")]
    NoBios,
    #[error("Invalid BIOS size: {0} bytes (expected {BIOS_SIZE})")]
    InvalidBiosSize(usize),
    #[error("Invalid ROM/disc image")]
    InvalidImage,
    #[error("I/O error: {0}")]
    Io(String),
}

// ============================================================================
// PS1 System
// ============================================================================

/// PlayStation 1 emulator system.
/// Format version of [`Ps1System`] save states; bump when the layout of
/// any serialized component changes incompatibly.
const SAVE_STATE_VERSION: u64 = 1;

pub struct Ps1System {
    cpu: CpuR3000A<Ps1Bus>,
    total_cycles: u64,
    /// Frame counter (incremented each step_frame call)
    frame_index: u64,
    /// Instruction tracer for debugging
    instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    /// Breakpoint manager for execution, read, and write breakpoints
    breakpoint_manager: emu_core::breakpoints::BreakpointManager,
    /// Executable waiting to be injected when the BIOS reaches its shell.
    pending_exe: Option<exe::PsxExe>,
    /// Side-loaded executable (restarted on reset).
    loaded_exe: Option<exe::PsxExe>,
    /// Running an executable without a BIOS (test programs only).
    direct_boot: bool,
}

impl Default for Ps1System {
    fn default() -> Self {
        Self::new()
    }
}

impl Ps1System {
    pub fn new() -> Self {
        let mut bus = Ps1Bus::new();
        // Like a console out of the box: a controller in port 1 (a DualShock,
        // which starts in digital mode) and a formatted card in slot 1.
        bus.sio0.slots[0].pad = Some(pad::Pad::new(pad::PadKind::DualShock));
        bus.sio0.slots[0].card = Some(memcard::MemoryCard::formatted());
        Self {
            cpu: CpuR3000A::new(bus),
            total_cycles: 0,
            frame_index: 0,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
            pending_exe: None,
            loaded_exe: None,
            direct_boot: false,
        }
    }

    emu_core::impl_instruction_tracer_methods!();
    emu_core::impl_breakpoint_methods!();

    /// Get the breakpoint manager.
    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }

    /// Get GPU inspector data for the debug UI.
    pub fn get_gpu_inspector_data(&self) -> gpu::Ps1GpuInspectorData {
        self.bus().gpu.get_inspector_data()
    }

    /// Frame rate of the current display mode, for pacing.
    pub fn timing(&self) -> emu_core::apu::TimingMode {
        if self.bus().gpu.is_pal() {
            emu_core::apu::TimingMode::Pal
        } else {
            emu_core::apu::TimingMode::Ntsc
        }
    }

    /// Number of stereo frames the SPU has produced and not yet handed out.
    pub fn audio_buffered_frames(&self) -> usize {
        self.bus().spu.get_audio_buffer().len() / 2
    }

    /// Get audio samples (stereo interleaved, i16) generated by the SPU.
    /// Returns `count` stereo pairs (2×count i16 values).
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.bus_mut().spu.get_audio_samples(count)
    }

    /// Put a disc in the drive (lid closes; the BIOS sees a disc change).
    pub fn insert_disc(&mut self, disc: emu_core::optical::Disc) {
        self.bus_mut().cdrom.insert_disc(disc);
    }

    /// Open a disc image from a path (.cue with its BIN files, .chd, .bin,
    /// .img or .iso) and put it in the drive.
    pub fn insert_disc_path(&mut self, path: &std::path::Path) -> Result<(), Ps1Error> {
        let disc = emu_core::optical::Disc::open(path).map_err(|e| Ps1Error::Io(e.to_string()))?;
        self.insert_disc(disc);
        Ok(())
    }

    /// Plug a controller into port 0 or 1 (`None` unplugs it).
    pub fn set_pad_kind(&mut self, port: usize, kind: Option<pad::PadKind>) {
        if let Some(slot) = self.bus_mut().sio0.slots.get_mut(port) {
            match (kind, &mut slot.pad) {
                (Some(k), Some(p)) if p.kind == k => {}
                (Some(k), _) => slot.pad = Some(pad::Pad::new(k)),
                (None, _) => slot.pad = None,
            }
        }
    }

    /// Set the buttons and sticks of the controller in `port`.
    pub fn set_pad_input(&mut self, port: usize, input: pad::PadInput) {
        if let Some(p) = self.pad_mut(port) {
            p.input = input;
        }
    }

    /// Where the light gun in port 1 points, from 0 to 1 on both axes of the
    /// picture, and whether the trigger is pulled
    pub fn set_light_gun(&mut self, position: Option<[f32; 2]>, trigger: bool) {
        let gpu = &self.bus().gpu;
        let beam = position.map(|position| gpu.beam_at(position));
        let video_hz = self.video_hz();
        if let Some(gun) = self.pad_mut(0).filter(|p| p.kind == pad::PadKind::LightGun) {
            gun.aim(beam, video_hz, trigger);
        }
    }

    /// Whether a light gun is in port 1
    pub fn uses_light_gun(&self) -> bool {
        self.pad(0)
            .is_some_and(|pad| pad.kind == pad::PadKind::LightGun)
    }

    fn video_hz(&self) -> f64 {
        match self.timing() {
            emu_core::apu::TimingMode::Pal => 53_203_425.0,
            _ => 53_693_175.0,
        }
    }

    /// The controller in `port`, if one is plugged in.
    pub fn pad(&self, port: usize) -> Option<&pad::Pad> {
        self.bus().sio0.slots.get(port)?.pad.as_ref()
    }

    /// The same, to change it
    pub fn pad_mut(&mut self, port: usize) -> Option<&mut pad::Pad> {
        self.bus_mut()
            .sio0
            .slots
            .get_mut(port)
            .and_then(|s| s.pad.as_mut())
    }

    /// The memory card in `slot` (0 or 1), if one is inserted.
    pub fn memory_card(&self, slot: usize) -> Option<&memcard::MemoryCard> {
        self.bus()
            .sio0
            .slots
            .get(slot)
            .and_then(|s| s.card.as_ref())
    }

    /// Insert (`Some`) or remove (`None`) a memory card.
    pub fn set_memory_card(&mut self, slot: usize, card: Option<memcard::MemoryCard>) {
        if let Some(s) = self.bus_mut().sio0.slots.get_mut(slot) {
            s.card = card;
        }
    }

    /// The disc in the drive, if any.
    pub fn disc(&self) -> Option<&emu_core::optical::Disc> {
        self.bus().cdrom.disc()
    }

    /// Side-load a PS-X EXE.
    ///
    /// With a BIOS mounted, the system is reset and the executable is copied
    /// into RAM when the BIOS jumps to its shell at `0x80030000` (after the
    /// kernel is initialised), like PS1 dev tools do. Without a BIOS the
    /// executable starts immediately with no kernel present, which is only
    /// useful for bare-metal test programs.
    pub fn sideload_exe(&mut self, data: &[u8]) -> Result<(), Ps1Error> {
        let exe = exe::PsxExe::parse(data).ok_or(Ps1Error::InvalidImage)?;
        self.loaded_exe = Some(exe);
        System::reset(self);
        Ok(())
    }

    /// Copy an executable into RAM and jump to its entry point.
    fn start_exe(&mut self, exe: &exe::PsxExe) {
        self.bus_mut().load_exe_image(exe);
        self.cpu.gpr[28] = exe.gp;
        if let Some(sp) = exe.initial_sp() {
            self.cpu.gpr[29] = sp;
            self.cpu.gpr[30] = sp;
        }
        self.cpu.jump_to(exe.pc);
    }

    /// Hook BIOS calls that are useful outside the emulated machine:
    /// putchar (A(3Ch) / B(3Dh)) is copied to the debug TTY. Returns the
    /// character when the instruction at `pc` is such a call.
    fn bios_hook_char(&self, pc: u32) -> Option<char> {
        let pc = pc & 0x1FFF_FFFF;
        let func = self.cpu.gpr[9];
        if (pc == 0xA0 && func == 0x3C) || (pc == 0xB0 && func == 0x3D) {
            Some(self.cpu.gpr[4] as u8 as char)
        } else {
            None
        }
    }

    /// The GPU's 1024x512 VRAM (15-bit pixels and mask bit).
    pub fn vram(&self) -> &[u16] {
        self.bus().gpu.vram()
    }

    /// Current CPU program counter.
    pub fn debug_pc(&self) -> u32 {
        self.cpu.pc
    }

    /// Execute one instruction (or start a pending side-loaded executable)
    /// and bring the peripherals along. Returns the CPU cycles it took, or
    /// `None` when `check_breakpoints` is set and the PC is at an execute
    /// breakpoint (nothing is executed then).
    #[inline]
    fn step_one(&mut self, check_breakpoints: bool) -> Option<u32> {
        let pc_before = self.cpu.pc;

        if check_breakpoints && self.breakpoint_manager.stops_at(pc_before) {
            log(LogCategory::CPU, LogLevel::Debug, || {
                format!("PS1: Breakpoint hit at PC=0x{:08X}", pc_before)
            });
            return None;
        }

        if self.pending_exe.is_some() && pc_before == exe::SHELL_ENTRY {
            if let Some(exe) = self.pending_exe.take() {
                self.start_exe(&exe);
            }
            return Some(0);
        }
        let hooked_call = if matches!(pc_before & 0x1FFF_FFFF, 0xA0 | 0xB0) {
            self.bios_hook_char(pc_before)
        } else {
            None
        };

        let mut c = self.cpu.step();
        if self.cpu.watching {
            let access = self.cpu.accessed.take();
            if let Some(hit) = access.and_then(|a| a.find(&self.breakpoint_manager)) {
                self.breakpoint_manager.hit_data(hit);
            }
        }
        // Only count the call if the instruction at the vector ran; an
        // interrupt taken there re-executes it after the handler returns.
        if let Some(ch) = hooked_call {
            if self.cpu.pc == pc_before.wrapping_add(4) {
                self.bus_mut().tty.push(ch);
            }
        }
        // Cycles the bus was held by DMA started by this instruction
        c += std::mem::take(&mut self.cpu.memory.dma_stall);
        self.total_cycles += c as u64;

        if self.instruction_tracer.is_enabled() {
            if let Some(instr) = self.disassemble_instruction(pc_before) {
                let cpu_state = self.get_cpu_state();
                self.instruction_tracer.trace(instr, cpu_state);
            }
        }

        self.cpu.memory.add_cycles(c);
        Some(c)
    }

    /// Execute a single instruction (debugger single-step; breakpoints are
    /// not checked). Returns true when a video frame ended during it; the
    /// frame is not rendered until the next [`System::step_frame`].
    pub fn step_instruction(&mut self) -> bool {
        self.step_one(false);
        std::mem::take(&mut self.cpu.memory.frame_done)
    }

    /// Multi-line description of the CPU, interrupt, DMA, GPU and CD-ROM
    /// state, for debugging stalls.
    pub fn debug_summary(&self) -> String {
        use emu_core::cpu_mips_r3000a::{COP0_CAUSE, COP0_EPC, COP0_SR};
        let bus = self.bus();
        let mut s = format!(
            "pc={:08X} sr={:08X} cause={:08X} epc={:08X} ra={:08X} sp={:08X}\n",
            self.cpu.pc,
            self.cpu.cop0[COP0_SR],
            self.cpu.cop0[COP0_CAUSE],
            self.cpu.cop0[COP0_EPC],
            self.cpu.gpr[31],
            self.cpu.gpr[29],
        );
        s += &format!(
            "i_stat={:04X} i_mask={:04X} dpcr={:08X} dicr={:08X} gpustat={:08X}\n",
            bus.irq.status,
            bus.irq.mask,
            bus.dma.control,
            bus.dma.interrupt,
            bus.gpu.gpustat(),
        );
        for (n, ch) in bus.dma.channels.iter().enumerate() {
            s += &format!(
                "dma{n}: madr={:08X} bcr={:08X} chcr={:08X}\n",
                ch.base, ch.block_control, ch.control
            );
        }
        s += &format!("cdrom: {}\n", bus.cdrom.debug_summary());
        s
    }

    /// Take the text written to the debug TTY since the last call.
    pub fn take_tty_output(&mut self) -> String {
        self.bus_mut().take_tty_output()
    }

    fn bus(&self) -> &Ps1Bus {
        &self.cpu.memory
    }

    fn bus_mut(&mut self) -> &mut Ps1Bus {
        &mut self.cpu.memory
    }
}

impl System for Ps1System {
    type Error = Ps1Error;

    fn frame_rate_hz(&self) -> f64 {
        self.timing().frame_rate_hz()
    }

    fn pixel_aspect(&self, frame: &Frame) -> f64 {
        let gpu = &self.bus().gpu;
        // Interlaced pictures have the lines of two fields
        let fields = if frame.height > 288 { 2.0 } else { 1.0 };
        let pixel_hz = self.video_hz() / gpu.dot_clock_divider() as f64;
        emu_core::pixel_aspect::television(pixel_hz, self.timing()) * fields
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        EmulationInfo::new(vec![
            C::processor("CPU", "MIPS R3000A", Interpreter),
            C::lle("3D math", "GTE (COP2)"),
            C::lle("Video", "GPU").with_note("software rasterizer"),
            C::lle("Audio", "SPU"),
            C::lle("Video decoder", "MDEC"),
            C::hle("CD-ROM", "CD-ROM controller")
                .with_note("command-level model of the controller's firmware"),
            if self.bus().bios_loaded {
                C::lle("BIOS", "PS1 BIOS").with_note("real ROM")
            } else {
                C::hle("BIOS", "PS1 BIOS").with_note("none: executable started directly")
            },
        ])
    }

    fn reset(&mut self) {
        self.cpu.reset();
        self.cpu.memory.reset();
        self.total_cycles = 0;
        self.pending_exe = None;
        self.direct_boot = false;
        // A side-loaded executable is started again after every reset.
        if let Some(exe) = self.loaded_exe.clone() {
            if self.bus().bios_loaded {
                self.pending_exe = Some(exe);
            } else {
                self.start_exe(&exe);
                self.direct_boot = true;
            }
        }
    }

    fn step_frame(&mut self) -> Result<Frame, Ps1Error> {
        if !self.cpu.memory.bios_loaded && !self.direct_boot {
            return Err(Ps1Error::NoBios);
        }

        // Run until the GPU starts VBlank (one video frame). The cap keeps a
        // frame bounded if the display timing is programmed oddly.
        let max_cycles = MAX_CYCLES_PER_FRAME;
        let mut frame_cycles: u32 = 0;
        self.cpu.watching = self.breakpoint_manager.watches_data();
        let mut cpu_steps: u32 = 0;

        while frame_cycles < max_cycles {
            // Halt mid-frame at an execute breakpoint so the outer loop can
            // observe the hit via check_breakpoint().
            let Some(c) = self.step_one(true) else {
                break;
            };
            cpu_steps += 1;
            frame_cycles += c;
            if std::mem::take(&mut self.cpu.memory.frame_done) {
                break;
            }
        }

        if self.frame_index.is_multiple_of(60) {
            log(LogCategory::CPU, LogLevel::Trace, || {
                format!(
                    "PS1 TRACE: frame={} pc=0x{:08X} steps={} cycles={}",
                    self.frame_index, self.cpu.pc, cpu_steps, self.total_cycles,
                )
            });
        }

        if self.breakpoint_manager.stopped_at().is_none() {
            self.frame_index += 1;
        }

        // Render frame from VRAM
        let frame = self.cpu.memory.gpu.get_frame().clone();
        Ok(frame)
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        let kind = self.pad(0).map_or(pad::PadKind::DualShock, |pad| pad.kind);
        vec![MachineOption::new("controller1", "Controller 1", kind).per_game()]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        match id {
            "controller1" => self.set_pad_kind(0, Some(parse(id, value)?)),
            _ => return Err(OptionError::unknown_option(id)),
        }
        Ok(())
    }

    fn save_state(&self) -> Value {
        let state = || -> Result<Value, serde_json::Error> {
            Ok(serde_json::json!({
                "system": "ps1",
                "version": SAVE_STATE_VERSION,
                "cpu": serde_json::to_value(self.cpu.save_state())?,
                "bus": serde_json::to_value(&self.cpu.memory)?,
                "total_cycles": self.total_cycles,
                "frame_index": self.frame_index,
                "pending_exe": serde_json::to_value(&self.pending_exe)?,
                "direct_boot": self.direct_boot,
            }))
        };
        state().unwrap_or(Value::Null)
    }

    fn load_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        use serde::de::Error;
        if state.get("system").and_then(Value::as_str) != Some("ps1") {
            return Err(serde_json::Error::custom("not a PS1 save state"));
        }
        let version = state.get("version").and_then(Value::as_u64).unwrap_or(0);
        if version != SAVE_STATE_VERSION {
            return Err(serde_json::Error::custom(format!(
                "unsupported PS1 save state version {version} (expected {SAVE_STATE_VERSION})"
            )));
        }
        // Decode everything before touching the running machine, so a bad
        // state leaves it unchanged.
        let cpu = emu_core::cpu_mips_r3000a::R3000AState::deserialize(&state["cpu"])?;
        let bus = Ps1Bus::deserialize(&state["bus"])?;
        let total_cycles = u64::deserialize(&state["total_cycles"])?;
        let frame_index = u64::deserialize(&state["frame_index"])?;
        let pending_exe = Option::<exe::PsxExe>::deserialize(&state["pending_exe"])?;
        let direct_boot = bool::deserialize(&state["direct_boot"])?;

        // What is plugged in is the choice of the user, not of the state.
        let controller = self.pad(0).map(|pad| pad.kind);
        self.cpu.load_state(cpu);
        self.cpu.memory.restore_state(bus);
        self.set_pad_kind(0, controller);
        self.total_cycles = total_cycles;
        self.frame_index = frame_index;
        self.pending_exe = pending_exe;
        self.direct_boot = direct_boot;
        Ok(())
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        vec![
            MountPointInfo {
                id: "bios".to_string(),
                name: "BIOS".to_string(),
                extensions: vec!["bin".to_string(), "rom".to_string()],
                required: true,
                kind: MountKind::Firmware,
            },
            MountPointInfo {
                id: "disc".to_string(),
                name: "Disc Image".to_string(),
                extensions: vec![
                    "cue".to_string(),
                    "chd".to_string(),
                    "bin".to_string(),
                    "img".to_string(),
                    "iso".to_string(),
                    "exe".to_string(),
                    "psexe".to_string(),
                ],
                required: false,
                kind: MountKind::Disc,
            },
            MountPointInfo {
                id: "memcard1".to_string(),
                name: "Memory Card 1".to_string(),
                extensions: vec!["mcr".to_string(), "mcd".to_string(), "mc".to_string()],
                required: false,
                kind: MountKind::Save,
            },
            MountPointInfo {
                id: "memcard2".to_string(),
                name: "Memory Card 2".to_string(),
                extensions: vec!["mcr".to_string(), "mcd".to_string(), "mc".to_string()],
                required: false,
                kind: MountKind::Save,
            },
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Ps1Error> {
        match mount_point_id {
            "bios" => self.bus_mut().load_bios(data),
            "memcard1" | "memcard2" => {
                if data.len() != memcard::CARD_SIZE {
                    return Err(Ps1Error::Io(format!(
                        "Memory card images are {} bytes (got {})",
                        memcard::CARD_SIZE,
                        data.len()
                    )));
                }
                let slot = (mount_point_id == "memcard2") as usize;
                self.set_memory_card(slot, Some(memcard::MemoryCard::from_image(data)));
                Ok(())
            }
            "disc" => {
                if exe::PsxExe::is_exe(data) {
                    self.sideload_exe(data)
                } else if data.starts_with(b"FILE")
                    || data.windows(6).take(256).any(|w| w == b"TRACK ")
                {
                    Err(Ps1Error::Io(
                        "CUE sheets must be opened by path (Ps1System::insert_disc_path)".into(),
                    ))
                } else {
                    // Single image: raw 2352-byte BIN or 2048-byte ISO
                    let disc = emu_core::optical::Disc::from_image(Box::new(data.to_vec()))
                        .map_err(|e| Ps1Error::Io(e.to_string()))?;
                    self.insert_disc(disc);
                    Ok(())
                }
            }
            _ => Err(Ps1Error::Io(format!(
                "Unknown mount point: {}",
                mount_point_id
            ))),
        }
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Ps1Error> {
        match mount_point_id {
            "bios" => {
                self.bus_mut().bios.fill(0);
                self.bus_mut().bios_loaded = false;
                Ok(())
            }
            "disc" => {
                self.loaded_exe = None;
                self.bus_mut().cdrom.eject();
                Ok(())
            }
            "memcard1" | "memcard2" => {
                let slot = (mount_point_id == "memcard2") as usize;
                self.set_memory_card(slot, None);
                Ok(())
            }
            _ => Err(Ps1Error::Io(format!(
                "Unknown mount point: {}",
                mount_point_id
            ))),
        }
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        let slot = match mount_point_id {
            "memcard1" => 0,
            "memcard2" => 1,
            _ => return None,
        };
        self.memory_card(slot)
            .filter(|c| c.dirty)
            .map(|c| Cow::Borrowed(c.image()))
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        let slot = match mount_point_id {
            "memcard1" => 0,
            "memcard2" => 1,
            _ => return,
        };
        if let Some(c) = self.bus_mut().sio0.slots[slot].card.as_mut() {
            c.dirty = false;
        }
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            "bios" => self.bus().bios_loaded,
            "disc" => self.bus().cdrom.has_disc() || self.loaded_exe.is_some(),
            "memcard1" => self.memory_card(0).is_some(),
            "memcard2" => self.memory_card(1).is_some(),
            _ => false,
        }
    }

    fn get_total_cycles(&self) -> u64 {
        self.total_cycles
    }

    fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger> {
        Some(self)
    }
}

impl emu_core::renderer::Renderer for Ps1System {
    fn get_frame(&self) -> &Frame {
        self.bus().gpu.get_frame()
    }

    fn clear(&mut self, color: u32) {
        self.bus_mut().gpu.clear(color);
    }

    fn reset(&mut self) {
        System::reset(self);
    }

    fn name(&self) -> &str {
        "PS1"
    }

    fn resize(&mut self, _width: u32, _height: u32) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::cpu_mips_r3000a::MemoryR3000A;

    /// Helper: encode a MIPS I-type instruction
    fn encode_i(opcode: u32, rs: u32, rt: u32, imm: u16) -> u32 {
        (opcode << 26) | (rs << 21) | (rt << 16) | (imm as u32)
    }

    /// Helper: encode a MIPS R-type instruction
    #[allow(dead_code)]
    fn encode_r(opcode: u32, rs: u32, rt: u32, rd: u32, _sa: u32, funct: u32) -> u32 {
        (opcode << 26) | (rs << 21) | (rt << 16) | (rd << 11) | (_sa << 6) | funct
    }

    /// Helper: encode a MIPS J-type instruction
    fn encode_j(opcode: u32, target: u32) -> u32 {
        (opcode << 26) | (target & 0x03FF_FFFF)
    }

    /// Write a word in LE to a byte slice at an offset
    fn write_le32(buf: &mut [u8], offset: usize, val: u32) {
        buf[offset] = val as u8;
        buf[offset + 1] = (val >> 8) as u8;
        buf[offset + 2] = (val >> 16) as u8;
        buf[offset + 3] = (val >> 24) as u8;
    }

    #[test]
    fn test_ps1_bios_boot_nop_loop() {
        let mut bios = vec![0u8; 512 * 1024];
        write_le32(&mut bios, 0, encode_j(2, 0xBFC00000 >> 2));

        let mut sys = Ps1System::new();
        sys.bus_mut().load_bios(&bios).unwrap();

        let result = sys.step_frame();
        assert!(result.is_ok(), "step_frame should succeed with BIOS loaded");

        let frame = result.unwrap();
        assert_eq!(frame.width, 320);
        assert_eq!(frame.height, 240);
    }

    #[test]
    fn test_ps1_bios_io_access() {
        let mut bios = vec![0u8; 512 * 1024];
        let mut off = 0usize;
        // LUI $t0, 0xBF80; ORI $t0, 0x1814; LUI $t1, 0; SW $t1, 0($t0) → GP1 reset
        write_le32(&mut bios, off, encode_i(0x0F, 0, 8, 0xBF80));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x0D, 8, 8, 0x1814));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x0F, 0, 9, 0x0000));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x2B, 8, 9, 0x0000));
        off += 4;
        // Read IRQ status
        write_le32(&mut bios, off, encode_i(0x0F, 0, 8, 0xBF80));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x0D, 8, 8, 0x1070));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x23, 8, 9, 0x0000));
        off += 4;
        // Write DMA control
        write_le32(&mut bios, off, encode_i(0x0F, 0, 8, 0xBF80));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x0D, 8, 8, 0x10F0));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x2B, 8, 0, 0x0000));
        off += 4;
        // Write RAM size register
        write_le32(&mut bios, off, encode_i(0x0F, 0, 8, 0xBF80));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x0D, 8, 8, 0x1060));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x0F, 0, 9, 0x0B88));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x2B, 8, 9, 0x0000));
        off += 4;
        // Write to RAM via KSEG0
        write_le32(&mut bios, off, encode_i(0x0F, 0, 8, 0x8000));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x2B, 8, 0, 0x0000));
        off += 4;
        // Loop
        write_le32(&mut bios, off, encode_j(2, (0xBFC00000 + off as u32) >> 2));
        off += 4;
        write_le32(&mut bios, off, 0);

        let mut sys = Ps1System::new();
        sys.bus_mut().load_bios(&bios).unwrap();
        let result = sys.step_frame();
        assert!(
            result.is_ok(),
            "step_frame with I/O access should not panic"
        );
    }

    #[test]
    fn test_ps1_expansion_and_unmapped_access() {
        let mut bios = vec![0u8; 512 * 1024];
        write_le32(&mut bios, 0, encode_i(0x0F, 0, 8, 0xBF00));
        write_le32(&mut bios, 4, encode_i(0x20, 8, 9, 0x0000));
        write_le32(&mut bios, 8, encode_i(0x0F, 0, 8, 0xBF80));
        write_le32(&mut bios, 0xC, encode_i(0x0D, 8, 8, 0x2000));
        write_le32(&mut bios, 0x10, encode_i(0x20, 8, 9, 0x0000));
        write_le32(&mut bios, 0x14, encode_j(2, 0xBFC00014 >> 2));
        write_le32(&mut bios, 0x18, 0);

        let mut sys = Ps1System::new();
        sys.bus_mut().load_bios(&bios).unwrap();
        let result = sys.step_frame();
        assert!(result.is_ok(), "unmapped access should not panic");
    }

    #[test]
    fn test_ps1_cdrom_probe() {
        let mut bios = vec![0u8; 512 * 1024];
        let mut off = 0usize;
        // Write to CD-ROM
        write_le32(&mut bios, off, encode_i(0x0F, 0, 8, 0xBF80));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x0D, 8, 8, 0x1800));
        off += 4;
        write_le32(&mut bios, off, encode_i(0x28, 8, 0, 0x0000));
        off += 4; // SB index=0
        write_le32(&mut bios, off, encode_i(0x0D, 0, 9, 0x0001));
        off += 4; // LI $t1, 1
        write_le32(&mut bios, off, encode_i(0x28, 8, 9, 0x0001));
        off += 4; // SB cmd=1
        write_le32(&mut bios, off, encode_i(0x20, 8, 10, 0x0001));
        off += 4; // LB resp
        write_le32(&mut bios, off, encode_j(2, (0xBFC00000 + off as u32) >> 2));
        off += 4;
        write_le32(&mut bios, off, 0);

        let mut sys = Ps1System::new();
        sys.bus_mut().load_bios(&bios).unwrap();
        let result = sys.step_frame();
        assert!(result.is_ok(), "CD-ROM probe should not panic");
    }

    #[test]
    fn test_ps1_no_bios_returns_error() {
        let mut sys = Ps1System::new();
        let result = sys.step_frame();
        assert!(result.is_err(), "step_frame without BIOS should error");
    }

    #[test]
    fn test_ps1_ram_mirrors() {
        let mut sys = Ps1System::new();
        let bus = sys.bus_mut();
        // Write to base RAM address
        bus.ram[0x1000] = 0xAB;
        bus.ram[0x1001] = 0xCD;
        bus.ram[0x1002] = 0xEF;
        bus.ram[0x1003] = 0x12;

        // Read from mirror at +2MB (0x00200000)
        assert_eq!(bus.read_byte(0x0020_1000), 0xAB);
        assert_eq!(bus.read_byte(0x0020_1001), 0xCD);
        // Read from mirror at +4MB (0x00400000)
        assert_eq!(bus.read_byte(0x0040_1000), 0xAB);
        // Read from mirror at +6MB (0x00600000)
        assert_eq!(bus.read_byte(0x0060_1000), 0xAB);

        // Halfword reads through mirror
        let hw = bus.read_halfword(0x0020_1000);
        assert_eq!(hw, 0xCDAB);

        // Word reads through mirror
        let w = bus.read_word(0x0020_1000);
        assert_eq!(w, 0x12EFCDAB);

        // Write through mirror and read from base
        bus.write_byte(0x0040_2000, 0x42);
        assert_eq!(bus.ram[0x2000], 0x42);
    }

    #[test]
    fn test_ps1_otc_dma() {
        let mut sys = Ps1System::new();
        let bus = sys.bus_mut();

        // Set up OTC DMA (channel 6) to clear an ordering table of 4 entries
        // starting at address 0x1000 (going backward)
        let base_addr: u32 = 0x100C; // Start at highest entry
        let word_count: u32 = 4;

        bus.dma.channels[6].base = base_addr;
        bus.dma.channels[6].block_control = word_count;
        bus.write_dpcr(0x0800_0000); // OTC master enable
        bus.write_chcr(6, (1 << 24) | (1 << 28)); // Start, trigger

        // Read back the OT entries
        let read_word = |bus: &Ps1Bus, addr: u32| -> u32 {
            let a = addr as usize;
            bus.ram[a] as u32
                | (bus.ram[a + 1] as u32) << 8
                | (bus.ram[a + 2] as u32) << 16
                | (bus.ram[a + 3] as u32) << 24
        };

        // First entry (highest addr 0x100C) points to 0x1008
        assert_eq!(read_word(bus, 0x100C), 0x0000_1008);
        // Second entry (0x1008) points to 0x1004
        assert_eq!(read_word(bus, 0x1008), 0x0000_1004);
        // Third entry (0x1004) points to 0x1000
        assert_eq!(read_word(bus, 0x1004), 0x0000_1000);
        // Last entry (0x1000) has end-of-list marker
        assert_eq!(read_word(bus, 0x1000), 0x00FF_FFFF);
    }

    #[test]
    fn test_ps1_audio_samples_generated() {
        let mut bios = vec![0u8; 512 * 1024];
        write_le32(&mut bios, 0, encode_j(2, 0xBFC00000 >> 2));

        let mut sys = Ps1System::new();
        sys.bus_mut().load_bios(&bios).unwrap();

        // Run one frame — generates SPU audio
        sys.step_frame().unwrap();

        // Get 735 stereo samples (standard for 44100 Hz at 60 fps)
        let samples = sys.get_audio_samples(735);
        assert_eq!(
            samples.len(),
            1470,
            "get_audio_samples(735) should return 1470 values (stereo)"
        );
    }

    #[test]
    fn smoke_graphics() {
        // test_roms/ps1/test.exe: CPU checks, then a blue screen with a green
        // centre box (red on failure) and "PASS" on the debug TTY.
        let exe = include_bytes!("../../../../test_roms/ps1/test.exe");
        let mut sys = Ps1System::new();
        sys.mount("disc", exe).unwrap();
        let mut frame = None;
        for _ in 0..3 {
            frame = Some(sys.step_frame().unwrap());
        }
        let frame = frame.unwrap();
        assert_eq!(sys.take_tty_output(), "PASS\n");
        assert_eq!((frame.width, frame.height), (320, 240));
        let px = |x: u32, y: u32| frame.pixels[(y * frame.width + x) as usize] & 0xFF_FFFF;
        assert_eq!(px(160, 112), 0x00FF00, "centre box should be green");
        assert_eq!(px(10, 10), 0x0000FF, "background should be blue");
    }

    #[test]
    fn test_save_state_round_trip_is_deterministic() {
        let exe = include_bytes!("../../../../test_roms/ps1/test.exe");
        let mut sys = Ps1System::new();
        sys.mount("disc", exe).unwrap();
        sys.step_frame().unwrap();
        // Through text, like a save-state file.
        let text = serde_json::to_string(&sys.save_state()).unwrap();

        let run = |sys: &mut Ps1System| {
            let mut out = Vec::new();
            for _ in 0..2 {
                out.push(sys.step_frame().unwrap().pixels);
            }
            (out, sys.get_total_cycles(), sys.cpu.pc, sys.vram().to_vec())
        };
        let first = run(&mut sys);
        let state: Value = serde_json::from_str(&text).unwrap();
        sys.load_state(&state).unwrap();
        let second = run(&mut sys);
        assert!(first == second, "replay after load_state must be identical");
    }

    #[test]
    fn test_load_state_rejects_other_systems() {
        let mut sys = Ps1System::new();
        let bad = serde_json::json!({ "system": "nes", "version": 1 });
        assert!(sys.load_state(&bad).is_err());
        let mut state = sys.save_state();
        state["version"] = serde_json::json!(999);
        assert!(sys.load_state(&state).is_err());
    }

    #[test]
    fn test_load_state_keeps_memory_card_contents() {
        let mut sys = Ps1System::new();
        let state = sys.save_state();
        // Data written to the card after the state was saved survives a load.
        let mut image = memcard::MemoryCard::formatted().image().to_vec();
        image[0x2000] = 0xAB;
        sys.set_memory_card(0, Some(memcard::MemoryCard::from_image(&image)));
        sys.load_state(&state).unwrap();
        assert_eq!(sys.memory_card(0).unwrap().image()[0x2000], 0xAB);
    }

    #[test]
    fn test_dicr_master_flag_counts_leftover_flags() {
        let mut sys = Ps1System::new();
        let bus = sys.bus_mut();
        // Flags of channels 2/3 left set by the BIOS, everything disabled.
        bus.dma.interrupt = 0b0000_1100 << 24;
        assert_eq!(bus.io_read_word(0x1F80_10F4), 0x0C00_0000);
        // Setting the master enable raises IRQ3, whichever channel is enabled.
        bus.irq.status = 0;
        bus.io_write_word(0x1F80_10F4, (1 << 23) | (1 << 20));
        assert_eq!(bus.io_read_word(0x1F80_10F4), 0x8C90_0000);
        assert_ne!(bus.irq.status & crate::irq::IRQ_DMA, 0);
        // Enabling channel 3 as well is no new edge.
        bus.irq.status = 0;
        bus.io_write_word(0x1F80_10F4, (1 << 23) | (1 << 20) | (1 << 19));
        assert_eq!(bus.irq.status & crate::irq::IRQ_DMA, 0);
        // Acknowledging the flags brings bit 31 down again.
        bus.io_write_word(0x1F80_10F4, (0x0C << 24) | (1 << 23) | (1 << 20));
        assert_eq!(bus.io_read_word(0x1F80_10F4), 0x0090_0000);
    }

    #[test]
    fn test_gp0_interrupt_request() {
        let mut sys = Ps1System::new();
        let bus = sys.bus_mut();
        bus.io_write_word(0x1F80_1810, 0x1F00_0000);
        bus.add_cycles(1000);
        assert_ne!(bus.io_read_word(0x1F80_1814) & (1 << 24), 0);
        assert_ne!(bus.irq.status & crate::irq::IRQ_GPU, 0);
        // GP1(02h) acknowledges it in the GPU.
        bus.io_write_word(0x1F80_1814, 0x0200_0000);
        assert_eq!(bus.io_read_word(0x1F80_1814) & (1 << 24), 0);
    }

    #[test]
    fn test_dma_registers_byte_access() {
        let mut sys = Ps1System::new();
        let bus = sys.bus_mut();
        bus.io_write_word(0x1F80_10F4, 0x009A_0000);
        // libcd: LBU/SB on 1F8010F6h to clear the channel 3 enable.
        assert_eq!(bus.io_read_byte(0x1F80_10F6), 0x9A);
        bus.io_write_byte(0x1F80_10F6, 0x92);
        assert_eq!(bus.dma.interrupt & 0x00FF_0000, 0x0092_0000);
        assert_eq!(bus.io_read_halfword(0x1F80_10F6), 0x0092);
    }

    #[test]
    fn test_ps1_frame_timing_ntsc() {
        // BIOS: infinite loop. One step_frame ends at VBlank start; the
        // distance between two VBlanks is one NTSC field: 263 lines of 3412.5
        // video clocks at 53.693175 MHz.
        let mut bios = vec![0u8; 512 * 1024];
        write_le32(&mut bios, 0, encode_j(2, 0xBFC00000 >> 2));
        let mut sys = Ps1System::new();
        sys.bus_mut().load_bios(&bios).unwrap();
        sys.step_frame().unwrap();
        let start = sys.get_total_cycles();
        sys.step_frame().unwrap();
        let frame = sys.get_total_cycles() - start;
        let expected = 263 * 6825 * 451_584 / (2 * 715_909);
        assert!(
            frame.abs_diff(expected) <= bus::SYNC_INTERVAL as u64 + 4,
            "frame = {frame} cycles, expected about {expected}"
        );
        assert_ne!(sys.bus().irq.status & crate::irq::IRQ_VBLANK, 0);
    }

    #[test]
    fn test_video_clock_follows_the_bios_region() {
        let frame_cycles = |version: &[u8]| {
            let mut bios = vec![0u8; 512 * 1024];
            write_le32(&mut bios, 0, encode_j(2, 0xBFC00000 >> 2));
            bios[0x7FF32..0x7FF32 + version.len()].copy_from_slice(version);
            let mut sys = Ps1System::new();
            sys.bus_mut().load_bios(&bios).unwrap();
            System::reset(&mut sys);
            sys.step_frame().unwrap();
            let start = sys.get_total_cycles();
            sys.step_frame().unwrap();
            sys.get_total_cycles() - start
        };
        let near = |cycles: u64, expected: u64| {
            cycles.abs_diff(expected) <= 2 * u64::from(bus::SYNC_INTERVAL)
        };
        let american = frame_cycles(b"System ROM Version 2.2 12/04/95 A");
        assert!(near(american, 566_116), "{american}");
        let european = frame_cycles(b"System ROM Version 2.2 12/04/95 E");
        assert!(near(european, 571_328), "{european}");
    }

    #[test]
    fn test_ps1_timer1_counts_hblanks_per_frame() {
        let mut bios = vec![0u8; 512 * 1024];
        write_le32(&mut bios, 0, encode_j(2, 0xBFC00000 >> 2));
        let mut sys = Ps1System::new();
        sys.bus_mut().load_bios(&bios).unwrap();
        sys.step_frame().unwrap();
        // Timer 1 clocked by HBlank
        sys.bus_mut().timers.write(0x14, 1 << 8);
        sys.step_frame().unwrap();
        let lines = sys.bus_mut().timers.read(0x10);
        assert!((262..=264).contains(&lines), "hblanks per frame = {lines}");
    }
}
