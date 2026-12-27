//! MARIA: the 7800's video chip.
//!
//! MARIA has no sprites or tiles as such. For every line it reads a *display
//! list* of objects from memory and draws them, in order, into a line buffer
//! that is shown during the next line. A *display list list* (DLL) divides the
//! picture into zones of up to 16 lines and points to the display list of each.
//! While MARIA reads memory the CPU is stopped.
//!
//! The chip is independent of the console: [`Maria::step`] runs it for two of
//! its clocks (7.16 MHz, 454 per line), and [`Maria::run_dma`] gets a function
//! that reads the bus. Picture lines are made pixel by pixel, so color changes
//! in the middle of a line show where they happen.
//!
//! ```text
//! $20      BACKGRND      background color
//! $21-$3F  PnCn          three colors of palette n = 0-7 at $20 + 4n
//! $24      WSYNC         stop the CPU until the next line
//! $28      MSTAT         bit 7: vertical blank (read)
//! $2C/$30  DPPH/DPPL     address of the display list list
//! $34      CHARBASE      page of the graphics in indirect mode
//! $3C      CTRL          color kill, DMA, character width, border,
//!                        kangaroo mode, read mode
//! ```

use emu_core::serde_state::blob;
use serde::{Deserialize, Serialize};

/// Clocks per line
pub const LINE_CLOCKS: u16 = 454;
/// Picture size in pixels. A pixel takes one clock.
pub const LINE_WIDTH: usize = 320;
const HBLANK_CLOCKS: u16 = LINE_CLOCKS - LINE_WIDTH as u16;

/// Cells of a line buffer: 160 pixels, or 320 in pairs
const CELLS: usize = 160;

/// The line with which vertical blank ends. MARIA reads the first DLL entry in
/// it, and builds the first picture line in the next.
const FIRST_LINE: u16 = 16;
/// Clock of the line at which the vertical blank flag changes
const VBLANK_CLOCK: u16 = 38;

/// Clock of the line at which DMA stops the CPU, and the same in
/// [`FIRST_LINE`]
const DMA_START: u16 = 34;
const FIRST_DMA_START: u16 = 48;
/// MARIA cuts DMA off when the line buffers change places. Graphics have to be
/// read by the first of these clocks, and the CPU gets the bus back at the
/// second. Both are counted from the start of the line in which DMA began, and
/// lie in the next one.
const DRAW_LIMIT: u16 = 467;
const DMA_LIMIT: u16 = 463;
/// The byte that MARIA is reading at the cut-off is still drawn, but in the line
/// buffer after the right one. It has been read by this clock.
const LATE_LIMIT: u16 = DRAW_LIMIT + GRAPHICS_READ;

/// Clocks that DMA takes
const STARTUP: u16 = 16;
const HEADER: u16 = 8;
const EXTENDED_HEADER: u16 = 10;
const GRAPHICS_READ: u16 = 3;
/// More at the end of a zone
const ZONE_END: u16 = 6;
/// From the end of DMA to a display list interrupt
const INTERRUPT_DELAY: u16 = 8;

/// Clocks that a color or CTRL has been in effect when its write ends
const COLOR_AGE: u16 = 4;
const CTRL_AGE: u16 = 2;

const WSYNC: u8 = 0x04;
const MSTAT: u8 = 0x08;
const DPPH: u8 = 0x0C;
const DPPL: u8 = 0x10;
const CHARBASE: u8 = 0x14;
const CTRL: u8 = 0x1C;

const VBLANK: u8 = 0x80;

/// Television standard of the console
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Standard {
    #[default]
    Ntsc,
    Pal,
}

impl Standard {
    /// MARIA's clock in Hz: twice the color clock
    pub fn clock(self) -> f64 {
        match self {
            Standard::Ntsc => 7_159_090.0,
            Standard::Pal => 7_093_788.0,
        }
    }

    pub fn lines(self) -> u16 {
        match self {
            Standard::Ntsc => 263,
            Standard::Pal => 313,
        }
    }

    /// Line with which vertical blank starts
    fn vblank_line(self) -> u16 {
        self.lines() - 5
    }

    /// Lines in the picture. Without the overscan at both ends, which few
    /// televisions show.
    pub fn height(self) -> usize {
        match self {
            Standard::Ntsc => 240,
            Standard::Pal => 288,
        }
    }

    /// First line of the picture
    fn top(self) -> u16 {
        match self {
            Standard::Ntsc => 19,
            Standard::Pal => 21,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Standard::Ntsc => "NTSC",
            Standard::Pal => "PAL",
        }
    }
}

/// A line buffer. A cell holds a palette (bits 2-4) and color (bits 0-1), where
/// color 0 is the background.
type LineBuffer = Vec<u8>;

/// A byte of graphics that came too late for its line
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct LateByte {
    data: u8,
    x: u8,
    palette: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Maria {
    standard: Standard,
    /// Color registers; those of the unused addresses mirror BACKGRND
    colors: [u8; 32],
    control: u8,
    charbase: u8,
    dpp: u16,

    line: u16,
    clock: u16,
    frames: u64,

    /// DLL entry and what it says: display list, holey DMA flags, and the line
    /// within the zone, counted down
    dll: u16,
    display_list: u16,
    holey: u8,
    offset: u8,
    /// Write mode of the last extended header: two pixels per byte
    write_mode: bool,

    /// DMA has to start as soon as the CPU has finished its cycle
    dma_due: bool,
    /// Clock at which the CPU gets the bus back
    dma_end: u16,
    /// The CPU waits for the next line
    wsync: bool,
    /// An interrupt was requested, and comes at this clock
    nmi: bool,
    #[serde(default)]
    nmi_clock: u16,

    /// Line buffers: one is shown while the other one is filled
    #[serde(with = "blob")]
    shown: LineBuffer,
    #[serde(with = "blob")]
    filled: LineBuffer,
    /// MARIA was reading this byte when the line buffers changed places. It goes
    /// into the next line.
    #[serde(default)]
    late_byte: Option<LateByte>,
    /// Pixels of the current line that have been made
    pixels_done: u16,
    /// Color numbers of the picture
    #[serde(with = "blob")]
    frame: Vec<u8>,
}

impl Maria {
    pub fn new(standard: Standard) -> Self {
        Self {
            standard,
            colors: [0; 32],
            control: 0,
            charbase: 0,
            dpp: 0,
            line: 0,
            clock: 0,
            frames: 0,
            dll: 0,
            display_list: 0,
            holey: 0,
            offset: 0,
            write_mode: false,
            dma_due: false,
            dma_end: 0,
            wsync: false,
            nmi: false,
            nmi_clock: 0,
            shown: vec![0; CELLS],
            filled: vec![0; CELLS],
            late_byte: None,
            pixels_done: 0,
            frame: vec![0; LINE_WIDTH * standard.height()],
        }
    }

    pub fn standard(&self) -> Standard {
        self.standard
    }

    /// The last picture: color numbers, [`LINE_WIDTH`] per line
    pub fn frame(&self) -> &[u8] {
        &self.frame
    }

    /// Number of pictures completed
    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn line(&self) -> u16 {
        self.line
    }

    /// Clock within the line, always even
    pub fn clock(&self) -> u16 {
        self.clock
    }

    /// Where the beam is: line of the picture, and color clocks after its first
    /// pixel. Before that pixel, the position continues that of the line before.
    pub fn beam(&self) -> (f32, f32) {
        let line = self.line as f32 - self.standard.top() as f32;
        let clock = (self.clock as f32 - HBLANK_CLOCKS as f32) / 2.0;
        if clock < 0.0 {
            (line - 1.0, clock + LINE_CLOCKS as f32 / 2.0)
        } else {
            (line, clock)
        }
    }

    pub fn colors(&self) -> &[u8; 32] {
        &self.colors
    }

    pub fn control(&self) -> u8 {
        self.control
    }

    /// Addresses of the display list list, the current entry and its display
    /// list
    pub fn list_addresses(&self) -> [u16; 3] {
        [self.dpp, self.dll, self.display_list]
    }

    /// The flag in MSTAT
    pub fn in_vblank(&self) -> bool {
        let line = self.line as i32 - (self.clock < VBLANK_CLOCK) as i32;
        !(FIRST_LINE as i32..self.standard.vblank_line() as i32).contains(&line)
    }

    /// Whether DMA is on and the line has any. The last one builds what is
    /// shown in the first line of vertical blank.
    fn has_dma(&self) -> bool {
        self.control & 0x60 == 0x40
            && (FIRST_LINE..=self.standard.vblank_line()).contains(&self.line)
    }

    fn dma_start(&self) -> u16 {
        if self.line == FIRST_LINE {
            FIRST_DMA_START
        } else {
            DMA_START
        }
    }

    /// Whether the CPU may not use the bus. WSYNC stops only reads.
    pub fn stops_cpu(&self, write: bool) -> bool {
        self.clock < self.dma_end || self.wsync && !write
    }

    /// Whether DMA starts now, when the CPU has finished a cycle. The CPU
    /// stops after the cycle in whose second half MARIA pulls HALT, and that
    /// half is longer in a slow cycle (1.19 MHz).
    pub fn dma_due(&self, after_slow_cycle: bool) -> bool {
        self.dma_due && !(after_slow_cycle && self.clock == self.dma_start())
    }

    /// Fetch the interrupt request.
    pub fn take_nmi(&mut self) -> bool {
        self.nmi && self.clock >= self.nmi_clock && std::mem::take(&mut self.nmi)
    }

    /// Read a register (address lines 0-4). MSTAT is the only one that can be
    /// read, and has only bit 7.
    pub fn read(&self, reg: u8) -> Option<u8> {
        (reg & 0x1F == MSTAT).then(|| if self.in_vblank() { VBLANK } else { 0 })
    }

    /// Write a register at the end of the CPU's cycle. New colors have been on
    /// the screen since the middle of it, and CTRL since a little later.
    pub fn write(&mut self, reg: u8, val: u8) {
        let reg = reg & 0x1F;
        let age = if reg == CTRL { CTRL_AGE } else { COLOR_AGE };
        self.draw(self.clock.saturating_sub(age));
        if reg & 3 != 0 {
            self.colors[reg as usize] = val;
            return;
        }
        match reg {
            0 => self.colors.iter_mut().step_by(4).for_each(|c| *c = val),
            WSYNC => self.wsync = true,
            DPPH => self.dpp = self.dpp & 0x00FF | (val as u16) << 8,
            DPPL => self.dpp = self.dpp & 0xFF00 | val as u16,
            CHARBASE => self.charbase = val,
            CTRL => self.control = val,
            _ => {}
        }
    }

    /// Run for two clocks.
    #[inline]
    pub fn step(&mut self) {
        self.clock += 2;
        if self.clock == self.dma_start() {
            self.dma_due = self.has_dma();
        } else if self.clock == LINE_CLOCKS {
            self.draw(LINE_CLOCKS);
            self.next_line();
        }
    }

    fn next_line(&mut self) {
        self.clock = 0;
        self.pixels_done = 0;
        self.wsync = false;
        self.dma_due = false;
        self.dma_end = self.dma_end.saturating_sub(LINE_CLOCKS);
        self.nmi_clock = self.nmi_clock.saturating_sub(LINE_CLOCKS);
        std::mem::swap(&mut self.shown, &mut self.filled);
        self.filled.fill(0);
        if let Some(LateByte {
            data,
            mut x,
            palette,
        }) = self.late_byte.take()
        {
            self.draw_byte(data, &mut x, palette);
        }
        self.line += 1;
        if self.line == self.standard.lines() {
            self.line = 0;
            self.frames += 1;
        }
    }

    /// Do the DMA of the line. `read` returns a byte from the bus. The CPU goes
    /// on in steps of its fast cycle. Slow cycles before and after DMA shift
    /// those steps, and so can make the wait shorter.
    pub fn run_dma(
        &mut self,
        after_slow_cycle: bool,
        before_slow_cycle: bool,
        read: impl Fn(u16) -> u8,
    ) {
        self.dma_due = false;
        let mut end;
        if self.line == FIRST_LINE {
            self.dll = self.dpp;
            self.read_dll_entry(&read);
            end = self.clock + STARTUP;
        } else {
            end = self.build_line(&read).min(DMA_LIMIT);
            if self.offset == 0 {
                self.dll = self.dll.wrapping_add(3);
                self.read_dll_entry(&read);
                end += ZONE_END;
            } else {
                self.offset -= 1;
            }
        }
        self.dma_end = end - after_slow_cycle as u16 - 2 * before_slow_cycle as u16;
        self.nmi_clock = self.dma_end + INTERRUPT_DELAY;
    }

    /// Start a zone.
    fn read_dll_entry(&mut self, read: impl Fn(u16) -> u8) {
        let byte = |n: u16| read(self.dll.wrapping_add(n));
        let header = byte(0);
        self.display_list = u16::from_be_bytes([byte(1), byte(2)]);
        self.offset = header & 0x0F;
        self.holey = header >> 5 & 3;
        self.nmi |= header & 0x80 != 0;
    }

    /// Whether graphics at the address are taken as blank: every other 4 KB or
    /// 2 KB block above $8000, so that games need not store blank lines around
    /// their objects.
    fn in_hole(&self, addr: u16) -> bool {
        self.holey & 2 != 0 && addr & 0x9000 == 0x9000
            || self.holey & 1 != 0 && addr & 0x8800 == 0x8800
    }

    /// Draw the objects of the display list. Returns the clock at which it is
    /// done.
    fn build_line(&mut self, read: impl Fn(u16) -> u8) -> u16 {
        let mut clock = self.clock + STARTUP;
        let mut list = self.display_list;
        let line_offset = (self.offset as u16) << 8;
        while clock < DRAW_LIMIT {
            let header = |n: u16| read(list.wrapping_add(n));
            let mode = header(1);
            if mode & 0x5F == 0 {
                break;
            }
            let address = u16::from_le_bytes([header(0), header(2)]);
            let extended = mode & 0x1F == 0;
            let (attributes, mut x) = if extended {
                self.write_mode = mode & 0x80 != 0;
                (header(3), header(4))
            } else {
                (mode, header(3))
            };
            let indirect = extended && mode & 0x20 != 0;
            let palette = attributes >> 5;
            let width = 32 - (attributes & 0x1F) as u16;
            let (length, time) = if extended {
                (5, EXTENDED_HEADER)
            } else {
                (4, HEADER)
            };
            list = list.wrapping_add(length);
            clock += time;

            let bytes = 1 + (indirect && self.control & 0x10 != 0) as u16;
            'object: for n in 0..width {
                let mut graphics = address.wrapping_add(n);
                if indirect {
                    graphics = u16::from_be_bytes([self.charbase, read(graphics)]);
                    clock += GRAPHICS_READ;
                }
                graphics = graphics.wrapping_add(line_offset);
                for byte in 0..bytes {
                    clock += GRAPHICS_READ;
                    let addr = graphics.wrapping_add(byte);
                    if clock > DRAW_LIMIT {
                        if clock <= LATE_LIMIT && !self.in_hole(addr) {
                            let data = read(addr);
                            self.late_byte = Some(LateByte { data, x, palette });
                        }
                        break 'object;
                    }
                    if !self.in_hole(addr) {
                        self.draw_byte(read(addr), &mut x, palette);
                    } else if byte == bytes - 1 {
                        // A hole ends the object. Only the last byte of a
                        // character counts.
                        break 'object;
                    }
                }
            }
        }
        clock
    }

    /// Put a byte of graphics into the line buffer and move on to the position
    /// after it.
    fn draw_byte(&mut self, data: u8, x: &mut u8, palette: u8) {
        let cells = if self.write_mode { 2 } else { 4 };
        let kangaroo = self.control & 0x04 != 0;
        for i in 0..cells {
            let cell = if self.write_mode {
                // The byte has two bits of the palette for each cell
                let color = data >> (6 - 2 * i) & 3;
                (palette & 4) << 2 | (data >> (2 - 2 * i) & 3) << 2 | color
            } else {
                palette << 2 | data >> (6 - 2 * i) & 3
            };
            // Color 0 is transparent, except in kangaroo mode
            if cell & 3 != 0 || kangaroo {
                if let Some(target) = self.filled.get_mut(x.wrapping_add(i) as usize) {
                    *target = cell;
                }
            }
        }
        *x = x.wrapping_add(cells);
    }

    /// Make the pixels of the line up to a clock.
    fn draw(&mut self, clock: u16) {
        let start = self.pixels_done;
        let end = clock.saturating_sub(HBLANK_CLOCKS).max(start);
        self.pixels_done = end;
        let row = self.line.wrapping_sub(self.standard.top()) as usize;
        if row >= self.standard.height() {
            return;
        }
        // Without a color burst the picture is gray
        let mask = if self.control & 0x80 != 0 { 0x0F } else { 0xFF };
        for x in start..end {
            let cell = self.shown[x as usize / 2];
            let color = self.colors[self.pixel(cell, x & 1 != 0) as usize];
            self.frame[row * LINE_WIDTH + x as usize] = color & mask;
        }
    }

    /// Color register for one of the two pixels of a cell
    fn pixel(&self, cell: u8, right: bool) -> u8 {
        let bit = |n: u8| cell >> n & 1;
        match self.control & 3 {
            // 320B and 320D: a pixel of two bits, and only palettes 0 and 4
            2 if right => cell & 0x10 | bit(0) << 1 | bit(2),
            2 => cell & 0x10 | bit(1) << 1 | bit(3),
            // 320A and 320C: a pixel is on (color 2) or off
            3 if right => cell & 0x1C | bit(0) << 1,
            3 => cell & 0x1C | bit(1) << 1,
            // 160A and 160B
            _ => cell,
        }
    }
}

/// RGB values (0xFFRRGGBB) of the 256 colors: hue in the high nibble,
/// luminance in the low.
///
/// MARIA delays the color subcarrier in equal steps from the color burst. The
/// step is set with a trimmer; it is correct when hue 15 is close to hue 1. PAL
/// consoles have the same colors one hue later.
pub fn palette(standard: Standard) -> Vec<u32> {
    const HUE_STEP: f32 = 25.7;
    const HUE_1_PHASE: f32 = 166.0;
    /// Amplitude of the subcarrier compared to white
    const SATURATION: f32 = 0.216;
    (0..256u32)
        .map(|color| {
            let y = (color & 15) as f32 / 15.0;
            let hue = match (color >> 4, standard) {
                (0, _) => None,
                (hue, Standard::Ntsc) => Some(hue as f32 - 1.0),
                (hue, Standard::Pal) => Some(hue as f32 - 2.0),
            };
            let (u, v) = hue.map_or((0.0, 0.0), |hue| {
                let angle = (HUE_1_PHASE - hue * HUE_STEP).to_radians();
                (SATURATION * angle.cos(), SATURATION * angle.sin())
            });
            let level = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
            let r = level(y + 1.140 * v);
            let g = level(y - 0.395 * u - 0.581 * v);
            let b = level(y + 2.032 * u);
            0xFF00_0000 | r << 16 | g << 8 | b
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: u16 = 0x1900;

    /// Memory with one zone after the other pointing to the list at $1900
    struct Bench {
        maria: Maria,
        ram: Vec<u8>,
    }

    impl Bench {
        fn new(control: u8, zone: u8) -> Self {
            let mut maria = Maria::new(Standard::Ntsc);
            maria.write(DPPH, 0x18);
            maria.write(CTRL, control);
            for i in 0..32 {
                if i & 3 != 0 {
                    maria.write(i, 0x40 | i);
                }
            }
            maria.write(0, 0x02);
            let mut ram = vec![0; 0x10000];
            for entry in ram[0x1800..0x1900].as_chunks_mut::<3>().0 {
                *entry = [zone, 0x19, 0x00];
            }
            Self { maria, ram }
        }

        fn list(&mut self, bytes: &[u8]) {
            self.ram[LIST as usize..][..bytes.len()].copy_from_slice(bytes);
        }

        /// Run to a clock of a line. Returns the clocks that DMA took in the
        /// last line in which it ran.
        fn run_to(&mut self, line: u16, clock: u16) -> u16 {
            let mut clocks = 0;
            while (self.maria.line, self.maria.clock) != (line, clock) {
                self.maria.step();
                if self.maria.dma_due(false) {
                    let ram = &self.ram;
                    self.maria.run_dma(false, false, |addr| ram[addr as usize]);
                    clocks = self.maria.dma_end - DMA_START;
                }
            }
            clocks
        }

        /// Pixels at the start of a line
        fn pixels(&mut self, line: u16, count: usize) -> Vec<u8> {
            self.run_to(line + 1, 0);
            let row = (line - Standard::Ntsc.top()) as usize;
            self.maria.frame[row * LINE_WIDTH..][..count].to_vec()
        }
    }

    #[test]
    fn direct_160a() {
        let mut b = Bench::new(0x40, 0);
        // Palette 2, one byte at $4000, x = 1
        b.list(&[0x00, 2 << 5 | 31, 0x40, 1, 0, 0]);
        b.ram[0x4000] = 0b01_10_00_11;
        assert_eq!(
            b.pixels(50, 12),
            [2, 2, 0x49, 0x49, 0x4A, 0x4A, 2, 2, 0x4B, 0x4B, 2, 2]
        );
    }

    #[test]
    fn write_mode_160b_takes_palette_from_the_data() {
        let mut b = Bench::new(0x40, 0);
        // Extended header, write mode, palette 4
        b.list(&[0x00, 0xC0, 0x40, 4 << 5 | 31, 0, 0, 0]);
        b.ram[0x4000] = 0b01_11_10_01;
        // Cells: palette 4 + 2 color 1, palette 4 + 1 color 3
        assert_eq!(b.pixels(50, 5), [0x59, 0x59, 0x57, 0x57, 2]);
    }

    #[test]
    fn modes_320() {
        let mut b = Bench::new(0x43, 0);
        b.list(&[0x00, 1 << 5 | 31, 0x40, 0, 0, 0]);
        b.ram[0x4000] = 0b1011_0001;
        assert_eq!(
            b.pixels(50, 8),
            [0x46, 2, 0x46, 0x46, 2, 2, 2, 0x46],
            "320A"
        );
        let mut b = Bench::new(0x42, 0);
        b.list(&[0x00, 0xC0, 0x40, 31, 0, 0, 0]);
        // Bits 7 and 3 make the first pixel, 6 and 2 the next one
        b.ram[0x4000] = 0b1011_1001;
        assert_eq!(b.pixels(50, 4), [0x43, 2, 0x42, 0x43], "320B");
    }

    #[test]
    fn color_zero_is_solid_in_kangaroo_mode() {
        for (control, expected) in [(0x40, 0x41), (0x44, 2)] {
            let mut b = Bench::new(control, 0);
            b.list(&[0x00, 31, 0x40, 0, 0x01, 31, 0x40, 0, 0, 0]);
            b.ram[0x4000] = 0x55;
            assert_eq!(b.pixels(50, 1), [expected]);
        }
    }

    #[test]
    fn zones_count_down_and_skip_holes() {
        // Zones of 16 lines from line 17, shown one line later
        let mut b = Bench::new(0x40, 0x4F);
        b.list(&[0x00, 31, 0x80, 0, 0, 0]);
        for page in 0x80..0x90 {
            b.ram[page << 8] = if page == 0x83 { 0xAA } else { 0x55 };
        }
        let line = 18 + 16 + 12;
        assert_eq!(b.pixels(line - 1, 1), [0x41]);
        assert_eq!(b.pixels(line, 1), [0x42]);
        assert_eq!(b.pixels(line + 1, 1), [0x41]);
        // In a hole for A12
        b.ram[LIST as usize + 2] = 0x90;
        b.ram[0x9000..0xA000].fill(0x55);
        assert_eq!(b.pixels(100, 1), [2]);
    }

    #[test]
    fn indirect_mode() {
        for (control, width) in [(0x40, 1), (0x50, 2)] {
            let mut b = Bench::new(control, 0);
            b.maria.write(CHARBASE, 0xA0);
            b.list(&[0x00, 0x60, 0x40, 31, 0, 0, 0]);
            b.ram[0x4000] = 0x10;
            b.ram[0xA010] = 0x55;
            b.ram[0xA011] = 0xAA;
            let clocks = b.run_to(50, 200);
            assert_eq!(clocks, STARTUP + 10 + 3 + 3 * width + ZONE_END);
            let pixels = b.pixels(51, 16);
            assert_eq!(pixels[0], 0x41);
            assert_eq!(pixels[8], if width == 2 { 0x42 } else { 2 });
        }
    }

    /// Measured on the MiSTer core's MARIA, which is made from the schematics.
    #[test]
    fn a_hole_ends_the_object() {
        // (indirect, two bytes per character, clocks with and without a hole)
        for (indirect, two_bytes, hole, full) in [
            (false, false, 3, 8 * 3),
            (true, false, 6, 8 * 6),
            (true, true, 9, 8 * 9),
        ] {
            for (holey, expected) in [(0x40, hole), (0x20, full)] {
                let mut b = Bench::new(0x40 | (two_bytes as u8) << 4, holey);
                b.maria.write(CHARBASE, 0x90);
                b.list(&[0x00, 0x40 | (indirect as u8) << 5, 0x90, 24, 0, 0, 0]);
                b.ram[0x9000..0x9100].fill(0x55);
                let clocks = b.run_to(50, 200);
                let expected = STARTUP + 10 + expected + ZONE_END;
                assert_eq!(clocks, expected, "{indirect} {two_bytes} {holey:02X}");
            }
        }
        // The second byte of a character is in a hole, or only the first
        for (character, address, expected) in [(0xFF, 0x8F, 9), (0xFF, 0x97, 8 * 9)] {
            let mut b = Bench::new(0x50, if address == 0x8F { 0x40 } else { 0x00 });
            b.maria.write(CHARBASE, address);
            b.list(&[0x00, 0x60, 0x40, 24, 0, 0, 0]);
            b.ram[0x4000..0x4008].fill(character);
            b.ram[0x8000..0xA000].fill(0x55);
            assert_eq!(b.run_to(50, 200), STARTUP + 10 + expected + ZONE_END);
            // The first byte is drawn all the same
            assert_eq!(b.pixels(51, 1), [0x41]);
        }
    }

    #[test]
    fn slow_cycles_around_dma() {
        let read = |_| 0;
        let due = |line| {
            let mut b = Bench::new(0x40, 0);
            b.maria.line = line;
            while !b.maria.dma_due {
                b.maria.step();
            }
            b.maria
        };
        let mut m = due(50);
        assert_eq!(m.clock(), DMA_START);
        assert!(m.dma_due(false) && !m.dma_due(true));
        m.step();
        assert!(m.dma_due(true));
        let mut ends =
            [(false, false), (true, false), (false, true), (true, true)].map(|(a, b)| {
                let mut m = due(50);
                m.run_dma(a, b, read);
                m.dma_end
            });
        ends.reverse();
        assert_eq!(ends, [0, 1, 2, 3].map(|n| ends[0] + n));
        // The first DLL entry is read later in its line
        assert_eq!(due(FIRST_LINE).clock(), FIRST_DMA_START);
    }

    #[test]
    fn a_full_line_stops_the_cpu_to_its_end() {
        let mut b = Bench::new(0x40, 0);
        // Width 32 has all width bits clear, which needs an extended header
        for i in 0..8 {
            b.ram[LIST as usize + 5 * i..][..5].copy_from_slice(&[0, 0x40, 0x40, 0, 0]);
        }
        assert_eq!(b.run_to(50, 200), DMA_LIMIT + ZONE_END - DMA_START);
        assert!(b.maria.stops_cpu(true));
        // The CPU goes on a little after the start of the next line
        b.run_to(51, 14);
        assert!(b.maria.stops_cpu(false));
        b.run_to(51, 16);
        assert!(!b.maria.stops_cpu(false));
    }

    #[test]
    fn the_byte_at_the_cut_off_lands_in_the_next_line() {
        let mut b = Bench::new(0x40, 0);
        // Four objects of 31 transparent bytes take until clock 34 + 16 + 4 x (8 + 31 x 3)
        // = 454. The bytes of the fifth are read by 465, 468 and 471.
        for i in 0..4 {
            b.ram[LIST as usize + 4 * i..][..4].copy_from_slice(&[0, 1, 0x40, 0]);
        }
        b.ram[LIST as usize + 16..][..4].copy_from_slice(&[0, 1, 0x50, 10]);
        b.ram[0x5000..0x5020].fill(0x55);
        // Only this line has the long list
        b.ram[0x1A00..0x1A02].fill(0);
        for zone in 0..80 {
            b.ram[0x1801 + zone * 3] = if zone == 20 { 0x19 } else { 0x1A };
        }
        // Zone n is built in line 17 + n and shown in the next. One byte is in time.
        let colors =
            |row: Vec<u8>| -> Vec<usize> { (0..row.len()).filter(|&x| row[x] == 0x41).collect() };
        assert_eq!(colors(b.pixels(38, 60)), (20..28).collect::<Vec<_>>());
        // The next one is a line late, at its own place.
        assert_eq!(colors(b.pixels(39, 60)), (28..36).collect::<Vec<_>>());
        assert!(colors(b.pixels(40, 60)).is_empty());
    }

    #[test]
    fn interrupts_come_after_the_dma_of_the_zone_before() {
        let mut b = Bench::new(0x40, 7);
        b.ram[0x1803] |= 0x80; // the second zone: lines 25-32
        b.run_to(24, DMA_START);
        assert!(!b.maria.take_nmi(), "DMA still runs");
        b.run_to(24, DMA_START + STARTUP + ZONE_END + INTERRUPT_DELAY - 2);
        assert!(!b.maria.take_nmi(), "DMA has just ended");
        b.maria.step();
        assert!(b.maria.take_nmi());
        assert!(!b.maria.take_nmi());
    }

    #[test]
    fn wsync_and_vblank() {
        let mut m = Maria::new(Standard::Ntsc);
        m.write(WSYNC, 0);
        assert!(m.stops_cpu(false) && !m.stops_cpu(true));
        let mut blank = 0;
        for line in 0..263 {
            assert_eq!(m.line(), line);
            // The flag changes a little into the line
            let before = m.in_vblank();
            (0..VBLANK_CLOCK / 2).for_each(|_| m.step());
            blank += m.in_vblank() as u32;
            assert_eq!(before != m.in_vblank(), line == 16 || line == 258);
            (VBLANK_CLOCK / 2..227).for_each(|_| m.step());
            assert!(!m.stops_cpu(false));
        }
        assert_eq!((blank, m.frames(), m.line()), (21, 1, 0));
    }

    #[test]
    fn colors_change_in_the_middle_of_a_line() {
        let mut m = Maria::new(Standard::Ntsc);
        m.write(0, 0x11);
        while (m.line(), m.clock()) != (100, HBLANK_CLOCKS + 100) {
            m.step();
        }
        m.write(0, 0x22);
        while m.line() == 100 {
            m.step();
        }
        let line = &m.frame()[(100 - 19) * LINE_WIDTH..][..LINE_WIDTH];
        // The write ends at pixel 100
        let change = 100 - COLOR_AGE as usize;
        assert!(line[..change].iter().all(|&c| c == 0x11));
        assert!(line[change..].iter().all(|&c| c == 0x22));
    }

    #[test]
    fn palette_hues() {
        let ntsc = palette(Standard::Ntsc);
        assert_eq!((ntsc[0], ntsc[0x0F]), (0xFF00_0000, 0xFFFF_FFFF));
        let rgb = |c: u32| [c >> 16 & 0xFF, c >> 8 & 0xFF, c & 0xFF].map(|v| v as i32);
        // Gold, red, blue, green
        for (color, expected) in [
            (0x18, [0xA2, 0x8F, 0x1A]),
            (0x48, [0xC7, 0x64, 0x80]),
            (0x88, [0x6E, 0x81, 0xF6]),
            (0xC8, [0x54, 0xAF, 0x5F]),
        ] {
            let actual = rgb(ntsc[color]);
            let far = (0..3).any(|i| (actual[i] - expected[i]).abs() > 16);
            assert!(!far, "{color:02X}: {actual:X?}");
        }
        assert_eq!(palette(Standard::Pal)[0x28], ntsc[0x18]);
    }
}
