//! MSX and MSX2 home computers
//!
//! The MSX is a standard that many companies built computers for. This crate has
//! a machine of the first and one of the second generation:
//!
//! | | MSX | MSX2 |
//! |---|---|---|
//! | CPU | Z80A, 3.58 MHz | the same |
//! | Video | TMS9918A, 16 KB | V9938, 128 KB |
//! | Sound | AY-3-8910 | YM2149 |
//! | RAM | 64 KB | 512 KB with a mapper |
//! | I/O | 8255 PPI | the same, and an RP5C01 clock |
//!
//! The chips are components of [`emu_core`]. What is here is how they are
//! connected ([`bus`]), the cartridges ([`cartridge`]) and the disk interface ([`disk`]).

mod autostart;
mod bios;
mod bus;
mod cartridge;
mod debugger;
mod disk;
mod keyboard;
mod mouse;
mod system;
mod video;

pub use bios::Region;
pub use cartridge::Mapper;
pub use disk::{create_disk, Wiring};
pub use system::{Model, MsxError, MsxSystem, CLOCK_RAM_SIZE};
