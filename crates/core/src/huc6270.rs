//! HuC6270 video display controller (VDC)
//!
//! It draws a background of 8x8 tiles and 64 sprites from its own 64 KB of video
//! memory, and gives the number of a colour for every dot. The HuC6260 ([`crate::huc6260`])
//! turns the numbers into colours, and tells when a line and a field begin.
//!
//! [`Vdc::dot`] runs the chip for one dot. A line has four phases, whose lengths are
//! in registers: sync, start, display and end. A field has the same four, in lines.
//!
//! A pin of the chip selects a data bus of 8 bits ([`Vdc::read`], [`Vdc::write`]), as in
//! the PC Engine, or of 16 bits ([`Vdc::read_word`], [`Vdc::write_word`]).

use serde::{Deserialize, Serialize};

/// Words of video memory. The chip can address twice as many.
pub const VRAM_WORDS: usize = 0x8000;

/// Colour number outside the picture: the first one of the sprites
pub const BORDER: u16 = 0x100;
/// Colour numbers from here on are sprites. Those with 0 in the lower four bits are
/// transparent.
pub const SPRITE: u16 = 0x100;

/// Widest picture in dots
const MAX_WIDTH: usize = 1024;

/// Sprites, and how many parts 16 dots wide fit in a line
const SPRITES: usize = 64;
const SPRITES_PER_LINE: usize = 16;

/// Numbers of the registers
mod reg {
    /// Write address, read address and data of the video memory
    pub const MAWR: usize = 0x00;
    pub const MARR: usize = 0x01;
    pub const DATA: usize = 0x02;
    /// Control
    pub const CR: usize = 0x05;
    /// Raster compare
    pub const RCR: usize = 0x06;
    /// Scroll position
    pub const BXR: usize = 0x07;
    pub const BYR: usize = 0x08;
    /// Size of the background, and how fast the memory is
    pub const MWR: usize = 0x09;
    /// Horizontal and vertical timing
    pub const HSR: usize = 0x0A;
    pub const HDR: usize = 0x0B;
    pub const VPR: usize = 0x0C;
    pub const VDW: usize = 0x0D;
    pub const VCR: usize = 0x0E;
    /// DMA control, source, target and length, and the address of the sprite table
    pub const DCR: usize = 0x0F;
    pub const SOUR: usize = 0x10;
    pub const DESR: usize = 0x11;
    pub const LENR: usize = 0x12;
    pub const SATB: usize = 0x13;
}

/// Bits of the control register
mod cr {
    pub const COLLISION: u16 = 0x01;
    pub const OVERFLOW: u16 = 0x02;
    pub const RASTER: u16 = 0x04;
    pub const VBLANK: u16 = 0x08;
    pub const SPRITES: u16 = 0x40;
    pub const BACKGROUND: u16 = 0x80;
}

/// Bits of the DMA control register
mod dcr {
    pub const SPRITES_IRQ: u16 = 0x01;
    pub const VRAM_IRQ: u16 = 0x02;
    pub const SOURCE_DOWN: u16 = 0x04;
    pub const TARGET_DOWN: u16 = 0x08;
    pub const SPRITES_REPEAT: u16 = 0x10;
}

/// Bits of the status register
pub mod status {
    pub const COLLISION: u8 = 0x01;
    pub const OVERFLOW: u8 = 0x02;
    pub const RASTER: u8 = 0x04;
    pub const SPRITES_COPIED: u8 = 0x08;
    pub const VRAM_COPIED: u8 = 0x10;
    pub const VBLANK: u8 = 0x20;
    pub const BUSY: u8 = 0x40;
}

/// Dots left of the start phase when the scroll registers are read. The horizontal
/// one is a dot later.
const SCROLL_Y_DOTS: u16 = 24;
const SCROLL_X_DOTS: u16 = 23;
/// The tiles are read this many dots before they are shown.
const TILE_LEAD: u16 = 16;
/// Dots left of the display phase when the chip goes on to the next line, and requests
/// the raster interrupt
// TODO: Measure it on a console. Other emulators are about 10 dots later.
const NEXT_LINE_DOTS: u16 = 14;

/// Dots to copy one word of the sprite table
const SPRITE_COPY_DOTS: u16 = 4;

/// Phases of a line, and of a field
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Sync,
    Start,
    Display,
    End,
}

impl Phase {
    fn next(self) -> Self {
        match self {
            Phase::Sync => Phase::Start,
            Phase::Start => Phase::Display,
            Phase::Display => Phase::End,
            Phase::End => Phase::Sync,
        }
    }
}

/// An entry of the sprite table
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sprite {
    /// Position: 32, 64 for the upper left corner of the picture
    pub x: u16,
    pub y: u16,
    /// 16 or 32
    pub width: u16,
    /// 16, 32 or 64
    pub height: u16,
    /// Number of the first of its patterns, which have 16x16 dots
    pub pattern: u16,
    /// With slow memory, only the upper two planes are used.
    upper_half: bool,
    /// 0 to 15. The colours are after those of the background.
    pub palette: u8,
    /// Over the background
    pub in_front: bool,
    pub flip_x: bool,
    pub flip_y: bool,
}

impl Sprite {
    pub fn new([y, x, code, attributes]: [u16; 4]) -> Self {
        let is_wide = attributes & 0x100 != 0;
        let height = [16, 32, 64, 64][(attributes >> 12 & 3) as usize];
        // The lowest bits of the number are for the parts of a large sprite.
        let mask = match height {
            16 => 0,
            32 => 2,
            _ => 6,
        } | is_wide as u16;
        Self {
            x: x & 0x3FF,
            y: y & 0x3FF,
            width: 16 << is_wide as u16,
            height,
            pattern: code >> 1 & 0x3FF & !mask,
            upper_half: code & 1 != 0,
            palette: (attributes & 0xF) as u8,
            in_front: attributes & 0x80 != 0,
            flip_x: attributes & 0x800 != 0,
            flip_y: attributes & 0x8000 != 0,
        }
    }

    /// The colours of its dots, 0 to 15, as it is seen
    pub fn dots(&self, vram: &[u16]) -> Vec<u8> {
        let (width, height) = (self.width as usize, self.height as usize);
        let mut dots = vec![0; width * height];
        for (at, dot) in dots.iter_mut().enumerate() {
            let (mut x, mut y) = (at % width, at / width);
            if self.flip_x {
                x = width - 1 - x;
            }
            if self.flip_y {
                y = height - 1 - y;
            }
            let pattern = self.pattern as usize | ((y / 16) << 1) | (x / 16);
            *dot = pattern_dot(vram, pattern, x % 16, y % 16);
        }
        dots
    }
}

/// Colour of a dot in one of the patterns for sprites, 0 to 15
fn pattern_dot(vram: &[u16], pattern: usize, x: usize, y: usize) -> u8 {
    (0..4).fold(0, |color, plane| {
        let word = vram.get(pattern * 64 + plane * 16 + y).unwrap_or(&0);
        color | ((((word >> (15 - x)) & 1) as u8) << plane)
    })
}

/// The colours of the 8x8 dots of a tile of the background, 0 to 15
pub fn tile_dots(vram: &[u16], tile: usize) -> [u8; 64] {
    let mut all = [0; 64];
    for (y, line) in all.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        let word = |at| {
            vram.get(tile * 16 + at)
                .copied()
                .unwrap_or(0u16)
                .to_le_bytes()
        };
        let ([a, b], [c, d]) = (word(y), word(y + 8));
        line.copy_from_slice(&dots([a, b, c, d]).to_le_bytes());
    }
    all
}

/// 16 dots of a sprite on one line
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct SpritePart {
    /// Address of the first of the four words
    address: u16,
    planes: [u16; 4],
    /// Position, 32 for the left edge of the picture
    x: u16,
    flipped: bool,
    /// Bits of [`dot`] for all its dots
    attributes: u16,
}

/// What the line buffer of the sprites has for a dot: the number of the colour, and
mod dot {
    pub const COLOR: u16 = 0x0FF;
    /// Over the background
    pub const IN_FRONT: u16 = 0x100;
    /// Part of the first sprite
    pub const FIRST: u16 = 0x200;
    /// The first sprite and another one are here.
    pub const COLLISION: u16 = 0x400;
}

/// The eight bits of a byte, one in each byte, the highest first
const SPREAD: [u64; 256] = {
    let mut table = [0; 256];
    let mut n = 0;
    while n < 256 {
        let mut bit = 0;
        while bit < 8 {
            table[n] |= (n as u64 >> (7 - bit) & 1) << (8 * bit);
            bit += 1;
        }
        n += 1;
    }
    table
};

/// Four bits for each of eight dots, from the bytes of the four planes
fn dots(planes: [u8; 4]) -> u64 {
    let [a, b, c, d] = planes.map(|plane| SPREAD[plane as usize]);
    a | b << 1 | c << 2 | d << 3
}

fn empty_background() -> Vec<u8> {
    vec![0; MAX_WIDTH + 16]
}

fn empty_sprites() -> Vec<u16> {
    vec![0; MAX_WIDTH]
}

/// HuC6270 state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Vdc {
    #[serde(with = "crate::serde_state::blob")]
    vram: Vec<u16>,
    /// Copy of the sprite table inside the chip
    #[serde(with = "crate::serde_state::blob")]
    sprite_table: Vec<u16>,
    regs: [u16; 20],
    selected: u8,
    status: u8,

    horizontal: Phase,
    /// Dots left of the phase
    dots_left: u16,
    vertical: Phase,
    /// Lines left of the phase
    lines_left: u16,
    /// Line of the picture, which goes on counting after it
    line: u16,
    /// The chip has not gone on to the next line yet.
    line_pending: bool,
    /// The interrupt of the vertical blank comes when the next line would be shown.
    vblank_pending: bool,
    /// Neither the background nor the sprites were on when the picture began, which
    /// leaves the memory to the CPU and the DMA until the next field.
    burst: bool,

    /// This line is part of the picture.
    is_shown: bool,
    /// Position in the picture
    x: u16,
    scroll_x: u16,
    scroll_y: u16,
    /// The program has written the vertical scroll register.
    scroll_y_written: bool,
    has_background: bool,
    has_sprites: bool,

    /// Sprites on the next line, and how many of them have been read
    parts: Vec<SpritePart>,
    parts_read: u8,
    /// Dots until the next one is read
    part_dots: u16,

    /// The CPU waits to read or write the memory.
    read_pending: bool,
    write_pending: bool,
    read_buffer: u16,
    write_buffer: u16,

    /// Copy of the sprite table: it has been asked for, words left, and dots until the
    /// next word
    sprite_copy_asked: bool,
    sprite_copy_left: u16,
    sprite_copy_dots: u16,
    /// Copy within the memory
    vram_copying: bool,
    vram_copy_step: u8,
    vram_copy_word: u16,

    #[serde(skip, default = "empty_background")]
    background_line: Vec<u8>,
    #[serde(skip, default = "empty_sprites")]
    sprite_line: Vec<u16>,
}

impl Default for Vdc {
    fn default() -> Self {
        Self::new()
    }
}

impl Vdc {
    pub fn new() -> Self {
        Self {
            vram: vec![0; VRAM_WORDS],
            sprite_table: vec![0; SPRITES * 4],
            regs: [0; 20],
            selected: 0,
            status: 0,
            horizontal: Phase::Sync,
            dots_left: 8,
            vertical: Phase::Sync,
            lines_left: 1,
            line: 0,
            line_pending: false,
            vblank_pending: false,
            burst: true,
            is_shown: false,
            x: 0,
            scroll_x: 0,
            scroll_y: 0,
            scroll_y_written: false,
            has_background: false,
            has_sprites: false,
            parts: Vec::new(),
            parts_read: 0,
            part_dots: 0,
            read_pending: false,
            write_pending: false,
            read_buffer: 0,
            write_buffer: 0,
            sprite_copy_asked: false,
            sprite_copy_left: 0,
            sprite_copy_dots: 0,
            vram_copying: false,
            vram_copy_step: 0,
            vram_copy_word: 0,
            background_line: empty_background(),
            sprite_line: empty_sprites(),
        }
    }

    // --- For the debugger ---

    pub fn vram(&self) -> &[u16] {
        &self.vram
    }

    pub fn sprite_table(&self) -> &[u16] {
        &self.sprite_table
    }

    pub fn registers(&self) -> &[u16] {
        &self.regs
    }

    pub fn status(&self) -> u8 {
        self.status
    }

    /// Line of the picture
    pub fn line(&self) -> u16 {
        self.line
    }

    pub fn vertical_phase(&self) -> Phase {
        self.vertical
    }

    /// A dot of the picture comes next. Otherwise it is the border.
    #[inline]
    pub fn is_displaying(&self) -> bool {
        self.horizontal == Phase::Display && self.is_shown
    }

    /// Level of the interrupt pin (true = interrupt requested)
    #[inline]
    pub fn irq(&self) -> bool {
        self.status & !status::BUSY != 0
    }

    // --- Registers ---

    /// The CPU has to wait before it can access one of the four addresses.
    #[inline]
    pub fn must_wait(&self, address: u8) -> bool {
        address & 2 != 0
            && (self.read_pending || self.write_pending)
            && matches!(self.selected as usize, reg::MAWR..=reg::DATA)
    }

    pub fn read(&mut self, address: u8) -> u8 {
        match address & 3 {
            0 => {
                let val = self.status | self.busy();
                self.status = 0;
                val
            }
            1 => 0,
            2 => self.read_buffer as u8,
            _ => {
                let val = (self.read_buffer >> 8) as u8;
                if self.selected as usize == reg::DATA {
                    self.read_pending = true;
                }
                val
            }
        }
    }

    /// Read both bytes at once, over a data bus of 16 bits.
    pub fn read_word(&mut self, address: u8) -> u16 {
        u16::from_le_bytes([self.read(address & 2), self.read(address | 1)])
    }

    /// Read without side effects.
    pub fn peek(&self, address: u8) -> u8 {
        match address & 3 {
            0 => self.status | self.busy(),
            1 => 0,
            2 => self.read_buffer as u8,
            _ => (self.read_buffer >> 8) as u8,
        }
    }

    fn busy(&self) -> u8 {
        let is_busy = self.read_pending || self.write_pending || self.vram_copying;
        if is_busy || self.sprite_copy_left > 0 {
            status::BUSY
        } else {
            0
        }
    }

    pub fn write(&mut self, address: u8, val: u8) {
        let is_high = match address & 3 {
            0 => {
                self.selected = val & 0x1F;
                return;
            }
            1 => return,
            address => address == 3,
        };
        let n = self.selected as usize;
        if n >= self.regs.len() {
            return;
        }
        let old = self.regs[n];
        self.regs[n] = if is_high {
            old & 0xFF | (val as u16) << 8
        } else {
            old & 0xFF00 | val as u16
        };
        match n {
            reg::MARR if is_high => self.read_pending = true,
            reg::DATA if is_high => {
                self.write_buffer = self.regs[n];
                self.write_pending = true;
            }
            reg::BXR => self.regs[n] &= 0x3FF,
            reg::BYR => {
                self.regs[n] &= 0x1FF;
                self.scroll_y_written = true;
            }
            reg::LENR if is_high => {
                self.vram_copying = true;
                self.vram_copy_step = 0;
            }
            reg::SATB => self.sprite_copy_asked = true,
            _ => {}
        }
    }

    /// Write both bytes at once, over a data bus of 16 bits.
    pub fn write_word(&mut self, address: u8, val: u16) {
        let [low, high] = val.to_le_bytes();
        self.write(address & 2, low);
        self.write(address | 1, high);
    }

    // --- Memory ---

    fn vram_at(&self, address: u16) -> u16 {
        self.vram.get(address as usize).copied().unwrap_or(0)
    }

    fn write_vram(&mut self, address: u16, val: u16) {
        if let Some(word) = self.vram.get_mut(address as usize) {
            *word = val;
        }
    }

    /// Steps of the addresses for reading and writing
    fn increment(&self) -> u16 {
        [1, 32, 64, 128][(self.regs[reg::CR] >> 11 & 3) as usize]
    }

    /// The chip draws, so it needs the memory itself.
    fn is_drawing(&self) -> bool {
        self.vertical == Phase::Display && !self.burst
    }

    /// The CPU can have the memory in this dot.
    fn has_free_slot(&self) -> bool {
        if self.sprite_copy_left > 0 {
            return false;
        }
        // The next line can already be another phase of the field.
        let is_drawing = match self.horizontal {
            Phase::Display => self.is_shown && !self.burst,
            _ => self.is_drawing(),
        };
        if !is_drawing {
            return true;
        }
        let position = match self.horizontal {
            Phase::Display => self.x,
            Phase::Start if self.dots_left <= TILE_LEAD => TILE_LEAD - self.dots_left,
            // The sprites of the next line are read here.
            _ => return self.parts_read as usize >= self.parts.len(),
        };
        match self.regs[reg::MWR] & 3 {
            // The memory does one access in a dot: the CPU gets every other one.
            0 => position & 1 == 0,
            // In two dots: one of the four is for the CPU.
            1 | 2 => position & 7 == 3,
            // In four dots: nothing is left.
            _ => false,
        }
    }

    /// Let the CPU, or else the DMA, have the memory in this dot.
    fn access_memory(&mut self) {
        if self.sprite_copy_left > 0 {
            self.copy_sprites();
        }
        let has_request = self.read_pending || self.write_pending || self.vram_copying;
        if !has_request || !self.has_free_slot() {
            return;
        }
        if self.write_pending {
            self.write_vram(self.regs[reg::MAWR], self.write_buffer);
            self.regs[reg::MAWR] = self.regs[reg::MAWR].wrapping_add(self.increment());
            self.write_pending = false;
        } else if self.read_pending {
            self.read_buffer = self.vram_at(self.regs[reg::MARR]);
            self.regs[reg::MARR] = self.regs[reg::MARR].wrapping_add(self.increment());
            self.read_pending = false;
        } else if !self.is_drawing() {
            self.copy_vram();
        }
    }

    fn start_sprite_copy(&mut self) {
        if self.sprite_copy_left > 0 {
            // With very short fields it is still running. Starting over each time would
            // keep the memory from the CPU for ever.
            return;
        }
        if self.sprite_copy_asked || self.regs[reg::DCR] & dcr::SPRITES_REPEAT != 0 {
            self.sprite_copy_asked = false;
            self.sprite_copy_left = self.sprite_table.len() as u16;
            self.sprite_copy_dots = SPRITE_COPY_DOTS;
        }
    }

    fn copy_sprites(&mut self) {
        self.sprite_copy_dots -= 1;
        if self.sprite_copy_dots > 0 {
            return;
        }
        self.sprite_copy_dots = SPRITE_COPY_DOTS;
        let n = self.sprite_table.len() as u16 - self.sprite_copy_left;
        self.sprite_table[n as usize] = self.vram_at(self.regs[reg::SATB].wrapping_add(n));
        self.sprite_copy_left -= 1;
        if self.sprite_copy_left == 0 && self.regs[reg::DCR] & dcr::SPRITES_IRQ != 0 {
            self.status |= status::SPRITES_COPIED;
        }
    }

    /// One dot of the copy within the memory, which needs two to read and two to
    /// write a word.
    fn copy_vram(&mut self) {
        self.vram_copy_step = (self.vram_copy_step + 1) & 3;
        let control = self.regs[reg::DCR];
        let step = |down: u16| if control & down != 0 { 0xFFFF } else { 1 };
        match self.vram_copy_step {
            2 => {
                self.vram_copy_word = self.vram_at(self.regs[reg::SOUR]);
                self.regs[reg::SOUR] = self.regs[reg::SOUR].wrapping_add(step(dcr::SOURCE_DOWN));
            }
            0 => {
                self.write_vram(self.regs[reg::DESR], self.vram_copy_word);
                self.regs[reg::DESR] = self.regs[reg::DESR].wrapping_add(step(dcr::TARGET_DOWN));
                self.regs[reg::LENR] = self.regs[reg::LENR].wrapping_sub(1);
                if self.regs[reg::LENR] == 0xFFFF {
                    self.vram_copying = false;
                    if control & dcr::VRAM_IRQ != 0 {
                        self.status |= status::VRAM_COPIED;
                    }
                }
            }
            _ => {}
        }
    }

    // --- Timing ---

    /// The start of the sync pulse for a line. It ends whatever the chip was doing,
    /// and is `dots` long.
    pub fn hsync(&mut self, dots: u16) {
        if self.line_pending {
            self.next_line();
        }
        self.horizontal = Phase::Sync;
        self.dots_left = dots;
    }

    /// The start of the sync pulse for a field
    pub fn vsync(&mut self) {
        if self.vertical == Phase::Display {
            self.start_vblank();
        }
        self.vertical = Phase::Sync;
        self.lines_left = (self.regs[reg::VPR] & 0x1F) + 1;
    }

    fn start_vblank(&mut self) {
        self.vblank_pending = true;
        self.start_sprite_copy();
    }

    /// Run for a dot. Returns the number of its colour.
    #[inline]
    pub fn dot(&mut self) -> u16 {
        let color = if self.is_displaying() {
            self.draw_dot()
        } else {
            BORDER
        };
        if self.horizontal != Phase::Display && (self.parts_read as usize) < self.parts.len() {
            self.read_sprite();
        }
        self.access_memory();

        self.dots_left -= 1;
        match self.horizontal {
            Phase::Start => self.run_start(),
            Phase::Display => {
                self.x += 1;
                if self.dots_left == NEXT_LINE_DOTS || self.dots_left == 0 && self.line_pending {
                    self.next_line();
                }
            }
            _ => {}
        }
        if self.dots_left == 0 {
            self.next_phase();
        }
        color
    }

    /// What happens at a certain time before the picture, or at once if the start
    /// phase is shorter
    fn run_start(&mut self) {
        let left = self.dots_left;
        let is_first = left + 1 == self.start_dots();
        let is_at = |dots: u16| left == dots || is_first && left < dots;
        if is_at(SCROLL_Y_DOTS) {
            self.latch_scroll_y();
        }
        if is_at(SCROLL_X_DOTS) {
            self.scroll_x = self.regs[reg::BXR];
        }
    }

    fn latch_scroll_y(&mut self) {
        if self.line == 0 {
            self.scroll_y = self.regs[reg::BYR];
        } else {
            if self.scroll_y_written {
                self.scroll_y = self.regs[reg::BYR];
            }
            self.scroll_y = self.scroll_y.wrapping_add(1);
        }
        self.scroll_y_written = false;
    }

    fn start_dots(&self) -> u16 {
        ((self.regs[reg::HSR] >> 8 & 0x7F) + 1) * 8
    }

    fn next_phase(&mut self) {
        self.horizontal = self.horizontal.next();
        self.dots_left = match self.horizontal {
            Phase::Sync => ((self.regs[reg::HSR] & 0x1F) + 1) * 8,
            Phase::Start => self.start_dots(),
            Phase::Display => {
                self.start_display();
                ((self.regs[reg::HDR] & 0x7F) + 1) * 8
            }
            Phase::End => ((self.regs[reg::HDR] >> 8 & 0x7F) + 1) * 8,
        };
    }

    fn start_display(&mut self) {
        self.x = 0;
        self.line_pending = true;
        self.is_shown = self.vertical == Phase::Display;
        if self.vblank_pending {
            self.vblank_pending = false;
            if self.regs[reg::CR] & cr::VBLANK != 0 {
                self.status |= status::VBLANK;
            }
        }
        if self.is_drawing() {
            let control = self.regs[reg::CR];
            self.has_background = control & cr::BACKGROUND != 0;
            self.has_sprites = control & cr::SPRITES != 0;
            if self.has_background {
                self.read_tile(0);
            }
            self.draw_sprites();
        }
    }

    fn next_line(&mut self) {
        self.line_pending = false;
        self.line = self.line.wrapping_add(1);
        self.lines_left = self.lines_left.saturating_sub(1);
        if self.lines_left == 0 {
            self.next_vertical_phase();
        }
        let compare = self.regs[reg::RCR] & 0x3FF;
        if self.line.wrapping_add(64) == compare && self.regs[reg::CR] & cr::RASTER != 0 {
            self.status |= status::RASTER;
        }
        self.parts.clear();
        self.parts_read = 0;
        if self.is_drawing() {
            self.find_sprites();
        }
    }

    fn next_vertical_phase(&mut self) {
        self.vertical = self.vertical.next();
        self.lines_left = match self.vertical {
            Phase::Sync => (self.regs[reg::VPR] & 0x1F) + 1,
            Phase::Start => (self.regs[reg::VPR] >> 8) + 2,
            Phase::Display => {
                self.line = 0;
                self.burst = self.regs[reg::CR] & (cr::BACKGROUND | cr::SPRITES) == 0;
                (self.regs[reg::VDW] & 0x1FF) + 1
            }
            Phase::End => {
                self.start_vblank();
                self.regs[reg::VCR] & 0xFF
            }
        };
        if self.lines_left == 0 {
            self.lines_left = 1;
        }
    }

    // --- Background ---

    /// Size of the background in tiles
    pub fn background_size(&self) -> (u16, u16) {
        let mode = self.regs[reg::MWR] >> 4;
        let width = [32, 64, 128, 128][(mode & 3) as usize];
        (width, if mode & 4 != 0 { 64 } else { 32 })
    }

    /// Read the `n`th tile of the line.
    fn read_tile(&mut self, n: u16) {
        let (width, height) = self.background_size();
        let column = (self.scroll_x / 8 + n) & (width - 1);
        let row = (self.scroll_y / 8) & (height - 1);
        let entry = self.vram_at(row * width + column);
        let address = ((entry & 0xFFF) << 4) | self.scroll_y & 7;
        let mut low = self.vram_at(address);
        let mut high = self.vram_at(address | 8);
        let mode = self.regs[reg::MWR];
        if mode & 3 == 3 {
            // The memory is too slow to read more than half of a tile.
            if mode & 0x80 == 0 {
                high = 0;
            } else {
                low = 0;
            }
        }
        let ([a, b], [c, d]) = (low.to_le_bytes(), high.to_le_bytes());
        let palette = (entry >> 12) as u64 * 0x1010_1010_1010_1010;
        let at = n as usize * 8;
        if let Some(target) = self.background_line.get_mut(at..at + 8) {
            target.copy_from_slice(&(dots([a, b, c, d]) | palette).to_le_bytes());
        }
    }

    fn draw_dot(&mut self) -> u16 {
        if self.burst {
            return BORDER;
        }
        let x = self.x;
        // Without a background the picture looks like the border.
        let mut color = if self.has_background { 0 } else { BORDER };
        if self.has_background {
            if x & 7 == 0 {
                self.read_tile(x / 8 + 1);
            }
            let val = self.background_line[(x + (self.scroll_x & 7)) as usize];
            if val & 0xF != 0 {
                color = val as u16;
            }
        }
        if self.has_sprites {
            let sprite = self.sprite_line[x as usize];
            if sprite & 0xF != 0 {
                if sprite & dot::COLLISION != 0 && self.regs[reg::CR] & cr::COLLISION != 0 {
                    self.status |= status::COLLISION;
                }
                if sprite & dot::IN_FRONT != 0 || color & 0xF == 0 {
                    color = SPRITE | sprite & dot::COLOR;
                }
            }
        }
        color
    }

    // --- Sprites ---

    /// Find the sprites on this line.
    fn find_sprites(&mut self) {
        if self.regs[reg::CR] & cr::SPRITES == 0 {
            return;
        }
        self.part_dots = self.dots_for_sprite();
        let line = self.line + 64;
        for n in 0..SPRITES {
            let sprite = Sprite::new(self.sprite_table[n * 4..][..4].try_into().unwrap());
            let mut row = line.wrapping_sub(sprite.y);
            if row >= sprite.height {
                continue;
            }
            if sprite.flip_y {
                row = sprite.height - 1 - row;
            }
            let pattern = sprite.pattern | (row / 16) << 1;
            let is_wide = sprite.width == 32;
            for part in 0..=is_wide as u16 {
                if self.parts.len() == SPRITES_PER_LINE {
                    if self.regs[reg::CR] & cr::OVERFLOW != 0 {
                        self.status |= status::OVERFLOW;
                    }
                    return;
                }
                let pattern = pattern | part ^ (is_wide && sprite.flip_x) as u16;
                let first = if n == 0 { dot::FIRST } else { 0 };
                let in_front = if sprite.in_front { dot::IN_FRONT } else { 0 };
                self.parts.push(SpritePart {
                    address: pattern << 6 | (row & 15) | (sprite.upper_half as u16) << 5,
                    planes: [0; 4],
                    x: sprite.x + part * 16,
                    flipped: sprite.flip_x,
                    attributes: (sprite.palette as u16) << 4 | first | in_front,
                });
            }
        }
    }

    fn dots_for_sprite(&self) -> u16 {
        [4, 4, 8, 16][(self.regs[reg::MWR] >> 2 & 3) as usize]
    }

    /// One dot of reading the sprites of the next line. Those that are not ready when
    /// the picture begins are not seen.
    fn read_sprite(&mut self) {
        if self.horizontal == Phase::Start && self.dots_left <= TILE_LEAD {
            return;
        }
        if self.part_dots == 0 {
            self.part_dots = self.dots_for_sprite();
        }
        self.part_dots -= 1;
        if self.part_dots > 0 {
            return;
        }
        let part = self.parts[self.parts_read as usize];
        // Slow memory only has the time for two of the four words.
        let has_half = self.regs[reg::MWR] >> 2 & 3 == 1;
        let address = part.address & !0x20;
        let planes = [0, 1, 2, 3].map(|plane| {
            let half = if has_half { part.address & 0x20 } else { 0 };
            if has_half && plane >= 2 {
                0
            } else {
                self.vram_at(address + plane * 16 + half)
            }
        });
        self.parts[self.parts_read as usize].planes = planes;
        self.parts_read += 1;
    }

    /// Put the sprites that have been read into the line buffer.
    fn draw_sprites(&mut self) {
        self.sprite_line.fill(0);
        // The first sprite is in front.
        for part in self.parts[..self.parts_read as usize].iter().rev() {
            let planes = part.planes.map(|word| {
                let word = if part.flipped {
                    word.reverse_bits()
                } else {
                    word
                };
                word.to_be_bytes()
            });
            for half in 0..2 {
                let colors = dots(planes.map(|bytes| bytes[half])).to_le_bytes();
                for (n, color) in colors.into_iter().enumerate() {
                    let x = (part.x as usize + half * 8 + n).wrapping_sub(32);
                    if color == 0 || x >= MAX_WIDTH {
                        continue;
                    }
                    let behind = self.sprite_line[x];
                    let is_hit = part.attributes & dot::FIRST != 0
                        && behind & 0xF != 0
                        && behind & dot::FIRST == 0;
                    let collision = if is_hit { dot::COLLISION } else { 0 };
                    self.sprite_line[x] = color as u16 | part.attributes | collision;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE_DOTS: usize = 341;
    const LINES: usize = 262;

    /// A chip for 256x224 dots with interrupts for all that can happen
    fn chip(control: u16) -> Vdc {
        let mut vdc = Vdc::new();
        for (n, val) in [
            (reg::CR, control),
            (reg::HSR, 0x0202),
            (reg::HDR, 0x041F),
            (reg::VPR, 0x1702),
            (reg::VDW, 223),
            (reg::VCR, 12),
        ] {
            set(&mut vdc, n, val);
        }
        vdc
    }

    fn set(vdc: &mut Vdc, register: usize, val: u16) {
        vdc.write(0, register as u8);
        vdc.write(2, val as u8);
        vdc.write(3, (val >> 8) as u8);
    }

    /// Run one field. `event` gets every line and dot before it is drawn, and the
    /// result has the lines of the picture.
    fn run(vdc: &mut Vdc, mut event: impl FnMut(&mut Vdc, usize, usize)) -> Vec<Vec<u16>> {
        let mut picture = Vec::new();
        for line in 0..LINES {
            vdc.hsync(24);
            if line == LINES - 3 {
                vdc.vsync();
            }
            let mut row = Vec::new();
            for dot in 0..LINE_DOTS {
                event(vdc, line, dot);
                let is_shown = vdc.is_displaying();
                let color = vdc.dot();
                if is_shown {
                    row.push(color);
                }
            }
            if !row.is_empty() {
                picture.push(row);
            }
        }
        picture
    }

    fn run_field(vdc: &mut Vdc) -> Vec<Vec<u16>> {
        run(vdc, |_, _, _| {})
    }

    /// When a bit of the status register appears: line and dot
    fn when(vdc: &mut Vdc, bit: u8) -> Option<(usize, usize)> {
        vdc.read(0);
        let mut found = None;
        run(vdc, |vdc, line, dot| {
            if found.is_none() && vdc.read(0) & bit != 0 {
                found = Some((line, dot));
            }
        });
        found
    }

    /// Every line of the background has its number as the colour of its tiles.
    fn number_the_lines(vdc: &mut Vdc) {
        vdc.vram[..0x800].fill(0x100);
        for n in 0..8 {
            // Colours 1 to 8 for the lines of the tile
            let planes = [0, 1, 2, 3].map(|plane| ((n + 1) >> plane & 1) * 0xFF);
            vdc.vram[0x1000 + n] = (planes[0] | planes[1] << 8) as u16;
            vdc.vram[0x1008 + n] = (planes[2] | planes[3] << 8) as u16;
        }
        for (n, entry) in vdc.vram[..0x400].iter_mut().enumerate() {
            *entry |= ((n as u16 / 32) & 0xF) << 12;
        }
    }

    fn line_color(line: usize) -> u16 {
        ((line as u16 / 8) & 0xF) << 4 | (line as u16 % 8 + 1)
    }

    #[test]
    fn interrupts_come_at_the_right_time() {
        let mut vdc = chip(cr::VBLANK | cr::RASTER | cr::BACKGROUND);
        run_field(&mut vdc);
        // The picture has the lines 25 to 248, and dots 48 to 303.
        assert_eq!(when(&mut vdc, status::VBLANK), Some((249, 48)));
        // Line 0 of the picture is 64. The interrupt is at the end of the line before.
        for (compare, line) in [(64, 24), (65, 25), (64 + 223, 247)] {
            set(&mut vdc, reg::RCR, compare);
            run_field(&mut vdc);
            assert_eq!(when(&mut vdc, status::RASTER), Some((line, 290)));
        }
        set(&mut vdc, reg::RCR, 63);
        run_field(&mut vdc);
        assert_eq!(when(&mut vdc, status::RASTER), None);
        set(&mut vdc, reg::CR, 0);
        run_field(&mut vdc);
        assert_eq!(when(&mut vdc, 0x3F), None);
    }

    #[test]
    fn scrolling() {
        let mut vdc = chip(cr::BACKGROUND);
        number_the_lines(&mut vdc);
        run_field(&mut vdc);
        let picture = run_field(&mut vdc);
        assert_eq!((picture.len(), picture[0].len()), (224, 256));
        for (n, row) in picture.iter().enumerate() {
            assert!(row.iter().all(|&color| color == line_color(n)));
        }
        // A new value in line 100 is that of the line before the next one.
        set(&mut vdc, reg::BYR, 4);
        run_field(&mut vdc);
        let picture = run(&mut vdc, |vdc, line, dot| match (line, dot) {
            (125, 100) => set(vdc, reg::BYR, 50),
            (200, 0) => set(vdc, reg::BYR, 4),
            _ => {}
        });
        for (n, line) in [
            (0, 4),
            (100, 104),
            (101, 51),
            (102, 52),
            (174, 124),
            (175, 5),
        ] {
            assert_eq!(picture[n][0], line_color(line), "line {n}");
        }

        // One tile is different. With 64 tiles in a line, dot 508 comes first.
        let mut vdc = chip(cr::BACKGROUND);
        vdc.vram[0x1000] = 0x00FF;
        vdc.vram[63] = 0x100;
        set(&mut vdc, reg::MWR, 0x10);
        set(&mut vdc, reg::BXR, 508);
        run_field(&mut vdc);
        let row = &run_field(&mut vdc)[0];
        assert_eq!(row[..5], [1, 1, 1, 1, 0]);
    }

    /// Put sprites into the table inside the chip: y, x, number and attributes
    fn set_sprites(vdc: &mut Vdc, sprites: &[[u16; 4]]) {
        for (n, &[y, x, code, attributes]) in sprites.iter().enumerate() {
            let sprite = [y + 64, x + 32, code, attributes];
            vdc.sprite_table[n * 4..][..4].copy_from_slice(&sprite);
        }
    }

    #[test]
    fn sprites() {
        let mut vdc = chip(cr::SPRITES | cr::BACKGROUND);
        // Eight patterns, each with its number + 1 as its colour, and a dot of colour 15
        // in the upper left corner
        for n in 0..8 {
            for plane in 0..4 {
                let bit = (n as u16 + 1) >> plane & 1;
                let words = &mut vdc.vram[0x2000 + n * 64 + plane * 16..][..16];
                words.fill(bit * 0xFFFF);
                words[0] |= 0x8000;
            }
        }
        const CODE: u16 = 0x100;
        set_sprites(
            &mut vdc,
            &[
                [10, 0, CODE, 0x3183],       // 32x64
                [10, 40, CODE, 0xB983],      // The same, flipped in both directions
                [10, 80, CODE + 7, 0x0084],  // 16x16
                [10, 100, CODE + 7, 0x1085], // 16x32: the number is rounded down
            ],
        );
        run_field(&mut vdc);
        let picture = run_field(&mut vdc);
        let at = |x: usize, y: usize| picture[y][x];
        assert_eq!([at(0, 9), at(0, 74)], [0, 0]);
        for (x, y, color) in [
            (0, 10, 0x13F),
            (1, 10, 0x131),
            (16, 10, 0x13F),
            (17, 11, 0x132),
            (0, 26, 0x13F),
            (1, 26, 0x133),
            (31, 73, 0x138),
            (32, 73, 0),
            // Flipped
            (40, 10, 0x138),
            (71, 73, 0x13F),
            (70, 73, 0x131),
            (55, 73, 0x13F),
            (54, 73, 0x132),
            (71, 57, 0x13F),
            // 16 dots wide
            (81, 10, 0x144),
            (96, 10, 0),
            (80, 26, 0),
            (101, 10, 0x152),
            (101, 26, 0x154),
        ] {
            assert_eq!(at(x, y), color, "({x}, {y})");
        }
    }

    #[test]
    fn dots_for_the_debugger() {
        let mut vram = vec![0; VRAM_WORDS];
        // Tile 3, second line: colours 1, 2, 4, 8 and 15
        vram[3 * 16 + 1] = 0b0100_1000_1000_1000;
        vram[3 * 16 + 9] = 0b0001_1000_0010_1000;
        let tile = tile_dots(&vram, 3);
        assert_eq!(tile[8..16], [1, 2, 4, 8, 15, 0, 0, 0]);
        assert!(tile[..8].iter().chain(&tile[16..]).all(|&dot| dot == 0));
        assert_eq!(tile_dots(&vram, 0xFFF), [0; 64]);

        // The lower right part of a sprite with 32x32 dots has one dot in colour 9.
        let part = 8 + 3;
        vram[part * 64 + 2] = 0x4000;
        vram[part * 64 + 48 + 2] = 0x4000;
        let entry = [100, 50, 0b1011 << 1, 0x1185];
        let sprite = Sprite::new(entry);
        assert_eq!((sprite.x, sprite.y), (50, 100));
        assert_eq!((sprite.width, sprite.height), (32, 32));
        assert_eq!(
            (sprite.pattern, sprite.palette, sprite.in_front),
            (8, 5, true)
        );
        let dots = sprite.dots(&vram);
        let place = |dots: &[u8]| dots.iter().position(|&dot| dot == 9).unwrap();
        assert_eq!(place(&dots), 18 * 32 + 17);
        assert_eq!(dots.iter().filter(|&&dot| dot != 0).count(), 1);
        let flipped = Sprite::new([100, 50, 0b1011 << 1, 0x9985]);
        assert_eq!(place(&flipped.dots(&vram)), 13 * 32 + 14);
    }

    #[test]
    fn collision_and_too_many_sprites() {
        let control = cr::SPRITES | cr::COLLISION | cr::OVERFLOW;
        let mut vdc = chip(control);
        vdc.vram[0x2000..0x2010].fill(0xFFFF);
        const CODE: u16 = 0x100;
        // Two that touch, but not the first one
        set_sprites(
            &mut vdc,
            &[[50, 0, CODE, 0], [80, 40, CODE, 0], [80, 50, CODE, 0]],
        );
        run_field(&mut vdc);
        assert_eq!(when(&mut vdc, 0x3F), None);
        set_sprites(&mut vdc, &[[80, 30, CODE, 0]]);
        run_field(&mut vdc);
        // Line 80 of the picture, dot 40
        assert_eq!(when(&mut vdc, 0x3F), Some((25 + 80, 48 + 41)));

        // The 17th sprite is not seen.
        let row: Vec<[u16; 4]> = (0..17).map(|n| [100, n * 15, CODE, 0]).collect();
        let mut vdc = chip(control & !cr::COLLISION);
        vdc.vram[0x2000..0x2010].fill(0xFFFF);
        set_sprites(&mut vdc, &row[..16]);
        // The others are above the picture.
        run_field(&mut vdc);
        assert_eq!(when(&mut vdc, 0x3F), None);
        set_sprites(&mut vdc, &row);
        run_field(&mut vdc);
        let picture = run_field(&mut vdc);
        assert_eq!([picture[100][240], picture[100][241]], [0x101, BORDER]);
        assert!(when(&mut vdc, status::OVERFLOW).is_some());
    }

    #[test]
    fn copies() {
        let mut vdc = chip(0);
        run_field(&mut vdc);
        for (n, word) in vdc.vram[0x400..0x500].iter_mut().enumerate() {
            *word = n as u16;
        }
        // The sprite table: once, at the end of the picture
        set(&mut vdc, reg::DCR, dcr::SPRITES_IRQ | dcr::VRAM_IRQ);
        set(&mut vdc, reg::SATB, 0x400);
        let (line, _) = when(&mut vdc, status::SPRITES_COPIED).unwrap();
        // 256 words of 4 dots: 3 lines
        assert_eq!(line, 248 + 3);
        assert_eq!(vdc.sprite_table[..3], [0, 1, 2]);
        assert_eq!(vdc.sprite_table[255], 255);
        assert_eq!(when(&mut vdc, status::SPRITES_COPIED), None);

        // Three words within the memory, the source upwards and the target downwards
        set(&mut vdc, reg::DCR, dcr::VRAM_IRQ | dcr::TARGET_DOWN);
        set(&mut vdc, reg::SOUR, 0x410);
        set(&mut vdc, reg::DESR, 0x602);
        set(&mut vdc, reg::LENR, 2);
        assert_eq!(vdc.read(0), status::BUSY);
        assert_eq!(when(&mut vdc, status::VRAM_COPIED), Some((0, 12)));
        assert_eq!(vdc.vram[0x600..0x603], [0x12, 0x11, 0x10]);
        assert_eq!(vdc.read(0), 0);
    }

    #[test]
    fn a_running_copy_of_the_sprites_does_not_start_over() {
        let mut vdc = chip(0);
        set(&mut vdc, reg::DCR, dcr::SPRITES_REPEAT);
        vdc.start_sprite_copy();
        for _ in 0..256 {
            // A new field after every word
            assert!(vdc.sprite_copy_left > 0);
            (0..SPRITE_COPY_DOTS).for_each(|_| vdc.copy_sprites());
            if vdc.sprite_copy_left > 0 {
                vdc.start_sprite_copy();
            }
        }
        assert_eq!(vdc.sprite_copy_left, 0);
    }

    #[test]
    fn reading_sprites_takes_as_long_with_too_many_on_the_line() {
        for count in [16, 17] {
            let mut vdc = chip(cr::SPRITES);
            // The slowest memory: 16 dots for each part
            set(&mut vdc, reg::MWR, 3 << 2);
            for n in 0..count {
                vdc.sprite_table[n * 4] = vdc.line + 64;
            }
            vdc.part_dots = 1; // Left from the line before
            vdc.find_sprites();
            assert_eq!((vdc.parts.len(), vdc.part_dots), (16, 16), "{count}");
        }
    }

    #[test]
    fn the_program_waits_for_the_memory() {
        // Dots that an access takes in the middle of the picture
        let time = |control: u16, speed: u16| {
            let mut vdc = chip(control);
            set(&mut vdc, reg::MWR, speed);
            run_field(&mut vdc);
            let (mut start, mut longest) = (None, 0);
            run(&mut vdc, |vdc, line, dot| {
                if line == 100 && (60..200).contains(&dot) && !vdc.must_wait(2) {
                    longest = longest.max(dot - start.unwrap_or(dot));
                    set(vdc, reg::DATA, 1);
                    start = Some(dot);
                }
            });
            (longest, start)
        };
        assert_eq!(time(cr::BACKGROUND, 0).0, 2);
        assert_eq!(time(cr::BACKGROUND, 1).0, 8);
        // The slowest memory has no time for the program.
        assert_eq!(time(cr::BACKGROUND, 3), (0, Some(60)));
        // But it does without a picture.
        assert_eq!(time(0, 3).0, 1);
    }

    #[test]
    fn memory_accesses() {
        let mut vdc = chip(1 << 11);
        for (address, val) in [(0x1000, 0x1234), (0x8000, 1)] {
            set(&mut vdc, reg::MAWR, address);
            set(&mut vdc, reg::DATA, val);
            assert!(vdc.must_wait(3) && !vdc.must_wait(0));
            vdc.dot();
            assert!(!vdc.must_wait(3));
        }
        assert_eq!(vdc.vram[0x1000], 0x1234);
        // The address goes on by 32.
        assert_eq!(vdc.regs[reg::MAWR], 0x8020);
        vdc.vram[0x1020] = 0x5678;
        set(&mut vdc, reg::MARR, 0x1000);
        vdc.dot();
        vdc.write(0, reg::DATA as u8);
        let mut read = || {
            let val = [vdc.read(2), vdc.read(3)];
            vdc.dot();
            val
        };
        assert_eq!([read(), read()], [[0x34, 0x12], [0x78, 0x56]]);
    }

    #[test]
    fn words_do_the_same_as_two_bytes() {
        let mut bytes = chip(1 << 11);
        let mut words = bytes.clone();
        for (n, val) in [
            (reg::MAWR, 0x1000),
            (reg::DATA, 0x1234),
            (reg::MARR, 0x1000),
            (reg::BYR, 0xFFFF),
        ] {
            set(&mut bytes, n, val);
            words.write_word(0, n as u16);
            words.write_word(2, val);
            for vdc in [&mut bytes, &mut words] {
                vdc.dot();
            }
            assert_eq!(bytes.regs, words.regs);
        }
        assert_eq!(words.vram[0x1000], 0x1234);
        assert_eq!(words.read_word(2), 0x1234);
        // The high byte asks for the next word, but only when the data is selected.
        assert!(!words.must_wait(2));
        words.write_word(0, reg::DATA as u16);
        words.read_word(2);
        assert!(words.must_wait(2));
        // The status is in the low byte, and is cleared by reading it.
        words.dot();
        words.status = status::RASTER;
        assert_eq!([words.read_word(0), words.read_word(0)], [4, 0]);
    }
}
