//! SG-1000 and SC-3000 emulator implementation
//!
//! This crate implements emulation of the Sega SG-1000 home console and of the
//! SC-3000 home computer, which adds a keyboard and a cassette port.
//!
//! # Architecture
//!
//! - **CPU**: Zilog Z80A @ 3.58 MHz
//! - **VDP**: Texas Instruments TMS9918A
//! - **PSG**: Texas Instruments SN76489
//! - **RAM**: 1 KB main RAM (SC-3000: 2 KB), 16 KB video RAM
//! - **PPI** (SC-3000): Intel 8255
//!
//! The SG-1000 shares very similar hardware with the ColecoVision,
//! using the same core components (Z80, TMS9918A VDP, SN76489 PSG).

mod bus;
mod cartridge;
mod debugger;
mod keyboard;
mod psg;
#[cfg(test)]
mod smoke_tests;
mod system;
mod tape;

pub use cartridge::CartridgeKind;
pub use system::{Model, Sg1000System};

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::System;

    #[test]
    fn smoke_graphics() {
        // Load the test ROM
        let rom = include_bytes!("../../../../test_roms/sg1000/test.sg");
        let mut system = Sg1000System::new();
        system.mount("Cartridge", rom).unwrap();

        system.reset();

        // Run for several frames to allow initialization
        for _ in 0..10 {
            let _ = system.step_frame();
        }

        // Get a frame
        let frame = system.step_frame().unwrap();

        // Verify frame dimensions (TMS9918A Graphics I mode)
        assert_eq!(frame.width, 256);
        assert_eq!(frame.height, 192);

        // Verify we have actual pixel data
        assert_eq!(frame.pixels.len(), 256 * 192);

        // The checkerboard is half white (0xAA and 0x55 patterns) and half black
        let colors: std::collections::HashSet<u32> = frame.pixels.iter().copied().collect();
        assert_eq!(colors.len(), 2);
        let first = frame.pixels[0];
        let count = frame.pixels.iter().filter(|&&p| p == first).count();
        assert_eq!(count, 256 * 192 / 2);
        assert_ne!(frame.pixels[0], frame.pixels[1]);
    }
}
