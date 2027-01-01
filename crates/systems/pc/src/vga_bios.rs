//! VGA BIOS video modes
//!
//! Register tables for the standard IBM VGA BIOS modes and the mode-set
//! routine used by INT 10h AH=00h. The tables program the
//! [`emu_core::vga::Vga`] chip exactly like a VGA BIOS does: sequencer,
//! CRTC, attribute controller, graphics controller, miscellaneous output,
//! DAC palette and (for text modes) the character generator in plane 2.
//!
//! # References
//! - IBM VGA Technical Reference, "BIOS video modes" and the parameter tables
//! - Ralf Brown's Interrupt List, INT 10h AH=00h and the BIOS data area
//! - FreeVGA project, register descriptions

use crate::bios_io::IoOp;
use crate::font;
use crate::svga_bios::{self, SvgaMode};
use emu_core::vga::{Model, Vga};

/// ROM segment holding the tables below
pub const ROM_SEGMENT: u16 = 0xF000;
/// Register tables for CPU replay of a mode set: one slot per BIOS mode
/// number 00h-13h (see [`write_rom_tables`])
pub const ROM_MODE_TABLES: u16 = 0xD000;
const ROM_MODE_SLOT: u16 = 0x80;
const SLOT_SEQ: u16 = 0; // 4 words: index 1-4 | value << 8
const SLOT_CRTC: u16 = 8; // 25 words
const SLOT_ATTR: u16 = 58; // 21 index/value byte pairs
const SLOT_GC: u16 = 100; // 9 words
const SLOT_SIZE: u16 = 118;
/// Default DAC contents in ROM (6-bit R, G, B per entry)
pub const ROM_DAC_EGA: u16 = 0xDA00; // 64 entries
pub const ROM_DAC_256: u16 = 0xDB00; // 256 entries
const _: () = assert!(SLOT_SIZE <= ROM_MODE_SLOT);
const _: () = assert!(ROM_MODE_TABLES + 0x14 * ROM_MODE_SLOT <= ROM_DAC_EGA);
const _: () = assert!(ROM_DAC_EGA + 64 * 3 <= ROM_DAC_256);
/// What the video BIOS can do, for INT 10h AH=1Bh
pub const ROM_FUNCTIONALITY: u16 = 0xDE00;
const FUNCTIONALITY: [u8; 16] = [
    0xFF, 0xE0, 0x0F, // modes 00h-07h and 0Dh-13h
    0, 0, 0, 0,    //
    0x07, // text modes with 200, 350 and 400 lines
    2, 8,    // character maps: at once, in all
    0xE7, // everything but summing to gray at a mode set, and more fonts
    0x0C, // display combination code, blinking or bright background
    0, 0, 0, 0,
];
const _: () = assert!(ROM_DAC_256 + 256 * 3 <= ROM_FUNCTIONALITY);
// The System Configuration Table starts at F000:E000
const _: () = assert!(ROM_FUNCTIONALITY as usize + FUNCTIONALITY.len() <= 0xE000);

/// Description of a BIOS video mode
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeInfo {
    /// BIOS mode number
    pub mode: u8,
    /// Alphanumeric (text) mode
    pub text: bool,
    /// Text columns (also for graphics modes: characters per line)
    pub cols: u8,
    /// Text rows
    pub rows: u8,
    /// Character cell height in scan lines
    pub char_height: u8,
    /// Width and height in pixels (graphics modes)
    pub width: u16,
    pub height: u16,
    /// Bits per pixel (graphics modes)
    pub bpp: u8,
    /// Physical address of the display buffer
    pub segment: u16,
    /// Size of one display page in bytes (BDA 0x44C)
    pub page_size: u16,
}

struct ModeTable {
    misc: u8,
    seq: [u8; 5],
    crtc: [u8; 25],
    attr: [u8; 21],
    gc: [u8; 9],
}

const ATTR_TEXT: [u8; 21] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x14, 0x07, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F,
    0x0C, 0x00, 0x0F, 0x08, 0x00,
];
const ATTR_EGA16: [u8; 21] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17,
    0x01, 0x00, 0x0F, 0x00, 0x00,
];
const ATTR_VGA16: [u8; 21] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x14, 0x07, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E, 0x3F,
    0x01, 0x00, 0x0F, 0x00, 0x00,
];
const GC_TEXT: [u8; 9] = [0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x0E, 0x00, 0xFF];
const GC_PLANAR: [u8; 9] = [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x0F, 0xFF];

const CRTC_TEXT40: [u8; 25] = [
    0x2D, 0x27, 0x28, 0x90, 0x2B, 0xA0, 0xBF, 0x1F, 0x00, 0x4F, 0x0D, 0x0E, 0x00, 0x00, 0x00, 0x00,
    0x9C, 0x8E, 0x8F, 0x14, 0x1F, 0x96, 0xB9, 0xA3, 0xFF,
];
const CRTC_TEXT80: [u8; 25] = [
    0x5F, 0x4F, 0x50, 0x82, 0x55, 0x81, 0xBF, 0x1F, 0x00, 0x4F, 0x0D, 0x0E, 0x00, 0x00, 0x00, 0x00,
    0x9C, 0x8E, 0x8F, 0x28, 0x1F, 0x96, 0xB9, 0xA3, 0xFF,
];
const CRTC_200_40: [u8; 25] = [
    0x2D, 0x27, 0x28, 0x90, 0x2B, 0x80, 0xBF, 0x1F, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x9C, 0x8E, 0x8F, 0x14, 0x00, 0x96, 0xB9, 0xE3, 0xFF,
];
const CRTC_200_80: [u8; 25] = [
    0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0xBF, 0x1F, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x9C, 0x8E, 0x8F, 0x28, 0x00, 0x96, 0xB9, 0xE3, 0xFF,
];
const CRTC_350: [u8; 25] = [
    0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0xBF, 0x1F, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x83, 0x85, 0x5D, 0x28, 0x0F, 0x63, 0xBA, 0xE3, 0xFF,
];
const CRTC_480: [u8; 25] = [
    0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0x0B, 0x3E, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0xEA, 0x8C, 0xDF, 0x28, 0x00, 0xE7, 0x04, 0xE3, 0xFF,
];

fn table(mode: u8) -> Option<ModeTable> {
    Some(match mode {
        0x00 | 0x01 => ModeTable {
            misc: 0x67,
            seq: [0x03, 0x08, 0x03, 0x00, 0x02],
            crtc: CRTC_TEXT40,
            attr: ATTR_TEXT,
            gc: GC_TEXT,
        },
        0x02 | 0x03 => ModeTable {
            misc: 0x67,
            seq: [0x03, 0x00, 0x03, 0x00, 0x02],
            crtc: CRTC_TEXT80,
            attr: ATTR_TEXT,
            gc: GC_TEXT,
        },
        0x04 | 0x05 => ModeTable {
            misc: 0x63,
            seq: [0x03, 0x09, 0x03, 0x00, 0x02],
            crtc: [
                0x2D, 0x27, 0x28, 0x90, 0x2B, 0x80, 0xBF, 0x1F, 0x00, 0xC1, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x9C, 0x8E, 0x8F, 0x14, 0x00, 0x96, 0xB9, 0xA2, 0xFF,
            ],
            attr: [
                0x00, 0x13, 0x15, 0x17, 0x02, 0x04, 0x06, 0x07, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15,
                0x16, 0x17, 0x01, 0x00, 0x03, 0x00, 0x00,
            ],
            gc: [0x00, 0x00, 0x00, 0x00, 0x00, 0x30, 0x0F, 0x00, 0xFF],
        },
        0x06 => ModeTable {
            misc: 0x63,
            seq: [0x03, 0x01, 0x01, 0x00, 0x06],
            crtc: [
                0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0xBF, 0x1F, 0x00, 0xC1, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x9C, 0x8E, 0x8F, 0x28, 0x00, 0x96, 0xB9, 0xC2, 0xFF,
            ],
            attr: [
                0x00, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17, 0x17,
                0x17, 0x17, 0x01, 0x00, 0x01, 0x00, 0x00,
            ],
            gc: [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0D, 0x00, 0xFF],
        },
        0x07 => ModeTable {
            misc: 0x66,
            seq: [0x03, 0x00, 0x03, 0x00, 0x02],
            crtc: [
                0x5F, 0x4F, 0x50, 0x82, 0x55, 0x81, 0xBF, 0x1F, 0x00, 0x4F, 0x0D, 0x0E, 0x00, 0x00,
                0x00, 0x00, 0x9C, 0x8E, 0x8F, 0x28, 0x0F, 0x96, 0xB9, 0xA3, 0xFF,
            ],
            attr: [
                0x00, 0x08, 0x08, 0x08, 0x08, 0x08, 0x08, 0x08, 0x10, 0x18, 0x18, 0x18, 0x18, 0x18,
                0x18, 0x18, 0x0E, 0x00, 0x0F, 0x08, 0x00,
            ],
            gc: [0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x0A, 0x00, 0xFF],
        },
        0x0D => ModeTable {
            misc: 0x63,
            seq: [0x03, 0x09, 0x0F, 0x00, 0x06],
            crtc: CRTC_200_40,
            attr: ATTR_EGA16,
            gc: GC_PLANAR,
        },
        0x0E => ModeTable {
            misc: 0x63,
            seq: [0x03, 0x01, 0x0F, 0x00, 0x06],
            crtc: CRTC_200_80,
            attr: ATTR_EGA16,
            gc: GC_PLANAR,
        },
        0x0F => ModeTable {
            misc: 0xA2,
            seq: [0x03, 0x01, 0x0F, 0x00, 0x06],
            crtc: CRTC_350,
            attr: [
                0x00, 0x08, 0x00, 0x00, 0x18, 0x18, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x18,
                0x00, 0x00, 0x0B, 0x00, 0x05, 0x00, 0x00,
            ],
            gc: GC_PLANAR,
        },
        0x10 => ModeTable {
            misc: 0xA3,
            seq: [0x03, 0x01, 0x0F, 0x00, 0x06],
            crtc: CRTC_350,
            attr: ATTR_VGA16,
            gc: GC_PLANAR,
        },
        0x11 => {
            let mut crtc = CRTC_480;
            crtc[0x17] = 0xC3;
            let mut attr = [0x3F; 21];
            attr[0] = 0x00;
            attr[16..].copy_from_slice(&[0x01, 0x00, 0x0F, 0x00, 0x00]);
            ModeTable {
                misc: 0xE3,
                seq: [0x03, 0x01, 0x0F, 0x00, 0x06],
                crtc,
                attr,
                gc: GC_PLANAR,
            }
        }
        0x12 => ModeTable {
            misc: 0xE3,
            seq: [0x03, 0x01, 0x0F, 0x00, 0x06],
            crtc: CRTC_480,
            attr: ATTR_VGA16,
            gc: GC_PLANAR,
        },
        0x13 => ModeTable {
            misc: 0x63,
            seq: [0x03, 0x01, 0x0F, 0x00, 0x0E],
            crtc: [
                0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0xBF, 0x1F, 0x00, 0x41, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x9C, 0x8E, 0x8F, 0x28, 0x40, 0x96, 0xB9, 0xA3, 0xFF,
            ],
            attr: [
                0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D,
                0x0E, 0x0F, 0x41, 0x00, 0x0F, 0x00, 0x00,
            ],
            gc: [0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0x05, 0x0F, 0xFF],
        },
        _ => return None,
    })
}

/// The modes of the EGA with an Enhanced Color Display
fn ega_table(mode: u8) -> Option<ModeTable> {
    // As on the VGA except for the timing, which is all in the first registers
    let vga = table(mode)?;
    let (misc, seq, crtc) = match mode {
        0x00 | 0x01 => (
            0xA7,
            [0x03, 0x0B, 0x03, 0x00, 0x03],
            [
                0x2D, 0x27, 0x2B, 0x2D, 0x28, 0x6D, 0x6C, 0x1F, 0x00, 0x0D, 0x0B, 0x0C, 0x00, 0x00,
                0x00, 0x00, 0x5E, 0x2B, 0x5D, 0x14, 0x0F, 0x5E, 0x0A, 0xA3, 0xFF,
            ],
        ),
        0x02 | 0x03 => (
            0xA7,
            [0x03, 0x01, 0x03, 0x00, 0x03],
            [
                0x5B, 0x4F, 0x53, 0x37, 0x51, 0x5B, 0x6C, 0x1F, 0x00, 0x0D, 0x0B, 0x0C, 0x00, 0x00,
                0x00, 0x00, 0x5E, 0x2B, 0x5D, 0x28, 0x0F, 0x5E, 0x0A, 0xA3, 0xFF,
            ],
        ),
        0x04 | 0x05 => (
            0x23,
            [0x03, 0x0B, 0x03, 0x00, 0x02],
            [
                0x37, 0x27, 0x2D, 0x37, 0x30, 0x14, 0x04, 0x11, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0xE1, 0x24, 0xC7, 0x14, 0x00, 0xE0, 0xF0, 0xA2, 0xFF,
            ],
        ),
        0x06 => (
            0x23,
            [0x03, 0x01, 0x01, 0x00, 0x06],
            [
                0x70, 0x4F, 0x59, 0x2D, 0x5E, 0x06, 0x04, 0x11, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0xE0, 0x23, 0xC7, 0x28, 0x00, 0xDF, 0xEF, 0xC2, 0xFF,
            ],
        ),
        0x0D => (
            0x23,
            [0x03, 0x0B, 0x0F, 0x00, 0x06],
            [
                0x37, 0x27, 0x2D, 0x37, 0x30, 0x14, 0x04, 0x11, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0xE1, 0x24, 0xC7, 0x14, 0x00, 0xE0, 0xF0, 0xE3, 0xFF,
            ],
        ),
        0x0E => (
            0x23,
            [0x03, 0x01, 0x0F, 0x00, 0x06],
            [
                0x70, 0x4F, 0x59, 0x2D, 0x5E, 0x06, 0x04, 0x11, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0xE0, 0x23, 0xC7, 0x28, 0x00, 0xDF, 0xEF, 0xE3, 0xFF,
            ],
        ),
        0x10 => (
            0xA7,
            [0x03, 0x01, 0x0F, 0x00, 0x06],
            [
                0x5B, 0x4F, 0x53, 0x37, 0x52, 0x00, 0x6C, 0x1F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x5E, 0x2B, 0x5D, 0x28, 0x0F, 0x5F, 0x0A, 0xE3, 0xFF,
            ],
        ),
        // The others need a monochrome monitor or a VGA
        _ => return None,
    };
    Some(ModeTable {
        misc,
        seq,
        crtc,
        ..vga
    })
}

/// Information about BIOS mode `mode` on the adapter, if its BIOS supports it
pub fn mode_info_for(model: Model, mode: u8) -> Option<ModeInfo> {
    let is_own = |m: &&SvgaMode| svga_bios::modes(model).contains(m);
    if let Some(mode) = SvgaMode::from_number(mode).filter(is_own) {
        return Some(mode.info());
    }
    let info = mode_info(mode)?;
    if !model.is_ega() {
        return Some(info);
    }
    ega_table(mode)?;
    if info.text {
        return Some(ModeInfo {
            char_height: 14,
            width: info.cols as u16 * 8,
            height: 350,
            ..info
        });
    }
    Some(info)
}

/// Information about BIOS mode `mode`, if the VGA BIOS supports it
pub fn mode_info(mode: u8) -> Option<ModeInfo> {
    let m = |text, cols, rows, ch, width, height, bpp, segment, page_size| ModeInfo {
        mode,
        text,
        cols,
        rows,
        char_height: ch,
        width,
        height,
        bpp,
        segment,
        page_size,
    };
    Some(match mode {
        0x00 | 0x01 => m(true, 40, 25, 16, 360, 400, 4, 0xB800, 0x0800),
        0x02 | 0x03 => m(true, 80, 25, 16, 720, 400, 4, 0xB800, 0x1000),
        0x04 | 0x05 => m(false, 40, 25, 8, 320, 200, 2, 0xB800, 0x4000),
        0x06 => m(false, 80, 25, 8, 640, 200, 1, 0xB800, 0x4000),
        0x07 => m(true, 80, 25, 16, 720, 400, 1, 0xB000, 0x1000),
        0x0D => m(false, 40, 25, 8, 320, 200, 4, 0xA000, 0x2000),
        0x0E => m(false, 80, 25, 8, 640, 200, 4, 0xA000, 0x4000),
        0x0F => m(false, 80, 25, 14, 640, 350, 1, 0xA000, 0x8000),
        0x10 => m(false, 80, 25, 14, 640, 350, 4, 0xA000, 0x8000),
        0x11 => m(false, 80, 30, 16, 640, 480, 1, 0xA000, 0x0000),
        0x12 => m(false, 80, 30, 16, 640, 480, 4, 0xA000, 0x0000),
        0x13 => m(false, 40, 25, 8, 320, 200, 8, 0xA000, 0x0000),
        _ => return None,
    })
}

/// 6-bit RGB of EGA color index `i` (bits: 0 B, 1 G, 2 R, 3 b, 4 g, 5 r)
fn ega_color(i: u8) -> (u8, u8, u8) {
    let c = |hi: u8, lo: u8| 42 * ((i >> hi) & 1) + 21 * ((i >> lo) & 1);
    (c(2, 5), c(1, 4), c(0, 3))
}

/// Load the 64-entry EGA palette into DAC entries 0-63
pub fn load_ega_dac(vga: &mut Vga) {
    for i in 0..64u8 {
        let (r, g, b) = ega_color(i);
        vga.set_dac_entry(i, r, g, b);
    }
}

/// Load the IBM VGA default 256-color palette (mode 13h)
pub fn load_default_256_dac(vga: &mut Vga) {
    // 0-15: the 16 CGA colors
    const CGA: [u8; 16] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x14, 0x07, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E,
        0x3F,
    ];
    for (i, &e) in CGA.iter().enumerate() {
        let (r, g, b) = ega_color(e);
        vga.set_dac_entry(i as u8, r, g, b);
    }
    // 16-31: gray ramp
    const GRAY: [u8; 16] = [0, 5, 8, 11, 14, 17, 20, 24, 28, 32, 36, 40, 45, 50, 56, 63];
    for (i, &g) in GRAY.iter().enumerate() {
        vga.set_dac_entry(16 + i as u8, g, g, g);
    }
    // 32-247: 9 hue rings of 24 colors (3 intensities x 3 saturations)
    const LEVELS: [[u8; 5]; 9] = [
        [0, 16, 31, 47, 63],
        [31, 39, 47, 55, 63],
        [45, 49, 54, 58, 63],
        [0, 7, 14, 21, 28],
        [14, 17, 21, 24, 28],
        [20, 22, 24, 26, 28],
        [0, 4, 8, 12, 16],
        [8, 10, 12, 14, 16],
        [11, 12, 13, 15, 16],
    ];
    let mut index = 32u16;
    for l in LEVELS {
        // Ring: blue -> magenta -> red -> yellow -> green -> cyan -> blue
        let mut ring = Vec::with_capacity(24);
        for k in 0..4 {
            ring.push((l[k], l[0], l[4])); // R up
        }
        for k in 0..4 {
            ring.push((l[4], l[0], l[4 - k])); // B down
        }
        for k in 0..4 {
            ring.push((l[4], l[k], l[0])); // G up
        }
        for k in 0..4 {
            ring.push((l[4 - k], l[4], l[0])); // R down
        }
        for k in 0..4 {
            ring.push((l[0], l[4], l[k])); // B up
        }
        for k in 0..4 {
            ring.push((l[0], l[4 - k], l[4])); // G down
        }
        for (r, g, b) in ring {
            vga.set_dac_entry(index as u8, r, g, b);
            index += 1;
        }
    }
    for i in 248..=255u8 {
        vga.set_dac_entry(i, 0, 0, 0);
    }
}

/// Load an 8xN ROM font into character map `map` (0-7) of plane 2
pub fn load_font(vga: &mut Vga, height: u8, map: u8) {
    let base = (map as usize & 3) * 0x4000 + (map as usize >> 2) * 0x2000;
    for c in 0..=255u8 {
        let glyph: &[u8] = match height {
            8 => font::get_font_8x8(c),
            14 => font::get_font_8x14(c),
            _ => font::get_font_8x16(c),
        };
        let off = base + c as usize * 32;
        for line in 0..32 {
            *vga.plane_byte_mut(2, off + line) = glyph.get(line).copied().unwrap_or(0);
        }
    }
}

/// Program the adapter for BIOS mode `mode`. When `clear` is set the display
/// memory is cleared (spaces with attribute 07h in text modes).
/// Returns `None` for modes the VGA BIOS does not support.
pub fn set_mode(vga: &mut Vga, mode: u8, clear: bool) -> Option<ModeInfo> {
    let info = set_mode_registers(vga, mode)?;
    if clear {
        self::clear(vga, mode);
        if info.text {
            for i in (0..0x8000).step_by(2) {
                *vga.plane_byte_mut(0, i) = 0x20;
                *vga.plane_byte_mut(1, i) = 0x07;
            }
        }
    }
    if info.text {
        load_font(vga, info.char_height, 0);
    }
    Some(info)
}

/// Program the registers and DAC for BIOS mode `mode`, leaving display
/// memory alone (see [`mode_memory_ops`] for the memory part)
pub fn set_mode_registers(vga: &mut Vga, mode: u8) -> Option<ModeInfo> {
    let info = mode_info_for(vga.model(), mode)?;
    if let Some(svga) = SvgaMode::from_number(mode) {
        set_mode_registers(vga, svga.base_mode())?;
        apply(vga, &svga.port_ops());
        return Some(info);
    }
    let t = match vga.model() {
        model if model.is_ega() => ega_table(mode)?,
        _ => table(mode)?,
    };
    vga.load_registers(t.misc, &t.seq, &t.crtc, &t.attr, &t.gc);
    if mode == 0x13 {
        load_default_256_dac(vga);
    } else {
        load_ega_dac(vga);
    }
    // DAC pixel mask
    vga.io_write(0x3C6, 0xFF);
    apply(vga, &vga_extension_ops(vga.model(), crtc_port(mode)));
    Some(info)
}

/// The writes that make an adapter with more than a VGA a plain VGA
fn vga_extension_ops(model: Model, crtc_port: u16) -> Vec<IoOp> {
    match model {
        Model::Gd5446 => svga_bios::vga_mode_ops(crtc_port),
        Model::Nv20 => crate::geforce_bios::vga_mode_ops(crtc_port),
        Model::Avenger => crate::voodoo3_bios::vga_mode_ops(crtc_port),
        _ => Vec::new(),
    }
}

/// Clear the memory that `mode` shows, or all of a smaller adapter. A driver may have
/// something in the rest.
fn clear(vga: &mut Vga, mode: u8) {
    let own = SvgaMode::from_number(mode);
    let size = own.map_or(0x4_0000, |own| own.pitch() * own.height as u32);
    if own.is_some_and(|own| own.is_of_voodoo3()) {
        return vga.v3_clear(size as usize);
    }
    match vga.nv_memory() {
        Some(memory) => memory[..size as usize].fill(0),
        None => vga.clear_memory(),
    }
}

/// Clear the memory for a mode of the GeForce 3 or the Voodoo3, which the ports of
/// [`mode_memory_ops`] do not do
// TODO: In V86 mode write through the CPU, so that a monitor that virtualizes video
// memory sees it
pub fn clear_geforce(vga: &mut Vga, mode: u8) {
    if SvgaMode::from_number(mode).is_some_and(|m| m.is_of_geforce() || m.is_of_voodoo3()) {
        clear(vga, mode);
    }
}

/// Port of the CRT controller in a mode of the BIOS
pub fn crtc_port(mode: u8) -> u16 {
    if mode == 0x07 || mode == 0x0F {
        0x3B4
    } else {
        0x3D4
    }
}

/// Perform port accesses that take no data from the memory
fn apply(vga: &mut Vga, ops: &[IoOp]) {
    for op in ops {
        match *op {
            IoOp::Out8(port, v) => vga.io_write(port, v),
            IoOp::Out16(port, v) => {
                let [index, v] = v.to_le_bytes();
                vga.io_write(port, index);
                vga.io_write(port + 1, v);
            }
            IoOp::Out32(port, v) => {
                for (port, byte) in (port..).zip(v.to_le_bytes()) {
                    vga.io_write(port, byte);
                }
            }
            IoOp::In8(port) => {
                vga.io_read(port);
            }
            _ => unreachable!("needs the memory"),
        }
    }
}

/// The display memory part of [`set_mode`] as CPU accesses, to run after
/// the mode's registers are loaded: clearing the mode's memory window
/// (spaces with attribute 07h in text modes) and, for text modes, loading
/// the ROM font into plane 2
pub fn mode_memory_ops(mode: u8, clear: bool) -> Vec<IoOp> {
    if let Some(mode) = SvgaMode::from_number(mode) {
        return if clear && !mode.is_of_geforce() && !mode.is_of_voodoo3() {
            svga_bios::clear_ops()
        } else {
            Vec::new()
        };
    }
    let (Some(info), Some(t)) = (mode_info(mode), table(mode)) else {
        return Vec::new();
    };
    let mut ops = Vec::new();
    if clear {
        let (count, value) = if info.text {
            (0x4000, 0x0720)
        } else if info.segment == 0xA000 {
            (0x8000, 0)
        } else {
            (0x4000, 0)
        };
        ops.push(IoOp::Fill {
            seg: info.segment,
            off: 0,
            count,
            value,
        });
    }
    if info.text {
        let source = FontSource::Rom(info.char_height);
        ops.extend(font_ops(TextAccess::from(&t), source, 0, 256, 0));
    }
    ops
}

/// Sequencer/graphics controller values a font load restores afterwards
#[derive(Debug, Clone, Copy)]
pub struct TextAccess {
    pub seq2: u8,
    pub seq4: u8,
    pub gc4: u8,
    pub gc5: u8,
    pub gc6: u8,
}

impl TextAccess {
    /// The values of BIOS mode `mode` (of text mode 3 when there is no such
    /// mode).
    ///
    /// Not what the chip holds now: in V86 mode a monitor may keep the
    /// registers of the program to itself while the chip shows something
    /// else, such as Windows 98 with its startup picture still on the screen.
    pub fn of_mode(mode: u8) -> Self {
        Self::from(&base_table(mode))
    }
}

impl From<&ModeTable> for TextAccess {
    fn from(t: &ModeTable) -> Self {
        Self {
            seq2: t.seq[2],
            seq4: t.seq[4],
            gc4: t.gc[4],
            gc5: t.gc[5],
            gc6: t.gc[6],
        }
    }
}

/// CRT controller register `index` of BIOS mode `mode`, for the same reason
/// as in [`TextAccess::of_mode`]
pub fn mode_crtc(mode: u8, index: usize) -> u8 {
    base_table(mode).crtc[index]
}

/// The registers of BIOS mode `mode` of the VGA, or of the VGA mode that a
/// mode of the SVGA adapter is based on
fn base_table(mode: u8) -> ModeTable {
    let mode = SvgaMode::from_number(mode).map_or(mode, |svga| svga.base_mode());
    table(mode).unwrap_or_else(|| table(3).unwrap())
}

/// Glyph data for a font load
#[derive(Debug, Clone, Copy)]
pub enum FontSource {
    /// The ROM font with this character height (8, 14 or 16)
    Rom(u8),
    /// A user table at `seg:off` with `height` bytes per character
    User { seg: u16, off: u16, height: u8 },
}

/// Load `count` glyphs starting at character `first` into character map
/// `map` (0-7) of plane 2, as CPU accesses the way a VGA BIOS does it:
/// switch the sequencer and graphics controller to plain access of plane
/// 2 at A0000h, copy the glyphs into their 32-byte cells (a full ROM font
/// clears the cells first), then restore `restore`
pub fn font_ops(
    restore: TextAccess,
    source: FontSource,
    first: u16,
    count: u16,
    map: u8,
) -> Vec<IoOp> {
    use crate::vga_int10::{FONT_8X14_OFFSET, FONT_8X16_OFFSET, FONT_8X8_OFFSET};
    let base = (map as u16 & 3) * 0x4000 + (map as u16 >> 2) * 0x2000;
    let (src_seg, src_off, height) = match source {
        FontSource::Rom(14) => (ROM_SEGMENT, FONT_8X14_OFFSET, 14),
        FontSource::Rom(8) => (ROM_SEGMENT, FONT_8X8_OFFSET, 8),
        FontSource::Rom(_) => (ROM_SEGMENT, FONT_8X16_OFFSET, 16),
        FontSource::User { seg, off, height } => (seg, off, height.clamp(1, 32) as u16),
    };
    let word = |index: u8, value: u8| (value as u16) << 8 | index as u16;
    let mut ops = vec![
        IoOp::Out16(0x3C4, word(2, 0x04)), // map mask: plane 2
        IoOp::Out16(0x3C4, word(4, 0x07)), // sequential, no chain 4
        IoOp::Out16(0x3CE, word(4, 0x02)), // read map 2
        IoOp::Out16(0x3CE, word(5, 0x00)), // write mode 0, no odd/even
        IoOp::Out16(0x3CE, word(6, 0x04)), // A0000h, 64KB, text
    ];
    let dst_off = base.wrapping_add(first.wrapping_mul(32));
    if matches!(source, FontSource::Rom(_)) {
        ops.push(IoOp::Fill {
            seg: 0xA000,
            off: dst_off,
            count: count * 16,
            value: 0,
        });
    }
    ops.push(IoOp::Copy {
        src_seg,
        src_off,
        dst_seg: 0xA000,
        dst_off,
        row_len: height,
        dst_stride: 32,
        rows: count,
    });
    ops.extend([
        IoOp::Out16(0x3C4, word(2, restore.seq2)),
        IoOp::Out16(0x3C4, word(4, restore.seq4)),
        IoOp::Out16(0x3CE, word(4, restore.gc4)),
        IoOp::Out16(0x3CE, word(5, restore.gc5)),
        IoOp::Out16(0x3CE, word(6, restore.gc6)),
    ]);
    ops
}

/// Write the mode register tables and default palettes into the BIOS ROM
/// image (64KB, segment F000), for [`mode_port_ops`]
pub fn write_rom_tables(rom: &mut [u8]) {
    let functionality = ROM_FUNCTIONALITY as usize;
    rom[functionality..functionality + FUNCTIONALITY.len()].copy_from_slice(&FUNCTIONALITY);
    for mode in 0..0x14u8 {
        let Some(t) = table(mode) else {
            continue;
        };
        let base = (ROM_MODE_TABLES + mode as u16 * ROM_MODE_SLOT) as usize;
        for i in 1..5 {
            let o = base + (SLOT_SEQ as usize) + (i - 1) * 2;
            rom[o] = i as u8;
            rom[o + 1] = t.seq[i];
        }
        for (i, &v) in t.crtc.iter().enumerate() {
            let o = base + SLOT_CRTC as usize + i * 2;
            rom[o] = i as u8;
            rom[o + 1] = v;
        }
        for (i, &v) in t.attr.iter().enumerate() {
            let o = base + SLOT_ATTR as usize + i * 2;
            rom[o] = i as u8;
            rom[o + 1] = v;
        }
        for (i, &v) in t.gc.iter().enumerate() {
            let o = base + SLOT_GC as usize + i * 2;
            rom[o] = i as u8;
            rom[o + 1] = v;
        }
    }
    let mut vga = Vga::new();
    load_ega_dac(&mut vga);
    for i in 0..64u8 {
        let (r, g, b) = vga.dac_entry(i);
        let o = ROM_DAC_EGA as usize + i as usize * 3;
        rom[o..o + 3].copy_from_slice(&[r, g, b]);
    }
    load_default_256_dac(&mut vga);
    for i in 0..=255u8 {
        let (r, g, b) = vga.dac_entry(i);
        let o = ROM_DAC_256 as usize + i as usize * 3;
        rom[o..o + 3].copy_from_slice(&[r, g, b]);
    }
}

/// The port writes of [`set_mode`] as a VGA BIOS performs them (sequencer
/// reset, misc output, CRTC unlocked, attribute controller after a status
/// read, graphics controller, DAC, pixel mask), reading the register data
/// from the ROM tables of [`write_rom_tables`]. Display memory and font
/// loading are not port I/O and not included.
pub fn mode_port_ops(model: Model, mode: u8) -> Option<Vec<IoOp>> {
    if matches!(model, Model::Gd5446 | Model::Nv20 | Model::Avenger) {
        // From a plain VGA mode, as the chip only adds registers
        let svga = SvgaMode::from_number(mode);
        let base = svga.map_or(mode, |svga| svga.base_mode());
        let mut ops = Vec::new();
        if model == Model::Gd5446 {
            // Without the extended writes first, so that the mask of the VGA for
            // four planes leaves the upper bits. A driver may have them on.
            ops.push(IoOp::Out16(0x3CE, 0x000B));
        } else if model == Model::Avenger {
            ops.extend(vga_extension_ops(model, crtc_port(mode)));
        } else {
            // The DAC takes 6 bits.
            let port = crate::geforce_bios::GENERAL_CONTROL;
            ops.extend(crate::geforce_bios::register_ops(crtc_port(mode), port, 0));
        }
        ops.extend(mode_port_ops(Model::Vga, base)?);
        ops.extend(match svga {
            Some(svga) => svga.port_ops(),
            None => vga_extension_ops(model, crtc_port(mode)),
        });
        return Some(ops);
    }
    let t = table(mode)?;
    let slot = ROM_MODE_TABLES + mode as u16 * ROM_MODE_SLOT;
    let crtc_base = if t.misc & 1 != 0 { 0x3D0 } else { 0x3B0 };
    let words = |port: u16, off: u16, count: u16| IoOp::OutWords {
        port,
        seg: ROM_SEGMENT,
        off,
        count,
    };
    let (dac, entries) = if mode == 0x13 {
        (ROM_DAC_256, 256)
    } else {
        (ROM_DAC_EGA, 64)
    };
    Some(vec![
        IoOp::Out16(0x3C4, 0x0100), // synchronous reset
        words(0x3C4, slot + SLOT_SEQ, 4),
        IoOp::Out8(0x3C2, t.misc),
        IoOp::Out16(0x3C4, (t.seq[0] as u16) << 8),
        // Clear the CRTC write protection before loading registers 0-7
        IoOp::Out16(crtc_base + 4, (((t.crtc[0x11] & 0x7F) as u16) << 8) | 0x11),
        words(crtc_base + 4, slot + SLOT_CRTC, 25),
        IoOp::In8(crtc_base + 0xA), // attribute flip-flop to index
        IoOp::OutBytes {
            port: 0x3C0,
            seg: ROM_SEGMENT,
            off: slot + SLOT_ATTR,
            count: 42,
        },
        IoOp::Out8(0x3C0, 0x20), // palette address source: display on
        words(0x3CE, slot + SLOT_GC, 9),
        IoOp::Out8(0x3C8, 0),
        IoOp::OutBytes {
            port: 0x3C9,
            seg: ROM_SEGMENT,
            off: dac,
            count: entries * 3,
        },
        IoOp::Out8(0x3C6, 0xFF),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::vga::avenger;

    /// Replay `ops` against a VGA, reading block data from `rom`
    fn replay(vga: &mut Vga, rom: &[u8], ops: &[IoOp]) {
        for op in ops {
            match *op {
                IoOp::Out8(p, v) => vga.io_write(p, v),
                IoOp::Out16(p, v) => {
                    vga.io_write(p, v as u8);
                    vga.io_write(p + 1, (v >> 8) as u8);
                }
                IoOp::Out32(p, v) => {
                    for (p, byte) in (p..).zip(v.to_le_bytes()) {
                        vga.io_write(p, byte);
                    }
                }
                IoOp::In8(p) => {
                    vga.io_read(p);
                }
                IoOp::OutBytes {
                    port, off, count, ..
                } => {
                    for i in 0..count {
                        vga.io_write(port, rom[(off + i) as usize]);
                    }
                }
                IoOp::OutWords {
                    port, off, count, ..
                } => {
                    for i in 0..count {
                        let o = (off + i * 2) as usize;
                        vga.io_write(port, rom[o]);
                        vga.io_write(port + 1, rom[o + 1]);
                    }
                }
                IoOp::Fill { .. } | IoOp::Copy { .. } => panic!("memory op in a port program"),
            }
        }
    }

    /// Mode numbers of the VGA BIOS
    const VGA_MODES: [u8; 15] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x12, 0x13,
    ];

    fn modes(model: Model) -> Vec<u8> {
        let mut modes = VGA_MODES.to_vec();
        modes.extend(svga_bios::modes(model).iter().map(|m| m.number));
        modes
    }

    #[test]
    fn mode_port_ops_program_the_same_registers_as_set_mode() {
        let mut rom = vec![0u8; 0x10000];
        write_rom_tables(&mut rom);
        for model in [Model::Vga, Model::Gd5446, Model::Nv20, Model::Avenger] {
            for mode in modes(model) {
                let mut direct = Vga::with_model(model);
                set_mode(&mut direct, 0x12, false);
                if model == Model::Gd5446 {
                    set_mode(&mut direct, 0x69, false);
                    // As the driver of Windows XP leaves it
                    direct.io_write(0x3CE, 0x0B);
                    direct.io_write(0x3CF, 0x24);
                }
                if model == Model::Nv20 {
                    set_mode(&mut direct, 0x44, false);
                    // As a driver leaves it
                    for (i, v) in [(0x31, 1), (0x39, 0), (0x1D, 4), (0x2F, 0)] {
                        direct.io_write(0x3D4, i);
                        direct.io_write(0x3D5, v);
                    }
                    let control = crate::geforce_bios::GENERAL_CONTROL;
                    for (at, v) in (control..).zip(0x0010_1130u32.to_le_bytes()) {
                        direct.nv_register_write(at, v);
                    }
                }
                if model == Model::Avenger {
                    set_mode(&mut direct, 0x54, false);
                    // As a driver leaves it, with a palette of 8 bits and a bank
                    for register in [avenger::VGA_INIT0, avenger::VGA_INIT1] {
                        let port = avenger::BIOS_PORTS + register;
                        let v = direct.io_read(port);
                        direct.io_write(port, v | avenger::WIDE_PALETTE as u8);
                    }
                }
                let mut replayed = direct.clone();
                set_mode(&mut direct, mode, false);
                replay(&mut replayed, &rom, &mode_port_ops(model, mode).unwrap());
                // The registers that the last access selected differ
                for vga in [&mut direct, &mut replayed] {
                    vga.io_read(0x3BA);
                    vga.io_read(0x3DA);
                    for port in [0x3C0, 0x3C4, 0x3CE, 0x3B4, 0x3D4] {
                        vga.io_write(port, 0x20);
                    }
                    let (r, g, b) = vga.dac_entry(0);
                    vga.io_write(0x3C8, 0);
                    for v in [r, g, b] {
                        vga.io_write(0x3C9, v);
                    }
                }
                assert_eq!(
                    replayed.registers(),
                    direct.registers(),
                    "{model:?} mode {mode:02X}"
                );
            }
        }
    }

    #[test]
    fn all_modes_have_expected_resolution() {
        for model in [Model::Vga, Model::Gd5446, Model::Nv20, Model::Avenger] {
            for mode in modes(model) {
                let mut vga = Vga::with_model(model);
                let info = set_mode(&mut vga, mode, true).unwrap();
                assert_eq!(
                    vga.resolution(),
                    (info.width as usize, info.height as usize),
                    "mode {mode:02X}"
                );
                assert_eq!(vga.is_graphics(), !info.text, "mode {mode:02X}");
            }
        }
        assert!(set_mode(&mut Vga::new(), 0x14, true).is_none());
    }

    #[test]
    fn default_palette_ring() {
        let mut vga = Vga::new();
        load_default_256_dac(&mut vga);
        assert_eq!(vga.dac_entry(32), (0, 0, 63));
        assert_eq!(vga.dac_entry(40), (63, 0, 0));
        assert_eq!(vga.dac_entry(48), (0, 63, 0));
        assert_eq!(vga.dac_entry(6), (42, 21, 0)); // brown
        assert_eq!(vga.dac_entry(31), (63, 63, 63));
    }

    #[test]
    fn text_mode_renders_font_from_plane_2() {
        let mut vga = Vga::new();
        set_mode(&mut vga, 0x03, true).unwrap();
        vga.set_crtc(0x0A, 0x20); // cursor off
        vga.mem_write(0xB8000, 0xDB); // full block
        vga.mem_write(0xB8001, 0x0F);
        let mut px = Vec::new();
        vga.render(&mut px);
        // Row 5 of the block is set: white; 9th column repeats (line graphics)
        assert_eq!(px[5 * 720], 0xFFFF_FFFF);
        assert_eq!(px[5 * 720 + 8], 0xFFFF_FFFF);
        // Next cell is a space with attribute 07: black
        assert_eq!(px[5 * 720 + 9], 0xFF00_0000);
    }
}
