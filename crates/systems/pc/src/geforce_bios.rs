//! What the BIOS of the GeForce 3 has in addition to that of a VGA: the modes with
//! packed pixels, the ports that it sets the registers of the chip with, and the
//! tables that drivers look for in its ROM.
//!
//! The modes have the numbers of the VESA standard. Where that has 24 bits for a
//! pixel, there are 32, as with the BIOSes of NVIDIA. The numbers below 80h are the
//! emulator's own. There are no modes with 16 colors beyond those of the VGA.
//!
//! # References
//! - envytools (MIT license), `docs/hw/display/nv3/pcrtc.rst` and
//!   `docs/hw/bus/prma.rst`: ports to the registers in real mode, banks
//! - nouveau (MIT license), `nouveau_bios.c` and `nvkm/subdev/bios`: what a driver
//!   reads in the ROM
//! - VESA BIOS Extension (VBE) Core Functions 2.0

use crate::bios_io::IoOp;
use crate::svga_bios::{crtc, index, SvgaMode, Timing};
use emu_core::vga::nv20::pll_for;

/// Places in the ROM, between those of `svga_bios`
pub const OEM_STRING: u16 = 0xE118;
pub const WINDOW_FUNCTION: u16 = 0xE160;
pub const MODE_LIST: u16 = 0xE1B0;

/// KB in a step of the bank registers
pub const GRANULARITY: u16 = 32;

const OEM_NAME: &[u8] = b"Hemulator GeForce3 VGA BIOS\0";

/// Bank of the window: BH = 0 sets it to DX, BH = 1 returns it in DX
const WINDOW_CODE: &[u8] = &[
    0x88, 0xD4, // MOV AH,DL
    0xBA, 0xD4, 0x03, // MOV DX,3D4h
    0xB0, 0x1D, // MOV AL,1Dh
    0x84, 0xFF, // TEST BH,BH
    0x75, 0x05, // JNZ get
    0xEF, // OUT DX,AX
    0xFE, 0xC0, // INC AL
    0xEF, // OUT DX,AX
    0xCB, // RETF
    0xEE, // get: OUT DX,AL
    0x42, // INC DX
    0xEC, // IN AL,DX
    0x30, 0xE4, // XOR AH,AH
    0x89, 0xC2, // MOV DX,AX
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

pub const MODES: [SvgaMode; 21] = [
    mode(0x30, 0x100, 640, 400, 8),
    mode(0x31, 0x101, 640, 480, 8),
    mode(0x32, 0x103, 800, 600, 8),
    mode(0x33, 0x105, 1024, 768, 8),
    mode(0x34, 0x107, 1280, 1024, 8),
    mode(0x35, 0x11C, 1600, 1200, 8),
    mode(0x36, 0x110, 640, 480, 15),
    mode(0x37, 0x111, 640, 480, 16),
    mode(0x38, 0x112, 640, 480, 32),
    mode(0x39, 0x113, 800, 600, 15),
    mode(0x3A, 0x114, 800, 600, 16),
    mode(0x3B, 0x115, 800, 600, 32),
    mode(0x3C, 0x116, 1024, 768, 15),
    mode(0x3D, 0x117, 1024, 768, 16),
    mode(0x3E, 0x118, 1024, 768, 32),
    mode(0x3F, 0x119, 1280, 1024, 15),
    mode(0x40, 0x11A, 1280, 1024, 16),
    mode(0x41, 0x11B, 1280, 1024, 32),
    mode(0x42, 0x11D, 1600, 1200, 15),
    mode(0x43, 0x11E, 1600, 1200, 16),
    mode(0x44, 0x11F, 1600, 1200, 32),
];

/// The start of the picture, in bytes
pub const START: u32 = 0x60_0800;
/// Bit 20: the palette has 8 bits for each color
pub const GENERAL_CONTROL: u32 = 0x68_0600;
pub const WIDE_PALETTE: u32 = 1 << 20;
const PIXEL_PLL: u32 = 0x68_0508;
const PLL_SELECT: u32 = 0x68_050C;

/// The writes that set a register in memory, with the ports beside the CRT controller
/// at `crtc_port`
pub fn register_ops(crtc_port: u16, register: u32, v: u32) -> Vec<IoOp> {
    let ports = crtc_port - 4;
    let half = |port: u16, v: u32| IoOp::Out16(port, v as u16);
    vec![
        // The address, then the value
        index(crtc_port, 0x38, 0x03),
        half(ports, register),
        half(ports + 2, register >> 16),
        index(crtc_port, 0x38, 0x05),
        half(ports, v),
        half(ports + 2, v >> 16),
        index(crtc_port, 0x38, 0),
    ]
}

/// The registers beyond those of the VGA that a mode set writes
fn extension_ops(crtc_port: u16, registers: [(u8, u8); 6], packed: [u32; 3]) -> Vec<IoOp> {
    // Unlock, no banks, no cursor and not interlaced
    let plain = [(0x1F, 0x57), (0x1D, 0), (0x1E, 0), (0x31, 0), (0x39, 0xFF)];
    let mut ops: Vec<IoOp> = plain
        .into_iter()
        .chain(registers)
        .map(|(i, v)| index(crtc_port, i, v))
        .collect();
    let [control, pll, select] = packed;
    for (register, v) in [
        (START, 0),
        (GENERAL_CONTROL, control),
        (PIXEL_PLL, pll),
        (PLL_SELECT, select),
    ] {
        ops.extend(register_ops(crtc_port, register, v));
    }
    ops
}

/// The writes that make the chip a plain VGA
pub fn vga_mode_ops(crtc_port: u16) -> Vec<IoOp> {
    let registers = [0x19, 0x25, 0x28, 0x2D, 0x41, 0x42].map(|i| (i, 0));
    extension_ops(crtc_port, registers, [0, pll_for(25_175_000), 0])
}

/// The bits of a pitch in bytes above those of the register of the VGA: registers 19h
/// and 42h
pub fn pitch_registers(pitch: u32) -> [u8; 2] {
    let offset = pitch / 8;
    [(offset >> 8 << 5) as u8, (offset >> 11 << 6) as u8 & 0x40]
}

/// The writes that turn mode 13h into `mode`
pub fn port_ops(mode: &SvgaMode, timing: &Timing) -> Vec<IoOp> {
    let mut ops = vec![
        IoOp::Out8(0x3C2, 0x2F | timing.polarity),
        index(0x3D4, 0x11, 0),
    ];
    let offset = (mode.pitch() / 8) as u16;
    for (i, v) in crtc(mode, timing, 8, offset).into_iter().enumerate() {
        ops.push(index(0x3D4, i as u8, v));
    }
    // Characters and lines, as their registers count them
    let bits = |values: &[u16], from: u16, step: usize| {
        let bit = |(i, v): (usize, &u16)| (v >> from & 1) << (i * step);
        values.iter().enumerate().map(bit).sum::<u16>() as u8
    };
    let horizontal = [timing.horizontal[0] / 8 - 5, mode.width / 8 - 1];
    let [total, retrace, _] = timing.vertical;
    let vertical = [total - 2, mode.height - 1, retrace, mode.height];
    let [offset_8, offset_11] = pitch_registers(mode.pitch());
    let depth = match mode.bpp {
        8 => 1,
        15 | 16 => 2,
        _ => 3,
    };
    let registers = [
        (0x19, offset_8),
        (0x25, bits(&vertical, 10, 1)),
        (0x28, depth),
        (0x2D, bits(&horizontal, 8, 1)),
        (0x41, bits(&vertical, 11, 2)),
        (0x42, offset_11),
    ];
    // Bit 12 tells 16 bits from 15
    let control = 0x100 | ((mode.bpp == 16) as u32 * 0x1000);
    let pll = pll_for(timing.clock as u64);
    ops.extend(extension_ops(0x3D4, registers, [control, pll, 0x200]));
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

const _: () = assert!(OEM_STRING as usize + OEM_NAME.len() <= 0xE140);
const _: () = assert!(WINDOW_FUNCTION as usize + WINDOW_CODE.len() <= 0xE180);
const _: () = assert!(MODE_LIST as usize + MODES.len() * 2 + 2 <= 0xE200);

/// Where the tables for drivers are in the ROM of the adapter
const BMP: usize = 0x6400;
const OUTPUTS: usize = 0x6500;

/// Add the tables that drivers look for to the ROM of the adapter, before its
/// checksum: an analog monitor on the first head, with its I2C lines. There are no
/// scripts, since the BIOS has set up the card already.
pub fn write_driver_tables(rom: &mut [u8]) {
    let mut put = |at: usize, bytes: &[u8]| rom[at..at + bytes.len()].copy_from_slice(bytes);
    // Version 5.11h of the structure, which is found by its signature
    let mut bmp = [0; 120];
    bmp[..8].copy_from_slice(b"\xFF\x7FNV\0\x05\x11\0");
    let sum = bmp.iter().fold(0u8, |sum, v| sum.wrapping_add(*v));
    bmp[7] = sum.wrapping_neg();
    // Version of the BIOS: 03.20 for this chip
    bmp[10..14].copy_from_slice(&[0, 0, 0x20, 0x03]);
    // Registers for writing and reading the I2C lines of two connectors
    bmp[58..62].copy_from_slice(&[0x3F, 0x3E, 0x37, 0x36]);
    // Highest and lowest frequency of the oscillators, in kHz
    bmp[67..71].copy_from_slice(&350_000u32.to_le_bytes());
    bmp[71..75].copy_from_slice(&128_000u32.to_le_bytes());
    // The list of scripts, which is empty
    bmp[75..77].copy_from_slice(&(BMP as u16 + 118).to_le_bytes());
    put(BMP, &bmp);
    // The outputs, version 2.0: one entry, and the table of the I2C lines after it
    put(0x36, &(OUTPUTS as u16).to_le_bytes());
    let lines = OUTPUTS + 16;
    put(OUTPUTS, &[0x20, 0]);
    put(OUTPUTS + 2, &(lines as u16).to_le_bytes());
    put(OUTPUTS + 4, &0x4EDC_BDCBu32.to_le_bytes());
    // Type 0 (analog), I2C lines 0, head 0, output 0; at most 350 MHz
    put(OUTPUTS + 8, &(1u32 << 8 | 1 << 24).to_le_bytes());
    put(OUTPUTS + 12, &35_000u32.to_le_bytes());
    put(lines, &[0x3F, 0x3E, 0, 0, 0x37, 0x36, 0, 0]);
}
