//! 3dfx Voodoo Graphics (SST-1) and Voodoo2: 3D accelerators for PCI
//!
//! The cards draw triangles and nothing else: they sit beside the VGA of a
//! computer and take over the monitor while a program uses them. A card has a
//! frame buffer chip (FBI, "Chuck" in the Voodoo2 manual) and one or more
//! texture units (TMU, TREX or "Bruce").
//!
//! - Triangles with iterated color, depth, W and texture coordinates in fixed
//!   and floating point, and the triangle setup unit of the Voodoo2
//! - Texture mapping with perspective, mipmaps, bilinear and trilinear
//!   filters, detail textures and all 14 formats, by one or two TMUs
//! - The pixel pipeline in full: color combine units, chroma key and range,
//!   stipple, depth test with integer or floating point values, fog, alpha
//!   test and blending, dithering
//! - Linear access to the frame buffer, with or without the pipeline
//! - Double and triple buffering in step with the programmed video timing,
//!   gamma table, scan doubling, the clock generator of the RAMDAC
//! - Command FIFO in the frame buffer memory and 2D blitter of the Voodoo2
//!
//! Drawing takes no time: commands wait only for the vertical retrace, when a
//! buffer swap does. The frame buffer is stored line by line instead of in
//! tiles, which programs cannot see.
//!
//! TODO: time to draw, scan line interleaving of two cards, the video filter,
//! border colors, interlaced output and bus snooping.
//!
//! References: 3dfx Interactive, SST-1 High Performance Graphics Engine for
//! 3D Game Acceleration, revision 1.61, 1999, and Voodoo2 Graphics High
//! Performance Graphics Engine for 3D Game Acceleration, revision 1.16, 1999.
//! "Section" in comments refers to the second one. Integrated Circuit
//! Systems, ICS5342 GENDAC data sheet.

pub mod avenger;
mod blit;
mod dac;
mod fifo;
#[cfg(feature = "gpu")]
mod gpu;
mod pool;
mod registers;
mod render;
mod setup;
#[cfg(test)]
mod tests;
mod texture;
mod video;

use crate::pci::{Function, Identity, Region};
use pool::Pool;
use registers::*;
pub use registers::{CONFIG_STATUS, INIT_ENABLE};
use render::{Argb, Gradient, Layout, Shape, Shared, State, Surface, Tally, Triangle};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;
use texture::{reorder, Sampler};

/// Size of the address range of a card
pub const MEMORY_WINDOW: u32 = 16 << 20;

/// Entries of the memory FIFO
const FIFO_ENTRIES: usize = 0x1_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Model {
    /// Voodoo Graphics with 4 MB: 2 MB for the picture and 2 MB for textures
    Graphics,
    /// Voodoo2 with 12 MB: 4 MB for the picture and two TMUs with 4 MB each
    Voodoo2,
    /// Voodoo3 with 16 MB for all: see [`avenger`]
    Voodoo3,
}

impl Model {
    fn frame_memory(self) -> usize {
        match self {
            Self::Graphics => 2 << 20,
            Self::Voodoo2 => 4 << 20,
            Self::Voodoo3 => avenger::MEMORY_SIZE,
        }
    }

    fn texture_memory(self) -> usize {
        match self {
            Self::Graphics => 2 << 20,
            Self::Voodoo2 => 4 << 20,
            Self::Voodoo3 => 0,
        }
    }

    /// Bits of an offset in the window with the pixels, for a double word
    fn frame_window(self) -> u32 {
        match self {
            Self::Voodoo3 => 0xFF_FFFC,
            _ => 0x3F_FFFC,
        }
    }

    fn tmus(self) -> usize {
        match self {
            Self::Graphics => 1,
            Self::Voodoo2 | Self::Voodoo3 => 2,
        }
    }
}

/// A card. Reading can finish work that waits, so the state is in a cell.
pub struct Voodoo {
    model: Model,
    chip: RefCell<Chip>,
}

impl serde::Serialize for Voodoo {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut chip = self.chip.borrow_mut();
        chip.pool.sync();
        (*chip).serialize(s)
    }
}

impl<'de> serde::Deserialize<'de> for Voodoo {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let chip = Chip::deserialize(d)?;
        let model = chip.model;
        if model == Model::Voodoo3 || !chip.is_valid() {
            return Err(D::Error::custom("not the memory of this 3D card"));
        }
        Ok(Self {
            model,
            chip: RefCell::new(chip),
        })
    }
}

impl Voodoo {
    pub fn new(model: Model) -> Self {
        Self {
            model,
            chip: RefCell::new(Chip::new(model)),
        }
    }

    pub fn model(&self) -> Model {
        self.model
    }

    /// Hardware reset
    pub fn reset(&mut self) {
        self.chip = RefCell::new(Chip::new(self.model));
    }

    /// Configuration space of the card, with its memory range as region 0.
    /// Report changes with [`Voodoo::configured`].
    pub fn pci_function(&self) -> Function {
        let mut function = Function::new(Identity {
            vendor: 0x121A,
            device: match self.model {
                Model::Graphics => 1,
                _ => 2,
            },
            class: 0x04_0000,
            revision: 2,
        })
        .with_bar(
            0,
            Region::Memory {
                size: MEMORY_WINDOW,
                prefetchable: true,
            },
        );
        function.set(INTERRUPT_PIN, &[1]);
        function.set_writable(INTERRUPT_LINE, &[0xFF]);
        let writable: u32 = match self.model {
            Model::Graphics => 0x0000_0FFF,
            _ => 0xFFF0_0FFF,
        };
        function.set_writable(INIT_ENABLE, &writable.to_le_bytes());
        if self.model == Model::Voodoo2 {
            // The revision that programs tell the two cards apart by
            function.set(INIT_ENABLE, &0x5000u32.to_le_bytes());
        }
        function.set_writable(CONFIG_SCRATCH, &[0xFF; 4]);
        function
    }

    /// Take over the value of the initEnable register, offset 40h of the
    /// configuration space
    pub fn configured(&mut self, init_enable: u32) {
        self.chip.get_mut().init_enable = init_enable;
    }

    /// Value of the cfgStatus register, offset 4Ch
    pub fn status(&self) -> u32 {
        self.chip.borrow_mut().status()
    }

    /// Level of the interrupt line, true if active
    pub fn interrupt(&self) -> bool {
        self.chip.borrow().interrupt()
    }

    pub fn read(&self, offset: u32) -> u8 {
        self.chip.borrow_mut().read_byte(offset)
    }

    /// Bytes of a larger access must come in the order of their addresses
    pub fn write(&mut self, offset: u32, value: u8) {
        self.chip.get_mut().write_byte(offset, value);
    }

    pub fn advance(&mut self, nanoseconds: u64) {
        self.chip.get_mut().advance(nanoseconds);
    }

    /// Whether the card shows its picture instead of passing on that of the
    /// VGA
    pub fn drives_display(&self) -> bool {
        self.chip.borrow().drives_display()
    }

    pub fn resolution(&self) -> (usize, usize) {
        self.chip.borrow().resolution()
    }

    /// The displayed buffer as 0xAARRGGBB
    pub fn render(&self, pixels: &mut Vec<u32>) -> (usize, usize) {
        self.chip.borrow_mut().render(pixels)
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

    /// Pictures shown so far
    pub fn swaps(&self) -> u64 {
        self.chip.borrow().swaps
    }
}

/// A write that waits for the retrace
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
enum Command {
    Register {
        address: u32,
        value: u32,
    },
    Frame {
        offset: u32,
        value: u32,
        lanes: u32,
    },
    Texture {
        offset: u32,
        value: u32,
    },
    // Of the Voodoo3
    /// A register of the 2D engine
    Blit {
        register: u8,
        value: u32,
    },
    /// The bytes that `bytes` has a bit for
    Memory {
        address: u32,
        value: u32,
        bytes: u8,
    },
    Yuv {
        offset: u32,
        value: u32,
    },
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Tmu {
    registers: texture::Registers,
    #[serde(with = "crate::serde_state::big_array")]
    palette: [u32; 256],
    /// Made from the palette and the registers
    #[serde(skip, default = "no_colors")]
    colors: Arc<[Argb; 256]>,
    #[serde(skip, default = "yes")]
    colors_changed: bool,
}

fn no_colors() -> Arc<[Argb; 256]> {
    Arc::new([[0; 4]; 256])
}

fn yes() -> bool {
    true
}

impl Tmu {
    fn new() -> Self {
        Self {
            registers: texture::Registers::default(),
            palette: [0; 256],
            colors: Arc::new([[0; 4]; 256]),
            colors_changed: true,
        }
    }
}

/// What holds up the commands
#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
enum Block {
    /// A swap with the value of its command
    Swap(u32),
    /// An interrupt that the CPU has not cleared yet
    Interrupt,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Chip {
    model: Model,
    init_enable: u32,
    #[serde(with = "crate::serde_state::big_array")]
    registers: [u32; 256],
    tmus: Vec<Tmu>,
    #[serde(with = "crate::serde_state::big_array")]
    fog_table: [[u8; 2]; 64],
    triangle: Triangle,
    setup: setup::Setup,
    blitter: blit::Blitter,
    fifo: fifo::CommandFifo,
    video: video::Video,
    dac: dac::Dac,
    dac_data: u8,

    /// The memory of the card. Saved when everything is drawn.
    #[serde(with = "pool::memory")]
    pool: Pool,
    /// The registers in the form that the jobs use, until one changes
    #[serde(skip)]
    state: Option<Arc<State>>,
    /// The last such state, and what `state_for` made of it
    #[serde(skip)]
    other_state: Option<(Arc<State>, Arc<State>)>,
    triangles_out: u32,

    /// Buffer on the screen, and the one drawn to
    front: usize,
    back: usize,
    /// Buffer that waits for the retrace with triple buffering
    ready: Option<(usize, u32)>,
    /// Command that holds up all after it
    blocked: Option<Block>,
    waiting: VecDeque<Command>,
    swaps_pending: u32,
    swaps: u64,

    write_latch: u32,
    read_latch: (u32, u32),
    /// What a Voodoo3 has in addition
    #[serde(default)]
    v3: Option<Box<avenger::Parts>>,
}

impl Chip {
    /// Whether a save state has what the model needs
    fn is_valid(&self) -> bool {
        let model = self.model;
        let shared = &self.pool.shared;
        let textures = match model {
            Model::Voodoo3 => 0,
            _ => model.tmus(),
        };
        self.tmus.len() == model.tmus()
            && self.v3.is_some() == (model == Model::Voodoo3)
            && shared.frame.len() == model.frame_memory() / 2
            && shared.texture.len() == textures
            && (shared.texture.iter()).all(|t| t.read().unwrap().len() == model.texture_memory())
            && self.front.max(self.back) <= 2
            && self.ready.is_none_or(|(buffer, _)| buffer <= 2)
    }

    fn new(model: Model) -> Self {
        let mut chip = Self {
            model,
            init_enable: 0,
            registers: [0; 256],
            tmus: vec![Tmu::new(); model.tmus()],
            fog_table: [[0; 2]; 64],
            triangle: Triangle::default(),
            setup: setup::Setup::default(),
            blitter: blit::Blitter::default(),
            fifo: fifo::CommandFifo::default(),
            video: video::Video::new(),
            dac: dac::Dac::new(),
            dac_data: 0,
            pool: Pool::new(Shared::new(
                model.frame_memory(),
                model.texture_memory(),
                match model {
                    // Textures are in the same memory as the picture.
                    Model::Voodoo3 => 0,
                    _ => model.tmus(),
                },
            )),
            state: None,
            other_state: None,
            triangles_out: 0,
            front: 0,
            back: 1,
            ready: None,
            blocked: None,
            waiting: VecDeque::new(),
            swaps_pending: 0,
            swaps: 0,
            write_latch: 0,
            read_latch: (u32::MAX, 0),
            v3: None,
        };
        if model == Model::Voodoo3 {
            chip.set_up_avenger();
            return chip;
        }
        // Values after a reset
        for (register, value) in [
            (FBI_INIT0, 0x0000_0410),
            (FBI_INIT1, 0x0020_1102),
            (FBI_INIT2, 0x8000_0040),
            (FBI_INIT3, 0x001E_4000),
            (FBI_INIT4, 0x0000_0001),
        ] {
            chip.registers[register] = value;
        }
        chip
    }

    /// Whether the chip has what came with the Voodoo2
    fn voodoo2(&self) -> bool {
        self.model != Model::Graphics
    }

    // Access from the bus

    fn write_byte(&mut self, offset: u32, value: u8) {
        let lane = offset & 3;
        let shift = lane * 8;
        self.read_latch.0 = u32::MAX;
        self.write_latch = self.write_latch & !(0xFF << shift) | u32::from(value) << shift;
        let offset = offset & (MEMORY_WINDOW - 1) & !3;
        // Pixels of 16 bits can be written alone. All else has 32 bits.
        if (FRAME_WINDOW..TEXTURE_WINDOW).contains(&offset) && self.short_pixels() {
            if lane & 1 == 1 {
                let lanes = if lane == 1 { 1 } else { 2 };
                self.write(offset, self.write_latch, lanes);
            }
        } else if lane == 3 {
            self.write(offset, self.write_latch, 3);
        }
    }

    fn write(&mut self, offset: u32, value: u32, lanes: u32) {
        let command = match offset {
            0..FRAME_WINDOW => return self.write_register(offset, value),
            FRAME_WINDOW..TEXTURE_WINDOW => Command::Frame {
                offset: offset - FRAME_WINDOW,
                value,
                lanes,
            },
            _ => Command::Texture {
                offset: offset - TEXTURE_WINDOW,
                value,
            },
        };
        self.queue(command);
    }

    fn write_register(&mut self, offset: u32, value: u32) {
        if self.voodoo2() && self.registers[FBI_INIT7] & COMMAND_FIFO != 0 {
            if offset & 1 << 21 != 0 {
                let swizzle = offset & 1 << 18 != 0;
                let value = reorder(value, swizzle, false);
                self.store_command(offset & 0x3_FFFC, value);
                return;
            }
            if immediate(offset as usize >> 2 & 0xFF) {
                self.set_control(offset as usize >> 2 & 0xFF, value);
            }
            return;
        }
        // On the Voodoo2 bit 19 stands for the data register of the blitter
        let offset = if self.voodoo2() && offset & 1 << 19 != 0 {
            (BLT_DATA as u32) << 2
        } else {
            offset
        };
        let swizzle = self.registers[FBI_INIT0] & 1 << 3 != 0 && offset & 1 << 20 != 0;
        let value = reorder(value, swizzle, false);
        let register = offset as usize >> 2 & 0xFF;
        if immediate(register) {
            self.set_control(register, value);
        } else {
            self.queue(Command::Register {
                address: offset,
                value,
            });
        }
    }

    /// Carry out a write, or keep it if a buffer swap must come first
    fn queue(&mut self, command: Command) {
        if self.init_enable & 2 == 0 {
            return;
        }
        if let Command::Register { address, .. } = command {
            // For the Voodoo3 programs count them.
            if address as usize >> 2 & 0xFF == SWAP_BUFFER_CMD && self.v3.is_none() {
                self.swaps_pending += 1;
            }
        }
        while self.blocked.is_some() && self.waiting.len() >= FIFO_ENTRIES {
            // The bus would stop here. The swap comes early instead.
            self.finish_swap();
        }
        if self.blocked.is_none() {
            self.execute(command);
        } else {
            self.waiting.push_back(command);
        }
    }

    fn execute(&mut self, command: Command) {
        match command {
            Command::Register { address, value } => {
                let chips = match address >> 10 & 15 {
                    0 => 15,
                    chips => chips,
                };
                let mut register = address as usize >> 2 & 0xFF;
                let has_map = match &self.v3 {
                    Some(parts) => parts.has_alternate_map(),
                    None => self.registers[FBI_INIT3] & 1 != 0,
                };
                let remapped = has_map && address & 1 << 21 != 0;
                if remapped {
                    register = straight(register);
                }
                self.set_register(register, chips, value);
            }
            Command::Frame {
                offset,
                value,
                lanes,
            } => self.write_pixels(offset, value, lanes),
            Command::Texture { offset, value } => self.write_texture(offset, value),
            Command::Blit { register, value } => self.write_blitter(register, value),
            Command::Memory {
                address,
                value,
                bytes,
            } => self.write_dword(address, value, bytes),
            Command::Yuv { offset, value } => self.write_planar(offset, value),
        }
    }

    /// Continue after a swap
    fn resume(&mut self) {
        while self.blocked.is_none() {
            let Some(command) = self.waiting.pop_front() else {
                self.run_command_fifo();
                return;
            };
            self.execute(command);
        }
    }

    /// Do all that waits, without waiting for the retrace
    fn drain(&mut self) {
        while self.blocked.is_some() {
            self.finish_swap();
        }
    }

    fn read_byte(&mut self, offset: u32) -> u8 {
        let offset = offset & (MEMORY_WINDOW - 1);
        let (word, lane) = (offset & !3, offset & 3);
        if lane == 0 || self.read_latch.0 != word {
            self.read_latch = (word, self.read(word));
        }
        let value = self.read_latch.1.to_le_bytes()[lane as usize];
        if lane == 3 {
            self.read_latch.0 = u32::MAX;
        }
        value
    }

    fn read(&mut self, offset: u32) -> u32 {
        match offset {
            0..FRAME_WINDOW => {
                let fifo = self.voodoo2() && self.registers[FBI_INIT7] & COMMAND_FIFO != 0;
                if fifo && offset & 1 << 21 != 0 {
                    return u32::MAX;
                }
                let value = self.read_register(offset as usize >> 2 & 0xFF);
                let swizzle = self.registers[FBI_INIT0] & 1 << 3 != 0 && offset & 1 << 20 != 0;
                reorder(value, swizzle, false)
            }
            FRAME_WINDOW..TEXTURE_WINDOW => self.read_pixels(offset - FRAME_WINDOW),
            _ => u32::MAX,
        }
    }

    fn status(&mut self) -> u32 {
        let waiting = self.waiting.len() as u32;
        let busy = self.blocked.is_some();
        let mut value = 0x3F - waiting.saturating_sub(0xFFFF).min(0x3F);
        value |= u32::from(!self.video.in_retrace()) << 6;
        if busy {
            value |= 7 << 7;
        }
        value |= (self.front as u32) << 10;
        value |= (0xFFFF - waiting.min(0xFFFF)) << 12;
        value | self.swaps_pending.min(7) << 28
    }

    fn read_register(&mut self, register: usize) -> u32 {
        let counter = |counter: &std::sync::atomic::AtomicU32| {
            counter.load(std::sync::atomic::Ordering::Relaxed) & 0xFF_FFFF
        };
        match register {
            STATUS => self.status(),
            PIXELS_IN..=PIXELS_OUT => {
                self.pool.sync();
                let counters = &self.pool.shared.counters;
                counter(match register {
                    PIXELS_IN => &counters.pixels_in,
                    CHROMA_FAIL => &counters.chroma_fail,
                    DEPTH_FAIL => &counters.depth_fail,
                    ALPHA_FAIL => &counters.alpha_fail,
                    _ => &counters.pixels_out,
                })
            }
            FBI_INIT2 if self.init_enable & 4 != 0 => u32::from(self.dac_data),
            FBI_INIT3 if self.init_enable & 4 != 0 => 0,
            V_RETRACE => self.video.line(),
            _ if !self.voodoo2() => self.registers[register],
            INTR_CTRL => {
                self.registers[INTR_CTRL] & 0x7FFF_FFFF | u32::from(!self.interrupt()) << 31
            }
            CMD_FIFO_BUMP..=CMD_FIFO_HOLES => self.fifo.read(register),
            HV_RETRACE => self.video.line() | self.video.column() << 16,
            SWAP_HISTORY => self.video.history,
            TRIANGLES_OUT => self.triangles_out & 0xFF_FFFF,
            _ => self.registers[register],
        }
    }

    // Registers

    /// The registers that do not wait in the FIFO
    fn set_control(&mut self, register: usize, value: u32) {
        match register {
            // A write ends the interrupt of the first model
            STATUS => return,
            INTR_CTRL => {
                if self.voodoo2() {
                    self.set_interrupts(value);
                }
                return;
            }
            FBI_INIT0..=FBI_INIT3 | FBI_INIT4 | FBI_INIT5..=FBI_INIT7 => {
                if self.init_enable & 1 == 0 || register >= FBI_INIT5 && !self.voodoo2() {
                    return;
                }
                self.pool.sync();
                let read_only = match register {
                    FBI_INIT1 => 0x5,
                    FBI_INIT3 => 0xF00,
                    FBI_INIT5 => 0x41E6,
                    FBI_INIT7 => 0xFF,
                    _ => 0,
                };
                let old = self.registers[register];
                self.registers[register] = old & read_only | value & !read_only;
                if register == FBI_INIT0 && value & 6 != 0 {
                    // Reset of the chip or of its FIFO
                    self.drain();
                    if value & 2 != 0 {
                        (self.front, self.back) = (0, 1);
                        self.ready = None;
                        self.swaps_pending = 0;
                    }
                }
                self.state = None;
            }
            DAC_DATA => {
                let port = value >> 8 & 7;
                if value & 1 << 11 != 0 {
                    self.dac_data = self.dac.read(port);
                } else {
                    self.dac.write(port, value as u8);
                }
            }
            CMD_FIFO_BASE..=CMD_FIFO_HOLES => {
                if self.voodoo2() {
                    self.registers[register] = value;
                    self.fifo.write(register, value);
                    self.run_command_fifo();
                }
                return;
            }
            V_RETRACE => return,
            _ => self.registers[register] = value,
        }
        let clock = self.dac.video_clock();
        self.video.set_timing(&self.registers, clock);
    }

    fn set_register(&mut self, register: usize, chips: u32, value: u32) {
        let frame = chips & 1 != 0;
        match register {
            VERTEX_AX..START_R => {
                let index = register - VERTEX_AX;
                self.set_vertex(index, i32::from(value as i16));
            }
            FVERTEX_AX..FSTART_R => {
                let index = register - FVERTEX_AX;
                self.set_vertex(index, (f32::from_bits(value) * 16.0) as i32);
            }
            START_R..TRIANGLE_CMD => {
                let (group, parameter) = ((register - START_R) / 8, (register - START_R) % 8);
                let value = i64::from(value as i32);
                let value = match parameter {
                    // Fixed point with 12 fraction bits, 24 or 32 in all
                    0..=2 | 4 => value << 40 >> 40,
                    3 => value,
                    // 18 and 30 fraction bits
                    5 | 6 => value << 14,
                    _ => value << 2,
                };
                self.set_parameter(parameter, group, chips, value);
            }
            FSTART_R..FTRIANGLE_CMD => {
                let (group, parameter) = ((register - FSTART_R) / 8, (register - FSTART_R) % 8);
                let value = f32::from_bits(value);
                let value = if parameter < 5 {
                    i64::from((value * 4096.0) as i32)
                } else {
                    (value * 4_294_967_296.0) as i64
                };
                self.set_parameter(parameter, group, chips, value);
            }
            TRIANGLE_CMD | FTRIANGLE_CMD => self.draw_triangle(),
            NOP_CMD => {
                if value & 1 != 0 {
                    self.pool.sync();
                    let counters = &self.pool.shared.counters;
                    for counter in [
                        &counters.pixels_in,
                        &counters.chroma_fail,
                        &counters.depth_fail,
                        &counters.alpha_fail,
                        &counters.pixels_out,
                    ] {
                        counter.store(0, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                if value & 2 != 0 {
                    self.triangles_out = 0;
                }
            }
            FASTFILL_CMD => self.submit(Shape::Clear),
            SWAP_BUFFER_CMD => self.swap(value),
            USER_INTR_CMD => self.user_interrupt(value),
            FBZ_COLOR_PATH..=COLOR1 => {
                if frame && self.registers[register] != value {
                    self.registers[register] = value;
                    self.state = None;
                }
            }
            FOG_TABLE..FOG_TABLE_END => {
                if frame {
                    let index = (register - FOG_TABLE) * 2;
                    let [d0, f0, d1, f1] = value.to_le_bytes();
                    self.fog_table[index] = [d0, f0];
                    self.fog_table[index + 1] = [d1, f1];
                    self.state = None;
                }
            }
            _ if self.v3.is_some()
                && !(SETUP_MODE..=BEGIN_TRI_CMD).contains(&register)
                && register < TEXTURE_MODE =>
            {
                if frame {
                    self.set_avenger_register(register, value);
                }
            }
            CLUT_DATA => self.video.set_gamma(value),
            TEXTURE_MODE.. => {
                for index in 0..self.tmus.len() {
                    if chips & 2 << index != 0 {
                        self.set_texture_register(index, register, value);
                    }
                }
            }
            _ if !self.voodoo2() => {}
            SETUP_MODE..=BEGIN_TRI_CMD => self.set_setup(register, value),
            BLT_SRC_BASE..=BLT_DATA => self.set_blitter(register, value),
            _ => {}
        }
    }

    fn set_vertex(&mut self, index: usize, value: i32) {
        // 12 integer bits with sign
        let value = value << 16 >> 16;
        if index.is_multiple_of(2) {
            self.triangle.x[index / 2] = value;
        } else {
            self.triangle.y[index / 2] = value;
        }
    }

    /// Set a start value (group 0) or a change with X or Y of red, green,
    /// blue, Z, alpha, S, T or W
    fn set_parameter(&mut self, parameter: usize, group: usize, chips: u32, value: i64) {
        let store = |gradient: &mut Gradient| {
            *match group {
                0 => &mut gradient.start,
                1 => &mut gradient.dx,
                _ => &mut gradient.dy,
            } = value;
        };
        let triangle = &mut self.triangle;
        if chips & 1 != 0 {
            match parameter {
                0..=2 => store(&mut triangle.color[parameter + 1]),
                3 => store(&mut triangle.z),
                4 => store(&mut triangle.color[0]),
                7 => store(&mut triangle.w),
                _ => {}
            }
        }
        if parameter >= 5 {
            for (index, gradients) in triangle.texture.iter_mut().enumerate() {
                if chips & 2 << index != 0 {
                    store(&mut gradients[parameter - 5]);
                }
            }
        }
    }

    fn set_texture_register(&mut self, index: usize, register: usize, value: u32) {
        let tmu = &mut self.tmus[index];
        let registers = &mut tmu.registers;
        let place = match register {
            TEXTURE_MODE => {
                // Format and table select the colors
                tmu.colors_changed |= (registers.texture_mode ^ value) & 0xF20 != 0;
                &mut registers.texture_mode
            }
            TEXTURE_LOD => &mut registers.lod,
            TEXTURE_DETAIL => &mut registers.detail,
            TEXTURE_BASE..TREX_INIT0 => &mut registers.base[register - TEXTURE_BASE],
            TREX_INIT0 => &mut registers.init[0],
            TREX_INIT1 => &mut registers.init[1],
            NCC_TABLE..NCC_TABLE_END => {
                let entry = register - NCC_TABLE;
                if (4..12).contains(&entry) && value & 1 << 31 != 0 {
                    let color = (value >> 23 & 0xFE) as usize | entry & 1;
                    let old = &mut tmu.palette[color];
                    if *old != value & 0xFF_FFFF {
                        *old = value & 0xFF_FFFF;
                        tmu.colors_changed = true;
                        self.state = None;
                    }
                    return;
                }
                tmu.colors_changed = true;
                &mut registers.ncc[entry / 12][entry % 12]
            }
            _ => return,
        };
        if *place != value {
            *place = value;
            self.state = None;
        }
    }

    // Drawing

    /// Number of buffers for color
    fn color_buffers(&self) -> usize {
        let three = if self.voodoo2() {
            self.registers[FBI_INIT5] >> 9 & 3 != 0
        } else {
            self.registers[FBI_INIT2] & 1 << 4 != 0
        };
        2 + usize::from(three)
    }

    /// Pixels from one line to the next
    fn pitch(&self) -> usize {
        let init1 = self.registers[FBI_INIT1];
        if self.voodoo2() {
            let tiles = (init1 >> 24 & 1) << 5
                | (init1 >> 4 & 15) << 1
                | self.registers[FBI_INIT6] >> 30 & 1;
            tiles as usize * 32
        } else {
            (init1 >> 4 & 15) as usize * 64
        }
    }

    /// Buffer 0 to 2 for color, 3 for depth
    fn buffer(&self, index: usize) -> Option<Surface> {
        if self.v3.is_some() {
            let first = if index == 3 {
                AUX_ADDRESS
            } else {
                COLOR_ADDRESS
            };
            return Some(self.surface(first));
        }
        let size = (self.registers[FBI_INIT2] >> 11 & 0x1FF) as usize * 2048;
        let base = match index {
            0..=2 => Some(size * index),
            // Three buffers without the fourth leave none for depth
            _ if self.voodoo2() && self.registers[FBI_INIT5] >> 9 & 3 == 1 => None,
            _ => Some(size * self.color_buffers()),
        };
        Some(Surface {
            base: base?,
            pitch: self.pitch(),
            tiled: false,
        })
    }

    /// Color buffer by the two bits of fbzMode and lfbMode
    fn chosen_buffer(&self, selection: u32) -> Surface {
        let index = if selection & 1 == 0 {
            self.front
        } else {
            self.back
        };
        self.buffer(index).unwrap_or_default()
    }

    /// Line that is 0 when the origin is at the bottom
    fn y_origin(&self) -> i32 {
        match &self.v3 {
            Some(parts) => parts.y_origin(),
            None => (self.registers[FBI_INIT3] >> 22) as i32,
        }
    }

    fn state(&mut self) -> Arc<State> {
        if let Some(state) = &self.state {
            return state.clone();
        }
        let registers = &self.registers;
        let color = |value: u32| -> Argb { value.to_be_bytes().map(i32::from) };
        let pair = |value: u32| [(value >> 16 & 0xFFF) as i32, (value & 0xFFF) as i32];
        let [left, right] = pair(registers[CLIP_LEFT_RIGHT]);
        let [top, bottom] = pair(registers[CLIP_LOW_HIGH]);
        // Revision of the TMU, and the second one of the Voodoo2
        let config = match self.model {
            Model::Graphics => 0x11,
            _ => 0x8D1,
        };
        let is_avenger = self.v3.is_some();
        let mut samplers = Vec::new();
        for tmu in &mut self.tmus {
            if tmu.colors_changed {
                tmu.colors_changed = false;
                tmu.colors = Arc::new(tmu.registers.colors(&tmu.palette));
            }
            let config = match tmu.registers.init[1] >> 23 & 7 {
                3 if is_avenger => tmu.registers.init[1],
                4 if is_avenger => tmu.registers.base[0],
                _ => config,
            };
            samplers.push(Sampler::new(&tmu.registers, tmu.colors.clone(), config));
        }
        let state = Arc::new(State {
            color_path: registers[FBZ_COLOR_PATH],
            fog_mode: registers[FOG_MODE],
            alpha_mode: registers[ALPHA_MODE],
            fbz_mode: registers[FBZ_MODE],
            clip: [left, right, top, bottom],
            window: self.second_clip(),
            za_color: registers[ZA_COLOR],
            chroma_key: registers[CHROMA_KEY],
            chroma_range: if self.voodoo2() {
                registers[CHROMA_RANGE]
            } else {
                0
            },
            fog_color: color(registers[FOG_COLOR]),
            stipple: registers[STIPPLE],
            color0: color(registers[COLOR0]),
            color1: color(registers[COLOR1]),
            fog_table: self.fog_table,
            layout: Layout {
                color: self.chosen_buffer(registers[FBZ_MODE] >> 14),
                aux: self.buffer(3),
                lines: if is_avenger { 4096 } else { 1024 },
                y_origin: self.y_origin(),
            },
            samplers,
        });
        if is_avenger {
            self.claim_memory(&state);
        }
        self.state = Some(state.clone());
        state
    }

    /// The state for drawing in another color buffer than fbzMode says
    fn state_for(&mut self, buffer: Surface) -> Arc<State> {
        let state = self.state();
        if state.layout.color == buffer {
            return state;
        }
        if let Some((from, other)) = &self.other_state {
            if Arc::ptr_eq(from, &state) && other.layout.color == buffer {
                return other.clone();
            }
        }
        let other = Arc::new(State {
            layout: Layout {
                color: buffer,
                ..state.layout
            },
            ..(*state).clone()
        });
        self.other_state = Some((state, other.clone()));
        other
    }

    fn submit(&mut self, shape: Shape) {
        let state = self.state();
        self.pool.draw(state, shape);
    }

    fn draw_triangle(&mut self) {
        self.triangles_out = self.triangles_out.wrapping_add(1);
        let state = self.state();
        if !state.rotates_stipple() {
            self.submit(Shape::Triangle(Box::new(self.triangle)));
            return;
        }
        // The pattern moves on with each pixel, so that they need an order
        self.pool.sync();
        let shared = &self.pool.shared;
        let share = render::Share {
            index: 0,
            threads: 1,
        };
        let mut tally = Tally::default();
        let mut pattern = self.registers[STIPPLE];
        let rotating = Some(&mut pattern);
        if shared.texture.is_empty() {
            let textures = [&*shared.frame; 2];
            (self.triangle).draw(&state, shared, &textures, share, &mut tally, rotating);
        } else {
            let guards: Vec<_> = shared.texture.iter().map(|m| m.read().unwrap()).collect();
            let textures: Vec<&[u8]> = guards.iter().map(|memory| memory.as_slice()).collect();
            (self.triangle).draw(&state, shared, &textures, share, &mut tally, rotating);
        }
        tally.add_to(&shared.counters);
        #[cfg(feature = "gpu")]
        for surface in [Some(state.layout.color), state.layout.aux] {
            let lines = state.layout.lines as usize;
            shared
                .changed
                .mark_all(surface.map_or(0..0, |surface| surface.range(lines)));
        }
        self.registers[STIPPLE] = pattern;
    }

    fn write_texture(&mut self, offset: u32, value: u32) {
        let index = (offset >> 21 & 3) as usize;
        let Some(tmu) = self.tmus.get(index) else {
            return;
        };
        if self.v3.is_some() {
            let (address, value) = tmu.registers.port(offset & 0x1F_FFFF, value);
            self.pool.before_write(address / 2..address / 2 + 2);
            return self.pool.shared.set_dword(address, value);
        }
        self.pool.before_texture_write();
        let mut memory = self.pool.shared.texture[index].write().unwrap();
        let address = tmu.registers.download(&mut memory, offset, value);
        drop(memory);
        self.pool.texture_written(index, address);
    }

    // Linear frame buffer, section 9

    /// Whether pixels are written with 16 bits
    fn short_pixels(&self) -> bool {
        matches!(self.registers[LFB_MODE] & 15, 0..=3 | 15)
    }

    fn read_pixels(&mut self, offset: u32) -> u32 {
        self.drain();
        self.pool.sync();
        let mode = self.registers[LFB_MODE];
        // The lines of the Voodoo3 are twice as long.
        let (x, mut y) = match self.v3 {
            None => (offset >> 1 & 0x3FE, (offset >> 11 & 0x3FF) as i32),
            Some(_) => (offset >> 1 & 0x7FE, (offset >> 12 & 0xFFF) as i32),
        };
        let x = x as usize;
        if mode & 1 << 13 != 0 {
            y = self.y_origin() - y;
        }
        let base = match mode >> 6 & 3 {
            2 => self.buffer(3).unwrap_or_default(),
            selection => self.chosen_buffer(selection),
        };
        let address = if base.tiled {
            base.at(x as i32, y.max(0))
        } else {
            let line = y as isize * base.pitch as isize;
            (base.base + x).wrapping_add_signed(line)
        };
        let shared = &self.pool.shared;
        let value = u32::from(shared.load(address)) | u32::from(shared.load(address + 1)) << 16;
        reorder(value, mode & 1 << 16 != 0, mode & 1 << 15 != 0)
    }

    /// Write one pixel of 32 bits, or the halves given by `lanes`
    fn write_pixels(&mut self, offset: u32, value: u32, lanes: u32) {
        let mode = self.registers[LFB_MODE];
        let swizzle = mode & 1 << 12 != 0;
        let format = mode & 15;
        let short = self.short_pixels();
        let swap = mode & 1 << 11 != 0 && !matches!(format, 4 | 5);
        let value = reorder(value, swizzle, swap);
        if !short {
            let (x, y) = match self.v3 {
                None => (offset >> 2 & 0x3FF, offset >> 12 & 0x3FF),
                Some(_) => (offset >> 2 & 0x7FF, offset >> 13 & 0x7FF),
            };
            self.write_pixel(x as i32, y as i32, value);
            return;
        }
        let (x, y) = match self.v3 {
            None => (offset >> 1 & 0x3FE, offset >> 11 & 0x3FF),
            Some(_) => (offset >> 1 & 0x7FE, offset >> 12 & 0xFFF),
        };
        for half in 0..2 {
            let lane = half ^ u32::from(swizzle) ^ u32::from(swap);
            if lanes >> lane & 1 != 0 {
                self.write_pixel((x + half) as i32, y as i32, value >> (half * 16) & 0xFFFF);
            }
        }
    }

    fn write_pixel(&mut self, x: i32, y: i32, value: u32) {
        let state = self.state();
        let mode = self.registers[LFB_MODE];
        let (format, order) = (mode & 15, mode >> 9 & 3);
        // Constant values stand in for what the format does not have
        let mut depth = self.registers[ZA_COLOR] & 0xFFFF;
        let constant_alpha = (self.registers[ZA_COLOR] >> 24) as i32;
        let mut color = match format {
            4 | 5 => {
                let [a, b, c, d] = value.to_be_bytes().map(i32::from);
                let color = match order {
                    0 => [a, b, c, d],
                    1 => [a, d, c, b],
                    2 => [d, a, b, c],
                    _ => [d, c, b, a],
                };
                [
                    if format == 5 {
                        color[0]
                    } else {
                        constant_alpha
                    },
                    color[1],
                    color[2],
                    color[3],
                ]
            }
            15 => {
                depth = value;
                self.registers[COLOR1].to_be_bytes().map(i32::from)
            }
            _ => {
                if format >= 12 {
                    depth = value >> 16;
                }
                let five = |shift: u32| {
                    let v = (value >> shift & 31) as i32;
                    v << 3 | v >> 2
                };
                let [_, mut r, g, mut b] = match (format & 3, order >> 1) {
                    (0, _) => render::expanded(value as u16),
                    (_, 0) => [0, five(10), five(5), five(0)],
                    _ => [0, five(11), five(6), five(1)],
                };
                if order & 1 != 0 {
                    (r, b) = (b, r);
                }
                let bit = if order >> 1 == 0 { 15 } else { 0 };
                let alpha = match format & 3 {
                    2 => (value >> bit & 1) as i32 * 255,
                    _ => constant_alpha,
                };
                [alpha, r, g, b]
            }
        };
        let base = self.chosen_buffer(mode >> 4);

        if mode & 1 << 8 != 0 {
            // Through the pixel pipeline
            let state = self.state_for(base);
            let line = state.line(y);
            if state.clipped(x, line) || line < 0 {
                return;
            }
            if state.rotates_stipple() {
                let hidden = self.registers[STIPPLE] >> 31 == 0;
                self.registers[STIPPLE] = self.registers[STIPPLE].rotate_left(1);
                if hidden {
                    return;
                }
            } else if state.stippled(x, y) {
                return;
            }
            let w = if mode & 1 << 14 != 0 {
                self.registers[ZA_COLOR] & 0xFFFF
            } else {
                depth
            };
            let pixel = render::Pixel {
                x,
                y,
                line,
                z: (depth << 12) as i32,
                w: i64::from(w) << 16,
            };
            self.pool.pixel(state, pixel, color);
            return;
        }

        let line = if mode & 1 << 13 != 0 {
            state.layout.y_origin - y
        } else {
            y
        };
        if line < 0 {
            return;
        }
        // Pixels beyond the pitch are on the next line, or in the next row of tiles.
        let next = if base.tiled { 32 } else { 1 };
        let owner = line + x / (base.width() as i32).max(1) * next;
        let mut store = |buffer: Surface, value: u16| {
            let store = render::Store {
                line: owner,
                address: buffer.at(x, line),
                value,
            };
            self.pool.store(base.base, store);
        };
        if format != 15 {
            if !state.dithers() && format & 3 == 0 && format != 4 && order & 1 == 0 {
                // Keep all bits of a pixel in the format of the buffer
                store(base, value as u16);
            } else {
                store(base, state.pixel(color, x, y));
            }
        }
        let Some(aux) = state.layout.aux else {
            return;
        };
        let planes = state.has_alpha_planes();
        if planes && matches!(format, 2 | 5 | 14) {
            color[0] &= 0xFF;
            store(aux, color[0] as u16);
        } else if format >= 12 && !planes {
            store(aux, depth as u16);
        }
    }

    // Buffer swaps, section 5.25

    fn swap(&mut self, value: u32) {
        let buffer = self.state().layout.color.base;
        self.pool.submit_picture(buffer);
        if value & 1 == 0 {
            if value & 1 << 9 == 0 {
                self.flip();
            }
            self.swap_done();
            return;
        }
        if self.keeps_for_retrace(value) {
            return;
        }
        let triple = self.v3.is_none() && self.color_buffers() == 3 && value & 1 << 9 == 0;
        if triple && self.ready.is_none() {
            // Go on drawing in the third buffer
            self.ready = Some((self.back, value >> 1 & 0xFF));
            self.back = 3 - self.front - self.back;
            self.state = None;
            return;
        }
        self.blocked = Some(Block::Swap(value));
    }

    fn flip(&mut self) {
        if let Some(parts) = &mut self.v3 {
            parts.shown = self.registers[LEFT_OVERLAY];
            return;
        }
        std::mem::swap(&mut self.front, &mut self.back);
        self.state = None;
    }

    fn swap_done(&mut self) {
        self.swaps += 1;
        self.swaps_pending = self.swaps_pending.saturating_sub(1);
        self.video.swapped();
    }

    /// Show the buffer that triple buffering has ready
    fn show_ready(&mut self) {
        if let Some((buffer, _)) = self.ready.take() {
            match &mut self.v3 {
                Some(parts) => parts.shown = parts.next,
                None => self.front = buffer,
            }
            self.swap_done();
        }
    }

    /// Carry out the swap that holds up the commands, and what follows it
    fn finish_swap(&mut self) {
        let Some(Block::Swap(value)) = self.blocked.take() else {
            self.resume();
            return;
        };
        if self.ready.is_some() {
            // Both finished pictures wait: one is shown, the other is next
            self.show_ready();
            self.swap(value);
        } else {
            if value & 1 << 9 == 0 {
                self.flip();
            }
            self.swap_done();
        }
        self.resume();
    }

    /// Start of the vertical retrace
    fn retrace(&mut self) {
        self.vertical_interrupt();
        let retraces = self.video.retraces;
        if let Some(Block::Swap(value)) = self.blocked {
            let interval = self
                .ready
                .map_or(value >> 1 & 0xFF, |(_, interval)| interval);
            if retraces > interval {
                self.finish_swap();
            }
        } else if self.ready.is_some_and(|(_, interval)| retraces > interval) {
            self.show_ready();
        }
    }

    fn advance(&mut self, nanoseconds: u64) {
        for _ in 0..self.video.advance(nanoseconds) {
            self.video.retraces = self.video.retraces.saturating_add(1);
            self.retrace();
        }
    }

    // Interrupts, section 5.2

    fn interrupt(&self) -> bool {
        self.voodoo2()
            && match &self.v3 {
                Some(parts) => parts.interrupts_are_on(),
                None => self.init_enable & 1 << 20 != 0,
            }
            && self.registers[INTR_CTRL] >> 6 & 0x3F != 0
    }

    fn set_interrupts(&mut self, value: u32) {
        let old = self.registers[INTR_CTRL];
        // Causes are cleared by a 0; the tag is read-only
        let causes = old & value & 0xFC0;
        self.registers[INTR_CTRL] = value & 0x3F | causes | old & 0xF_F000;
        if causes & 1 << 11 == 0 && self.blocked == Some(Block::Interrupt) {
            self.blocked = None;
            self.resume();
        }
    }

    fn vertical_interrupt(&mut self) {
        let enabled = self.registers[INTR_CTRL] >> 2 & 3;
        self.registers[INTR_CTRL] |= enabled << 8;
    }

    fn user_interrupt(&mut self, value: u32) {
        if !self.voodoo2() || self.registers[INTR_CTRL] & 1 << 5 == 0 {
            return;
        }
        if value & 1 != 0 {
            let control = &mut self.registers[INTR_CTRL];
            *control = *control & !0xF_F000 | (value >> 2 & 0xFF) << 12 | 1 << 11;
        }
        if value & 2 != 0 && self.registers[INTR_CTRL] & 1 << 11 != 0 {
            self.blocked = Some(Block::Interrupt);
        }
    }
}
