//! Nintendo Game Boy and Game Boy Color
//!
//! The CPU (`emu_core::cpu_lr35902`) calls the [`bus`] for every machine cycle,
//! and the bus runs everything else for that time: the picture dot by dot
//! ([`ppu`]), the sound ([`apu`]), the timer, the serial port, DMA and the
//! [`cartridge`]. So every access of the CPU sees the hardware in the right
//! state.

mod apu;
mod boot;
mod bus;
mod cartridge;
mod debugger;
mod ppu;
mod serial;
mod system;
mod timer;

pub use system::{DebugInfo, GbError, GbSystem, TileViewerData, SAVE_RAM};

use serde::{Deserialize, Serialize};

/// The emulated console
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Model {
    /// The first Game Boy
    Dmg,
    /// Game Boy Color
    Cgb,
}

impl emu_core::options::OptionValue for Model {
    fn choices() -> Vec<Self> {
        Self::ALL.into()
    }

    fn label(self) -> String {
        self.name().into()
    }
}

impl Model {
    pub const ALL: [Model; 2] = [Model::Dmg, Model::Cgb];

    pub fn name(self) -> &'static str {
        match self {
            Model::Dmg => "Game Boy",
            Model::Cgb => "Game Boy Color",
        }
    }
}

/// Bits of the buttons for [`GbSystem::set_buttons`]
pub mod buttons {
    pub const RIGHT: u8 = 0x01;
    pub const LEFT: u8 = 0x02;
    pub const UP: u8 = 0x04;
    pub const DOWN: u8 = 0x08;
    pub const A: u8 = 0x10;
    pub const B: u8 = 0x20;
    pub const SELECT: u8 = 0x40;
    pub const START: u8 = 0x80;
}
