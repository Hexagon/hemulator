//! The video modes of the CGA in the PC BIOS

use crate::vga_bios::ModeInfo;
use emu_core::cga::{Cga, MEMORY_SIZE};

/// Registers of a mode: those of the 6845, mode control (3D8h) and color select (3D9h)
pub struct Registers {
    crtc: [u8; 16],
    pub mode_control: u8,
    pub color_select: u8,
}

const CRTC_TEXT_40: [u8; 16] = [
    0x38, 0x28, 0x2D, 0x0A, 0x1F, 0x06, 0x19, 0x1C, 0x02, 0x07, 0x06, 0x07, 0, 0, 0, 0,
];
const CRTC_TEXT_80: [u8; 16] = [
    0x71, 0x50, 0x5A, 0x0A, 0x1F, 0x06, 0x19, 0x1C, 0x02, 0x07, 0x06, 0x07, 0, 0, 0, 0,
];
const CRTC_GRAPHICS: [u8; 16] = [
    0x38, 0x28, 0x2D, 0x0A, 0x7F, 0x06, 0x64, 0x70, 0x02, 0x01, 0x06, 0x07, 0, 0, 0, 0,
];

pub fn registers(mode: u8) -> Option<Registers> {
    let (crtc, mode_control) = match mode {
        0x00 => (CRTC_TEXT_40, 0x2C),
        0x01 => (CRTC_TEXT_40, 0x28),
        0x02 => (CRTC_TEXT_80, 0x2D),
        0x03 => (CRTC_TEXT_80, 0x29),
        0x04 => (CRTC_GRAPHICS, 0x2A),
        0x05 => (CRTC_GRAPHICS, 0x2E),
        0x06 => (CRTC_GRAPHICS, 0x1E),
        _ => return None,
    };
    Some(Registers {
        crtc,
        mode_control,
        color_select: if mode == 0x06 { 0x3F } else { 0x30 },
    })
}

/// Information about BIOS mode `mode`, if the CGA has it
pub fn mode_info(mode: u8) -> Option<ModeInfo> {
    let info = crate::vga_bios::mode_info(mode).filter(|_| mode <= 0x06)?;
    Some(ModeInfo {
        char_height: 8,
        width: info.cols as u16 * 8,
        height: 200,
        ..info
    })
}

/// Program the card like INT 10h AH=00h
pub fn set_mode(cga: &mut Cga, mode: u8, clear: bool) -> Option<ModeInfo> {
    let info = mode_info(mode)?;
    let registers = registers(mode)?;
    for (register, value) in registers.crtc.into_iter().enumerate() {
        cga.set_crtc(register as u8, value);
    }
    if clear {
        let blank = if info.text { [b' ', 0x07] } else { [0, 0] };
        for address in 0..MEMORY_SIZE as u32 {
            cga.mem_write(address, blank[address as usize & 1]);
        }
    }
    cga.io_write(0x3D9, registers.color_select);
    cga.io_write(0x3D8, registers.mode_control);
    Some(info)
}
