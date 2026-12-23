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
    /// Whether the character ROM answers at an address
    fn is_character_rom(&self, addr: u16) -> bool;
    /// Color RAM (4 bits)
    fn color(&self, index: u16) -> u8;
    /// What the CPU's data bus holds while the VIC does not own the bus yet
    fn open_bus(&self) -> u8;
}

impl Sprite {
    fn address(&self) -> u16 {
        (self.pointer as u16) << 6 | self.mc as u16
    }
}

/// State of the bus in the current cycle
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BusState {
    /// BA is low: the CPU has to stop at its next read
    pub ba_low: bool,
    /// BA has fallen so late in this cycle that other devices in the
    /// expansion port miss it. That happens when a sprite is switched on in
    /// the cycle that is the first to take the bus for it.
    pub ba_late: bool,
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

/// Marks a pixel source as the number of a color register. Other sources are
/// colors.
const FROM_REGISTER: u8 = 0x80;

/// One sprite's data counters and pixels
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
    /// Pixel sequencer, and the two bits it shows
    shift: u32,
    pixel: u8,
}

/// Flip-flops of the sprite sequencers and the registers they work with, one
/// bit for each sprite
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct SpriteSequencers {
    /// Shown in this line once the X coordinate matches
    pending: u8,
    active: u8,
    /// Stopped while new data is read
    halted: u8,
    /// Set when the sequencer moves on with the next pixel
    expand_flop: u8,
    multicolor_flop: u8,
    priority: u8,
    expand: u8,
    multicolor: u8,
}

/// The pixel sequencer of the background graphics
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Graphics {
    /// Data, matrix and color on their way to the sequencer
    pipeline: [(u8, u8, u8); 2],
    scroll: u8,
    column: u8,

    shift: u8,
    matrix: u8,
    color: u8,
    multicolor_flop: bool,
    pixel: u8,

    /// Mode bits of $D011 as the sequencer sees them
    mode: u8,
    /// Multicolor mode where colors are selected, and where bits are shifted
    multicolor: bool,
    multicolor_shift: bool,
}

impl Graphics {
    /// Take the next character.
    fn load(&mut self) {
        (self.shift, self.matrix, self.color) = self.pipeline[1];
        self.multicolor_flop = true;
    }

    /// Sources of the colors for the four values of a pixel. Without
    /// multicolor 0 and 1 are the same.
    #[inline]
    fn palette(&self) -> [u8; 4] {
        const COLOR: u8 = FROM_REGISTER | BACKGROUND as u8;
        let (high, low) = (self.matrix >> 4, self.matrix & 0x0F);
        let extended = self.mode & ECM != 0;
        match (extended, self.mode & BMM != 0, self.multicolor) {
            (true, false, false) => {
                let background = COLOR + (self.matrix >> 6);
                [background, background, self.color, self.color]
            }
            (true, ..) => [0; 4],
            (_, true, false) => [low, low, high, high],
            (_, false, false) => [COLOR, COLOR, self.color, self.color],
            (_, true, true) => [COLOR, high, low, self.color],
            (_, false, true) => [COLOR, COLOR + 1, COLOR + 2, self.color & 7],
        }
    }

    /// Produce the next pixels without a change of mode. Returns the
    /// foreground pixels, first in bit 0.
    #[inline]
    fn draw(&mut self, pixels: &mut [u8]) -> u8 {
        let palette = self.palette();
        if self.shift == 0 && self.pixel == 0 {
            pixels.fill(palette[0]);
            self.multicolor_flop ^= pixels.len() & 1 != 0;
            return 0;
        }
        let pairs = self.mode & BMM != 0 || self.color & 8 != 0;
        let mut foreground = 0;
        for (i, pixel) in pixels.iter_mut().enumerate() {
            if !(pairs && self.multicolor_shift) {
                self.pixel = (self.shift >> 7) * (3 - pairs as u8);
            } else if self.multicolor_flop {
                self.pixel = self.shift >> 6;
            }
            self.multicolor_flop = !self.multicolor_flop;
            self.shift <<= 1;
            foreground |= (self.pixel >> 1) << i;
            *pixel = palette[self.pixel as usize & 3];
        }
        foreground
    }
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

    graphics: Graphics,
    /// Data of the last graphics access
    graphics_data: u8,

    /// Pixels on their way to the color registers
    pixels: [u8; 8],

    main_border: bool,
    vertical_border: bool,
    /// Vertical border from the next line on
    next_vertical_border: bool,
    /// Main border at the end of the last eight pixels
    border: bool,

    sprites: [Sprite; 8],
    sequencers: SpriteSequencers,
    sprite_sprite: u8,
    sprite_background: u8,
    /// Collision register that was read in the last cycle, and clears now
    clear_collision: u8,

    light_pen: (u8, u8),
    light_pen_line: bool,
    light_pen_triggered: bool,
    /// The input went low in the last cycle
    light_pen_pending: bool,

    /// Last byte on the VIC's half of the bus
    phi1_data: u8,
    /// Color register written in the last cycle
    color_written: u8,
    /// Color register that changes at the start of the next pixels
    color_changed: u8,
    /// Value of the CPU's register access in this cycle
    register_bus: u8,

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
            graphics: Graphics::default(),
            graphics_data: 0,
            pixels: [0; 8],
            main_border: true,
            vertical_border: true,
            next_vertical_border: true,
            border: true,
            sprites: [Sprite {
                advance: true,
                ..Default::default()
            }; 8],
            sequencers: SpriteSequencers::default(),
            sprite_sprite: 0,
            sprite_background: 0,
            clear_collision: 0,
            light_pen: (0, 0),
            light_pen_line: false,
            light_pen_triggered: false,
            light_pen_pending: false,
            phi1_data: 0xFF,
            color_written: 0,
            color_changed: 0,
            register_bus: 0xFF,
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
            // Sprite 0 is read in cycle 58 (PAL) or 59, and the others follow
            let first = (if self.chip.is_pal() { 57 } else { 58 } + 2 * n) % length;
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
        self.register_bus = val;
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
        self.register_bus = val;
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
            _ => self.regs[reg] = val,
        }
    }

    /// Registers as written, for the inspector
    pub fn registers(&self) -> [u8; 64] {
        std::array::from_fn(|i| self.peek(i as u8))
    }

    /// Level of the light pen input (low is active)
    pub fn set_light_pen(&mut self, low: bool) {
        self.light_pen_pending |= low && !self.light_pen_line;
        self.light_pen_line = low;
    }

    fn trigger_light_pen(&mut self, x: u8) {
        if self.light_pen_triggered {
            return;
        }
        self.light_pen_triggered = true;
        // The last line does not count, except for its first cycle
        if self.raster + 1 < self.chip.lines() || self.cycle == 1 {
            self.light_pen = (x, self.raster as u8);
            self.irq_flags |= IRQ_LIGHT_PEN;
        }
    }

    // --- Timing ---

    /// X coordinate at the start of a cycle, rounded down to a multiple of
    /// eight. It stands still for a cycle near the end of the lines of the
    /// 6567, which are longer than the counter's 512 values.
    #[inline]
    fn x_at(&self, cycle: u8) -> u16 {
        let position = (cycle as u16 - 1) * 8;
        match self.chip {
            Chip::Mos6569 | Chip::Mos8565 => (400 + position) % 504,
            Chip::Mos6567 | Chip::Mos8562 if cycle > 62 => 400 + position,
            _ => (408 + position) % 512,
        }
    }

    /// The cycle before this one. The sequencers are that much behind.
    #[inline]
    fn last_cycle(&self) -> u8 {
        if self.cycle > 1 {
            self.cycle - 1
        } else {
            self.chip.cycles_per_line()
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
        self.read_sprite_phi2(memory);

        self.cycle += 1;
        if self.cycle > self.chip.cycles_per_line() {
            self.cycle = 1;
        }
        let slot = self.slots[self.cycle as usize];
        self.phi1(memory, slot);
        self.update_main_border();
        self.draw_cycle();

        self.advance_line();
        self.compare_raster();
        self.update_vertical_border();
        let started = self.sprite_logic();
        self.update_bad_line();
        self.update_counters();

        let sprite_ba = slot.ba != 0
            && self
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
        self.read_matrix(memory);

        if self.light_pen_pending {
            self.light_pen_pending = false;
            let delay = if self.chip.is_hmos() { 1 } else { 2 };
            self.trigger_light_pen((self.x_at(self.cycle) >> 1) as u8 + delay);
        }
        self.old = self.regs;
        self.color_changed = self.color_written;
        self.color_written = 0;
        self.register_bus = 0xFF;
        BusState {
            ba_low,
            ba_late: ba_low && !matrix_ba && started & slot.ba != 0,
            data: self.phi1_data,
        }
    }

    /// Step the line counter. Line 0 starts one cycle late.
    #[inline]
    fn advance_line(&mut self) {
        if self.cycle == 1 {
            if self.raster == 0x30 && self.regs[CTRL1] & DEN != 0 {
                self.bad_lines_enabled = true;
            }
            if self.raster + 1 < self.chip.lines() {
                self.raster += 1;
                let (first, lines) = self.chip.visible_lines();
                if self.raster == (first + lines as u16) % self.chip.lines() {
                    self.frames += 1;
                }
            } else {
                self.last_line_done = true;
            }
        } else if self.last_line_done {
            self.last_line_done = false;
            self.raster = 0;
            self.bad_lines_enabled = false;
            self.vc_base = 0;
            self.vc = 0;
            self.refresh = 0xFF;
            self.light_pen_triggered = false;
            if self.light_pen_line {
                let x = if self.chip.is_pal() { 0xD1 } else { 0xD5 };
                self.trigger_light_pen(x);
            }
        }
    }

    /// Video counter and row counter
    #[inline]
    fn update_counters(&mut self) {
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
                self.rc = (self.rc + 1) & 7;
            }
        }
    }

    /// The VIC's half of the cycle
    #[inline]
    fn phi1<M: VicMemory>(&mut self, memory: &M, slot: Slot) {
        const IDLE: u16 = 0x3FFF;
        let addr = if let Some(n) = slot.pointer {
            self.matrix_base() | 0x3F8 | n as u16
        } else if let Some(n) = slot.data {
            let sprite = &self.sprites[n as usize];
            if sprite.dma {
                sprite.address()
            } else {
                IDLE
            }
        } else if (11..=15).contains(&self.cycle) {
            let addr = 0x3F00 | self.refresh as u16;
            self.refresh = self.refresh.wrapping_sub(1);
            addr
        } else if (16..=55).contains(&self.cycle) {
            self.graphics_address(memory)
        } else {
            IDLE
        };
        let data = memory.read(addr);
        self.phi1_data = data;

        if let Some(n) = slot.pointer {
            self.sprites[n as usize].pointer = data;
        } else if let Some(n) = slot.data {
            let sprite = &mut self.sprites[n as usize];
            sprite.data = sprite.data & 0xFF00FF | (data as u32) << 8;
            if sprite.dma {
                sprite.mc = (sprite.mc + 1) & 0x3F;
            }
        } else if (16..=55).contains(&self.cycle) {
            self.graphics_data = data;
            if self.display {
                self.vc = (self.vc + 1) & 0x3FF;
                self.vmli += 1;
            }
        }
    }

    fn matrix_base(&self) -> u16 {
        (self.regs[MEMORY] as u16 & 0xF0) << 6
    }

    fn graphics_address<M: VicMemory>(&self, memory: &M) -> u16 {
        // The later chips notice a new mode one cycle later
        let (new, old) = (self.regs[CTRL1], self.old[CTRL1]);
        if self.chip.is_hmos() {
            return self.graphics_address_in_mode(old);
        }
        if self.display && (new ^ old) & BMM != 0 {
            let from = self.graphics_address_in_mode(old);
            let to = self.graphics_address_in_mode(new);
            if !memory.is_character_rom(from) && memory.is_character_rom(to) {
                // The RAM has latched the row address of the old mode, which
                // the ROM then sees with the new column address.
                return from & 0x00FF | to & 0x3F00;
            }
        }
        self.graphics_address_in_mode(new | old & BMM)
    }

    fn graphics_address_in_mode(&self, ctrl: u8) -> u16 {
        let base = (self.regs[MEMORY] as u16 & 0x0E) << 10;
        let addr = if !self.display {
            0x3FFF
        } else if ctrl & BMM != 0 {
            base & 0x2000 | self.vc << 3 | self.rc as u16
        } else {
            base | (self.matrix[self.vmli as usize] as u16) << 3 | self.rc as u16
        };
        if ctrl & ECM != 0 {
            addr & 0x39FF
        } else {
            addr
        }
    }

    /// Whether the CPU has left its half of the cycle to the VIC. It does so
    /// three cycles after BA has fallen.
    #[inline]
    fn owns_phi2(&self) -> bool {
        self.ba_count > 3
    }

    /// Character pointers and colors
    #[inline]
    fn read_matrix<M: VicMemory>(&mut self, memory: &M) {
        if !self.bad_line || !(15..=54).contains(&self.cycle) {
            return;
        }
        let column = self.vmli as usize;
        if self.owns_phi2() {
            self.matrix[column] = memory.read(self.matrix_base() | self.vc);
            self.colors[column] = memory.color(self.vc) & 0x0F;
        } else {
            self.matrix[column] = 0xFF;
            self.colors[column] = memory.open_bus() & 0x0F;
        }
    }

    /// The sprite data that is read in the CPU's half of the cycle, after the
    /// CPU's access if there was one
    #[inline]
    fn read_sprite_phi2<M: VicMemory>(&mut self, memory: &M) {
        let slot = self.slots[self.cycle as usize];
        let Some(n) = slot.pointer.or(slot.data) else {
            return;
        };
        let owner = self.owns_phi2();
        let sprite = &mut self.sprites[n as usize];
        let mut data = self.register_bus as u32;
        if sprite.dma {
            if owner {
                data = memory.read(sprite.address()) as u32;
            }
            sprite.mc = (sprite.mc + 1) & 0x3F;
        }
        sprite.data = if slot.pointer.is_some() {
            sprite.data & 0x00FFFF | data << 16
        } else {
            sprite.data & 0xFFFF00 | data
        };
    }

    /// Cycle in which the sprites' display is switched on and off
    #[inline]
    fn sprite_display_cycle(&self) -> u8 {
        match self.chip {
            Chip::Mos6567 | Chip::Mos8562 => 59,
            _ => 58,
        }
    }

    /// Sprite counters and flip-flops. Returns the sprites that are switched
    /// on, one bit each.
    #[inline]
    fn sprite_logic(&mut self) -> u8 {
        if self.cycle == 16 {
            for sprite in &mut self.sprites {
                if sprite.advance {
                    sprite.mc_base = sprite.mc;
                    if sprite.mc_base == 63 {
                        sprite.dma = false;
                    }
                }
            }
            return 0;
        }
        if !(55..=59).contains(&self.cycle) {
            return 0;
        }
        let mut started = 0;
        let enable = self.regs[SPRITE_ENABLE];
        let line = self.raster as u8;
        // The first of two cycles
        let dma_check = if self.chip.is_pal() { 55 } else { 56 };
        let display_check = self.sprite_display_cycle();
        for n in 0..8 {
            let sprite = &mut self.sprites[n];
            let matched = enable >> n & 1 != 0 && self.regs[2 * n + 1] == line;
            if (dma_check..dma_check + 2).contains(&self.cycle) && matched && !sprite.dma {
                sprite.dma = true;
                started |= 1 << n;
                sprite.mc_base = 0;
                sprite.advance = true;
            }
            if self.cycle == 56 && sprite.dma && self.regs[SPRITE_Y_EXPAND] >> n & 1 != 0 {
                sprite.advance = !sprite.advance;
            }
            if self.cycle == display_check {
                sprite.mc = sprite.mc_base;
                sprite.display = sprite.dma && (sprite.display || matched);
            }
        }
        started
    }

    // --- Border ---

    #[inline]
    fn update_vertical_border(&mut self) {
        let ctrl1 = self.regs[CTRL1];
        let (top, bottom) = if ctrl1 & RSEL != 0 {
            (51, 251)
        } else {
            (55, 247)
        };
        if self.raster == top && ctrl1 & DEN != 0 {
            self.vertical_border = false;
            self.next_vertical_border = false;
        }
        if self.raster == bottom {
            self.next_vertical_border = true;
        }
        if self.cycle == 1 {
            self.vertical_border = self.next_vertical_border;
        }
    }

    #[inline]
    fn update_main_border(&mut self) {
        let wide = self.regs[CTRL2] & CSEL != 0;
        let (left, right) = if wide { (17, 57) } else { (18, 56) };
        if self.cycle == left {
            let bottom = if self.regs[CTRL1] & RSEL != 0 {
                251
            } else {
                247
            };
            self.next_vertical_border |= self.raster == bottom;
            self.vertical_border = self.next_vertical_border;
            self.main_border &= self.vertical_border;
        } else if self.cycle == right {
            self.main_border = true;
        }
    }

    // --- Pixels ---

    /// Produce the eight pixels of the cycle.
    #[inline]
    fn draw_cycle(&mut self) {
        let mut pixels = [0u8; 8];
        let foreground = self.draw_graphics(&mut pixels);
        self.draw_sprites(&mut pixels, foreground);
        self.draw_border(&mut pixels);
        if !self.chip.is_hmos() {
            // The first pixel is just too early for a new color
            pixels[0] = self.resolve(pixels[0]);
        }
        let pixels = std::mem::replace(&mut self.pixels, pixels);

        // X coordinate 24 leaves the color registers in cycle 19
        let column = (self.cycle as usize * 8).wrapping_sub(15 * 8);
        if column >= FRAME_WIDTH {
            return;
        }
        let (first_line, lines) = self.chip.visible_lines();
        // The visible part of an NTSC frame ends in the lines after line 0
        let row = if self.raster >= first_line {
            self.raster - first_line
        } else {
            self.raster + self.chip.lines() - first_line
        } as usize;
        if row >= lines {
            return;
        }
        let start = row * FRAME_WIDTH + column;
        let colors = pixels.map(|source| self.resolve(source));
        self.frame[start..start + 8].copy_from_slice(&colors);
        if self.chip.is_hmos() && pixels[0] == FROM_REGISTER | self.color_changed {
            // These chips show a grey dot when a color changes
            self.frame[start] = 15;
        }
    }

    /// Turn the source of a pixel into a color. The color registers are the
    /// last stage of the pixel pipeline.
    #[inline]
    fn resolve(&self, source: u8) -> u8 {
        if source & FROM_REGISTER == 0 {
            source
        } else {
            self.old[source as usize & 0x3F]
        }
    }

    /// Graphics sequencer. Returns the foreground pixels, first in bit 0.
    #[inline]
    fn draw_graphics(&mut self, pixels: &mut [u8; 8]) -> u8 {
        let g = &mut self.graphics;
        let mode = self.regs[CTRL1] & (BMM | ECM);
        let multicolor = self.regs[CTRL2] & MCM != 0;
        let mut foreground;
        if (g.mode, g.multicolor, g.multicolor_shift) == (mode, multicolor, multicolor) {
            let scroll = g.scroll as usize & 7;
            let (first, last) = pixels.split_at_mut(scroll);
            foreground = g.draw(first);
            g.load();
            foreground |= g.draw(last) << scroll;
        } else {
            foreground = 0;
            for (i, pixel) in pixels.chunks_mut(1).enumerate() {
                // New modes arrive within the character
                if i == 4 {
                    g.multicolor = multicolor;
                    if !self.chip.is_hmos() {
                        g.mode |= mode;
                    }
                } else if i == 6 && !self.chip.is_hmos() {
                    g.mode = mode;
                } else if i == 7 && multicolor != g.multicolor_shift {
                    g.multicolor_shift = multicolor;
                    g.multicolor_flop &= !multicolor;
                }
                if i as u8 == g.scroll {
                    g.load();
                }
                foreground |= g.draw(pixel) << i;
            }
        }
        if self.chip.is_hmos() {
            g.mode = mode;
        }

        let next = &mut g.pipeline;
        next[1] = next[0];
        next[0].0 = 0;
        if (16..=55).contains(&self.cycle) && !self.vertical_border {
            g.scroll = self.regs[CTRL2] & 7;
            next[0] = if self.display {
                let column = g.column as usize;
                g.column = (g.column + 1).min(39);
                (self.graphics_data, self.matrix[column], self.colors[column])
            } else {
                (self.graphics_data, 0, 0)
            };
        } else {
            // Colors stay the same where no graphics are read
            g.column = 0;
        }
        foreground
    }

    #[inline]
    fn draw_border(&mut self, pixels: &mut [u8; 8]) {
        const BORDER: u8 = FROM_REGISTER | BORDER_COLOR as u8;
        if !self.border && !self.main_border {
            return;
        }
        // The border of the narrow screen changes one pixel earlier
        let (first, last) = pixels.split_at_mut(if self.regs[CTRL2] & CSEL != 0 { 8 } else { 7 });
        if self.border {
            first.fill(BORDER);
        }
        if self.main_border {
            last.fill(BORDER);
        }
        self.border = self.main_border;
    }

    /// Sprite sequencers, priorities and collisions
    #[inline]
    fn draw_sprites(&mut self, pixels: &mut [u8; 8], foreground: u8) {
        let last_cycle = self.last_cycle();
        let slot = self.slots[last_cycle as usize];
        let bit = |sprite: Option<u8>| sprite.map_or(0, |n| 1u8 << n);
        let (pointer, data) = (bit(slot.pointer), bit(slot.data));
        let x = self.x_at(last_cycle);
        let display_cycle = self.sprite_display_cycle();
        let s = &mut self.sequencers;

        // Sprites that start in these eight pixels
        let mut starting = 0u8;
        if s.pending != 0 || last_cycle == display_cycle {
            for n in 0..8 {
                let low = self.old[2 * n] as u16;
                let position = low | (self.old[0x10] as u16 >> n & 1) << 8;
                starting |= ((position & !7 == x) as u8) << n;
            }
        }
        let registers = (
            self.regs[SPRITE_PRIORITY],
            self.regs[SPRITE_X_EXPAND],
            self.regs[SPRITE_MULTICOLOR],
        );

        if s.active | (starting & s.pending) | pointer | data == 0
            && last_cycle != display_cycle
            && registers == (s.priority, s.expand, s.multicolor)
        {
            self.update_collisions(0, 0);
            return;
        }

        let (mut sprite_sprite, mut sprite_background) = (0u8, 0u8);
        for (i, pixel) in pixels.iter_mut().enumerate() {
            match i {
                2 => s.active &= !data,
                3 => s.halted |= pointer,
                4 => {
                    if last_cycle == display_cycle {
                        s.pending = 0;
                        for (n, sprite) in self.sprites.iter().enumerate() {
                            s.pending |= (sprite.display as u8) << n;
                        }
                    }
                    if let Some(n) = slot.data {
                        let sprite = &mut self.sprites[n as usize];
                        sprite.shift = sprite.data;
                    }
                }
                6 => {
                    (s.priority, s.expand, _) = registers;
                    if self.chip.is_hmos() {
                        let changed = registers.2 ^ s.multicolor;
                        s.multicolor_flop ^= changed & !s.expand_flop;
                        s.multicolor = registers.2;
                    }
                }
                7 => {
                    if !self.chip.is_hmos() {
                        s.multicolor_flop &= !(registers.2 ^ s.multicolor);
                        s.multicolor = registers.2;
                    }
                    s.halted &= !data;
                }
                _ => {}
            }

            let mut candidates = starting & s.pending & !s.active & !s.halted;
            while candidates != 0 {
                let n = candidates.trailing_zeros() as usize;
                candidates &= candidates - 1;
                if self.old[2 * n] as usize & 7 == i {
                    s.active |= 1 << n;
                    s.expand_flop |= 1 << n;
                    s.multicolor_flop |= 1 << n;
                }
            }

            let mut hits = 0u8;
            let mut active = s.active;
            while active != 0 {
                let n = active.trailing_zeros() as usize;
                active &= active - 1;
                let mask = 1u8 << n;
                let sprite = &mut self.sprites[n];
                if sprite.shift == 0 && sprite.pixel == 0 {
                    s.active &= !mask;
                    continue;
                }
                if s.halted & mask == 0 {
                    if s.expand_flop & mask != 0 {
                        if s.multicolor & mask == 0 {
                            sprite.pixel = (sprite.shift >> 22) as u8 & 2;
                        } else {
                            if s.multicolor_flop & mask != 0 {
                                sprite.pixel = (sprite.shift >> 22) as u8 & 3;
                            }
                            s.multicolor_flop ^= mask;
                        }
                        sprite.shift = sprite.shift << 1 & 0xFF_FFFF;
                    }
                    s.expand_flop = s.expand_flop & !mask | !(s.expand_flop & s.expand) & mask;
                }
                if sprite.pixel != 0 {
                    hits |= mask;
                }
            }
            if hits == 0 {
                continue;
            }

            let top = hits.trailing_zeros() as usize;
            let covered = foreground >> i & 1 != 0;
            if hits & (hits - 1) != 0 {
                sprite_sprite |= hits;
            }
            if covered {
                sprite_background |= hits;
            }
            if !covered || s.priority >> top & 1 == 0 {
                *pixel = FROM_REGISTER
                    | match self.sprites[top].pixel {
                        1 => SPRITE_MULTI0 as u8,
                        2 => (SPRITE_COLOR + top) as u8,
                        _ => SPRITE_MULTI1 as u8,
                    };
            }
        }
        self.update_collisions(sprite_sprite, sprite_background);
    }

    #[inline]
    fn update_collisions(&mut self, sprite_sprite: u8, sprite_background: u8) {
        if sprite_sprite | sprite_background | self.clear_collision == 0 {
            return;
        }
        let first = (self.sprite_sprite == 0, self.sprite_background == 0);
        self.sprite_sprite |= sprite_sprite;
        self.sprite_background |= sprite_background;
        match self.clear_collision as usize {
            SPRITE_SPRITE => self.sprite_sprite = 0,
            SPRITE_BACKGROUND => self.sprite_background = 0,
            _ => {}
        }
        self.clear_collision = 0;
        if first.0 && self.sprite_sprite != 0 {
            self.irq_flags |= IRQ_SPRITE_SPRITE;
        }
        if first.1 && self.sprite_background != 0 {
            self.irq_flags |= IRQ_SPRITE_BACKGROUND;
        }
    }
}
