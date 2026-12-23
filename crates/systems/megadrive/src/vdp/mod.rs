//! VDP of the Mega Drive (315-5313)
//!
//! The chip is emulated access by access: [`slots`] has the schedule of the video
//! memory, and everything the chip does happens in one of those accesses. What the
//! program changes in the middle of a line, and when its writes get through the
//! FIFO, follows from that.

mod ports;
mod render;
mod slots;

pub use render::color;

use serde::{Deserialize, Serialize};
use slots::{Layout, Slot};

/// Master clocks of a line
pub const LINE_CLOCKS: u64 = 3420;

/// Pixels of the raster, with borders, in the mode with 40 cells
pub const RASTER_WIDTH: usize = 13 + 320 + 14;
/// Lines of the raster above the picture
const RASTER_TOP: usize = 64;
const RASTER_LINES: usize = RASTER_TOP + 268;
/// Pixels left of the picture
const BORDER_LEFT: usize = 13;
/// Access in which the first pixels of the raster are shown
const FIRST_SHOWN: usize = 6;

/// Where DMA reads the words it copies to video memory
pub trait DmaSource {
    fn read_dma(&self, addr: u32) -> u16;
}

/// Registers by number
mod reg {
    pub const MODE_1: usize = 0;
    pub const MODE_2: usize = 1;
    pub const PLANE_A: usize = 2;
    pub const WINDOW: usize = 3;
    pub const PLANE_B: usize = 4;
    pub const SPRITES: usize = 5;
    pub const BACKDROP: usize = 7;
    pub const LINE_INTERRUPT: usize = 10;
    pub const MODE_3: usize = 11;
    pub const MODE_4: usize = 12;
    pub const H_SCROLL: usize = 13;
    pub const INCREMENT: usize = 15;
    pub const PLANE_SIZE: usize = 16;
    pub const WINDOW_X: usize = 17;
    pub const WINDOW_Y: usize = 18;
    pub const DMA_LENGTH: usize = 19;
    pub const DMA_SOURCE: usize = 21;
}

/// A word on its way to video memory
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct FifoEntry {
    /// Clock from which it can be written
    ready: u64,
    address: u32,
    val: u16,
    code: u8,
    /// The first byte is written already.
    is_half_done: bool,
}

/// A sprite whose pixels are fetched for the next line
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct LineSprite {
    /// Address of the pixels of its leftmost column on this line
    pattern: u16,
    /// Position; 0 hides the sprites after it
    x: u16,
    /// Palette and priority in the upper bits
    attributes: u8,
    is_flipped: bool,
    /// Size in cells
    width: u8,
    height: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Vdp {
    #[serde(with = "emu_core::serde_state::blob")]
    vram: Vec<u8>,
    cram: Vec<u16>,
    vsram: Vec<u16>,
    regs: [u8; 24],
    is_pal: bool,

    // --- Position ---
    /// Clock at which the next access begins
    clock: u64,
    slot: usize,
    v_counter: u16,

    // --- Control port ---
    address: u32,
    address_latch: u32,
    code: u8,
    code_latch: u8,
    /// The second word of a command is still to come.
    is_command_pending: bool,
    hv_latch: u16,

    // --- Data port ---
    fifo: [FifoEntry; 4],
    /// Where the next word goes. Old entries stay readable.
    fifo_next: usize,
    fifo_count: usize,
    read_buffer: u16,
    is_read_ready: bool,
    is_read_half_done: bool,
    is_dma_running: bool,

    // --- Interrupts ---
    line_counter: u8,
    is_line_interrupt_pending: bool,
    is_frame_interrupt_pending: bool,
    /// When the last vertical interrupt began
    frame_interrupt_clock: u64,
    level: u8,
    previous_level: u8,
    level_clock: u64,

    // --- Drawing ---
    is_odd_field: bool,
    is_sprite_overflow: bool,
    is_sprite_collision: bool,
    /// Vertical scroll in use for each plane
    vscroll: [u16; 2],
    hscroll: [u16; 2],
    /// Name table entries last read, and the line within their cells
    cells: [u16; 2],
    cell_line: u16,
    is_window: bool,
    /// Two pairs of cells for each plane; the upper half is the newer one.
    plane_pixels: [[u8; 32]; 2],
    /// Y, size and link of the sprites. The chip keeps its own copy of them.
    sprite_cache: Vec<[u8; 4]>,
    /// Sprites found on the next line, and the next sprite to look at
    found: Vec<u8>,
    scan_next: Option<u8>,
    info_slot: usize,
    line_sprites: Vec<LineSprite>,
    /// Sprite and column within it whose pixels come next
    draw_sprite: usize,
    draw_column: u8,
    /// A sprite at X 0 hides those after it, if there was another before it.
    can_mask: bool,
    is_masked: bool,
    sprite_pixels: Vec<u8>,
    /// Pixels of the current line that are drawn but not shown yet
    #[serde(with = "emu_core::serde_state::blob")]
    line: Vec<u16>,
    /// Debug register
    test: u16,
    /// Word written to CRAM in this access
    cram_dot: Option<u16>,

    // --- Output ---
    raster_line: usize,
    #[serde(skip, default = "empty_raster")]
    raster: Vec<u32>,
    #[serde(skip, default = "empty_widths")]
    widths: Vec<u16>,
    #[serde(skip)]
    is_frame_ready: bool,
}

fn empty_raster() -> Vec<u32> {
    vec![0xFF00_0000; RASTER_WIDTH * RASTER_LINES * 2]
}

fn empty_widths() -> Vec<u16> {
    vec![256; RASTER_LINES]
}

/// Copy of the state for the tile viewer and the debugger
#[derive(Debug, Clone)]
pub struct VdpView {
    pub vram: Vec<u8>,
    pub cram: Vec<u16>,
    pub regs: [u8; 24],
}

impl Vdp {
    pub fn new(is_pal: bool) -> Self {
        Self {
            vram: vec![0; 0x1_0000],
            cram: vec![0; 64],
            vsram: vec![0; 40],
            regs: [0; 24],
            is_pal,
            clock: 0,
            slot: 0,
            v_counter: 0,
            address: 0,
            address_latch: 0,
            code: 0,
            code_latch: 0,
            is_command_pending: false,
            hv_latch: 0,
            fifo: Default::default(),
            fifo_next: 0,
            fifo_count: 0,
            read_buffer: 0,
            is_read_ready: false,
            is_read_half_done: false,
            is_dma_running: false,
            line_counter: 0,
            is_line_interrupt_pending: false,
            is_frame_interrupt_pending: false,
            frame_interrupt_clock: 0,
            level: 0,
            previous_level: 0,
            level_clock: 0,
            is_odd_field: false,
            is_sprite_overflow: false,
            is_sprite_collision: false,
            vscroll: [0; 2],
            hscroll: [0; 2],
            cells: [0; 2],
            cell_line: 0,
            is_window: false,
            plane_pixels: [[0; 32]; 2],
            sprite_cache: vec![[0; 4]; 80],
            found: Vec::with_capacity(20),
            scan_next: None,
            info_slot: 0,
            line_sprites: Vec::with_capacity(20),
            draw_sprite: 0,
            draw_column: 0,
            can_mask: false,
            is_masked: false,
            sprite_pixels: vec![0; 320],
            line: vec![0; RASTER_WIDTH],
            test: 0,
            cram_dot: None,
            raster_line: RASTER_TOP,
            raster: empty_raster(),
            widths: empty_widths(),
            is_frame_ready: false,
        }
    }

    // --- Modes ---

    fn layout(&self) -> &'static Layout {
        if self.regs[reg::MODE_4] & 0x01 != 0 {
            &slots::WIDE
        } else {
            &slots::NARROW
        }
    }

    /// The mode of the Mega Drive, not the ones of older consoles
    fn is_mode_5(&self) -> bool {
        self.regs[reg::MODE_2] & 0x04 != 0
    }

    fn is_double_height(&self) -> bool {
        self.regs[reg::MODE_4] & 0x06 == 0x06
    }

    /// Lines of the picture
    fn height(&self) -> u16 {
        if self.regs[reg::MODE_2] & 0x08 != 0 {
            240
        } else {
            224
        }
    }

    /// The chip fetches a picture, and there is little room for others. On the
    /// line before the first one it already looks for sprites.
    fn is_drawing(&self) -> bool {
        self.regs[reg::MODE_2] & 0x44 == 0x44
            && (self.v_counter < self.height() || self.v_counter == 0x1FF)
    }

    /// The V counter jumps from the first value to the second.
    fn v_jump(&self) -> (u16, u16) {
        match (self.is_pal, self.height() == 240) {
            (true, true) => (0x10B, 0x1D2),
            (true, false) => (0x103, 0x1CA),
            (false, true) => (0x100, 0x1FA),
            (false, false) => (0x0EB, 0x1E5),
        }
    }

    // --- Time ---

    pub fn clock(&self) -> u64 {
        self.clock
    }

    /// Do all accesses that are over at `target`.
    pub fn run_to(&mut self, target: u64, source: &impl DmaSource) {
        while self.clock + self.layout().clocks[self.slot] as u64 <= target {
            self.step(source);
        }
    }

    /// Do one access.
    fn step(&mut self, source: &impl DmaSource) {
        let layout = self.layout();
        let slot = self.slot;
        self.begin_slot(layout, slot);
        if self.is_drawing() {
            self.access(layout.active[slot]);
        } else {
            self.access(layout.blank[slot]);
        }
        // DMA reads the next word at the same time.
        if self.is_dma_running && self.is_bus_dma() && self.fifo_count < 4 {
            let is_refresh =
                !self.is_drawing() && slot > 0 && layout.blank[slot - 1] == Slot::Refresh
                    || self.is_drawing() && layout.active[slot] == Slot::Refresh;
            if !is_refresh {
                self.fetch_dma_word(source);
            }
        }
        self.show(layout, slot);

        self.clock += layout.clocks[slot] as u64;
        self.slot += 1;
        if self.slot >= layout.count {
            self.slot = 0;
        }
        if self.slot == layout.line_change {
            self.next_line();
        }
    }

    /// Events that are bound to a position on the line
    fn begin_slot(&mut self, layout: &Layout, slot: usize) {
        if slot == 0 {
            self.info_slot = 0;
            self.line_sprites.clear();
            if self.v_counter == self.height() && self.is_mode_5() {
                self.begin_vertical_blank();
            }
        }
        if slot == layout.sprite_draw {
            self.sprite_pixels.fill(0);
            self.draw_sprite = 0;
            self.draw_column = 0;
            self.is_masked = false;
        }
        if slot == layout.sprite_scan {
            self.found.clear();
            self.scan_next = Some(0);
        }
        if slot == layout.vscroll_latch && self.regs[reg::MODE_3] & 0x04 == 0 {
            self.vscroll = [self.vsram[0], self.vsram[1]];
        }
        if slot == FIRST_SHOWN {
            let line = (self.v_counter as usize + RASTER_TOP) & 0x1FF;
            self.raster_line = line.min(RASTER_LINES - 1);
            self.widths[self.raster_line] = layout.width as u16;
        }
    }

    fn begin_vertical_blank(&mut self) {
        self.is_frame_interrupt_pending = true;
        self.frame_interrupt_clock = self.clock;
        self.is_odd_field = self.regs[reg::MODE_4] & 0x02 != 0 && !self.is_odd_field;
        self.update_level();
    }

    fn next_line(&mut self) {
        let (from, to) = self.v_jump();
        self.v_counter = (self.v_counter + 1) & 0x1FF;
        if self.v_counter == from {
            self.v_counter = to;
        }
        if self.v_counter == 0x1C0 || self.v_counter == to {
            self.is_frame_ready = true;
        }
        if self.v_counter > self.height() {
            self.line_counter = self.regs[reg::LINE_INTERRUPT];
        } else if self.line_counter > 0 {
            self.line_counter -= 1;
        } else {
            self.line_counter = self.regs[reg::LINE_INTERRUPT];
            self.is_line_interrupt_pending = true;
            self.update_level();
        }
    }

    // --- Interrupts ---

    fn update_level(&mut self) {
        let level = if self.is_frame_interrupt_pending && self.regs[reg::MODE_2] & 0x20 != 0 {
            6
        } else if self.is_line_interrupt_pending && self.regs[reg::MODE_1] & 0x10 != 0 {
            4
        } else {
            0
        };
        if level != self.level {
            self.previous_level = self.level;
            self.level = level;
            self.level_clock = self.clock;
        }
    }

    /// Interrupt level for the 68000 at a time the chip has reached. The lines
    /// take a moment to change, so an interrupt that the program enables comes
    /// one instruction later.
    pub fn interrupt_level(&self, now: u64) -> u8 {
        const DELAY: u64 = 2 * 7;
        if now < self.level_clock + DELAY {
            self.previous_level
        } else {
            self.level
        }
    }

    /// The 68000 takes an interrupt. The chip does not look at which one: it
    /// ends the one it asks for now.
    pub fn acknowledge_interrupt(&mut self) {
        match self.level {
            6 => self.is_frame_interrupt_pending = false,
            4 => self.is_line_interrupt_pending = false,
            _ => {}
        }
        self.update_level();
    }

    /// The interrupt line of the Z80 is active for one line.
    pub fn z80_interrupt(&self, now: u64) -> bool {
        self.frame_interrupt_clock > 0
            && now >= self.frame_interrupt_clock
            && now < self.frame_interrupt_clock + LINE_CLOCKS
    }

    // --- Frames ---

    /// Whether a frame has ended since the last call
    pub fn take_frame_ready(&mut self) -> bool {
        std::mem::take(&mut self.is_frame_ready)
    }

    /// The last frame without borders: width, height and pixels
    pub fn picture(&self) -> (usize, usize, Vec<u32>) {
        let height = self.height() as usize;
        let lines = RASTER_TOP..RASTER_TOP + height;
        // If the width changed within the frame, the narrow lines are stretched.
        let width = self.widths[lines.clone()].iter().max();
        let width = width.map_or(320, |&width| width as usize);
        let fields = 1 + self.is_double_height() as usize;
        let mut pixels = Vec::with_capacity(width * height * fields);
        for line in lines {
            for field in 0..fields {
                let start = (line * 2 + field) * RASTER_WIDTH + BORDER_LEFT;
                let own_width = self.widths[line] as usize;
                if own_width == width {
                    pixels.extend_from_slice(&self.raster[start..start + width]);
                } else {
                    let raster = &self.raster;
                    pixels.extend((0..width).map(|x| raster[start + x * own_width / width]));
                }
            }
        }
        (width, height * fields, pixels)
    }

    pub fn view(&self) -> VdpView {
        VdpView {
            vram: self.vram.clone(),
            cram: self.cram.clone(),
            regs: self.regs,
        }
    }
}
