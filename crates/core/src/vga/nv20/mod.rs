//! NVIDIA GeForce 3 (NV20)
//!
//! A graphics card with 64 MB of memory and a VGA. Drivers control it with
//! registers in a range of 16 MB, and draw through a FIFO that fetches commands
//! from memory by itself:
//!
//! - Display: the VGA with the additional registers of its CRT controller, packed
//!   pixels of 8, 15, 16 and 32 bits, the pixel clock PLL, palette or gamma table
//!   with 8 bits, the hardware cursor, the interrupt at the vertical retrace and
//!   the DDC lines of the monitor
//! - Ports 3D0h to 3D3h, through which a BIOS reaches the registers in real mode
//! - PMC, PBUS, PTIMER, PFB, PEXTDEV and PROM: identification, interrupts, timer
//!   with alarm, memory size, straps and the ROM
//! - PRAMIN: instance memory at the end of the memory
//! - PFIFO ([`fifo`]): 32 channels with their contexts, push buffers with jumps and
//!   a call, the hash table of the objects, software methods, reference counter and
//!   semaphores
//! - PGRAPH ([`graph`], [`two_d`]): contexts, notifiers and the objects for 2D:
//!   rectangles, lines, triangles, monochrome bitmaps, blits, pictures from the
//!   processor and from memory with scaling, patterns, raster operations, blending,
//!   color key, clipping, swizzled surfaces, and copies between memories
//!
//! Commands take no time: they are done when the driver has written them, except
//! for those that wait.
//!
//! # Not as in the card
//! - Registers that only tune the hardware keep their values and do nothing. The
//!   tiles of the memory controller are among them, since programs see the same
//!   bytes with and without them.
//! - The timer always counts nanoseconds, which is what drivers set it to.
//! - The registers of the VGA extensions are open even when register 1Fh says
//!   that they are locked.
//!
//! TODO: video overlay (PVIDEO), the fonts of the GDI object (methods FF0h to 1FFCh),
//! and more than one head. `kelvin` says what the 3D objects lack.
//!
//! # References
//! - envytools (MIT license): documentation and register database of the nouveau
//!   project, <https://github.com/envytools/envytools>
//! - nouveau, the driver in Linux (MIT license): `drivers/gpu/drm/nouveau`, for the
//!   order in which a driver sets things up and the layout of the contexts
//!
//! NVIDIA has published no documents about the chip. What those two leave open is
//! marked in the code.

mod fifo;
mod graph;
mod kelvin;
mod memory;
mod mmio;
#[cfg(test)]
mod tests;
mod two_d;

use super::Vga;
use crate::ddc::Ddc;
use crate::pci_device::DeviceMemory;
use memory::instance_address;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Memory of the card
pub const MEMORY_SIZE: usize = 64 << 20;
/// Size of the range with the registers
pub const REGISTERS_SIZE: u32 = 16 << 20;
/// Size of the ROM
pub const ROM_SIZE: usize = 0x1_0000;
/// The PCI IDs
pub const VENDOR: u16 = 0x10DE;
pub const DEVICE: u16 = 0x0200;
/// Stepping A3
pub const REVISION: u8 = 0xA3;

/// Crystal for the clocks, in Hz. Bit 6 of the straps tells which one there is.
const CRYSTAL: u64 = 14_318_180;

// Registers of the CRT controller
const CR_OFFSET: usize = 0x19;
const CR_LOCK: usize = 0x1F;
/// Banks of 32 KB for writes and reads through the window of the VGA
const CR_WRITE_BANK: usize = 0x1D;
const CR_READ_BANK: usize = 0x1E;
const CR_VERTICAL_10: usize = 0x25;
const CR_ATTRIBUTE_INDEX: usize = 0x26;
const CR_CHIP: usize = 0x27;
const CR_PIXEL: usize = 0x28;
const CR_HORIZONTAL_8: usize = 0x2D;
/// Bit 0 opens four ports to the registers in memory, bits 1 to 3 choose what they are.
const CR_REGISTER_PORT: usize = 0x38;
const CR_CURSOR_24: usize = 0x2F;
const CR_CURSOR_17: usize = 0x30;
const CR_CURSOR_11: usize = 0x31;
// The XP driver probes CR37/CR36 before the monitor on CR3F/CR3E
// (observed on the GeForce 3 in #1381).
const CR_AUX_DDC_STATUS: usize = 0x36;
const CR_AUX_DDC_WRITE: usize = 0x37;
const CR_DDC_STATUS: usize = 0x3E;
const CR_DDC_WRITE: usize = 0x3F;
const CR_INTERLACE: usize = 0x39;
const CR_VERTICAL_11: usize = 0x41;
const CR_OFFSET_11: usize = 0x42;

/// What the four ports with [`CR_REGISTER_PORT`] are: a constant, the address of a
/// register, and its value
const PORT_SIGNATURE: u8 = 0;
const PORT_ADDRESS: u8 = 1;
const PORT_DATA: u8 = 2;
const SIGNATURE: u32 = 0x2B16_D065;

/// A computer whose memory the card may not use
pub struct NoMemory;

impl DeviceMemory for NoMemory {
    fn read_memory(&mut self, _address: u64, data: &mut [u8]) {
        data.fill(0xFF);
    }

    fn write_memory(&mut self, _address: u64, _data: &[u8]) {}
}

/// Registers that belong to the display and that a BIOS sets for a mode
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Registers {
    /// Of the CRT controller by index; those of the VGA are not used
    crtc: Vec<u8>,
    /// PCRTC and PRAMDAC by address
    start: u32,
    cursor_config: u32,
    cursor_position: u32,
    vpll: u32,
    pll_select: u32,
    general_control: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct Nv20 {
    pub(super) regs: Registers,
    /// Registers that only keep their values, by address
    plain: BTreeMap<u32, u32>,
    /// Bytes of a register that is being written
    write_latch: u32,
    interrupts: u32,
    software_interrupt: bool,
    /// PCRTC: the picture has ended
    vblank: u32,
    vblank_enable: u32,
    timer: Timer,
    ddc: Ddc,
    /// Address of the register that the ports of the VGA reach
    port_address: u32,
    fifo: fifo::Fifo,
    graph: graph::Graph,
    /// There may be commands to carry out
    active: bool,
    #[serde(skip)]
    rom: Vec<u8>,
    /// The graphics card of the computer, which draws the 3D if it may
    #[cfg(feature = "gpu")]
    #[serde(skip)]
    graphics: kelvin::Card,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Timer {
    ns: u64,
    alarm: u32,
    interrupt: u32,
    enable: u32,
}

impl Default for Registers {
    fn default() -> Self {
        let mut crtc = vec![0; 0xA0];
        // Not interlaced
        crtc[CR_INTERLACE] = 0xFF;
        Self {
            crtc,
            start: 0,
            cursor_config: 0,
            cursor_position: 0,
            vpll: pll_for(25_175_000),
            pll_select: 0,
            general_control: 0,
        }
    }
}

impl Registers {
    /// Bits of a packed pixel; 0 is a mode of the VGA
    fn depth(&self) -> usize {
        [0, 8, 16, 32][self.crtc[CR_PIXEL] as usize & 3]
    }

    /// The registers of a mode of the VGA
    pub(super) fn leave_packed(&mut self) {
        let lock = self.crtc[CR_LOCK];
        *self = Self::default();
        self.crtc[CR_LOCK] = lock;
    }

    /// The pixel clock in Hz
    fn pixel_clock(&self) -> u64 {
        let [m, n, p, _] = self.vpll.to_le_bytes();
        let hz = (CRYSTAL * n as u64 / (m as u64).max(1)) >> (p & 7);
        hz.clamp(5_000_000, 400_000_000)
    }

    /// The palette has 8 bits for each color instead of 6
    fn wide_palette(&self) -> bool {
        self.general_control & 1 << 20 != 0
    }

    /// Colors go through the palette as well, which is a gamma table then
    fn has_gamma(&self) -> bool {
        self.general_control & 0x30 == 0x30
    }
}

/// The value of the pixel clock PLL that comes closest to `hz`
pub fn pll_for(hz: u64) -> u32 {
    let mut best = (u64::MAX, 0);
    for p in 0..5 {
        // The oscillator runs at 128 to 350 MHz
        let vco = hz << p;
        if !(128_000_000..=350_000_000).contains(&vco) {
            continue;
        }
        for m in 7..=14 {
            let n = (vco * m + CRYSTAL / 2) / CRYSTAL;
            let error = ((CRYSTAL * n / m) >> p).abs_diff(hz);
            if n < 256 && error < best.0 {
                best = (error, (p << 16 | n << 8 | m) as u32);
            }
        }
    }
    best.1
}

impl Vga {
    /// Interrupt output of a GeForce 3
    pub fn nv_interrupt(&self) -> bool {
        self.nv.as_ref().is_some_and(|nv| nv.interrupt())
    }

    /// The ROM that a driver finds in the registers
    pub fn set_nv_rom(&mut self, rom: &[u8]) {
        if let Some(nv) = &mut self.nv {
            nv.rom = rom.to_vec();
        }
    }

    /// Whether [`Self::run_nv_commands`] has something to do
    #[inline]
    pub fn has_nv_commands(&self) -> bool {
        self.nv.as_ref().is_some_and(|nv| nv.active)
    }

    /// Carry out the commands in the FIFO. `system` is the memory of the computer,
    /// or [`NoMemory`] if the card may not use it.
    pub fn run_nv_commands(&mut self, system: &mut dyn DeviceMemory) {
        if let Some(nv) = &mut self.nv {
            nv.run(&mut self.memory, system);
        }
    }

    /// Time passes for the timer
    pub(super) fn nv_advance(&mut self, ns: u64) {
        if let Some(nv) = &mut self.nv {
            nv.timer.advance(ns);
        }
    }

    /// The last line of the picture has been shown.
    pub(super) fn nv_picture_ended(&mut self) {
        if let Some(nv) = &mut self.nv {
            nv.vblank |= 1;
            // Commands can wait for it
            nv.active |= nv.fifo.is_waiting();
        }
    }

    /// What one of the four ports to the registers in memory is, and which byte of it.
    /// The BIOS sets registers with them in real mode.
    fn nv_register_port(&self, port: u16) -> Option<(u8, u32)> {
        let byte = port.wrapping_sub(self.io_base());
        let control = self.nv.as_ref()?.regs.crtc[CR_REGISTER_PORT];
        (byte < 4 && control & 1 != 0).then_some((control >> 1 & 7, byte as u32))
    }

    /// Read a register that the VGA does not have
    pub(super) fn nv_read(&self, port: u16) -> Option<u8> {
        let nv = self.nv.as_ref()?;
        if let Some((what, byte)) = self.nv_register_port(port) {
            return Some(match what {
                PORT_SIGNATURE => SIGNATURE.to_le_bytes()[byte as usize],
                PORT_ADDRESS => nv.port_address.to_le_bytes()[byte as usize],
                PORT_DATA => self.nv_register_read(nv.port_address & !3 | byte),
                _ => 0,
            });
        }
        if port != self.io_base() + 5 {
            return None;
        }
        let crtc = &nv.regs.crtc;
        Some(match self.crtc_index as usize {
            0..=0x18 => return None,
            CR_LOCK if crtc[CR_LOCK] == 0x57 => 3,
            CR_LOCK => 0,
            CR_ATTRIBUTE_INDEX => (!self.attr_flip_flop.get() as u8) << 7 | self.attr_index & 0x3F,
            CR_CHIP => REVISION,
            // No device pulls either line low on the auxiliary bus. When
            // output is disabled both lines float high through the pull-ups.
            CR_AUX_DDC_STATUS => {
                let drive = crtc[CR_AUX_DDC_WRITE];
                if drive & 1 == 0 {
                    0x0C
                } else {
                    (drive & 0x20) >> 3 | (drive & 0x10) >> 1
                }
            }
            CR_DDC_STATUS => (nv.ddc.clock() as u8) << 2 | (nv.ddc.data() as u8) << 3,
            i => crtc.get(i).copied().unwrap_or(0),
        })
    }

    /// Write a register that the VGA does not have; whether it was one
    pub(super) fn nv_write(&mut self, port: u16, v: u8) -> bool {
        let base = self.io_base();
        let window = self.nv_register_port(port);
        let Some(nv) = &mut self.nv else {
            return false;
        };
        if let Some((what, byte)) = window {
            match what {
                PORT_ADDRESS => {
                    let mut address = nv.port_address.to_le_bytes();
                    address[byte as usize] = v;
                    nv.port_address = u32::from_le_bytes(address);
                }
                PORT_DATA => {
                    let address = nv.port_address & !3 | byte;
                    self.nv_register_write(address, v);
                }
                _ => {}
            }
            return true;
        }
        if port == base + 4 {
            self.crtc_index = v;
            return true;
        }
        if port != base + 5 || self.crtc_index <= 0x18 {
            return false;
        }
        match self.crtc_index as usize {
            CR_CHIP | CR_ATTRIBUTE_INDEX | CR_DDC_STATUS | CR_AUX_DDC_STATUS => {}
            i => {
                if let Some(register) = nv.regs.crtc.get_mut(i) {
                    *register = v;
                }
                if i == CR_DDC_WRITE {
                    nv.ddc.set_lines(v & 0x20 != 0, v & 0x10 != 0);
                }
            }
        }
        true
    }

    pub(super) fn nv_packed(&self) -> Option<&Registers> {
        let regs = &self.nv.as_ref()?.regs;
        (regs.depth() != 0).then_some(regs)
    }

    /// Bits of a DAC component
    pub(super) fn dac_component_mask(&self) -> u8 {
        match &self.nv {
            Some(nv) if nv.regs.wide_palette() => 0xFF,
            _ if self.v3_has_wide_palette() => 0xFF,
            _ => 0x3F,
        }
    }

    /// Add bits 10 and 11 of a vertical number, which are at `bit` in the two
    /// registers
    pub(super) fn nv_vertical(&self, v: u32, bit: u32) -> u32 {
        let Some(regs) = self.nv_packed() else {
            return v;
        };
        let high = |register: usize, bit: u32| regs.crtc[register] as u32 >> bit & 1;
        v | high(CR_VERTICAL_10, bit) << 10 | high(CR_VERTICAL_11, bit * 2) << 11
    }

    /// Offset in the memory for an offset in the window of the VGA
    fn nv_window(&self, offset: u32, bank: usize) -> usize {
        let bank = self.nv.as_ref().map_or(0, |nv| nv.regs.crtc[bank]) as usize;
        ((bank << 15) + offset as usize) & (self.memory.len() - 1)
    }

    /// Whether the CPU sees memory as consecutive bytes in the window
    pub(super) fn nv_consecutive(&self) -> bool {
        self.nv_packed().is_some() && self.seq[4] & 0x08 != 0
    }

    pub(super) fn nv_window_read(&self, address: u32) -> Option<u8> {
        if !self.nv_consecutive() {
            return None;
        }
        let offset = self.window_offset(address)?;
        Some(self.nv_byte(self.nv_window(offset, CR_READ_BANK)))
    }

    pub(super) fn nv_window_write(&mut self, address: u32, v: u8) -> bool {
        if !self.nv_consecutive() {
            return false;
        }
        let Some(offset) = self.window_offset(address) else {
            return false;
        };
        let at = self.nv_window(offset, CR_WRITE_BANK);
        self.nv_will_change(at..at + 1);
        self.memory[at] = v;
        true
    }

    /// Bits 8 to 11 of the offset register
    pub(super) fn nv_offset(&self) -> u32 {
        self.nv_packed().map_or(0, |regs| {
            (regs.crtc[CR_OFFSET] as u32 >> 5) << 8
                | (regs.crtc[CR_OFFSET_11] as u32 >> 6 & 1) << 11
        })
    }

    pub(super) fn nv_interlaced(&self) -> bool {
        self.nv_packed()
            .is_some_and(|regs| regs.crtc[CR_INTERLACE] != 0xFF)
    }

    /// The start address, in dwords
    pub(super) fn nv_start(&self) -> Option<u32> {
        self.nv_packed().map(|regs| regs.start >> 2)
    }

    /// A new start address is for the next line and not for the next picture. Drivers
    /// that change it in the interrupt at the end of a picture rely on this: they draw in
    /// the memory of the old picture at once.
    pub(super) fn nv_starts_at_a_line(&self) -> bool {
        const NEXT_LINE: u32 = 2;
        let config = |nv: &Nv20| nv.plain.get(&mmio::PCRTC_CONFIG) == Some(&NEXT_LINE);
        self.nv_start().is_some() && self.nv.as_deref().is_some_and(config)
    }

    pub(super) fn nv_resolution(&self) -> Option<(usize, usize)> {
        let regs = self.nv_packed()?;
        let high = regs.crtc[CR_HORIZONTAL_8] as usize;
        let characters = (self.crtc[1] as usize | (high & 2) << 7) + 1;
        let mut lines = self.vertical_display() as usize;
        if self.double_scan() {
            lines /= 2;
        }
        lines /= (self.crtc[9] as usize & 0x1F) + 1;
        Some((characters * 8, lines.max(1) * self.rows_per_line()))
    }

    /// Duration of a line and of the shown part of it in ns
    pub(super) fn nv_line_ns(&self) -> Option<(u64, u64)> {
        let regs = self.nv_packed()?;
        let high = regs.crtc[CR_HORIZONTAL_8] as u64;
        let hz = regs.pixel_clock();
        let ns = |characters: u64| (characters * 8 * 1_000_000_000 / hz).max(1);
        Some((
            ns((self.crtc[0] as u64 | (high & 1) << 8) + 5),
            ns((self.crtc[1] as u64 | (high & 2) << 7) + 1),
        ))
    }

    /// Draw a row of packed pixels; false in the modes of the VGA
    pub(super) fn draw_nv(&self, y: usize, start: u32, out: &mut [u32]) -> bool {
        let Some(regs) = self.nv_packed() else {
            return false;
        };
        let pitch = self.line_offset() as usize * 8;
        let size = regs.depth() / 8;
        let address = start as usize * 4 + y * pitch;
        let mask = self.memory.len() - 1;
        let end = address + out.len() * size;
        let wrapped: Vec<u8>;
        let bytes = if end <= self.memory.len() && !self.nv_is_ahead() {
            &self.memory[address..end]
        } else {
            let mut bytes: Vec<u8> = (address..end).map(|at| self.memory[at & mask]).collect();
            self.nv_overlay(address & mask, &mut bytes);
            wrapped = bytes;
            &wrapped
        };
        if size == 1 {
            let colors: [u32; 256] =
                std::array::from_fn(|i| self.dac_color(i as u8 & self.dac_mask));
            for (out, pixel) in out.iter_mut().zip(bytes) {
                *out = colors[*pixel as usize];
            }
            return true;
        }
        if size == 2 {
            let wide_green = regs.general_control & 1 << 12 != 0;
            for (out, pixel) in out.iter_mut().zip(bytes.as_chunks().0) {
                *out = super::gd5446::color_16(u16::from_le_bytes(*pixel), wide_green);
            }
        } else {
            for (out, pixel) in out.iter_mut().zip(bytes.as_chunks().0) {
                *out = 0xFF00_0000 | u32::from_le_bytes(*pixel);
            }
        }
        if regs.has_gamma() {
            let table: [u32; 256] = std::array::from_fn(|i| self.dac_color(i as u8));
            // Most often it changes nothing, and this is done for every line
            let same = |(i, color): (usize, &u32)| *color == 0xFF00_0000 | (i as u32 * 0x01_0101);
            if table.iter().enumerate().all(same) {
                return true;
            }
            for pixel in out {
                let [b, g, r, _] = pixel.to_le_bytes().map(usize::from);
                *pixel = table[r] & 0xFFFF_0000 | table[g] & 0xFF00 | table[b] & 0xFF;
            }
        }
        true
    }

    /// Where the cursor is, if the driver has said so in the register for it
    fn nv_cursor_address(&self) -> Option<usize> {
        let address = self.nv.as_ref()?.plain.get(&mmio::PCRTC_CURSOR_ADDRESS)?;
        (*address != 0).then_some(*address as usize)
    }

    /// Draw the line of the hardware cursor on row `y`
    pub(super) fn draw_nv_cursor(&self, y: usize, out: &mut [u32]) {
        let Some(regs) = self.nv_packed() else {
            return;
        };
        let crtc = &regs.crtc;
        let config = regs.cursor_config;
        let in_crtc = (crtc[CR_CURSOR_24] as usize) << 24
            | (crtc[CR_CURSOR_17] as usize & 0x7F) << 17
            | (crtc[CR_CURSOR_11] as usize >> 2) << 11;
        // Drivers give the place in the CRT controller, or in a register of its own as the
        // one that comes with Windows XP does. That one never touches the former.
        let offset = if crtc[CR_CURSOR_11] & 1 != 0 {
            in_crtc
        } else {
            match self.nv_cursor_address() {
                Some(address) if config & 1 != 0 => address,
                _ => return,
            }
        };
        let size: i32 = if config & 1 << 16 != 0 { 64 } else { 32 };
        let doubled = i32::from(crtc[CR_CURSOR_11] & 2 != 0 || config & 0x10 != 0);
        let left = regs.cursor_position as i16 as i32;
        let top = (regs.cursor_position >> 16) as i16 as i32;
        let line = (y as i32 - top) >> doubled;
        if !(0..size).contains(&line) {
            return;
        }
        let in_memory = crtc[CR_CURSOR_17] & 0x80 != 0 || config & 1 << 8 != 0;
        let byte = |at: usize| {
            let at = if in_memory {
                (offset + at) & (self.memory.len() - 1)
            } else {
                instance_address(self.memory.len(), offset + at)
            };
            self.nv_byte(at)
        };
        let wide = config & 1 << 12 != 0;
        // The cursor has been multiplied with its alpha already, unless
        let blend = config & 1 << 28 != 0;
        for x in 0..size << doubled {
            let Some(pixel) = usize::try_from(left + x).ok().and_then(|x| out.get_mut(x)) else {
                continue;
            };
            let at = (line * size + (x >> doubled)) as usize;
            if wide {
                let [b, g, r, a] = [0, 1, 2, 3].map(|i| byte(at * 4 + i) as u32);
                let mix = |cursor: u32, below: u32| {
                    let cursor = if blend { cursor * a / 255 } else { cursor };
                    (cursor + (below * (255 - a) + 127) / 255).min(255)
                };
                let below = *pixel;
                *pixel = 0xFF00_0000
                    | mix(r, below >> 16 & 0xFF) << 16
                    | mix(g, below >> 8 & 0xFF) << 8
                    | mix(b, below & 0xFF);
            } else {
                let v = u16::from_le_bytes([byte(at * 2), byte(at * 2 + 1)]);
                let color = super::gd5446::color_16(v & 0x7FFF, false);
                *pixel = if v & 0x8000 != 0 {
                    color
                } else {
                    // Zero changes nothing
                    *pixel ^ color & 0x00FF_FFFF
                };
            }
        }
    }

    /// Something other than the 3D of a GeForce 3 writes to the memory. To be called before
    #[inline]
    pub(super) fn nv_will_change(&mut self, _range: std::ops::Range<usize>) {
        #[cfg(feature = "gpu")]
        if let Some(nv) = &mut self.nv {
            nv.graphics.will_change(_range, &mut self.memory);
        }
    }

    /// The graphics card of the computer has drawn something that is not in the memory.
    // The modes of the VGA do not ask, since nobody draws 3D in them.
    #[inline]
    pub(super) fn nv_is_ahead(&self) -> bool {
        #[cfg(feature = "gpu")]
        return self.nv.as_ref().is_some_and(|nv| nv.graphics.is_ahead());
        #[cfg(not(feature = "gpu"))]
        false
    }

    /// Bring the memory up to date
    pub(super) fn nv_bring_back(&mut self) {
        #[cfg(feature = "gpu")]
        if let Some(nv) = &mut self.nv {
            nv.graphics
                .bring_back(&(0..self.memory.len()), &mut self.memory);
        }
    }

    /// Put what has been drawn in bytes from the memory that begin at `start`
    fn nv_overlay(&self, _start: usize, _bytes: &mut [u8]) {
        #[cfg(feature = "gpu")]
        if let Some(nv) = &self.nv {
            nv.graphics.overlay(_start, _bytes);
        }
    }

    /// A byte of the memory
    fn nv_byte(&self, at: usize) -> u8 {
        let mut byte = [self.memory[at]];
        if self.nv_is_ahead() {
            self.nv_overlay(at, &mut byte);
        }
        byte[0]
    }

    /// Let the GeForce 3 draw with the graphics card of the computer when it is faster than
    /// the processor. To be called for each picture
    #[cfg(feature = "gpu")]
    pub(super) fn offer_nv_gpu(&mut self, gpu: Option<std::sync::Arc<emu_gpu::Gpu>>) {
        if let Some(nv) = &mut self.nv {
            nv.graphics.offer(gpu, &mut self.memory);
        }
        if self.nv_packed().is_none() {
            self.nv_bring_back();
        }
    }

    /// Draw the 3D of a GeForce 3 with this graphics card, or with the processor
    #[cfg(feature = "gpu")]
    pub fn set_nv_gpu(&mut self, gpu: Option<std::sync::Arc<emu_gpu::Gpu>>) {
        if let Some(nv) = &mut self.nv {
            nv.graphics.set(gpu, &mut self.memory);
        }
    }

    /// The graphics card of the computer that may draw for a GeForce 3
    #[cfg(feature = "gpu")]
    pub(super) fn nv_gpu(&self) -> Option<std::sync::Arc<emu_gpu::Gpu>> {
        self.nv.as_ref()?.graphics.gpu()
    }

    /// Memory of a GeForce 3, for a BIOS
    pub fn nv_memory(&mut self) -> Option<&mut [u8]> {
        self.nv_will_change(0..self.memory.len());
        self.nv.is_some().then_some(&mut self.memory[..])
    }
}

impl Timer {
    fn advance(&mut self, ns: u64) {
        let before = self.ns;
        self.ns = before.wrapping_add(ns);
        // The alarm compares bits 5 to 31.
        let to_go = (self.alarm & !31).wrapping_sub(before as u32 & !31);
        let passed = (self.ns & !31).wrapping_sub(before & !31);
        if to_go != 0 && to_go as u64 <= passed {
            self.interrupt |= 1;
        }
    }
}
