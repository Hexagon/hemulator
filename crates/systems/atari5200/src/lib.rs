//! Atari 5200 SuperSystem emulation
//!
//! The 5200 (1982) is a console built from the chips of the Atari 400/800
//! home computers. All of them are emulated at the register level and in step
//! with the machine cycle:
//!
//! - **CPU**: 6502C at 1.79 MHz ([`emu_core::cpu_6502`])
//! - **[`antic`](emu_core::atari8::antic)**: display list processor, playfield and DMA
//! - **[`gtia`](emu_core::atari8::gtia)**: colors, player/missile graphics, collisions
//! - **POKEY**: sound, timers, keypad and analog sticks
//!   ([`emu_core::apu::pokey`])
//! - **[`cartridge`]**: 4 KB to 512 KB, with the known bank switching boards
//!
//! No BIOS is needed: Altirra's free replacement is built in. The original
//! 2 KB ROM can be mounted instead.
//!
//! # Example
//!
//! ```no_run
//! use emu_atari5200::Atari5200System;
//! use emu_core::System;
//!
//! let mut system = Atari5200System::new();
//! let rom = std::fs::read("game.a52").unwrap();
//! system.mount("Cartridge", &rom).unwrap();
//! let frame = system.step_frame().unwrap(); // 336x240 pixels
//! ```

mod bus;
pub mod cartridge;
pub mod controller;
mod debugger;

use bus::{Atari5200Bus, Hardware, BIOS_SIZE};
use cartridge::{Cartridge, CartridgeError};
use controller::{Controller, ControllerKind, Key};
use emu_core::atari8::{antic, gtia, machine};
use emu_core::cpu_6502::Cpu6502;
use emu_core::options::{parse, MachineOption, OptionError};
use emu_core::{types::Frame, MountKind, MountPointInfo, System};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub use debugger::DebugInfo;

/// Display size in pixels: 168 color clocks by 240 lines
pub const DISPLAY_WIDTH: usize = gtia::FRAME_WIDTH;
pub const DISPLAY_HEIGHT: usize = gtia::FRAME_HEIGHT;

const COLOR_CLOCK_HZ: f64 = 3_579_545.0;
const SAVE_STATE_VERSION: u64 = 2;

#[derive(Debug, Error)]
pub enum Atari5200Error {
    #[error("Cartridge error: {0}")]
    Cartridge(#[from] CartridgeError),
    #[error("Invalid BIOS size: {0} bytes (expected 2048)")]
    InvalidBios(usize),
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

/// Atari 5200 system
pub struct Atari5200System {
    cpu: Cpu6502<Atari5200Bus>,
    palette: Vec<u32>,
    bios_loaded: bool,
    instruction_tracer: emu_core::instruction_tracer::InstructionTracer,
    breakpoint_manager: emu_core::breakpoints::BreakpointManager,
}

impl Default for Atari5200System {
    fn default() -> Self {
        Self::new()
    }
}

impl Atari5200System {
    pub fn new() -> Self {
        let mut system = Self {
            cpu: Cpu6502::new(Atari5200Bus::new(bus::hardware())),
            palette: gtia::palette(),
            bios_loaded: false,
            instruction_tracer: emu_core::instruction_tracer::InstructionTracer::new(),
            breakpoint_manager: emu_core::breakpoints::BreakpointManager::new(),
        };
        system.reset();
        system
    }

    fn hardware_mut(&mut self) -> &mut Hardware {
        self.cpu.memory.hardware_mut()
    }

    /// Get mono audio samples (44.1 kHz)
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.hardware_mut().chips.pokey.take_samples(count)
    }

    /// Set the state of a controller (port 0-3)
    pub fn set_controller(&mut self, port: usize, controller: Controller) {
        bus::set_controller(self.hardware_mut(), port, controller);
    }

    /// A trackball is connected, which a mouse can roll.
    pub fn uses_mouse(&self) -> bool {
        self.cpu.memory.hardware().board.controllers[0].kind == ControllerKind::Trackball
    }

    /// Roll the trackball during the next frame, and press its fire buttons, until
    /// the next [`Self::set_controller`].
    pub fn roll_trackball(&mut self, [right, down]: [f32; 2], [fire, top_fire]: [bool; 2]) {
        let mut controller = self.cpu.memory.hardware().board.controllers[0].clone();
        if right != 0.0 || down != 0.0 {
            controller.roll(right, down);
        }
        controller.fire |= fire;
        controller.top_fire |= top_fire;
        self.set_controller(0, controller);
    }

    /// Set a controller from a digital pad: bit 0 bottom fire, 1 top fire,
    /// 2 Pause, 3 Start, 4 up, 5 down, 6 left, 7 right.
    pub fn set_digital_controller(&mut self, port: usize, buttons: u8) {
        let on = |bit: u8| buttons >> bit & 1 != 0;
        let axis = |low: u8, high: u8| on(high) as i8 as f32 - on(low) as i8 as f32;
        let mut c = Controller::default();
        c.fire = on(0);
        c.top_fire = on(1);
        c.set_key(Key::Pause, on(2));
        c.set_key(Key::Start, on(3));
        c.set_stick(axis(6, 7), axis(4, 5));
        self.set_controller(port, c);
    }

    emu_core::impl_instruction_tracer_methods!();
    emu_core::impl_breakpoint_methods!();

    /// Get the breakpoint manager
    pub fn get_breakpoint_manager(&self) -> &emu_core::breakpoints::BreakpointManager {
        &self.breakpoint_manager
    }
}

impl System for Atari5200System {
    type Error = Atari5200Error;

    fn frame_rate_hz(&self) -> f64 {
        let cycles = antic::CYCLES_PER_LINE as f64 * antic::LINES_PER_FRAME as f64;
        COLOR_CLOCK_HZ / 2.0 / cycles
    }

    fn pixel_aspect(&self, _frame: &Frame) -> f64 {
        use emu_core::apu::TimingMode;

        // Two pixels for each color clock
        emu_core::pixel_aspect::television(2.0 * COLOR_CLOCK_HZ, TimingMode::Ntsc)
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        use emu_core::emulation::{Component as C, EmulationInfo, Execution::*};
        let bios = if self.bios_loaded {
            C::lle("BIOS", "5200 BIOS ROM").with_note("real ROM")
        } else {
            C::lle("BIOS", "Altirra 5200 OS").with_note("built-in replacement ROM")
        };
        EmulationInfo::new(vec![
            C::processor("CPU", "MOS 6502C", Interpreter),
            C::lle("Video", "ANTIC + GTIA"),
            C::lle("Audio, input", "POKEY"),
            bios,
        ])
    }

    fn reset(&mut self) {
        bus::reset(self.hardware_mut());
        self.cpu.reset();
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        let frame = self.cpu.memory.hardware().chips.antic.frames();
        while self.cpu.memory.hardware().chips.antic.frames() == frame {
            if self.breakpoint_manager.stops_at(self.cpu.pc as u32) {
                break;
            }
            if self.instruction_tracer.is_enabled() {
                self.trace_instruction();
            }
            machine::step_cpu(&mut self.cpu, &mut self.breakpoint_manager);
        }
        let hardware = self.cpu.memory.hardware();
        let pixels = hardware.chips.gtia.frame().iter();
        Ok(Frame {
            pixels: pixels.map(|&c| self.palette[c as usize]).collect(),
            width: DISPLAY_WIDTH as u32,
            height: DISPLAY_HEIGHT as u32,
        })
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        let kind = self.cpu.memory.hardware().board.controllers[0].kind;
        vec![MachineOption::new("controller1", "Controller 1", kind).per_game()]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        if id != "controller1" {
            return Err(OptionError::unknown_option(id));
        }
        let kind = parse(id, value)?;
        let mut controller = Controller::default();
        self.hardware_mut().board.controllers[0].kind = kind;
        // Another position, so that the chips get it
        controller.set_stick(1.0, 1.0);
        self.set_controller(0, controller);
        self.set_controller(0, Controller::default());
        Ok(())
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
            "system": "atari5200",
            "cpu": cpu,
            "hardware": *self.cpu.memory.hardware(),
        })
    }

    fn load_state(&mut self, v: &Value) -> Result<(), serde_json::Error> {
        use serde::de::Error;
        if v["system"] != "atari5200" || v["version"] != SAVE_STATE_VERSION {
            return Err(serde_json::Error::custom(
                "not a save state for this version of the Atari 5200",
            ));
        }
        let cpu = CpuRegisters::deserialize(&v["cpu"])?;
        let hardware = Hardware::deserialize(&v["hardware"])?;
        bus::restore(self.hardware_mut(), hardware);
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

    fn mount_points(&self) -> Vec<MountPointInfo> {
        let extensions = |list: &[&str]| list.iter().map(|e| e.to_string()).collect();
        vec![
            MountPointInfo {
                id: "BIOS".to_string(),
                name: "BIOS ROM".to_string(),
                extensions: extensions(&["bin", "rom"]),
                required: false, // a free replacement is built in
                kind: MountKind::Firmware,
            },
            MountPointInfo {
                id: "Cartridge".to_string(),
                name: "Cartridge Slot".to_string(),
                extensions: extensions(&["a52", "car", "bin", "rom"]),
                required: true,
                kind: MountKind::Game,
            },
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        match mount_point_id {
            "BIOS" => {
                if data.len() != BIOS_SIZE {
                    return Err(Atari5200Error::InvalidBios(data.len()));
                }
                self.hardware_mut().board.set_bios(Some(data));
                self.bios_loaded = true;
            }
            "Cartridge" => self.hardware_mut().board.cartridge = Some(Cartridge::new(data)?),
            other => return Err(Atari5200Error::InvalidMountPoint(other.to_string())),
        }
        self.reset();
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        match mount_point_id {
            "BIOS" => {
                self.hardware_mut().board.set_bios(None);
                self.bios_loaded = false;
            }
            "Cartridge" => self.hardware_mut().board.cartridge = None,
            other => return Err(Atari5200Error::InvalidMountPoint(other.to_string())),
        }
        // Removing the cartridge cuts the power
        self.reset();
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            "BIOS" => self.bios_loaded,
            "Cartridge" => self.cpu.memory.hardware().board.cartridge.is_some(),
            _ => false,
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
