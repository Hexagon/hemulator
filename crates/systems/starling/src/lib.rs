//! Starling-16: a 16-bit console that never existed, made of parts that did
//!
//! - **Processor**: 68000 at 14.32 MHz ([`emu_core::cpu_68000`]) with 512 KB of RAM
//! - **Video**: two HuC6270 ([`emu_core::huc6270`]) with 64 KB each, a HuC6202
//!   ([`emu_core::huc6202`]) that mixes them, and a HuC6260 ([`emu_core::huc6260`]) with
//!   512 colors
//! - **Graphics accelerator**: Super FX (GSU-1) with 64 KB private RAM.
//! - **Sound**: HuC6280 PSG and SPC700/S-DSP with 64 KB audio RAM
//! - **Saves**: an EEPROM of 8 KB ([`emu_core::eeprom_24c`])
//! - Four pads with twelve buttons, and an opt-in mouse
//!
//! [`bus`] has the memory map. A game is a ROM of up to 4 MB, or a text file (`.s16`) in a
//! small language in the style of Lua, which [`compiler`] makes a ROM of. Without a game
//! the console shows a start screen.

pub mod bus;
pub mod compiler;
mod debugger;
mod system;
#[cfg(test)]
mod tests;
mod video;

pub use system::{start_rom, StarlingError, StarlingSystem, CARTRIDGE, SAVES};

/// Bits of the buttons, for [`StarlingSystem::set_buttons`]
pub mod buttons {
    pub const R: u16 = 1 << 4;
    pub const L: u16 = 1 << 5;
    pub const X: u16 = 1 << 6;
    pub const A: u16 = 1 << 7;
    pub const RIGHT: u16 = 1 << 8;
    pub const LEFT: u16 = 1 << 9;
    pub const DOWN: u16 = 1 << 10;
    pub const UP: u16 = 1 << 11;
    pub const START: u16 = 1 << 12;
    pub const SELECT: u16 = 1 << 13;
    pub const Y: u16 = 1 << 14;
    pub const B: u16 = 1 << 15;
}

/// Size of the picture that the library shows. A program can choose another one.
pub const WIDTH: u32 = 256;
pub const HEIGHT: u32 = 224;
