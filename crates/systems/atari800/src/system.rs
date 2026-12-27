//! The machine and its interface to the frontend

use std::borrow::Cow;

use emu_core::apu::TimingMode;
use emu_core::atari8::{antic, gtia, machine};
use emu_core::cpu_6502::Cpu6502;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::options::{parse, MachineOption, OptionError, OptionValue};
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::bus::{self, stick, Bus, Hardware, Model, BASIC_SIZE};
use crate::cartridge::{Cartridge, CartridgeError, Mapper};
use crate::disk::{Disk, Geometry};
use crate::keyboard::{OPTION, RESET, SELECT, START};
use crate::program::{self, peek, peek_word, poke, Loader};
use crate::serial::{Action, DRIVES, FIRST_DRIVE};
use crate::tape::{self, TapeError};

const SAVE_STATE_VERSION: u64 = 1;

const CARTRIDGE: &str = "Cartridge";
const PROGRAM: &str = "Program";
const DISKS: [&str; DRIVES] = ["Disk1", "Disk2", "Disk3", "Disk4"];
const CASSETTE: &str = "Cassette";
const OS_ROM: &str = "BIOS";
const BASIC_ROM: &str = "BASIC";

/// Routine of the OS for all transfers on the serial bus
const SIOV: u16 = 0xE459;
/// Its parameters: device, unit, command, status, buffer, timeout, length, sector
const DCB: u16 = 0x0300;

/// Longest time that keys are held to start a game, in frames
const START_TIME: u64 = 300;

#[derive(Debug, Error)]
pub enum Atari800Error {
    #[error("Cartridge error: {0}")]
    Cartridge(#[from] CartridgeError),
    #[error("Not an Atari program")]
    InvalidProgram,
    #[error("Not an Atari disk image")]
    InvalidDisk,
    #[error("Invalid tape: {0}")]
    InvalidTape(#[from] TapeError),
    #[error("The OS must have 10 KB (400/800) or 16 KB (XL/XE), not {0} bytes")]
    InvalidOs(usize),
    #[error("BASIC must have 8 KB, not {0} bytes")]
    InvalidBasic(usize),
    #[error("Invalid mount point: {0}")]
    InvalidMountPoint(String),
}

/// Television standard
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Region {
    Ntsc,
    Pal,
}

impl OptionValue for Region {
    fn choices() -> Vec<Self> {
        vec![Self::Ntsc, Self::Pal]
    }

    fn label(self) -> String {
        match self {
            Self::Ntsc => "NTSC (60 Hz)",
            Self::Pal => "PAL (50 Hz)",
        }
        .into()
    }
}

/// What is in the controller ports
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Controllers {
    Joysticks,
    Paddles,
}

impl OptionValue for Controllers {
    fn choices() -> Vec<Self> {
        vec![Self::Joysticks, Self::Paddles]
    }

    fn label(self) -> String {
        match self {
            Self::Joysticks => "Joysticks",
            Self::Paddles => "Paddles",
        }
        .into()
    }
}

/// Colors that a television sees in fine patterns of light and dark pixels,
/// which are as narrow as half a cycle of the color signal. Which pixels get
/// which color depends on the computer and its adjustment. PAL has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArtifactColors {
    Off,
    OrangeBlue,
    BlueOrange,
}

impl OptionValue for ArtifactColors {
    fn choices() -> Vec<Self> {
        vec![Self::Off, Self::OrangeBlue, Self::BlueOrange]
    }

    fn label(self) -> String {
        match self {
            Self::Off => "Off",
            Self::OrangeBlue => "Orange and blue",
            Self::BlueOrange => "Blue and orange",
        }
        .into()
    }
}

// TODO: Decode the signal instead of looking at pairs of pixels
/// Color the pairs of pixels with different brightness. Only the modes with 320
/// pixels in a line have them.
fn add_artifact_colors(pixels: &mut [u32], colors: ArtifactColors) {
    /// Share of the difference in brightness that becomes color
    const SATURATION: f32 = 0.6;
    /// Orange as differences to gray in red, green and blue
    const ORANGE: [f32; 3] = [0.96, -0.27, -1.1];
    let sign = match colors {
        ArtifactColors::Off => return,
        ArtifactColors::OrangeBlue => 1.0,
        ArtifactColors::BlueOrange => -1.0,
    };
    let channel = |color: u32, i: usize| (color >> (16 - 8 * i) & 0xFF) as f32;
    let brightness =
        |color: u32| 0.3 * channel(color, 0) + 0.59 * channel(color, 1) + 0.11 * channel(color, 2);
    for pair in pixels.as_chunks_mut::<2>().0 {
        let [a, b] = *pair;
        if a == b {
            continue;
        }
        let color = sign * SATURATION * (brightness(a) - brightness(b));
        let mixed = (0..3).fold(0xFF, |mixed, i| {
            let gray = (channel(a, i) + channel(b, i)) / 2.0;
            mixed << 8 | (gray + color * ORANGE[i]) as u8 as u32
        });
        pair.fill(mixed);
    }
}

/// CPU registers in save states
#[derive(Serialize, Deserialize)]
struct CpuRegisters {
    a: u8,
    x: u8,
    y: u8,
    sp: u8,
    status: u8,
    pc: u16,
}

/// Keys that are held for the user until the game has started
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Autostart {
    Done,
    /// Option keeps BASIC off. The OS looks at it before it asks for a disk.
    WithoutBasic,
    /// Start makes the OS beep and wait for a key before it reads a tape.
    Tape,
    /// Frames since the beep
    TapeKey(u32),
}

/// Atari 400/800, XL or XE
pub struct Atari800System {
    pub(crate) cpu: Cpu6502<Bus>,
    palette: Vec<u32>,
    model: Model,
    region: Region,
    controllers: Controllers,
    /// BASIC on or off, if the user has chosen
    basic: Option<bool>,
    /// Sectors are there at once
    fast_disk: bool,
    artifact_colors: ArtifactColors,
    /// Board that the user has chosen
    mapper: Option<Mapper>,
    /// Image that the cartridge is from
    cartridge_file: Vec<u8>,
    loader: Loader,
    autostart: Autostart,
    /// Frame of ANTIC in which the machine was switched on
    start_frame: u64,
    /// Console keys on the first gamepad
    pad_keys: u8,
    pub(crate) instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

impl Default for Atari800System {
    fn default() -> Self {
        Self::new()
    }
}

impl Atari800System {
    pub fn new() -> Self {
        let model = Model::default();
        let mut system = Self {
            cpu: Cpu6502::new(Bus::new(bus::hardware(model, false))),
            palette: gtia::palette(),
            model,
            region: Region::Ntsc,
            controllers: Controllers::Joysticks,
            basic: None,
            fast_disk: true,
            artifact_colors: ArtifactColors::Off,
            mapper: None,
            cartridge_file: Vec::new(),
            loader: Loader::default(),
            autostart: Autostart::Done,
            start_frame: 0,
            pad_keys: 0,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        };
        system.reset();
        system
    }

    pub fn model(&self) -> Model {
        self.model
    }

    fn hardware_mut(&mut self) -> &mut Hardware {
        self.cpu.memory.hardware_mut()
    }

    /// Get mono audio samples (44.1 kHz)
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.hardware_mut().chips.pokey.take_samples(count)
    }

    /// Press or release a key, given by its USB HID usage (the SDL scancode)
    pub fn key_event(&mut self, usage: u32, pressed: bool) {
        if usage == RESET {
            if pressed {
                self.press_reset();
            }
            return;
        }
        if pressed {
            // The user has taken over
            self.finish_autostart();
        }
        let keyboard = &mut self.hardware_mut().board.inputs.keyboard;
        keyboard.key_event(usage, pressed);
        self.update_inputs();
    }

    /// Release all keys, for when the window loses the focus
    pub fn release_all_keys(&mut self) {
        self.hardware_mut().board.inputs.keyboard.release_all();
        self.update_inputs();
    }

    /// The Reset key, which keeps the memory
    pub fn press_reset(&mut self) {
        if bus::reset_key(self.hardware_mut()) {
            self.cpu.reset();
        }
    }

    /// Set the controller on port 0-3 from pressed buttons: bit 0 trigger,
    /// 1 Option, 2 Select, 3 Start, 4 up, 5 down, 6 left, 7 right.
    pub fn set_controller(&mut self, port: usize, state: u8) {
        const LINES: [(u8, u8); 4] = [
            (4, stick::UP),
            (5, stick::DOWN),
            (6, stick::LEFT),
            (7, stick::RIGHT),
        ];
        if port >= 4 {
            return;
        }
        let on = |bit: u8| state >> bit & 1 != 0;
        let lines = LINES.into_iter().filter(|&(bit, _)| on(bit));
        let lines = lines.fold(0, |lines, (_, line)| lines | line);
        if port == 0 {
            let keys = [(1, OPTION), (2, SELECT), (3, START)].into_iter();
            let keys = keys.filter(|&(bit, _)| on(bit));
            self.pad_keys = keys.fold(0, |keys, (_, key)| keys | key);
        }
        let inputs = &mut self.hardware_mut().board.inputs;
        inputs.sticks[port] = lines;
        inputs.triggers[port] = on(0);
        self.update_inputs();
    }

    /// Paddles are connected, which a mouse can turn.
    pub fn uses_mouse(&self) -> bool {
        self.controllers == Controllers::Paddles
    }

    /// Turn a paddle, in steps of which there are 228 from left to right.
    pub fn turn_paddle(&mut self, index: usize, steps: i32) {
        if let Some(paddles) = &mut self.hardware_mut().board.inputs.paddles {
            if let Some(paddle) = paddles.get_mut(index) {
                // The count falls to the right
                *paddle = (*paddle as i32 - steps).clamp(1, 228) as u8;
                self.update_inputs();
            }
        }
    }

    /// Press the button of a paddle, until the next [`Self::set_controller`].
    pub fn press_paddle_button(&mut self, index: usize) {
        if let Some(trigger) = self.hardware_mut().board.inputs.triggers.get_mut(index) {
            *trigger = true;
            self.update_inputs();
        }
    }

    /// Number of controller ports, or of paddles
    pub fn controller_ports(&self) -> usize {
        match self.controllers {
            Controllers::Joysticks if self.model.is_xl() => 2,
            _ => 4,
        }
    }

    fn update_inputs(&mut self) {
        let held = match self.autostart {
            Autostart::WithoutBasic => OPTION,
            Autostart::Tape => START | if self.is_basic_on() { 0 } else { OPTION },
            _ => 0,
        };
        let keys = self.pad_keys | held;
        let press_return = matches!(self.autostart, Autostart::TapeKey(30..=39));
        let hardware = self.hardware_mut();
        hardware.board.inputs.console_keys = keys;
        hardware.board.inputs.keyboard.press_return = press_return;
        hardware.board.update_inputs(&mut hardware.chips);
    }

    /// A cartridge of the user, not the one with BASIC
    fn has_cartridge_file(&self) -> bool {
        !self.cartridge_file.is_empty()
    }

    fn has_boot_disk(&self) -> bool {
        self.cpu.memory.hardware().board.serial.drives[0]
            .disk
            .is_some()
    }

    fn has_tape(&self) -> bool {
        self.cpu.memory.hardware().board.serial.has_tape()
    }

    /// Games do not want BASIC, which takes memory. Without one it is what there
    /// is to use.
    fn is_basic_default(&self) -> bool {
        !(self.has_cartridge_file()
            || self.loader.has_file()
            || self.has_boot_disk()
            || self.has_tape())
    }

    fn is_basic_on(&self) -> bool {
        self.basic.unwrap_or_else(|| self.is_basic_default())
    }

    fn finish_autostart(&mut self) {
        if self.autostart != Autostart::Done {
            self.autostart = Autostart::Done;
            self.update_inputs();
        }
    }

    /// Once a frame
    fn update_autostart(&mut self) {
        let frame = self.cpu.memory.hardware().chips.antic.frames();
        let time = frame.saturating_sub(self.start_frame);
        let next = match self.autostart {
            Autostart::Done => return,
            Autostart::WithoutBasic | Autostart::Tape if time >= START_TIME => Autostart::Done,
            Autostart::Tape if self.cpu.memory.hardware().board.has_beeped() => {
                Autostart::TapeKey(0)
            }
            Autostart::TapeKey(60) => Autostart::Done,
            Autostart::TapeKey(n) => Autostart::TapeKey(n + 1),
            same => same,
        };
        self.autostart = next;
        self.update_inputs();
    }

    /// Turn paddles with the d-pad.
    fn update_paddles(&mut self) {
        const SPEED: i32 = 4;
        if self.controllers != Controllers::Paddles {
            return;
        }
        let sticks = self.cpu.memory.hardware().board.inputs.sticks;
        for (i, stick) in sticks.into_iter().enumerate() {
            let on = |line: u8| (stick & line != 0) as i32;
            self.turn_paddle(i, SPEED * (on(stick::RIGHT) - on(stick::LEFT)));
        }
    }

    fn update_palette(&mut self) {
        self.palette = match self.region {
            Region::Ntsc => gtia::palette(),
            Region::Pal => gtia::pal_palette(),
        };
    }

    /// Make the machine again after a change of model or region, with the same
    /// media.
    fn rebuild(&mut self) {
        self.update_palette();
        let new = bus::hardware(self.model, self.region == Region::Pal);
        let old = std::mem::replace(self.hardware_mut(), new).board;
        let board = &mut self.hardware_mut().board;
        board.serial = old.serial;
        board.roms = old.roms;
        board.inputs = old.inputs;
        board.cartridge = old.cartridge;
        self.reset();
    }

    fn insert_cartridge(&mut self) -> Result<(), Atari800Error> {
        let cartridge = Cartridge::new(&self.cartridge_file, self.mapper)?;
        log(LogCategory::Bus, LogLevel::Info, || {
            let size = cartridge.size() / 1024;
            format!("Atari 800: {size} KB cartridge, {:?}", cartridge.mapper())
        });
        self.hardware_mut().board.cartridge = Some(cartridge);
        self.reset();
        Ok(())
    }

    /// Board that the cartridge is made for, as far as that can be seen
    fn detected_mapper(&self) -> Option<Mapper> {
        let (mapper, _) = Cartridge::identify(&self.cartridge_file).ok()?;
        Some(mapper)
    }

    /// The OS or a program calls the serial routine of the OS. Do what is asked
    /// for at once if possible.
    fn serial_call(&mut self) {
        const DISK: std::ops::RangeInclusive<u8> = FIRST_DRIVE..=FIRST_DRIVE + 7;
        const SUCCESS: u8 = 1;
        const TIMEOUT: u8 = 138;
        const REFUSED: u8 = 139;
        const FAILED: u8 = 144;
        const DSTATS: u16 = DCB + 3;
        const CRITIC: u16 = 0x42;

        let unit = peek(&self.cpu, DCB + 1);
        let device = peek(&self.cpu, DCB).wrapping_add(unit).wrapping_sub(1);
        if !DISK.contains(&device) {
            return;
        }
        if self.autostart == Autostart::WithoutBasic {
            self.finish_autostart();
        }
        if device == FIRST_DRIVE && self.loader.is_waiting() {
            self.loader.start(&mut self.cpu);
            return;
        }
        if !self.fast_disk {
            return;
        }
        let command = peek(&self.cpu, DCB + 2);
        let sector = peek_word(&self.cpu, DCB + 10);
        let buffer = peek_word(&self.cpu, DCB + 4);
        let len = peek_word(&self.cpu, DCB + 8);
        let drive = (device - FIRST_DRIVE) as usize;
        let drives = &mut self.hardware_mut().board.serial.drives;
        let action = match drives.get_mut(drive) {
            Some(drive) if drive.connected => Some(drive.execute(command, sector)),
            _ => None,
        };
        let status = match action {
            None => TIMEOUT,
            Some(Action::Refuse) => REFUSED,
            Some(Action::Send(ok, data)) => {
                for (i, byte) in data.into_iter().take(len as usize).enumerate() {
                    poke(&mut self.cpu, buffer.wrapping_add(i as u16), byte);
                }
                if ok {
                    SUCCESS
                } else {
                    FAILED
                }
            }
            Some(Action::Receive(expected)) => {
                let bytes = (0..len).map(|i| peek(&self.cpu, buffer.wrapping_add(i)));
                let data: Vec<u8> = bytes.collect();
                let drive = &mut self.hardware_mut().board.serial.drives[drive];
                if data.len() == expected && drive.receive(command, sector, &data) {
                    SUCCESS
                } else {
                    FAILED
                }
            }
        };
        poke(&mut self.cpu, DSTATS, status);
        poke(&mut self.cpu, CRITIC, 0);
        self.cpu.y = status;
        // The flags are those of Y
        self.cpu.status = self.cpu.status & 0x7D | status & 0x80;
        program::return_from_call(&mut self.cpu);
    }

    emu_core::impl_instruction_tracer_methods!();
    emu_core::impl_breakpoint_methods!();

    /// Get the breakpoint manager
    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }

    /// An empty disk with 90 KB, not formatted
    pub fn blank_disk() -> Vec<u8> {
        Disk::blank(Geometry::SINGLE)
    }
}

impl System for Atari800System {
    type Error = Atari800Error;

    fn frame_rate_hz(&self) -> f64 {
        let (clock, lines) = match self.region {
            Region::Ntsc => (bus::NTSC_CLOCK, antic::LINES_PER_FRAME),
            Region::Pal => (bus::PAL_CLOCK, antic::PAL_LINES_PER_FRAME),
        };
        clock / (antic::CYCLES_PER_LINE as f64 * lines as f64)
    }

    fn pixel_aspect(&self, _frame: &Frame) -> f64 {
        // Four pixels for each machine cycle
        let (clock, timing) = match self.region {
            Region::Ntsc => (bus::NTSC_CLOCK, TimingMode::Ntsc),
            Region::Pal => (bus::PAL_CLOCK, TimingMode::Pal),
        };
        emu_core::pixel_aspect::television(4.0 * clock, timing)
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        let hardware = self.cpu.memory.hardware();
        let os = if hardware.board.roms.has_os_for(self.model) {
            C::lle("OS", "Atari OS ROM").with_note("real ROM")
        } else {
            C::lle("OS", "AltirraOS").with_note("built-in replacement ROM")
        };
        let mut components = vec![
            C::processor("CPU", "MOS 6502C", Interpreter),
            C::lle("Video", "ANTIC + GTIA"),
            C::lle("Audio, input", "POKEY + PIA"),
            os,
        ];
        if hardware.board.serial.drives.iter().any(|d| d.connected) {
            let note = if self.fast_disk {
                "sectors at once"
            } else {
                "real speed"
            };
            components.push(C::hle("Disk", "Drive commands").with_note(note));
        }
        EmulationInfo::new(components)
    }

    fn reset(&mut self) {
        let has_basic = self.is_basic_on();
        // On the 400 and 800 BASIC is a cartridge
        if self.model == Model::Atari800 && !self.has_cartridge_file() {
            let board = &mut self.hardware_mut().board;
            board.cartridge = has_basic
                .then(|| Cartridge::new(board.roms.basic(), Some(Mapper::Standard)).ok())
                .flatten();
        }
        self.autostart = if self.has_tape() && !self.loader.has_file() {
            Autostart::Tape
        } else if self.model.is_xl() && !has_basic {
            Autostart::WithoutBasic
        } else {
            Autostart::Done
        };
        self.start_frame = self.cpu.memory.hardware().chips.antic.frames();
        self.loader.rewind();
        bus::power_on(self.hardware_mut());
        self.update_inputs();
        self.cpu.reset();
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        // Not again when a frame goes on after a breakpoint
        if self.breakpoint_manager.stopped_at().is_none() {
            self.update_autostart();
            self.update_paddles();
        }
        let frame = self.cpu.memory.hardware().chips.antic.frames();
        while self.cpu.memory.hardware().chips.antic.frames() == frame {
            let pc = self.cpu.pc;
            if self.breakpoint_manager.stops_at(pc as u32) {
                break;
            }
            if pc == SIOV && self.cpu.memory.hardware().board.is_os_visible() {
                self.serial_call();
            } else if pc == program::RETURN && self.loader.is_active() {
                self.loader.go_on(&mut self.cpu);
            }
            // The program may start at a breakpoint
            if self.cpu.pc != pc && self.breakpoint_manager.stops_at(self.cpu.pc as u32) {
                break;
            }
            if self.instruction_tracer.is_enabled() {
                self.trace_instruction();
            }
            machine::step_cpu(&mut self.cpu, &mut self.breakpoint_manager);
        }
        let hardware = self.cpu.memory.hardware();
        let pixels = hardware.chips.gtia.frame().iter();
        let mut pixels: Vec<u32> = pixels.map(|&c| self.palette[c as usize]).collect();
        if self.region == Region::Ntsc {
            add_artifact_colors(&mut pixels, self.artifact_colors);
        }
        Ok(Frame {
            pixels,
            width: gtia::FRAME_WIDTH as u32,
            height: gtia::FRAME_HEIGHT as u32,
        })
    }

    fn save_state(&self) -> Value {
        let cpu = CpuRegisters {
            a: self.cpu.a,
            x: self.cpu.x,
            y: self.cpu.y,
            sp: self.cpu.sp,
            status: self.cpu.status,
            pc: self.cpu.pc,
        };
        serde_json::json!({
            "version": SAVE_STATE_VERSION,
            "system": "atari800",
            "cpu": cpu,
            "hardware": *self.cpu.memory.hardware(),
            "loader": self.loader.position(),
            "autostart": (self.autostart, self.start_frame),
        })
    }

    fn load_state(&mut self, v: &Value) -> Result<(), serde_json::Error> {
        use serde::de::Error;
        if v["system"] != "atari800" || v["version"] != SAVE_STATE_VERSION {
            return Err(serde_json::Error::custom(
                "not a save state for this version of the Atari 800",
            ));
        }
        let cpu = CpuRegisters::deserialize(&v["cpu"])?;
        let hardware = Hardware::deserialize(&v["hardware"])?;
        let loader = Deserialize::deserialize(&v["loader"])?;
        // Not in states of version 0.0.44 and older
        let autostart = Option::deserialize(&v["autostart"])?;
        let is_pal = hardware.board.is_pal();
        self.model = hardware.board.model();
        self.region = if is_pal { Region::Pal } else { Region::Ntsc };
        self.update_palette();
        bus::restore(self.hardware_mut(), hardware);
        self.loader.set_position(loader);
        (self.autostart, self.start_frame) = autostart.unwrap_or((Autostart::Done, 0));
        self.update_inputs();
        self.cpu.a = cpu.a;
        self.cpu.x = cpu.x;
        self.cpu.y = cpu.y;
        self.cpu.sp = cpu.sp;
        self.cpu.status = cpu.status;
        self.cpu.pc = cpu.pc;
        Ok(())
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        let mapper = MachineOption::new("mapper", "Cartridge board", self.mapper);
        let mapper = match self.detected_mapper() {
            Some(detected) => mapper.automatic_is(detected),
            None => mapper,
        };
        vec![
            MachineOption::new("model", "Model", self.model).restarts(),
            MachineOption::new("region", "Region", self.region).restarts(),
            MachineOption::new("basic", "BASIC", self.basic)
                .automatic_is(self.is_basic_default())
                .restarts()
                .per_game(),
            MachineOption::new("fastdisk", "Fast disk drives", self.fast_disk),
            MachineOption::new("controllers", "Controllers", self.controllers).per_game(),
            MachineOption::new("artifacts", "NTSC artifact colors", self.artifact_colors)
                .per_game(),
            mapper.restarts().per_game(),
        ]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        match id {
            "model" => {
                let model = parse(id, value)?;
                if model != self.model {
                    self.model = model;
                    if !self.has_cartridge_file() {
                        self.hardware_mut().board.cartridge = None;
                    }
                    self.rebuild();
                }
            }
            "region" => {
                let region = parse(id, value)?;
                if region != self.region {
                    self.region = region;
                    self.rebuild();
                }
            }
            "basic" => {
                let basic = parse(id, value)?;
                if basic != self.basic {
                    self.basic = basic;
                    self.reset();
                }
            }
            "fastdisk" => self.fast_disk = parse(id, value)?,
            "artifacts" => self.artifact_colors = parse(id, value)?,
            "controllers" => {
                self.controllers = parse(id, value)?;
                let paddles = match self.controllers {
                    Controllers::Joysticks => None,
                    Controllers::Paddles => Some([114; 4]),
                };
                self.hardware_mut().board.inputs.paddles = paddles;
                self.update_inputs();
            }
            "mapper" => {
                let mapper = parse(id, value)?;
                if mapper != self.mapper {
                    self.mapper = mapper;
                    if self.has_cartridge_file() {
                        // The image has been accepted before
                        let _ = self.insert_cartridge();
                    }
                }
            }
            _ => return Err(OptionError::unknown_option(id)),
        }
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        use MountKind::{Disk, Firmware, Game};
        let mount = |id: &str, name: &str, extensions: &[&str], kind| MountPointInfo {
            id: id.to_string(),
            name: name.to_string(),
            extensions: extensions.iter().map(|e| e.to_string()).collect(),
            required: false,
            kind,
        };
        let disk = ["atr", "xfd"];
        vec![
            mount(CARTRIDGE, "Cartridge", &["car", "rom", "bin"], Game),
            mount(PROGRAM, "Program", &["xex", "com", "exe", "obx"], Game),
            mount(DISKS[0], "Disk in drive 1", &disk, Disk),
            mount(DISKS[1], "Disk in drive 2", &disk, Disk),
            mount(DISKS[2], "Disk in drive 3", &disk, Disk),
            mount(DISKS[3], "Disk in drive 4", &disk, Disk),
            mount(CASSETTE, "Cassette tape", &["cas"], Disk),
            mount(OS_ROM, "Operating system", &["rom", "bin"], Firmware),
            mount(BASIC_ROM, "BASIC", &["rom", "bin"], Firmware),
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        if let Some(drive) = DISKS.iter().position(|id| *id == mount_point_id) {
            let disk = Disk::from_image(data).ok_or(Atari800Error::InvalidDisk)?;
            // The computer starts from the first disk. Later ones do not disturb
            // the running program.
            let starts = drive == 0
                && !self.cpu.memory.hardware().board.serial.drives[0].connected
                && !self.has_cartridge_file()
                && !self.loader.has_file();
            self.hardware_mut().board.serial.drives[drive].insert(disk);
            if starts {
                self.reset();
            }
            return Ok(());
        }
        match mount_point_id {
            CARTRIDGE => {
                Cartridge::identify(data)?;
                self.cartridge_file = data.to_vec();
                return self.insert_cartridge();
            }
            PROGRAM => {
                if !program::is_program(data) {
                    return Err(Atari800Error::InvalidProgram);
                }
                self.loader = Loader::new(data.to_vec());
            }
            CASSETTE => {
                let times = tape::parse(data)?;
                let is_first = !self.has_tape();
                self.hardware_mut().board.serial.insert_tape(times);
                if !is_first || self.has_boot_disk() {
                    return Ok(());
                }
            }
            OS_ROM => {
                if !self.hardware_mut().board.roms.set_os(data) {
                    return Err(Atari800Error::InvalidOs(data.len()));
                }
            }
            BASIC_ROM => {
                if data.len() != BASIC_SIZE {
                    return Err(Atari800Error::InvalidBasic(data.len()));
                }
                self.hardware_mut().board.roms.set_basic(Some(data));
            }
            other => return Err(Atari800Error::InvalidMountPoint(other.to_string())),
        }
        self.reset();
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        if let Some(drive) = DISKS.iter().position(|id| *id == mount_point_id) {
            self.hardware_mut().board.serial.drives[drive].disk = None;
            return Ok(());
        }
        match mount_point_id {
            CARTRIDGE => {
                self.cartridge_file.clear();
                self.hardware_mut().board.cartridge = None;
            }
            PROGRAM => self.loader = Loader::default(),
            CASSETTE => {
                self.hardware_mut().board.serial.eject_tape();
                return Ok(());
            }
            OS_ROM => self.hardware_mut().board.roms.remove_os(),
            BASIC_ROM => self.hardware_mut().board.roms.set_basic(None),
            other => return Err(Atari800Error::InvalidMountPoint(other.to_string())),
        }
        self.reset();
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        let board = &self.cpu.memory.hardware().board;
        match mount_point_id {
            CARTRIDGE => self.has_cartridge_file(),
            PROGRAM => self.loader.has_file(),
            CASSETTE => board.serial.has_tape(),
            OS_ROM => board.roms.has_os(),
            BASIC_ROM => board.roms.has_basic(),
            id => {
                let drive = DISKS.iter().position(|disk| *disk == id);
                drive.is_some_and(|drive| board.serial.drives[drive].disk.is_some())
            }
        }
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        let drive = DISKS.iter().position(|disk| *disk == mount_point_id)?;
        let hardware = self.cpu.memory.hardware();
        let disk = hardware.board.serial.drives[drive].disk.as_ref()?;
        disk.is_modified()
            .then(|| Cow::Owned(disk.image().to_vec()))
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if let Some(drive) = DISKS.iter().position(|disk| *disk == mount_point_id) {
            if let Some(disk) = &mut self.hardware_mut().board.serial.drives[drive].disk {
                disk.mark_saved();
            }
        }
    }

    fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger> {
        Some(self)
    }

    fn get_total_cycles(&self) -> u64 {
        self.cpu.memory.hardware().cycles
    }
}
