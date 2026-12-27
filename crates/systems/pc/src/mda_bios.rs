//! The video mode of the monochrome adapters in the PC BIOS

use crate::vga_bios::ModeInfo;
use emu_core::mda::{Mda, BASE};

/// The only mode of the BIOS. Programs set up the graphics of the Hercules
/// themselves.
pub const MODE: u8 = 0x07;
pub const MODE_CONTROL: u8 = 0x29;
/// First and last line of the cursor
pub const CURSOR: u16 = 0x0B0C;

const CRTC: [u8; 16] = [
    0x61, 0x50, 0x52, 0x0F, 0x19, 0x06, 0x19, 0x19, 0x02, 0x0D, 0x0B, 0x0C, 0, 0, 0, 0,
];

pub fn mode_info() -> ModeInfo {
    ModeInfo {
        mode: MODE,
        text: true,
        cols: 80,
        rows: 25,
        char_height: 14,
        width: 720,
        height: 350,
        bpp: 1,
        segment: (BASE >> 4) as u16,
        page_size: 0x1000,
    }
}

/// Program the card like INT 10h AH=00h
pub fn set_mode(mda: &mut Mda, clear: bool) {
    for (register, value) in CRTC.into_iter().enumerate() {
        mda.set_crtc(register as u8, value);
    }
    if clear {
        for address in (BASE..BASE + 0x1000).step_by(2) {
            mda.mem_write(address, b' ');
            mda.mem_write(address + 1, 0x07);
        }
    }
    mda.io_write(0x3B8, MODE_CONTROL);
}

/// The attribute that shows text in the colors of `attribute` best
pub fn monochrome(attribute: u8) -> u8 {
    match (attribute >> 4 & 7, attribute & 0x0F) {
        (0, 0) => 0x00,
        (0, 9..) => 0x0F,
        (0, _) => 0x07,
        _ => 0x70,
    }
}
