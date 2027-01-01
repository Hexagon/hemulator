//! 3dfx Voodoo3 ("Avenger"): a 3D accelerator, a 2D engine and the picture of a whole
//! display adapter in one chip, with 16 MB of memory for everything
//!
//! The VGA part of the chip is not here: [`crate::vga`] is that, and it uses this
//! module for the rest.
//!
//! - The 3D part is that of the Voodoo2 with two TMUs, but its textures and buffers can
//!   be anywhere in the memory, and in tiles
//! - 2D engine: see [`blit`]
//! - Picture with 8, 16, 24 or 32 bits per pixel, a cursor, and an overlay for video and
//!   3D that is scaled and joined with the picture by color: see [`display`]
//! - Two command FIFOs in the memory of the card
//! - The memory seen in lines or in tiles, and YUV data in planes
//!
//! Drawing takes no time, as with the older cards.
//!
//! The VGA has 256 KB of its own instead of the first ones of the memory. A program that
//! changes the mode clears them, so that it does not matter.
//!
//! TODO: commands and textures in the memory of the computer (AGP), video input, stereo
//! pictures, scaling with the dither filters.
//!
//! Reference: 3dfx Interactive, Avenger High Performance Graphics Engine, revision 0.97,
//! 1999. Values that a BIOS sets come from its section 16 and from the data sheet of the
//! memory. Numbers of sections refer to it.

mod blit;
mod display;
#[cfg(test)]
mod tests;

use super::fifo::CommandFifo;
use super::registers::*;
use super::render::{State, Surface, Window};
use super::texture::{reorder, tiled};
use super::{Chip, Command, Model};
use crate::ddc::Ddc;
use crate::pci::{Function, Identity, Region};
use std::cell::RefCell;
use std::ops::Range;

pub const MEMORY_SIZE: usize = 16 << 20;
/// Sizes of the ranges of the registers, the memory and the ports
pub const REGISTER_WINDOW: u32 = 32 << 20;
pub const MEMORY_WINDOW: u32 = 32 << 20;
pub const PORTS: u32 = 256;

/// First register that packet type 2 of a command FIFO can set
pub(super) const FIRST_BLIT: u32 = blit::CLIP0_MIN as u32;

// Range of the registers
const FIFO_REGISTERS: u32 = 0x08_0000;
const BLIT_REGISTERS: u32 = 0x10_0000;
const REGISTERS_3D: u32 = 0x20_0000;
const TEXTURES: u32 = 0x60_0000;
const PLANES: u32 = 0xC0_0000;
const PIXELS: u32 = 0x100_0000;

// Registers of the first range and the ports: their addresses divided by 4
const PCI_INIT: usize = 0x01;
const MEMORY_CONFIG: usize = 0x03;
const MISC_INIT0: usize = 0x04;
const MISC_INIT1: usize = 0x05;
const DRAM_INIT0: usize = 0x06;
const DRAM_INIT1: usize = 0x07;
const AGP_INIT: usize = 0x08;
const TMU_INIT: usize = 0x09;
const VGA_INIT0: usize = 0x0A;
const VGA_INIT1: usize = 0x0B;
const DRAM_COMMAND: usize = 0x0C;
const DRAM_DATA: usize = 0x0D;
const STRAPS: usize = 0x0E;
const PLL0: usize = 0x10;
const PLL1: usize = 0x11;
const PLL2: usize = 0x12;
const DAC_MODE: usize = 0x13;
const DAC_ADDRESS: usize = 0x14;
const DAC_COLOR: usize = 0x15;
const VIDEO_CONFIG: usize = 0x17;
const CURSOR_ADDRESS: usize = 0x18;
const CURSOR_PLACE: usize = 0x19;
const CURSOR_COLOR: usize = 0x1A;
const SERIAL_PORT: usize = 0x1E;
const KEY_LOW: usize = 0x23;
const KEY_HIGH: usize = 0x24;
const CURRENT_LINE: usize = 0x25;
const SCREEN_SIZE: usize = 0x26;
const OVERLAY_START: usize = 0x27;
const OVERLAY_END: usize = 0x28;
const OVERLAY_DX: usize = 0x29;
const OVERLAY_X: usize = 0x2A;
const OVERLAY_DY: usize = 0x2B;
const OVERLAY_Y: usize = 0x38;
const DESKTOP_START: usize = 0x39;
const STRIDES: usize = 0x3A;
const OVERLAY_SHOWN: usize = 0x3F;

/// What a BIOS leaves in the registers
const INITIAL: [(usize, u32); 11] = [
    (PCI_INIT, 0x0180_0040),
    // The whole memory without tiles
    (MEMORY_CONFIG, 0x000A_3FFF),
    // Two chips of 16 Mbit for programs that look there, and SDRAM
    (DRAM_INIT0, 0x0057_9D29 | 3 << 26),
    (DRAM_INIT1, 0x40F0_2000 | 1),
    (AGP_INIT, 0xF800_049E),
    (TMU_INIT, 0x0BFB),
    // Awake through port 3C3h, with the registers beyond those of a VGA
    (VGA_INIT0, 1 << 8 | 1 << 6),
    // 166 MHz for the chip and the memory
    (PLL1, 56 << 8 | 3 << 2),
    (PLL2, 56 << 8 | 3 << 2),
    (PLL0, 0),
    // The lines to the monitor are released.
    (SERIAL_PORT, 3 << 19 | 3 << 24),
];

/// Where the monitor is in the picture, which the VGA knows
#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Beam {
    pub line: u32,
    /// In pixels
    pub column: u32,
    pub in_retrace: bool,
}

/// What the chip has besides the parts of a Voodoo2
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Parts {
    #[serde(with = "crate::serde_state::big_array")]
    io: [u32; 64],
    blitter: blit::Blitter,
    /// The first one is in the place of that of the Voodoo2.
    pub second_fifo: CommandFifo,
    /// The registers of the bus transfers and thresholds, which do nothing
    #[serde(with = "crate::serde_state::big_array")]
    transfer: [u32; 64],
    /// Address and line length for data in planes
    planes: [u32; 2],
    #[serde(with = "crate::serde_state::big_array")]
    palette: [u32; 512],
    ddc: Ddc,
    beam: Beam,
    /// Address of the overlay on the screen, and of the next one with triple buffering
    pub shown: u32,
    pub next: u32,
    /// Buffers that the threads may be drawing in, in units of 16 bits
    #[serde(skip)]
    targets: Vec<(Surface, Range<usize>)>,
}

impl Parts {
    fn new() -> Self {
        let mut io = [0; 64];
        for (register, value) in INITIAL {
            io[register] = value;
        }
        Self {
            io,
            blitter: blit::Blitter::default(),
            second_fifo: CommandFifo::default(),
            transfer: [0; 64],
            planes: [0; 2],
            palette: [0; 512],
            ddc: Ddc::default(),
            beam: Beam::default(),
            shown: 0,
            next: 0,
            targets: Vec::new(),
        }
    }

    pub fn y_origin(&self) -> i32 {
        (self.io[MISC_INIT0] >> 18 & 0xFFF) as i32
    }

    pub fn has_alternate_map(&self) -> bool {
        self.io[MISC_INIT1] & 1 << 5 != 0
    }

    pub fn interrupts_are_on(&self) -> bool {
        self.io[PCI_INIT] & 1 << 18 != 0
    }

    /// Address in the memory for an offset in its window: above a page that a register
    /// gives, the window shows lines, and the memory has tiles.
    fn address(&self, offset: u32) -> usize {
        let config = self.io[MEMORY_CONFIG];
        let first = (config & 0x1FFF) << 12;
        let offset = offset & (MEMORY_WINDOW - 1);
        if offset < first {
            return offset as usize;
        }
        let offset = (offset - first) as usize;
        let line = 1024 << (config >> 13 & 7).min(4);
        let tiles = (config >> 16 & 0x7F) as usize;
        first as usize + tiled(offset % line, offset / line, tiles)
    }

    /// Color of 24 bits in the palette
    fn dac_index(&self) -> usize {
        self.io[DAC_ADDRESS] as usize & 0x1FF
    }
}

/// A Voodoo3 without its VGA. Reading can finish work that waits, so the state is in a
/// cell.
pub struct Avenger {
    chip: RefCell<Chip>,
}

impl Default for Avenger {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for Avenger {
    fn clone(&self) -> Self {
        let mut chip = self.chip.borrow_mut();
        chip.pool.sync();
        Self {
            chip: RefCell::new(chip.clone()),
        }
    }
}

impl std::fmt::Debug for Avenger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Avenger")
    }
}

impl serde::Serialize for Avenger {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut chip = self.chip.borrow_mut();
        chip.pool.sync();
        (*chip).serialize(s)
    }
}

impl<'de> serde::Deserialize<'de> for Avenger {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let chip = Chip::deserialize(d)?;
        if chip.model != Model::Voodoo3 || !chip.is_valid() {
            return Err(serde::de::Error::custom("not a Voodoo3"));
        }
        Ok(Self {
            chip: RefCell::new(chip),
        })
    }
}

/// The registers that a video BIOS sets, for a program that has to undo it
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registers {
    io: [u32; 64],
    palette: Vec<u32>,
}

/// Configuration space of the card, with the registers as region 0, the memory as
/// region 1 and the ports as region 2
pub fn pci_function() -> Function {
    let memory = |size, prefetchable| Region::Memory { size, prefetchable };
    let mut function = Function::new(Identity {
        vendor: 0x121A,
        device: 5,
        class: 0x03_0000,
        revision: 1,
    })
    .with_bar(0, memory(REGISTER_WINDOW, false))
    .with_bar(1, memory(MEMORY_WINDOW, true))
    .with_bar(2, Region::Io { size: PORTS });
    function.set_writable(0x04, &[0x23]);
    // A Voodoo3 3000 for PCI
    function.set(0x2C, &[0x1A, 0x12, 0x36, 0x00]);
    function.set(INTERRUPT_PIN, &[1]);
    function.set_writable(INTERRUPT_LINE, &[0xFF]);
    function.set(FAB_ID, &[1]);
    function.set_writable(FAB_ID, &[0xF0, 0xFF, 0xFF, 0xFF]);
    function.set_writable(CONFIG_SCRATCH, &[0xFF; 4]);
    // The capability for power management
    function.set(0x06, &[0x10]);
    function.set(0x34, &[POWER as u8]);
    function.set(POWER, &[1, 0, 0x21, 0]);
    function.set_writable(POWER + 4, &[3]);
    function
}

const FAB_ID: usize = 0x40;
const POWER: usize = 0x60;

impl Avenger {
    pub fn new() -> Self {
        Self {
            chip: RefCell::new(Chip::new(Model::Voodoo3)),
        }
    }

    /// Read from the range of the registers
    pub fn read_register(&self, offset: u32, beam: Beam) -> u8 {
        let chip = &mut *self.chip.borrow_mut();
        chip.parts().beam = beam;
        let (word, lane) = (offset & (REGISTER_WINDOW - 1) & !3, offset & 3);
        if lane == 0 || chip.read_latch.0 != word {
            chip.read_latch = (word, chip.read_avenger(word));
        }
        let value = chip.read_latch.1.to_le_bytes()[lane as usize];
        if lane == 3 {
            chip.read_latch.0 = u32::MAX;
        }
        value
    }

    /// Write to the range of the registers. Bytes of a larger access must come in the
    /// order of their addresses.
    pub fn write_register(&mut self, offset: u32, value: u8) {
        self.chip.get_mut().write_avenger_byte(offset, value);
    }

    /// Read from the range of the memory
    pub fn read_memory(&self, offset: u32) -> u8 {
        let chip = &mut *self.chip.borrow_mut();
        chip.pool.sync();
        let address = chip.parts().address(offset);
        chip.pool.shared.byte(address)
    }

    pub fn write_memory(&mut self, offset: u32, value: u8) {
        self.chip.get_mut().write_memory(offset, value);
    }

    /// Value of the status register, for offset 4Ch of the configuration space
    pub fn status(&self, beam: Beam) -> u32 {
        let chip = &mut *self.chip.borrow_mut();
        chip.parts().beam = beam;
        chip.avenger_status()
    }

    /// Level of the interrupt line, true if active
    pub fn interrupt(&self) -> bool {
        self.chip.borrow().interrupt()
    }

    /// The vertical retrace begins.
    pub fn retrace(&mut self) {
        let chip = self.chip.get_mut();
        chip.video.retraces = chip.video.retraces.saturating_add(1);
        chip.retrace();
    }

    /// Pictures shown so far
    pub fn swaps(&self) -> u64 {
        self.chip.borrow().swaps
    }

    /// The registers vgaInit0 and vgaInit1
    pub fn vga_init(&self) -> [u32; 2] {
        let chip = self.chip.borrow();
        let io = &chip.v3.as_ref().expect("a Voodoo3 has it").io;
        [io[VGA_INIT0], io[VGA_INIT1]]
    }

    /// Make the VGA the source of the picture, and its registers and palette plain
    pub fn show_vga(&mut self) {
        let parts = self.chip.get_mut().parts();
        parts.io[VIDEO_CONFIG] = 0;
        parts.io[VGA_INIT0] = 1 << 8 | 1 << 6;
        parts.io[VGA_INIT1] = 0;
        parts.io[DAC_MODE] = 0;
    }

    /// Color of 24 bits in the palette
    pub fn color(&self, index: u8) -> u32 {
        let chip = self.chip.borrow();
        let parts = chip.v3.as_ref().expect("a Voodoo3 has it");
        parts.palette[usize::from(index)]
    }

    pub fn set_color(&mut self, index: u8, color: u32) {
        self.chip.get_mut().parts().palette[usize::from(index)] = color;
    }

    /// The registers of the ports and the palette
    pub fn registers(&self) -> Registers {
        let chip = self.chip.borrow();
        let parts = chip.v3.as_ref().expect("a Voodoo3 has it");
        Registers {
            io: parts.io,
            palette: parts.palette.to_vec(),
        }
    }

    pub fn set_registers(&mut self, registers: &Registers) {
        let parts = self.chip.get_mut().parts();
        parts.io = registers.io;
        parts.palette.copy_from_slice(&registers.palette);
    }

    /// Address of the desktop, and bytes from one of its lines to the next
    pub fn desktop(&self) -> (u32, u32) {
        let chip = self.chip.borrow();
        let io = &chip.v3.as_ref().expect("a Voodoo3 has it").io;
        (io[DESKTOP_START] & 0xFF_FFFF, io[STRIDES] & 0x7FFF)
    }

    /// Pixels per second of the generator for the monitor, and whether the picture has
    /// two for each clock
    pub fn pixel_clock(&self) -> (u64, bool) {
        let chip = self.chip.borrow();
        let io = &chip.v3.as_ref().expect("a Voodoo3 has it").io;
        (frequency(io[PLL0]), io[VIDEO_CONFIG] & 1 << 26 != 0)
    }

    /// Width and height of the picture, unless the VGA makes it
    pub fn resolution(&self) -> Option<(usize, usize)> {
        self.chip.borrow().screen()
    }

    /// Draw with the graphics card of the computer, or with the processor again
    #[cfg(feature = "gpu")]
    pub fn set_gpu(&mut self, gpu: Option<std::sync::Arc<emu_gpu::Gpu>>) {
        self.chip.get_mut().pool.set_gpu(gpu);
    }

    /// The same, but go on with the processor while the graphics card gets ready, which can
    /// take seconds. To be called again until [`Self::gpu`] has it.
    #[cfg(feature = "gpu")]
    pub fn offer_gpu(&mut self, gpu: Option<std::sync::Arc<emu_gpu::Gpu>>) {
        self.chip.get_mut().pool.offer_gpu(gpu);
    }

    /// The graphics card of the computer that draws
    #[cfg(feature = "gpu")]
    pub fn gpu(&self) -> Option<std::sync::Arc<emu_gpu::Gpu>> {
        self.chip.borrow().pool.gpu()
    }

    /// Draw line `y` of the picture as 0xAARRGGBB
    pub fn draw_line(&self, y: usize, out: &mut [u32]) {
        self.chip.borrow_mut().draw_line(y, out);
    }

    /// Fill the start of the memory with zeros
    pub fn clear_memory(&mut self, bytes: usize) {
        let chip = self.chip.get_mut();
        chip.pool.sync();
        for address in 0..bytes.min(MEMORY_SIZE) / 2 {
            chip.pool.shared.store(address, 0);
        }
    }
}

/// Hertz of a clock generator, section 10
fn frequency(control: u32) -> u64 {
    let (n, m, k) = (control >> 8 & 0xFF, control >> 2 & 0x3F, control & 3);
    (14_318_180 * u64::from(n + 2) / u64::from(m + 2)) >> k
}

/// Value of a clock generator that comes closest to a frequency in hertz
pub fn pll_for(hertz: u64) -> u32 {
    let settings = (0..4u32).flat_map(|k| (1..24u32).map(move |m| (k, m)));
    let nearest = settings.filter_map(|(k, m)| {
        let n = ((hertz << k) * u64::from(m + 2) + 7_159_090) / 14_318_180;
        let n = u32::try_from(n).ok()?.checked_sub(2).filter(|n| *n < 256)?;
        let control = n << 8 | m << 2 | k;
        Some((frequency(control).abs_diff(hertz), control))
    });
    nearest.min().map_or(0, |(_, control)| control)
}

impl Chip {
    /// Turn a chip into a Voodoo3 after a reset
    pub(super) fn set_up_avenger(&mut self) {
        self.v3 = Some(Box::new(Parts::new()));
        self.registers = [0; 256];
        // Commands are carried out.
        self.init_enable = 3;
        for tmu in &mut self.tmus {
            tmu.registers.shared_memory = true;
        }
    }

    fn parts(&mut self) -> &mut Parts {
        self.v3.as_mut().expect("a Voodoo3 has it")
    }

    // Access from the bus

    fn write_avenger_byte(&mut self, offset: u32, value: u8) {
        let lane = offset & 3;
        let shift = lane * 8;
        self.read_latch.0 = u32::MAX;
        self.write_latch = self.write_latch & !(0xFF << shift) | u32::from(value) << shift;
        let offset = offset & (REGISTER_WINDOW - 1) & !3;
        match offset {
            0..FIFO_REGISTERS => {
                let register = offset as usize >> 2 & 63;
                match register {
                    0 | DRAM_COMMAND | DRAM_DATA | DAC_COLOR if lane == 3 => {
                        self.set_io(register, self.write_latch);
                    }
                    0 | DRAM_COMMAND | DRAM_DATA | DAC_COLOR => {}
                    // The others can be written in parts.
                    _ => {
                        let old = self.parts().io[register];
                        let new = old & !(0xFF << shift) | u32::from(value) << shift;
                        self.set_io(register, new);
                    }
                }
            }
            // Pixels of 16 bits can be written alone.
            PIXELS.. if self.short_pixels() => {
                if lane & 1 == 1 {
                    self.queue(Command::Frame {
                        offset: offset - PIXELS,
                        value: self.write_latch,
                        lanes: if lane == 1 { 1 } else { 2 },
                    });
                }
            }
            _ if lane == 3 => self.write_avenger(offset, self.write_latch),
            _ => {}
        }
    }

    fn write_avenger(&mut self, offset: u32, value: u32) {
        let command = match offset {
            0..FIFO_REGISTERS => return,
            FIFO_REGISTERS..BLIT_REGISTERS => return self.set_fifo_register(offset, value),
            BLIT_REGISTERS..REGISTERS_3D => {
                let value = self.swizzled(value, offset & 1 << 19 != 0);
                match (offset >> 2 & 0x7F) as u8 {
                    // The same as those of the 3D engine
                    0 => return self.clear_interrupts(),
                    1 => return self.set_interrupts(value),
                    register => Command::Blit { register, value },
                }
            }
            REGISTERS_3D..TEXTURES => {
                let address = offset - REGISTERS_3D;
                let value = self.swizzled(value, address & 1 << 20 != 0);
                match address as usize >> 2 & 0xFF {
                    STATUS => return self.clear_interrupts(),
                    INTR_CTRL => return self.set_interrupts(value),
                    SWAP_PENDING => {
                        self.swaps_pending += 1;
                        return;
                    }
                    _ => Command::Register { address, value },
                }
            }
            TEXTURES..PLANES => Command::Texture {
                offset: offset - TEXTURES,
                value,
            },
            PLANES..PIXELS => Command::Yuv {
                offset: offset - PLANES,
                value,
            },
            _ => Command::Frame {
                offset: offset - PIXELS,
                value,
                lanes: 3,
            },
        };
        self.queue(command);
    }

    /// A value for a register, whose bytes can be exchanged on the way
    fn swizzled(&self, value: u32, marked: bool) -> u32 {
        let control = self.v3.as_ref().map_or(0, |parts| parts.io[MISC_INIT0]);
        let on = |bit: u32| marked && control & bit != 0;
        reorder(value, on(1 << 2), on(1 << 3))
    }

    fn read_avenger(&mut self, offset: u32) -> u32 {
        match offset {
            0..FIFO_REGISTERS => self.io(offset as usize >> 2 & 63),
            FIFO_REGISTERS..BLIT_REGISTERS => self.fifo_register(offset),
            BLIT_REGISTERS..REGISTERS_3D => match offset as usize >> 2 & 0x7F {
                0 => self.avenger_status(),
                1 => self.interrupt_control(),
                register => self.parts().blitter.read(register),
            },
            REGISTERS_3D..TEXTURES => {
                let address = offset - REGISTERS_3D;
                let value = match address as usize >> 2 & 0xFF {
                    STATUS => self.avenger_status(),
                    INTR_CTRL => self.interrupt_control(),
                    register @ (PIXELS_IN..=PIXELS_OUT | SWAP_HISTORY | TRIANGLES_OUT) => {
                        self.read_register(register)
                    }
                    register => self.registers[register],
                };
                self.swizzled(value, address & 1 << 20 != 0)
            }
            PIXELS.. => self.read_pixels(offset - PIXELS),
            _ => u32::MAX,
        }
    }

    fn write_memory(&mut self, offset: u32, value: u8) {
        let address = self.parts().address(offset);
        let short = address as u32 & !3;
        let second = &self.parts().second_fifo;
        let is_second = second.watches(short);
        if !is_second && !self.fifo.watches(short) {
            // Something that is being drawn may be there.
            self.pool.before_write(address / 2..address / 2 + 1);
            return self.pool.shared.set_byte(address, value);
        }
        self.pool.shared.set_byte(address, value);
        if address % 4 == 3 {
            if is_second {
                self.parts().second_fifo.written(short);
            } else {
                self.fifo.written(short);
            }
            self.run_command_fifo();
        }
    }

    // Registers for the start, the picture and the bus

    fn io(&mut self, register: usize) -> u32 {
        let parts = self.parts();
        let value = parts.io[register];
        match register {
            0 => self.avenger_status(),
            STRAPS => 0x60,
            DAC_COLOR => parts.palette[parts.dac_index()],
            SERIAL_PORT => {
                // The monitor is on the first pair of lines, and nothing on the second.
                let lines = u32::from(parts.ddc.clock()) << 21 | u32::from(parts.ddc.data()) << 22;
                let second = value >> 24 & 3;
                value & !(3 << 21 | 3 << 26) | lines | second << 26
            }
            CURRENT_LINE => parts.beam.line & 0x7FF,
            OVERLAY_SHOWN => parts.shown & 0xFF_FFFF,
            _ => value,
        }
    }

    fn set_io(&mut self, register: usize, value: u32) {
        match register {
            0 => return self.clear_interrupts(),
            DRAM_COMMAND | DRAM_DATA | STRAPS | CURRENT_LINE | OVERLAY_SHOWN => return,
            DAC_COLOR => {
                let parts = self.parts();
                parts.palette[parts.dac_index()] = value & 0xFF_FFFF;
                return;
            }
            _ => {}
        }
        let old = std::mem::replace(&mut self.parts().io[register], value);
        match register {
            MISC_INIT0 => {
                if value & !old & 3 != 0 {
                    // Reset of the 3D part or of its FIFO
                    self.drain();
                    self.swaps_pending = 0;
                    self.ready = None;
                }
                self.state = None;
            }
            MISC_INIT1 if value & 1 << 19 != 0 => {
                self.fifo = CommandFifo::default();
                self.parts().second_fifo = CommandFifo::default();
            }
            SERIAL_PORT => {
                let line = |bit: u32| value & 1 << 18 == 0 || value >> bit & 1 != 0;
                self.parts().ddc.set_lines(line(19), line(20));
            }
            _ => {}
        }
    }

    /// Which FIFO an offset belongs to, and which register of it
    fn fifo_at(offset: u32) -> Option<(usize, usize)> {
        let register = offset as usize >> 2 & 0x3FF;
        match register {
            0x08..0x14 => Some((0, register - 0x08)),
            0x14..0x20 => Some((1, register - 0x14)),
            _ => None,
        }
    }

    fn fifo_register(&mut self, offset: u32) -> u32 {
        match (Self::fifo_at(offset), offset >> 2 & 0x3FF) {
            (Some((0, register)), _) => self.fifo.read_avenger(register),
            (Some((_, register)), _) => self.parts().second_fifo.read_avenger(register),
            (_, register @ 0x40..0x42) => self.parts().planes[register as usize - 0x40],
            (_, register) => self.parts().transfer[register as usize & 63],
        }
    }

    fn set_fifo_register(&mut self, offset: u32, value: u32) {
        match (Self::fifo_at(offset), offset >> 2 & 0x3FF) {
            (Some((index, register)), _) => {
                match index {
                    0 => self.fifo.write_avenger(register, value),
                    _ => self.parts().second_fifo.write_avenger(register, value),
                }
                self.run_command_fifo();
            }
            (_, register @ 0x40..0x42) => self.parts().planes[register as usize - 0x40] = value,
            (_, register) => self.parts().transfer[register as usize & 63] = value,
        }
    }

    fn avenger_status(&mut self) -> u32 {
        let waiting = self.waiting.len() as u32;
        let busy = self.blocked.is_some();
        let in_fifo = |fifo: &CommandFifo| u32::from(fifo.is_on() && !fifo.is_empty());
        let fifos = in_fifo(&self.fifo) << 11 | in_fifo(&self.parts().second_fifo) << 12;
        let mut value = (0x1F - waiting.min(0x1F)) | fifos;
        value |= u32::from(!self.parts().beam.in_retrace) << 6;
        if busy {
            value |= 7 << 7;
        }
        value |= self.swaps_pending.min(7) << 28;
        value | u32::from(self.interrupt()) << 31
    }

    fn interrupt_control(&self) -> u32 {
        self.registers[INTR_CTRL] & 0x7FFF_FFFF | u32::from(!self.interrupt()) << 31
    }

    fn clear_interrupts(&mut self) {
        let control = self.registers[INTR_CTRL];
        self.set_interrupts(control & !0xFC0);
    }

    // Commands

    pub(super) fn write_blitter(&mut self, register: u8, value: u32) {
        self.pool.sync();
        let shared = self.pool.shared.clone();
        self.parts()
            .blitter
            .write(&shared, usize::from(register), value);
    }

    /// The bytes of a double word that `bytes` has a bit for, in the memory as its
    /// window shows it
    pub(super) fn write_dword(&mut self, offset: u32, value: u32, bytes: u8) {
        let address = self.parts().address(offset);
        self.pool.before_write(address / 2..address / 2 + 2);
        for (lane, byte) in value.to_le_bytes().into_iter().enumerate() {
            if bytes >> lane & 1 != 0 {
                self.pool.shared.set_byte(address + lane, byte);
            }
        }
    }

    /// Four values of a plane with Y, U or V, section 18: they are put between those of
    /// the other planes.
    pub(super) fn write_planar(&mut self, offset: u32, value: u32) {
        self.pool.sync();
        let [base, stride] = self.parts().planes;
        let is_tiled = stride >> 31 != 0;
        let (x, y) = (offset as usize & 0x3FF, offset as usize >> 10 & 0x3FF);
        let shared = &self.pool.shared;
        let store = |x: usize, y: usize, byte: u8| {
            let offset = if is_tiled {
                tiled(x, y, stride as usize & 0x7F)
            } else {
                y * (stride as usize & 0x3FFF) + x
            };
            shared.set_byte((base as usize & 0xFF_FFFF) + offset, byte);
        };
        for (i, byte) in value.to_le_bytes().into_iter().enumerate() {
            match offset >> 20 & 3 {
                0 => store((x + i) * 2, y, byte),
                plane @ (1 | 2) => {
                    // One for two pixels and two lines
                    let x = (x + i) * 4 + plane as usize * 2 - 1;
                    store(x, y * 2, byte);
                    store(x, y * 2 + 1, byte);
                }
                _ => {}
            }
        }
    }

    /// Registers of the 3D part that the older cards do not have
    pub(super) fn set_avenger_register(&mut self, register: usize, value: u32) {
        if matches!(
            register,
            COLOR_ADDRESS
                ..=AUX_STRIDE | WINDOW_LEFT_RIGHT | WINDOW_LOW_HIGH | LEFT_OVERLAY | RIGHT_OVERLAY
        ) && self.registers[register] != value
        {
            self.registers[register] = value;
            self.state = None;
        }
    }

    /// The buffer that two registers from `first` on give
    pub(super) fn surface(&self, first: usize) -> Surface {
        let stride = self.registers[first + 1];
        let tiled = stride & 1 << 15 != 0;
        Surface {
            base: (self.registers[first] & 0xFF_FFF0) as usize / 2,
            pitch: match tiled {
                true => stride as usize & 0x7F,
                false => (stride as usize & 0x3FFF) / 2,
            },
            tiled,
        }
    }

    pub(super) fn second_clip(&self) -> Option<Window> {
        self.v3.as_ref()?;
        let [columns, lines] = [WINDOW_LEFT_RIGHT, WINDOW_LOW_HIGH].map(|i| self.registers[i]);
        let pair = |value: u32| {
            let [a, b] = [value >> 16 & 0xFFF, value & 0xFFF].map(|v| v as i32);
            // The manual has top and bottom the other way around in one place.
            [a.min(b), a.max(b)]
        };
        let ([left, right], [top, bottom]) = (pair(columns), pair(lines));
        (columns >> 31 != 0).then_some(Window {
            clip: [left, right, top, bottom],
            exclusive: lines >> 31 != 0,
        })
    }

    /// Wait for the threads if a job with this state would use memory that they may
    /// still be drawing in, or reading textures from. Each thread has its own lines of a
    /// buffer, which only holds while the buffer is the same.
    pub(super) fn claim_memory(&mut self, state: &State) {
        let layout = &state.layout;
        let lines = state.clip[3].max(1) as usize;
        let mut targets = std::mem::take(&mut self.parts().targets);
        let meet = |a: &Range<usize>, b: &Range<usize>| a.start < b.end && b.start < a.end;
        for tmu in &self.tmus {
            let bytes = tmu.registers.range();
            let texture = bytes.start / 2..bytes.end.div_ceil(2);
            if targets.iter().any(|(_, target)| meet(target, &texture)) {
                self.pool.finish_before_next();
                targets.retain(|(_, target)| !meet(target, &texture));
            }
        }
        for surface in [Some(layout.color), layout.aux].into_iter().flatten() {
            let range = surface.range(lines);
            let known = targets
                .iter()
                .any(|(other, target)| *other == surface && target.end >= range.end);
            if !known {
                self.pool.finish_before_next();
                targets.retain(|(_, target)| !meet(target, &range));
                targets.push((surface, range));
            }
        }
        self.parts().targets = targets;
    }

    /// Keep a swap for the retrace while programs go on drawing, with triple buffering.
    /// Whether that was done
    pub(super) fn keeps_for_retrace(&mut self, value: u32) -> bool {
        let next = self.registers[LEFT_OVERLAY];
        let has_next = self.ready.is_some();
        let Some(parts) = &mut self.v3 else {
            return false;
        };
        let triple = parts.io[DRAM_INIT1] & 1 << 11 != 0;
        if !triple || has_next || value & 1 << 9 != 0 {
            return false;
        }
        parts.next = next;
        self.ready = Some((0, value >> 1 & 0xFF));
        true
    }
}
