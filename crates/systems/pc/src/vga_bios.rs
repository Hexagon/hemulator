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

use crate::font;
use emu_core::vga::Vga;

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
    let plane = vga.plane_mut(2);
    for c in 0..=255u8 {
        let glyph: &[u8] = match height {
            8 => font::get_font_8x8(c),
            14 => font::get_font_8x14(c),
            _ => font::get_font_8x16(c),
        };
        let off = base + c as usize * 32;
        plane[off..off + 32].fill(0);
        plane[off..off + glyph.len()].copy_from_slice(glyph);
    }
}

/// Program the VGA for BIOS mode `mode`. When `clear` is set the display
/// memory is cleared (spaces with attribute 07h in text modes).
/// Returns `None` for modes the VGA BIOS does not support.
pub fn set_mode(vga: &mut Vga, mode: u8, clear: bool) -> Option<ModeInfo> {
    let info = mode_info(mode)?;
    let t = table(mode)?;
    vga.load_registers(t.misc, &t.seq, &t.crtc, &t.attr, &t.gc);
    if mode == 0x13 {
        load_default_256_dac(vga);
    } else {
        load_ega_dac(vga);
    }
    // DAC pixel mask
    vga.io_write(0x3C6, 0xFF);
    if clear {
        vga.clear_memory();
        if info.text {
            for i in (0..0x8000).step_by(2) {
                vga.plane_mut(0)[i] = 0x20;
                vga.plane_mut(1)[i] = 0x07;
            }
        }
    }
    if info.text {
        load_font(vga, info.char_height, 0);
    }
    Some(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_modes_have_expected_resolution() {
        for mode in [
            0x00u8, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x12,
            0x13,
        ] {
            let mut vga = Vga::new();
            let info = set_mode(&mut vga, mode, true).unwrap();
            assert_eq!(
                vga.resolution(),
                (info.width as usize, info.height as usize),
                "mode {mode:02X}"
            );
            assert_eq!(vga.is_graphics(), !info.text, "mode {mode:02X}");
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
