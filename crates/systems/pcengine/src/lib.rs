//! PC Engine / TurboGrafx-16 and SuperGrafx emulator
//!
//! - **Processor**: HuC6280 at 7.16 MHz ([`emu_core::cpu_huc6280`]), with its timer, its
//!   interrupt controller and its sound generator ([`emu_core::apu::huc6280_psg`])
//! - **Video**: HuC6270 ([`vdc`]) with 64 KB of video memory, and HuC6260 ([`vce`]) with
//!   512 colours, both emulated dot by dot
//! - **SuperGrafx**: a second HuC6270, and the HuC6202 ([`vpc`]) that mixes them
//! - **[`card`]**: HuCards
//! - **[`backup`]**: 2 KB of backup memory
//!
//! The CD-ROM² units are not emulated yet.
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
mod debugger;
mod pad;
mod system;
#[cfg(test)]
mod tests;
pub mod vce;
pub mod vdc;
pub mod vpc;

pub use bus::{Model, Region};
pub use debugger::DebugInfo;
pub use pad::{buttons, PadKind, PADS};
pub use system::{PcEngineError, PcEngineSystem};
