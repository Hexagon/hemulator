//! Atari 7800 ProSystem emulation
//!
//! The 7800 (1986) adds a new video chip and more memory to the parts of the
//! Atari 2600:
//!
//! - **CPU**: 6502C at 1.79 MHz ([`emu_core::cpu_6502`])
//! - **[`maria`]**: video from display lists in memory
//! - **TIA**: only its sound and input lines ([`emu_core::apu::tia`])
//! - **RIOT**: joysticks, switches, timer and a little RAM
//!   ([`emu_core::mos_6532`])
//! - **[`high_score`]**: the High Score Cart
//! - **[`cartridge`]**: ROM boards with bank switching, RAM and POKEY
//!
//! The BIOS only checks the cartridge's signature and shows the logo. Without
//! one, the cartridge starts at once.
//!
//! # Example
//!
//! ```no_run
//! use emu_atari7800::Atari7800System;
//! use emu_core::System;
//!
//! let mut system = Atari7800System::new();
//! let rom = std::fs::read("game.a78").unwrap();
//! system.mount("Cartridge", &rom).unwrap();
//! let frame = system.step_frame().unwrap(); // 320x240 pixels
//! ```

mod bus;
pub mod cartridge;
pub mod controller;
mod debugger;
pub mod high_score;
pub mod maria;

use bus::{Atari7800Bus, Hardware};
use cartridge::{Cartridge, CartridgeError};
use controller::{Controller, Switches};
use emu_core::cpu_6502::Cpu6502;
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::{types::Frame, MountKind, MountPointInfo, System};
use high_score::HighScoreCart;
use maria::Standard;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use thiserror::Error;

pub use debugger::DebugInfo;

pub const DISPLAY_WIDTH: usize = maria::LINE_WIDTH;

/// Sizes of the NTSC and PAL BIOS
const BIOS_SIZES: [usize; 2] = [0x1000, 0x4000];

/// Save file of the SaveKey, one for each game
const SAVE_RAM: &str = "SaveRam";
const HIGH_SCORE_ROM: &str = "HighScoreCart";
/// Scores in the High Score Cart, for all games
const HIGH_SCORE_RAM: &str = "HighScoreRam";

const SAVE_STATE_VERSION: u64 = 1;

#[derive(Debug, Error)]
pub enum Atari7800Error {
    #[error("Cartridge error: {0}")]
    Cartridge(#[from] CartridgeError),
    #[error("Invalid BIOS size: {0} bytes (expected 4 or 16 KB)")]
    InvalidBios(usize),
    #[error("Invalid High Score Cart size: {0} bytes (expected 4 KB)")]
    InvalidHighScoreCart(usize),
    #[error("No cartridge is inserted")]
    NoCartridge,
    #[error("There is no High Score Cart: mount its ROM first")]
    NoHighScoreCart,
    #[error("Invalid mount point: {0}")]
    InvalidMountPoint(String),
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

/// Atari 7800 system
pub struct Atari7800System {
    cpu: Cpu6502<Atari7800Bus>,
    palette: Vec<u32>,
    instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

impl Default for Atari7800System {
    fn default() -> Self {
        Self::new()
    }
}

impl Atari7800System {
    pub fn new() -> Self {
        let mut system = Self {
            cpu: Cpu6502::new(Atari7800Bus::new()),
            palette: maria::palette(Standard::Ntsc),
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        };
        system.reset();
        system
    }

    fn hardware_mut(&mut self) -> &mut Hardware {
        self.cpu.memory.hardware_mut()
    }

    /// Insert a cartridge, with an empty SaveKey: each game has a file for it,
    /// although a real one is for all games.
    fn insert(&mut self, cartridge: Option<Cartridge>) {
        let hardware = self.hardware_mut();
        hardware.memory.cartridge = cartridge;
        hardware.save_key = Default::default();
        self.reset();
    }

    /// Get mono audio samples (44.1 kHz)
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.hardware_mut().take_samples(count)
    }

    /// Set the state of a joystick (port 0 = left, 1 = right).
    pub fn set_controller(&mut self, port: usize, controller: Controller) {
        self.hardware_mut().set_controller(port, controller);
    }

    pub fn controller(&self, port: usize) -> Controller {
        self.cpu.memory.hardware().controller(port)
    }

    pub fn controller_kind(&self, port: usize) -> controller::ControllerKind {
        self.cpu.memory.hardware().controller_kind(port)
    }

    /// Aim the first connected light gun.
    pub fn set_light_gun(&mut self, aim: Option<[f32; 2]>, trigger: bool) {
        if let Some(port) =
            (0..2).find(|&port| self.controller_kind(port) == controller::ControllerKind::LightGun)
        {
            self.hardware_mut()
                .set_light_gun(port, controller::LightGun { aim, trigger });
        }
    }

    pub fn uses_light_gun(&self) -> bool {
        (0..2).any(|port| self.controller_kind(port) == controller::ControllerKind::LightGun)
    }

    fn mouse_port(&self) -> Option<usize> {
        (0..2).find(|&port| {
            let kind = self.controller_kind(port);
            kind.rolls() || kind == controller::ControllerKind::Paddles
        })
    }

    pub fn uses_mouse(&self) -> bool {
        self.mouse_port().is_some()
    }

    /// Turn the first paddle or move the first relative-motion controller.
    /// Mouse motion is in the frontend's existing 7800 units.
    pub fn roll(&mut self, steps: [f32; 2], button: bool) {
        if let Some(port) = self.mouse_port() {
            if self.controller_kind(port) == controller::ControllerKind::Paddles {
                let mut c = self.controller(port);
                // The frontend scales 7800 motion by 0.4, unlike the 2600.
                c.paddles[0] = (c.paddles[0] - steps[0] / 240.0).clamp(0.0, 1.0);
                c.paddle_buttons[0] |= button;
                self.set_controller(port, c);
            } else {
                self.hardware_mut().roll(port, steps, button);
            }
        }
    }

    pub fn roll_controller(&mut self, port: usize, steps: [f32; 2], button: bool) {
        self.hardware_mut().roll(port, steps, button);
    }

    /// Set the switches on the console.
    pub fn set_switches(&mut self, switches: Switches) {
        self.hardware_mut().set_switches(switches);
    }

    pub fn switches(&self) -> Switches {
        self.cpu.memory.hardware().switches()
    }

    /// Insert a cartridge known to be European (see
    /// [`Cartridge::new_european`]): raw European dumps are PAL games.
    pub fn mount_european_cartridge(&mut self, data: &[u8]) -> Result<(), Atari7800Error> {
        self.insert(Some(Cartridge::new_european(data)?));
        Ok(())
    }

    /// Television standard, chosen by the cartridge
    pub fn standard(&self) -> Standard {
        self.cpu.memory.hardware().maria.standard()
    }

    /// Size of the picture in pixels
    pub fn display_size(&self) -> (usize, usize) {
        (DISPLAY_WIDTH, self.standard().height())
    }

    emu_core::impl_instruction_tracer_methods!();
    emu_core::impl_breakpoint_methods!();

    /// Get the breakpoint manager
    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }

    /// Execute one instruction and the interrupt sequence that follows it, if
    /// any.
    fn step_cpu(&mut self) {
        let op = emu_core::cpu_6502::Memory6502::peek(&self.cpu.memory, self.cpu.pc);
        let cycles = emu_core::watched_call!(self.breakpoint_manager, self.cpu.step());
        // The interrupt line is sampled in the next to last cycle, but a taken
        // branch within a page has already done it one cycle earlier.
        let taken_branch = op & 0x1F == 0x10 && cycles == 3;
        if self.hardware_mut().take_nmi(1 + taken_branch as u8) {
            emu_core::watched_call!(self.breakpoint_manager, self.cpu.trigger_nmi());
        }
    }
}

impl System for Atari7800System {
    type Error = Atari7800Error;

    fn frame_rate_hz(&self) -> f64 {
        let standard = self.standard();
        standard.clock() / (maria::LINE_CLOCKS as f64 * standard.lines() as f64)
    }

    fn pixel_aspect(&self, _frame: &Frame) -> f64 {
        use emu_core::apu::TimingMode;

        let standard = self.standard();
        let timing = match standard {
            Standard::Ntsc => TimingMode::Ntsc,
            Standard::Pal => TimingMode::Pal,
        };
        // A pixel takes one clock of MARIA
        emu_core::pixel_aspect::television(standard.clock(), timing)
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        let hardware = self.cpu.memory.hardware();
        let mut components = vec![
            C::processor("CPU", "MOS 6502C", Interpreter),
            C::lle("Video", "MARIA"),
            C::lle("Audio, input", "TIA"),
            C::lle("I/O, timer", "MOS 6532 RIOT"),
        ];
        if hardware.pokey.is_some() {
            components.push(C::lle("Cartridge audio", "POKEY"));
        }
        if hardware.memory.bios.is_some() {
            components.push(C::lle("BIOS", "7800 BIOS ROM").with_note("real ROM"));
        }
        if hardware.memory.high_score.is_some() {
            components.push(C::lle("Scores", "High Score Cart").with_note("real ROM"));
        }
        EmulationInfo::new(components)
    }

    fn reset(&mut self) {
        self.hardware_mut().reset();
        self.palette = maria::palette(self.standard());
        self.cpu.reset();
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        let frame = self.cpu.memory.hardware().maria.frames();
        while self.cpu.memory.hardware().maria.frames() == frame {
            if self.breakpoint_manager.stops_at(self.cpu.pc as u32) {
                break;
            }
            if self.instruction_tracer.is_enabled() {
                self.trace_instruction();
            }
            self.step_cpu();
        }
        let hardware = self.cpu.memory.hardware();
        if let Some(cartridge) = &hardware.memory.cartridge {
            cartridge.check()?;
        }
        let pixels = hardware.maria.frame().iter();
        Ok(Frame {
            pixels: pixels.map(|&c| self.palette[c as usize]).collect(),
            width: DISPLAY_WIDTH as u32,
            height: hardware.maria.standard().height() as u32,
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
            "system": "atari7800",
            "cpu": cpu,
            "hardware": *self.cpu.memory.hardware(),
        })
    }

    fn load_state(&mut self, v: &Value) -> Result<(), serde_json::Error> {
        use serde::de::Error;
        if v["system"] != "atari7800" || v["version"] != SAVE_STATE_VERSION {
            return Err(serde_json::Error::custom(
                "not a save state for this version of the Atari 7800",
            ));
        }
        let cpu = CpuRegisters::deserialize(&v["cpu"])?;
        let hardware = Hardware::deserialize(&v["hardware"])?;
        if !self.cpu.memory.restore(hardware) {
            return Err(serde_json::Error::custom(
                "save state for another cartridge or without the BIOS",
            ));
        }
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
        let [left, right] = self.switches().difficulty;
        let hardware = self.cpu.memory.hardware();
        vec![
            MachineOption::new(
                "controllers1",
                "Left controller",
                hardware.chosen_controller(0),
            )
            .automatic_is(hardware.detected_controller(0))
            .per_game(),
            MachineOption::new(
                "controllers2",
                "Right controller",
                hardware.chosen_controller(1),
            )
            .automatic_is(hardware.detected_controller(1))
            .per_game(),
            MachineOption::new("difficulty_a1", "Left difficulty A (hard)", left),
            MachineOption::new("difficulty_a2", "Right difficulty A (hard)", right),
        ]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        let mut switches = self.switches();
        match id {
            "controllers1" | "controllers2" => {
                let kind = parse(id, value)?;
                self.hardware_mut()
                    .choose_controller(usize::from(id == "controllers2"), kind);
                return Ok(());
            }
            "difficulty_a1" => switches.difficulty[0] = parse(id, value)?,
            "difficulty_a2" => switches.difficulty[1] = parse(id, value)?,
            _ => return Err(OptionError::unknown_option(id)),
        }
        self.set_switches(switches);
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        let extensions = |list: &[&str]| list.iter().map(|e| e.to_string()).collect();
        vec![
            MountPointInfo {
                id: "BIOS".to_string(),
                name: "BIOS ROM".to_string(),
                extensions: extensions(&["bin", "rom"]),
                required: false,
                kind: MountKind::Firmware,
            },
            MountPointInfo {
                id: "Cartridge".to_string(),
                name: "Cartridge Slot".to_string(),
                extensions: extensions(&["a78", "bin", "rom"]),
                required: true,
                kind: MountKind::Game,
            },
            MountPointInfo {
                id: SAVE_RAM.to_string(),
                name: "SaveKey".to_string(),
                extensions: extensions(&["sav", "srm", "dat"]),
                required: false,
                kind: MountKind::Save,
            },
            MountPointInfo {
                id: HIGH_SCORE_ROM.to_string(),
                name: "High Score Cart ROM".to_string(),
                extensions: extensions(&["bin", "rom"]),
                required: false,
                kind: MountKind::Firmware,
            },
            MountPointInfo {
                id: HIGH_SCORE_RAM.to_string(),
                name: "Scores in the High Score Cart".to_string(),
                extensions: extensions(&["ram", "sav", "srm"]),
                required: false,
                kind: MountKind::Save,
            },
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        match mount_point_id {
            "BIOS" => {
                if !BIOS_SIZES.contains(&data.len()) {
                    return Err(Atari7800Error::InvalidBios(data.len()));
                }
                self.hardware_mut().memory.bios = Some(data.to_vec());
            }
            "Cartridge" => {
                self.insert(Some(Cartridge::new(data)?));
                return Ok(());
            }
            SAVE_RAM => {
                let hardware = self.hardware_mut();
                if hardware.memory.cartridge.is_none() {
                    return Err(Atari7800Error::NoCartridge);
                }
                hardware.save_key.attach_file(data);
                return Ok(());
            }
            HIGH_SCORE_ROM => {
                let cart = HighScoreCart::new(data);
                let cart = cart.ok_or(Atari7800Error::InvalidHighScoreCart(data.len()))?;
                let slot = &mut self.hardware_mut().memory.high_score;
                *slot = Some(cart.with_scores_of(slot.take()));
            }
            HIGH_SCORE_RAM => {
                let cart = &mut self.hardware_mut().memory.high_score;
                let cart = cart.as_mut().ok_or(Atari7800Error::NoHighScoreCart)?;
                cart.attach_file(data);
                return Ok(());
            }
            other => return Err(Atari7800Error::InvalidMountPoint(other.to_string())),
        }
        self.reset();
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        match mount_point_id {
            "BIOS" => self.hardware_mut().memory.bios = None,
            "Cartridge" => {
                self.insert(None);
                return Ok(());
            }
            SAVE_RAM => {
                self.hardware_mut().save_key.detach_file();
                return Ok(());
            }
            HIGH_SCORE_ROM => self.hardware_mut().memory.high_score = None,
            HIGH_SCORE_RAM => {
                if let Some(cart) = &mut self.hardware_mut().memory.high_score {
                    cart.detach_file();
                }
                return Ok(());
            }
            other => return Err(Atari7800Error::InvalidMountPoint(other.to_string())),
        }
        // Removing the cartridge cuts the power
        self.reset();
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        let hardware = self.cpu.memory.hardware();
        let high_score = hardware.memory.high_score.as_ref();
        match mount_point_id {
            "BIOS" => hardware.memory.bios.is_some(),
            "Cartridge" => hardware.memory.cartridge.is_some(),
            SAVE_RAM => hardware.save_key.has_file(),
            HIGH_SCORE_ROM => high_score.is_some(),
            HIGH_SCORE_RAM => high_score.is_some_and(HighScoreCart::has_file),
            _ => false,
        }
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        let hardware = self.cpu.memory.hardware();
        hardware.memory.cartridge.as_ref().map(|_| SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        let hardware = self.cpu.memory.hardware();
        let unsaved = match mount_point_id {
            SAVE_RAM => hardware.save_key.unsaved(),
            HIGH_SCORE_RAM => hardware.memory.high_score.as_ref()?.unsaved(),
            _ => None,
        };
        unsaved.map(|data| Cow::Owned(data.to_vec()))
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        let hardware = self.hardware_mut();
        match mount_point_id {
            SAVE_RAM => hardware.save_key.mark_saved(),
            HIGH_SCORE_RAM => {
                if let Some(cart) = &mut hardware.memory.high_score {
                    cart.mark_saved();
                }
            }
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
