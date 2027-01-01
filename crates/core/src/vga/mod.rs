//! IBM VGA (Video Graphics Array) and EGA (Enhanced Graphics Adapter) display controllers
//!
//! A register-level model of the IBM VGA: 256KB of display memory organised
//! as four 64KB bit planes, and the five register groups that decide how the
//! CPU sees that memory and how it is turned into pixels.
//!
//! # Features
//! - Memory: four planes, CPU window selected by the graphics controller
//!   (A0000-BFFFF, A0000-AFFFF, B0000-B7FFF or B8000-BFFFF)
//! - CPU addressing: planar, odd/even (text and CGA modes) and chain-4
//!   (mode 13h)
//! - Write modes 0-3 with data rotate, set/reset, enable set/reset, logical
//!   function (AND/OR/XOR), bit mask and map mask; 32-bit latches
//! - Read modes 0 (read map select) and 1 (color compare / don't care)
//! - Sequencer, graphics controller, CRT controller (with write protect of
//!   registers 0-7), attribute controller (index/data flip-flop, palette
//!   address source) and DAC (read/write index, 3-step RGB, pixel mask)
//! - Miscellaneous output (I/O address select 3Bx/3Dx), feature control,
//!   input status 0 and 1 (display enable and vertical retrace from the CRTC
//!   timing registers)
//! - Rendering driven by the registers alone: alphanumeric modes (8/9 dot
//!   characters, fonts in plane 2 with character map select, blink, cursor,
//!   line-graphics 9th column), 16-color planar graphics, 256-color (8-bit
//!   pixel) modes with chain-4 or unchained (mode X) memory, CGA-compatible
//!   2-bit shift-register interleave, double scan, CGA bank interleave
//!   (CRTC mode control bits 0/1), start address, offset, line compare,
//!   dot clock halving, color plane enable, palette, color select and DAC, pel
//!   panning, byte panning and preset row scan
//! - The picture is drawn row by row as time passes ([`Vga::advance`]), so changes
//!   of palette, panning or mode in the middle of it are seen where they happen; the
//!   start address takes effect at the vertical retrace
//!
//! # EGA
//! The VGA grew out of the EGA, so [`Model::Ega`] is the same chip without what the
//! VGA added: no DAC (the palette registers drive the 64 colors of the monitor, or
//! the 16 of a CGA in the modes with 200 lines), no 256-color memory layout, no write
//! mode 3, most registers cannot be read, and the line timing comes from its clocks of
//! 14.318 and 16.257 MHz.
//!
//! [`Model::Cs8240`] is an EGA with the chips of Chips and Technologies: CRTC register F9h
//! doubles the lines of the modes with 200 lines for monitors with 400.
//!
//! # Super VGA
//! [`Model::Gd5446`] is the VGA of a Cirrus Logic chip, see [`gd5446`], and
//! [`Model::Nv20`] that of an NVIDIA GeForce 3, see [`nv20`].
//!
//! # Not implemented
//! - Underline location (only used by monochrome attributes)
//! - Light pen registers and the vertical retrace interrupt
//!
//! # References
//! - IBM VGA Technical Reference (Personal System/2 Hardware Interface
//!   Technical Reference, "Video Subsystem")
//! - Richard F. Ferraro, "Programmer's Guide to the EGA, VGA and Super VGA
//!   Cards", 3rd ed., chapters on the sequencer, graphics controller and
//!   attribute controller
//! - Chips and Technologies, "82C431/82C432A/82C433/82C434A CS8240: Enhanced Graphics
//!   CHIPSet", revision 4, 1987
//! - FreeVGA project, <http://www.osdever.net/FreeVGA/vga/vga.htm>

pub mod avenger;
pub mod gd5446;
pub mod nv20;

use avenger::Voodoo3;
use gd5446::Gd5446;
use nv20::Nv20;
use serde::{Deserialize, Serialize};
use std::cell::Cell;

/// Size of one bit plane
pub const PLANE_SIZE: usize = 0x10000;

/// Duration of one scan line at the 25.175 MHz dot clock (800 dots), in ns
const VGA_LINE_NS: u64 = 31_778;

/// CRTC register 11h: 0 clears the retrace interrupt and holds it clear
const RETRACE_IRQ_CLEAR: u8 = 0x10;
/// CRTC register 11h: 0 lets the interrupt out
const RETRACE_IRQ_DISABLE: u8 = 0x20;

/// CRTC register of the CS8240 for monitors with 400 lines
const LINES_400_INDEX: u8 = 0xF9;
/// Its bits: every row is shown twice, and the vertical counter runs at half speed
const LINES_400_ROWS: u8 = 0x01;
const LINES_400_VERTICAL: u8 = 0x02;

/// Which adapter the chip is
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Model {
    #[default]
    Vga,
    /// With 256 KB of memory and an Enhanced Color Display
    Ega,
    /// An EGA with the CS8240 chips of Chips and Technologies, as on the Eizo EXEGA-II.
    /// It has a register for monitors with 400 lines.
    Cs8240,
    /// Cirrus Logic CL-GD5446, a Super VGA with 4 MB: see [`gd5446`]
    Gd5446,
    /// NVIDIA GeForce 3 with 64 MB: see [`nv20`]
    Nv20,
    /// 3dfx Voodoo3 with 16 MB: see [`avenger`]
    Avenger,
}

impl Model {
    /// An EGA, or a chip that is compatible with it
    pub fn is_ega(self) -> bool {
        matches!(self, Model::Ega | Model::Cs8240)
    }
}

/// IBM VGA display controller
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct Vga {
    #[serde(default)]
    model: Model,
    /// Display memory: a byte of every plane, then the next byte of every
    /// plane and so on
    #[serde(with = "crate::serde_state::blob")]
    memory: Vec<u8>,
    /// Latches loaded by every CPU read
    latch: Cell<[u8; 4]>,
    /// Miscellaneous output register (3C2 write, 3CC read)
    misc: u8,
    /// Feature control (3BA/3DA write, 3CA read)
    feature: u8,
    /// Video subsystem enable (3C3)
    enable: u8,
    seq_index: u8,
    seq: [u8; 5],
    gc_index: u8,
    gc: [u8; 9],
    crtc_index: u8,
    crtc: [u8; 25],
    /// CRTC register F9h of the CS8240
    #[serde(default)]
    lines_400: u8,
    /// Attribute index including the palette address source bit (0x20)
    attr_index: u8,
    attr: [u8; 21],
    /// false: next 3C0 write is an index, true: it is data
    attr_flip_flop: Cell<bool>,
    /// DAC entries, 3 bytes (6-bit R, G, B) each
    dac: Vec<u8>,
    dac_mask: u8,
    dac_write_index: u8,
    dac_read_index: Cell<u8>,
    /// Component (0-2) of the current DAC write / read
    dac_write_step: u8,
    dac_read_step: Cell<u8>,
    /// Last DAC operation was a read (3C7 state)
    dac_reading: bool,
    /// Pending DAC write components
    dac_pending: [u8; 3],
    /// Time into the current frame (for status bits)
    frame_ns: u64,
    /// The vertical retrace interrupt has happened
    retrace_irq: bool,
    /// Character/cursor blink counter (frames)
    blink_counter: u32,
    /// Start address and preset row scan as they were at the last vertical retrace
    #[serde(default)]
    latched: (u32, u8),
    /// What a GD5446 has in addition
    #[serde(default)]
    gd: Option<Box<Gd5446>>,
    /// What a GeForce 3 has in addition
    #[serde(default)]
    nv: Option<Box<Nv20>>,
    /// What a Voodoo3 has in addition
    #[serde(default)]
    v3: Option<Box<Voodoo3>>,
    /// The picture being drawn, and the last complete one
    drawing: Picture,
    shown: Picture,
}

impl Serialize for Vga {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if !self.nv_is_ahead() {
            return Self::serialize(self, s);
        }
        let mut copy = self.clone();
        copy.nv_bring_back();
        Self::serialize(&copy, s)
    }
}

impl<'de> Deserialize<'de> for Vga {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::deserialize(d)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Picture {
    width: usize,
    height: usize,
    #[serde(with = "crate::serde_state::blob")]
    pixels: Vec<u32>,
}

/// What an output row shows
struct Row {
    /// Address of its first character
    address: u32,
    /// Line in the character
    scan: u32,
    /// Pixels it is moved to the left
    pan: usize,
}

/// Register state of a [`Vga`] without display memory (see
/// [`Vga::registers`]): a firmware emulation can take a snapshot, program
/// the chip and roll back when the same writes must instead be replayed as
/// CPU port I/O
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VgaRegisters {
    misc: u8,
    feature: u8,
    enable: u8,
    seq_index: u8,
    seq: [u8; 5],
    gc_index: u8,
    gc: [u8; 9],
    crtc_index: u8,
    crtc: [u8; 25],
    lines_400: u8,
    attr_index: u8,
    attr: [u8; 21],
    attr_flip_flop: bool,
    dac: Vec<u8>,
    dac_mask: u8,
    dac_write_index: u8,
    dac_read_index: u8,
    dac_write_step: u8,
    dac_read_step: u8,
    dac_reading: bool,
    dac_pending: [u8; 3],
    extended: Option<gd5446::Registers>,
    nv: Option<nv20::Registers>,
    v3: Option<avenger::Registers>,
}

impl Default for Vga {
    fn default() -> Self {
        Self::new()
    }
}

/// How CPU addresses select planes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Addressing {
    Planar,
    OddEven,
    Chain4,
}

impl Vga {
    /// Create a VGA with cleared memory and registers
    pub fn new() -> Self {
        Self::with_model(Model::Vga)
    }

    /// Create an adapter with cleared memory and registers
    pub fn with_model(model: Model) -> Self {
        let size = match model {
            Model::Gd5446 => gd5446::MEMORY_SIZE,
            Model::Nv20 => nv20::MEMORY_SIZE,
            _ => 4 * PLANE_SIZE,
        };
        Self {
            model,
            gd: (model == Model::Gd5446).then(Box::default),
            nv: (model == Model::Nv20).then(Box::default),
            v3: (model == Model::Avenger).then(Box::default),
            memory: vec![0; size],
            latch: Cell::new([0; 4]),
            misc: 0x67,
            feature: 0,
            enable: 1,
            seq_index: 0,
            seq: [0x03, 0, 0x03, 0, 0x02],
            gc_index: 0,
            gc: [0, 0, 0, 0, 0, 0x10, 0x0E, 0x0F, 0xFF],
            crtc_index: 0,
            crtc: [0; 25],
            lines_400: 0,
            attr_index: 0x20,
            attr: [0; 21],
            attr_flip_flop: Cell::new(false),
            dac: vec![0; 768],
            dac_mask: 0xFF,
            dac_write_index: 0,
            dac_read_index: Cell::new(0),
            dac_write_step: 0,
            dac_read_step: Cell::new(0),
            dac_reading: false,
            dac_pending: [0; 3],
            frame_ns: 0,
            retrace_irq: false,
            blink_counter: 0,
            latched: (0, 0),
            drawing: Picture::default(),
            shown: Picture::default(),
        }
    }

    /// Clear memory and registers
    pub fn reset(&mut self) {
        *self = Self::with_model(self.model);
    }

    pub fn model(&self) -> Model {
        self.model
    }

    fn is_ega(&self) -> bool {
        self.model.is_ega()
    }

    /// Scan lines for each step of the vertical counter
    fn lines_per_count(&self) -> u32 {
        if self.lines_400 & LINES_400_VERTICAL != 0 {
            2
        } else {
            1
        }
    }

    // ------------------------------------------------------------------
    // Register access helpers (for a BIOS and for tests)
    // ------------------------------------------------------------------

    /// Snapshot of every register (display memory and timing excluded)
    pub fn registers(&self) -> VgaRegisters {
        VgaRegisters {
            misc: self.misc,
            feature: self.feature,
            enable: self.enable,
            seq_index: self.seq_index,
            seq: self.seq,
            gc_index: self.gc_index,
            gc: self.gc,
            crtc_index: self.crtc_index,
            crtc: self.crtc,
            lines_400: self.lines_400,
            attr_index: self.attr_index,
            attr: self.attr,
            attr_flip_flop: self.attr_flip_flop.get(),
            dac: self.dac.clone(),
            dac_mask: self.dac_mask,
            dac_write_index: self.dac_write_index,
            dac_read_index: self.dac_read_index.get(),
            dac_write_step: self.dac_write_step,
            dac_read_step: self.dac_read_step.get(),
            dac_reading: self.dac_reading,
            dac_pending: self.dac_pending,
            extended: self.gd.as_ref().map(|gd| gd.regs.clone()),
            nv: self.nv.as_ref().map(|nv| nv.regs.clone()),
            v3: self.v3.as_ref().map(|v3| v3.registers()),
        }
    }

    /// Restore a snapshot taken with [`Self::registers`]
    pub fn set_registers(&mut self, r: &VgaRegisters) {
        self.misc = r.misc;
        self.feature = r.feature;
        self.enable = r.enable;
        self.seq_index = r.seq_index;
        self.seq = r.seq;
        self.gc_index = r.gc_index;
        self.gc = r.gc;
        self.crtc_index = r.crtc_index;
        self.lines_400 = r.lines_400;
        self.crtc = r.crtc;
        self.attr_index = r.attr_index;
        self.attr = r.attr;
        self.attr_flip_flop.set(r.attr_flip_flop);
        self.dac.clone_from(&r.dac);
        self.dac_mask = r.dac_mask;
        self.dac_write_index = r.dac_write_index;
        self.dac_read_index.set(r.dac_read_index);
        self.dac_write_step = r.dac_write_step;
        self.dac_read_step.set(r.dac_read_step);
        self.dac_reading = r.dac_reading;
        self.dac_pending = r.dac_pending;
        if let (Some(gd), Some(regs)) = (&mut self.gd, &r.extended) {
            gd.regs.clone_from(regs);
        }
        if let (Some(nv), Some(regs)) = (&mut self.nv, &r.nv) {
            nv.regs.clone_from(regs);
        }
        if let (Some(v3), Some(regs)) = (&mut self.v3, &r.v3) {
            v3.set_registers(regs);
        }
    }

    /// Sequencer register `i`
    pub fn seq(&self, i: usize) -> u8 {
        self.seq.get(i).copied().unwrap_or(0)
    }

    /// Graphics controller register `i`
    pub fn gc(&self, i: usize) -> u8 {
        self.gc.get(i).copied().unwrap_or(0)
    }

    /// CRT controller register `i`
    pub fn crtc(&self, i: usize) -> u8 {
        self.crtc.get(i).copied().unwrap_or(0)
    }

    /// Attribute controller register `i`
    pub fn attr(&self, i: usize) -> u8 {
        self.attr.get(i).copied().unwrap_or(0)
    }

    /// Miscellaneous output register
    pub fn misc(&self) -> u8 {
        self.misc
    }

    /// Load a complete register set (a BIOS mode table). CRTC protection is
    /// ignored and the attribute flip-flop is reset.
    pub fn load_registers(
        &mut self,
        misc: u8,
        seq: &[u8; 5],
        crtc: &[u8; 25],
        attr: &[u8; 21],
        gc: &[u8; 9],
    ) {
        self.lines_400 = 0;
        self.misc = misc;
        self.seq = *seq;
        if self.gd.is_some() {
            // Only programs that use the extended writes change these bits
            self.seq[2] |= 0xF0;
        }
        if let Some(nv) = &mut self.nv {
            nv.regs.leave_packed();
        }
        if let Some(v3) = &mut self.v3 {
            v3.show_vga();
        }
        self.crtc = *crtc;
        self.attr = *attr;
        self.gc = *gc;
        self.attr_index = 0x20;
        self.attr_flip_flop.set(false);
    }

    /// Set CRTC register `i` directly (cursor, start address), bypassing
    /// write protection
    pub fn set_crtc(&mut self, i: usize, value: u8) {
        if let Some(r) = self.crtc.get_mut(i) {
            *r = value;
        }
        if i == 0x11 && value & RETRACE_IRQ_CLEAR == 0 {
            self.retrace_irq = false;
        }
    }

    /// Set sequencer register `i` directly
    pub fn set_seq(&mut self, i: usize, value: u8) {
        if let Some(r) = self.seq.get_mut(i) {
            *r = value;
        }
    }

    /// Set attribute controller register `i` directly
    pub fn set_attr(&mut self, i: usize, value: u8) {
        if let Some(r) = self.attr.get_mut(i) {
            *r = value;
        }
    }

    /// DAC entry as (r, g, b) of 6 bits, or 8 where a chip has been set to that
    pub fn dac_entry(&self, index: u8) -> (u8, u8, u8) {
        let i = index as usize * 3;
        (self.dac[i], self.dac[i + 1], self.dac[i + 2])
    }

    /// Set DAC entry from components of 6 bits, or 8 as in [`Self::dac_entry`]
    pub fn set_dac_entry(&mut self, index: u8, r: u8, g: u8, b: u8) {
        let i = index as usize * 3;
        let mask = self.dac_component_mask();
        self.dac[i] = r & mask;
        self.dac[i + 1] = g & mask;
        self.dac[i + 2] = b & mask;
        self.v3_color_changed(index);
    }

    /// Units from a line to the next (CR13): eight bytes with packed pixels,
    /// otherwise two addresses
    pub fn line_offset(&self) -> u32 {
        if let Some(offset) = self.v3_line_offset() {
            return offset;
        }
        self.crtc[0x13] as u32 | self.extended_offset() | self.nv_offset()
    }

    /// The start address in the registers. With packed pixels it counts dwords.
    pub fn start_address(&self) -> u32 {
        self.start_registers().0
    }

    /// A byte of a plane
    pub fn plane_byte(&self, plane: usize, offset: usize) -> u8 {
        self.memory[self.position(plane, offset)]
    }

    pub fn plane_byte_mut(&mut self, plane: usize, offset: usize) -> &mut u8 {
        let position = self.position(plane, offset);
        self.nv_will_change(position..position + 1);
        &mut self.memory[position]
    }

    /// A byte of the memory by its address in the modes with packed pixels
    pub fn packed_byte(&self, address: u32) -> u8 {
        match &self.v3 {
            Some(_) => self.v3_memory_read(address),
            None => self.plane_byte(address as usize & 3, address as usize >> 2),
        }
    }

    pub fn set_packed_byte(&mut self, address: u32, value: u8) {
        match &self.v3 {
            Some(_) => self.v3_memory_write(address, value),
            None => *self.plane_byte_mut(address as usize & 3, address as usize >> 2) = value,
        }
    }

    /// Where a byte of a plane is in the memory
    fn position(&self, plane: usize, offset: usize) -> usize {
        (offset * 4 + (plane & 3)) & (self.memory.len() - 1)
    }

    /// The bytes of all planes at an offset
    fn plane_bytes(&self, offset: usize) -> [u8; 4] {
        let at = self.position(0, offset);
        [0, 1, 2, 3].map(|plane| self.memory[at + plane])
    }

    /// Clear all four planes
    pub fn clear_memory(&mut self) {
        self.nv_will_change(0..self.memory.len());
        self.memory.fill(0);
    }

    /// True when the attribute controller selects a graphics mode
    pub fn is_graphics(&self) -> bool {
        self.attr[0x10] & 0x01 != 0
    }

    /// Base port of the CRTC/status registers: 0x3D0 (color) or 0x3B0 (mono)
    pub fn io_base(&self) -> u16 {
        if self.misc & 0x01 != 0 {
            0x3D0
        } else {
            0x3B0
        }
    }

    // ------------------------------------------------------------------
    // Timing
    // ------------------------------------------------------------------

    /// Vertical total in scan lines
    fn vertical_total(&self) -> u32 {
        let ovf = self.crtc[7] as u32;
        let vt = self.crtc[6] as u32 | (ovf & 0x01) << 8 | (ovf & 0x20) << 4;
        if self.is_ega() {
            return (vt & 0x1FF).max(1) * self.lines_per_count();
        }
        self.v3_vertical(self.nv_vertical(vt, 0), 0) + 2
    }

    /// Vertical display end (number of displayed scan lines)
    fn vertical_display(&self) -> u32 {
        let ovf = self.crtc[7] as u32;
        let mut vde = self.crtc[0x12] as u32 | (ovf & 0x02) << 7;
        if !self.is_ega() {
            vde = self.nv_vertical(vde | (ovf & 0x40) << 3, 1);
            vde = self.v3_vertical(vde, 2);
        }
        (vde + 1) * self.lines_per_count()
    }

    /// Vertical retrace start line
    fn vretrace_start(&self) -> u32 {
        let ovf = self.crtc[7] as u32;
        let start = self.crtc[0x10] as u32 | (ovf & 0x04) << 6;
        if self.is_ega() {
            start * self.lines_per_count()
        } else {
            let start = self.nv_vertical(start | (ovf & 0x80) << 2, 2);
            self.v3_vertical(start, 6)
        }
    }

    /// Line compare (split screen) scan line
    fn line_compare(&self) -> u32 {
        let ovf = self.crtc[7] as u32;
        let line = self.crtc[0x18] as u32 | (ovf & 0x10) << 4;
        if self.is_ega() {
            // The last scan line of that count
            (line + 1) * self.lines_per_count() - 1
        } else {
            line | (self.crtc[9] as u32 & 0x40) << 3
        }
    }

    /// Each line is shown twice: CRTC register 9 bit 7, which the EGA does not have, or
    /// register F9h of the CS8240
    fn double_scan(&self) -> bool {
        self.lines_400 & LINES_400_ROWS != 0 || self.crtc[9] & 0x80 != 0 && !self.is_ega()
    }

    /// 256-color pixels, which the EGA does not have
    fn is_256_color(&self) -> bool {
        self.attr[0x10] & 0x40 != 0 && !self.is_ega()
    }

    /// Duration of a scan line and of the shown part of it in ns
    // TODO: the VGA with its 28.322 MHz clock and other line lengths
    fn line_ns(&self) -> (u64, u64) {
        let ns = self.packed_line_ns().or_else(|| self.nv_line_ns());
        if let Some(ns) = ns.or_else(|| self.v3_line_ns()) {
            return ns;
        }
        if !self.is_ega() {
            return (VGA_LINE_NS, VGA_LINE_NS * 640 / 800);
        }
        let dot_hz = if self.misc & 0x0C == 0 {
            14_318_180
        } else {
            16_257_000
        };
        let dots = if self.seq[1] & 0x01 != 0 { 8 } else { 9 };
        let dots = if self.seq[1] & 0x08 != 0 {
            dots * 2
        } else {
            dots
        };
        let ns = |characters: u64| characters * dots * 1_000_000_000 / dot_hz;
        (ns(self.crtc[0] as u64 + 2), ns(self.crtc[1] as u64 + 1))
    }

    /// Advance the display by `ns` nanoseconds, drawing what it passes
    pub fn advance(&mut self, ns: u64) {
        let line_ns = self.line_ns().0;
        self.frame_ns += ns;
        self.nv_advance(ns);
        let mut line = ((self.frame_ns - ns) / line_ns) as u32;
        while line as u64 * line_ns + line_ns <= self.frame_ns {
            self.end_line(line);
            line += 1;
            if line >= self.vertical_total() {
                self.frame_ns -= line as u64 * line_ns;
                self.blink_counter = self.blink_counter.wrapping_add(1);
                line = 0;
            }
        }
    }

    fn start_registers(&self) -> (u32, u8) {
        if let Some(start) = self.nv_start().or_else(|| self.v3_start()) {
            return (start, 0);
        }
        (
            u16::from_be_bytes([self.crtc[0x0C], self.crtc[0x0D]]) as u32 | self.extended_start(),
            self.crtc[8] & 0x1F,
        )
    }

    /// The beam has passed scan line `line`.
    fn end_line(&mut self, line: u32) {
        if line == self.vretrace_start() || self.nv_starts_at_a_line() {
            self.latched = self.start_registers();
            self.v3_retrace();
        }
        if line + 1 == self.vertical_display() {
            // The latch is set when the picture ends, unless it is held clear
            self.retrace_irq |= self.crtc[0x11] & RETRACE_IRQ_CLEAR != 0;
            self.nv_picture_ended();
        }
        let (width, height) = self.resolution();
        let repeat = self.lines_per_row();
        // An interlaced picture is drawn in one pass
        let rows = self.rows_per_line();
        let row = line as usize / repeat * rows;
        if (line as usize).is_multiple_of(repeat) && row + rows <= height {
            let mut picture = std::mem::take(&mut self.drawing);
            if (picture.width, picture.height) != (width, height) {
                picture = Picture {
                    width,
                    height,
                    pixels: vec![0xFF00_0000; width * height],
                };
            }
            for row in row..row + rows {
                let out = &mut picture.pixels[row * width..][..width];
                self.draw_row(row, self.latched, out);
            }
            self.drawing = picture;
        }
        if line + 1 == self.vertical_display().min(self.vertical_total()) {
            // Every row is drawn again in the next one
            self.shown.clone_from(&self.drawing);
        }
    }

    /// Interrupt output: a picture has ended, and CRTC register 11h lets the
    /// program know
    pub fn irq(&self) -> bool {
        self.retrace_irq && self.crtc[0x11] & RETRACE_IRQ_DISABLE == 0
    }

    /// The last picture that the monitor has shown as a whole
    pub fn picture(&self, pixels: &mut Vec<u32>) -> (usize, usize) {
        if self.shown.pixels.is_empty() {
            return self.render(pixels);
        }
        pixels.clone_from(&self.shown.pixels);
        (self.shown.width, self.shown.height)
    }

    /// Whether the vertical counter is in the retrace
    fn is_in_vretrace(&self, line: u32) -> bool {
        let vrs = self.vretrace_start() / self.lines_per_count();
        let vre_low = self.crtc[0x11] as u32 & 0x0F;
        // Retrace ends when the low 4 bits of the line counter match
        let mut vre = (vrs & !0x0F) | vre_low;
        if vre <= vrs {
            vre += 0x10;
        }
        line >= vrs && line < vre
    }

    /// Input status register 1 (3BA/3DA): bit 0 display disabled
    /// (horizontal or vertical blanking), bit 3 vertical retrace
    fn input_status_1(&self) -> u8 {
        let (line_ns, shown_ns) = self.line_ns();
        // In steps of the vertical counter
        let line = (self.frame_ns / line_ns) as u32 / self.lines_per_count();
        let in_line = self.frame_ns % line_ns;
        let vretrace = self.is_in_vretrace(line);
        let hblank = in_line >= shown_ns;
        let vblank = line >= self.vertical_display() / self.lines_per_count();
        let mut v = 0;
        if hblank || vblank {
            v |= 0x01;
        }
        if vretrace {
            v |= 0x08;
        }
        v
    }

    // ------------------------------------------------------------------
    // I/O ports
    // ------------------------------------------------------------------

    /// Whether `port` belongs to the VGA (for bus decoding)
    pub fn handles_port(&self, port: u16) -> bool {
        matches!(port, 0x3C0..=0x3CF) || {
            let base = self.io_base();
            port == base + 4 || port == base + 5 || port == base + 0xA
        }
    }

    /// Read an I/O port. Returns 0xFF for ports the VGA does not decode.
    pub fn io_read(&self, port: u16) -> u8 {
        let v = self.extended_read(port).or_else(|| self.nv_read(port));
        if let Some(v) = v.or_else(|| self.v3_read(port)) {
            return v;
        }
        let base = self.io_base();
        if self.is_ega() {
            // What the EGA lets a program read
            let readable = match port {
                0x3C2 => true,
                p if p == base + 5 => (0x0C..=0x0F).contains(&self.crtc_index),
                p => p == base + 0xA,
            };
            if !readable {
                return 0xFF;
            }
        }
        match port {
            0x3C0 => self.attr_index,
            0x3C1 => self.attr[(self.attr_index & 0x1F) as usize % 21],
            // Input status 0: bit 4 = switch sense (color monitor), bit 7 = the
            // retrace interrupt waits
            0x3C2 => 0x10 | (self.retrace_irq as u8) << 7,
            0x3C3 => self.enable,
            0x3C4 => self.seq_index,
            0x3C5 => self
                .seq
                .get(self.seq_index as usize)
                .copied()
                .unwrap_or(0xFF),
            0x3C6 => self.dac_mask,
            0x3C7 => {
                if self.dac_reading {
                    0x03
                } else {
                    0x00
                }
            }
            0x3C8 => self.dac_write_index,
            0x3C9 => {
                let index = self.dac_read_index.get();
                let step = self.dac_read_step.get();
                let v = self.dac[index as usize * 3 + step as usize];
                if step == 2 {
                    self.dac_read_step.set(0);
                    self.dac_read_index.set(index.wrapping_add(1));
                } else {
                    self.dac_read_step.set(step + 1);
                }
                v
            }
            0x3CA => self.feature,
            0x3CC => self.misc,
            0x3CE => self.gc_index,
            0x3CF => self.gc.get(self.gc_index as usize).copied().unwrap_or(0xFF),
            p if p == base + 4 => self.crtc_index,
            p if p == base + 5 => self
                .crtc
                .get(self.crtc_index as usize)
                .copied()
                .unwrap_or(0xFF),
            p if p == base + 0xA => {
                // Reading input status 1 resets the attribute flip-flop
                self.attr_flip_flop.set(false);
                self.input_status_1()
            }
            _ => 0xFF,
        }
    }

    /// Write an I/O port
    pub fn io_write(&mut self, port: u16, value: u8) {
        if self.extended_write(port, value)
            || self.nv_write(port, value)
            || self.v3_write(port, value)
        {
            return;
        }
        let base = self.io_base();
        if self.is_ega() {
            match port {
                0x3C3 | 0x3C6..=0x3C9 => return,
                // The attribute controller is at two addresses
                0x3C1 => return self.io_write(0x3C0, value),
                _ => {}
            }
        }
        match port {
            0x3C0 => {
                if !self.attr_flip_flop.get() {
                    self.attr_index = value & 0x3F;
                } else {
                    let i = (self.attr_index & 0x1F) as usize;
                    if i < self.attr.len() {
                        self.attr[i] = value;
                    }
                }
                self.attr_flip_flop.set(!self.attr_flip_flop.get());
            }
            0x3C2 => self.misc = value,
            0x3C3 => self.enable = value & 1,
            0x3C4 => self.seq_index = value & 0x07,
            0x3C5 => {
                if let Some(r) = self.seq.get_mut(self.seq_index as usize) {
                    *r = value;
                }
            }
            0x3C6 => self.dac_mask = value,
            0x3C7 => {
                self.dac_read_index.set(value);
                self.dac_read_step.set(0);
                self.dac_reading = true;
            }
            0x3C8 => {
                self.dac_write_index = value;
                self.dac_write_step = 0;
                self.dac_reading = false;
            }
            0x3C9 => {
                self.dac_pending[self.dac_write_step as usize] = value;
                self.dac_write_step += 1;
                if self.dac_write_step == 3 {
                    let [r, g, b] = self.dac_pending;
                    self.set_dac_entry(self.dac_write_index, r, g, b);
                    self.dac_write_index = self.dac_write_index.wrapping_add(1);
                    self.dac_write_step = 0;
                }
            }
            0x3CE => self.gc_index = value & 0x0F,
            0x3CF => {
                if let Some(r) = self.gc.get_mut(self.gc_index as usize) {
                    *r = value;
                }
            }
            p if p == base + 4 => {
                self.crtc_index = match (self.model, value) {
                    (Model::Cs8240, LINES_400_INDEX) => value,
                    (Model::Avenger, _) => value & 0x3F,
                    _ => value & 0x1F,
                }
            }
            p if p == base + 5 && self.crtc_index == LINES_400_INDEX => self.lines_400 = value & 3,
            p if p == base + 5 => {
                let i = self.crtc_index as usize;
                if i >= self.crtc.len() {
                    return;
                }
                // CRTC register 11h bit 7 protects registers 0-7, except
                // the line compare bit (bit 4) of the overflow register
                if self.crtc[0x11] & 0x80 != 0 && i <= 7 && !self.is_ega() {
                    if i == 7 {
                        self.crtc[7] = (self.crtc[7] & !0x10) | (value & 0x10);
                    }
                    return;
                }
                self.set_crtc(i, value);
            }
            p if p == base + 0xA => self.feature = value,
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // Display memory (CPU side)
    // ------------------------------------------------------------------

    /// Start and size of the CPU memory window (graphics controller misc)
    fn window(&self) -> (u32, u32) {
        match (self.gc[6] >> 2) & 3 {
            0 => (0xA0000, 0x20000),
            1 => (0xA0000, 0x10000),
            2 => (0xB0000, 0x8000),
            _ => (0xB8000, 0x8000),
        }
    }

    /// Offset of physical address `addr` in the window, if it is mapped
    fn window_offset(&self, addr: u32) -> Option<u32> {
        let (start, size) = self.window();
        if addr >= start && addr < start + size {
            Some(addr - start)
        } else {
            None
        }
    }

    fn addressing(&self) -> Addressing {
        if self.seq[4] & 0x08 != 0 && !self.is_ega() {
            Addressing::Chain4
        } else if self.seq[4] & 0x04 == 0 {
            Addressing::OddEven
        } else {
            Addressing::Planar
        }
    }

    /// CPU read of physical address `addr` (A0000-BFFFF). Returns `None`
    /// when the address is outside the current window.
    pub fn mem_read(&self, addr: u32) -> Option<u8> {
        let v = self.packed_read(addr).or_else(|| self.nv_window_read(addr));
        if let Some(v) = v.or_else(|| self.v3_window_read(addr)) {
            return Some(v);
        }
        let off = self.window_offset(addr)?;
        let off = self.banked(off) as u32;
        let (plane_off, chain_plane) = match self.addressing() {
            Addressing::Chain4 => ((off & !3) as usize, Some((off & 3) as usize)),
            // Odd/even reads (graphics mode register bit 4)
            _ if self.gc[5] & 0x10 != 0 => (
                (off & !1) as usize,
                Some(((self.gc[4] & 2) as u32 | (off & 1)) as usize),
            ),
            _ => (off as usize, None),
        };
        let plane_off = plane_off & self.plane_mask();
        let latch = self.plane_bytes(plane_off);
        self.latch.set(latch);
        if let Some(p) = chain_plane {
            return Some(latch[p]);
        }
        if self.gc[5] & 0x08 == 0 {
            // Read mode 0: read map select
            Some(latch[(self.gc[4] & 3) as usize])
        } else {
            // Read mode 1: color compare
            let compare = self.gc[2];
            let care = self.gc[7];
            let mut result = 0xFF;
            for (p, &byte) in latch.iter().enumerate() {
                if care & (1 << p) != 0 {
                    let want = if compare & (1 << p) != 0 { 0xFF } else { 0x00 };
                    result &= !(byte ^ want);
                }
            }
            Some(result)
        }
    }

    /// CPU write of physical address `addr`. Returns false when the address
    /// is outside the current window.
    pub fn mem_write(&mut self, addr: u32, value: u8) -> bool {
        if self.packed_write(addr, value)
            || self.nv_window_write(addr, value)
            || self.v3_window_write(addr, value)
        {
            return true;
        }
        let Some(off) = self.window_offset(addr) else {
            return false;
        };
        let off = self.banked(off) as u32;
        let map_mask = self.seq[2] & 0x0F;
        let (plane_off, planes) = match self.addressing() {
            Addressing::Chain4 => ((off & !3) as usize, map_mask & (1 << (off & 3))),
            Addressing::OddEven => {
                let sel = if off & 1 != 0 { 0b1010 } else { 0b0101 };
                ((off & !1) as usize, map_mask & sel)
            }
            Addressing::Planar => (off as usize, map_mask),
        };
        let plane_off = plane_off & self.plane_mask();
        if self.writes_bytes_unchanged() {
            let at = self.position(0, plane_off);
            self.nv_will_change(at..at + 4);
            for p in 0..4 {
                if planes & (1 << p) != 0 {
                    self.memory[at + p] = value;
                }
            }
            return true;
        }
        let data = self.write_pipeline(value);
        for (p, &byte) in data.iter().enumerate() {
            if planes & (1 << p) != 0 {
                *self.plane_byte_mut(p, plane_off) = byte;
            }
        }
        true
    }

    /// CPU write of `data` at physical address `addr` and up, with the same
    /// result as [`Self::mem_write`] of each byte in turn. For `REP MOVS`
    /// and `REP STOS`, which a program draws whole rows or screens with.
    pub fn mem_write_block(&mut self, addr: u32, data: &[u8]) {
        if !self.write_plain_bytes(addr, data) {
            for (i, &value) in data.iter().enumerate() {
                self.mem_write(addr.wrapping_add(i as u32), value);
            }
        }
    }

    /// The block write of the common case: 256 colors with a byte for each
    /// pixel, all planes open and nothing in the way of the byte. Returns
    /// false, with nothing written, in every other case.
    fn write_plain_bytes(&mut self, addr: u32, data: &[u8]) -> bool {
        let Some(last) = (data.len() as u32).checked_sub(1) else {
            return true;
        };
        let (Some(first), Some(end)) = (
            self.window_offset(addr),
            addr.checked_add(last).and_then(|a| self.window_offset(a)),
        ) else {
            return false;
        };
        if self.packed_takes(addr, last)
            || self.nv_consecutive()
            || self.v3_window(addr).is_some()
            || !matches!(self.addressing(), Addressing::Chain4)
            || self.seq[2] & 0x0F != 0x0F
            || !self.writes_bytes_unchanged()
        {
            return false;
        }
        // One bank for the whole block
        let start = self.banked(first);
        if self.banked(end).wrapping_sub(start) != last as usize {
            return false;
        }
        let (planes, all) = (self.plane_mask(), self.memory.len() - 1);
        self.nv_will_change(0..((planes + 1) * 4).min(all + 1));
        for (i, &value) in data.iter().enumerate() {
            let offset = start + i;
            self.memory[((offset & !3 & planes) * 4 + (offset & 3)) & all] = value;
        }
        true
    }

    /// Whether the graphics controller passes a CPU byte on to the planes
    /// as it is: write mode 0 without rotation, logical function, set/reset
    /// or bit mask. That is how the 256 color modes are normally used.
    #[inline]
    fn writes_bytes_unchanged(&self) -> bool {
        self.gc[5] & 3 == 0
            && self.gc[3] & 0x1F == 0
            && self.gc[1] & 0x0F == 0
            && self.gc[8] == 0xFF
    }

    /// Graphics controller write logic: per-plane result for a CPU byte
    fn write_pipeline(&self, value: u8) -> [u8; 4] {
        let latch = self.latch.get();
        let rotate = self.gc[3] & 7;
        let func = (self.gc[3] >> 3) & 3;
        let set_reset = self.gc[0];
        let enable_sr = self.gc[1];
        let mut bit_mask = self.gc[8];
        let rotated = value.rotate_right(rotate as u32);
        let mode = match self.gc[5] & 3 {
            3 if self.is_ega() => 0,
            mode => mode,
        };
        let mut out = [0u8; 4];
        if mode == 1 {
            return latch;
        }
        if mode == 3 {
            bit_mask &= rotated;
        }
        for p in 0..4 {
            let bit = 1 << p;
            let mut v = match mode {
                0 => {
                    if enable_sr & bit != 0 {
                        if set_reset & bit != 0 {
                            0xFF
                        } else {
                            0x00
                        }
                    } else {
                        rotated
                    }
                }
                2 => {
                    if value & bit != 0 {
                        0xFF
                    } else {
                        0x00
                    }
                }
                _ => {
                    if set_reset & bit != 0 {
                        0xFF
                    } else {
                        0x00
                    }
                }
            };
            v = match func {
                1 => v & latch[p],
                2 => v | latch[p],
                3 => v ^ latch[p],
                _ => v,
            };
            out[p] = (v & bit_mask) | (latch[p] & !bit_mask);
        }
        out
    }

    // ------------------------------------------------------------------
    // Rendering
    // ------------------------------------------------------------------

    /// Final 32-bit ARGB color of an attribute-controller input value
    fn palette_color(&self, value: u8) -> u32 {
        if self.is_ega() {
            let color = self.attr[(value & 0x0F) as usize];
            // The monitor tells the modes with 350 lines by the polarity of the
            // vertical sync. In the others it takes the signals of a CGA.
            return if self.misc & 0x80 != 0 {
                let part = |bit: u8| match (color >> bit & 1, color >> (bit + 3) & 1) {
                    (0, 0) => 0x00,
                    (0, _) => 0x55,
                    (_, 0) => 0xAA,
                    _ => 0xFF,
                };
                0xFF00_0000 | part(2) << 16 | part(1) << 8 | part(0)
            } else {
                crate::cga::COLORS[(color & 7 | color >> 1 & 8) as usize]
            };
        }
        let mode = self.attr[0x10];
        let color_select = self.attr[0x14];
        let mut index = if mode & 0x40 != 0 {
            // 8-bit pixels bypass the palette registers
            value
        } else {
            let pal = self.attr[(value & 0x0F) as usize] & 0x3F;
            let mut i = pal;
            if mode & 0x80 != 0 {
                i = (i & 0x0F) | ((color_select & 0x03) << 4);
            }
            i | ((color_select & 0x0C) << 4)
        };
        index &= self.dac_mask;
        self.dac_color(index)
    }

    /// Output size of the current mode in pixels (width, height)
    pub fn resolution(&self) -> (usize, usize) {
        let size = self.packed_resolution().or_else(|| self.nv_resolution());
        if let Some(size) = size.or_else(|| self.v3_resolution()) {
            return size;
        }
        let chars = self.crtc[1] as usize + 1;
        let lines = self.vertical_display() as usize;
        let double_scan = self.double_scan();
        if !self.is_graphics() {
            let dots = if self.seq[1] & 0x01 != 0 { 8 } else { 9 };
            let w = chars * dots;
            let h = if double_scan { lines / 2 } else { lines };
            return (w, h.max(1));
        }
        // Output is in logical pixels: with the dot clock halved (seq 1
        // bit 3) each pixel is two screen dots wide but still one pixel here
        let mut w = chars * 8;
        if self.is_256_color() {
            // 8-bit pixels take two dot clocks
            w /= 2;
        }
        (w.max(1), self.graphics_lines().max(1))
    }

    /// Number of output lines in a graphics mode. Scan lines that repeat a
    /// row (max scan line > 0 without CGA bank interleave) are collapsed.
    fn graphics_lines(&self) -> usize {
        let mut lines = self.vertical_display() as usize;
        if self.double_scan() {
            lines /= 2;
        }
        if self.crtc[0x17] & 0x03 == 0x03 {
            lines /= (self.crtc[9] as usize & 0x1F) + 1;
        }
        lines
    }

    /// Scan lines per output row
    fn lines_per_row(&self) -> usize {
        if let Some((_, rows)) = self.v3_resolution() {
            return (self.vertical_display() as usize / rows).max(1);
        }
        let double = if self.double_scan() { 2 } else { 1 };
        if self.repeats_rows() {
            double * ((self.crtc[9] as usize & 0x1F) + 1)
        } else {
            double
        }
    }

    /// A graphics mode where the lines of a row are the same (no CGA interleave)
    fn repeats_rows(&self) -> bool {
        self.is_packed()
            || self.nv_packed().is_some()
            || self.is_graphics() && self.crtc[0x17] & 0x03 == 0x03
    }

    /// What output row `y` shows, with the start address and preset row scan in
    /// `start`
    fn row(&self, y: usize, start: (u32, u8)) -> Row {
        let line = y * self.lines_per_row();
        let split = self.line_compare() as usize;
        let below_split = line > split;
        let (line, address, preset) = if below_split {
            (line - split - 1, 0, 0)
        } else {
            (line, start.0, start.1 as usize)
        };
        let double = if self.double_scan() { 2 } else { 1 };
        let line = line / double + preset;
        let row_lines = (self.crtc[9] as usize & 0x1F) + 1;
        // Offset register: words per row
        let offset = self.line_offset() * 2;
        let address = address.wrapping_add((line / row_lines) as u32 * offset);
        let scan = if self.repeats_rows() {
            0
        } else {
            (line % row_lines) as u32
        };
        // The lower part can be exempt from panning
        if below_split && self.attr[0x10] & 0x20 != 0 && !self.is_ega() {
            return Row {
                address,
                scan,
                pan: 0,
            };
        }
        let pan = self.attr[0x13] as usize & 0x0F;
        let pan = if self.is_256_color() {
            (pan & 7) / 2
        } else if !self.is_graphics() && self.seq[1] & 0x01 == 0 {
            // Characters of nine dots: 8 is the normal place
            if pan >= 8 {
                0
            } else {
                pan + 1
            }
        } else {
            pan & 7
        };
        Row {
            address: address.wrapping_add((self.crtc[8] as u32 >> 5) & 3),
            scan,
            pan,
        }
    }

    /// Memory address generated for character clock `c` of a row starting
    /// at `row_addr`, on row scan line `scan`
    fn char_address(&self, row_addr: u32, c: u32, scan: u32) -> usize {
        let a = row_addr.wrapping_add(c);
        let mut mapped = if self.crtc[0x14] & 0x40 != 0 {
            // Doubleword mode
            a << 2
        } else if self.crtc[0x17] & 0x40 == 0 {
            // Word mode: address rotated left, bit 13 or 15 into bit 0
            let msb = if self.crtc[0x17] & 0x20 != 0 {
                (a >> 15) & 1
            } else {
                (a >> 13) & 1
            };
            (a << 1) | msb
        } else {
            a
        };
        // CGA compatibility: row scan bits replace memory address bits 13/14
        if self.crtc[0x17] & 0x01 == 0 {
            mapped = (mapped & !0x2000) | ((scan & 1) << 13);
        }
        if self.crtc[0x17] & 0x02 == 0 {
            mapped = (mapped & !0x4000) | ((scan & 2) << 13);
        }
        mapped as usize & self.plane_mask()
    }

    /// Draw a whole picture with the registers and memory as they are now into
    /// `pixels` (resized to the current resolution). Returns (width, height).
    pub fn render(&self, pixels: &mut Vec<u32>) -> (usize, usize) {
        let (w, h) = self.resolution();
        pixels.clear();
        pixels.resize(w * h, 0xFF00_0000);
        for (y, row) in pixels.chunks_exact_mut(w).enumerate() {
            self.draw_row(y, self.start_registers(), row);
        }
        (w, h)
    }

    fn draw_row(&self, y: usize, start: (u32, u8), out: &mut [u32]) {
        // Screen off (sequencer clocking mode bit 5) or palette not
        // accessible to the display (attribute index bit 5 clear)
        let is_off = self.seq[1] & 0x20 != 0;
        if !is_off && self.draw_v3(y, out) {
            return;
        }
        if is_off || self.attr_index & 0x20 == 0 {
            out.fill(0xFF00_0000);
            return;
        }
        if self.draw_packed(y, start, out) {
            return self.draw_cursor(y, out);
        }
        if self.draw_nv(y, start.0, out) {
            return self.draw_nv_cursor(y, out);
        }
        let row = self.row(y, start);
        let mut out = PannedRow { out, pan: row.pan };
        if !self.is_graphics() {
            self.draw_text(&row, &mut out);
        } else if self.is_256_color() {
            self.draw_256(&row, &mut out);
        } else if self.gc[5] & 0x20 != 0 {
            self.draw_cga(&row, &mut out);
        } else {
            self.draw_planar(&row, &mut out);
            self.draw_cursor(y, out.out);
        }
    }

    /// Characters fetched for a row: one more than shown, for panning
    fn characters(&self) -> std::ops::Range<usize> {
        0..self.crtc[1] as usize + 2
    }

    fn palette(&self) -> [u32; 16] {
        std::array::from_fn(|i| self.palette_color(i as u8))
    }

    fn draw_text(&self, row: &Row, out: &mut PannedRow) {
        let dots = if self.seq[1] & 0x01 != 0 { 8 } else { 9 };
        let mode = self.attr[0x10];
        let blink_enabled = mode & 0x08 != 0;
        let line_graphics = mode & 0x04 != 0;
        let blink_on = self.blink_counter & 16 == 0;
        let cursor_on = self.blink_counter & 8 == 0;
        let cursor_loc = (self.crtc[0x0E] as u32) << 8 | self.crtc[0x0F] as u32;
        let cursor_start = self.crtc[0x0A] & 0x1F;
        let cursor_end = self.crtc[0x0B] & 0x1F;
        let cursor_disabled = self.crtc[0x0A] & 0x20 != 0;
        // Character map select: set A is for attribute bit 3 = 1, and set B for 0
        let cms = self.seq[3];
        let map_a = ((cms >> 3) & 4) | ((cms >> 2) & 3);
        let map_b = ((cms >> 2) & 4) | (cms & 3);
        let map_offset = |m: u8| -> usize {
            let m = m as usize;
            (m & 3) * 0x4000 + (m >> 2) * 0x2000
        };
        let plane_enable = self.attr[0x12] & 0x0F;
        let palette = self.palette();
        let colors: [u32; 16] = std::array::from_fn(|i| palette[i & plane_enable as usize]);
        for c in self.characters() {
            let char_addr = row.address.wrapping_add(c as u32);
            let mem = self.char_address(row.address, c as u32, row.scan);
            let ch = self.plane_byte(0, mem);
            let at = self.plane_byte(1, mem);
            let map = if at & 0x08 != 0 { map_a } else { map_b };
            let glyph = self.plane_byte(
                2,
                (map_offset(map) + ch as usize * 32 + row.scan as usize) & (PLANE_SIZE - 1),
            );
            let mut fg = at & 0x0F;
            let bg = if blink_enabled {
                (at >> 4) & 7
            } else {
                at >> 4
            };
            if blink_enabled && at & 0x80 != 0 && !blink_on {
                fg = bg;
            }
            let cursor = cursor_on
                && !cursor_disabled
                && char_addr == cursor_loc
                && (cursor_start..=cursor_end).contains(&(row.scan as u8));
            // Attribute 01h, which a color text mode shows as blue
            let underline = at & 0x77 == 0x01 && row.scan == (self.crtc[0x14] & 0x1F) as u32;
            let solid = cursor || underline;
            let bits = if solid { 0xFF } else { glyph };
            let ninth = solid || line_graphics && (0xC0..=0xDF).contains(&ch) && bits & 1 != 0;
            let (fg, bg) = (colors[fg as usize], colors[bg as usize]);
            // The ninth dot follows the eight of the glyph
            let row_bits = (bits as u32) << 1 | ninth as u32;
            let color = |d: usize| {
                if row_bits >> (8 - d) & 1 != 0 {
                    fg
                } else {
                    bg
                }
            };
            // A whole character at once where it is not cut off at an edge
            let whole = (c * dots)
                .checked_sub(out.pan)
                .and_then(|x| out.out.get_mut(x..x + dots));
            match whole {
                Some(cell) => {
                    for (d, pixel) in cell.iter_mut().enumerate() {
                        *pixel = color(d);
                    }
                }
                None => {
                    for d in 0..dots {
                        out.put(c * dots + d, color(d));
                    }
                }
            }
        }
    }

    fn draw_planar(&self, row: &Row, out: &mut PannedRow) {
        let plane_enable = self.attr[0x12] & 0x0F;
        let colors = self.palette();
        for c in self.characters() {
            let mem = self.char_address(row.address, c as u32, row.scan);
            let bytes = self.plane_bytes(mem);
            for bit in 0..8 {
                let shift = 7 - bit;
                let mut v = 0u8;
                for (p, b) in bytes.iter().enumerate() {
                    v |= ((b >> shift) & 1) << p;
                }
                out.put(c * 8 + bit, colors[(v & plane_enable) as usize]);
            }
        }
    }

    fn draw_cga(&self, row: &Row, out: &mut PannedRow) {
        // Shift register interleave: 2-bit pixels from planes 0/1
        let colors = self.palette();
        for c in self.characters() {
            let mem = self.char_address(row.address, c as u32, row.scan);
            // Odd/even memory: the even byte (plane 0) holds pixels 0-3,
            // the odd byte (plane 1) pixels 4-7, two bits each, MSB first
            let bytes = [self.plane_byte(0, mem), self.plane_byte(1, mem)];
            for i in 0..8 {
                let v = (bytes[i / 4] >> (6 - 2 * (i % 4))) & 3;
                out.put(c * 8 + i, colors[v as usize]);
            }
        }
    }

    fn draw_256(&self, row: &Row, out: &mut PannedRow) {
        for c in self.characters() {
            let mem = self.char_address(row.address, c as u32, row.scan);
            for p in 0..4 {
                out.put(c * 4 + p, self.palette_color(self.plane_byte(p, mem)));
            }
        }
    }
}

/// An output row that is moved to the left
struct PannedRow<'a> {
    out: &'a mut [u32],
    pan: usize,
}

impl PannedRow<'_> {
    fn put(&mut self, x: usize, color: u32) {
        if let Some(pixel) = x.checked_sub(self.pan).and_then(|x| self.out.get_mut(x)) {
            *pixel = color;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // IBM VGA BIOS register sets used by the tests
    const MODE12_SEQ: [u8; 5] = [0x03, 0x01, 0x0F, 0x00, 0x06];
    const MODE12_CRTC: [u8; 25] = [
        0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0x0B, 0x3E, 0x00, 0x40, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0xEA, 0x8C, 0xDF, 0x28, 0x00, 0xE7, 0x04, 0xE3, 0xFF,
    ];
    const PAL16_ATTR: [u8; 21] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x14, 0x07, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E,
        0x3F, 0x01, 0x00, 0x0F, 0x00, 0x00,
    ];
    const GFX_GC: [u8; 9] = [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x0F, 0xFF];

    const MODE13_SEQ: [u8; 5] = [0x03, 0x01, 0x0F, 0x00, 0x0E];
    const MODE13_CRTC: [u8; 25] = [
        0x5F, 0x4F, 0x50, 0x82, 0x54, 0x80, 0xBF, 0x1F, 0x00, 0x41, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x9C, 0x8E, 0x8F, 0x28, 0x40, 0x96, 0xB9, 0xA3, 0xFF,
    ];
    const MODE13_ATTR: [u8; 21] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E,
        0x0F, 0x41, 0x00, 0x0F, 0x00, 0x00,
    ];
    const MODE13_GC: [u8; 9] = [0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0x05, 0x0F, 0xFF];

    const MODE03_SEQ: [u8; 5] = [0x03, 0x00, 0x03, 0x00, 0x02];
    const MODE03_CRTC: [u8; 25] = [
        0x5F, 0x4F, 0x50, 0x82, 0x55, 0x81, 0xBF, 0x1F, 0x00, 0x4F, 0x0D, 0x0E, 0x00, 0x00, 0x00,
        0x00, 0x9C, 0x8E, 0x8F, 0x28, 0x1F, 0x96, 0xB9, 0xA3, 0xFF,
    ];
    const MODE03_ATTR: [u8; 21] = [
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x14, 0x07, 0x38, 0x39, 0x3A, 0x3B, 0x3C, 0x3D, 0x3E,
        0x3F, 0x0C, 0x00, 0x0F, 0x08, 0x00,
    ];
    const MODE03_GC: [u8; 9] = [0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x0E, 0x00, 0xFF];

    const MODE04_SEQ: [u8; 5] = [0x03, 0x09, 0x03, 0x00, 0x02];
    const MODE04_CRTC: [u8; 25] = [
        0x2D, 0x27, 0x28, 0x90, 0x2B, 0x80, 0xBF, 0x1F, 0x00, 0xC1, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x9C, 0x8E, 0x8F, 0x14, 0x00, 0x96, 0xB9, 0xA2, 0xFF,
    ];
    const MODE04_ATTR: [u8; 21] = [
        0x00, 0x13, 0x15, 0x17, 0x02, 0x04, 0x06, 0x07, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16,
        0x17, 0x01, 0x00, 0x03, 0x00, 0x00,
    ];
    const MODE04_GC: [u8; 9] = [0x00, 0x00, 0x00, 0x00, 0x00, 0x30, 0x0F, 0x00, 0xFF];

    fn mode12() -> Vga {
        let mut v = Vga::new();
        v.load_registers(0xE3, &MODE12_SEQ, &MODE12_CRTC, &PAL16_ATTR, &GFX_GC);
        for i in 0..64u8 {
            // Distinct DAC entries: red = index
            v.set_dac_entry(i, i, 0, 0);
        }
        v
    }

    fn red(argb: u32) -> u8 {
        ((argb >> 16) & 0xFF) as u8 >> 2
    }

    #[test]
    fn resolutions_follow_registers() {
        assert_eq!(mode12().resolution(), (640, 480));
        let mut v = Vga::new();
        v.load_registers(0x63, &MODE13_SEQ, &MODE13_CRTC, &MODE13_ATTR, &MODE13_GC);
        assert_eq!(v.resolution(), (320, 200));
        v.load_registers(0x67, &MODE03_SEQ, &MODE03_CRTC, &MODE03_ATTR, &MODE03_GC);
        assert_eq!(v.resolution(), (720, 400));
        v.load_registers(0x63, &MODE04_SEQ, &MODE04_CRTC, &MODE04_ATTR, &MODE04_GC);
        assert_eq!(v.resolution(), (320, 200));
    }

    #[test]
    fn map_mask_selects_planes() {
        let mut v = mode12();
        v.io_write(0x3C4, 2);
        v.io_write(0x3C5, 0b0101);
        assert!(v.mem_write(0xA0000, 0xAA));
        assert_eq!(v.plane_byte(0, 0), 0xAA);
        assert_eq!(v.plane_byte(1, 0), 0x00);
        assert_eq!(v.plane_byte(2, 0), 0xAA);
        assert_eq!(v.plane_byte(3, 0), 0x00);
        // Outside the 64KB window of mode 12h
        assert!(!v.mem_write(0xB8000, 1));
        assert_eq!(v.mem_read(0xB8000), None);
    }

    #[test]
    fn read_map_select_and_latches() {
        let mut v = mode12();
        for p in 0..4 {
            *v.plane_byte_mut(p, 10) = 0x10 + p as u8;
        }
        v.io_write(0x3CE, 4);
        v.io_write(0x3CF, 2);
        assert_eq!(v.mem_read(0xA000A), Some(0x12));
        // Write mode 1 copies the latches (screen-to-screen copy)
        v.io_write(0x3CE, 5);
        v.io_write(0x3CF, 0x01);
        v.mem_write(0xA0020, 0x00);
        for p in 0..4 {
            assert_eq!(v.plane_byte(p, 0x20), 0x10 + p as u8);
        }
    }

    #[test]
    fn set_reset_and_bit_mask() {
        let mut v = mode12();
        // Enable set/reset on all planes with color 9 (planes 0 and 3)
        v.io_write(0x3CE, 0);
        v.io_write(0x3CF, 0x09);
        v.io_write(0x3CE, 1);
        v.io_write(0x3CF, 0x0F);
        // Only bits 7..4 change
        v.io_write(0x3CE, 8);
        v.io_write(0x3CF, 0xF0);
        for p in 0..4 {
            *v.plane_byte_mut(p, 0) = 0x0F;
        }
        let _ = v.mem_read(0xA0000); // load latches
        v.mem_write(0xA0000, 0x00);
        assert_eq!(v.plane_byte(0, 0), 0xFF);
        assert_eq!(v.plane_byte(1, 0), 0x0F);
        assert_eq!(v.plane_byte(2, 0), 0x0F);
        assert_eq!(v.plane_byte(3, 0), 0xFF);
    }

    #[test]
    fn write_mode_2_and_xor() {
        let mut v = mode12();
        v.io_write(0x3CE, 5);
        v.io_write(0x3CF, 0x02);
        v.io_write(0x3CE, 3);
        v.io_write(0x3CF, 0x18); // XOR
        *v.plane_byte_mut(1, 5) = 0xFF;
        let _ = v.mem_read(0xA0005);
        v.mem_write(0xA0005, 0x03); // color 3 -> planes 0 and 1
        assert_eq!(v.plane_byte(0, 5), 0xFF);
        assert_eq!(v.plane_byte(1, 5), 0x00); // FF xor FF
        assert_eq!(v.plane_byte(2, 5), 0x00);
    }

    #[test]
    fn write_mode_3_uses_rotated_data_as_mask() {
        let mut v = mode12();
        v.io_write(0x3CE, 5);
        v.io_write(0x3CF, 0x03);
        v.io_write(0x3CE, 0);
        v.io_write(0x3CF, 0x04); // color 4
        let _ = v.mem_read(0xA0000);
        v.mem_write(0xA0000, 0x81);
        assert_eq!(v.plane_byte(2, 0), 0x81);
        assert_eq!(v.plane_byte(0, 0), 0x00);
    }

    #[test]
    fn color_compare_read() {
        let mut v = mode12();
        // Pixel colors: bit 7 = color 5, bit 0 = color 5, rest 0
        *v.plane_byte_mut(0, 0) = 0x81;
        *v.plane_byte_mut(2, 0) = 0x81;
        v.io_write(0x3CE, 5);
        v.io_write(0x3CF, 0x08);
        v.io_write(0x3CE, 2);
        v.io_write(0x3CF, 0x05);
        assert_eq!(v.mem_read(0xA0000), Some(0x81));
        // Ignore plane 2: color 1 matches the same pixels
        v.io_write(0x3CE, 7);
        v.io_write(0x3CF, 0x0B);
        v.io_write(0x3CE, 2);
        v.io_write(0x3CF, 0x01);
        assert_eq!(v.mem_read(0xA0000), Some(0x81));
    }

    #[test]
    fn planar_render_uses_palette_and_dac() {
        let mut v = mode12();
        // First pixel color 6 -> attribute palette 0x14
        *v.plane_byte_mut(1, 0) = 0x80;
        *v.plane_byte_mut(2, 0) = 0x80;
        let mut px = Vec::new();
        assert_eq!(v.render(&mut px), (640, 480));
        assert_eq!(red(px[0]), 0x14);
        assert_eq!(red(px[1]), 0x00);
        // Color plane enable masks plane 2
        v.set_attr(0x12, 0x0B);
        v.render(&mut px);
        assert_eq!(red(px[0]), 0x02);
    }

    #[test]
    fn chain4_and_256_color_render() {
        let mut v = Vga::new();
        v.load_registers(0x63, &MODE13_SEQ, &MODE13_CRTC, &MODE13_ATTR, &MODE13_GC);
        v.set_dac_entry(7, 0x3F, 0, 0);
        v.set_dac_entry(9, 0x20, 0, 0);
        // Pixel (1, 1) at A0000 + 321, pixel (5, 0) at A0005
        v.mem_write(0xA0000 + 321, 7);
        v.mem_write(0xA0005, 9);
        assert_eq!(v.plane_byte(1, 320), 7);
        assert_eq!(v.mem_read(0xA0000 + 321), Some(7));
        let mut px = Vec::new();
        v.render(&mut px);
        assert_eq!(red(px[321]), 0x3F);
        assert_eq!(red(px[5]), 0x20);
        assert_eq!(red(px[4]), 0x00);
    }

    /// A block write is the same as its bytes one at a time, whatever the
    /// registers hold
    #[test]
    fn a_block_write_is_its_bytes_in_turn() {
        let mut seed = 0x1132_u64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 16) as u32
        };
        let mut plain = 0;
        for round in 0..600 {
            let [mut block, mut bytes] = [(); 2].map(|_| {
                let mut v = if round % 2 == 0 {
                    Vga::new()
                } else {
                    Vga::with_model(Model::Gd5446)
                };
                v.load_registers(0x63, &MODE13_SEQ, &MODE13_CRTC, &MODE13_ATTR, &MODE13_GC);
                v
            });
            // Most rounds keep the plain mode and change a register or two
            let changes: Vec<(u16, u8, u8)> = (0..random() % 4)
                .map(|_| {
                    let (port, indexes): (u16, &[u8]) = if random() % 2 == 0 {
                        (0x3C4, &[2, 4, 6, 7, 0x17])
                    } else {
                        (0x3CE, &[0, 1, 3, 5, 6, 8, 9, 0x0A, 0x0B, 0x31])
                    };
                    let index = indexes[random() as usize % indexes.len()];
                    (port, index, random() as u8)
                })
                .collect();
            let mut at = 0xA0000 + random() % 0x20000;
            let data: Vec<u8> = (0..random() % 0x1100).map(|_| random() as u8).collect();
            // Two banks, and a block from the one into the other
            let mut changes = changes;
            if round % 16 == 1 {
                changes = vec![(0x3CE, 0x0B, 1), (0x3CE, 9, 3), (0x3CE, 0x0A, 9)];
                at = 0xA7F00 + random() % 0x100;
            }
            for v in [&mut block, &mut bytes] {
                // The extensions of the GD5446 are locked without this
                v.io_write(0x3C4, 6);
                v.io_write(0x3C5, 0x12);
                for &(port, index, value) in &changes {
                    v.io_write(port, index);
                    v.io_write(port + 1, value);
                }
            }
            plain += (!data.is_empty() && block.clone().write_plain_bytes(at, &data)) as u32;
            block.mem_write_block(at, &data);
            for (i, &value) in data.iter().enumerate() {
                bytes.mem_write(at + i as u32, value);
            }
            assert!(
                block.memory == bytes.memory,
                "{round}: {changes:02X?} at {at:X}"
            );
        }
        assert!(plain > 50, "the fast way was taken {plain} times");
    }

    #[test]
    fn mode_x_unchained_render() {
        let mut v = Vga::new();
        let mut seq = MODE13_SEQ;
        seq[4] = 0x06; // chain-4 off
        let mut crtc = MODE13_CRTC;
        crtc[0x14] = 0x00; // doubleword off
        crtc[0x17] = 0xE3; // byte mode
        v.load_registers(0x63, &seq, &crtc, &MODE13_ATTR, &MODE13_GC);
        v.set_dac_entry(3, 0x11, 0, 0);
        // Pixel x=6 of line 0: plane 2, offset 1
        v.io_write(0x3C4, 2);
        v.io_write(0x3C5, 0x04);
        v.mem_write(0xA0001, 3);
        let mut px = Vec::new();
        v.render(&mut px);
        assert_eq!(red(px[6]), 0x11);
    }

    #[test]
    fn text_mode_odd_even_and_font() {
        let mut v = Vga::new();
        v.load_registers(0x67, &MODE03_SEQ, &MODE03_CRTC, &MODE03_ATTR, &MODE03_GC);
        for i in 0..64u8 {
            v.set_dac_entry(i, i, 0, 0);
        }
        // 'A' (0x41) glyph row 0 = 0x80, attribute 0x1E (yellow on blue)
        *v.plane_byte_mut(2, 0x41 * 32) = 0x80;
        v.mem_write(0xB8000, 0x41);
        v.mem_write(0xB8001, 0x1E);
        assert_eq!(v.plane_byte(0, 0), 0x41);
        assert_eq!(v.plane_byte(1, 0), 0x1E);
        assert_eq!(v.mem_read(0xB8001), Some(0x1E));
        // Hide the cursor for a deterministic render
        v.set_crtc(0x0A, 0x20);
        let mut px = Vec::new();
        assert_eq!(v.render(&mut px), (720, 400));
        assert_eq!(red(px[0]), 0x3E); // fg 0xE -> palette 0x3E
        assert_eq!(red(px[1]), 0x01); // bg 1 -> palette 0x01
    }

    /// Two fonts at once make 512 characters. Attribute bit 3 chooses between them, and the
    /// color planes can leave it out of the color. The text console of Linux does this.
    #[test]
    fn text_with_512_characters() {
        let mut v = Vga::new();
        v.load_registers(0x67, &MODE03_SEQ, &MODE03_CRTC, &MODE03_ATTR, &MODE03_GC);
        for i in 0..64u8 {
            v.set_dac_entry(i, i, 0, 0);
        }
        v.set_crtc(0x0A, 0x20);
        // Row 0 of character 41h in the fonts at 0 and at 4000h
        *v.plane_byte_mut(2, 0x41 * 32) = 0x80;
        *v.plane_byte_mut(2, 0x4000 + 0x41 * 32) = 0x40;
        for (at, attribute) in [(0xB8000, 0x07), (0xB8002, 0x0F)] {
            v.mem_write(at, 0x41);
            v.mem_write(at + 1, attribute);
        }
        let mut px = Vec::new();
        let mut dots = |v: &Vga| {
            v.render(&mut px);
            [0, 1, 9, 10].map(|x| red(px[x]))
        };
        assert_eq!(dots(&v), [7, 0, 0x3F, 0], "one font: bit 3 is brightness");
        // Set A, for bit 3 = 1, is the font at 4000h. Set B stays at 0.
        v.io_write(0x3C4, 3);
        v.io_write(0x3C5, 0x04);
        assert_eq!(dots(&v), [7, 0, 0, 0x3F]);
        v.attr[0x12] = 0x07;
        assert_eq!(dots(&v), [7, 0, 0, 7]);
    }

    #[test]
    fn text_with_an_underline() {
        let mut v = Vga::new();
        v.load_registers(0x67, &MODE03_SEQ, &MODE03_CRTC, &MODE03_ATTR, &MODE03_GC);
        for i in 0..64u8 {
            v.set_dac_entry(i, i, 0, 0);
        }
        v.set_crtc(0x0A, 0x20);
        // Attributes 01h (underlined) and 02h
        v.mem_write(0xB8001, 0x01);
        v.mem_write(0xB8003, 0x02);
        let mut px = Vec::new();
        let mut line = |v: &Vga, y: usize| {
            v.render(&mut px);
            [0, 8, 9].map(|x| red(px[y * 720 + x]))
        };
        assert_eq!(line(&v, 13), [0, 0, 0], "location 1Fh is outside the row");
        v.set_crtc(0x14, 13);
        assert_eq!(line(&v, 13), [1, 1, 0]);
        assert_eq!(line(&v, 12), [0, 0, 0]);
    }

    #[test]
    fn interrupt_at_the_end_of_a_picture() {
        let mut v = mode13();
        let set = |v: &mut Vga, value: u8| {
            v.io_write(0x3D4, 0x11);
            v.io_write(0x3D5, value);
        };
        let frame = VGA_LINE_NS * 449;
        v.advance(frame);
        assert!(!v.irq(), "the BIOS holds it clear");
        set(&mut v, 0x1E);
        v.advance(VGA_LINE_NS * 399);
        assert!(!v.irq());
        v.advance(VGA_LINE_NS);
        assert!(v.irq());
        assert_eq!(v.io_read(0x3C2) & 0x80, 0x80);
        set(&mut v, 0x3E);
        assert!(!v.irq(), "disabled, but still waiting");
        assert_eq!(v.io_read(0x3C2) & 0x80, 0x80);
        set(&mut v, 0x0E);
        set(&mut v, 0x1E);
        assert!(!v.irq(), "cleared");
        assert_eq!(v.io_read(0x3C2) & 0x80, 0);
        v.advance(frame);
        assert!(v.irq());
    }

    #[test]
    fn cga_mode_bank_interleave() {
        let mut v = Vga::new();
        v.load_registers(0x63, &MODE04_SEQ, &MODE04_CRTC, &MODE04_ATTR, &MODE04_GC);
        for i in 0..64u8 {
            v.set_dac_entry(i, i, 0, 0);
        }
        // Line 1 lives in the odd bank at B8000+2000h; first pixel color 3
        v.mem_write(0xB8000 + 0x2000, 0xC0);
        // Line 0, pixel 4 is in the odd byte: color 1
        v.mem_write(0xB8001, 0x40);
        let mut px = Vec::new();
        v.render(&mut px);
        assert_eq!(red(px[320]), 0x17); // color 3 -> palette 0x17
        assert_eq!(red(px[4]), 0x13); // color 1 -> palette 0x13
        assert_eq!(red(px[0]), 0x00);
    }

    #[test]
    fn attribute_flip_flop_and_status_reset() {
        let mut v = mode12();
        v.io_write(0x3C0, 0x01);
        v.io_write(0x3C0, 0x2A);
        assert_eq!(v.attr(1), 0x2A);
        // Index write pending, then 3DA read resets the flip-flop
        v.io_write(0x3C0, 0x02);
        let _ = v.io_read(0x3DA);
        v.io_write(0x3C0, 0x23); // index 3 with PAS set
        v.io_write(0x3C0, 0x15);
        assert_eq!(v.attr(3), 0x15);
        assert_eq!(v.attr(2), 0x02);
    }

    #[test]
    fn dac_read_write_sequence() {
        let mut v = Vga::new();
        v.io_write(0x3C8, 10);
        for c in [1, 2, 3, 4, 5, 6] {
            v.io_write(0x3C9, c);
        }
        assert_eq!(v.dac_entry(10), (1, 2, 3));
        assert_eq!(v.dac_entry(11), (4, 5, 6));
        v.io_write(0x3C7, 11);
        assert_eq!(v.io_read(0x3C7), 0x03);
        assert_eq!(
            [v.io_read(0x3C9), v.io_read(0x3C9), v.io_read(0x3C9)],
            [4, 5, 6]
        );
    }

    #[test]
    fn crtc_write_protect() {
        let mut v = mode12(); // CRTC 11h bit 7 set
        v.io_write(0x3D4, 0x01);
        v.io_write(0x3D5, 0x10);
        assert_eq!(v.crtc(1), 0x4F);
        v.io_write(0x3D4, 0x11);
        v.io_write(0x3D5, 0x0C);
        v.io_write(0x3D4, 0x01);
        v.io_write(0x3D5, 0x10);
        assert_eq!(v.crtc(1), 0x10);
        // Mono I/O address when misc bit 0 is clear
        v.io_write(0x3C2, 0xE2);
        assert!(v.handles_port(0x3B4));
        assert!(!v.handles_port(0x3D4));
    }

    #[test]
    fn vertical_retrace_status() {
        let mut v = mode12();
        let line = |l: u64| l * VGA_LINE_NS + 10;
        v.advance(line(100));
        assert_eq!(v.io_read(0x3DA) & 0x08, 0);
        // Mode 12h: vertical retrace starts at line 0x1EA
        let mut v2 = mode12();
        v2.advance(line(0x1EA));
        assert_eq!(v2.io_read(0x3DA) & 0x09, 0x09);
    }

    #[test]
    fn split_screen_restarts_at_zero() {
        let mut v = mode12();
        v.set_crtc(0x0C, 0x10); // start address 1000h
        v.set_crtc(0x18, 9); // line compare = 9 (bit 8/9 clear)
        v.set_crtc(0x07, MODE12_CRTC[7] & !0x10);
        v.set_crtc(0x09, 0x00);
        *v.plane_byte_mut(0, 0) = 0x80; // address 0: shown on line 10
        *v.plane_byte_mut(0, 0x1000) = 0x00;
        let mut px = Vec::new();
        v.render(&mut px);
        assert_eq!(red(px[10 * 640]), 0x01);
        assert_eq!(red(px[0]), 0x00);
    }

    fn ega(misc: u8) -> Vga {
        let mut v = Vga::with_model(Model::Ega);
        // BIOS mode 10h
        const CRTC: [u8; 25] = [
            0x5B, 0x4F, 0x53, 0x37, 0x52, 0x00, 0x6C, 0x1F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x5E, 0x2B, 0x5D, 0x28, 0x0F, 0x5F, 0x0A, 0xE3, 0xFF,
        ];
        v.load_registers(misc, &MODE12_SEQ, &CRTC, &PAL16_ATTR, &GFX_GC);
        v
    }

    #[test]
    fn ega_colors_follow_the_monitor() {
        // Palette register 14h: brown among 64 colors, light red (bit 4) among 16
        assert_eq!(ega(0xA7).palette_color(6), 0xFFAA_5500);
        assert_eq!(ega(0x23).palette_color(6), 0xFFFF_5555);
        assert_eq!(ega(0xA7).palette_color(15), 0xFFFF_FFFF);
        assert_eq!(ega(0xA7).resolution(), (640, 350));
    }

    #[test]
    fn ega_runs_at_60_hz_with_350_lines() {
        let mut v = ega(0xA7);
        v.advance(1_000_000_000);
        assert!((59..=60).contains(&v.blink_counter), "{}", v.blink_counter);
    }

    #[test]
    fn ega_registers_cannot_be_read() {
        let mut v = ega(0xA7);
        v.io_write(0x3CE, 8);
        v.io_write(0x3CF, 0x12);
        assert_eq!(v.gc(8), 0x12);
        for port in [0x3C0, 0x3C5, 0x3C9, 0x3CC, 0x3CF, 0x3D4] {
            assert_eq!(v.io_read(port), 0xFF, "{port:03X}");
        }
        v.io_write(0x3D4, 0x0E);
        v.io_write(0x3D5, 0x05);
        assert_eq!(v.io_read(0x3D5), 0x05);
        // No DAC, and registers 0-7 are not protected
        v.io_write(0x3C8, 0);
        (0..3).for_each(|_| v.io_write(0x3C9, 0x3F));
        assert_eq!(v.dac_entry(0), (0, 0, 0));
        v.set_crtc(0x11, 0x80);
        v.io_write(0x3D4, 1);
        v.io_write(0x3D5, 0x27);
        assert_eq!(v.crtc(1), 0x27);
    }

    fn set_lines_400(v: &mut Vga, value: u8) {
        v.io_write(0x3D4, 0xF9);
        v.io_write(0x3D5, value);
        // Another register again
        v.io_write(0x3D4, 0x0E);
    }

    #[test]
    fn the_cs8240_doubles_the_lines_for_monitors_with_400() {
        let frames = |v: &mut Vga| {
            v.blink_counter = 0;
            v.advance(2_000_000_000);
            v.blink_counter
        };
        let mut v = ega(0xA7);
        v.model = Model::Cs8240;
        let (lines, normal) = (v.vertical_total(), frames(&mut v));
        *v.plane_byte_mut(0, 80) = 0x80;
        let mut before = Vec::new();
        v.render(&mut before);

        // The same rows in twice as many scan lines
        set_lines_400(&mut v, 3);
        assert_eq!(v.vertical_total(), 2 * lines);
        assert_eq!((v.resolution(), v.lines_per_row()), ((640, 350), 2));
        let mut after = Vec::new();
        v.render(&mut after);
        assert!(before == after && after[640] != after[0]);
        assert!(frames(&mut v).abs_diff(normal / 2) <= 1);

        // Only the counter: twice as many rows. Only the rows: half as many.
        set_lines_400(&mut v, 2);
        assert_eq!(v.resolution(), (640, 700));
        set_lines_400(&mut v, 1);
        assert_eq!(v.resolution(), (640, 175));

        // The split screen begins at the same row.
        v.crtc[7] &= !0x10;
        v.crtc[0x18] = 99;
        for value in [0, 3] {
            set_lines_400(&mut v, value);
            assert_eq!(v.row(100, (0x1000, 0)).address, 0);
            assert_eq!(v.row(99, (0x1000, 0)).address, 0x1000 + 99 * 80);
        }

        // IBM's EGA does not have the register.
        let mut v = ega(0xA7);
        set_lines_400(&mut v, 3);
        assert_eq!(v.vertical_total(), lines);
    }

    fn mode13() -> Vga {
        let mut v = Vga::new();
        v.load_registers(0x63, &MODE13_SEQ, &MODE13_CRTC, &MODE13_ATTR, &MODE13_GC);
        (0..=63).for_each(|i| v.set_dac_entry(i, i, 0, 0));
        // Pixel: 16 x row (mod 4) + column (mod 16)
        for y in 0..200u32 {
            for x in 0..320 {
                v.mem_write(0xA0000 + y * 320 + x, ((y % 4) * 16 + x % 16) as u8);
            }
        }
        v
    }

    #[test]
    fn the_split_line_counts_scan_lines() {
        let mut v = mode13();
        // Lines from 300, row 150, start over at address 0
        v.set_crtc(0x18, 299u16 as u8);
        v.set_crtc(7, v.crtc(7) | 0x10);
        v.set_crtc(9, v.crtc(9) & !0x40);
        v.set_crtc(0x0D, 80); // One row down
        let mut p = Vec::new();
        v.render(&mut p);
        let row = |y: usize| red(p[y * 320]) >> 4;
        assert_eq!([0, 1, 149, 150, 151].map(row), [1, 2, 2, 0, 1]);
    }

    #[test]
    fn pel_panning() {
        let mut v = mode13();
        v.set_attr(0x13, 4);
        let mut p = Vec::new();
        v.render(&mut p);
        assert_eq!((red(p[0]), red(p[319])), (2, 1 + 16));
        // Not below the split when mode bit 5 is set
        v.set_crtc(0x18, 199);
        v.set_crtc(7, v.crtc(7) & !0x10);
        v.set_crtc(9, v.crtc(9) & !0x40);
        v.set_attr(0x10, 0x61);
        v.render(&mut p);
        assert_eq!((red(p[99 * 320]) & 15, red(p[100 * 320])), (2, 0));

        let mut v = mode12();
        *v.plane_byte_mut(0, 0) = 0x10;
        v.set_attr(0x13, 3);
        v.render(&mut p);
        assert_eq!(p.iter().position(|&c| red(c) == 1), Some(0));
    }

    #[test]
    fn text_scrolls_by_lines_and_dots() {
        let mut v = Vga::new();
        v.load_registers(0x67, &MODE03_SEQ, &MODE03_CRTC, &MODE03_ATTR, &MODE03_GC);
        v.set_dac_entry(7, 63, 0, 0);
        v.set_crtc(0x0A, 0x20);
        // One dot, in line 5 of the character
        *v.plane_byte_mut(2, b'A' as usize * 32 + 5) = 0x08;
        *v.plane_byte_mut(0, 0) = b'A';
        *v.plane_byte_mut(1, 0) = 0x07;
        let lit = |v: &Vga| {
            let mut p = Vec::new();
            let (w, _) = v.render(&mut p);
            let i = p.iter().position(|&c| red(c) != 0).unwrap();
            (i % w, i / w)
        };
        v.set_attr(0x13, 8);
        assert_eq!(lit(&v), (4, 5));
        v.set_attr(0x13, 0);
        v.set_crtc(8, 2);
        assert_eq!(lit(&v), (3, 3));
    }

    #[test]
    fn a_palette_change_in_the_middle_of_the_picture() {
        let mut v = mode13();
        v.clear_memory();
        let frame = 449 * VGA_LINE_NS;
        v.advance(frame + 200 * VGA_LINE_NS + 10);
        v.set_dac_entry(0, 9, 0, 0);
        v.advance(200 * VGA_LINE_NS);
        let mut p = Vec::new();
        assert_eq!(v.picture(&mut p), (320, 200));
        assert_eq!([0, 99, 101, 199].map(|y| red(p[y * 320])), [0, 0, 9, 9]);
    }

    #[test]
    fn the_start_address_waits_for_the_retrace() {
        let mut v = mode13();
        let frame = 449 * VGA_LINE_NS;
        v.advance(2 * frame + 10 * VGA_LINE_NS);
        v.set_crtc(0x0D, 80);
        let mut p = Vec::new();
        v.advance(400 * VGA_LINE_NS);
        v.picture(&mut p);
        assert_eq!(red(p[100 * 320]) >> 4, 0);
        v.advance(frame);
        v.picture(&mut p);
        assert_eq!(red(p[100 * 320]) >> 4, 1);
    }
}
