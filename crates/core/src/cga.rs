//! IBM Color Graphics Adapter (CGA): a Motorola 6845 CRT controller, 16 KB of
//! display memory and the mode and color select registers.
//!
//! The picture is made line by line while time passes ([`Cga::advance`]), so
//! programs that change colors, the start address or the mode during a frame get
//! the picture they expect, and so do those that program the 6845 for formats the
//! BIOS does not know (such as 160x100 in 16 colors).
//!
//! The picture is the 640x200 dots that a monitor shows of the standard modes.
//!
//! # References
//! - IBM Personal Computer Technical Reference, Options and Adapters: "Color/Graphics
//!   Monitor Adapter"
//! - Motorola MC6845 data sheet

/// Picture size in dots of the 14.318 MHz clock
pub const WIDTH: usize = 640;
pub const HEIGHT: usize = 200;

/// Size of the display memory
pub const MEMORY_SIZE: usize = 0x4000;

/// 14.31818 MHz
const DOTS_PER_100_MS: u64 = 1_431_818;
const NS_PER_100_MS: u64 = 100_000_000;

/// Dots from the start of the horizontal sync to the left edge of the picture, and
/// lines from the start of the vertical sync to the first one. The monitor keeps
/// these, so a program that moves a sync signal moves the picture.
const LEFT: i32 = 192;
const TOP: i32 = 38;
const VSYNC_LINES: u32 = 16;
/// A monitor starts the next picture by itself if the sync does not come
const MAX_LINES: u32 = 312;

/// Mode control register (3D8h)
mod mode {
    pub const COLUMNS_80: u8 = 0x01;
    pub const GRAPHICS: u8 = 0x02;
    pub const NO_COLOR_BURST: u8 = 0x04;
    pub const ENABLE: u8 = 0x08;
    pub const DOTS_640: u8 = 0x10;
    pub const BLINK: u8 = 0x20;
}

/// The 16 colors on an IBM 5153 monitor, which makes dark yellow brown
pub const COLORS: [u32; 16] = [
    0xFF00_0000,
    0xFF00_00AA,
    0xFF00_AA00,
    0xFF00_AAAA,
    0xFFAA_0000,
    0xFFAA_00AA,
    0xFFAA_5500,
    0xFFAA_AAAA,
    0xFF55_5555,
    0xFF55_55FF,
    0xFF55_FF55,
    0xFF55_FFFF,
    0xFFFF_5555,
    0xFFFF_55FF,
    0xFFFF_FF55,
    0xFFFF_FFFF,
];

/// The programmable registers of the 6845
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Crtc {
    index: u8,
    registers: [u8; 18],
}

impl Crtc {
    fn write(&mut self, value: u8) {
        const MASKS: [u8; 16] = [
            0xFF, 0xFF, 0xFF, 0x0F, 0x7F, 0x1F, 0x7F, 0x7F, 0x03, 0x1F, 0x7F, 0x1F, 0x3F, 0xFF,
            0x3F, 0xFF,
        ];
        if let Some(mask) = MASKS.get(self.index as usize) {
            self.registers[self.index as usize] = value & mask;
        }
    }

    /// Only the cursor and light pen positions can be read.
    fn read(&self) -> u8 {
        match self.index {
            14..=17 => self.registers[self.index as usize],
            _ => 0,
        }
    }

    fn columns_total(&self) -> u32 {
        self.registers[0] as u32 + 1
    }
    fn columns_shown(&self) -> u32 {
        self.registers[1] as u32
    }
    fn hsync_column(&self) -> u32 {
        self.registers[2] as u32
    }
    fn last_row(&self) -> u32 {
        self.registers[4] as u32
    }
    fn adjust_lines(&self) -> u32 {
        self.registers[5] as u32
    }
    fn rows_shown(&self) -> u32 {
        self.registers[6] as u32
    }
    fn vsync_row(&self) -> u32 {
        self.registers[7] as u32
    }
    fn last_line_of_row(&self) -> u32 {
        self.registers[9] as u32
    }
    fn start_address(&self) -> u16 {
        u16::from_be_bytes([self.registers[12], self.registers[13]])
    }
    fn cursor_address(&self) -> u16 {
        u16::from_be_bytes([self.registers[14], self.registers[15]])
    }

    fn cursor_on_line(&self, line: u32) -> bool {
        let start = self.registers[10];
        start & 0x60 != 0x20
            && (start as u32 & 0x1F..=self.registers[11] as u32 & 0x1F).contains(&line)
    }
}

/// Where the 6845 is in the picture it generates
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Position {
    /// Dots since the start of the line
    dot: u32,
    /// The shown part of this line is finished
    drawn: bool,
    row: u32,
    /// Line in the row
    line: u32,
    /// In the extra lines after the last row
    adjusting: bool,
    /// Address of the first character in the row
    address: u16,
    /// Lines since the vertical sync started
    since_vsync: u32,
}

/// The adapter with its memory
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Cga {
    crtc: Crtc,
    mode: u8,
    color: u8,
    #[serde(with = "crate::serde_state::blob")]
    memory: Vec<u8>,
    /// Character generator: 8 lines for each of the 256 characters
    #[serde(with = "crate::serde_state::blob")]
    font: Vec<u8>,
    at: Position,
    /// Part of a dot, in 1/[`NS_PER_100_MS`]
    dot_fraction: u64,
    frames: u32,
    /// The picture being made, as color numbers
    #[serde(with = "crate::serde_state::blob")]
    drawing: Vec<u8>,
    /// The last complete one
    #[serde(with = "crate::serde_state::blob")]
    shown: Vec<u8>,
}

impl Cga {
    /// An adapter that has been switched on. `font` holds the 8 lines of each
    /// character.
    pub fn new(font: &[[u8; 8]; 256]) -> Self {
        Self {
            crtc: Crtc::default(),
            mode: 0,
            color: 0,
            memory: vec![0; MEMORY_SIZE],
            font: font.as_flattened().to_vec(),
            at: Position::default(),
            dot_fraction: 0,
            frames: 0,
            drawing: vec![0; WIDTH * HEIGHT],
            shown: vec![0; WIDTH * HEIGHT],
        }
    }

    pub fn handles_port(&self, port: u16) -> bool {
        (0x3D0..=0x3DF).contains(&port)
    }

    pub fn io_write(&mut self, port: u16, value: u8) {
        match port {
            0x3D0..=0x3D7 if port & 1 == 0 => self.crtc.index = value & 0x1F,
            0x3D0..=0x3D7 => self.crtc.write(value),
            0x3D8 => self.mode = value & 0x3F,
            0x3D9 => self.color = value & 0x3F,
            // TODO: light pen (3DBh, 3DCh)
            _ => {}
        }
    }

    pub fn io_read(&self, port: u16) -> u8 {
        match port {
            0x3D0..=0x3D7 if port & 1 == 1 => self.crtc.read(),
            0x3DA => self.status(),
            _ => 0xFF,
        }
    }

    /// Status register: bit 0 = memory can be used without disturbing the picture,
    /// bit 1 = light pen triggered, bit 2 = light pen switch open, bit 3 = vertical sync
    fn status(&self) -> u8 {
        let shown = self.at.dot < self.crtc.columns_shown() * self.column_dots();
        0xF4 | u8::from(!shown || !self.row_shown()) | u8::from(self.in_vsync()) << 3
    }

    fn in_vsync(&self) -> bool {
        self.at.since_vsync < VSYNC_LINES
    }

    /// The memory is at B8000h and again at BC000h.
    pub fn mem_read(&self, address: u32) -> u8 {
        self.memory[address as usize & (MEMORY_SIZE - 1)]
    }

    pub fn mem_write(&mut self, address: u32, value: u8) {
        self.memory[address as usize & (MEMORY_SIZE - 1)] = value;
    }

    /// Set a register of the 6845 as a program does by way of the ports, but without
    /// changing the selected one
    pub fn set_crtc(&mut self, register: u8, value: u8) {
        let index = std::mem::replace(&mut self.crtc.index, register);
        self.crtc.write(value);
        self.crtc.index = index;
    }

    pub fn crtc(&self, register: u8) -> u8 {
        self.crtc.registers[register as usize]
    }

    /// The last complete picture
    pub fn render(&self, pixels: &mut Vec<u32>) -> (usize, usize) {
        pixels.clear();
        pixels.extend(self.shown.iter().map(|&color| COLORS[color as usize]));
        (WIDTH, HEIGHT)
    }

    /// Dots per character of the 6845
    fn column_dots(&self) -> u32 {
        if self.mode & mode::COLUMNS_80 != 0 {
            8
        } else {
            16
        }
    }

    fn row_shown(&self) -> bool {
        self.at.row < self.crtc.rows_shown() && !self.at.adjusting
    }

    /// Let time pass
    pub fn advance(&mut self, ns: u64) {
        self.dot_fraction += ns * DOTS_PER_100_MS;
        let mut dots = (self.dot_fraction / NS_PER_100_MS) as u32;
        self.dot_fraction %= NS_PER_100_MS;
        while dots > 0 {
            let line_end = self.crtc.columns_total() * self.column_dots();
            let shown_end = (self.crtc.columns_shown() * self.column_dots()).min(line_end);
            let next = if self.at.drawn { line_end } else { shown_end };
            // Registers may have changed so that the beam is past the end
            let step = next.saturating_sub(self.at.dot).min(dots);
            self.at.dot += step;
            dots -= step;
            if self.at.dot < next {
                break;
            }
            if self.at.drawn {
                self.at.dot = 0;
                self.at.drawn = false;
                self.next_line();
            } else {
                self.draw_line();
                self.at.drawn = true;
            }
        }
    }

    fn next_line(&mut self) {
        self.at.since_vsync += 1;
        self.at.line += 1;
        if self.at.adjusting {
            if self.at.line >= self.crtc.adjust_lines() {
                self.start_picture();
            }
        } else if self.at.line > self.crtc.last_line_of_row() {
            self.at.line = 0;
            self.at.address = self
                .at
                .address
                .wrapping_add(self.crtc.columns_shown() as u16);
            if self.at.row == self.crtc.last_row() {
                if self.crtc.adjust_lines() > 0 {
                    self.at.adjusting = true;
                } else {
                    self.start_picture();
                }
            } else {
                // Seven bits: a row past the last one goes all the way round
                self.at.row = (self.at.row + 1) & 0x7F;
            }
        }
        let sync = !self.at.adjusting
            && self.at.line == 0
            && self.at.row == self.crtc.vsync_row()
            && !self.in_vsync();
        if sync || self.at.since_vsync >= MAX_LINES {
            self.at.since_vsync = 0;
            self.frames = self.frames.wrapping_add(1);
            std::mem::swap(&mut self.drawing, &mut self.shown);
            self.drawing.fill(0);
        }
    }

    fn start_picture(&mut self) {
        self.at.adjusting = false;
        self.at.row = 0;
        self.at.line = 0;
        self.at.address = self.crtc.start_address();
    }

    /// Draw the shown part of the line the beam has just passed.
    fn draw_line(&mut self) {
        let y = self.at.since_vsync as i32 - TOP;
        if !(0..HEIGHT as i32).contains(&y) || !self.row_shown() || self.mode & mode::ENABLE == 0 {
            return;
        }
        let dots = self.column_dots() as i32;
        let after_sync = self.crtc.columns_total() as i32 - self.crtc.hsync_column() as i32;
        let left = after_sync * dots - LEFT;
        let mut line = std::mem::take(&mut self.drawing);
        let out = &mut line[y as usize * WIDTH..][..WIDTH];
        for column in 0..self.crtc.columns_shown() {
            let x = left + column as i32 * dots;
            if x <= -dots || x >= WIDTH as i32 {
                continue;
            }
            let address = self.at.address.wrapping_add(column as u16);
            let cell = if self.mode & mode::GRAPHICS != 0 {
                self.graphics_cell(address)
            } else {
                self.text_cell(address)
            };
            for (dot, color) in cell.into_iter().take(dots as usize).enumerate() {
                if let Some(pixel) = usize::try_from(x + dot as i32)
                    .ok()
                    .and_then(|x| out.get_mut(x))
                {
                    *pixel = color;
                }
            }
        }
        self.drawing = line;
    }

    /// The two bytes that a character address reads
    fn fetch(&self, address: usize) -> [u8; 2] {
        let at = (address * 2) & (MEMORY_SIZE - 1);
        [self.memory[at], self.memory[at + 1]]
    }

    fn text_cell(&self, address: u16) -> [u8; 16] {
        let [character, attribute] = self.fetch(address as usize);
        let line = self.at.line;
        let mut bits = self.font[character as usize * 8 + (line as usize & 7)];
        let mut background = attribute >> 4;
        if self.mode & mode::BLINK != 0 {
            background &= 7;
            if attribute & 0x80 != 0 && self.frames & 16 != 0 {
                bits = 0;
            }
        }
        let cursor = address & 0x3FFF == self.crtc.cursor_address()
            && self.crtc.cursor_on_line(line)
            && self.frames & 8 == 0;
        if cursor {
            bits = 0xFF;
        }
        let wide = self.mode & mode::COLUMNS_80 == 0;
        std::array::from_fn(|dot| {
            let bit = if wide { dot / 2 } else { dot & 7 };
            if bits & (0x80 >> bit) != 0 {
                attribute & 0x0F
            } else {
                background
            }
        })
    }

    fn graphics_cell(&self, address: u16) -> [u8; 16] {
        // The lowest line bit selects the half of the memory
        let address = (address as usize & 0xFFF) | (self.at.line as usize & 1) << 12;
        let bits = u16::from_be_bytes(self.fetch(address));
        if self.mode & mode::DOTS_640 != 0 {
            let color = self.color & 0x0F;
            return std::array::from_fn(|dot| {
                if bits & (0x8000 >> dot) != 0 {
                    color
                } else {
                    0
                }
            });
        }
        let mut palette = if self.mode & mode::NO_COLOR_BURST != 0 {
            [0, 3, 4, 7]
        } else if self.color & 0x20 != 0 {
            [0, 3, 5, 7]
        } else {
            [0, 2, 4, 6]
        };
        if self.color & 0x10 != 0 {
            palette.iter_mut().for_each(|color| *color |= 8);
        }
        palette[0] = self.color & 0x0F;
        std::array::from_fn(|dot| palette[(bits >> (14 - dot / 2 * 2)) as usize & 3])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT_80: [u8; 14] = [
        0x71, 0x50, 0x5A, 0x0A, 0x1F, 0x06, 0x19, 0x1C, 0x02, 0x07, 0x06, 0x07, 0, 0,
    ];
    const GRAPHICS: [u8; 14] = [
        0x38, 0x28, 0x2D, 0x0A, 0x7F, 0x06, 0x64, 0x70, 0x02, 0x01, 0x06, 0x07, 0, 0,
    ];
    const FRAME_NS: u64 = 16_688_154;

    fn cga(crtc: [u8; 14], mode: u8, color: u8) -> Cga {
        // Character n has the lines n, n, ...
        let mut cga = Cga::new(&std::array::from_fn(|n| [n as u8; 8]));
        for (register, value) in crtc.into_iter().enumerate() {
            cga.io_write(0x3D4, register as u8);
            cga.io_write(0x3D5, value);
        }
        cga.io_write(0x3D8, mode);
        cga.io_write(0x3D9, color);
        cga
    }

    /// Two frames, so that the last one is whole
    fn picture(cga: &mut Cga) -> Vec<u8> {
        cga.advance(2 * FRAME_NS + 1_000_000);
        cga.shown.clone()
    }

    fn at(picture: &[u8], x: usize, y: usize) -> u8 {
        picture[y * WIDTH + x]
    }

    #[test]
    fn text_fills_the_picture() {
        let mut cga = cga(TEXT_80, 0x29, 0);
        cga.set_crtc(14, 0x3F); // Cursor far away
        for i in 0..2000 {
            cga.mem_write(0xB8000 + i * 2, 0x81);
            cga.mem_write(0xB8001 + i * 2, 0x1E);
        }
        let picture = picture(&mut cga);
        for (x, y) in [(0, 0), (7, 0), (0, 199), (639, 199)] {
            assert_eq!(at(&picture, x, y), 14, "{x},{y}");
        }
        assert_eq!(at(&picture, 1, 0), 1);
        assert_eq!(picture.iter().filter(|&&c| c == 14).count(), 2 * 80 * 200);
    }

    #[test]
    fn cursor_blinks_at_its_place() {
        let mut cga = cga(TEXT_80, 0x29, 0);
        cga.memory.chunks_mut(2).for_each(|cell| cell[1] = 7);
        cga.set_crtc(15, 81); // Second character of the second row
        cga.advance(FRAME_NS);
        let mut on = 0;
        for _ in 0..32 {
            cga.advance(FRAME_NS);
            let lit: Vec<_> = (0..WIDTH * HEIGHT).filter(|&i| cga.shown[i] != 0).collect();
            if !lit.is_empty() {
                on += 1;
                assert_eq!((lit[0], lit.len()), (14 * WIDTH + 8, 16));
            }
        }
        assert_eq!(on, 16);
        cga.set_crtc(10, 0x20);
        cga.advance(16 * FRAME_NS);
        assert!(cga.shown.iter().all(|&c| c == 0));
    }

    #[test]
    fn four_colors_from_the_selected_palette() {
        for (mode, color, expected) in [
            (0x0A, 0x00, [0, 2, 4, 6]),
            (0x0A, 0x31, [1, 11, 13, 15]),
            (0x0E, 0x00, [0, 3, 4, 7]),
        ] {
            let mut cga = cga(GRAPHICS, mode, color);
            cga.mem_write(0xB8000, 0x1B);
            cga.mem_write(0xBA000 + 79, 0x1B); // Last byte of the second line
            let picture = picture(&mut cga);
            assert_eq!([0, 2, 4, 6].map(|x| at(&picture, x, 0)), expected);
            assert_eq!([0, 2, 4, 6].map(|x| at(&picture, 632 + x, 1)), expected);
        }
    }

    #[test]
    fn graphics_with_640_dots() {
        let mut cga = cga(GRAPHICS, 0x1A, 0x0F);
        cga.mem_write(0xB8000 + 80 * 99 + 79, 0x01);
        let picture = picture(&mut cga);
        assert_eq!(at(&picture, 639, 198), 15);
        assert_eq!(picture.iter().filter(|&&c| c != 0).count(), 1);
    }

    #[test]
    fn a_color_changed_in_the_middle_of_the_picture() {
        let mut cga = cga(GRAPHICS, 0x0A, 1);
        cga.advance(2 * FRAME_NS);
        while cga.status() & 8 == 0 {
            cga.advance(1000);
        }
        cga.advance((TOP as u64 + 100) * 63_695);
        cga.io_write(0x3D9, 4);
        cga.advance(FRAME_NS / 2);
        assert_eq!(
            [0, 99, 101, 199].map(|y| at(&cga.shown, 0, y)),
            [1, 1, 4, 4]
        );
    }

    #[test]
    fn status_follows_the_beam() {
        let mut cga = cga(TEXT_80, 0x29, 0);
        cga.advance(FRAME_NS);
        let mut sync = 0;
        let mut hidden = 0;
        for _ in 0..FRAME_NS / 1000 {
            cga.advance(1000);
            sync += cga.io_read(0x3DA) as u32 >> 3 & 1;
            hidden += cga.io_read(0x3DA) as u32 & 1;
        }
        // 16 of 262 lines, and all but 640x200 of 912x262 dots
        assert!((1010..1030).contains(&sync), "{sync}");
        assert!((7650..7850).contains(&hidden), "{hidden}");
    }

    #[test]
    fn registers_that_can_be_read() {
        let mut cga = cga(TEXT_80, 0x29, 0);
        cga.io_write(0x3D4, 14);
        cga.io_write(0x3D5, 0xFF);
        assert_eq!(cga.io_read(0x3D5), 0x3F);
        cga.io_write(0x3D4, 1);
        assert_eq!(cga.io_read(0x3D5), 0);
        assert_eq!(cga.io_read(0x3D8), 0xFF);
        assert_eq!(cga.mem_read(0xBC123), cga.mem_read(0xB8123));
    }

    /// Whatever a program writes, time passes and there is a picture.
    #[test]
    fn any_registers_can_be_programmed() {
        let mut random = 1u32;
        let mut next = || {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            random as u8
        };
        let mut cga = cga(TEXT_80, 0x29, 0);
        for _ in 0..20_000 {
            let port = 0x3D0 + (next() as u16 & 0xF);
            cga.io_write(port, next());
            cga.advance(next() as u64 * 500);
        }
        assert!(cga.frames > 50);
    }
}
