//! VIC-II video chip (6567/8562 NTSC, 6569/8565 PAL), cycle by cycle
//!
//! Every clock cycle has two halves. In the first the VIC always owns the
//! bus: it reads graphics data, sprite pointers and data, or refreshes the
//! RAM. The second half belongs to the CPU unless the VIC needs it for
//! character pointers ("bad lines") or sprite data. Three cycles before such
//! an access the BA line falls, which stops the CPU at its next read.
//!
//! [`Vic::cycle`] does the work of one cycle and returns the state of the bus.
//! Pixels are produced eight at a time, but registers that change within a
//! cycle take effect at the pixel where they do on the real chip.
//!
//! # References
//!
//! - Christian Bauer, "The MOS 6567/6569 video controller (VIC-II) and its
//!   application in the Commodore 64"
//! - Test programs of the VICE project (`testprogs/VICII`)

use emu_core::serde_state::{big_array, blob};
use serde::{Deserialize, Serialize};

pub const FRAME_WIDTH: usize = 384;

/// The sixteen colors as measured by Philip "Pepto" Timmermann
pub const PALETTE: [u32; 16] = [
    0xFF000000, 0xFFFFFFFF, 0xFF68372B, 0xFF70A4B2, 0xFF6F3D86, 0xFF588D43, 0xFF352879, 0xFFB8C76F,
    0xFF6F4F25, 0xFF433900, 0xFF9A6759, 0xFF444444, 0xFF6C6C6C, 0xFF9AD284, 0xFF6C5EB5, 0xFF959595,
];

/// Chip variant
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Chip {
    /// PAL, NMOS
    #[default]
    Mos6569,
    /// PAL, HMOS-II
    Mos8565,
    /// NTSC, NMOS
    Mos6567,
    /// NTSC, HMOS-II
    Mos8562,
    /// NTSC, first revision with 64 cycles per line
    Mos6567R56A,
}

impl Chip {
    pub fn cycles_per_line(self) -> u8 {
        match self {
            Self::Mos6569 | Self::Mos8565 => 63,
            Self::Mos6567 | Self::Mos8562 => 65,
            Self::Mos6567R56A => 64,
        }
    }

    pub fn lines(self) -> u16 {
        match self {
            Self::Mos6569 | Self::Mos8565 => 312,
            Self::Mos6567 | Self::Mos8562 => 263,
            Self::Mos6567R56A => 262,
        }
    }

    pub fn is_pal(self) -> bool {
        matches!(self, Self::Mos6569 | Self::Mos8565)
    }

    /// The later chips are made in HMOS-II technology.
    pub fn is_hmos(self) -> bool {
        matches!(self, Self::Mos8562 | Self::Mos8565)
    }

    /// First visible raster line and number of visible lines
    pub fn visible_lines(self) -> (u16, usize) {
        if self.is_pal() {
            (16, 272)
        } else {
            (28, 247)
        }
    }
}

/// The VIC's view of the memory
pub trait VicMemory {
    /// Read from the 16 KB bank selected by CIA 2.
    fn read(&self, addr: u16) -> u8;
    /// Color RAM (4 bits)
    fn color(&self, index: u16) -> u8;
    /// What the CPU's data bus holds while the VIC does not own the bus yet
    fn open_bus(&self) -> u8;
}

/// State of the bus in the current cycle
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BusState {
    /// BA is low: the CPU has to stop at its next read
    pub ba_low: bool,
    /// Last byte the VIC read, which open addresses return
    pub data: u8,
}

const IRQ_RASTER: u8 = 0x01;
const IRQ_SPRITE_BACKGROUND: u8 = 0x02;
const IRQ_SPRITE_SPRITE: u8 = 0x04;
const IRQ_LIGHT_PEN: u8 = 0x08;

const CTRL1: usize = 0x11;
const RASTER: usize = 0x12;
const SPRITE_ENABLE: usize = 0x15;
const CTRL2: usize = 0x16;
const SPRITE_Y_EXPAND: usize = 0x17;
const MEMORY: usize = 0x18;
const IRQ_FLAGS: usize = 0x19;
const IRQ_MASK: usize = 0x1A;
const SPRITE_PRIORITY: usize = 0x1B;
const SPRITE_MULTICOLOR: usize = 0x1C;
const SPRITE_X_EXPAND: usize = 0x1D;
const SPRITE_SPRITE: usize = 0x1E;
const SPRITE_BACKGROUND: usize = 0x1F;
const BORDER_COLOR: usize = 0x20;
const BACKGROUND: usize = 0x21;
const SPRITE_MULTI0: usize = 0x25;
const SPRITE_MULTI1: usize = 0x26;
const SPRITE_COLOR: usize = 0x27;

const DEN: u8 = 0x10;
const BMM: u8 = 0x20;
const ECM: u8 = 0x40;
const RSEL: u8 = 0x08;
const MCM: u8 = 0x10;
const CSEL: u8 = 0x08;

/// Color index of a pixel's source, resolved to a color a little later
const SOURCE_BLACK: u8 = 0;

/// One sprite
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Sprite {
    pointer: u8,
    /// Data counter, and its value at the start of the line
    mc: u8,
    mc_base: u8,
    /// Vertical expansion flip-flop
    advance: bool,
    dma: bool,
    display: bool,
    /// 24 pixels read for the next display
    data: u32,
    /// Pixel sequencer
    shift: u32,
    pending: bool,
    active: bool,
    /// Expansion and multicolor flip-flops
    x_flop: bool,
    mc_flop: bool,
    /// Current two-bit pixel
    pixel: u8,
}

/// Work of a cycle, derived from the chip's line length
#[derive(Debug, Clone, Copy, Default)]
struct Slot {
    /// Sprite whose pointer (and first data byte) is read in this cycle
    pointer: Option<u8>,
    /// Sprite whose second and third data bytes are read
    data: Option<u8>,
    /// Sprites that need BA low in this cycle
    ba: u8,
}

/// VIC-II state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Vic {
    chip: Chip,
    #[serde(with = "big_array")]
    regs: [u8; 64],
    /// Registers one cycle ago, for changes within a cycle
    #[serde(with = "big_array")]
    old: [u8; 64],

    /// Cycle within the line, from 1
    cycle: u8,
    raster: u16,
    #[serde(skip)]
    slots: Vec<Slot>,

    /// The last line of the frame is over; line 0 starts in the next cycle
    last_line_done: bool,

    /// Raster compare result, whose rising edge is the interrupt
    raster_match: bool,
    irq_flags: u8,

    /// DEN was set in line $30
    bad_lines_enabled: bool,
    bad_line: bool,
    /// Cycles for which BA has been low
    ba_count: u8,

    /// Display state (as opposed to idle state)
    display: bool,
    /// Video counter and its value at the start of the row, row counter,
    /// column in the line buffer
    vc: u16,
    vc_base: u16,
    rc: u8,
    vmli: u8,
    refresh: u8,

    /// Character pointers and colors of the current row
    #[serde(with = "big_array")]
    matrix: [u8; 40],
    #[serde(with = "big_array")]
    colors: [u8; 40],

    /// Graphics fetched in this and the last cycle: data, matrix, color
    fetched: [(u8, u8, u8); 2],
    /// Graphics sequencer
    shift: u8,
    shift_matrix: u8,
    shift_color: u8,
    gfx_mc_flop: bool,
    gfx_pixel: u8,

    main_border: bool,
    vertical_border: bool,

    sprites: [Sprite; 8],
    sprite_sprite: u8,
    sprite_background: u8,
    /// Collision register that was read in the last cycle, and clears now
    clear_collision: u8,

    light_pen: (u8, u8),
    light_pen_line: bool,
    light_pen_triggered: bool,

    /// Last byte on the VIC's half of the bus
    phi1_data: u8,
    /// Color register written in the last cycle (the HMOS-II chips show a
    /// grey dot there)
    color_written: u8,

    frames: u64,
    #[serde(with = "blob")]
    frame: Vec<u8>,
}

impl Vic {
    pub fn new(chip: Chip) -> Self {
        let mut vic = Self {
            chip,
            regs: [0; 64],
            old: [0; 64],
            cycle: chip.cycles_per_line(),
            raster: chip.lines() - 1,
            slots: Vec::new(),
            last_line_done: false,
            raster_match: false,
            irq_flags: 0,
            bad_lines_enabled: false,
            bad_line: false,
            ba_count: 0,
            display: false,
            vc: 0,
            vc_base: 0,
            rc: 0,
            vmli: 0,
            refresh: 0xFF,
            matrix: [0; 40],
            colors: [0; 40],
            fetched: [(0, 0, 0); 2],
            shift: 0,
            shift_matrix: 0,
            shift_color: 0,
            gfx_mc_flop: false,
            gfx_pixel: 0,
            main_border: true,
            vertical_border: true,
            sprites: [Sprite {
                advance: true,
                ..Default::default()
            }; 8],
            sprite_sprite: 0,
            sprite_background: 0,
            clear_collision: 0,
            light_pen: (0, 0),
            light_pen_line: false,
            light_pen_triggered: false,
            phi1_data: 0xFF,
            color_written: 0,
            frames: 0,
            frame: vec![0; FRAME_WIDTH * chip.visible_lines().1],
        };
        vic.build_slots();
        vic
    }

    /// Rebuild what save states leave out.
    pub fn restore(&mut self) {
        self.build_slots();
        self.frame
            .resize(FRAME_WIDTH * self.chip.visible_lines().1, 0);
    }

    fn build_slots(&mut self) {
        let length = self.chip.cycles_per_line() as usize;
        self.slots = vec![Slot::default(); length + 1];
        for n in 0..8 {
            // Sprite 3 comes first in the line; 0 to 2 end the line before
            let first = (length + 2 * n - 6) % length;
            let slot = |offset: usize| (first + offset + length) % length + 1;
            self.slots[slot(0)].pointer = Some(n as u8);
            self.slots[slot(1)].data = Some(n as u8);
            for i in 0..5 {
                self.slots[(first + length + i - 3) % length + 1].ba |= 1 << n;
            }
        }
    }

    pub fn chip(&self) -> Chip {
        self.chip
    }

    /// Completed frames
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Color index of every pixel
    pub fn frame(&self) -> &[u8] {
        &self.frame
    }

    pub fn raster(&self) -> u16 {
        self.raster
    }

    pub fn line_cycle(&self) -> u8 {
        self.cycle
    }

    #[inline]
    pub fn irq_line(&self) -> bool {
        self.irq_flags & self.regs[IRQ_MASK] & 0x0F != 0
    }

    // --- Registers ---

    pub fn read(&mut self, reg: u8) -> u8 {
        let reg = reg as usize & 0x3F;
        let val = self.peek(reg as u8);
        if reg == SPRITE_SPRITE || reg == SPRITE_BACKGROUND {
            self.clear_collision = reg as u8;
        }
        val
    }

    /// Read a register without side effects.
    pub fn peek(&self, reg: u8) -> u8 {
        let reg = reg as usize & 0x3F;
        match reg {
            CTRL1 => self.regs[CTRL1] & 0x7F | (self.raster >> 1) as u8 & 0x80,
            RASTER => self.raster as u8,
            0x13 => self.light_pen.0,
            0x14 => self.light_pen.1,
            CTRL2 => self.regs[CTRL2] | 0xC0,
            MEMORY => self.regs[MEMORY] | 0x01,
            IRQ_FLAGS => self.irq_flags | 0x70 | (self.irq_line() as u8) << 7,
            IRQ_MASK => self.regs[IRQ_MASK] | 0xF0,
            SPRITE_SPRITE => self.sprite_sprite,
            SPRITE_BACKGROUND => self.sprite_background,
            BORDER_COLOR..=0x2E => self.regs[reg] | 0xF0,
            0x2F.. => 0xFF,
            _ => self.regs[reg],
        }
    }

    pub fn write(&mut self, reg: u8, val: u8) {
        let reg = reg as usize & 0x3F;
        match reg {
            IRQ_FLAGS => self.irq_flags &= !val,
            0x13 | 0x14 | SPRITE_SPRITE | SPRITE_BACKGROUND | 0x2F.. => {}
            BORDER_COLOR..=0x2E => {
                self.regs[reg] = val & 0x0F;
                self.color_written = reg as u8;
            }
            SPRITE_Y_EXPAND => {
                for (n, sprite) in self.sprites.iter_mut().enumerate() {
                    if val >> n & 1 == 0 && !sprite.advance {
                        if self.cycle == 15 {
                            // "Sprite crunch": the counter is being updated
                            sprite.mc = 0x2A & (sprite.mc_base & sprite.mc)
                                | 0x15 & (sprite.mc_base | sprite.mc);
                        }
                        sprite.advance = true;
                    }
                }
                self.regs[reg] = val;
            }
            _ => {
                self.regs[reg] = val;
                if reg == CTRL1 || reg == RASTER {
                    self.compare_raster();
                }
                if reg == CTRL1 {
                    self.update_bad_line();
                }
            }
        }
    }

    /// Registers as written, for the inspector
    pub fn registers(&self) -> [u8; 64] {
        std::array::from_fn(|i| self.peek(i as u8))
    }

    /// Level of the light pen input (low is active)
    pub fn set_light_pen(&mut self, low: bool) {
        if low && !self.light_pen_line {
            self.light_pen_line = true;
            self.trigger_light_pen();
        }
        self.light_pen_line = low;
    }

    fn trigger_light_pen(&mut self) {
        if self.light_pen_triggered {
            return;
        }
        self.light_pen_triggered = true;
        let x = self.x_at(self.cycle, 0) + 4;
        self.light_pen = ((x >> 1) as u8, self.raster as u8);
        self.irq_flags |= IRQ_LIGHT_PEN;
    }

    // --- Timing ---

    /// X coordinate of a pixel. It stands still for a cycle near the end of
    /// the lines of the 6567, which are longer than the counter's 512 values.
    #[inline]
    fn x_at(&self, cycle: u8, pixel: u16) -> u16 {
        let position = (cycle as u16 - 1) * 8 + pixel;
        match self.chip {
            Chip::Mos6569 | Chip::Mos8565 => (404 + position) % 504,
            Chip::Mos6567 | Chip::Mos8562 => {
                let position = if position >= 61 * 8 {
                    position - 8
                } else {
                    position
                };
                (412 + position) % 512
            }
            Chip::Mos6567R56A => (412 + position) % 512,
        }
    }

    fn compare_raster(&mut self) {
        let line = self.regs[RASTER] as u16 | (self.regs[CTRL1] as u16 & 0x80) << 1;
        let matched = line == self.raster;
        if matched && !self.raster_match {
            self.irq_flags |= IRQ_RASTER;
        }
        self.raster_match = matched;
    }

    fn update_bad_line(&mut self) {
        if self.raster == 0x30 && self.regs[CTRL1] & DEN != 0 {
            self.bad_lines_enabled = true;
        }
        self.bad_line = self.bad_lines_enabled
            && (0x30..=0xF7).contains(&self.raster)
            && self.raster as u8 & 7 == self.regs[CTRL1] & 7;
        if self.bad_line {
            self.display = true;
        }
    }

    /// One clock cycle. The CPU's access follows after it.
    #[inline]
    pub fn cycle<M: VicMemory>(&mut self, memory: &M) -> BusState {
        self.advance();
        let slot = self.slots[self.cycle as usize];
        self.phi1(memory, slot);
        self.draw_cycle();
        self.sprite_logic();

        let sprite_ba = self
            .sprites
            .iter()
            .enumerate()
            .any(|(n, sprite)| slot.ba >> n & 1 != 0 && sprite.dma);
        let matrix_ba = self.bad_line && (12..=54).contains(&self.cycle);
        let ba_low = sprite_ba || matrix_ba;
        self.ba_count = if ba_low {
            self.ba_count.saturating_add(1)
        } else {
            0
        };
        let data = self.phi1_data;
        self.phi2(memory, slot);

        self.old = self.regs;
        self.color_written = 0;
        BusState { ba_low, data }
    }

    /// Step the cycle and line counters.
    #[inline]
    fn advance(&mut self) {
        self.cycle += 1;
        if self.cycle > self.chip.cycles_per_line() {
            self.cycle = 1;
            // Line 0 starts one cycle late
            if self.raster + 1 < self.chip.lines() {
                self.raster += 1;
                self.compare_raster();
            } else {
                self.last_line_done = true;
            }
        } else if self.last_line_done {
            self.last_line_done = false;
            self.start_frame();
        }
        match self.clear_collision as usize {
            SPRITE_SPRITE => self.sprite_sprite = 0,
            SPRITE_BACKGROUND => self.sprite_background = 0,
            _ => {}
        }
        self.clear_collision = 0;
        self.update_bad_line();
    }

    fn start_frame(&mut self) {
        self.raster = 0;
        self.compare_raster();
        self.bad_lines_enabled = false;
        self.vc_base = 0;
        self.refresh = 0xFF;
        self.light_pen_triggered = false;
        if self.light_pen_line {
            self.trigger_light_pen();
        }
        self.frames += 1;
    }

    /// The VIC's half of the cycle
    #[inline]
    fn phi1<M: VicMemory>(&mut self, memory: &M, slot: Slot) {
        let ecm = self.regs[CTRL1] & ECM != 0;
        let idle = if ecm { 0x39FF } else { 0x3FFF };
        self.fetched[1] = self.fetched[0];
        self.fetched[0] = (0, 0, 0);

        if self.cycle == 14 {
            self.vc = self.vc_base;
            self.vmli = 0;
            if self.bad_line {
                self.rc = 0;
            }
        }
        if self.cycle == 58 {
            if self.rc == 7 {
                self.vc_base = self.vc;
                self.display = self.bad_line;
            }
            if self.display {
                self.rc = self.rc + 1 & 7;
            }
        }

        let addr = if let Some(n) = slot.pointer {
            self.matrix_base() | 0x3F8 | n as u16
        } else if let Some(n) = slot.data {
            let sprite = &self.sprites[n as usize];
            if sprite.dma {
                (sprite.pointer as u16) << 6 | sprite.mc as u16
            } else {
                idle
            }
        } else if (11..=15).contains(&self.cycle) {
            let addr = 0x3F00 | self.refresh as u16;
            self.refresh = self.refresh.wrapping_sub(1);
            addr
        } else if (16..=55).contains(&self.cycle) && self.display {
            self.graphics_address()
        } else {
            idle
        };
        let data = memory.read(addr);
        self.phi1_data = data;

        if let Some(n) = slot.pointer {
            self.sprites[n as usize].pointer = data;
        } else if let Some(n) = slot.data {
            let sprite = &mut self.sprites[n as usize];
            if sprite.dma {
                sprite.data = sprite.data & 0xFF00FF | (data as u32) << 8;
                sprite.mc = sprite.mc + 1 & 0x3F;
            }
        } else if (16..=55).contains(&self.cycle) {
            let column = self.vmli as usize;
            self.fetched[0] = if self.display {
                self.vc = self.vc + 1 & 0x3FF;
                self.vmli += 1;
                (data, self.matrix[column], self.colors[column])
            } else {
                (data, 0, 0)
            };
        }
    }

    fn matrix_base(&self) -> u16 {
        (self.regs[MEMORY] as u16 & 0xF0) << 6
    }

    fn graphics_address(&self) -> u16 {
        let base = (self.regs[MEMORY] as u16 & 0x0E) << 10;
        let ctrl = self.regs[CTRL1];
        let addr = if ctrl & BMM != 0 {
            base & 0x2000 | self.vc << 3
        } else {
            base | (self.matrix[self.vmli as usize] as u16) << 3
        } | self.rc as u16;
        if ctrl & ECM != 0 {
            addr & 0x39FF
        } else {
            addr
        }
    }

    /// The CPU's half of the cycle, if the VIC needs it
    #[inline]
    fn phi2<M: VicMemory>(&mut self, memory: &M, slot: Slot) {
        // The CPU leaves the bus three cycles after BA has fallen
        let owner = self.ba_count > 3;
        if let Some(n) = slot.pointer.or(slot.data) {
            let sprite = &mut self.sprites[n as usize];
            if sprite.dma {
                let data = if owner {
                    memory.read((sprite.pointer as u16) << 6 | sprite.mc as u16)
                } else {
                    0xFF
                } as u32;
                sprite.data = if slot.pointer.is_some() {
                    sprite.data & 0x00FFFF | data << 16
                } else {
                    sprite.pending = true;
                    sprite.data & 0xFFFF00 | data
                };
                sprite.mc = sprite.mc + 1 & 0x3F;
            }
        }
        if self.bad_line && (15..=54).contains(&self.cycle) && (self.vmli as usize) < 40 {
            let column = self.vmli as usize;
            if owner {
                self.matrix[column] = memory.read(self.matrix_base() | self.vc);
                self.colors[column] = memory.color(self.vc) & 0x0F;
            } else {
                self.matrix[column] = 0xFF;
                self.colors[column] = memory.open_bus() & 0x0F;
            }
        }
    }

    /// Sprite counters and flip-flops
    #[inline]
    fn sprite_logic(&mut self) {
        let enable = self.regs[SPRITE_ENABLE];
        let expand = self.regs[SPRITE_Y_EXPAND];
        let line = self.raster as u8;
        match self.cycle {
            16 => {
                for sprite in &mut self.sprites {
                    if sprite.advance {
                        sprite.mc_base = sprite.mc;
                        if sprite.mc_base == 63 {
                            sprite.dma = false;
                        }
                    }
                }
            }
            55 | 56 => {
                for n in 0..8 {
                    let sprite = &mut self.sprites[n];
                    if self.cycle == 56 && sprite.dma && expand >> n & 1 != 0 {
                        sprite.advance = !sprite.advance;
                    }
                    if enable >> n & 1 != 0 && self.regs[2 * n + 1] == line && !sprite.dma {
                        sprite.dma = true;
                        sprite.mc_base = 0;
                        sprite.advance = true;
                    }
                }
            }
            58 => {
                for n in 0..8 {
                    let sprite = &mut self.sprites[n];
                    sprite.mc = sprite.mc_base;
                    if !sprite.dma {
                        sprite.display = false;
                    } else if enable >> n & 1 != 0 && self.regs[2 * n + 1] == line {
                        sprite.display = true;
                    }
                }
            }
            _ => {}
        }
    }

    /// Produce the eight pixels of the cycle.
    fn draw_cycle(&mut self) {
        let first = (self.cycle as usize - 1) * 8;
        let (first_line, lines) = self.chip.visible_lines();
        let row = self.raster.wrapping_sub(first_line) as usize;
        // X coordinate 24 is pixel 124 of the line, and column 32 of the frame
        let visible = row < lines;

        let (top, bottom) = if self.regs[CTRL1] & RSEL != 0 {
            (51, 251)
        } else {
            (55, 247)
        };
        if self.raster == bottom {
            self.vertical_border = true;
        } else if self.raster == top && self.regs[CTRL1] & DEN != 0 {
            self.vertical_border = false;
        }

        let mut collisions = (0u8, 0u8);
        for i in 0..8usize {
            let x = self.x_at(self.cycle, i as u16);
            let color = self.draw_pixel(x, i, &mut collisions);
            if visible {
                let column = (first + i).wrapping_sub(92);
                if column < FRAME_WIDTH {
                    self.frame[row * FRAME_WIDTH + column] = color;
                }
            }
        }

        if collisions.0 != 0 {
            if self.sprite_sprite == 0 {
                self.irq_flags |= IRQ_SPRITE_SPRITE;
            }
            self.sprite_sprite |= collisions.0;
        }
        if collisions.1 != 0 {
            if self.sprite_background == 0 {
                self.irq_flags |= IRQ_SPRITE_BACKGROUND;
            }
            self.sprite_background |= collisions.1;
        }
    }

    #[inline]
    fn draw_pixel(&mut self, x: u16, i: usize, collisions: &mut (u8, u8)) -> u8 {
        // Border
        let (left, right) = if self.regs[CTRL2] & CSEL != 0 {
            (24, 344)
        } else {
            (31, 335)
        };
        if x == right {
            self.main_border = true;
        }
        if x == left && !self.vertical_border {
            self.main_border = false;
        }

        // Graphics sequencer
        let ctrl1 = self.regs[CTRL1];
        let ctrl2 = self.regs[CTRL2];
        if x as u8 & 7 == ctrl2 & 7 {
            let (data, matrix, color) = self.fetched[(i < 4) as usize];
            self.shift = if self.vertical_border { 0 } else { data };
            self.shift_matrix = matrix;
            self.shift_color = color;
            self.gfx_mc_flop = true;
        }
        let bitmap = ctrl1 & BMM != 0;
        let extended = ctrl1 & ECM != 0;
        let multicolor = ctrl2 & MCM != 0;
        if multicolor && (bitmap || self.shift_color & 8 != 0) {
            if self.gfx_mc_flop {
                self.gfx_pixel = self.shift >> 6;
            }
        } else {
            self.gfx_pixel = (self.shift >> 7) * 3;
        }
        self.gfx_mc_flop = !self.gfx_mc_flop;
        self.shift <<= 1;
        let foreground = self.gfx_pixel & 2 != 0;

        // Sprites
        let (mut sprites, mut top) = (0u8, None);
        for n in 0..8 {
            let sprite = &mut self.sprites[n];
            if !sprite.display && !sprite.active {
                continue;
            }
            let position =
                self.regs[2 * n] as u16 | (self.regs[0x10] as u16 >> n & 1) << 8;
            if x == position && !sprite.active && sprite.pending {
                sprite.active = true;
                sprite.pending = false;
                sprite.shift = sprite.data;
                sprite.x_flop = false;
                sprite.mc_flop = false;
            }
            if !sprite.active {
                continue;
            }
            if !sprite.x_flop {
                if self.regs[SPRITE_MULTICOLOR] >> n & 1 != 0 {
                    if !sprite.mc_flop {
                        sprite.pixel = (sprite.shift >> 22) as u8 & 3;
                    }
                    sprite.mc_flop = !sprite.mc_flop;
                } else {
                    sprite.pixel = (sprite.shift >> 22) as u8 & 2;
                    sprite.mc_flop = false;
                }
                sprite.shift = sprite.shift << 1 & 0xFFFFFF;
            }
            if sprite.pixel != 0 {
                sprites |= 1 << n;
                if top.is_none() {
                    top = Some(n);
                }
            }
            sprite.x_flop = !sprite.x_flop && self.regs[SPRITE_X_EXPAND] >> n & 1 != 0;
            if sprite.shift == 0 && sprite.pixel == 0 {
                sprite.active = false;
            }
        }
        if sprites & sprites.wrapping_sub(1) != 0 {
            collisions.0 |= sprites;
        }
        if foreground {
            collisions.1 |= sprites;
        }

        // Priorities and colors
        if self.main_border {
            return self.regs[BORDER_COLOR];
        }
        if let Some(n) = top {
            if !foreground || self.regs[SPRITE_PRIORITY] >> n & 1 == 0 {
                return self.regs[match self.sprites[n].pixel {
                    1 => SPRITE_MULTI0,
                    2 => SPRITE_COLOR + n,
                    _ => SPRITE_MULTI1,
                }];
            }
        }
        let (matrix, color) = (self.shift_matrix, self.shift_color);
        match (extended, bitmap, multicolor) {
            (false, false, false) | (true, false, false) | (false, false, true) => {
                match self.gfx_pixel {
                    0 if extended => self.regs[BACKGROUND + (matrix >> 6) as usize],
                    0 => self.regs[BACKGROUND],
                    1 => self.regs[BACKGROUND + 1],
                    2 => self.regs[BACKGROUND + 2],
                    _ if multicolor => color & 7,
                    _ => color,
                }
            }
            (false, true, false) => {
                if self.gfx_pixel != 0 {
                    matrix >> 4
                } else {
                    matrix & 0x0F
                }
            }
            (false, true, true) => match self.gfx_pixel {
                0 => self.regs[BACKGROUND],
                1 => matrix >> 4,
                2 => matrix & 0x0F,
                _ => color,
            },
            _ => SOURCE_BLACK,
        }
    }
}
