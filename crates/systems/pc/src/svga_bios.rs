//! Extended video modes of the Cirrus Logic GD5446 BIOS
//!
//! The modes with more pixels or colors than those of the VGA, numbered as in
//! the BIOS of the chip and as in the VESA standard. The timing comes from the
//! VESA monitor timings for 60 Hz, or 70 Hz with 400 lines.
//!
//! # References
//! - Cirrus Logic, CL-GD5446 Technical Reference Manual, chapters 8 and 9 and
//!   appendix C3
//! - VESA BIOS Extension (VBE) Core Functions 2.0
//! - VESA and Industry Standards and Guidelines for Computer Display Monitor
//!   Timing

use crate::bios_io::IoOp;
use crate::geforce_bios;
use crate::vga_bios::ModeInfo;
use crate::voodoo3_bios;
use emu_core::vga::{avenger, gd5446, nv20, Model};

/// Text in the ROM that names the adapter
pub const OEM_STRING: u16 = 0xE100;
/// Code in the ROM that sets or returns the bank, for far calls
pub const WINDOW_FUNCTION: u16 = 0xE140;
/// List of the VESA mode numbers in the ROM
pub const MODE_LIST: u16 = 0xE180;

/// KB in a step of the bank register
pub const GRANULARITY: u16 = 16;

const OEM_NAME: &[u8] = b"Hemulator GD5446 BIOS\0";

/// Bank of the window: BH = 0 sets it to DX, BH = 1 returns it in DX
const WINDOW_CODE: &[u8] = &[
    0x88, 0xD4, // MOV AH,DL
    0xB0, 0x09, // MOV AL,9
    0x00, 0xD8, // ADD AL,BL
    0xBA, 0xCE, 0x03, // MOV DX,3CEh
    0x84, 0xFF, // TEST BH,BH
    0x75, 0x02, // JNZ get
    0xEF, // OUT DX,AX
    0xCB, // RETF
    0xEE, // get: OUT DX,AL
    0x42, // INC DX
    0xEC, // IN AL,DX
    0x30, 0xE4, // XOR AH,AH
    0x89, 0xC2, // MOV DX,AX
    0xCB, // RETF
];

/// A mode of the BIOS
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SvgaMode {
    /// Number in the BIOS of the chip
    pub number: u8,
    pub vesa: u16,
    pub width: u16,
    pub height: u16,
    /// Bits per pixel: 4 (planes), 8, 15, 16 or 24
    pub bpp: u8,
}

const fn mode(number: u8, vesa: u16, width: u16, height: u16, bpp: u8) -> SvgaMode {
    SvgaMode {
        number,
        vesa,
        width,
        height,
        bpp,
    }
}

pub const MODES: [SvgaMode; 17] = [
    mode(0x5E, 0x100, 640, 400, 8),
    mode(0x5F, 0x101, 640, 480, 8),
    mode(0x58, 0x102, 800, 600, 4),
    mode(0x5C, 0x103, 800, 600, 8),
    mode(0x5D, 0x104, 1024, 768, 4),
    mode(0x60, 0x105, 1024, 768, 8),
    mode(0x6D, 0x107, 1280, 1024, 8),
    mode(0x66, 0x110, 640, 480, 15),
    mode(0x64, 0x111, 640, 480, 16),
    mode(0x71, 0x112, 640, 480, 24),
    mode(0x67, 0x113, 800, 600, 15),
    mode(0x65, 0x114, 800, 600, 16),
    mode(0x78, 0x115, 800, 600, 24),
    mode(0x68, 0x116, 1024, 768, 15),
    mode(0x74, 0x117, 1024, 768, 16),
    mode(0x79, 0x118, 1024, 768, 24),
    mode(0x69, 0x119, 1280, 1024, 15),
];

/// Timing of a screen in pixels and lines
pub struct Timing {
    /// Hz
    pub clock: u32,
    /// Total, start and end of the sync pulse
    pub horizontal: [u16; 3],
    pub vertical: [u16; 3],
    /// Bits 6 and 7 of the miscellaneous output register
    pub polarity: u8,
}

/// The extended modes of the BIOS of an adapter
pub fn modes(model: Model) -> &'static [SvgaMode] {
    match model {
        Model::Gd5446 => &MODES,
        Model::Nv20 => &geforce_bios::MODES,
        Model::Avenger => &voodoo3_bios::MODES,
        _ => &[],
    }
}

/// Bytes of memory of an adapter with extended modes
pub fn memory_size(model: Model) -> u32 {
    match model {
        Model::Nv20 => nv20::MEMORY_SIZE as u32,
        Model::Avenger => avenger::MEMORY_SIZE as u32,
        _ => gd5446::MEMORY_SIZE as u32,
    }
}

impl SvgaMode {
    pub fn from_number(number: u8) -> Option<&'static Self> {
        // The chip's BIOS has two numbers for 800x600 with 16 colors
        let number = if number == 0x6A { 0x58 } else { number };
        // No number is a mode of two adapters
        let all = MODES.iter().chain(&geforce_bios::MODES);
        let mut all = all.chain(&voodoo3_bios::MODES);
        all.find(|m| m.number == number)
    }

    pub fn from_vesa(model: Model, vesa: u16) -> Option<&'static Self> {
        modes(model).iter().find(|m| m.vesa == vesa)
    }

    /// Whether it is a mode of the GeForce 3
    pub fn is_of_geforce(&self) -> bool {
        geforce_bios::MODES.contains(self)
    }

    pub fn is_of_voodoo3(&self) -> bool {
        voodoo3_bios::MODES.contains(self)
    }

    /// Whether the pixels are in bit planes instead of whole bytes
    pub fn is_planar(&self) -> bool {
        self.bpp == 4
    }

    /// Bytes from a line to the next, in each plane if there are planes
    pub fn pitch(&self) -> u32 {
        if self.is_planar() {
            self.width as u32 / 8
        } else {
            self.width as u32 * self.bytes_per_pixel()
        }
    }

    /// For packed pixels
    pub fn bytes_per_pixel(&self) -> u32 {
        self.bpp.div_ceil(8) as u32
    }

    /// Pictures that fit in `memory` bytes
    pub fn pages(&self, memory: u32) -> u32 {
        let planes = if self.is_planar() { 4 } else { 1 };
        memory / (self.pitch() * planes * self.height as u32)
    }

    pub fn info(&self) -> ModeInfo {
        let char_height = 16;
        ModeInfo {
            mode: self.number,
            text: false,
            cols: (self.width / 8) as u8,
            rows: (self.height / char_height) as u8,
            char_height: char_height as u8,
            width: self.width,
            height: self.height,
            bpp: self.bpp,
            segment: 0xA000,
            page_size: 0,
        }
    }

    fn timing(&self) -> Timing {
        let timing = |clock, horizontal, vertical, polarity| Timing {
            clock,
            horizontal,
            vertical,
            polarity,
        };
        match self.height {
            400 => timing(25_175_000, [800, 656, 752], [449, 412, 414], 0x40),
            480 => timing(25_175_000, [800, 656, 752], [525, 490, 492], 0xC0),
            600 => timing(40_000_000, [1056, 840, 968], [628, 601, 605], 0x00),
            768 => timing(65_000_000, [1344, 1048, 1184], [806, 771, 777], 0xC0),
            1024 => timing(108_000_000, [1688, 1328, 1440], [1066, 1025, 1028], 0x00),
            _ => timing(162_000_000, [2160, 1664, 1856], [1250, 1201, 1204], 0x00),
        }
    }

    /// The mode of the VGA with the same registers apart from the timing
    pub fn base_mode(&self) -> u8 {
        if self.is_planar() {
            0x12
        } else {
            0x13
        }
    }

    /// The writes that turn [`base_mode`](Self::base_mode) into this mode
    pub fn port_ops(&self) -> Vec<IoOp> {
        let timing = self.timing();
        if self.is_of_geforce() {
            return geforce_bios::port_ops(self, &timing);
        }
        if self.is_of_voodoo3() {
            return voodoo3_bios::port_ops(self, &timing);
        }
        // The palette can show two pixels at a time, with half the clock
        let doubled = self.bpp == 8 && timing.clock > 85_000_000;
        let scale = if doubled { 16 } else { 8 };
        let (numerator, denominator) = clock_registers(timing.clock / (scale / 8));
        let mut ops = vec![
            index(0x3C4, 0x0E, numerator),
            index(0x3C4, 0x1E, denominator),
            IoOp::Out8(0x3C2, 0x2F | timing.polarity),
            index(0x3D4, 0x11, 0),
        ];
        let scale = scale as u16;
        let offset = (self.pitch() / if self.is_planar() { 2 } else { 8 }) as u16;
        for (i, v) in crtc(self, &timing, scale, offset).into_iter().enumerate() {
            ops.push(index(0x3D4, i as u8, v));
        }
        let (mode, hidden) = match self.bpp {
            4 => (0x00, 0x00),
            8 if doubled => (0x07, 0x4A),
            8 => (0x01, 0x00),
            15 => (0x07, 0xF0),
            16 => (0x07, 0xC1),
            _ => (0x05, 0xC5),
        };
        ops.extend(extension_ops(&Extensions {
            mode,
            // Addresses above 256 KB, and bit 8 of the offset
            crtc: 0x22 | (offset >> 4 & 0x10) as u8,
            // Bits 6 and 7 of the end of the horizontal blanking, bits 8 and 9
            // of the vertical
            blanking: ((((timing.horizontal[0] / scale - 1) >> 6) & 3) << 4
                | (((timing.vertical[0] - 1) >> 8) & 3) << 6) as u8,
            banks: 0x20,
            hidden,
        }));
        ops
    }
}

/// OUT of an index and its register
pub fn index(port: u16, index: u8, value: u8) -> IoOp {
    IoOp::Out16(port, u16::from_le_bytes([index, value]))
}

/// The registers of the CRT controller. A character is `scale` pixels.
pub fn crtc(mode: &SvgaMode, timing: &Timing, scale: u16, offset: u16) -> [u8; 25] {
    let [h_total, h_start, h_end] = timing.horizontal.map(|v| v / scale);
    let h_display = mode.width / scale;
    let h_blank_end = h_total - 1;
    let [v_total, v_start, v_end] = timing.vertical;
    let (total, display, blank, blank_end) =
        (v_total - 2, mode.height - 1, mode.height, v_total - 1);
    // Bit `from` of a value as bit `to` of a register
    let bit = |v: u16, from: u16, to: u16| ((v >> from & 1) << to) as u8;
    let mut crtc = [0; 25];
    crtc[0x00] = (h_total - 5) as u8;
    crtc[0x01] = (h_display - 1) as u8;
    crtc[0x02] = h_display as u8;
    crtc[0x03] = 0x80 | (h_blank_end & 0x1F) as u8;
    crtc[0x04] = h_start as u8;
    crtc[0x05] = (h_end & 0x1F) as u8 | bit(h_blank_end, 5, 7);
    crtc[0x06] = total as u8;
    crtc[0x07] = bit(total, 8, 0)
        | bit(display, 8, 1)
        | bit(v_start, 8, 2)
        | bit(blank, 8, 3)
        | 0x10
        | bit(total, 9, 5)
        | bit(display, 9, 6)
        | bit(v_start, 9, 7);
    crtc[0x09] = 0x40 | bit(blank, 9, 5);
    crtc[0x10] = v_start as u8;
    crtc[0x11] = 0x80 | (v_end & 0x0F) as u8;
    crtc[0x12] = display as u8;
    crtc[0x13] = offset as u8;
    crtc[0x15] = blank as u8;
    crtc[0x16] = blank_end as u8;
    crtc[0x17] = 0xE3;
    crtc[0x18] = 0xFF;
    crtc
}

/// Numerator and denominator registers for a clock
fn clock_registers(hz: u32) -> (u8, u8) {
    // The oscillator runs between 50 and 200 MHz; a post scaler divides by two
    let halved = hz < 50_000_000;
    let target = hz as u64 * if halved { 2 } else { 1 };
    (0x10..=0x7Fu64)
        .flat_map(|n| (6..=0x3Fu64).map(move |d| (n, d)))
        .min_by_key(|(n, d)| (14_318_180 * n / d).abs_diff(target))
        .map(|(n, d)| (n as u8, (d << 1) as u8 | halved as u8))
        .expect("the range is not empty")
}

/// Registers beyond those of the VGA that a mode set writes
#[derive(Default)]
struct Extensions {
    /// SR7
    mode: u8,
    /// CR1A
    blanking: u8,
    /// CR1B
    crtc: u8,
    /// GRB
    banks: u8,
    /// The hidden register of the DAC
    hidden: u8,
}

fn extension_ops(extensions: &Extensions) -> Vec<IoOp> {
    let mut ops = vec![
        index(0x3C4, 0x06, 0x12), // unlock
        index(0x3C4, 0x07, extensions.mode),
        index(0x3C4, 0x12, 0), // no cursor
        // Scratch register where the BIOS leaves the memory size for drivers:
        // 4 is 4 MB. Without it, Windows XP sees 256 KB and offers 16 colors.
        index(0x3C4, 0x15, 4),
        index(0x3D4, 0x1A, extensions.blanking),
        index(0x3D4, 0x1B, extensions.crtc),
        index(0x3D4, 0x1D, 0),
        index(0x3CE, 0x09, 0),
        index(0x3CE, 0x0A, 0),
        index(0x3CE, 0x0B, extensions.banks),
        IoOp::In8(0x3C8),
    ];
    // The register is behind the pixel mask after four reads
    ops.extend([IoOp::In8(0x3C6); 4]);
    ops.push(IoOp::Out8(0x3C6, extensions.hidden));
    ops
}

/// The writes that make the chip a plain VGA, for a VGA mode whose CRT
/// controller is at `crtc_port`
pub fn vga_mode_ops(crtc_port: u16) -> Vec<IoOp> {
    let mut ops = extension_ops(&Extensions::default());
    for op in &mut ops {
        if let IoOp::Out16(port @ 0x3D4, _) = op {
            *port = crtc_port;
        }
    }
    // The clocks of the VGA
    ops.extend([
        index(0x3C4, 0x0B, 0x66),
        index(0x3C4, 0x1B, 0x3B),
        index(0x3C4, 0x0C, 0x5B),
        index(0x3C4, 0x1C, 0x2F),
    ]);
    ops
}

/// Clear the display memory with the blitter: 1024 lines of 4 KB
pub fn clear_ops() -> Vec<IoOp> {
    [
        (0x31, 0x04), // reset
        (0x20, 0xFF),
        (0x21, 0x0F),
        (0x22, 0xFF),
        (0x23, 0x03),
        (0x24, 0x00),
        (0x25, 0x10),
        (0x28, 0x00),
        (0x29, 0x00),
        (0x2A, 0x00),
        (0x30, 0x00),
        (0x32, 0x00), // black
        (0x33, 0x00),
        (0x31, 0x02), // start
    ]
    .map(|(i, v)| index(0x3CE, i, v))
    .to_vec()
}

/// Text, code and tables for programs, in the ROM image of segment F000h
pub fn write_rom(rom: &mut [u8]) {
    let mut modes: Vec<u8> = MODES.iter().flat_map(|m| m.vesa.to_le_bytes()).collect();
    modes.extend([0xFF; 2]);
    for (offset, bytes) in [
        (OEM_STRING, OEM_NAME),
        (WINDOW_FUNCTION, WINDOW_CODE),
        (MODE_LIST, &modes),
    ] {
        rom[offset as usize..][..bytes.len()].copy_from_slice(bytes);
    }
}

const _: () = assert!(OEM_STRING as usize + OEM_NAME.len() <= WINDOW_FUNCTION as usize);
const _: () = assert!(WINDOW_FUNCTION as usize + WINDOW_CODE.len() <= MODE_LIST as usize);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks_are_within_half_a_percent() {
        for hz in [25_175_000, 40_000_000, 54_000_000, 65_000_000, 108_000_000] {
            let (n, d) = clock_registers(hz);
            let real = 14_318_180 * n as u64 / (d >> 1) as u64 / if d & 1 != 0 { 2 } else { 1 };
            assert!(real.abs_diff(hz as u64) < hz as u64 / 200, "{hz}: {real}");
        }
    }
}
