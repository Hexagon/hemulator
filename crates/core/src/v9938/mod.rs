//! Yamaha V9938 video display processor, of the MSX2
//!
//! The successor of the TMS9918A: it has all modes of its predecessor and adds
//! - bitmap modes of 256 or 512 dots per line with 4, 16 or 256 colors, and a
//!   text mode with 80 columns
//! - a palette of 16 out of 512 colors
//! - sprites with a color per line, 8 of them on a line
//! - 128 KB of video RAM
//! - a command engine that moves blocks, fills and draws lines
//! - vertical scrolling, 212 lines, interlace, and an interrupt at any line
//!
//! # Timing
//! The chip counts 1368 ticks of 21.48 MHz per line, 6 per cycle of a 3.58 MHz
//! CPU. The owner calls [`V9938::advance`] as the CPU runs, before it accesses
//! the ports. Lines are drawn as the beam reaches them, and register writes
//! within a line take effect from the position of the beam on. Commands take as
//! long as on the chip, which depends on the display mode and the sprites.
//!
//! # References
//! - Yamaha, *V9938 MSX-VIDEO Technical Data Book*
//!   (<https://map.grauw.nl/resources/video/v9938/v9938.xhtml>)
//! - [V9938 VRAM timings](https://map.grauw.nl/articles/vdp-vram-timing/)
//! - openMSX, for the position of the interrupts and the display in a frame

mod command;
mod render;
#[cfg(test)]
mod tests;

use crate::types::Frame;
use command::{CommandEngine, Slots};
use render::{SpriteLine, EMPTY_SPRITE_LINE};
use serde::{Deserialize, Serialize};

/// Ticks per line
pub const LINE_TICKS: u64 = 1368;
/// Lines per frame at 60 Hz
pub const LINES_NTSC: u16 = 262;
/// Lines per frame at 50 Hz
pub const LINES_PAL: u16 = 313;
/// Size of the video RAM
pub const VRAM_SIZE: usize = 0x2_0000;

/// Dots of the display, in the resolution of the widest modes
const DISPLAY_WIDTH: usize = 512;
/// Dots of border on each side
const BORDER: usize = 16;
/// Width of the picture with its border. The other modes have dots of twice the
/// width.
pub const PICTURE_WIDTH: usize = DISPLAY_WIDTH + 2 * BORDER;
/// Lines of the picture with its border, without interlace
pub const PICTURE_LINES: usize = 240;

/// Where the left border begins. The chip prepares the line here.
const LEFT_BORDER: u64 = 202;
/// First dot of the picture
const PICTURE_START: u64 = LEFT_BORDER + 24;
/// End of the picture
const PICTURE_END: u64 = PICTURE_START + PICTURE_WIDTH as u64 * 2;
/// First dot of the display, if R18 does not move it
const DISPLAY_START: u64 = PICTURE_START + BORDER as u64 * 2;
/// The match with R19 comes a bit before the end of the display
const LINE_MATCH: u64 = 1254;

/// Bits that exist in the control registers
const REGISTER_MASKS: [u8; 24] = [
    0x7E, 0x7B, 0x7F, 0xFF, 0x3F, 0xFF, 0x3F, 0xFF, 0xFB, 0xBF, 0x07, 0x03, 0xFF, 0xFF, 0x07, 0x0F,
    0x0F, 0xBF, 0xFF, 0xFF, 0x3F, 0x3F, 0x3F, 0xFF,
];

/// Palette after a reset, as `0xGRB`
const DEFAULT_PALETTE: [u16; 16] = [
    0x000, 0x000, 0x611, 0x733, 0x117, 0x327, 0x151, 0x627, 0x171, 0x373, 0x661, 0x664, 0x411,
    0x265, 0x555, 0x777,
];

/// Display mode, selected by the bits M1-M5 of R0 and R1
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    /// SCREEN 0, 40 columns
    Text1,
    /// SCREEN 0, 80 columns
    Text2,
    /// SCREEN 3
    Multicolor,
    /// SCREEN 1
    Graphic1,
    /// SCREEN 2
    Graphic2,
    /// SCREEN 4
    Graphic3,
    /// SCREEN 5: 256 dots, 16 colors
    Graphic4,
    /// SCREEN 6: 512 dots, 4 colors
    Graphic5,
    /// SCREEN 7: 512 dots, 16 colors
    Graphic6,
    /// SCREEN 8: 256 dots, 256 colors
    Graphic7,
    /// Combinations of the bits without a meaning
    Undefined,
}

impl Mode {
    fn from_registers(r0: u8, r1: u8) -> Self {
        // M5 M4 M3 M1 M2
        match r0 << 1 & 0x1C | r1 >> 3 & 0x03 {
            0b0_0010 => Self::Text1,
            0b0_1010 => Self::Text2,
            0b0_0001 => Self::Multicolor,
            0b0_0000 => Self::Graphic1,
            0b0_0100 => Self::Graphic2,
            0b0_1000 => Self::Graphic3,
            0b0_1100 => Self::Graphic4,
            0b1_0000 => Self::Graphic5,
            0b1_0100 => Self::Graphic6,
            0b1_1100 => Self::Graphic7,
            _ => Self::Undefined,
        }
    }

    pub fn is_text(self) -> bool {
        matches!(self, Self::Text1 | Self::Text2)
    }

    /// The video RAM is read from two banks at once
    fn is_planar(self) -> bool {
        matches!(self, Self::Graphic6 | Self::Graphic7)
    }

    /// A mode that the TMS9918A does not have
    fn is_new(self) -> bool {
        !matches!(
            self,
            Self::Text1 | Self::Multicolor | Self::Graphic1 | Self::Graphic2
        )
    }

    fn has_sprites(self) -> bool {
        !self.is_text() && self != Self::Undefined
    }

    /// Sprite mode 2
    fn has_multicolored_sprites(self) -> bool {
        self.has_sprites() && self.is_new()
    }
}

/// Place of an address in the RAM in the planar modes, where the even bytes are
/// in the lower half and the odd bytes in the upper half
fn planar(address: usize) -> usize {
    (address >> 1 & 0xFFFF) | (address & 1) << 16
}

/// What happens at certain positions of each line
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Event {
    LineStart,
    LeftBorder,
    LineMatch,
    PictureEnd,
}

/// V9938 state
#[derive(Clone, Serialize, Deserialize)]
pub struct V9938 {
    #[serde(with = "crate::serde_state::blob")]
    vram: Vec<u8>,
    registers: [u8; 24],
    palette: [u16; 16],
    status0: u8,
    /// FH in S1
    line_flag: bool,
    /// Coordinates in S3-S6
    collision: [u16; 2],

    // Ports
    address: u16,
    read_buffer: u8,
    /// First byte of a register, address or palette write
    latch: u8,
    control_second: bool,
    palette_second: bool,
    /// MXC in R45: the CPU accesses the expansion RAM, which does not exist
    expansion_access: bool,

    commands: CommandEngine,

    // Beam
    now: u64,
    next_event: (u64, Event),
    /// Counts from the vertical synchronization
    raster: u16,
    lines_per_frame: u16,
    /// Counts from the first line of the display. Negative above it.
    display_line: i32,
    in_display: bool,
    odd_field: bool,
    interlaced: bool,
    blink: bool,
    /// Frames until `blink` changes, 0 if it does not
    blink_frames: u8,
    frames: u64,

    // Register values that the chip only looks at once per line
    mode: Mode,
    blanked: bool,
    sprites_enabled: bool,
    horizontal_adjust: u8,

    #[serde(with = "crate::serde_state::big_array")]
    sprite_line: SpriteLine,
    picture: Frame,
    /// Dots of the current line that have been drawn
    drawn: usize,
}

impl Default for V9938 {
    fn default() -> Self {
        Self::new()
    }
}

impl V9938 {
    pub fn new() -> Self {
        Self {
            vram: vec![0; VRAM_SIZE],
            registers: [0; 24],
            palette: DEFAULT_PALETTE,
            status0: 0,
            line_flag: false,
            collision: [0; 2],
            address: 0,
            read_buffer: 0,
            latch: 0,
            control_second: false,
            palette_second: false,
            expansion_access: false,
            commands: CommandEngine::default(),
            now: 0,
            next_event: (LEFT_BORDER, Event::LeftBorder),
            raster: 0,
            lines_per_frame: LINES_NTSC,
            display_line: i32::MIN / 2,
            in_display: false,
            odd_field: false,
            interlaced: false,
            blink: false,
            blink_frames: 0,
            frames: 0,
            mode: Mode::Graphic1,
            blanked: true,
            sprites_enabled: true,
            horizontal_adjust: 7,
            sprite_line: EMPTY_SPRITE_LINE,
            picture: Frame::new(PICTURE_WIDTH as u32, PICTURE_LINES as u32),
            drawn: 0,
        }
    }

    /// The reset line sets the registers. The video RAM keeps its contents.
    pub fn reset(&mut self) {
        let vram = std::mem::take(&mut self.vram);
        *self = Self {
            vram,
            ..Self::new()
        };
    }

    // ── State for the owner ───────────────────────────────────────────────────

    /// Frames drawn since the reset. The picture is complete when this changes.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// The picture, [`PICTURE_WIDTH`] wide. With interlace it has twice as many
    /// lines as without.
    pub fn picture(&self) -> &Frame {
        &self.picture
    }

    pub fn lines_per_frame(&self) -> u16 {
        self.lines_per_frame
    }

    /// Level of the interrupt output, which is active until the program reads the
    /// status register
    pub fn interrupt_line(&self) -> bool {
        self.status0 & 0x80 != 0 && self.registers[1] & 0x20 != 0
            || self.line_flag && self.registers[0] & 0x10 != 0
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn vram(&self) -> &[u8] {
        &self.vram
    }

    pub fn registers(&self) -> &[u8] {
        &self.registers
    }

    /// The palette as ARGB
    pub fn palette(&self) -> [u32; 16] {
        self.colors()
    }

    // ── Time ──────────────────────────────────────────────────────────────────

    /// Let a number of ticks pass
    #[inline]
    pub fn advance(&mut self, ticks: u32) {
        let target = self.now + ticks as u64;
        while self.next_event.0 <= target {
            self.now = self.next_event.0;
            self.handle_event();
        }
        self.now = target;
    }

    fn handle_event(&mut self) {
        let line_start = self.now - self.now % LINE_TICKS;
        self.next_event = match self.next_event.1 {
            Event::LineStart => {
                self.start_line();
                (line_start + LEFT_BORDER, Event::LeftBorder)
            }
            Event::LeftBorder => {
                self.prepare_line();
                let adjust = self.horizontal_adjust as u64 * 4;
                (line_start + LINE_MATCH + adjust - 28, Event::LineMatch)
            }
            Event::LineMatch => {
                self.match_line();
                (line_start + PICTURE_END, Event::PictureEnd)
            }
            Event::PictureEnd => {
                self.draw_until(PICTURE_WIDTH);
                (line_start + LINE_TICKS, Event::LineStart)
            }
        };
    }

    fn start_line(&mut self) {
        self.drawn = 0;
        self.raster += 1;
        if self.raster >= self.lines_per_frame {
            self.raster = 0;
            self.start_frame();
        }
    }

    fn start_frame(&mut self) {
        self.frames += 1;
        self.lines_per_frame = self.selected_lines();
        self.odd_field = !self.odd_field;
        self.interlaced = self.registers[9] & 0x08 != 0;
        if self.blink_frames > 0 {
            self.blink_frames -= 1;
            if self.blink_frames == 0 {
                self.blink = !self.blink;
                let times = self.registers[13];
                self.blink_frames = if self.blink { times >> 4 } else { times & 15 } * 10;
            }
        }
        let lines = PICTURE_LINES as u32 * if self.interlaced { 2 } else { 1 };
        if self.picture.height != lines {
            self.picture = Frame::new(PICTURE_WIDTH as u32, lines);
        }
    }

    fn selected_lines(&self) -> u16 {
        if self.registers[9] & 0x02 != 0 {
            LINES_PAL
        } else {
            LINES_NTSC
        }
    }

    fn prepare_line(&mut self) {
        self.run_commands();
        self.mode = Mode::from_registers(self.registers[0], self.registers[1]);
        self.blanked = self.registers[1] & 0x40 == 0;
        self.sprites_enabled = self.registers[8] & 0x02 == 0;
        self.horizontal_adjust = self.registers[18] & 0x0F ^ 7;
        if self.registers[0] & 0x10 == 0 {
            self.line_flag = false;
        }

        // All vertical positions follow from a counter that starts at a line in
        // the upper border
        let vertical_adjust = (self.registers[18] >> 4 ^ 7) as u16;
        let tall = self.registers[9] & 0x80 != 0;
        if self.raster == 8 + vertical_adjust {
            let border = if self.registers[9] & 0x02 != 0 {
                44
            } else {
                17
            };
            self.display_line = -(border + if tall { 0 } else { 10 });
        } else {
            self.display_line += 1;
        }
        if self.display_line == 0 {
            self.in_display = true;
        } else if self.display_line == if tall { 212 } else { 192 } {
            self.in_display = false;
            self.status0 |= 0x80;
        }
        self.evaluate_sprites();
    }

    fn match_line(&mut self) {
        // The comparison goes on below the display, up to the next start of the
        // counter
        let line = self.registers[19].wrapping_sub(self.registers[23]) as i32;
        if self.display_line == line {
            self.line_flag = true;
        }
    }

    fn shows_picture(&self) -> bool {
        self.in_display && !self.blanked
    }

    /// First line of the frame that is in the picture
    fn first_picture_line(&self) -> u16 {
        if self.lines_per_frame == LINES_PAL {
            45
        } else {
            18
        }
    }

    /// Draw the current line up to a dot of the picture
    fn draw_until(&mut self, end: usize) {
        let start = self.drawn;
        self.drawn = start.max(end);
        let Some(y) = self.raster.checked_sub(self.first_picture_line()) else {
            return;
        };
        let mut y = y as usize;
        if y >= PICTURE_LINES || start >= end {
            return;
        }
        if self.interlaced {
            y = y * 2 + self.odd_field as usize;
        }
        self.run_commands();
        let mut line = [0; PICTURE_WIDTH];
        self.draw_line(&mut line);
        let row = y * PICTURE_WIDTH;
        self.picture.pixels[row + start..row + end].copy_from_slice(&line[start..end]);
    }

    /// Draw what the beam has passed, before something changes the picture
    fn draw_passed(&mut self) {
        let tick = self.now % LINE_TICKS;
        if tick > PICTURE_START && self.now < self.next_event.0 && self.drawn < PICTURE_WIDTH {
            let end = (tick - PICTURE_START) as usize / 2;
            self.draw_until(end.min(PICTURE_WIDTH));
        }
    }

    fn slots(&self) -> Slots {
        match (self.shows_picture(), self.sprites_enabled) {
            (false, _) => Slots::Blank,
            (true, false) => Slots::WithoutSprites,
            (true, true) => Slots::WithSprites,
        }
    }

    fn run_commands(&mut self) {
        if self.commands.busy {
            let slots = self.slots();
            self.commands
                .run(&mut self.vram, self.mode, slots, self.now);
        }
    }

    // ── Ports ─────────────────────────────────────────────────────────────────

    /// Write port 0-3: video RAM, control, palette and indirect register access
    pub fn write_port(&mut self, port: u8, value: u8) {
        match port & 3 {
            0 => {
                self.control_second = false;
                self.write_data(value);
            }
            1 => self.write_control(value),
            2 => self.write_palette(value),
            _ => {
                self.latch = value;
                let pointer = self.registers[17];
                self.write_register(pointer & 0x3F, value);
                if pointer & 0x80 == 0 {
                    self.registers[17] = (pointer + 1) & 0x3F;
                }
            }
        }
    }

    /// Read port 0 (video RAM) or 1 (status)
    pub fn read_port(&mut self, port: u8) -> u8 {
        self.control_second = false;
        match port & 3 {
            0 => {
                let value = self.read_buffer;
                self.read_ahead();
                value
            }
            1 => self.read_status(self.registers[15]),
            _ => 0xFF,
        }
    }

    fn vram_address(&self) -> usize {
        let address = (self.registers[14] as usize) << 14 | self.address as usize;
        if self.mode.is_planar() {
            planar(address)
        } else {
            address
        }
    }

    fn next_address(&mut self) {
        self.address = (self.address + 1) & 0x3FFF;
        // In the modes of the TMS9918A the address stays in its 16 KB
        if self.address == 0 && self.mode.is_new() {
            self.registers[14] = (self.registers[14] + 1) & 0x07;
        }
    }

    fn read_ahead(&mut self) {
        self.run_commands();
        self.read_buffer = if self.expansion_access {
            0xFF
        } else {
            self.vram[self.vram_address()]
        };
        self.next_address();
    }

    fn write_data(&mut self, value: u8) {
        self.run_commands();
        self.read_buffer = value;
        if !self.expansion_access {
            let address = self.vram_address();
            self.vram[address] = value;
        }
        self.next_address();
    }

    fn write_control(&mut self, value: u8) {
        self.control_second = !self.control_second;
        if self.control_second {
            self.latch = value;
        } else if value & 0x80 == 0 {
            self.address = (value as u16 & 0x3F) << 8 | self.latch as u16;
            if value & 0x40 == 0 {
                self.read_ahead();
            }
        } else if value & 0x40 == 0 {
            self.write_register(value & 0x3F, self.latch);
        }
    }

    fn write_palette(&mut self, value: u8) {
        self.palette_second = !self.palette_second;
        if self.palette_second {
            // Red and blue
            self.latch = value;
        } else {
            self.draw_passed();
            let index = self.registers[16];
            self.palette[index as usize] = u16::from_be_bytes([value, self.latch]) & 0x777;
            self.registers[16] = (index + 1) & 0x0F;
        }
    }

    fn write_register(&mut self, register: u8, value: u8) {
        if let 32..=46 = register {
            self.run_commands();
            if register == 45 {
                self.expansion_access = value & 0x40 != 0;
            }
            let (now, slots) = (self.now, self.slots());
            self.commands
                .write(register - 32, value, self.mode, now, slots);
            // A byte from the CPU goes to the RAM right away
            self.run_commands();
            return;
        }
        let Some(&mask) = REGISTER_MASKS.get(register as usize) else {
            return;
        };
        let value = value & mask;
        let old = self.registers[register as usize];
        if value != old {
            self.draw_passed();
            self.registers[register as usize] = value;
        }
        match register {
            0 if value & 0x10 == 0 => self.line_flag &= old & 0x10 == 0,
            9 => {
                // The length of the frame can change until its end
                let lines = self.selected_lines();
                if self.raster + 1 < lines {
                    self.lines_per_frame = lines;
                }
            }
            13 => {
                // On first, if that has a time at all
                self.blink = value & 0xF0 != 0;
                self.blink_frames = if self.blink && value & 0x0F != 0 {
                    (value >> 4) * 10
                } else {
                    0
                };
            }
            16 => self.palette_second = false,
            _ => {}
        }
    }

    /// The beam is outside the display to the left or right
    fn in_horizontal_blank(&self) -> bool {
        let (text, blank) = if self.mode.is_text() {
            (36, 404)
        } else {
            (0, 312)
        };
        let width = if self.mode.is_text() { 960 } else { 1024 };
        let display_end = DISPLAY_START + self.horizontal_adjust as u64 * 4 - 28 + text + width;
        (self.now + LINE_TICKS - display_end) % LINE_TICKS < blank
    }

    fn in_vertical_blank(&self) -> bool {
        // The flag goes down a line before the display
        !(self.in_display || self.display_line == -1)
    }

    fn read_status(&mut self, register: u8) -> u8 {
        self.run_commands();
        match register {
            0 => {
                let status = self.status0;
                self.status0 &= 0x1F;
                status
            }
            1 => {
                let flag = self.line_flag as u8;
                if self.registers[0] & 0x10 != 0 {
                    self.line_flag = false;
                }
                // Bits 1-5 are the version of the chip, 0 for the V9938
                flag
            }
            2 => {
                let flags = [
                    self.commands.busy,
                    self.odd_field,
                    true,
                    true,
                    self.commands.border_found,
                    self.in_horizontal_blank(),
                    self.in_vertical_blank(),
                    self.commands.transfer_ready,
                ];
                (0..8).fold(0, |value, bit| value | (flags[bit] as u8) << bit)
            }
            3 => self.collision[0] as u8,
            4 => (self.collision[0] >> 8) as u8 | 0xFE,
            5 => std::mem::take(&mut self.collision)[1] as u8,
            6 => (self.collision[1] >> 8) as u8 | 0xFC,
            7 => {
                let color = self.commands.color;
                self.commands.byte_transferred();
                self.run_commands();
                color
            }
            8 => self.commands.border_x() as u8,
            9 => {
                self.commands.border_found = false;
                (self.commands.border_x() >> 8) as u8 | 0xFE
            }
            _ => 0xFF,
        }
    }

    /// Replace the state with a saved one, if it can be one of this chip
    pub fn restore(&mut self, state: Self) -> Result<(), &'static str> {
        let (width, lines) = (state.picture.width, state.picture.height);
        let expected = PICTURE_LINES as u32 * if state.interlaced { 2 } else { 1 };
        if state.vram.len() != VRAM_SIZE
            || (width, lines) != (PICTURE_WIDTH as u32, expected)
            || state.picture.pixels.len() != (width * lines) as usize
        {
            return Err("the video memory has the wrong size");
        }
        let late = state.next_event.0.saturating_sub(state.now) > LINE_TICKS;
        if late || state.next_event.0 < state.now || state.horizontal_adjust > 15 {
            return Err("the position of the beam is impossible");
        }
        *self = state;
        for (register, mask) in self.registers.iter_mut().zip(REGISTER_MASKS) {
            *register &= mask;
        }
        self.address &= 0x3FFF;
        self.drawn = self.drawn.min(PICTURE_WIDTH);
        Ok(())
    }
}
