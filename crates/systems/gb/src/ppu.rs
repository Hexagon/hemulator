//! Picture processing unit
//!
//! Emulated dot by dot. A line is 456 dots: the search for objects, then the
//! drawing with a pixel queue and a tile fetcher, whose waits make that part
//! longer, then the horizontal blanking.

use crate::Model;
use emu_core::serde_state::{big_array, blob, blob_array};
use serde::{Deserialize, Serialize};

pub const WIDTH: usize = 160;
pub const HEIGHT: usize = 144;
/// Dots of a line and of a picture
pub const LINE_DOTS: u16 = 456;
pub const FRAME_DOTS: u64 = 154 * LINE_DOTS as u64;

const LINES: u8 = 154;
const VBLANK_LINE: u8 = 144;

/// Dot where the mode for the search for objects shows up
const SEARCH_START: u16 = 4;
/// Dot where the drawing begins
const DRAW_START: u16 = SEARCH_START + 80;
/// Dots of the drawing before the first pixel leaves the queue
const DRAW_DELAY: u8 = 2;
/// Dots to fetch an object
const OBJECT_DOTS: u8 = 6;
/// Dots from the horizontal blanking until the CPU can use the colour memory
const COLOR_DELAY: u16 = 4;
/// Dots from the horizontal blanking until DMA to VRAM begins
const DMA_DELAY: u16 = 2;
const MAX_OBJECTS: usize = 10;

/// First position of a line. Positions below -8 are for the fine scrolling, the
/// ones after that show parts of objects at the left border.
const FIRST_POSITION: i16 = -16;
/// The window has not begun, so that its first line is 0.
const NO_WINDOW_LINE: u8 = 0xFF;
/// Last position in WX where the window can begin
const LAST_WINDOW: i16 = 166;
const LAST_POSITION: i16 = WIDTH as i16 - 1;

pub const INT_VBLANK: u8 = 0x01;
pub const INT_STAT: u8 = 0x02;

/// Bits of LCDC
mod lcdc {
    /// Background, or on the Game Boy Color its priority over objects
    pub const BACKGROUND: u8 = 0x01;
    pub const OBJECTS: u8 = 0x02;
    pub const TALL_OBJECTS: u8 = 0x04;
    pub const BACKGROUND_MAP: u8 = 0x08;
    pub const TILES: u8 = 0x10;
    pub const WINDOW: u8 = 0x20;
    pub const WINDOW_MAP: u8 = 0x40;
    pub const ON: u8 = 0x80;
}

/// Bits of the attributes of tiles and objects
mod attribute {
    pub const COLOR_PALETTE: u8 = 0x07;
    pub const BANK: u8 = 0x08;
    /// Palette of an object on the first Game Boy
    pub const PALETTE: u8 = 0x10;
    pub const FLIP_X: u8 = 0x20;
    pub const FLIP_Y: u8 = 0x40;
    pub const PRIORITY: u8 = 0x80;
}

/// An object that was found on the line
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct FoundObject {
    x: u8,
    index: u8,
}

/// A pixel of an object in the queue
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct ObjectPixel {
    color: u8,
    attributes: u8,
    index: u8,
}

/// Queue of background pixels. The next one is in bit 7.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct TileQueue {
    low: u8,
    high: u8,
    attributes: u8,
    count: u8,
}

/// Loads the tiles of the background and the window. Every step takes a dot.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Fetcher {
    step: u8,
    /// Pixels from where the drawing begins, left of the picture
    start: u8,
    tile: u8,
    attributes: u8,
    low: u8,
    high: u8,
}

/// Step at which a tile is complete and waits for the queue to become empty
const TILE_READY: u8 = 6;

/// State of the drawing of a line
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Drawing {
    is_active: bool,
    delay: u8,
    position: i16,
    /// The pixel for the fine scrolling was found.
    is_scrolled: bool,
    queue: TileQueue,
    fetcher: Fetcher,
    objects: [ObjectPixel; 8],
    /// Dots left to fetch the next object, while that is in progress
    object_dots: Option<u8>,
    object_row: [u8; 2],
    window: Window,
    /// Pixel that gets its colour in the next dot
    mixed: Option<MixedPixel>,
}

/// State of the window on a line
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Window {
    /// Tiles come from the window. That ends when it is turned off.
    is_active: bool,
    /// The position was reached. This stays when the window is turned off on the
    /// first Game Boy, and also when it is at the very end of the line.
    is_requested: bool,
    /// The first tile is fetched, and then replaces the pixels in the queue.
    is_starting: bool,
    /// Column of the window at the place where the drawing begins
    offset: u8,
}

/// A pixel of the background and one of an object, on the way to the display
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct MixedPixel {
    position: i16,
    color: u8,
    attributes: u8,
    object: ObjectPixel,
}

/// Colour memory of the Game Boy Color for the background or for objects
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ColorPalettes {
    #[serde(with = "big_array")]
    bytes: [u8; 64],
    /// Address, bit 7 to count up after a write
    index: u8,
}

impl ColorPalettes {
    fn new() -> Self {
        Self {
            bytes: [0xFF; 64],
            index: 0,
        }
    }

    fn write(&mut self, val: u8, is_blocked: bool) {
        if !is_blocked {
            self.bytes[self.index as usize & 63] = val;
        }
        if self.index & 0x80 != 0 {
            self.index = 0x80 | (self.index + 1) & 63;
        }
    }

    fn color(&self, palette: u8, color: u8) -> u32 {
        let index = (palette << 3 | color << 1) as usize;
        rgb(u16::from_le_bytes([
            self.bytes[index],
            self.bytes[index + 1],
        ]))
    }
}

/// 0xAARRGGBB of a colour with five bits for each component
fn rgb(val: u16) -> u32 {
    let component = |shift: u32| {
        let val = (val >> shift & 31) as u32;
        val << 3 | val >> 2
    };
    0xFF00_0000 | component(0) << 16 | component(5) << 8 | component(10)
}

const WHITE: u32 = 0xFFFF_FFFF;

/// 0xAARRGGBB of a shade in a palette of the first Game Boy
fn shade(palette: u8, color: u8) -> u32 {
    0xFFFF_FFFF - 0x55_5555 * (palette >> (color * 2) & 3) as u32
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ppu {
    model: Model,
    /// The functions of the Game Boy Color are in use
    pub is_color: bool,

    #[serde(with = "blob")]
    pub vram: Vec<u8>,
    vram_bank: u8,
    #[serde(with = "big_array")]
    pub oam: [u8; 160],

    pub lcdc: u8,
    stat_enable: u8,
    pub scy: u8,
    pub scx: u8,
    lyc: u8,
    pub wy: u8,
    pub wx: u8,
    bgp: u8,
    obp: [u8; 2],
    background_colors: ColorPalettes,
    object_colors: ColorPalettes,
    /// Objects further left are in front, as on the first Game Boy
    is_priority_by_position: bool,
    is_double_speed: bool,
    /// Dots that the drawing is later than what the CPU can see of it
    draw_shift: u16,
    /// Dot where LY changes
    line_start: u16,

    // --- Timing ---
    line: u8,
    dot: u16,
    /// The line where the display was turned on has no search for objects.
    is_first_line: bool,
    /// LY and the mode as the CPU sees them
    ly: u8,
    mode: u8,
    /// Mode that counts for the interrupt
    interrupt_mode: Option<u8>,
    /// Line that is compared with LYC
    compared_line: Option<u8>,
    is_line_equal: bool,
    /// Level of the interrupt. Only a rising edge requests one.
    is_stat_active: bool,
    /// Dot where the horizontal blanking began
    blank_dot: u16,
    is_vram_read_blocked: bool,
    is_vram_write_blocked: bool,
    is_oam_read_blocked: bool,
    is_oam_write_blocked: bool,

    /// Register that changes in the next dot
    late_write: Option<(u8, u8)>,
    /// LCDC without a delay
    written_lcdc: u8,
    /// SCX for the choice of the first pixel, without a delay
    fine_scroll: u8,
    /// WY as it is compared with LY in the middle of a line, and the dots until a
    /// change of WY gets there
    compared_wy: u8,
    compared_wy_delay: u8,

    // --- Drawing ---
    /// Height of objects when the search looked at the object before
    searched_height: u8,
    found: Vec<FoundObject>,
    drawing: Drawing,
    /// The top of the window was reached in this picture.
    is_window_reached: bool,
    /// Line of the window that was drawn last
    window_line: u8,

    // --- Output ---
    /// Requested interrupts, until the bus takes them
    pub interrupts: u8,
    /// A horizontal blanking has begun, until the bus takes it
    is_hblank_started: bool,
    /// The picture after the display was turned on is not shown.
    is_picture_hidden: bool,
    /// The picture that is being drawn. States from v0.0.43 and earlier have no
    /// pictures.
    #[serde(with = "blob_array", default = "blank_picture")]
    drawn: Picture,
    /// The last complete picture
    #[serde(with = "blob_array", default = "blank_picture")]
    picture: Picture,
}

type Picture = Box<[u32; WIDTH * HEIGHT]>;

fn blank_picture() -> Picture {
    Box::new([WHITE; WIDTH * HEIGHT])
}

impl Ppu {
    pub fn new(model: Model) -> Self {
        Self {
            model,
            is_color: model == Model::Cgb,
            vram: vec![0; 0x4000],
            vram_bank: 0,
            oam: [0; 160],
            lcdc: 0,
            stat_enable: 0,
            scy: 0,
            scx: 0,
            lyc: 0,
            wy: 0,
            wx: 0,
            bgp: 0,
            obp: [0; 2],
            background_colors: ColorPalettes::new(),
            object_colors: ColorPalettes::new(),
            is_priority_by_position: model != Model::Cgb,
            is_double_speed: false,
            draw_shift: 0,
            line_start: 0,
            line: 0,
            dot: 0,
            is_first_line: false,
            ly: 0,
            mode: 0,
            interrupt_mode: None,
            compared_line: Some(0),
            is_line_equal: true,
            is_stat_active: false,
            blank_dot: 0,
            is_vram_read_blocked: false,
            is_vram_write_blocked: false,
            is_oam_read_blocked: false,
            is_oam_write_blocked: false,
            late_write: None,
            written_lcdc: 0,
            fine_scroll: 0,
            compared_wy: 0,
            compared_wy_delay: 0,
            searched_height: 0,
            found: Vec::with_capacity(MAX_OBJECTS),
            drawing: Drawing::default(),
            is_window_reached: false,
            window_line: NO_WINDOW_LINE,
            interrupts: 0,
            is_hblank_started: false,
            is_picture_hidden: false,
            drawn: blank_picture(),
            picture: blank_picture(),
        }
    }

    fn is_on(&self) -> bool {
        self.lcdc & lcdc::ON != 0
    }

    /// The last complete picture as 0xAARRGGBB
    pub fn picture(&self) -> &[u32] {
        self.picture.as_slice()
    }

    /// A horizontal blanking has begun since the last call, as DMA to VRAM sees it.
    #[inline]
    pub fn take_hblank(&mut self) -> bool {
        self.is_hblank_started
            && self.dot >= self.blank_dot + DMA_DELAY - self.line_start / 2
            && std::mem::take(&mut self.is_hblank_started)
    }

    pub fn ly(&self) -> u8 {
        self.ly
    }

    /// Continue at this place, with the display on, as after the boot ROM.
    pub fn set_position(&mut self, line: u8, dot: u16) {
        self.line = line;
        self.dot = dot;
        self.ly = line;
        self.compared_line = Some(line);
        self.mode = if line >= VBLANK_LINE { 1 } else { 0 };
        self.interrupt_mode = Some(self.mode);
        self.is_first_line = false;
        self.update_stat();
        self.interrupts = 0;
    }

    /// At double speed the accesses of the CPU come at another time in relation to
    /// the drawing.
    pub fn set_double_speed(&mut self, is_double_speed: bool) {
        self.is_double_speed = is_double_speed;
        self.draw_shift = if is_double_speed { 3 } else { 0 };
        self.line_start = if is_double_speed { 2 } else { 0 };
    }

    // --- Timing ---

    /// Run for a dot.
    #[inline]
    pub fn tick(&mut self, is_oam_dma_active: bool) {
        if !self.is_on() {
            return;
        }
        self.dot += 1;
        if self.dot == LINE_DOTS {
            self.dot = 0;
            self.line += 1;
            if self.line == LINES {
                self.line = 0;
                self.is_window_reached = false;
                self.window_line = NO_WINDOW_LINE;
            }
            self.is_first_line = false;
        }
        if self.compared_wy_delay > 0 {
            self.compared_wy_delay -= 1;
            if self.compared_wy_delay == 0 {
                self.compared_wy = self.wy;
            }
        }
        let is_window_check = match self.model {
            Model::Dmg => matches!(self.dot, 2 | 454),
            Model::Cgb if self.is_double_speed => matches!(self.dot, 4 | 455),
            Model::Cgb => matches!(self.dot, 1 | 453),
        };
        if is_window_check {
            self.check_window_top();
        }
        if self.line < VBLANK_LINE {
            self.tick_visible(is_oam_dma_active);
        } else if self.dot <= 12 {
            self.tick_blank();
        }
        if let Some((register, val)) = self.late_write.take() {
            self.change_register(register, val);
        }
    }

    /// The window begins at the line where WY equals LY.
    fn check_window_top(&mut self) {
        if self.line < VBLANK_LINE && self.lcdc & lcdc::WINDOW != 0 && self.wy == self.line {
            self.is_window_reached = true;
        }
    }

    fn change_register(&mut self, register: u8, val: u8) {
        match register {
            0x40 => {
                let changes = self.lcdc ^ val;
                self.lcdc = val;
                if changes & lcdc::WINDOW != 0 {
                    self.switch_window();
                }
            }
            0x42 => self.scy = val,
            0x43 => self.scx = val,
            0x4A => self.wy = val,
            _ => self.wx = val,
        }
    }

    /// Change a register in the next dot, or at once while the display is off.
    fn change_late(&mut self, register: u8, val: u8) {
        if self.is_on() {
            self.late_write = Some((register, val));
        } else {
            self.change_register(register, val);
        }
    }

    fn tick_visible(&mut self, is_oam_dma_active: bool) {
        if self.drawing.is_active {
            self.draw_dot();
            return;
        }
        if self.dot == self.line_start {
            self.ly = self.line;
            self.is_oam_write_blocked = self.model == Model::Cgb;
            if self.line == 0 {
                self.interrupt_mode = None;
            } else {
                self.interrupt_mode = Some(2);
            }
            if !self.is_double_speed {
                self.mode = 0;
                self.is_oam_read_blocked = true;
                if self.line != 0 {
                    self.compared_line = None;
                }
            }
            self.update_stat();
        }
        match self.dot {
            SEARCH_START if !self.is_first_line => {
                self.mode = 2;
                self.interrupt_mode = Some(2);
                self.compared_line = Some(self.line);
                self.is_oam_read_blocked = true;
                self.is_oam_write_blocked = true;
                self.update_stat();
                self.interrupt_mode = None;
                self.update_stat();
                self.found.clear();
                self.searched_height = 0;
            }
            DRAW_START => {
                self.mode = 3;
                self.interrupt_mode = None;
                self.is_vram_read_blocked = true;
                self.is_vram_write_blocked = true;
                self.is_oam_read_blocked = true;
                self.is_oam_write_blocked = true;
                self.update_stat();
            }
            _ => {}
        }
        if self.dot == DRAW_START + self.draw_shift {
            self.start_drawing();
        }
        if !self.is_first_line && !is_oam_dma_active {
            let dots = self.dot.wrapping_sub(SEARCH_START + self.line_start);
            if dots < 80 && dots & 1 == 0 {
                self.search((dots / 2) as u8);
            }
        }
        if self.dot == DRAW_START - 4 && !self.is_first_line {
            self.is_vram_read_blocked = self.model != Model::Cgb;
            self.is_oam_write_blocked = self.model == Model::Cgb;
        }
    }

    fn tick_blank(&mut self) {
        if self.dot == self.line_start {
            self.ly = self.line;
            if !self.is_double_speed {
                self.compared_line = None;
            }
            // The interrupt for the search for objects comes here too.
            if self.line == VBLANK_LINE && self.model == Model::Cgb {
                self.interrupt_mode = Some(2);
            }
            self.update_stat();
        }
        match self.dot {
            4 => {
                self.compared_line = Some(self.line);
                if self.line == VBLANK_LINE {
                    self.interrupt_mode = Some(2);
                    self.update_stat();
                    self.mode = 1;
                    self.interrupt_mode = Some(1);
                    self.interrupts |= INT_VBLANK;
                    self.finish_picture();
                } else if self.line == LINES - 1 {
                    self.ly = 0;
                }
            }
            // The last line is line 0 already, as far as the CPU can see.
            8 if self.line == LINES - 1 => self.compared_line = None,
            12 if self.line == LINES - 1 => self.compared_line = Some(0),
            _ => return,
        }
        self.update_stat();
    }

    fn update_stat(&mut self) {
        self.is_line_equal = self.compared_line == Some(self.lyc);
        let enable = self.stat_enable;
        let is_active = self
            .interrupt_mode
            .is_some_and(|mode| mode < 3 && enable & 0x08 << mode != 0)
            || self.is_line_equal && enable & 0x40 != 0;
        if is_active && !self.is_stat_active {
            self.interrupts |= INT_STAT;
        }
        self.is_stat_active = is_active;
    }

    fn finish_picture(&mut self) {
        if !std::mem::take(&mut self.is_picture_hidden) {
            std::mem::swap(&mut self.drawn, &mut self.picture);
        } else if self.model != Model::Cgb {
            self.picture.fill(WHITE);
        }
    }

    fn turn_on(&mut self) {
        self.line = 0;
        self.dot = SEARCH_START;
        self.is_first_line = true;
        self.is_picture_hidden = true;
        self.is_window_reached = false;
        self.window_line = NO_WINDOW_LINE;
        self.drawing = Drawing::default();
        self.check_window_top();
        self.found.clear();
        self.compared_line = Some(0);
        self.interrupt_mode = None;
        self.update_stat();
    }

    fn turn_off(&mut self) {
        self.ly = 0;
        self.mode = 0;
        self.interrupt_mode = None;
        self.blank_dot = 0;
        self.drawing.is_active = false;
        self.is_vram_read_blocked = false;
        self.is_vram_write_blocked = false;
        self.is_oam_read_blocked = false;
        self.is_oam_write_blocked = false;
        self.picture.fill(WHITE);
        let is_active = self.is_line_equal && self.stat_enable & 0x40 != 0;
        self.is_stat_active = is_active;
    }

    // --- Objects ---

    fn object_height(&self) -> u8 {
        if self.lcdc & lcdc::TALL_OBJECTS != 0 {
            16
        } else {
            8
        }
    }

    /// Look whether an object is on this line.
    fn search(&mut self, index: u8) {
        let entry = &self.oam[index as usize * 4..][..2];
        let row = self.line.wrapping_add(16).wrapping_sub(entry[0]);
        let height = self.object_height();
        // The Game Boy Color looks at the height twice.
        let is_looking_twice = self.model == Model::Cgb && !self.is_double_speed;
        let is_there = row < height || is_looking_twice && row < self.searched_height;
        self.searched_height = height;
        if is_there && self.found.len() < MAX_OBJECTS {
            self.found.push(FoundObject { x: entry[1], index });
        }
    }

    /// Address of the line of the object in VRAM
    fn object_address(&self, object: FoundObject) -> usize {
        let entry = &self.oam[object.index as usize * 4..][..4];
        let (y, tile, attributes) = (entry[0], entry[2], entry[3]);
        let height = self.object_height();
        let mut row = self.line.wrapping_add(16).wrapping_sub(y) & (height - 1);
        if attributes & attribute::FLIP_Y != 0 {
            row ^= height - 1;
        }
        let tile = if height == 16 { tile & 0xFE } else { tile };
        let mut address = (tile as usize) << 4 | (row as usize) << 1;
        if self.is_color && attributes & attribute::BANK != 0 {
            address |= 0x2000;
        }
        address
    }

    /// Put the pixels of an object into the queue.
    fn load_object(&mut self, object: FoundObject) {
        let attributes = self.oam[object.index as usize * 4 + 3];
        let [mut low, mut high] = self.drawing.object_row;
        if attributes & attribute::FLIP_X != 0 {
            (low, high) = (low.reverse_bits(), high.reverse_bits());
        }
        for (n, pixel) in self.drawing.objects.iter_mut().enumerate() {
            let color = low >> (7 - n) & 1 | (high >> (7 - n) & 1) << 1;
            let is_in_front = !self.is_priority_by_position && object.index < pixel.index;
            if color != 0 && (pixel.color == 0 || is_in_front) {
                *pixel = ObjectPixel {
                    color,
                    attributes,
                    index: object.index,
                };
            }
        }
    }

    // --- Drawing ---

    fn start_drawing(&mut self) {
        // The leftmost object is next, at the end of the list.
        self.found
            .sort_by_key(|object| std::cmp::Reverse((object.x, object.index)));
        let is_window = self.drawing.window.is_requested && self.lcdc & lcdc::WINDOW != 0;
        if is_window {
            self.window_line = self.window_line.wrapping_add(1);
        }
        self.drawing = Drawing {
            is_active: true,
            window: Window {
                is_active: is_window,
                offset: 8 + (self.scx & 7),
                ..Window::default()
            },
            delay: if self.model == Model::Cgb {
                DRAW_DELAY - 1
            } else {
                DRAW_DELAY
            },
            position: FIRST_POSITION,
            queue: TileQueue {
                count: 8,
                ..TileQueue::default()
            },
            ..Drawing::default()
        };
    }

    fn draw_dot(&mut self) {
        if let Some(pixel) = self.drawing.mixed.take() {
            self.color_pixel(pixel);
            if self.drawing.position == WIDTH as i16 {
                self.drawing.is_active = false;
                return;
            }
        }
        if self.drawing.delay > 0 {
            self.drawing.delay -= 1;
            return;
        }
        if self.drawing.position <= -8 && !self.drawing.is_scrolled {
            // The search for the pixel can take more than one round.
            if (self.drawing.position as u8 ^ self.fine_scroll) & 7 == 0 {
                self.drawing.is_scrolled = true;
                self.drawing.position = -8;
            } else if self.drawing.position == -8 {
                self.drawing.position = FIRST_POSITION;
            }
        }
        self.start_window();
        if self.drawing.window.is_starting {
            self.fetch_window_start();
        } else if !self.fetch_object() {
            if self.drawing.queue.count > 0 {
                self.draw_pixel();
            }
            self.fetch_tile();
        }
        // The blanking begins a dot before the last pixel, or with it.
        if self.model == Model::Cgb {
            if self.drawing.position == LAST_POSITION + 1 {
                self.start_blank();
            }
        } else if self.drawing.position == LAST_POSITION && !self.is_waiting() {
            self.start_blank();
        }
    }

    /// The pixel at this position is not drawn in the next dot.
    fn is_waiting(&self) -> bool {
        self.drawing.queue.count == 0
            || match self.drawing.object_dots {
                None => self.is_object_start(),
                Some(0) => self
                    .found
                    .iter()
                    .rev()
                    .nth(1)
                    .is_some_and(|object| self.is_here(object)),
                Some(_) => true,
            }
    }

    /// The horizontal blanking begins while the last pixel is on its way.
    fn start_blank(&mut self) {
        self.mode = 0;
        self.blank_dot = self.dot;
        self.interrupt_mode = Some(0);
        self.is_vram_read_blocked = false;
        self.is_vram_write_blocked = false;
        self.is_oam_read_blocked = false;
        self.is_oam_write_blocked = false;
        self.is_hblank_started = true;
        self.update_stat();
    }

    fn is_window_on(&self) -> bool {
        self.lcdc & lcdc::WINDOW != 0
    }

    /// Look whether the window begins after the pixel at this position.
    fn check_window(&mut self, position: i16) {
        let is_reached =
            self.is_window_reached || self.is_window_on() && self.compared_wy == self.line;
        if position != self.wx as i16 || !is_reached || position > LAST_WINDOW {
            return;
        }
        let window = &self.drawing.window;
        let is_idle = !window.is_active && !window.is_requested;
        if is_idle && self.is_window_on() {
            self.drawing.window.is_requested = true;
            self.drawing.window.is_active = true;
            self.window_line = self.window_line.wrapping_add(1);
        } else if self.model != Model::Cgb && (is_idle || position == LAST_WINDOW) {
            self.drawing.window.is_requested = true;
        }
    }

    fn start_window(&mut self) {
        let is_too_late = self.model != Model::Cgb && self.drawing.position == LAST_POSITION;
        let is_on = self.is_window_on();
        let Drawing {
            window,
            fetcher,
            position,
            object_dots,
            ..
        } = &mut self.drawing;
        if !window.is_requested {
            return;
        }
        if !is_too_late {
            window.is_requested = false;
            if window.is_active {
                window.is_starting = true;
                window.offset = (-*position) as u8;
                *fetcher = Fetcher::default();
                *object_dots = None;
            }
        }
        window.is_active &= is_on;
    }

    /// The window was turned on or off.
    fn switch_window(&mut self) {
        let is_on = self.is_window_on();
        let window = &mut self.drawing.window;
        if !is_on {
            window.is_active &= window.is_requested && self.drawing.is_active;
        } else if window.is_requested && !window.is_active {
            window.is_active = true;
            self.window_line = self.window_line.wrapping_add(1);
        }
    }

    /// Fetch the first tile. Meanwhile there are no pixels, unless the window was
    /// turned off on the Game Boy Color.
    fn fetch_window_start(&mut self) {
        let is_window_on = self.written_lcdc & lcdc::WINDOW != 0;
        if self.model == Model::Cgb && !is_window_on && !self.is_object_start() {
            self.draw_pixel();
        }
        if self.drawing.fetcher.step == TILE_READY - 1 {
            self.drawing.queue.count = 0;
        }
        if self.drawing.queue.count == 0 {
            self.drawing.fetcher.step = TILE_READY - 1;
        }
        self.fetch_tile();
        if self.drawing.queue.count == 8 && self.drawing.fetcher.step == 0 {
            self.drawing.window.is_starting = false;
        }
    }

    fn is_object_start(&self) -> bool {
        // The first Game Boy does not fetch objects that are turned off.
        let is_fetching = self.model == Model::Cgb || self.lcdc & lcdc::OBJECTS != 0;
        is_fetching && self.found.last().is_some_and(|object| self.is_here(object))
    }

    fn is_here(&self, object: &FoundObject) -> bool {
        object.x as i16 == self.drawing.position + 8
    }

    /// Fetch the object that begins here. True if that needs this dot.
    fn fetch_object(&mut self) -> bool {
        if self.drawing.object_dots.is_none() && !self.is_object_start() {
            return false;
        }
        let Some(&object) = self.found.last() else {
            return false;
        };
        let drawing = &mut self.drawing;
        match &mut drawing.object_dots {
            // The tile of the background has to be complete before that.
            None => {
                if drawing.fetcher.step < TILE_READY - 1 || drawing.queue.count == 0 {
                    self.fetch_tile();
                } else {
                    drawing.object_dots = Some(OBJECT_DOTS - 1);
                    self.fetch_tile();
                }
                true
            }
            Some(0) => {
                drawing.object_dots = None;
                self.found.pop();
                self.load_object(object);
                self.fetch_object()
            }
            Some(dots) => {
                *dots -= 1;
                match *dots {
                    2 => self.drawing.object_row[0] = self.vram[self.object_address(object)],
                    0 => self.drawing.object_row[1] = self.vram[self.object_address(object) | 1],
                    _ => {}
                }
                true
            }
        }
    }

    fn fetch_tile(&mut self) {
        match self.drawing.fetcher.step {
            1 => {
                let start = self.drawing.fetcher.start;
                let window = &self.drawing.window;
                let (map, x, y) = if window.is_active {
                    let x = start.wrapping_add(window.offset);
                    (lcdc::WINDOW_MAP, x, self.window_line)
                } else {
                    let is_late = start != 0 && self.model != Model::Cgb;
                    let x = self.scx.wrapping_add(start + is_late as u8);
                    let y = self.scy.wrapping_add(self.line);
                    (lcdc::BACKGROUND_MAP, x, y)
                };
                let column = if window.is_starting { 0 } else { x >> 3 };
                let base = if self.lcdc & map != 0 { 0x1C00 } else { 0x1800 };
                let address = base | (y as usize >> 3) << 5 | column as usize;
                self.drawing.fetcher.tile = self.vram[address];
                self.drawing.fetcher.attributes = if self.is_color {
                    self.vram[0x2000 | address]
                } else {
                    0
                };
            }
            3 => self.drawing.fetcher.low = self.vram[self.tile_address()],
            5 => self.drawing.fetcher.high = self.vram[self.tile_address() | 1],
            _ => {}
        }
        let Drawing {
            fetcher,
            queue,
            position,
            ..
        } = &mut self.drawing;
        fetcher.step = (fetcher.step + 1).min(TILE_READY);
        if fetcher.step == TILE_READY && queue.count == 0 {
            let is_flipped = fetcher.attributes & attribute::FLIP_X != 0;
            let flip = |val: u8| if is_flipped { val.reverse_bits() } else { val };
            *queue = TileQueue {
                low: flip(fetcher.low),
                high: flip(fetcher.high),
                attributes: fetcher.attributes,
                count: 8,
            };
            fetcher.step = 0;
            fetcher.start = (*position + 8).max(0) as u8;
        }
    }

    /// Address of the line of the tile in VRAM
    fn tile_address(&self) -> usize {
        let fetcher = &self.drawing.fetcher;
        let mut row = if self.drawing.window.is_active {
            self.window_line
        } else {
            self.scy.wrapping_add(self.line)
        } & 7;
        if fetcher.attributes & attribute::FLIP_Y != 0 {
            row ^= 7;
        }
        let mut address = (fetcher.tile as usize) << 4 | (row as usize) << 1;
        if self.lcdc & lcdc::TILES == 0 && fetcher.tile < 0x80 {
            address |= 0x1000;
        }
        if fetcher.attributes & attribute::BANK != 0 {
            address |= 0x2000;
        }
        address
    }

    fn draw_pixel(&mut self) {
        let drawing = &mut self.drawing;
        let queue = &mut drawing.queue;
        let color = queue.low >> 7 | queue.high >> 7 << 1;
        queue.low <<= 1;
        queue.high <<= 1;
        queue.count -= 1;
        let position = drawing.position;
        drawing.position += 1;
        if position < -8 {
            return;
        }
        // Objects that are turned off here do not appear later either.
        while self
            .found
            .last()
            .is_some_and(|object| object.x as i16 <= position + 8)
        {
            self.found.pop();
        }
        let drawing = &mut self.drawing;
        let object = drawing.objects[0];
        drawing.objects.rotate_left(1);
        drawing.objects[7] = ObjectPixel::default();
        drawing.mixed = Some(MixedPixel {
            position,
            color,
            attributes: drawing.queue.attributes,
            object,
        });
    }

    fn color_pixel(&mut self, pixel: MixedPixel) {
        let MixedPixel {
            position,
            mut color,
            attributes,
            object,
        } = pixel;
        self.check_window(position + 8);
        if position < 0 {
            return;
        }
        let is_background_on = self.lcdc & lcdc::BACKGROUND != 0;
        if !self.is_color && !is_background_on {
            color = 0;
        }
        let is_covered = color != 0
            && is_background_on
            && (object.attributes | attributes) & attribute::PRIORITY != 0;
        let is_object = object.color != 0 && self.lcdc & lcdc::OBJECTS != 0 && !is_covered;

        let palette_number = (object.attributes & attribute::PALETTE != 0) as u8;
        let pixel = if self.is_color {
            if is_object {
                let palette = object.attributes & attribute::COLOR_PALETTE;
                self.object_colors.color(palette, object.color)
            } else {
                let palette = attributes & attribute::COLOR_PALETTE;
                self.background_colors.color(palette, color)
            }
        } else {
            let palette = if is_object {
                self.obp[palette_number as usize]
            } else {
                self.bgp
            };
            let color = if is_object { object.color } else { color };
            if self.model != Model::Cgb {
                shade(palette, color)
            } else {
                // The palettes choose from the colours that the boot ROM set.
                let color = palette >> (color * 2) & 3;
                if is_object {
                    self.object_colors.color(palette_number, color)
                } else {
                    self.background_colors.color(0, color)
                }
            }
        };
        self.drawn[self.line as usize * WIDTH + position as usize] = pixel;
    }

    // --- Access by the CPU ---

    pub fn read_vram(&self, address: u16) -> u8 {
        if self.is_vram_read_blocked {
            return 0xFF;
        }
        self.vram[self.vram_index(address)]
    }

    pub fn write_vram(&mut self, address: u16, val: u8) {
        if !self.is_vram_write_blocked {
            let index = self.vram_index(address);
            self.vram[index] = val;
        }
    }

    /// Read VRAM even while the CPU cannot.
    pub fn peek_vram(&self, address: u16) -> u8 {
        self.vram[self.vram_index(address)]
    }

    /// The horizontal blanking has begun, or the display is off.
    pub fn is_blank(&self) -> bool {
        !self.is_on() || self.line < VBLANK_LINE && self.mode == 0 && self.dot > DRAW_START
    }

    fn vram_index(&self, address: u16) -> usize {
        (self.vram_bank as usize) << 13 | address as usize & 0x1FFF
    }

    pub fn read_oam(&self, address: u16) -> u8 {
        if self.is_oam_read_blocked {
            return 0xFF;
        }
        match self.oam.get(address as usize & 0xFF) {
            Some(&val) => val,
            None if self.model == Model::Cgb => address as u8 & 0xF0 | address as u8 >> 4 & 15,
            None => 0,
        }
    }

    pub fn write_oam(&mut self, address: u16, val: u8) {
        if !self.is_oam_write_blocked {
            if let Some(byte) = self.oam.get_mut(address as usize & 0xFF) {
                *byte = val;
            }
        }
    }

    pub fn read_register(&self, address: u16) -> u8 {
        match address as u8 {
            0x40 => self.lcdc,
            0x41 => 0x80 | self.stat_enable | (self.is_line_equal as u8) << 2 | self.mode,
            0x42 => self.scy,
            0x43 => self.scx,
            0x44 => self.ly,
            0x45 => self.lyc,
            0x47 => self.bgp,
            0x48 => self.obp[0],
            0x49 => self.obp[1],
            0x4A => self.wy,
            0x4B => self.wx,
            _ if self.model != Model::Cgb => 0xFF,
            0x4F => 0xFE | self.vram_bank,
            0x68 => 0x40 | self.background_colors.index,
            0x69 if self.is_color => self.read_color(&self.background_colors),
            0x6A => 0x40 | self.object_colors.index,
            0x6B if self.is_color => self.read_color(&self.object_colors),
            0x6C => 0xFE | self.is_priority_by_position as u8,
            _ => 0xFF,
        }
    }

    /// The colour memory stays in use a little longer than VRAM.
    fn are_colors_blocked(&self) -> bool {
        let start = DRAW_START + self.line_start;
        self.is_on()
            && self.line < VBLANK_LINE
            && self.dot >= start
            && (self.mode == 3 || self.dot < self.blank_dot + COLOR_DELAY - self.line_start)
    }

    fn read_color(&self, palettes: &ColorPalettes) -> u8 {
        if self.are_colors_blocked() {
            0xFF
        } else {
            palettes.bytes[palettes.index as usize & 63]
        }
    }

    pub fn write_register(&mut self, address: u16, val: u8) {
        let is_blocked = self.are_colors_blocked();
        match address as u8 {
            0x40 => {
                let was_on = self.is_on();
                self.written_lcdc = val;
                if was_on && val & lcdc::ON != 0 {
                    if self.model == Model::Cgb {
                        // The other bits take a dot more.
                        let early = lcdc::TILES | lcdc::TALL_OBJECTS;
                        self.lcdc = self.lcdc & !early | val & early;
                        self.change_late(0x40, val);
                    } else {
                        self.change_register(0x40, val);
                    }
                    return;
                }
                self.lcdc = val;
                if was_on {
                    self.turn_off();
                } else if self.is_on() {
                    self.turn_on();
                }
            }
            0x41 => {
                if self.model != Model::Cgb && self.is_on() {
                    // For a moment everything is enabled.
                    self.stat_enable = 0x58 | self.stat_enable & 0x20;
                    self.update_stat();
                }
                self.stat_enable = val & 0x78;
                if self.is_on() {
                    self.update_stat();
                }
            }
            0x42 | 0x43 => {
                if address as u8 == 0x43 {
                    self.fine_scroll = val;
                }
                if self.model == Model::Cgb {
                    self.change_late(address as u8, val);
                } else {
                    self.change_register(address as u8, val);
                }
            }
            0x45 => {
                self.lyc = val;
                if self.is_on() {
                    self.update_stat();
                }
            }
            0x47 => self.bgp = val,
            0x48 => self.obp[0] = val,
            0x49 => self.obp[1] = val,
            0x4A => {
                self.change_late(0x4A, val);
                if !self.is_on() {
                    self.compared_wy = val;
                    return;
                }
                self.compared_wy_delay = match self.model {
                    Model::Cgb if !self.is_double_speed => 5,
                    _ => 2,
                };
            }
            0x4B => self.change_late(0x4B, val),
            _ if self.model != Model::Cgb => {}
            0x4F if self.is_color => self.vram_bank = val & 1,
            0x68 => self.background_colors.index = val & 0xBF,
            0x69 => self.background_colors.write(val, is_blocked),
            0x6A => self.object_colors.index = val & 0xBF,
            0x6B => self.object_colors.write(val, is_blocked),
            0x6C => self.is_priority_by_position = val & 1 != 0,
            _ => {}
        }
    }

    // --- Damage to OAM on the first Game Boy ---

    /// Row of OAM that the search for objects reads, as an index of its words
    fn searched_row(&self) -> Option<usize> {
        let is_searching = self.is_on()
            && self.model != Model::Cgb
            && self.line < VBLANK_LINE
            && !self.is_first_line
            && self.dot < DRAW_START - 4;
        is_searching.then(|| self.dot as usize / 4 * 4)
    }

    fn oam_word(&self, index: usize) -> u16 {
        u16::from_le_bytes([self.oam[index * 2], self.oam[index * 2 + 1]])
    }

    fn set_oam_word(&mut self, index: usize, val: u16) {
        self.oam[index * 2..][..2].copy_from_slice(&val.to_le_bytes());
    }

    fn copy_oam_words(&mut self, from: usize, to: usize, count: usize) {
        self.oam.copy_within(from * 2..(from + count) * 2, to * 2);
    }

    /// The CPU writes to OAM during the search, or has an address of it on the
    /// bus while it counts.
    pub fn disturb_by_write(&mut self) {
        if let Some(row @ 4..) = self.searched_row() {
            let (a, b, c) = (
                self.oam_word(row),
                self.oam_word(row - 4),
                self.oam_word(row - 2),
            );
            self.set_oam_word(row, (a ^ c) & (b ^ c) ^ c);
            self.copy_oam_words(row - 3, row + 1, 3);
        }
    }

    /// The CPU reads OAM during the search.
    pub fn disturb_by_read(&mut self) {
        if let Some(row @ 4..) = self.searched_row() {
            let (a, b, c) = (
                self.oam_word(row),
                self.oam_word(row - 4),
                self.oam_word(row - 2),
            );
            self.set_oam_word(row, b | a & c);
            self.copy_oam_words(row - 3, row + 1, 3);
        }
    }

    /// The CPU reads OAM during the search and counts the address too. This comes
    /// in addition to the effect of the read.
    pub fn disturb_by_counting_read(&mut self) {
        if let Some(row @ 16..=72) = self.searched_row() {
            let (a, b, c, d) = (
                self.oam_word(row - 8),
                self.oam_word(row - 4),
                self.oam_word(row),
                self.oam_word(row - 2),
            );
            self.set_oam_word(row - 4, b & (a | c | d) | a & c & d);
            self.copy_oam_words(row - 4, row, 4);
            self.copy_oam_words(row - 4, row - 8, 4);
        }
    }

    // --- Inspection ---

    /// Colours of the background and of the objects
    pub fn palettes(&self) -> (Vec<u32>, Vec<u32>) {
        if self.is_color {
            let all = |palettes: &ColorPalettes| {
                (0..32)
                    .map(|n| palettes.color(n >> 2, n & 3))
                    .collect::<Vec<_>>()
            };
            (all(&self.background_colors), all(&self.object_colors))
        } else {
            let all = |palette: u8| (0..4).map(move |color| shade(palette, color));
            (
                all(self.bgp).collect(),
                self.obp.iter().flat_map(|&palette| all(palette)).collect(),
            )
        }
    }
}
