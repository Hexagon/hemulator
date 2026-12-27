//! Atari 2600 (Video Computer System) emulation
//!
//! The console (1977) has no video memory: the program feeds the video chip
//! while the TV draws the line. Everything is therefore emulated in step with
//! the color clock, three of which make a CPU cycle:
//!
//! - **CPU**: 6507 at 1.19 MHz, a 6502 with 13 address lines
//!   ([`emu_core::cpu_6502`])
//! - **[`tia`]**: video, sound and input ports
//! - **RIOT**: 128 bytes of RAM, ports and timer ([`emu_core::mos_6532`])
//! - **[`cartridge`]**: ROM up to 512 KB with the known bank switching boards
//! - **[`television`]**: makes pictures out of the scanlines, and tells NTSC
//!   from PAL games
//! - **[`controller`]**: joysticks, paddles, keypads and more
//!
//! # Example
//!
//! ```no_run
//! use emu_atari2600::Atari2600System;
//! use emu_core::System;
//!
//! let mut system = Atari2600System::new();
//! let rom = std::fs::read("game.a26").unwrap();
//! system.mount("Cartridge", &rom).unwrap();
//! let frame = system.step_frame().unwrap(); // 320x228 pixels
//! ```

mod bus;
pub mod cartridge;
pub mod controller;
mod debugger;
pub mod television;
pub mod tia;

use bus::{Atari2600Bus, Hardware};
use cartridge::{Cartridge, CartridgeError, ScoreFlash};
use controller::{Controller, ControllerKind};
use emu_core::cpu_6502::Cpu6502;
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::{types::Frame, MountKind, MountPointInfo, System};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use television::Standard;
use thiserror::Error;

pub use bus::Switches;
pub use debugger::{DebugInfo, InspectorData};

/// Every pixel of the TIA is doubled, as they are about twice as wide as
/// high.
pub const DISPLAY_WIDTH: usize = 2 * tia::LINE_WIDTH;

/// Mount points
const CARTRIDGE: &str = "Cartridge";
/// Save file of a cartridge with flash memory for scores, or of the SaveKey
const SAVE_RAM: &str = "SaveRam";

const SAVE_STATE_VERSION: u64 = 2;

#[derive(Debug, Error)]
pub enum Atari2600Error {
    #[error("Cartridge error: {0}")]
    Cartridge(#[from] CartridgeError),
    #[error("Invalid mount point: {0}")]
    InvalidMountPoint(String),
    #[error("No cartridge is inserted")]
    NoSaveMemory,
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

/// Atari 2600 system
pub struct Atari2600System {
    cpu: Cpu6502<Atari2600Bus>,
    /// Television standard; `None` chooses it by the game
    standard: Option<Standard>,
    /// Emulated time of the last frame in seconds
    last_frame_seconds: f64,
    instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

impl Default for Atari2600System {
    fn default() -> Self {
        Self::new()
    }
}

impl Atari2600System {
    pub fn new() -> Self {
        let mut system = Self {
            cpu: Cpu6502::new(Atari2600Bus::new()),
            standard: None,
            last_frame_seconds: 1.0 / Standard::default().frame_rate(),
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        };
        system.reset();
        system
    }

    fn hardware_mut(&mut self) -> &mut Hardware {
        self.cpu.memory.hardware_mut()
    }

    /// Look at the flash memory for scores, if the cartridge has one.
    fn score_flash<T>(&self, look: impl FnOnce(&ScoreFlash) -> T) -> Option<T> {
        let hardware = self.cpu.memory.hardware();
        hardware.cartridge.as_ref()?.score_flash().map(look)
    }

    /// The save file belongs to the SaveKey: a cartridge is inserted that has no
    /// memory for scores itself.
    fn saves_in_key(&self) -> bool {
        let hardware = self.cpu.memory.hardware();
        let cartridge = hardware.cartridge.as_ref();
        cartridge.is_some_and(|c| c.score_flash().is_none())
    }

    fn score_flash_mut(&mut self) -> Option<&mut ScoreFlash> {
        self.hardware_mut().cartridge.as_mut()?.score_flash_mut()
    }

    /// Get mono audio samples (44.1 kHz)
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.hardware_mut().tia.audio.take_samples(count)
    }

    /// Set the television standard, or `None` to choose NTSC or PAL by the
    /// number of lines the game draws. Resets the console.
    pub fn set_standard(&mut self, standard: Option<Standard>) {
        if self.standard != standard {
            self.standard = standard;
            self.reset();
        }
    }

    /// Television standard chosen, `None` = automatic
    pub fn chosen_standard(&self) -> Option<Standard> {
        self.standard
    }

    /// Television standard in use
    pub fn standard(&self) -> Standard {
        self.cpu.memory.hardware().television.standard()
    }

    /// Size of the picture in pixels
    pub fn display_size(&self) -> (usize, usize) {
        (DISPLAY_WIDTH, self.standard().height())
    }

    /// Set the state of a controller (port 0 = left, 1 = right).
    pub fn set_controller(&mut self, port: usize, controller: Controller) {
        self.hardware_mut().set_controller(port, controller);
    }

    /// Set the state of the second joystick of a QuadTari.
    pub fn set_second_controller(&mut self, port: usize, controller: Controller) {
        self.hardware_mut().set_second_controller(port, controller);
    }

    /// State of the controller in a port
    pub fn controller(&self, port: usize) -> Controller {
        self.cpu.memory.hardware().controller(port)
    }

    /// Plug in a kind of controller, or `None` to find out what the game
    /// wants: paddles, keypads and light guns are recognized, otherwise it is
    /// a joystick.
    pub fn choose_controller(&mut self, port: usize, kind: Option<ControllerKind>) {
        self.hardware_mut().choose_controller(port, kind);
    }

    /// Kind of controller chosen for a port, `None` = automatic
    pub fn chosen_controller(&self, port: usize) -> Option<ControllerKind> {
        self.cpu.memory.hardware().chosen_controller(port)
    }

    /// Kind of controller in use in a port
    pub fn controller_kind(&self, port: usize) -> ControllerKind {
        self.cpu.memory.hardware().controller_kind(port)
    }

    /// Set the switches on the console.
    pub fn set_switches(&mut self, switches: Switches) {
        self.hardware_mut().set_switches(switches);
    }

    pub fn switches(&self) -> Switches {
        self.cpu.memory.hardware().switches()
    }

    emu_core::impl_instruction_tracer_methods!();
    emu_core::impl_breakpoint_methods!();

    /// Get the breakpoint manager
    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }
}

impl System for Atari2600System {
    type Error = Atari2600Error;

    fn frame_rate_hz(&self) -> f64 {
        // Programs count the lines themselves; most come close to the standard
        self.standard().frame_rate()
    }

    fn last_frame_seconds(&self) -> f64 {
        self.last_frame_seconds
    }

    fn pixel_aspect(&self, _frame: &Frame) -> f64 {
        use emu_core::apu::TimingMode;

        let standard = self.standard();
        let timing = match standard {
            Standard::Ntsc => TimingMode::Ntsc,
            Standard::Pal | Standard::Secam => TimingMode::Pal,
        };
        // The frame has two pixels for each color clock
        emu_core::pixel_aspect::television(2.0 * standard.color_clock(), timing)
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        let mut components = vec![
            C::processor("CPU", "MOS 6507", Interpreter),
            C::lle("Video, audio", "TIA"),
            C::lle("RAM, I/O, timer", "MOS 6532 RIOT"),
        ];
        let driver = "the driver's functions are built in, and calls take no CPU time";
        if let Some(cartridge) = &self.cpu.memory.hardware().cartridge {
            match cartridge.scheme() {
                cartridge::Scheme::Dpc => components.push(C::lle("Cartridge", "DPC")),
                cartridge::Scheme::Supercharger => components
                    .push(C::hle("BIOS", "Supercharger").with_note("tape loads are instant")),
                scheme @ (cartridge::Scheme::DpcPlus | cartridge::Scheme::Cdf { .. }) => {
                    components.push(C::processor("Cartridge CPU", "ARM7TDMI", Interpreter));
                    let name = format!("{} driver", scheme.name());
                    components.push(C::hle("Cartridge", name).with_note(driver));
                }
                _ => {}
            }
        }
        EmulationInfo::new(components)
    }

    fn reset(&mut self) {
        self.cpu.memory.power_cycle(self.standard);
        self.cpu.reset();
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        let frame = self.cpu.memory.hardware().television.frames();
        let start = self.cpu.memory.hardware().cycles;
        // The frame can end with a change of standard
        let color_clock = self.standard().color_clock();
        while self.cpu.memory.hardware().television.frames() == frame {
            if self.breakpoint_manager.stops_at(self.cpu.pc as u32) {
                break;
            }
            if self.instruction_tracer.is_enabled() {
                self.trace_instruction();
            }
            emu_core::watched_call!(self.breakpoint_manager, self.cpu.step());
        }
        let hardware = self.cpu.memory.hardware();
        let clocks = (hardware.cycles - start) * u64::from(bus::CLOCKS_PER_CYCLE);
        self.last_frame_seconds = clocks as f64 / color_clock;
        let palette = tia::palette(hardware.television.standard());
        let picture = hardware.television.picture();
        Ok(Frame {
            width: DISPLAY_WIDTH as u32,
            height: (picture.len() / tia::LINE_WIDTH) as u32,
            pixels: picture
                .iter()
                .flat_map(|&c| [palette[c as usize >> 1]; 2])
                .collect(),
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
            "system": "atari2600",
            "cpu": cpu,
            "hardware": *self.cpu.memory.hardware(),
        })
    }

    fn load_state(&mut self, v: &Value) -> Result<(), serde_json::Error> {
        use serde::de::Error;
        if v["system"] != "atari2600" || v["version"] != SAVE_STATE_VERSION {
            return Err(serde_json::Error::custom(
                "not a save state for this version of the Atari 2600",
            ));
        }
        let cpu = CpuRegisters::deserialize(&v["cpu"])?;
        let hardware = Hardware::deserialize(&v["hardware"])?;
        let same_cartridge = match (&hardware.cartridge, &self.cpu.memory.hardware().cartridge) {
            (Some(saved), Some(inserted)) => saved.matches(inserted),
            (None, None) => true,
            _ => false,
        };
        if !same_cartridge {
            return Err(serde_json::Error::custom(
                "the save state is for another cartridge",
            ));
        }
        self.cpu.memory.restore(hardware);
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
        let controller = |id, label, port| {
            MachineOption::new(id, label, self.chosen_controller(port))
                .automatic_is(self.controller_kind(port))
                .per_game()
        };
        let switches = self.switches();
        let [left, right] = switches.difficulty_a;
        vec![
            controller("controllers1", "Left controller", 0),
            controller("controllers2", "Right controller", 1),
            MachineOption::new("standard", "Television", self.chosen_standard())
                .automatic_is(self.standard())
                .per_game()
                .restarts(),
            MachineOption::new("difficulty_a1", "Left difficulty A (hard)", left),
            MachineOption::new("difficulty_a2", "Right difficulty A (hard)", right),
            MachineOption::new(
                "black_and_white",
                "Black and white TV",
                switches.black_and_white,
            ),
        ]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        let mut switches = self.switches();
        match id {
            "controllers1" => self.choose_controller(0, parse(id, value)?),
            "controllers2" => self.choose_controller(1, parse(id, value)?),
            "standard" => self.set_standard(parse(id, value)?),
            "difficulty_a1" => switches.difficulty_a[0] = parse(id, value)?,
            "difficulty_a2" => switches.difficulty_a[1] = parse(id, value)?,
            "black_and_white" => switches.black_and_white = parse(id, value)?,
            _ => return Err(OptionError::unknown_option(id)),
        }
        self.set_switches(switches);
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        vec![
            MountPointInfo {
                id: CARTRIDGE.to_string(),
                name: "Cartridge Slot".to_string(),
                extensions: ["a26", "bin", "rom"].map(String::from).to_vec(),
                required: true,
                kind: MountKind::Game,
            },
            MountPointInfo {
                id: SAVE_RAM.to_string(),
                name: "Save RAM".to_string(),
                extensions: ["sav", "srm"].map(String::from).to_vec(),
                required: false,
                kind: MountKind::Save,
            },
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        if mount_point_id == SAVE_RAM {
            if self.saves_in_key() {
                self.hardware_mut().save_key.attach_file(data);
                return Ok(());
            }
            let flash = self.score_flash_mut();
            flash.ok_or(Atari2600Error::NoSaveMemory)?.attach_file(data);
            return Ok(());
        }
        if mount_point_id != CARTRIDGE {
            return Err(Atari2600Error::InvalidMountPoint(
                mount_point_id.to_string(),
            ));
        }
        let cartridge = Cartridge::new(data)?;
        self.reset();
        // A new cartridge starts with its first game, so it is not power
        // cycled again
        self.hardware_mut().insert(Some(cartridge));
        self.cpu.reset();
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        if mount_point_id == SAVE_RAM {
            if let Some(flash) = self.score_flash_mut() {
                flash.detach_file();
            }
            self.hardware_mut().save_key.detach_file();
            return Ok(());
        }
        if mount_point_id != CARTRIDGE {
            return Err(Atari2600Error::InvalidMountPoint(
                mount_point_id.to_string(),
            ));
        }
        self.hardware_mut().insert(None);
        self.reset();
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            CARTRIDGE => self.cpu.memory.hardware().cartridge.is_some(),
            SAVE_RAM if self.saves_in_key() => self.cpu.memory.hardware().save_key.has_file(),
            SAVE_RAM => self.score_flash(ScoreFlash::has_file) == Some(true),
            _ => false,
        }
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        let hardware = self.cpu.memory.hardware();
        hardware.cartridge.as_ref().map(|_| SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        if mount_point_id != SAVE_RAM {
            return None;
        }
        if self.saves_in_key() {
            let hardware = self.cpu.memory.hardware();
            return hardware.save_key.unsaved().map(|d| Cow::Owned(d.to_vec()));
        }
        self.score_flash(|flash| flash.unsaved().map(|data| Cow::Owned(data.to_vec())))?
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if mount_point_id == SAVE_RAM {
            if let Some(flash) = self.score_flash_mut() {
                flash.mark_saved();
            } else {
                self.hardware_mut().save_key.mark_saved();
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

#[cfg(test)]
mod tests;
