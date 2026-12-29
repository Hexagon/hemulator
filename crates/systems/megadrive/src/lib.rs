//! Sega Mega Drive / Genesis emulator
//!
//! - **Processor**: Motorola 68000 at 7.67 MHz ([`emu_core::cpu_68000`])
//! - **Sound processor**: Zilog Z80 at 3.58 MHz ([`emu_core::cpu_z80`])
//! - **Video**: VDP 315-5313 with 64 KB of VRAM (`vdp`), emulated access by access
//! - **Sound**: YM2612 ([`emu_core::apu::ym2612`]) and the SN76489 in the VDP
//! - **Memory**: 64 KB for the 68000 and 8 KB for the Z80
//!
//! `bus` connects them, in steps of the master clock of 53.7 MHz.

mod audio;
mod bus;
mod cartridge;
mod debugger;
mod eeprom;
mod j_cart;
mod pad;
mod svp;
mod system;
#[cfg(test)]
mod tests;
mod vdp;

pub use cartridge::Region;
pub use pad::{buttons, PadKind};
pub use system::{MegaDriveError, MegaDriveSystem, TileViewerData, SAVE_RAM};
