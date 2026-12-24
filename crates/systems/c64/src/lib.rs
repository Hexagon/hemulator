//! Commodore 64 emulation
//!
//! All chips are emulated in step with the clock cycle:
//!
//! - **CPU**: MOS 6510 ([`emu_core::cpu_6502`]) with its processor port
//! - **[`vic`]**: VIC-II video, NTSC and PAL
//! - **SID**: 6581 or 8580 sound ([`emu_core::apu::mos_6581`])
//! - **CIA 1 and 2**: 6526 or 8521 ([`emu_core::mos_6526`])
//! - **[`memory`]**: the PLA's memory map
//! - **[`datasette`]**: tapes (TAP, WAV)
//! - **1541 disk drive** with its own processor
//!   ([`emu_core::commodore::drive_1541`])
//!
//! The KERNAL, BASIC and character ROMs and the drive's ROM are not included.

mod autostart;
pub mod cartridge;
pub mod controller;
pub mod datasette;
mod debugger;
pub mod expansion;
mod hardware;
pub mod keyboard;
pub mod media;
pub mod memory;
pub mod vic;

use autostart::{Autostart, Device};
use cartridge::Cartridge;
use controller::ControlPort;
use emu_core::apu::mos_6581::Model as SidModel;
use emu_core::cassette::CassetteError;
use emu_core::commodore::disk::{Disk, DiskError};
use emu_core::commodore::drive_1541::{self, Drive1541};
use emu_core::commodore::t64;
use emu_core::cpu_6502::{Cpu6502, Registers6502};
use emu_core::media::SaveFile;
use emu_core::mos_6526::Revision;
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::{types::Frame, MountPointInfo, System};
use hardware::{C64Bus, Hardware, Roms};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use thiserror::Error;
use vic::Chip;

pub use debugger::DebugInfo;
pub use expansion::ExpansionKind;
pub use hardware::Parts;

const SAVE_RAM: &str = "SaveRam";
const SAVE_STATE_VERSION: u64 = 2;

#[derive(Debug, Error)]
pub enum C64Error {
    #[error("Invalid ROM size: {0} bytes (expected {1})")]
    InvalidRom(usize, usize),
    #[error("Invalid program file")]
    InvalidProgram,
    #[error(transparent)]
    InvalidCartridge(#[from] cartridge::CrtError),
    #[error("Invalid disk: {0}")]
    InvalidDisk(DiskError),
    #[error("Invalid tape: {0}")]
    InvalidTape(CassetteError),
    #[error("Invalid mount point: {0}")]
    InvalidMountPoint(String),
    #[error("The cartridge cannot save anything")]
    NoSaves,
}

/// Machine variant
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Model {
    /// The original ("breadbin"), PAL
    #[default]
    C64Pal,
    C64Ntsc,
    /// The flat C64C with later chips, PAL
    C64cPal,
    C64cNtsc,
    /// First NTSC machines, with 262 lines of 64 cycles
    C64OldNtsc,
}

impl emu_core::options::OptionValue for Model {
    fn choices() -> Vec<Self> {
        Self::ALL.into()
    }

    fn label(self) -> String {
        self.name().into()
    }
}

impl Model {
    pub const ALL: [Self; 5] = [
        Self::C64Pal,
        Self::C64Ntsc,
        Self::C64cPal,
        Self::C64cNtsc,
        Self::C64OldNtsc,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::C64Pal => "C64 (PAL)",
            Self::C64Ntsc => "C64 (NTSC)",
            Self::C64cPal => "C64C (PAL)",
            Self::C64cNtsc => "C64C (NTSC)",
            Self::C64OldNtsc => "C64 (early NTSC)",
        }
    }

    pub fn is_pal(self) -> bool {
        self.parts().vic.is_pal()
    }

    pub fn parts(self) -> Parts {
        let (vic, new) = match self {
            Self::C64Pal => (Chip::Mos6569, false),
            Self::C64Ntsc => (Chip::Mos6567, false),
            Self::C64cPal => (Chip::Mos8565, true),
            Self::C64cNtsc => (Chip::Mos8562, true),
            Self::C64OldNtsc => (Chip::Mos6567R56A, false),
        };
        Parts {
            vic,
            sid: if new {
                SidModel::Mos8580
            } else {
                SidModel::Mos6581
            },
            cia: if new {
                Revision::Mos6526A
            } else {
                Revision::Mos6526
            },
            mains_hz: if vic.is_pal() { 50 } else { 60 },
        }
    }
}

/// Commodore 64
pub struct C64System {
    cpu: Cpu6502<C64Bus>,
    model: Model,
    autostart: Autostart,
    /// Program to start, as a PRG file
    program: Option<Vec<u8>>,
    /// Disk that waits for a drive, which needs its ROM
    spare_disk: Option<Disk>,
    /// Changed disk and tape, to be saved
    modified_disk: Option<Vec<u8>>,
    modified_tape: Option<Vec<u8>>,
    /// What games have saved on the cartridge
    save_file: SaveFile,
    /// A disk has been in the drive since the machine was switched on.
    disk_used: bool,
    instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

impl Default for C64System {
    fn default() -> Self {
        Self::new()
    }
}

impl C64System {
    pub fn new() -> Self {
        Self::with_model(Model::default())
    }

    pub fn with_model(model: Model) -> Self {
        let roms = Roms {
            basic: Vec::new(),
            kernal: Vec::new(),
            characters: vec![0; 0x1000],
        };
        let hardware = Hardware::new(model.parts(), roms);
        let mut system = Self {
            cpu: Cpu6502::new(C64Bus::new(hardware)),
            model,
            autostart: Autostart::default(),
            program: None,
            spare_disk: None,
            modified_disk: None,
            modified_tape: None,
            save_file: SaveFile::default(),
            disk_used: false,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        };
        system.reset();
        system
    }

    pub fn model(&self) -> Model {
        self.model
    }

    /// Switch to another machine, keeping the ROMs and the mounted media.
    pub fn set_model(&mut self, model: Model) {
        self.model = model;
        self.set_parts(model.parts());
    }

    /// Build the machine from other chips than its model has, and switch it
    /// on.
    pub fn set_parts(&mut self, parts: Parts) {
        let old = self.cpu.memory.hardware_mut();
        let mut hardware = Hardware::new(parts, Roms::default());
        hardware.cartridge = old.cartridge.take();
        hardware.set_expansion(old.expansion());
        hardware.restore_media(old);
        *old = hardware;
        self.reset();
    }

    /// Memory expansion in the expansion port
    pub fn expansion(&self) -> ExpansionKind {
        self.cpu.memory.hardware().expansion()
    }

    /// Plug in a memory expansion, with the power off.
    pub fn set_expansion(&mut self, kind: ExpansionKind) {
        self.hardware_mut().set_expansion(kind);
        self.power_cycle();
    }

    /// Whether the cartridge has a freeze button
    pub fn has_freeze_button(&self) -> bool {
        let hardware = self.cpu.memory.hardware();
        let cartridge = hardware.cartridge.as_ref();
        cartridge.is_some_and(Cartridge::has_freeze_button)
    }

    /// Press the freeze button of the cartridge.
    pub fn press_freeze(&mut self) {
        if let Some(cartridge) = &mut self.hardware_mut().cartridge {
            cartridge.press_freeze();
        }
    }

    /// Take the ROMs of another machine.
    pub fn take_roms(&mut self, other: &mut Self) {
        let clock = self.model.parts().clock();
        let old = other.hardware_mut();
        let new = self.hardware_mut();
        new.roms = std::mem::take(&mut old.roms);
        if new.roms.characters.is_empty() {
            new.roms.characters = vec![0; 0x1000];
        }
        new.drive = old.drive.take().map(|mut drive| {
            drive.eject();
            drive.set_host_clock(clock);
            drive
        });
        self.power_cycle();
    }

    /// Whether the program waits for a line of text, as BASIC does
    pub fn is_waiting_for_text(&self) -> bool {
        // KERNAL's input loop, which leaves the cursor blinking
        let hardware = self.cpu.memory.hardware();
        !hardware.roms.kernal.is_empty()
            && self.autostart.is_done()
            && hardware.ram[0xCC] == 0
            && (0xE5CA..=0xE5D5).contains(&self.cpu.pc)
    }

    /// Whether the ROMs that most programs need are there
    pub fn has_system_roms(&self) -> bool {
        let hardware = self.cpu.memory.hardware();
        let has_characters = hardware.roms.characters.iter().any(|&b| b != 0);
        !hardware.roms.kernal.is_empty() && !hardware.roms.basic.is_empty() && has_characters
    }

    fn hardware_mut(&mut self) -> &mut Hardware {
        self.cpu.memory.hardware_mut()
    }

    /// Frame size in pixels
    pub fn resolution(&self) -> (usize, usize) {
        let lines = self.model.parts().vic.visible_lines().1;
        (vic::FRAME_WIDTH, lines)
    }

    /// Get mono audio samples (44.1 kHz)
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.hardware_mut().sid.take_samples(count)
    }

    /// Set a joystick (port 0 is control port 2, which most games use, and
    /// port 1 is control port 1): bit 0 up, 1 down, 2 left, 3 right, 4 fire.
    pub fn set_controller(&mut self, port: usize, state: u8) {
        let hardware = self.hardware_mut();
        if let Some(port) = hardware.inputs.ports.iter_mut().rev().nth(port) {
            port.switches = state & 0x1F;
        }
        hardware.update_inputs();
    }

    fn cartridge_saves(&self) -> Option<Vec<u8>> {
        self.cpu.memory.hardware().cartridge.as_ref()?.save_data()
    }

    /// The controller in control port 1 or 2 (`port` 0 or 1)
    pub fn control_port(&self, port: usize) -> ControlPort {
        self.cpu.memory.hardware().inputs.ports[port & 1].clone()
    }

    /// Plug something into a control port, move it or press its buttons.
    pub fn set_control_port(&mut self, port: usize, controller: ControlPort) {
        let hardware = self.hardware_mut();
        hardware.inputs.ports[port & 1] = controller;
        hardware.update_inputs();
    }

    /// Press or release a key of the matrix.
    pub fn set_key(&mut self, column: u8, row: u8, pressed: bool) {
        let hardware = self.hardware_mut();
        hardware.inputs.set_key(column, row, pressed);
        hardware.update_inputs();
    }

    /// Press or release the key that belongs to a key of the host's keyboard,
    /// given by its USB HID usage (the SDL scancode).
    pub fn key_event(&mut self, usage: u32, pressed: bool) {
        let hardware = self.hardware_mut();
        hardware.inputs.key_event(usage, pressed);
        hardware.update_inputs();
        if pressed && usage == keyboard::RUN_STOP {
            self.autostart.cancel_commands();
        }
    }

    pub fn release_all_keys(&mut self) {
        let hardware = self.hardware_mut();
        hardware.inputs.release_all_keys();
        hardware.update_inputs();
    }

    /// Let test programs report their result by writing it to $D7FF. The
    /// first value written is returned by [`C64System::debug_register`].
    pub fn enable_debug_register(&mut self) {
        self.hardware_mut().debug_register = Some(None);
    }

    pub fn debug_register(&self) -> Option<u8> {
        self.cpu.memory.hardware().debug_register.flatten()
    }

    /// Color index of every pixel of the last frame
    pub fn frame_colors(&self) -> Vec<u8> {
        self.cpu.memory.hardware().vic.frame().to_vec()
    }

    emu_core::impl_instruction_tracer_methods!();
    emu_core::impl_breakpoint_methods!();

    /// Get the breakpoint manager
    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }

    /// Check if the current PC is at a breakpoint
    pub fn check_breakpoint(&self) -> Option<u32> {
        let pc = self.cpu.pc as u32;
        self.breakpoint_manager
            .should_break_execute(pc)
            .then_some(pc)
    }

    /// Put a PRG or P00 file into memory as soon as BASIC is ready, and run
    /// it. The machine is not reset.
    pub fn run_program(&mut self, data: &[u8]) -> Result<(), C64Error> {
        let program = extract_program(data)?;
        self.autostart = Autostart::program(&program);
        self.program = Some(program);
        Ok(())
    }

    /// Choose what to do once BASIC is ready.
    fn prepare_autostart(&mut self) {
        let hardware = self.cpu.memory.hardware();
        self.autostart = if hardware.cartridge.is_some() {
            Autostart::default()
        } else if let Some(program) = &self.program {
            Autostart::program(program)
        } else if hardware.drive.as_ref().is_some_and(|d| d.has_disk()) {
            Autostart::load(Device::Disk)
        } else if let Some(program) = self.spare_disk.as_ref().and_then(first_program) {
            Autostart::program(&program)
        } else if hardware.datasette.has_program() {
            Autostart::load(Device::Tape)
        } else {
            Autostart::default()
        };
    }

    /// The disk drive, if its ROM is there
    pub fn drive(&mut self) -> Option<&mut Drive1541> {
        self.hardware_mut().drive.as_deref_mut()
    }

    /// Insert a disk. A disk that takes the place of another one does not
    /// disturb the running program.
    fn insert_disk(&mut self, disk: Disk) {
        self.modified_disk = None;
        match self.drive() {
            Some(drive) => drive.insert(disk),
            None => self.spare_disk = Some(disk),
        }
    }

    fn set_drive_rom(&mut self, rom: &[u8]) -> Result<(), C64Error> {
        let rom = rom
            .try_into()
            .map_err(|_| C64Error::InvalidRom(rom.len(), drive_1541::ROM_SIZE))?;
        let clock = self.model.parts().clock();
        let mut drive = Box::new(Drive1541::new(rom, 8, clock));
        if let Some(disk) = self.remove_disk() {
            drive.insert(disk);
        }
        self.hardware_mut().drive = Some(drive);
        Ok(())
    }

    fn remove_disk(&mut self) -> Option<Disk> {
        let spare = self.spare_disk.take();
        self.drive().and_then(Drive1541::eject).or(spare)
    }

    /// Note changes of the disk and the tape, once writing has ended.
    fn collect_modified_media(&mut self) {
        let hardware = self.cpu.memory.hardware_mut();
        if let Some(drive) = &mut hardware.drive {
            let idle = !drive.is_motor_on();
            if let Some(disk) = drive.disk().filter(|d| idle && d.is_modified()) {
                self.modified_disk = Some(disk.to_bytes());
                disk.mark_saved();
            }
        }
        if let Some(tape) = hardware.datasette.modified() {
            self.modified_tape = Some(tape.to_vec());
            hardware.datasette.mark_saved();
        }
    }

    /// Execute one instruction. At the start of a frame this also types what
    /// an automatic start needs. Returns whether a frame has ended.
    pub fn step_program(&mut self) -> bool {
        let frame = self.cpu.memory.hardware().vic.frames();
        if self.instruction_tracer.is_enabled() {
            self.trace_instruction();
        }
        self.cpu.step_with_interrupts();
        let ended = self.cpu.memory.hardware().vic.frames() != frame;
        if ended {
            self.cpu.memory.hardware_mut().synchronize();
            if !self.autostart.is_done() {
                self.autostart.update(self.cpu.memory.hardware_mut());
            }
            self.collect_modified_media();
        }
        ended
    }

    /// Run until the VIC has finished a frame.
    pub fn run_frame(&mut self) {
        while !self.step_program() {}
    }

    /// Registers in one line, for test tools
    pub fn describe_cpu(&self) -> String {
        let cpu = &self.cpu;
        format!(
            "PC={:04X} A={:02X} X={:02X} Y={:02X} SP={:02X} P={:02X}{}",
            cpu.pc,
            cpu.a,
            cpu.x,
            cpu.y,
            cpu.sp,
            cpu.status,
            if cpu.jammed { " jammed" } else { "" }
        )
    }

    /// Power cycle, as opposed to the reset button.
    pub fn power_cycle(&mut self) {
        self.hardware_mut().power_on();
        self.reset();
    }
}

fn check_rom(data: &[u8], size: usize) -> Result<Vec<u8>, C64Error> {
    if data.len() == size {
        Ok(data.to_vec())
    } else {
        Err(C64Error::InvalidRom(data.len(), size))
    }
}

/// Get a PRG file out of the other kinds of files.
fn extract_program(data: &[u8]) -> Result<Vec<u8>, C64Error> {
    // P00 files wrap a PRG with a 26-byte header. It begins like that of a T64.
    let data = if let Some(rest) = data.strip_prefix(b"C64File\0") {
        rest.get(18..).unwrap_or(&[])
    } else if let Some(entries) = t64::read(data) {
        let first = entries.into_iter().next();
        return first.map(|e| e.program).ok_or(C64Error::InvalidProgram);
    } else {
        data
    };
    if data.len() > 2 {
        Ok(data.to_vec())
    } else {
        Err(C64Error::InvalidProgram)
    }
}

/// What LOAD"*",8 would load
fn first_program(disk: &Disk) -> Option<Vec<u8>> {
    let files = disk.directory();
    let entry = files.iter().find(|f| f.kind == 2)?;
    disk.read_file(entry).filter(|data| data.len() > 2)
}

impl System for C64System {
    type Error = C64Error;

    fn frame_rate_hz(&self) -> f64 {
        let parts = self.model.parts();
        let cycles = parts.vic.cycles_per_line() as f64 * parts.vic.lines() as f64;
        parts.clock() as f64 / cycles
    }

    fn pixel_aspect(&self, _frame: &Frame) -> f64 {
        use emu_core::apu::TimingMode;

        // The VIC draws 8 pixels in a CPU cycle
        let (cpu_hz, timing) = if self.model.is_pal() {
            (985_248.0, TimingMode::Pal)
        } else {
            (1_022_727.0, TimingMode::Ntsc)
        };
        emu_core::pixel_aspect::television(cpu_hz * 8.0, timing)
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        let hardware = self.cpu.memory.hardware();
        let parts = hardware.parts();
        EmulationInfo::new(vec![
            C::processor("CPU", "MOS 6510", Interpreter),
            C::lle("Video", "VIC-II"),
            C::lle(
                "Audio",
                match parts.sid {
                    SidModel::Mos6581 => "SID 6581",
                    SidModel::Mos8580 => "SID 8580",
                },
            ),
            C::lle("I/O, timers", "CIA 6526 x2"),
            match hardware.drive {
                Some(_) => C::lle("Disk drive", "1541"),
                None => C::hle("Disk drive", "1541")
                    .with_note("ROM missing, only starts the first program of a disk"),
            },
            C::firmware("KERNAL", "KERNAL ROM", !hardware.roms.kernal.is_empty()),
            C::firmware("BASIC", "BASIC ROM", !hardware.roms.basic.is_empty()),
        ])
    }

    fn reset(&mut self) {
        self.hardware_mut().reset();
        self.cpu.reset();
        self.prepare_autostart();
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        loop {
            let pc = self.cpu.pc as u32;
            if self.breakpoint_manager.stops_at(pc) || self.step_program() {
                break;
            }
        }
        let hardware = self.cpu.memory.hardware();
        let pixels = hardware.vic.frame();
        Ok(Frame {
            pixels: pixels
                .iter()
                .map(|&c| vic::PALETTE[c as usize & 15])
                .collect(),
            width: vic::FRAME_WIDTH as u32,
            height: (pixels.len() / vic::FRAME_WIDTH) as u32,
        })
    }

    fn save_state(&self) -> Value {
        serde_json::json!({
            "version": SAVE_STATE_VERSION,
            "system": "c64",
            "model": self.model,
            "cpu": self.cpu.registers(),
            "hardware": *self.cpu.memory.hardware(),
        })
    }

    fn load_state(&mut self, v: &Value) -> Result<(), serde_json::Error> {
        use serde::de::Error;
        if v["system"] != "c64" || v["version"] != SAVE_STATE_VERSION {
            return Err(serde_json::Error::custom(
                "not a save state for this version of the C64",
            ));
        }
        let cpu = Registers6502::deserialize(&v["cpu"])?;
        let model = Model::deserialize(&v["model"])?;
        let mut hardware = Hardware::deserialize(&v["hardware"])?;
        let current = self.hardware_mut();
        hardware.restore_media(current);
        *current = hardware;
        self.model = model;
        self.autostart = Autostart::default();
        self.cpu.set_registers(cpu);
        Ok(())
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        vec![
            MachineOption::new("model", "Model", self.model()).restarts(),
            MachineOption::new("expansion", "Memory expansion", self.expansion()).restarts(),
            MachineOption::new("port1", "Control port 1", self.control_port(0).kind()).per_game(),
            MachineOption::new("port2", "Control port 2", self.control_port(1).kind()).per_game(),
        ]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        match id {
            "model" => {
                let model = parse(id, value)?;
                if model != self.model() {
                    self.set_model(model);
                }
            }
            "expansion" => {
                let expansion = parse(id, value)?;
                if expansion != self.expansion() {
                    self.set_expansion(expansion);
                }
            }
            "port1" | "port2" => {
                let port = (id == "port2") as usize;
                let mut controller = self.control_port(port);
                controller.set_kind(parse(id, value)?);
                self.set_control_port(port, controller);
            }
            _ => return Err(OptionError::unknown_option(id)),
        }
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        let point = |id: &str, name: &str, extensions: &[&str]| MountPointInfo {
            id: id.to_string(),
            name: name.to_string(),
            extensions: extensions.iter().map(|e| e.to_string()).collect(),
            required: false,
        };
        vec![
            point("Program", "Program", &["prg", "p00", "t64"]),
            point("Disk", "Disk (drive 8)", &["d64", "g64"]),
            point("Tape", "Tape", &["tap", "wav"]),
            point("Cartridge", "Cartridge", &["crt", "bin"]),
            point(SAVE_RAM, "Cartridge saves", &["srm", "sav", "bin"]),
            point("KERNAL", "KERNAL ROM", &["rom", "bin"]),
            point("BASIC", "BASIC ROM", &["rom", "bin"]),
            point("Characters", "Character ROM", &["rom", "bin"]),
            point("Drive", "1541 ROM", &["rom", "bin"]),
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        match mount_point_id {
            "Program" => {
                self.program = Some(extract_program(data)?);
            }
            "Disk" => {
                let disk = Disk::load(data).map_err(C64Error::InvalidDisk)?;
                let swapped = self.disk_used;
                self.insert_disk(disk);
                self.disk_used = true;
                if swapped {
                    return Ok(());
                }
            }
            "Tape" => {
                let datasette = &mut self.hardware_mut().datasette;
                let swapped = datasette.has_tape();
                datasette.insert(data).map_err(C64Error::InvalidTape)?;
                self.modified_tape = None;
                if swapped || data.is_empty() {
                    return Ok(());
                }
            }
            "Drive" => self.set_drive_rom(data)?,
            "Cartridge" => {
                let cartridge = match Cartridge::from_crt(data) {
                    Err(cartridge::CrtError::NotCrt) => Cartridge::from_rom(data)?,
                    result => result?,
                };
                self.hardware_mut().cartridge = Some(cartridge);
                self.save_file.detach();
            }
            SAVE_RAM => {
                let mut saves = self.cartridge_saves().ok_or(C64Error::NoSaves)?;
                self.save_file.attach(&mut saves, data);
                if let Some(cartridge) = &mut self.hardware_mut().cartridge {
                    cartridge.load_save_data(&saves);
                }
                return Ok(());
            }
            "KERNAL" => {
                let kernal = match data.len() {
                    0x4000 => {
                        // Both ROMs in one chip, as in later machines
                        self.hardware_mut().roms.basic = data[..0x2000].to_vec();
                        &data[0x2000..]
                    }
                    _ => data,
                };
                self.hardware_mut().roms.kernal = check_rom(kernal, 0x2000)?;
            }
            "BASIC" => self.hardware_mut().roms.basic = check_rom(data, 0x2000)?,
            "Characters" => self.hardware_mut().roms.characters = check_rom(data, 0x1000)?,
            other => return Err(C64Error::InvalidMountPoint(other.to_string())),
        }
        self.power_cycle();
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        match mount_point_id {
            "Program" => {
                self.program = None;
            }
            "Disk" => {
                self.remove_disk();
                self.modified_disk = None;
                return Ok(());
            }
            "Tape" => {
                self.hardware_mut().datasette.eject();
                self.modified_tape = None;
                return Ok(());
            }
            "Drive" => {
                self.spare_disk = self.remove_disk();
                self.hardware_mut().drive = None;
            }
            "Cartridge" => {
                self.hardware_mut().cartridge = None;
                self.save_file.detach();
            }
            SAVE_RAM => {
                self.save_file.detach();
                return Ok(());
            }
            "KERNAL" => self.hardware_mut().roms.kernal = Vec::new(),
            "BASIC" => self.hardware_mut().roms.basic = Vec::new(),
            "Characters" => self.hardware_mut().roms.characters = vec![0; 0x1000],
            other => return Err(C64Error::InvalidMountPoint(other.to_string())),
        }
        self.power_cycle();
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        let hardware = self.cpu.memory.hardware();
        match mount_point_id {
            "Program" => self.program.is_some(),
            "Disk" => {
                self.spare_disk.is_some() || hardware.drive.as_ref().is_some_and(|d| d.has_disk())
            }
            "Tape" => hardware.datasette.has_tape(),
            "Drive" => hardware.drive.is_some(),
            "Cartridge" => hardware.cartridge.is_some(),
            SAVE_RAM => self.save_file.is_attached(),
            "KERNAL" => !hardware.roms.kernal.is_empty(),
            "BASIC" => !hardware.roms.basic.is_empty(),
            "Characters" => hardware.roms.characters.iter().any(|&b| b != 0),
            _ => false,
        }
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        self.cartridge_saves().map(|_| SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        match mount_point_id {
            SAVE_RAM => self
                .cartridge_saves()
                .filter(|saves| self.save_file.is_outdated(saves))
                .map(Cow::Owned),
            "Disk" => self.modified_disk.as_deref().map(Cow::Borrowed),
            "Tape" => self.modified_tape.as_deref().map(Cow::Borrowed),
            _ => None,
        }
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        match mount_point_id {
            SAVE_RAM => {
                if let Some(saves) = self.cartridge_saves() {
                    self.save_file.mark_saved(&saves);
                }
            }
            "Disk" => self.modified_disk = None,
            "Tape" => self.modified_tape = None,
            _ => {}
        }
    }

    fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger> {
        Some(self)
    }

    fn get_total_cycles(&self) -> u64 {
        self.cpu.memory.hardware().cycles
    }
}

#[cfg(test)]
mod tests;
