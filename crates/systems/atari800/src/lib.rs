//! Atari 8-bit computers: 400/800, XL and XE
//!
//! The computers (1979-1992) have the chips of the Atari 5200, which was made
//! from them. All are emulated at the register level and in step with the machine
//! cycle:
//!
//! - **CPU**: 6502C at 1.79 MHz ([`emu_core::cpu_6502`])
//! - **ANTIC and GTIA**: video, shared with the 5200 ([`emu_core::atari8`])
//! - **POKEY**: sound, timers, keyboard, paddles, serial port
//!   ([`emu_core::apu::pokey`])
//! - **PIA**: joysticks and memory banks ([`emu_core::mos_6520`])
//! - **[`serial`]**: disk drives and cassette recorder on the serial bus
//! - **[`cartridge`]**: the common bank switching boards
//! - **[`program`]**: loader for programs without a disk
//!
//! No ROMs are needed: Altirra's free operating systems and BASIC are built in.
//!
//! # Example
//!
//! ```no_run
//! use emu_atari800::Atari800System;
//! use emu_core::System;
//!
//! let mut system = Atari800System::new();
//! let game = std::fs::read("game.xex").unwrap();
//! system.mount("Program", &game).unwrap();
//! let frame = system.step_frame().unwrap(); // 336x240 pixels
//! ```

mod bus;
pub mod cartridge;
mod debugger;
pub mod disk;
mod keyboard;
pub mod program;
pub mod serial;
mod system;
pub mod tape;

pub use bus::Model;
pub use system::{Atari800Error, Atari800System};

#[cfg(test)]
mod tests;
