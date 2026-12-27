//! The machine: CPU, bus and the interface to the frontend

use crate::autostart::Autostart;
use crate::bios::{BuiltIn, MAIN_SIZE, SUB_SIZE};
use crate::bus::{buttons, Bus, CPU_HZ};
use crate::cartridge::{Cartridge, Mapper};
use crate::disk::{self, Wiring};
use crate::mouse::Mouse;
use crate::Region;
use emu_core::apu::TimingMode;
use emu_core::cassette::{Cassette, CassetteError};
use emu_core::cpu_z80::CpuZ80;
use emu_core::debug::Debugger;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::options::{parse, MachineOption, OptionError, OptionValue};
use emu_core::rtc_mc146818::RtcDateTime;
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use serde::de::Error as _;
use serde::Deserialize;
use serde_json::Value;
use std::borrow::Cow;
use thiserror::Error;

/// Save file of the cartridge with a battery
const SAVE_RAM: &str = "SaveRam";
/// Settings in the RAM of the clock
const CLOCK_RAM: &str = "ClockRam";
/// A byte for each of its half bytes
pub const CLOCK_RAM_SIZE: usize = 26;
const CARTRIDGES: [&str; 2] = ["Cartridge", "Cartridge2"];
const TAPE: &str = "Tape";
const DISKS: [&str; 2] = ["DiskA", "DiskB"];
const DISK_ROM: &str = "DiskROM";
const BIOS: &str = "BIOS";
const SUB_ROM: &str = "SubROM";

/// Most memory that a mapper with 16 KB banks reaches
const MAX_ROM: usize = 0x40_0000;

#[derive(Debug, Error)]
pub enum MsxError {
    #[error("Invalid mount point")]
    InvalidMountPoint,
    #[error("The file is empty or too large for a cartridge")]
    CartridgeSize,
    #[error("The {name} must have {} KB", .size / 1024)]
    BiosSize { name: &'static str, size: usize },
    #[error("Invalid tape: {0}")]
    InvalidTape(#[from] CassetteError),
    #[error("The file is empty or too large for a disk with 720 KB")]
    DiskSize,
    #[error("No cartridge with a battery is inserted")]
    NoSaveRam,
}

/// Machine to emulate
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Model {
    #[default]
    Msx,
    Msx2,
}

impl Model {
    fn id(self) -> &'static str {
        match self {
            Self::Msx => "msx",
            Self::Msx2 => "msx2",
        }
    }
}

/// What is in the second slot, as long as no file is
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SecondSlot {
    Empty,
    SoundCartridge,
    FmPac,
}

impl OptionValue for SecondSlot {
    fn choices() -> Vec<Self> {
        vec![Self::Empty, Self::SoundCartridge, Self::FmPac]
    }

    fn label(self) -> String {
        match self {
            Self::Empty => "Empty",
            Self::SoundCartridge => "Konami Sound Cartridge (SCC-I, 128 KB)",
            Self::FmPac => "FM-PAC (MSX-MUSIC, 8 KB save RAM)",
        }
        .into()
    }
}

/// Joystick port with a mouse
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MousePort {
    None,
    One,
    Two,
}

impl OptionValue for MousePort {
    fn choices() -> Vec<Self> {
        vec![Self::None, Self::One, Self::Two]
    }

    fn label(self) -> String {
        match self {
            Self::None => "Not connected",
            Self::One => "In joystick port 1",
            Self::Two => "In joystick port 2",
        }
        .into()
    }
}

/// Disk drives that are connected
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drives {
    None,
    One,
    Two,
}

impl OptionValue for Drives {
    fn choices() -> Vec<Self> {
        vec![Self::None, Self::One, Self::Two]
    }

    fn label(self) -> String {
        match self {
            Self::None => "None",
            Self::One => "One",
            Self::Two => "Two",
        }
        .into()
    }
}

/// MSX or MSX2 computer
pub struct MsxSystem {
    pub(crate) cpu: CpuZ80<Bus>,
    model: Model,
    region: Region,
    /// The cartridges come from files
    files: [bool; 2],
    /// Mappers that the user has chosen
    mappers: [Option<Mapper>; 2],
    second_slot: SecondSlot,
    /// Built-in ROM that the user has chosen
    built_in: Option<BuiltIn>,
    mouse: MousePort,
    drives: Option<Drives>,
    /// Drives that there has been a disk for since the machine was made
    used_drives: Drives,
    autostart: Autostart,

    pub instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    pub breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

impl Default for MsxSystem {
    fn default() -> Self {
        Self::new(Model::Msx)
    }
}

impl MsxSystem {
    pub fn new(model: Model) -> Self {
        Self::with_clock(model, RtcDateTime::now)
    }

    /// A machine whose clock starts at a time other than that of the host
    pub fn with_clock(model: Model, host_time: fn() -> RtcDateTime) -> Self {
        let region = Region::default();
        let mut cpu = CpuZ80::new(Bus::new(model, region, host_time));
        // The MSX inserts a wait state into each fetch of an instruction
        cpu.m1_wait = 1;
        let mut system = Self {
            cpu,
            model,
            region,
            files: [false; 2],
            mappers: [None; 2],
            second_slot: SecondSlot::Empty,
            built_in: None,
            mouse: MousePort::None,
            drives: None,
            used_drives: Drives::None,
            autostart: Autostart::default(),
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        };
        system.reset();
        // The battery is there without a file
        system.bus().attach_clock_ram(&[]);
        system
    }

    pub fn model(&self) -> Model {
        self.model
    }

    fn bus(&mut self) -> &mut Bus {
        &mut self.cpu.memory
    }

    /// Set the joystick on port 0 or 1 from pressed buttons, active high:
    /// bit 0 trigger A, 1 trigger B, 4 up, 5 down, 6 left, 7 right.
    pub fn set_controller(&mut self, port: usize, state: u8) {
        const LINES: [u8; 8] = [
            buttons::TRIGGER_A,
            buttons::TRIGGER_B,
            0,
            0,
            buttons::UP,
            buttons::DOWN,
            buttons::LEFT,
            buttons::RIGHT,
        ];
        let pressed = (0..8).filter(|bit| state & 1 << bit != 0);
        let lines = pressed.fold(0, |lines, bit| lines | LINES[bit]);
        if let Some(joystick) = self.bus().joysticks.get_mut(port) {
            *joystick = lines;
        }
    }

    /// A mouse is connected. It takes the place of a joystick.
    pub fn uses_mouse(&self) -> bool {
        self.mouse != MousePort::None
    }

    /// Move the mouse, in steps of about a dot to the right and down.
    pub fn move_mouse(&mut self, x: i32, y: i32) {
        if let Some((_, mouse)) = &mut self.bus().mouse {
            mouse.move_by(x, y);
        }
    }

    pub fn set_mouse_buttons(&mut self, left: bool, right: bool) {
        if let Some((_, mouse)) = &mut self.bus().mouse {
            mouse.set_buttons(left, right);
        }
    }

    /// Press or release a key, given by its USB HID usage (the SDL scancode)
    pub fn key_event(&mut self, usage: u32, pressed: bool) {
        if pressed {
            // The user has taken over
            self.autostart = Autostart::default();
        }
        self.bus().keyboard.key_event(usage, pressed);
    }

    /// Release all keys, for when the window loses the focus
    pub fn release_all_keys(&mut self) {
        self.bus().keyboard.release_all();
    }

    /// Audio samples at 44.1 kHz, mono
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.bus().take_samples(count)
    }

    /// Size of the picture in dots, which a V9938 changes when it interlaces
    pub fn resolution(&self) -> (usize, usize) {
        let picture = self.cpu.memory.video.picture();
        (picture.width as usize, picture.height as usize)
    }

    /// Video RAM, palette as ARGB and registers of the video chip
    pub fn video_memory(&self) -> (&[u8], Vec<u32>, &[u8]) {
        let video = &self.cpu.memory.video;
        let (vram, registers) = video.memory();
        (vram, video.palette(), registers)
    }

    /// The memory of the clock, which only an MSX2 has
    pub fn clock_ram(&self) -> Option<[u8; CLOCK_RAM_SIZE]> {
        self.cpu.memory.clock_ram()
    }

    /// What the printer has printed since the last call. A document ends when
    /// nothing comes for a few seconds; `all` ends the current one now.
    pub fn take_printed(&mut self, all: bool) -> Vec<emu_core::printer::Document> {
        let printer = &mut self.bus().printer;
        if all {
            printer.finish_document();
        }
        printer.take_documents()
    }

    /// The mapper of a cartridge
    pub fn mapper(&self, slot: usize) -> Option<Mapper> {
        let cartridge = self.cpu.memory.cartridges.get(slot)?.as_ref()?;
        Some(cartridge.mapper())
    }

    fn insert(&mut self, slot: usize, rom: Vec<u8>) {
        let size = rom.len() / 1024;
        let cartridge = match self.mappers[slot] {
            Some(mapper) => Cartridge::new(rom, mapper),
            None => Cartridge::guessed(rom),
        };
        log(LogCategory::Bus, LogLevel::Info, || {
            let mapper = cartridge.mapper();
            format!("MSX: Cartridge {} ({size} KB, {mapper:?})", slot + 1)
        });
        self.files[slot] = true;
        self.bus().cartridges[slot] = Some(cartridge);
        self.reset();
    }

    fn remove(&mut self, slot: usize) {
        self.files[slot] = false;
        self.bus().cartridges[slot] = match self.second_slot {
            SecondSlot::SoundCartridge if slot == 1 => Some(Cartridge::sound_cartridge()),
            SecondSlot::FmPac if slot == 1 => Some(Cartridge::fm_pac()),
            _ => None,
        };
        self.reset();
    }

    /// The file of a cartridge is inserted
    fn has_file(&self, slot: usize) -> bool {
        self.files[slot]
    }

    /// Slot of the cartridge that the save file belongs to: one that certainly has
    /// a battery, or else one that can turn out to have it
    fn battery_slot(&self) -> Option<usize> {
        let find = |has: fn(&Cartridge) -> bool| {
            let mut cartridges = self.cpu.memory.cartridges.iter();
            cartridges.position(|c| c.as_ref().is_some_and(has))
        };
        find(Cartridge::has_battery).or_else(|| find(Cartridge::can_save))
    }

    fn battery(&self) -> Option<&Cartridge> {
        self.cpu.memory.cartridges[self.battery_slot()?].as_ref()
    }

    fn battery_mut(&mut self) -> Option<&mut Cartridge> {
        let slot = self.battery_slot()?;
        self.bus().cartridges[slot].as_mut()
    }

    fn select_bios(&mut self) {
        let (model, region) = (self.model, self.region);
        let built_in = self.active_built_in();
        self.bus().bios.select(model, region, built_in);
        let bios = match self.bus().bios.has_zerobas() {
            true => BuiltIn::Zerobas,
            false => BuiltIn::CBios,
        };
        self.bus().disk.select_rom(bios);
    }

    /// Drives are there once they are needed, as they take memory from BASIC
    fn default_drives(&self) -> Drives {
        match self.used_drives {
            Drives::None if self.cpu.memory.disk.has_custom_rom() => Drives::One,
            used => used,
        }
    }

    fn active_drives(&self) -> Drives {
        self.drives.unwrap_or_else(|| self.default_drives())
    }

    /// Insert a disk. The machine starts from the first one, but later ones do not
    /// disturb the running program.
    fn insert_disk(&mut self, drive: usize, data: &[u8]) -> Result<(), MsxError> {
        let (image, geometry) = disk::load_image(data).ok_or(MsxError::DiskSize)?;
        let floppy = &mut self.bus().disk.drives[drive];
        let result = floppy.insert(image, geometry);
        result.map_err(|_| MsxError::DiskSize)?;
        let before = self.active_drives();
        self.used_drives = match (drive, self.used_drives) {
            (1, _) | (_, Drives::Two) => Drives::Two,
            _ => Drives::One,
        };
        if self.active_drives() != before {
            self.reset();
        }
        Ok(())
    }

    /// BASIC starts unless there is a cartridge
    fn default_built_in(&self) -> BuiltIn {
        if self.model == Model::Msx2 || self.has_file(0) || self.has_file(1) {
            BuiltIn::CBios
        } else {
            BuiltIn::Zerobas
        }
    }

    fn active_built_in(&self) -> BuiltIn {
        self.built_in.unwrap_or_else(|| self.default_built_in())
    }

    /// Load the first program of the tape once BASIC has started
    fn prepare_autostart(&mut self) {
        let file = self.bus().deck.tape().and_then(Cassette::first_file);
        let has_cartridge = self.has_file(0) || self.has_file(1);
        self.autostart = match file {
            Some(file) if !has_cartridge && !self.cpu.memory.disk.is_connected() => {
                Autostart::tape(file)
            }
            _ => Autostart::default(),
        };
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
}

impl System for MsxSystem {
    type Error = MsxError;

    fn reset(&mut self) {
        self.select_bios();
        self.bus().disk.drive_count = self.active_drives() as u8;
        self.cpu.reset();
        self.cpu.memory.reset();
        self.prepare_autostart();
    }

    fn frame_rate_hz(&self) -> f64 {
        CPU_HZ / self.cpu.memory.video.cycles_per_frame() as f64
    }

    fn pixel_aspect(&self, frame: &Frame) -> f64 {
        let timing = if self.cpu.memory.video.is_50_hz() {
            TimingMode::Pal
        } else {
            TimingMode::Ntsc
        };
        // 1.5 dots per CPU cycle, or twice that in the picture of the V9938
        let dots = if frame.width > 512 { 3.0 } else { 1.5 };
        let interlaced = if frame.height > 400 { 2.0 } else { 1.0 };
        emu_core::pixel_aspect::television(CPU_HZ * dots, timing) * interlaced
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        let mut audio = match self.model {
            Model::Msx => "AY-3-8910",
            Model::Msx2 => "YM2149",
        }
        .to_string();
        let mappers = [0, 1].map(|slot| self.mapper(slot));
        let has = |mapper| mappers.contains(&Some(mapper));
        if has(Mapper::KonamiScc) || has(Mapper::SoundCartridge) {
            audio += ", Konami SCC";
        }
        if has(Mapper::FmPac) {
            audio += ", YM2413";
        }
        let bios = match &self.cpu.memory.bios {
            bios if bios.has_custom_main() => "Mounted ROM",
            bios if bios.has_zerobas() => "zerobas",
            _ => "C-BIOS",
        };
        let mut components = vec![
            C::processor("CPU", "Zilog Z80A", Interpreter),
            match self.model {
                Model::Msx => C::lle("Video", "TMS9918A"),
                Model::Msx2 => C::lle("Video", "V9938"),
            },
            C::lle("Audio", audio),
            C::lle("I/O", "8255 PPI, keyboard, joysticks, cassette"),
            C::lle("BIOS", bios),
        ];
        if self.cpu.memory.disk.is_connected() {
            components.push(C::lle("Disk", "WD2793"));
        }
        EmulationInfo::new(components)
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        let frames = self.cpu.memory.video.frames();
        while self.cpu.memory.video.frames() == frames {
            let pc = self.cpu.pc as u32;
            if !self.cpu.halted && self.breakpoint_manager.stops_at(pc) {
                break;
            }
            if !self.autostart.is_done() {
                self.autostart.update(self.cpu.pc, &mut self.cpu.memory);
            }
            let cycles = emu_core::watched_call!(self.breakpoint_manager, self.cpu.step());
            self.cpu.memory.advance(cycles);

            if self.instruction_tracer.is_enabled() {
                if let Some(instruction) = self.disassemble_instruction(pc) {
                    let state = self.get_cpu_state();
                    self.instruction_tracer.trace(instruction, state);
                }
            }

            // The line stays low until the program reads the status
            if self.cpu.memory.video.interrupt_line() {
                let cycles =
                    emu_core::watched_call!(self.breakpoint_manager, self.cpu.interrupt(0xFF));
                self.cpu.memory.advance(cycles);
            }
        }
        self.cpu.memory.run_disk();
        self.cpu.memory.run_printer();
        Ok(self.cpu.memory.video.picture().clone())
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        let mapper = |slot: usize, id, label| {
            let option = MachineOption::new(id, label, self.mappers[slot]);
            match self.mapper(slot) {
                Some(mapper) if self.has_file(slot) => option.automatic_is(mapper),
                _ => option,
            }
            .restarts()
            .per_game()
        };
        let mut options = vec![
            MachineOption::new("region", "Region", self.region).restarts(),
            mapper(0, "mapper", "Mapper"),
            mapper(1, "mapper2", "Mapper of the second cartridge"),
            MachineOption::new("slot2", "Second slot without a cartridge", self.second_slot)
                .restarts(),
        ];
        if self.model == Model::Msx {
            let built_in = MachineOption::new("bios", "Built-in BIOS", self.built_in);
            options.push(built_in.automatic_is(self.default_built_in()).restarts());
        }
        let drives = MachineOption::new("drives", "Disk drives", self.drives);
        options.push(drives.automatic_is(self.default_drives()).restarts());
        options.push(MachineOption::new("mouse", "Mouse", self.mouse).per_game());
        let disk = &self.cpu.memory.disk;
        if disk.has_custom_rom() {
            let wiring = MachineOption::new("disk", "Disk interface", disk.chosen_wiring);
            options.push(wiring.automatic_is(disk.detected_wiring()).restarts());
        }
        options
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        match id {
            "region" => {
                let region = parse(id, value)?;
                if region != self.region {
                    self.region = region;
                    self.reset();
                }
            }
            "mapper" | "mapper2" => {
                let slot = usize::from(id == "mapper2");
                let mapper = parse(id, value)?;
                if mapper != self.mappers[slot] {
                    self.mappers[slot] = mapper;
                    if self.has_file(slot) {
                        let cartridge = &self.cpu.memory.cartridges[slot];
                        let rom = cartridge.as_ref().map(|c| c.rom().to_vec());
                        self.insert(slot, rom.unwrap_or_default());
                    }
                }
            }
            "slot2" => {
                let content = parse(id, value)?;
                if content != self.second_slot {
                    self.second_slot = content;
                    if !self.has_file(1) {
                        self.remove(1);
                    }
                }
            }
            "bios" if self.model == Model::Msx => {
                let built_in = parse(id, value)?;
                if built_in != self.built_in {
                    self.built_in = built_in;
                    self.reset();
                }
            }
            "mouse" => {
                self.mouse = parse(id, value)?;
                let port = match self.mouse {
                    MousePort::None => None,
                    MousePort::One => Some(0),
                    MousePort::Two => Some(1),
                };
                self.bus().mouse = port.map(|port| (port, Mouse::default()));
            }
            "drives" => {
                let drives = parse(id, value)?;
                if drives != self.drives {
                    self.drives = drives;
                    self.reset();
                }
            }
            "disk" => {
                let wiring: Option<Wiring> = parse(id, value)?;
                if wiring != self.bus().disk.chosen_wiring {
                    self.bus().disk.chosen_wiring = wiring;
                    self.reset();
                }
            }
            _ => return Err(OptionError::unknown_option(id)),
        }
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        use MountKind::{Disk, Firmware, Game, Save};
        let mount = |id: &str, name: &str, extensions: &[&str], kind| MountPointInfo {
            id: id.to_string(),
            name: name.to_string(),
            extensions: extensions.iter().map(|e| e.to_string()).collect(),
            required: false,
            kind,
        };
        let cartridge = ["rom", "mx1", "mx2", "bin"];
        let mut mounts = vec![
            mount(CARTRIDGES[0], "Cartridge", &cartridge, Game),
            mount(CARTRIDGES[1], "Second cartridge", &cartridge, Game),
            mount(
                DISKS[0],
                "Disk in drive A",
                &["dsk", "di1", "di2", "360", "720"],
                Disk,
            ),
            mount(
                DISKS[1],
                "Disk in drive B",
                &["dsk", "di1", "di2", "360", "720"],
                Disk,
            ),
            mount(TAPE, "Cassette tape", &["cas", "wav"], Disk),
            mount(SAVE_RAM, "Save RAM", &["sav", "srm"], Save),
            mount(BIOS, "BIOS and BASIC", &["rom", "bin"], Firmware),
        ];
        if self.model == Model::Msx2 {
            mounts.push(mount(SUB_ROM, "Sub ROM", &["rom", "bin"], Firmware));
            mounts.push(mount(CLOCK_RAM, "Settings in the clock", &["ram"], Save));
        }
        mounts.push(mount(DISK_ROM, "Disk ROM", &["rom", "bin"], Firmware));
        mounts
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        if let Some(slot) = CARTRIDGES.iter().position(|id| *id == mount_point_id) {
            if data.is_empty() || data.len() > MAX_ROM {
                return Err(MsxError::CartridgeSize);
            }
            self.insert(slot, data.to_vec());
            return Ok(());
        }
        if let Some(drive) = DISKS.iter().position(|id| *id == mount_point_id) {
            return self.insert_disk(drive, data);
        }
        let check = |name, size| {
            let error = MsxError::BiosSize { name, size };
            (data.len() == size).then_some(()).ok_or(error)
        };
        match mount_point_id {
            SAVE_RAM => {
                let cartridge = self.battery_mut().ok_or(MsxError::NoSaveRam)?;
                cartridge.attach_save(data);
            }
            CLOCK_RAM if self.model == Model::Msx2 => self.bus().attach_clock_ram(data),
            TAPE => {
                // A tape can be changed while a program runs
                let is_first = !self.bus().deck.has_tape();
                self.bus().deck.insert(data)?;
                let has_program = |tape: &Cassette| tape.first_file().is_some();
                if is_first && self.bus().deck.tape().is_some_and(has_program) {
                    self.reset();
                }
            }
            BIOS => {
                check("BIOS with BASIC", MAIN_SIZE)?;
                self.bus().bios.set_main(Some(data.to_vec()));
                self.reset();
            }
            SUB_ROM if self.model == Model::Msx2 => {
                check("sub ROM", SUB_SIZE)?;
                self.bus().bios.set_sub(Some(data.to_vec()));
                self.reset();
            }
            DISK_ROM => {
                check("disk ROM", disk::ROM_SIZE)?;
                self.bus().disk.set_rom(Some(data.to_vec()));
                self.reset();
            }
            _ => return Err(MsxError::InvalidMountPoint),
        }
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        if let Some(slot) = CARTRIDGES.iter().position(|id| *id == mount_point_id) {
            self.remove(slot);
            return Ok(());
        }
        if let Some(drive) = DISKS.iter().position(|id| *id == mount_point_id) {
            self.bus().disk.drives[drive].eject();
            return Ok(());
        }
        match mount_point_id {
            SAVE_RAM => {
                if let Some(cartridge) = self.battery_mut() {
                    cartridge.detach_save();
                }
            }
            CLOCK_RAM if self.model == Model::Msx2 => self.bus().clock_file.detach(),
            TAPE => self.bus().deck.eject(),
            DISK_ROM => {
                self.bus().disk.set_rom(None);
                self.reset();
            }
            BIOS => {
                self.bus().bios.set_main(None);
                self.reset();
            }
            SUB_ROM => {
                self.bus().bios.set_sub(None);
                self.reset();
            }
            _ => return Err(MsxError::InvalidMountPoint),
        }
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            SAVE_RAM => self.battery().is_some_and(|c| c.is_save_attached()),
            CLOCK_RAM => self.cpu.memory.clock_file.is_attached(),
            TAPE => self.cpu.memory.deck.has_tape(),
            DISK_ROM => self.cpu.memory.disk.has_custom_rom(),
            BIOS => self.cpu.memory.bios.has_custom_main(),
            SUB_ROM => self.cpu.memory.bios.has_custom_sub(),
            id => {
                if let Some(drive) = DISKS.iter().position(|disk| *disk == id) {
                    return self.cpu.memory.disk.drives[drive].has_disk();
                }
                let slot = CARTRIDGES.iter().position(|cartridge| *cartridge == id);
                slot.is_some_and(|slot| self.has_file(slot))
            }
        }
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        self.battery().map(|_| SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        match mount_point_id {
            SAVE_RAM => self.battery()?.unsaved().map(Cow::Borrowed),
            CLOCK_RAM => self.cpu.memory.unsaved_clock_ram().map(Cow::Owned),
            TAPE => self.cpu.memory.deck.modified().map(Cow::Borrowed),
            id => {
                let drive = DISKS.iter().position(|disk| *disk == id)?;
                let drive = &self.cpu.memory.disk.drives[drive];
                drive
                    .image()
                    .filter(|_| drive.is_modified())
                    .map(Cow::Borrowed)
            }
        }
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        match mount_point_id {
            SAVE_RAM => {
                if let Some(cartridge) = self.battery_mut() {
                    cartridge.mark_saved();
                }
            }
            CLOCK_RAM => self.bus().mark_clock_ram_saved(),
            TAPE => self.bus().deck.mark_saved(),
            id => {
                if let Some(drive) = DISKS.iter().position(|disk| *disk == id) {
                    self.bus().disk.drives[drive].mark_saved();
                }
            }
        }
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn save_state(&self) -> Value {
        serde_json::json!({
            "system": self.model.id(),
            "version": 1,
            "region": self.region.value(),
            "bios": self.active_built_in().value(),
            "drives": self.active_drives().value(),
            "cpu": self.cpu.save_state(),
            "bus": self.cpu.memory.state(),
            "autostart": self.autostart,
        })
    }

    fn load_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        if state["system"] != self.model.id() {
            return Err(serde_json::Error::custom(
                "the state is from another system",
            ));
        }
        // Not in states of version 0.0.44 and older
        let autostart = Option::<Autostart>::deserialize(&state["autostart"])?;
        let region = state["region"].as_str().and_then(Region::from_value);
        let region = region.unwrap_or(self.region);
        let built_in = state["bios"].as_str().and_then(BuiltIn::from_value);
        let built_in = built_in.unwrap_or_else(|| self.active_built_in());
        let drives = state["drives"].as_str().and_then(Drives::from_value);
        let drives = drives.unwrap_or_else(|| self.active_drives());
        let current = (self.region, self.active_built_in(), self.active_drives());
        if (region, built_in, drives) != current {
            let settings = (self.region, self.built_in, self.drives);
            let before = self.save_state();
            self.region = region;
            if built_in != current.1 {
                self.built_in = Some(built_in);
            }
            if drives != current.2 {
                self.drives = Some(drives);
            }
            self.reset();
            if let Err(error) = self.cpu.memory.set_state(&state["bus"]) {
                (self.region, self.built_in, self.drives) = settings;
                self.reset();
                self.load_state(&before)?;
                return Err(error);
            }
        } else {
            self.cpu.memory.set_state(&state["bus"])?;
        }
        self.cpu.load_state(&state["cpu"]);
        self.autostart = autostart.unwrap_or_default();
        Ok(())
    }

    fn get_total_cycles(&self) -> u64 {
        self.cpu.memory.now
    }

    fn debugger(&self) -> Option<&dyn Debugger> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::state_check::{check_reset, check_save_file, check_save_state};

    fn system(model: Model) -> MsxSystem {
        MsxSystem::with_clock(model, || RtcDateTime::from_unix(1_000_000_000))
    }

    /// Fills the screen of SCREEN 2 or 5 while it plays a tone, for ever
    fn busy_rom() -> Vec<u8> {
        #[rustfmt::skip]
        let program = [
            b'A', b'B', 0x10, 0x40, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0x3E, 0x02,       // LD A,2
            0xCD, 0x5F, 0x00, // CALL CHGMOD
            0x3E, 0x07, 0x1E, 0xBE, // LD A,7 : LD E,0BEh
            0xCD, 0x93, 0x00, // CALL WRTPSG
            0x3E, 0x08, 0x1E, 0x0F, // LD A,8 : LD E,15
            0xCD, 0x93, 0x00, // CALL WRTPSG
            // loop:
            0x23,             // INC HL
            0x7D,             // LD A,L
            0xD3, 0x98,       // OUT (98h),A
            0x3E, 0x00,       // LD A,0
            0x5D,             // LD E,L
            0xCD, 0x93, 0x00, // CALL WRTPSG
            0x18, 0xF4,       // JR loop
        ];
        let mut rom = vec![0; 0x4000];
        rom[..program.len()].copy_from_slice(&program);
        rom
    }

    fn step(system: &mut MsxSystem, frame: usize) -> Vec<i16> {
        system.key_event(44, frame % 7 < 3);
        system.set_controller(0, (frame * 16) as u8);
        system.get_audio_samples(735)
    }

    #[test]
    fn save_state_is_complete() {
        for model in [Model::Msx, Model::Msx2] {
            let mut original = system(model);
            original.mount("Cartridge", &busy_rom()).unwrap();
            original.set_machine_option("region", "Europe").unwrap();
            original
                .set_machine_option("slot2", "SoundCartridge")
                .unwrap();
            for frame in 0..200 {
                step(&mut original, frame);
                original.step_frame().unwrap();
            }
            let mut other = system(model);
            other.mount("Cartridge", &busy_rom()).unwrap();
            other.set_machine_option("slot2", "SoundCartridge").unwrap();
            check_save_state(&mut original, &mut other, 30, step).unwrap();
        }
    }

    #[test]
    fn reset_is_power_off_and_on() {
        for model in [Model::Msx, Model::Msx2] {
            let new = || {
                let mut system = system(model);
                system.mount("Cartridge", &busy_rom()).unwrap();
                // The first start writes the settings into the RAM of the clock
                for _ in 0..100 {
                    system.step_frame().unwrap();
                }
                system.reset();
                system
            };
            check_reset(new, 100, 10, step).unwrap();
        }
    }

    #[test]
    fn states_of_other_machines_are_refused() {
        let mut msx = system(Model::Msx);
        let before = msx.save_state();
        assert!(msx.load_state(&system(Model::Msx2).save_state()).is_err());
        let mut with_cartridge = system(Model::Msx);
        with_cartridge.mount("Cartridge", &busy_rom()).unwrap();
        assert!(msx.load_state(&with_cartridge.save_state()).is_err());
        assert_eq!(msx.save_state(), before);
    }

    #[test]
    fn save_file_of_a_cartridge() {
        use emu_core::cpu_z80::MemoryZ80;
        let new = || {
            let mut system = system(Model::Msx);
            system.mount("Cartridge", &vec![0; 0x2_0000]).unwrap();
            system.set_machine_option("mapper", "Ascii8Sram8").unwrap();
            system
        };
        check_save_file(new, |system, value| {
            let bus = system.bus();
            bus.io_write(0xAB, 0x82);
            bus.io_write(0xA8, 0x54);
            bus.write(0x7000, 0x10);
            bus.write(0x8000, value);
        })
        .unwrap();
    }

    /// The RAM is found without choosing a mapper
    #[test]
    fn save_file_of_a_guessed_mapper() {
        use emu_core::cpu_z80::MemoryZ80;
        let mut rom = vec![0; 0x2_0000];
        // LD (6800h),A and LD (7800h),A
        rom[..6].copy_from_slice(&[0x32, 0x00, 0x68, 0x32, 0x00, 0x78]);
        let new = || {
            let mut system = system(Model::Msx);
            system.mount("Cartridge", &rom).unwrap();
            assert_eq!(system.mapper(0), Some(Mapper::Ascii8));
            system
        };
        check_save_file(new, |system, value| {
            let bus = system.bus();
            bus.io_write(0xAB, 0x82);
            bus.io_write(0xA8, 0x54);
            bus.write(0x7000, 0x10);
            bus.write(0x8000, value);
        })
        .unwrap();

        // The file belongs to a cartridge that is known to have a battery
        let mut system = new();
        system.set_machine_option("slot2", "FmPac").unwrap();
        assert_eq!(system.battery().unwrap().mapper(), Mapper::FmPac);
    }

    #[test]
    fn the_clock_keeps_its_settings_in_a_file() {
        use emu_core::cpu_z80::MemoryZ80;
        let write = |system: &mut MsxSystem, value: u8| {
            // Block 2, register 1, and back to the time
            for (register, value) in [(13, 0x0A), (1, value), (13, 0x08)] {
                system.bus().io_write(0xB4, register);
                system.bus().io_write(0xB5, value);
            }
        };
        let mut msx = system(Model::Msx2);
        assert!(msx.is_mounted("ClockRam"));
        assert!(msx.modified_media("ClockRam").is_none());
        write(&mut msx, 7);
        let ram = msx.modified_media("ClockRam").unwrap().into_owned();
        assert_eq!((ram.len(), ram[1]), (26, 7));
        msx.mark_media_saved("ClockRam");
        msx.reset();
        assert!(msx.modified_media("ClockRam").is_none());

        let mut other = system(Model::Msx2);
        other.mount("ClockRam", &ram).unwrap();
        write(&mut other, 7);
        assert!(other.modified_media("ClockRam").is_none());
        write(&mut other, 8);
        assert!(other.modified_media("ClockRam").is_some());
        other.unmount("ClockRam").unwrap();
        assert!(!other.is_mounted("ClockRam"));
        let mut msx = system(Model::Msx);
        assert!(!msx.is_mounted("ClockRam") && msx.mount("ClockRam", &ram).is_err());
    }

    /// Press a key for some frames and release it
    fn press(system: &mut MsxSystem, usages: &[u32]) {
        for pressed in [true, false] {
            for &usage in usages {
                system.key_event(usage, pressed);
            }
            run(system, 4);
        }
    }

    fn run(system: &mut MsxSystem, frames: usize) {
        for _ in 0..frames {
            system.step_frame().unwrap();
            system.get_audio_samples(735);
        }
    }

    /// Type digits, letters, and the characters of BASIC used here
    fn type_text(system: &mut MsxSystem, text: &str) {
        for key in text.chars() {
            match key {
                'A'..='Z' => press(system, &[4 + key as u32 - 'A' as u32]),
                '1'..='9' => press(system, &[30 + key as u32 - '1' as u32]),
                '0' => press(system, &[39]),
                ' ' => press(system, &[44]),
                '"' => press(system, &[225, 52]),
                '.' => press(system, &[55]),
                '\n' => press(system, &[40]),
                _ => unreachable!(),
            }
        }
    }

    /// The text on the screen in SCREEN 0 or 1, without line ends
    fn screen(system: &MsxSystem) -> String {
        let (vram, _, registers) = system.video_memory();
        let start = registers[2] as usize * 0x400;
        let codes = vram[start..start + 960].iter();
        codes.map(|&c| c as char).collect()
    }

    /// Save a program on a tape with BASIC, and load it by itself in another machine
    #[test]
    fn basic_program_on_a_tape() {
        for blank in [&b""[..], &emu_core::cassette::cas::SIGNATURE] {
            let mut msx = system(Model::Msx);
            msx.mount("Tape", blank).unwrap();
            run(&mut msx, 400);
            type_text(&mut msx, "10 PRINT 12345678 9\n");
            type_text(&mut msx, "CSAVE \"A\"\n");
            let mut frames = 0;
            while msx.modified_media("Tape").is_none() && frames < 3000 {
                run(&mut msx, 10);
                frames += 10;
            }
            run(&mut msx, 1000);
            let tape = msx.modified_media("Tape").unwrap().into_owned();
            msx.mark_media_saved("Tape");
            assert!(msx.modified_media("Tape").is_none());

            let mut other = system(Model::Msx);
            other.mount("Tape", &tape).unwrap();
            run(&mut other, 3000);
            if blank.is_empty() {
                // Only a CAS file tells what is on it
                type_text(&mut other, "CLOAD\n");
                run(&mut other, 2000);
                type_text(&mut other, "RUN\n");
                run(&mut other, 100);
            }
            let text = screen(&other);
            assert!(text.contains("123456789"), "{text}");
        }
    }

    /// Save a state while a tape is loading, and go on in another machine.
    #[test]
    fn save_state_keeps_the_automatic_start() {
        let program = b"\x09\x80\x0A\0\x91 \"OK 123456789\"\0\0\0";
        let mut tape = emu_core::cassette::cas::SIGNATURE.to_vec();
        tape.extend([0xD3; 10]);
        tape.extend(b"TEST  ");
        tape.extend(emu_core::cassette::cas::SIGNATURE);
        tape.extend(program);
        tape.extend([0; 7]);
        let new = || {
            let mut msx = system(Model::Msx);
            msx.mount("Tape", &tape).unwrap();
            msx
        };
        let mut msx = new();
        while !screen(&msx).contains("CLOAD") {
            run(&mut msx, 1);
        }
        run(&mut msx, 100);
        assert!(!screen(&msx).contains("RUN"));

        let mut other = new();
        check_save_state(&mut msx, &mut other, 1500, |_, _| ()).unwrap();
        let text = screen(&other);
        assert!(text.contains("RUN"), "{text}");
    }

    /// Save a program on a new disk with Disk BASIC, and load it in another machine
    #[test]
    fn basic_program_on_a_disk() {
        // Skip the question for the date
        let start = |disk: &[u8]| {
            let mut msx = system(Model::Msx);
            msx.mount("DiskA", disk).unwrap();
            run(&mut msx, 500);
            type_text(&mut msx, "\n");
            run(&mut msx, 100);
            msx
        };
        let mut msx = start(&disk::create_disk(1));
        type_text(&mut msx, "10 PRINT 12345678 9\n");
        type_text(&mut msx, "SAVE \"TEST.BAS\"\n");
        run(&mut msx, 400);
        let disk = msx.modified_media("DiskA").unwrap().into_owned();
        assert_eq!(disk[7 * 512..][..11], *b"TEST    BAS");
        msx.mark_media_saved("DiskA");
        assert!(msx.modified_media("DiskA").is_none());

        let mut other = start(&disk);
        type_text(&mut other, "RUN \"TEST.BAS\"\n");
        run(&mut other, 400);
        let text = screen(&other);
        assert!(text.contains(" 123456789"), "{text}");
        assert!(other.modified_media("DiskA").is_none());

        // Another disk in the drive does not start the machine again
        let now = other.get_total_cycles();
        other.mount("DiskA", &disk::create_disk(2)).unwrap();
        assert_eq!(other.get_total_cycles(), now);
        assert!(other.mount("DiskA", &[0; 1_474_560]).is_err());
        assert!(other.is_mounted("DiskA"));

        let mut third = start(&disk);
        check_save_state(&mut other, &mut third, 5, step).unwrap();
        // One without a drive gets one
        let mut fourth = system(Model::Msx);
        fourth.load_state(&other.save_state()).unwrap();
        assert!(fourth.cpu.memory.disk.is_connected());
    }

    /// Both generations start the program in the boot sector
    #[test]
    fn a_disk_starts() {
        #[rustfmt::skip]
        let program = [
            0xD0,             // RET NC, of the first call
            0x3E, 0x5A,       // LD A,5Ah
            0x32, 0x00, 0xC8, // LD (0C800h),A
            0x18, 0xFE,       // JR $
        ];
        let mut image = disk::create_disk(1);
        image[0x1E..][..program.len()].copy_from_slice(&program);
        for model in [Model::Msx, Model::Msx2] {
            let mut system = system(model);
            system.set_machine_option("bios", "CBios").ok();
            system.mount("DiskA", &image).unwrap();
            run(&mut system, 600);
            assert_eq!(system.cpu.memory.peek(0xC800), 0x5A, "{model:?}");
        }
    }

    /// The test ROM after 299 frames, see `test_roms/msx`
    fn with_test_rom(model: Model) -> MsxSystem {
        let rom = include_bytes!("../../../../test_roms/msx/test.rom");
        let mut system = system(model);
        system.mount("Cartridge", rom).unwrap();
        for _ in 0..299 {
            system.step_frame().unwrap();
            system.get_audio_samples(735);
        }
        system
    }

    /// Color bars and a white sprite in front
    #[test]
    fn smoke_graphics() {
        for (model, zoom, top) in [(Model::Msx, 1, 24), (Model::Msx2, 2, 14)] {
            let mut system = with_test_rom(model);
            let frame = system.step_frame().unwrap();
            assert_eq!(
                (frame.width as usize, frame.height as usize),
                system.resolution()
            );
            let (_, palette, _) = system.video_memory();
            let dot = |x: usize, y: usize| {
                frame.pixels[(y + top) * frame.width as usize + (x + 8) * zoom] & 0xFF_FFFF
            };
            for bar in 0..8 {
                for (x, y) in [(0, 0), (31, 100), (16, 191)] {
                    let color = palette[bar + 2] & 0xFF_FFFF;
                    assert_eq!(dot(bar * 32 + x, y), color, "{model:?}: bar {bar}");
                }
            }
            for (x, y) in [(126, 92), (129, 99), (124, 95), (131, 96)] {
                assert_eq!(dot(x, y), palette[15] & 0xFF_FFFF, "{model:?}: {x},{y}");
            }
        }
    }

    #[test]
    fn smoke_sound() {
        for model in [Model::Msx, Model::Msx2] {
            let mut system = with_test_rom(model);
            let mut samples = Vec::new();
            for _ in 0..6 {
                system.step_frame().unwrap();
                samples.extend(system.get_audio_samples(735));
            }
            emu_core::sound_check::assert_tone(&samples, 1, 44_100, 440.4);
        }
    }

    #[test]
    fn smoke_controls() {
        #[rustfmt::skip]
        let program = [
            b'A', b'B', 0x10, 0x40, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0xF3,             // DI
            // loop:
            0x3E, 0x0F, 0xD3, 0xA0, // PSG register 15: joystick port 1
            0x3E, 0x0F, 0xD3, 0xA1,
            0x3E, 0x0E, 0xD3, 0xA0, // register 14: its lines
            0xDB, 0xA2,       // IN A,(0A2h)
            0x32, 0x00, 0xC8, // LD (0C800h),A
            0x18, 0xED,       // JR loop
        ];
        let mut rom = vec![0; 0x4000];
        rom[..program.len()].copy_from_slice(&program);
        for model in [Model::Msx, Model::Msx2] {
            let mut system = system(model);
            system.mount("Cartridge", &rom).unwrap();
            for _ in 0..299 {
                system.step_frame().unwrap();
            }
            // Up, right, and down with trigger A
            for (pressed, lines) in [(0, 0), (0x10, 0x01), (0x80, 0x08), (0x21, 0x12)] {
                system.set_controller(0, pressed);
                system.step_frame().unwrap();
                let port = system.cpu.memory.peek(0xC800);
                assert_eq!(!port & 0x3F, lines, "{model:?}");
            }
        }
    }

    #[test]
    fn region_sets_the_frame_rate() {
        for model in [Model::Msx, Model::Msx2] {
            let mut system = system(model);
            for (region, rate) in [("Europe", 50.0), ("Japan", 60.0), ("International", 60.0)] {
                system.set_machine_option("region", region).unwrap();
                for _ in 0..60 {
                    system.step_frame().unwrap();
                }
                let difference: f64 = system.frame_rate_hz() - rate;
                assert!(difference.abs() < 0.2, "{model:?} {region}: {difference}");
            }
        }
    }

    #[test]
    fn wrong_files_are_refused() {
        let mut msx = system(Model::Msx);
        assert!(msx.mount("Cartridge", &[]).is_err());
        assert!(msx.mount("BIOS", &[0; 0x4000]).is_err());
        assert!(msx.mount("SubROM", &[0; 0x4000]).is_err());
        assert!(msx.mount("SaveRam", &[]).is_err());
        assert!(msx.mount("Tape", b"?").is_err());
        assert!(!msx.is_mounted("BIOS"));
        msx.mount("BIOS", &[0; 0x8000]).unwrap();
        assert!(msx.is_mounted("BIOS"));
    }

    #[test]
    fn stops_at_breakpoints() {
        use emu_core::breakpoint_check::check_data_breakpoint;
        use emu_core::breakpoints::Breakpoint;

        #[rustfmt::skip]
        let program = [
            b'A', b'B', 0x10, 0x40, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0xF3,             // DI
            0x32, 0x00, 0xC0, // loop: LD ($C000),A
            0x04,             // INC B
            0x18, 0xFA,       // JR loop
        ];
        let mut rom = vec![0; 0x4000];
        rom[..program.len()].copy_from_slice(&program);
        let new = || {
            let mut system = system(Model::Msx);
            system.mount("Cartridge", &rom).unwrap();
            for _ in 0..300 {
                system.step_frame().unwrap();
                system.get_audio_samples(735);
            }
            system
        };
        let stop = MsxSystem::breakpoint_manager_mut;
        emu_core::breakpoint_check::check_breakpoint(new, stop, 0x4014, 5).unwrap();
        check_data_breakpoint(new, stop, Breakpoint::new_write(0xC000), 5).unwrap();
    }
}
