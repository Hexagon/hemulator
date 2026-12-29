//! PC Engine / TurboGrafx-16 and SuperGrafx emulator
//!
//! - **Processor**: HuC6280 at 7.16 MHz ([`emu_core::cpu_huc6280`]), with its timer, its
//!   interrupt controller and its sound generator ([`emu_core::apu::huc6280_psg`])
//! - **Video**: HuC6270 ([`emu_core::huc6270`]) with 64 KB of video memory, and HuC6260 ([`emu_core::huc6260`]) with
//!   512 colours, both emulated dot by dot
//! - **SuperGrafx**: a second HuC6270, and the HuC6202 ([`emu_core::huc6202`]) that mixes them
//! - **[`card`]**: HuCards
//! - **[`backup`]**: 2 KB of backup memory
//! - **[`memory_base`]**: Memory Base 128, for the saves of some CD games
//! - **[`cd`]**: the CD-ROM² units, with their drive, sampled sound and RAM, up to the
//!   Arcade Card. They need a system card.
//!
//! # Example
//!
//! ```no_run
//! use emu_core::System;
//! use emu_pcengine::PcEngineSystem;
//!
//! let mut system = PcEngineSystem::new();
//! let rom = std::fs::read("game.pce").unwrap();
//! system.mount("Cartridge", &rom).unwrap();
//! let frame = system.step_frame().unwrap();
//! ```

pub mod backup;
mod bus;
pub mod card;
pub mod cd;
mod debugger;
pub mod memory_base;
mod mouse;
mod pad;
mod system;
#[cfg(test)]
mod tests;

pub use bus::{Model, Region};
pub use cd::CdMemory;
pub use debugger::DebugInfo;
pub use emu_core::huc6260::Colors;
pub use mouse::MousePort;
pub use pad::{buttons, PadKind, PADS};
pub use system::{PcEngineError, PcEngineSystem};
