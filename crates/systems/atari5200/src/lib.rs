//! Atari 5200 SuperSystem emulation
//!
//! The 5200 (1982) is a console built from the chips of the Atari 400/800
//! home computers. All of them are emulated at the register level and in step
//! with the machine cycle:
//!
//! - **CPU**: 6502C at 1.79 MHz ([`emu_core::cpu_6502`])
//! - **[`antic`]**: display list processor, playfield and DMA
//! - **[`gtia`]**: colors, player/missile graphics, collisions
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

pub mod antic;
mod bus;
pub mod cartridge;
pub mod controller;
mod debugger;
pub mod gtia;

use bus::{Atari5200Bus, Hardware, BIOS_SIZE};
use cartridge::{Cartridge, CartridgeError};
use controller::{Controller, Key};
use emu_core::cpu_6502::Cpu6502;
use emu_core::{types::Frame, MountPointInfo, System};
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
            cpu: Cpu6502::new(Atari5200Bus::new()),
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
        self.hardware_mut().pokey.take_samples(count)
    }

    /// Set the state of a controller (port 0-3)
    pub fn set_controller(&mut self, port: usize, controller: Controller) {
        self.hardware_mut().set_controller(port, controller);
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

    /// Check if the current PC is at a breakpoint
    pub fn check_breakpoint(&self) -> Option<u32> {
        let pc = self.cpu.pc as u32;
        self.breakpoint_manager
            .should_break_execute(pc)
            .then_some(pc)
    }

    /// Execute one instruction and the interrupt sequence that follows it, if
    /// any.
    fn step_cpu(&mut self) {
        const BRK: u8 = 0x00;
        const CLI: u8 = 0x58;
        const SEI: u8 = 0x78;
        const PLP: u8 = 0x28;
        const IRQ_DISABLE: u8 = 0x04;

        let pc = self.cpu.pc;
        let op = emu_core::cpu_6502::Memory6502::peek(&self.cpu.memory, pc);
        let status_before = self.cpu.status;
        if op == BRK {
            self.hardware_mut().begin_sequence();
            self.cpu.step();
            self.hardware_mut().end_sequence();
            return;
        }
        let cycles = self.cpu.step();

        // The interrupt lines are sampled in the next to last cycle, but a
        // taken branch within a page has already done it one cycle earlier.
        let taken_branch = op & 0x1F == 0x10 && cycles == 3;
        // These change the I flag only after it has been looked at
        let status = if matches!(op, CLI | SEI | PLP) {
            status_before
        } else {
            self.cpu.status
        };
        let hardware = self.hardware_mut();
        let (nmi, irq) = hardware.sampled_interrupts(1 + taken_branch as u8);
        if nmi {
            hardware.acknowledge_nmi();
            hardware.begin_sequence();
            self.cpu.trigger_nmi();
            self.hardware_mut().end_sequence();
        } else if irq && status & IRQ_DISABLE == 0 {
            hardware.begin_sequence();
            self.cpu.trigger_irq_unmasked();
            self.hardware_mut().end_sequence();
        }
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
        self.cpu.memory.reset();
        self.cpu.reset();
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        let frame = self.cpu.memory.hardware().antic.frames();
        while self.cpu.memory.hardware().antic.frames() == frame {
            if self.instruction_tracer.is_enabled() {
                self.trace_instruction();
            }
            self.step_cpu();
        }
        let hardware = self.cpu.memory.hardware();
        let pixels = hardware.gtia.frame().iter();
        Ok(Frame {
            pixels: pixels.map(|&c| self.palette[c as usize]).collect(),
            width: DISPLAY_WIDTH as u32,
            height: DISPLAY_HEIGHT as u32,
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

    fn mount_points(&self) -> Vec<MountPointInfo> {
        let extensions = |list: &[&str]| list.iter().map(|e| e.to_string()).collect();
        vec![
            MountPointInfo {
                id: "BIOS".to_string(),
                name: "BIOS ROM".to_string(),
                extensions: extensions(&["bin", "rom"]),
                required: false, // a free replacement is built in
            },
            MountPointInfo {
                id: "Cartridge".to_string(),
                name: "Cartridge Slot".to_string(),
                extensions: extensions(&["a52", "car", "bin", "rom"]),
                required: true,
            },
        ]
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        match mount_point_id {
            "BIOS" => {
                if data.len() != BIOS_SIZE {
                    return Err(Atari5200Error::InvalidBios(data.len()));
                }
                self.hardware_mut().set_bios(Some(data));
                self.bios_loaded = true;
            }
            "Cartridge" => self.hardware_mut().cartridge = Some(Cartridge::new(data)?),
            other => return Err(Atari5200Error::InvalidMountPoint(other.to_string())),
        }
        self.reset();
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        match mount_point_id {
            "BIOS" => {
                self.hardware_mut().set_bios(None);
                self.bios_loaded = false;
            }
            "Cartridge" => self.hardware_mut().cartridge = None,
            other => return Err(Atari5200Error::InvalidMountPoint(other.to_string())),
        }
        // Removing the cartridge cuts the power
        self.reset();
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            "BIOS" => self.bios_loaded,
            "Cartridge" => self.cpu.memory.hardware().cartridge.is_some(),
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
