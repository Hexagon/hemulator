//! What the BIOS of the Voodoo3 has in addition to that of a VGA: the modes in which the
//! chip makes the picture, and their VESA functions.
//!
//! The modes have the numbers of the VESA standard. Where that has 24 bits for a pixel,
//! there are 32, and there are no modes with 15 bits, which the chip cannot show, and
//! none with 16 colors beyond those of the VGA. The numbers below 80h are the emulator's
//! own.
//!
//! # References
//! - 3dfx, *Avenger High Performance Graphics Engine for 3D Game Acceleration*,
//!   revision 0.97, sections 5, 14 and 16
//! - VESA BIOS Extension (VBE) Core Functions 2.0

use crate::bios_io::IoOp;
use crate::cpu::PcCpu;
use crate::svga_bios::{crtc, index, SvgaMode, Timing};
use emu_core::vga::avenger::{self as card, BIOS_PORTS};
use emu_core::vga::Model;

/// Places in the ROM, after those of `geforce_bios`
pub const OEM_STRING: u16 = 0xE200;
pub const WINDOW_FUNCTION: u16 = 0xE230;
pub const MODE_LIST: u16 = 0xE240;

/// KB in a step of the banks
pub const GRANULARITY: u16 = 32;

const OEM_NAME: &[u8] = b"Hemulator Voodoo3 VGA BIOS\0";

/// Bank of the window: BH = 0 sets it to DX, BH = 1 returns it in DX. The ports of the
/// card can be anywhere, which the service knows.
const WINDOW_CODE: &[u8] = &[
    0xB8, 0x05, 0x4F, // MOV AX,4F05h
    0xCD, 0x10, // INT 10h
    0xCB, // RETF
];

const fn mode(number: u8, vesa: u16, width: u16, height: u16, bpp: u8) -> SvgaMode {
    SvgaMode {
        number,
        vesa,
        width,
        height,
        bpp,
    }
}

pub const MODES: [SvgaMode; 16] = [
    mode(0x45, 0x100, 640, 400, 8),
    mode(0x46, 0x101, 640, 480, 8),
    mode(0x47, 0x103, 800, 600, 8),
    mode(0x48, 0x105, 1024, 768, 8),
    mode(0x49, 0x107, 1280, 1024, 8),
    mode(0x4A, 0x11C, 1600, 1200, 8),
    mode(0x4B, 0x111, 640, 480, 16),
    mode(0x4C, 0x112, 640, 480, 32),
    mode(0x4D, 0x114, 800, 600, 16),
    mode(0x4E, 0x115, 800, 600, 32),
    mode(0x4F, 0x117, 1024, 768, 16),
    mode(0x50, 0x118, 1024, 768, 32),
    mode(0x51, 0x11A, 1280, 1024, 16),
    mode(0x52, 0x11B, 1280, 1024, 32),
    mode(0x53, 0x11E, 1600, 1200, 16),
    mode(0x54, 0x11F, 1600, 1200, 32),
];

/// The longest line, in bytes
pub const LONGEST: u32 = 0x3FF0;

/// The write that sets a register of the chip. It has 32 bits: 3dfx's Windows driver traps
/// the first port of each register, to keep a DOS window away from the picture of Windows.
fn register_op(register: u16, value: u32) -> IoOp {
    IoOp::Out32(BIOS_PORTS + register, value)
}

/// The writes that make the chip a plain VGA
pub fn vga_mode_ops(crtc_port: u16) -> Vec<IoOp> {
    let mut ops: Vec<IoOp> = [
        (card::VIDEO_CONFIG, 0),
        (card::VGA_INIT0, card::WAKE_UP | card::EXTENSIONS),
        (card::VGA_INIT1, 0),
        (card::DAC_MODE, 0),
    ]
    .into_iter()
    .map(|(register, value)| register_op(register, value))
    .collect();
    // The scratch registers. 3dfx's Windows drivers use the card only when the
    // first one holds the high byte of the address of its ports.
    ops.extend((0x1A..=0x21).map(|i| {
        let ports = (card::BIOS_PORTS >> 8) as u8;
        index(crtc_port, i, if i == 0x1C { ports } else { 0 })
    }));
    ops
}

/// The writes that turn mode 13h into `mode`
pub fn port_ops(mode: &SvgaMode, timing: &Timing) -> Vec<IoOp> {
    let mut ops = vec![
        // The clock of the chip
        IoOp::Out8(0x3C2, 0x2F | timing.polarity),
        index(0x3D4, 0x11, 0),
    ];
    for (i, v) in crtc(mode, timing, 8, 0).into_iter().enumerate() {
        ops.push(index(0x3D4, i as u8, v));
    }
    let bit = |v: u16, from: u16, to: u16| ((v >> from & 1) << to) as u8;
    let [total, start, end] = timing.horizontal.map(|v| v / 8);
    let shown = mode.width / 8;
    let horizontal = bit(total - 5, 8, 0)
        | bit(shown - 1, 8, 2)
        | bit(shown, 8, 4)
        | bit(total - 1, 6, 5)
        | bit(start, 8, 6)
        | bit(end, 5, 7);
    let [total, start, _] = timing.vertical;
    let vertical = bit(total - 2, 10, 0)
        | bit(mode.height - 1, 10, 2)
        | bit(mode.height, 10, 4)
        | bit(start, 10, 6);
    ops.push(index(0x3D4, 0x1A, horizontal));
    ops.push(index(0x3D4, 0x1B, vertical));
    let format = match mode.bpp {
        8 => 0,
        16 => 1,
        _ => 3,
    };
    // The chip makes the picture and shows the desktop. Only 8 bits use the palette.
    let direct = u32::from(mode.bpp != 8) << 10;
    let config = 1 | 1 << 7 | direct | format << 18;
    let size = u32::from(mode.height) << 12 | u32::from(mode.width);
    let init = card::WAKE_UP | card::EXTENSIONS | card::EXTENDED_PICTURE;
    for (register, value) in [
        (card::VGA_INIT0, init),
        (card::VGA_INIT1, 0),
        (card::DAC_MODE, 0),
        (card::PLL0, card::pll_for(timing.clock.into())),
        (card::SCREEN_SIZE, size),
        (card::DESKTOP_START, 0),
        (card::DESKTOP_STRIDE, mode.pitch()),
        (card::VIDEO_CONFIG, config),
    ] {
        ops.push(register_op(register, value));
    }
    ops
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
const _: () = assert!(MODE_LIST as usize + MODES.len() * 2 + 2 <= 0xE280);

/// The VESA functions that set registers of the chip
impl PcCpu {
    pub(crate) fn is_voodoo3(&self) -> bool {
        self.cpu.memory.vga.model() == Model::Avenger
    }

    fn voodoo3_write(&mut self, register: u16, value: u32) {
        for (port, byte) in (BIOS_PORTS + register..).zip(value.to_le_bytes()) {
            self.cpu.memory.vga.io_write(port, byte);
        }
        self.vga_log(register_op(register, value));
    }

    fn voodoo3_read(&self, register: u16) -> u32 {
        let vga = &self.cpu.memory.vga;
        u32::from_le_bytes([0, 1, 2, 3].map(|i| vga.io_read(BIOS_PORTS + register + i)))
    }

    /// 4F05h: the bank of window A, for reading and writing
    pub(crate) fn voodoo3_window(&mut self) -> bool {
        let register = card::VGA_INIT1;
        let value = self.voodoo3_read(register);
        match (self.cpu.bx >> 8 & 0xFF, self.cpu.bx & 0xFF) {
            (0, 0) => {
                let bank = self.cpu.dx & 0xFFFF;
                if bank >= (card::MEMORY_SIZE >> 15) as u32 {
                    return false;
                }
                self.voodoo3_write(register, value & !0xF_FFFF | bank << 10 | bank);
                true
            }
            (1, 0) => {
                self.cpu.dx = value & 0x3FF;
                true
            }
            _ => false,
        }
    }

    pub(crate) fn voodoo3_set_pitch(&mut self, pitch: u32) {
        self.voodoo3_write(card::DESKTOP_STRIDE, pitch);
    }

    /// The first byte of the picture
    pub(crate) fn voodoo3_set_start(&mut self, start: u32) {
        self.voodoo3_write(card::DESKTOP_START, start);
    }

    /// 4F08h: bits for each color of the palette, which `wanted` changes
    pub(crate) fn voodoo3_palette_width(&mut self, wanted: Option<u8>) -> u32 {
        let register = card::VGA_INIT0;
        let mut value = self.voodoo3_read(register);
        if let Some(bits) = wanted {
            value = value & !card::WIDE_PALETTE | (u32::from(bits >= 8) * card::WIDE_PALETTE);
            self.voodoo3_write(register, value);
        }
        match value & card::WIDE_PALETTE {
            0 => 6,
            _ => 8,
        }
    }
}
