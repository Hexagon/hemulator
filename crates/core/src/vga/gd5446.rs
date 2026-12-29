//! Cirrus Logic CL-GD5446: a VGA with more memory, true color and a blitter
//!
//! The chip is the VGA of this module with extension registers at the unused
//! indexes of the sequencer, the graphics controller and the CRT controller.
//!
//! - 4 MB of display memory, reached through banks of the window at A0000h or
//!   in one piece ([`Vga::linear_read`], [`Vga::linear_write`]) with apertures
//!   that swap bytes
//! - Packed pixels of 8, 15, 16, 24 and 32 bits, with the timing of the
//!   programmed clock
//! - Extended write modes 4 and 5 with addressing by 8 or 16 bytes
//! - BitBLT engine: copies in both directions, from the screen or from the CPU,
//!   color expansion, 8x8 patterns, solid fill, transparency, 16 raster
//!   operations, autostart, memory-mapped registers. It takes no time.
//! - Hardware cursor of 32x32 or 64x64 pixels
//!
//! Not implemented: the video window and capture (V-Port), and the DDC lines,
//! which read as if no monitor answers.
//!
//! Reference: Cirrus Logic, CL-GD5446 Technical Reference Manual, second
//! edition, November 1996. "Section" in comments refers to it.

use super::Vga;
use serde::{Deserialize, Serialize};
use std::cell::Cell;

/// Bytes of display memory
pub const MEMORY_SIZE: usize = 4 << 20;

/// Size of the linear address range: four apertures of 4 MB
pub const LINEAR_SIZE: u32 = 16 << 20;

/// Bytes at the top of the memory that memory-mapped registers can cover
const MAPPED_REGISTERS: usize = 0x100;

/// CR27: device 2Eh in the upper six bits
const CHIP_ID: u8 = 0x2E << 2;

const REFERENCE_CLOCK: u64 = 14_318_180;

// Extension registers of the sequencer
const SR_KEY: usize = 0x06;
const SR_MODE: usize = 0x07;
const SR_DDC: usize = 0x08;
const SR_CLOCK: usize = 0x0B;
const SR_DRAM: usize = 0x0F;
const SR_CURSOR_X: usize = 0x10;
const SR_CURSOR_Y: usize = 0x11;
const SR_CURSOR: usize = 0x12;
const SR_CURSOR_PATTERN: usize = 0x13;
const SR_CONTROL: usize = 0x17;
const SR_CLOCK_DENOMINATOR: usize = 0x1B;

// Of the graphics controller
const GR_OFFSET: usize = 0x09;
const GR_EXTENSIONS: usize = 0x0B;
/// Bit of GRB for the extended write modes
const EXTENDED_WRITES: u8 = 0x04;
const GR_WIDTH: usize = 0x20;
const GR_HEIGHT: usize = 0x22;
const GR_DESTINATION_PITCH: usize = 0x24;
const GR_SOURCE_PITCH: usize = 0x26;
const GR_DESTINATION: usize = 0x28;
const GR_SOURCE: usize = 0x2C;
const GR_CLIP: usize = 0x2F;
const GR_BLT_MODE: usize = 0x30;
const GR_BLT_START: usize = 0x31;
const GR_ROP: usize = 0x32;
const GR_BLT_EXTENSIONS: usize = 0x33;
const GR_KEY_COLOR: usize = 0x34;

// Of the CRT controller
const CR_CONTROL: usize = 0x1A;
const CR_EXTENDED: usize = 0x1B;
const CR_OVERLAY: usize = 0x1D;

// GR30
const EXPAND: u8 = 0x80;
const PATTERN: u8 = 0x40;
const TRANSPARENT: u8 = 0x08;
const FROM_CPU: u8 = 0x04;
const BACKWARD: u8 = 0x01;

// GR31
const AUTOSTART: u8 = 0x80;
const PAUSE: u8 = 0x20;
const RESET: u8 = 0x04;
const START: u8 = 0x02;
const BUSY: u8 = 0x01;

// GR33
const SOLID: u8 = 0x04;
const INVERT: u8 = 0x02;
const DWORDS: u8 = 0x01;

/// Registers that the VGA does not have
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Registers {
    /// By index; those of the VGA are not used
    seq: Vec<u8>,
    gc: Vec<u8>,
    crtc: Vec<u8>,
    cursor: [u16; 2],
    /// The register behind the pixel mask of the DAC: color format
    hidden_dac: u8,
    /// Reads of the pixel mask since another access to the DAC
    mask_reads: Cell<u8>,
    /// Extra entries of the DAC, by index 0-15: cursor background and
    /// foreground (0 and 15) and the border (2)
    extra_colors: [[u8; 3]; 16],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Gd5446 {
    pub(super) regs: Registers,
    /// A blit that waits for data from the CPU
    transfer: Option<Transfer>,
    /// Line of the pattern where the next pattern blit continues (section
    /// 9.4.11.2)
    pattern_line: usize,
}

/// Where a blit from the CPU is
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Transfer {
    blit: Blit,
    line: usize,
    /// Bytes for a line
    needed: usize,
    received: Vec<u8>,
}

/// The parameters of a blit
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Blit {
    width: usize,
    height: usize,
    destination: usize,
    source: usize,
    destination_pitch: usize,
    source_pitch: usize,
    mode: u8,
    extensions: u8,
    clip: u8,
    rop: Rop,
    foreground: [u8; 4],
    background: [u8; 4],
    key: [u8; 2],
}

/// Raster operation: the result for source and destination bits 11, 10, 01
/// and 00, from bit 3 down
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Rop(u8);

impl Rop {
    const COPY: Rop = Rop(0b1100);

    /// From GR32 (table 9-11)
    fn from_register(v: u8) -> Self {
        Rop(match v {
            0x00 => 0b0000,
            0x90 => 0b0001,
            0x50 => 0b0010,
            0xD0 => 0b0011,
            0x09 => 0b0100,
            0x0B => 0b0101,
            0x59 => 0b0110,
            0xDA => 0b0111,
            0x05 => 0b1000,
            0x95 => 0b1001,
            0x06 => 0b1010,
            0xD6 => 0b1011,
            0xAD => 0b1101,
            0x6D => 0b1110,
            0x0E => 0b1111,
            _ => return Self::COPY,
        })
    }

    #[inline]
    fn apply(self, s: u8, d: u8) -> u8 {
        let part = |bit: u8, v: u8| if self.0 >> bit & 1 != 0 { v } else { 0 };
        part(3, s & d) | part(2, s & !d) | part(1, !s & d) | part(0, !s & !d)
    }
}

impl Blit {
    /// Bytes per pixel for color expansion, patterns and transparency
    fn pixel_size(&self) -> usize {
        (self.mode >> 4 & 3) as usize + 1
    }

    fn pixels(&self) -> usize {
        self.width.div_ceil(self.pixel_size())
    }

    /// Bytes from the CPU for each line
    fn line_from_cpu(&self) -> usize {
        if self.mode & EXPAND == 0 {
            return self.width.next_multiple_of(4);
        }
        let bytes = self.pixels().div_ceil(8);
        if self.extensions & DWORDS != 0 {
            bytes.next_multiple_of(4)
        } else {
            bytes
        }
    }

    /// Bytes at the left that are not written
    fn clipped(&self) -> usize {
        let skipped = (self.clip >> 5 & 3) as usize;
        if self.mode & FROM_CPU != 0 && skipped != 0 {
            return if self.mode & EXPAND == 0 {
                skipped
            } else {
                (skipped * 8 + (self.clip & 7) as usize) * self.pixel_size()
            };
        }
        if self.mode & (EXPAND | PATTERN) == 0 {
            0
        } else if self.pixel_size() == 3 {
            (self.clip & 0x1F) as usize
        } else {
            (self.clip & 7) as usize * self.pixel_size()
        }
    }
}

/// What to write in a line
enum Source<'a> {
    Bytes(&'a [u8]),
    /// Pixels that repeat after eight
    Pattern(&'a [u8]),
    /// A bit for each pixel; repeated after eight pixels if it is one byte
    Bits(&'a [u8], bool),
    Solid,
}

impl Default for Gd5446 {
    fn default() -> Self {
        let mut seq = vec![0; 0x20];
        // Clocks of 25.180, 28.325, 41.165 and 36.082 MHz
        seq[SR_CLOCK..][..4].copy_from_slice(&[0x66, 0x5B, 0x45, 0x7E]);
        seq[SR_CLOCK_DENOMINATOR..][..4].copy_from_slice(&[0x3B, 0x2F, 0x30, 0x33]);
        // Two banks of 2 MB with a bus of 64 bits
        seq[SR_DRAM] = 0x98;
        seq[0x1F] = 0x1C;
        Self {
            regs: Registers {
                seq,
                gc: vec![0; 0x40],
                crtc: vec![0; 0x60],
                cursor: [0; 2],
                hidden_dac: 0,
                mask_reads: Cell::new(0),
                extra_colors: [[0; 3]; 16],
            },
            transfer: None,
            pattern_line: 0,
        }
    }
}

impl Vga {
    /// Read a register that the VGA does not have
    pub(super) fn extended_read(&self, port: u16) -> Option<u8> {
        let regs = &self.gd.as_ref()?.regs;
        if port != 0x3C6 && (0x3C6..=0x3C9).contains(&port) {
            regs.mask_reads.set(0);
        }
        let base = self.io_base();
        let seq = (self.seq_index & 0x1F) as usize;
        let gc = self.gc_index as usize;
        let crtc = self.crtc_index as usize;
        Some(match port {
            0x3C4 => match seq {
                SR_CURSOR_X | SR_CURSOR_Y => {
                    (regs.cursor[seq - SR_CURSOR_X] as u8 & 7) << 5 | seq as u8
                }
                _ => self.seq_index,
            },
            0x3C5 => match seq {
                2 if regs.gc[GR_EXTENSIONS] & EXTENDED_WRITES == 0 => self.seq[2] & 0x0F,
                0..=4 => return None,
                SR_KEY if regs.seq[SR_KEY] & 0x17 == 0x12 => 0x12,
                SR_KEY => 0x0F,
                // Nothing pulls the DDC lines down but the chip itself
                SR_DDC => {
                    let v = regs.seq[SR_DDC];
                    v & 0x7B | (v & 2) << 6 | (v & 1) << 2
                }
                SR_CURSOR_X | SR_CURSOR_Y => (regs.cursor[seq - SR_CURSOR_X] >> 3) as u8,
                _ => regs.seq[seq],
            },
            0x3C6 => {
                let reads = regs.mask_reads.get();
                if reads < 4 {
                    regs.mask_reads.set(reads + 1);
                    return None;
                }
                regs.mask_reads.set(0);
                regs.hidden_dac
            }
            0x3C9 if regs.seq[SR_CURSOR] & 2 != 0 => {
                let step = self.dac_read_step.get();
                let index = self.dac_read_index.get();
                if step == 2 {
                    self.dac_read_index.set(index.wrapping_add(1));
                }
                self.dac_read_step.set((step + 1) % 3);
                regs.extra_colors[index as usize & 15][step as usize]
            }
            0x3CF => match gc {
                0..=8 => return None,
                GR_BLT_START => self.blit_status(),
                // The line that is shown
                0x16 | 0x17 => {
                    let line = (self.frame_ns / self.line_ns().0) as u16;
                    line.to_le_bytes()[gc - 0x16]
                }
                _ => regs.gc.get(gc).copied().unwrap_or(0xFF),
            },
            p if p == base + 5 => match crtc {
                0..=0x18 => return None,
                0x22 => self.latch.get()[(self.gc[4] & 3) as usize],
                0x24 => (self.attr_flip_flop.get() as u8) << 7,
                0x26 => self.attr_index,
                0x27 => CHIP_ID,
                _ => regs.crtc.get(crtc).copied().unwrap_or(0xFF),
            },
            _ => return None,
        })
    }

    /// Write a register that the VGA does not have; whether it was one
    pub(super) fn extended_write(&mut self, port: u16, v: u8) -> bool {
        let base = self.io_base();
        let Some(gd) = self.gd.as_deref_mut() else {
            return false;
        };
        let regs = &mut gd.regs;
        if (0x3C6..=0x3C9).contains(&port) {
            let reads = regs.mask_reads.replace(0);
            if port == 0x3C6 && reads == 4 {
                regs.hidden_dac = v;
                return true;
            }
        }
        match port {
            0x3C4 => self.seq_index = v,
            0x3C5 => match (self.seq_index & 0x1F) as usize {
                // Bits 4-7 are only there for the extended writes. Drivers
                // depend on them staying as they are at other times.
                2 if regs.gc[GR_EXTENSIONS] & EXTENDED_WRITES == 0 => {
                    self.seq[2] = self.seq[2] & 0xF0 | v & 0x0F;
                }
                0..=4 => return false,
                i @ (SR_CURSOR_X | SR_CURSOR_Y) => {
                    regs.cursor[i - SR_CURSOR_X] = (v as u16) << 3 | (self.seq_index >> 5) as u16;
                }
                i => regs.seq[i] = v,
            },
            0x3C9 if regs.seq[SR_CURSOR] & 2 != 0 => {
                let color = &mut regs.extra_colors[self.dac_write_index as usize & 15];
                color[self.dac_write_step as usize] = v & 0x3F;
                self.dac_write_step = (self.dac_write_step + 1) % 3;
                if self.dac_write_step == 0 {
                    self.dac_write_index = self.dac_write_index.wrapping_add(1);
                }
            }
            0x3CE => self.gc_index = v & 0x3F,
            0x3CF => match self.gc_index {
                0..=8 => return false,
                i => self.write_blit_register(i as usize, v),
            },
            p if p == base + 4 => self.crtc_index = v & 0x7F,
            p if p == base + 5 => match self.crtc_index as usize {
                0..=0x18 => return false,
                0x22 | 0x24 | 0x26 | 0x27 => {}
                i => {
                    if let Some(register) = regs.crtc.get_mut(i) {
                        *register = v;
                    }
                }
            },
            _ => return false,
        }
        true
    }

    // ------------------------------------------------------------------
    // Memory
    // ------------------------------------------------------------------

    /// Packed pixels instead of the modes of the VGA (SR7 bit 0)
    pub(super) fn is_packed(&self) -> bool {
        self.gd
            .as_ref()
            .is_some_and(|gd| gd.regs.seq[SR_MODE] & 1 != 0)
    }

    /// Address in the memory for an offset in the window, from the bank
    /// registers (section 8.19)
    pub(super) fn banked(&self, offset: u32) -> usize {
        let Some(gd) = &self.gd else {
            return offset as usize;
        };
        let extensions = gd.regs.gc[GR_EXTENSIONS];
        let (register, offset) = if extensions & 1 != 0 {
            (GR_OFFSET + (offset >> 15 & 1) as usize, offset & 0x7FFF)
        } else {
            (GR_OFFSET, offset)
        };
        let shift = if extensions & 0x20 != 0 { 14 } else { 12 };
        ((gd.regs.gc[register] as usize) << shift) + offset as usize
    }

    /// Bytes of a plane that the CPU and the picture reach
    pub(super) fn plane_mask(&self) -> usize {
        match &self.gd {
            Some(gd) if gd.regs.crtc[CR_EXTENDED] & 2 != 0 => self.memory.len() / 4 - 1,
            _ => super::PLANE_SIZE - 1,
        }
    }

    /// Whether the CPU sees memory as consecutive bytes
    fn is_consecutive(&self) -> bool {
        self.is_packed() && self.seq[4] & 0x08 != 0
    }

    /// Whether a CPU write somewhere in `address` to `address + last` goes
    /// to [`Self::packed_write`] and not to the planes
    pub(super) fn packed_takes(&self, address: u32, last: u32) -> bool {
        self.gd.is_some()
            && (self.mapped_register(address).is_some()
                || self.mapped_register(address + last).is_some()
                || (address < 0xB8000 && address + last >= 0xB8100)
                || self.takes_blit_data()
                || self.is_consecutive())
    }

    /// CPU read of packed pixels or memory-mapped registers
    pub(super) fn packed_read(&self, address: u32) -> Option<u8> {
        if let Some(register) = self.mapped_register(address) {
            return Some(self.read_mapped(register));
        }
        if !self.is_consecutive() {
            return None;
        }
        let offset = self.window_offset(address)?;
        Some(self.read_consecutive(self.banked(offset)))
    }

    fn read_consecutive(&self, address: usize) -> u8 {
        let address = self.by_8(address);
        self.memory[address & (self.memory.len() - 1)]
    }

    /// Addresses that count blocks of 8 or 16 bytes
    fn by_8(&self, address: usize) -> usize {
        let extensions = self.gd.as_ref().map_or(0, |gd| gd.regs.gc[GR_EXTENSIONS]);
        match extensions {
            e if e & 0x14 == 0x14 => address << 4,
            e if e & 0x02 != 0 => address << 3,
            _ => address,
        }
    }

    /// CPU write in the range A0000h-BFFFFh; whether it was handled here
    pub(super) fn packed_write(&mut self, address: u32, v: u8) -> bool {
        if self.gd.is_none() {
            return false;
        }
        if let Some(register) = self.mapped_register(address) {
            self.write_mapped(register, v);
            return true;
        }
        let Some(offset) = self.window_offset(address) else {
            return false;
        };
        if self.takes_blit_data() {
            self.blit_data(v);
        } else if self.is_consecutive() {
            self.write_consecutive(self.banked(offset), v);
        } else {
            return false;
        }
        true
    }

    fn write_consecutive(&mut self, address: usize, v: u8) {
        let gd = self.gd.as_deref().expect("only the GD5446 comes here");
        let extensions = gd.regs.gc[GR_EXTENSIONS];
        let address = self.by_8(address);
        let mask = self.memory.len() - 1;
        let mode = self.gc[5] & 7;
        if extensions & EXTENDED_WRITES == 0 || mode < 4 {
            if extensions & EXTENDED_WRITES == 0 || self.seq[2] >> (7 - (address & 7)) & 1 != 0 {
                self.memory[address & mask] = v;
            }
            return;
        }
        // Write modes 4 and 5: a bit for each pixel. Only mode 5 writes the
        // background.
        let foreground = [self.gc[1], gd.regs.gc[0x11]];
        let background = [self.gc[0], gd.regs.gc[0x10]];
        let size = if extensions & 0x10 != 0 { 2 } else { 1 };
        for pixel in 0..8 {
            let bit = 0x80 >> pixel;
            let color = match v & bit != 0 {
                true => foreground,
                false if mode == 5 => background,
                false => continue,
            };
            if self.seq[2] & bit == 0 {
                continue;
            }
            for (i, byte) in color[..size].iter().enumerate() {
                self.memory[(address + pixel * size + i) & mask] = *byte;
            }
        }
    }

    /// CPU read in the linear address range
    pub fn linear_read(&self, offset: u32) -> u8 {
        let address = Self::swapped(offset);
        if address >= self.memory.len() {
            return 0xFF;
        }
        if let Some(register) = self.linear_register(address) {
            return self.read_mapped(register);
        }
        self.read_consecutive(address)
    }

    /// CPU write in the linear address range
    pub fn linear_write(&mut self, offset: u32, v: u8) {
        let address = Self::swapped(offset);
        if address >= self.memory.len() {
            return;
        }
        if let Some(register) = self.linear_register(address) {
            self.write_mapped(register, v);
        } else if self.takes_blit_data() {
            self.blit_data(v);
        } else {
            self.write_consecutive(address, v);
        }
    }

    /// The part of the memory that linear addresses reach without any
    /// side effect, if there is one now
    pub fn plain_linear_memory(&mut self) -> Option<&mut [u8]> {
        let gd = self.gd.as_ref()?;
        let extensions = gd.regs.gc[GR_EXTENSIONS];
        if extensions & 0x06 != 0 || self.takes_blit_data() {
            return None;
        }
        let end = self.memory.len() - MAPPED_REGISTERS;
        Some(&mut self.memory[..end])
    }

    /// The second and third aperture swap the bytes of words and dwords
    fn swapped(offset: u32) -> usize {
        let address = match offset >> 22 & 3 {
            1 => offset ^ 1,
            2 => offset ^ 3,
            _ => offset,
        };
        address as usize & 0x3F_FFFF
    }

    // ------------------------------------------------------------------
    // Memory-mapped registers (section 9.4.3.4)
    // ------------------------------------------------------------------

    fn mapped_register(&self, address: u32) -> Option<usize> {
        let control = self.gd.as_ref()?.regs.seq[SR_CONTROL];
        // Also if the window is somewhere else
        (control & 0x44 == 0x04 && (0xB8000..0xB8100).contains(&address))
            .then_some(address as usize & 0xFF)
    }

    fn linear_register(&self, address: usize) -> Option<usize> {
        let control = self.gd.as_ref()?.regs.seq[SR_CONTROL];
        let start = self.memory.len() - MAPPED_REGISTERS;
        (control & 0x44 == 0x44 && address >= start).then(|| address - start)
    }

    /// The graphics controller register at an offset
    fn mapped_index(offset: usize) -> Option<usize> {
        Some(match offset {
            0x00 => 0x00,
            0x01..=0x03 => 0x10 + 2 * (offset - 1),
            0x04 => 0x01,
            0x05..=0x07 => 0x11 + 2 * (offset - 5),
            0x08..=0x18 => offset + 0x18,
            0x1A..=0x1D => offset + 0x18,
            0x20 | 0x21 => offset + 0x18,
            0x40 => GR_BLT_START,
            _ => return None,
        })
    }

    fn read_mapped(&self, offset: usize) -> u8 {
        let gd = self.gd.as_deref();
        match (Self::mapped_index(offset), gd) {
            (Some(i @ 0..=8), _) => self.gc[i],
            (Some(GR_BLT_START), _) => self.blit_status(),
            (Some(i), Some(gd)) => gd.regs.gc[i],
            _ => 0xFF,
        }
    }

    fn write_mapped(&mut self, offset: usize, v: u8) {
        match Self::mapped_index(offset) {
            Some(i @ 0..=8) => self.gc[i] = v,
            Some(i) => self.write_blit_register(i, v),
            None => {}
        }
    }

    // ------------------------------------------------------------------
    // Blitter (chapter 5, section 9.4)
    // ------------------------------------------------------------------

    fn blit_status(&self) -> u8 {
        let Some(gd) = &self.gd else {
            return 0xFF;
        };
        let v = gd.regs.gc[GR_BLT_START] & (AUTOSTART | PAUSE | 0x40);
        if gd.transfer.is_some() {
            v | START | BUSY
        } else {
            v
        }
    }

    /// Write a graphics controller register from index 9
    fn write_blit_register(&mut self, index: usize, v: u8) {
        let Some(gd) = self.gd.as_deref_mut() else {
            return;
        };
        gd.regs.gc[index] = v;
        match index {
            GR_SOURCE => gd.pattern_line = v as usize & 7,
            0x2A if gd.regs.gc[GR_BLT_START] & AUTOSTART != 0 => self.start_blit(),
            GR_BLT_START => {
                if v & RESET != 0 {
                    gd.transfer = None;
                } else if v & START != 0 && gd.transfer.is_none() {
                    self.start_blit();
                }
            }
            _ => {}
        }
    }

    fn start_blit(&mut self) {
        let (vga_foreground, vga_background) = (self.gc[1], self.gc[0]);
        let size = self.memory.len() - 1;
        let Some(gd) = self.gd.as_deref_mut() else {
            return;
        };
        let gc = &gd.regs.gc;
        let word = |i: usize| u16::from_le_bytes([gc[i], gc[i + 1]]) as usize;
        let address = |i: usize| (word(i) | (gc[i + 2] as usize & 0x3F) << 16) & size;
        let blit = Blit {
            width: (word(GR_WIDTH) & 0x1FFF) + 1,
            height: (word(GR_HEIGHT) & 0x7FF) + 1,
            destination: address(GR_DESTINATION),
            source: address(GR_SOURCE),
            destination_pitch: word(GR_DESTINATION_PITCH) & 0x1FFF,
            source_pitch: word(GR_SOURCE_PITCH) & 0x1FFF,
            mode: gc[GR_BLT_MODE],
            extensions: gc[GR_BLT_EXTENSIONS],
            clip: gc[GR_CLIP],
            rop: Rop::from_register(gc[GR_ROP]),
            foreground: [vga_foreground, gc[0x11], gc[0x13], gc[0x15]],
            background: [vga_background, gc[0x10], gc[0x12], gc[0x14]],
            key: [gc[GR_KEY_COLOR], gc[GR_KEY_COLOR + 1]],
        };
        if blit.mode & FROM_CPU != 0 {
            gd.transfer = Some(Transfer {
                blit,
                line: 0,
                needed: blit.line_from_cpu(),
                received: Vec::new(),
            });
            return;
        }
        let pattern_line = gd.pattern_line;
        if blit.mode & PATTERN != 0 {
            gd.pattern_line = (pattern_line + blit.height) & 7;
            self.fill(&blit, pattern_line);
        } else if blit.mode & EXPAND != 0 {
            self.expand(&blit);
        } else {
            self.copy(&blit);
        }
    }

    /// Bytes of the memory from `address`, which wraps
    fn fetch(&self, address: usize, length: usize) -> Vec<u8> {
        let mask = self.memory.len() - 1;
        let address = address & mask;
        match self.memory.get(address..address + length) {
            Some(bytes) => bytes.to_vec(),
            None => (0..length)
                .map(|i| self.memory[(address + i) & mask])
                .collect(),
        }
    }

    fn copy(&mut self, blit: &Blit) {
        let backward = blit.mode & BACKWARD != 0;
        for line in 0..blit.height {
            let (destination, source) = if backward {
                // The addresses are those of the last bytes
                let back = |start: usize, pitch: usize| {
                    start.wrapping_sub(line * pitch + blit.width - 1) & (self.memory.len() - 1)
                };
                (
                    back(blit.destination, blit.destination_pitch),
                    back(blit.source, blit.source_pitch),
                )
            } else {
                (
                    blit.destination + line * blit.destination_pitch,
                    blit.source + line * blit.source_pitch,
                )
            };
            let end = source.max(destination) + blit.width;
            if blit.rop == Rop::COPY && blit.mode & TRANSPARENT == 0 && end <= self.memory.len() {
                self.memory
                    .copy_within(source..source + blit.width, destination);
                continue;
            }
            let bytes = self.fetch(source, blit.width);
            self.write_line(blit, destination, Source::Bytes(&bytes));
        }
    }

    /// Bits in the memory become pixels
    fn expand(&mut self, blit: &Blit) {
        // The lines follow each other without gaps
        let bytes = blit.pixels().div_ceil(8);
        for line in 0..blit.height {
            let bits = self.fetch(blit.source + line * bytes, bytes);
            let destination = blit.destination + line * blit.destination_pitch;
            self.write_line(blit, destination, Source::Bits(&bits, false));
        }
    }

    /// Repeat a pattern of 8x8 pixels, or one color
    fn fill(&mut self, blit: &Blit, first_line: usize) {
        let start = blit.source & !7;
        let expand = blit.mode & EXPAND != 0;
        let solid = expand && blit.extensions & SOLID != 0;
        let pitch = if expand {
            1
        } else {
            [8, 16, 32, 32][blit.pixel_size() - 1]
        };
        let pattern = self.fetch(start, 8 * pitch);
        for line in 0..blit.height {
            let bytes = &pattern[((first_line + line) & 7) * pitch..][..pitch];
            let destination = blit.destination + line * blit.destination_pitch;
            let source = if solid {
                Source::Solid
            } else if expand {
                Source::Bits(bytes, true)
            } else {
                Source::Pattern(bytes)
            };
            self.write_line(blit, destination, source);
        }
    }

    /// Whether writes to the memory are data for the blitter
    fn takes_blit_data(&self) -> bool {
        self.gd
            .as_ref()
            .is_some_and(|gd| gd.transfer.is_some() && gd.regs.gc[GR_BLT_START] & PAUSE == 0)
    }

    /// A byte from the CPU for the blit
    fn blit_data(&mut self, v: u8) {
        let Some(transfer) = self.gd.as_deref_mut().and_then(|gd| gd.transfer.as_mut()) else {
            return;
        };
        transfer.received.push(v);
        if transfer.received.len() < transfer.needed {
            return;
        }
        let blit = transfer.blit;
        let bytes = std::mem::take(&mut transfer.received);
        let line = transfer.line;
        transfer.line += 1;
        if transfer.line == blit.height {
            if let Some(gd) = self.gd.as_deref_mut() {
                gd.transfer = None;
            }
        }
        let source = if blit.mode & EXPAND != 0 {
            Source::Bits(&bytes, false)
        } else {
            Source::Bytes(&bytes)
        };
        self.write_line(
            &blit,
            blit.destination + line * blit.destination_pitch,
            source,
        );
    }

    /// Combine a line of the source with the destination
    fn write_line(&mut self, blit: &Blit, destination: usize, source: Source) {
        let mask = self.memory.len() - 1;
        let size = blit.pixel_size();
        let transparent = blit.mode & TRANSPARENT != 0;
        let invert = blit.extensions & INVERT != 0;
        let clip_background = blit.extensions & 0x08 != 0 && blit.mode & EXPAND != 0;
        let clipped = blit.clipped();
        let first = if clip_background { 0 } else { clipped };
        for x in first..blit.width {
            let (pixel, part) = (x / size, x % size);
            let s = match source {
                Source::Solid => blit.foreground[part],
                Source::Bytes(bytes) | Source::Pattern(bytes) => {
                    let at = |x: usize| match source {
                        Source::Pattern(_) => bytes[pixel % 8 * size + (x - pixel * size)],
                        _ => bytes.get(x).copied().unwrap_or(0),
                    };
                    if transparent {
                        let start = pixel * size;
                        let same = if size == 1 {
                            at(x) == blit.key[0]
                        } else {
                            [at(start), at(start + 1)] == blit.key
                        };
                        if same {
                            continue;
                        }
                    }
                    at(x)
                }
                Source::Bits(bits, repeat) => {
                    let byte = if repeat { 0 } else { pixel / 8 };
                    let set = bits[byte] << (pixel % 8) & 0x80 != 0;
                    if set != invert {
                        blit.foreground[part]
                    } else if transparent || x < clipped {
                        continue;
                    } else {
                        blit.background[part]
                    }
                }
            };
            let d = &mut self.memory[(destination + x) & mask];
            *d = blit.rop.apply(s, *d);
        }
    }

    // ------------------------------------------------------------------
    // Picture
    // ------------------------------------------------------------------

    /// Size of the picture in a mode with packed pixels
    pub(super) fn packed_resolution(&self) -> Option<(usize, usize)> {
        if !self.is_packed() {
            return None;
        }
        let regs = &self.gd.as_ref()?.regs;
        // The CRT controller runs at half the speed for clocks above 85 MHz
        let doubled = regs.hidden_dac & 0xCF == 0x4A || regs.hidden_dac & 0xCF == 0xCA;
        let mut lines = self.vertical_display() as usize;
        if self.double_scan() {
            lines /= 2;
        }
        lines /= (self.crtc[9] as usize & 0x1F) + 1;
        Some((
            (self.crtc[1] as usize + 1) * if doubled { 16 } else { 8 },
            lines.max(1) * self.rows_per_line(),
        ))
    }

    /// Rows of the picture that a scan line stands for: two if it is
    /// interlaced
    pub(super) fn rows_per_line(&self) -> usize {
        match &self.gd {
            Some(gd) if self.is_packed() => 1 + (gd.regs.crtc[CR_CONTROL] as usize & 1),
            _ => 1 + self.nv_interlaced() as usize,
        }
    }

    /// Bits 16 to 19 of the start address
    pub(super) fn extended_start(&self) -> u32 {
        let Some(gd) = &self.gd else {
            return 0;
        };
        let extended = gd.regs.crtc[CR_EXTENDED] as u32;
        (extended & 1) << 16
            | (extended & 0x0C) << 15
            | (gd.regs.crtc[CR_OVERLAY] as u32 & 0x80) << 12
    }

    /// Bit 8 of the offset register
    pub(super) fn extended_offset(&self) -> u32 {
        self.gd
            .as_ref()
            .map_or(0, |gd| (gd.regs.crtc[CR_EXTENDED] as u32 & 0x10) << 4)
    }

    /// Duration of a line and of the shown part of it in ns
    pub(super) fn packed_line_ns(&self) -> Option<(u64, u64)> {
        if !self.is_packed() {
            return None;
        }
        let regs = &self.gd.as_ref()?.regs;
        let clock = (self.misc >> 2 & 3) as usize;
        let numerator = (regs.seq[SR_CLOCK + clock] & 0x7F) as u64;
        let denominator = regs.seq[SR_CLOCK_DENOMINATOR + clock];
        let divisor = ((denominator >> 1) as u64) << (denominator & 1);
        let hz = (REFERENCE_CLOCK * numerator / divisor.max(1)).clamp(5_000_000, 230_000_000);
        let ns = |characters: u64| characters * 8 * 1_000_000_000 / hz;
        Some((
            ns(self.crtc[0] as u64 + 5).max(1),
            ns(self.crtc[1] as u64 + 1),
        ))
    }

    /// Draw a row of packed pixels; false in the modes of the VGA
    pub(super) fn draw_packed(&self, y: usize, start: (u32, u8), out: &mut [u32]) -> bool {
        if !self.is_packed() {
            return false;
        }
        let Some(gd) = &self.gd else {
            return false;
        };
        let pitch = self.line_offset() as usize * 8;
        let split = self.line_compare() as usize;
        let address = if y > split {
            (y - split - 1) * pitch
        } else {
            let pan = (self.crtc[8] >> 5 & 3) + (self.attr[0x13] >> 1 & 3);
            start.0 as usize * 4 + pan as usize + y * pitch
        };
        let hidden = gd.regs.hidden_dac;
        let size = match (gd.regs.seq[SR_MODE] >> 1 & 7, hidden & 0xCF) {
            (0, _) | (_, 0x4A | 0xCA) => 1,
            (1 | 3, _) => 2,
            (2, _) => 3,
            _ => 4,
        };
        let bytes = self.fetch(address, out.len() * size);
        let pixels = bytes.chunks_exact(size);
        match size {
            1 => {
                let colors: [u32; 256] =
                    std::array::from_fn(|i| self.dac_color(i as u8 & self.dac_mask));
                for (out, pixel) in out.iter_mut().zip(bytes) {
                    *out = colors[pixel as usize];
                }
            }
            2 => {
                let wide_green = hidden & 0xCF == 0xC1;
                // Bit 15 can choose between the palette and a color
                let mixed = hidden & 0x10 != 0 && !wide_green;
                for (out, pixel) in out.iter_mut().zip(pixels) {
                    let v = u16::from_le_bytes([pixel[0], pixel[1]]);
                    *out = if mixed && v & 0x8000 != 0 {
                        self.dac_color(v as u8)
                    } else {
                        color_16(v, wide_green)
                    };
                }
            }
            _ => {
                for (out, pixel) in out.iter_mut().zip(pixels) {
                    *out = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], 0xFF]);
                }
            }
        }
        true
    }

    /// Draw the line of the hardware cursor on row `y`
    pub(super) fn draw_cursor(&self, y: usize, out: &mut [u32]) {
        let Some(gd) = &self.gd else {
            return;
        };
        let regs = &gd.regs;
        let control = regs.seq[SR_CURSOR];
        let size = if control & 4 != 0 { 64 } else { 32 };
        let [left, top] = regs.cursor.map(usize::from);
        if control & 1 == 0 || !(top..top + size).contains(&y) {
            return;
        }
        let line = y - top;
        let patterns = self.memory.len() - 0x4000;
        let select = regs.seq[SR_CURSOR_PATTERN] as usize & 0x3F;
        // A line of both planes: first the one that tells color from
        // transparent, and then the other
        let (first, second) = if size == 64 {
            let at = patterns + (select & 0x3C) * 0x100 + line * 16;
            (at, at + 8)
        } else {
            let at = patterns + select * 0x100 + line * 4;
            (at, at + 0x80)
        };
        let colors = [0, 15].map(|i| dac_rgb(regs.extra_colors[i]));
        for x in 0..size {
            let Some(pixel) = out.get_mut(left + x) else {
                break;
            };
            let bit = |plane: usize| self.memory[plane + x / 8] << (x % 8) & 0x80 != 0;
            *pixel = match (bit(second), bit(first)) {
                (false, false) => continue,
                (false, true) => *pixel ^ 0x00FF_FFFF,
                (true, false) => colors[0],
                (true, true) => colors[1],
            };
        }
    }

    pub(super) fn dac_color(&self, index: u8) -> u32 {
        let (r, g, b) = self.dac_entry(index);
        if self.dac_component_mask() == 0xFF {
            return u32::from_be_bytes([0xFF, r, g, b]);
        }
        dac_rgb([r, g, b].map(|c| c & 0x3F))
    }
}

/// The color of a DAC entry of 3x6 bits
fn dac_rgb(rgb: [u8; 3]) -> u32 {
    let [r, g, b] = rgb.map(|c| (c << 2 | c >> 4) as u32);
    0xFF00_0000 | r << 16 | g << 8 | b
}

/// The color of a pixel of 15 bits, or 16 with `wide_green`
pub(super) fn color_16(v: u16, wide_green: bool) -> u32 {
    let five = |v: u16| {
        let v = v as u32 & 0x1F;
        v << 3 | v >> 2
    };
    let (red, green) = if wide_green {
        let green = v as u32 >> 5 & 0x3F;
        (five(v >> 11), green << 2 | green >> 4)
    } else {
        (five(v >> 10), five(v >> 5))
    };
    0xFF00_0000 | red << 16 | green << 8 | five(v)
}

#[cfg(test)]
mod tests;
