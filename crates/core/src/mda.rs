//! IBM Monochrome Display Adapter (MDA) and the Hercules Graphics Card: a Motorola
//! 6845 CRT controller with text of 80x25 characters in 9x14 dots, and on the
//! Hercules 64 KB of memory for two pages of 720x348 dots.
//!
//! The picture is made line by line while time passes ([`Mda::advance`]), as in
//! [`crate::cga`]. It is the 720x350 dots that a monochrome monitor shows.
//!
//! # References
//! - IBM Personal Computer Technical Reference, Options and Adapters: "Monochrome
//!   Display and Printer Adapter"
//! - John Elliott, "Monochrome Display Adapter: Notes" and "Hercules Graphics Card
//!   Plus: Notes", <https://www.seasip.info/VintagePC/>
//! - "Hercules Graphics Adapter" in VGADOC by Finn Thoegersen

use crate::crtc_6845::{Beam, BeamEvent, Crtc6845};
use crate::options::OptionValue;

/// Picture size in dots of the 16.257 MHz clock
pub const WIDTH: usize = 720;
pub const HEIGHT: usize = 350;

/// The address of the display memory
pub const BASE: u32 = 0xB0000;

/// 16.257 MHz
const DOTS_PER_MS: u64 = 16_257;
const NS_PER_MS: u64 = 1_000_000;

/// Dots from the start of the horizontal sync to the left edge of the picture, and
/// lines from the start of the vertical sync to the first one
const LEFT: i32 = 144;
const TOP: i32 = 20;
/// A monitor starts the next picture by itself if the sync does not come
const MAX_LINES: u32 = 420;

const TEXT_MEMORY: usize = 0x1000;
/// The second half of the memory of the Hercules, at B8000h
const PAGE_1: usize = 0x8000;
const FONT_HEIGHT: usize = 14;
const UNDERLINE: u32 = 12;

/// Mode control register (3B8h)
mod mode {
    /// Hercules
    pub const GRAPHICS: u8 = 0x02;
    pub const ENABLE: u8 = 0x08;
    pub const BLINK: u8 = 0x20;
    /// Hercules: show the graphics in the second half of the memory
    pub const PAGE_1: u8 = 0x80;
}

/// Configuration switch of the Hercules (3BFh)
mod config {
    /// Graphics can be turned on, and there is more memory than that of the MDA.
    pub const GRAPHICS: u8 = 0x01;
    /// The second half of the memory is there.
    pub const PAGE_1: u8 = 0x02;
}

/// The two signals to the monitor, which make a dot dark, dim, normal or bright
const INTENSITY: u8 = 1;
const VIDEO: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Model {
    /// 4 KB and only text
    Ibm,
    /// Hercules Graphics Card, the first one: without fonts in the memory
    Hercules,
}

/// What the screen of the monitor is coated with, which is its color. The names
/// of the variants are stored in projects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phosphor {
    /// As the IBM 5151
    #[default]
    Green,
    Amber,
    White,
}

impl Phosphor {
    /// Colors of a dark, a dim, a normal and a bright dot
    pub fn colors(self) -> [u32; 4] {
        match self {
            Self::Green => [0xFF00_0000, 0xFF0C_4414, 0xFF22_B838, 0xFF5C_FF74],
            Self::Amber => [0xFF00_0000, 0xFF4A_2C00, 0xFFC8_7C00, 0xFFFF_BC30],
            Self::White => [0xFF00_0000, 0xFF44_4644, 0xFFB0_B4B0, 0xFFFF_FFFF],
        }
    }
}

impl OptionValue for Phosphor {
    fn choices() -> Vec<Self> {
        vec![Self::Green, Self::Amber, Self::White]
    }

    fn label(self) -> String {
        self.value()
    }
}

/// The adapter with its memory
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Mda {
    model: Model,
    crtc: Crtc6845,
    mode: u8,
    config: u8,
    #[serde(with = "crate::serde_state::blob")]
    memory: Vec<u8>,
    /// Character generator: 14 lines for each of the 256 characters
    #[serde(with = "crate::serde_state::blob")]
    font: Vec<u8>,
    at: Beam,
    /// Part of a dot, in 1/[`NS_PER_MS`]
    dot_fraction: u64,
    frames: u32,
    /// The picture being made, as signals to the monitor
    #[serde(with = "crate::serde_state::blob")]
    drawing: Vec<u8>,
    /// The last complete one
    #[serde(with = "crate::serde_state::blob")]
    shown: Vec<u8>,
}

impl Mda {
    /// An adapter that has been switched on. `font` holds the 14 lines of each
    /// character.
    pub fn new(model: Model, font: &[[u8; FONT_HEIGHT]; 256]) -> Self {
        let memory = match model {
            Model::Ibm => TEXT_MEMORY,
            Model::Hercules => 2 * PAGE_1,
        };
        Self {
            model,
            crtc: Crtc6845::default(),
            mode: 0,
            config: 0,
            memory: vec![0; memory],
            font: font.as_flattened().to_vec(),
            at: Beam::default(),
            dot_fraction: 0,
            frames: 0,
            drawing: vec![0; WIDTH * HEIGHT],
            shown: vec![0; WIDTH * HEIGHT],
        }
    }

    pub fn model(&self) -> Model {
        self.model
    }

    pub fn io_write(&mut self, port: u16, value: u8) {
        match port {
            0x3B0..=0x3B7 if port & 1 == 0 => self.crtc.select(value),
            0x3B0..=0x3B7 => self.crtc.write(value),
            0x3B8 => self.mode = value,
            0x3BF if self.model == Model::Hercules => self.config = value,
            // TODO: light pen of the Hercules (3B9h, 3BBh), printer port (3BCh-3BEh)
            _ => {}
        }
    }

    pub fn io_read(&self, port: u16) -> u8 {
        match port {
            0x3B0..=0x3B7 if port & 1 == 1 => self.crtc.read(),
            0x3BA => self.status(),
            _ => 0xFF,
        }
    }

    /// Status register: bit 0 = horizontal sync, bit 3 = the dot at the beam is lit.
    /// Bit 7 of the Hercules is 0 in the vertical sync, which is how programs tell it
    /// from an MDA, and bits 4-6 are 0, where later cards have a number.
    fn status(&self) -> u8 {
        let column = self.at.dot / self.column_dots();
        let sync_start = self.crtc.hsync_column();
        let sync = (sync_start..sync_start + self.crtc.hsync_width()).contains(&column);
        let others = match self.model {
            Model::Ibm => 0xF0,
            Model::Hercules => u8::from(!self.at.in_vsync()) << 7,
        };
        others | u8::from(self.dot_at_beam() & VIDEO != 0) << 3 | u8::from(sync)
    }

    fn dot_at_beam(&self) -> u8 {
        let column = self.at.dot / self.column_dots();
        if !self.line_is_shown() || column >= self.crtc.columns_shown() {
            return 0;
        }
        self.cell(column as u16)[(self.at.dot % self.column_dots()) as usize]
    }

    /// Place in the memory. The MDA has its 4 KB eight times up to B7FFFh, and so
    /// does the Hercules until 3BFh says that there is more.
    fn offset(&self, address: u32) -> Option<usize> {
        let offset = address.checked_sub(BASE)? as usize;
        let has = |bit| self.model == Model::Hercules && self.config & bit != 0;
        match offset {
            0..PAGE_1 if has(config::GRAPHICS) => Some(offset),
            0..PAGE_1 => Some(offset & (TEXT_MEMORY - 1)),
            _ if offset < 2 * PAGE_1 && has(config::PAGE_1) => Some(offset),
            _ => None,
        }
    }

    pub fn mem_read(&self, address: u32) -> u8 {
        self.offset(address)
            .map_or(0xFF, |offset| self.memory[offset])
    }

    pub fn mem_write(&mut self, address: u32, value: u8) {
        if let Some(offset) = self.offset(address) {
            self.memory[offset] = value;
        }
    }

    /// Set a register of the 6845 as a program does by way of the ports, but without
    /// changing the selected one
    pub fn set_crtc(&mut self, register: u8, value: u8) {
        self.crtc.set(register, value);
    }

    pub fn crtc(&self, register: u8) -> u8 {
        self.crtc.register(register)
    }

    /// The last complete picture, in the colors of a dark, a dim, a normal and a
    /// bright dot
    pub fn render(&self, colors: [u32; 4], pixels: &mut Vec<u32>) -> (usize, usize) {
        pixels.clear();
        pixels.extend(self.shown.iter().map(|&dot| colors[dot as usize & 3]));
        (WIDTH, HEIGHT)
    }

    fn graphics(&self) -> bool {
        self.config & config::GRAPHICS != 0 && self.mode & mode::GRAPHICS != 0
    }

    /// Dots per character of the 6845
    fn column_dots(&self) -> u32 {
        if self.graphics() {
            16
        } else {
            9
        }
    }

    fn line_is_shown(&self) -> bool {
        self.at.row_shown(&self.crtc) && self.mode & mode::ENABLE != 0
    }

    /// Let time pass
    pub fn advance(&mut self, ns: u64) {
        self.dot_fraction += ns * DOTS_PER_MS;
        let mut dots = (self.dot_fraction / NS_PER_MS) as u32;
        self.dot_fraction %= NS_PER_MS;
        while let Some(event) =
            self.at
                .advance(&self.crtc, self.column_dots(), MAX_LINES, &mut dots)
        {
            match event {
                BeamEvent::LineShown => self.draw_line(),
                BeamEvent::NextLine => {}
                BeamEvent::VerticalSync => {
                    self.frames = self.frames.wrapping_add(1);
                    std::mem::swap(&mut self.drawing, &mut self.shown);
                    self.drawing.fill(0);
                }
            }
        }
    }

    /// Draw the shown part of the line the beam has just passed.
    fn draw_line(&mut self) {
        let y = self.at.since_vsync as i32 - TOP;
        if !(0..HEIGHT as i32).contains(&y) || !self.line_is_shown() {
            return;
        }
        let dots = self.column_dots() as i32;
        let columns = self.crtc.columns_shown() as i32;
        let after_sync = self.crtc.columns_total() as i32 - self.crtc.hsync_column() as i32;
        // A monitor has room beside the picture. Programs place their graphics some
        // dots to the left of the text, and nothing of them is lost.
        let room = WIDTH as i32 - columns * dots;
        let left = (after_sync * dots - LEFT).clamp(room.min(0), room.max(0));
        let mut picture = std::mem::take(&mut self.drawing);
        let out = &mut picture[y as usize * WIDTH..][..WIDTH];
        for column in 0..columns {
            let x = left + column * dots;
            if x <= -dots || x >= WIDTH as i32 {
                continue;
            }
            let cell = self.cell(column as u16);
            for (dot, signal) in cell.into_iter().take(dots as usize).enumerate() {
                if let Some(pixel) = usize::try_from(x + dot as i32)
                    .ok()
                    .and_then(|x| out.get_mut(x))
                {
                    *pixel = signal;
                }
            }
        }
        self.drawing = picture;
    }

    /// The dots of a column in the line of the beam
    fn cell(&self, column: u16) -> [u8; 16] {
        let address = self.at.address.wrapping_add(column);
        if self.graphics() {
            self.graphics_cell(address)
        } else {
            self.text_cell(address)
        }
    }

    fn text_cell(&self, address: u16) -> [u8; 16] {
        let at = (address as usize * 2) & (TEXT_MEMORY - 1);
        let [character, attribute] = [self.memory[at], self.memory[at + 1]];
        let line = self.at.line;
        // The font has 14 lines, and the longest rows 32.
        let glyph = &self.font[character as usize * FONT_HEIGHT..][..FONT_HEIGHT];
        let byte = glyph.get(line as usize & 0xF).copied().unwrap_or(0);
        // Nine dots, where the last one is empty except in lines and blocks
        let mut bits = (byte as u16) << 1;
        if (0xC0..=0xDF).contains(&character) {
            bits |= byte as u16 & 1;
        }
        if attribute & 0x07 == 0x01 && line == UNDERLINE {
            bits = 0x1FF;
        }
        let blinks = attribute & 0x80 != 0 && self.mode & mode::BLINK != 0;
        if blinks && self.frames & 16 != 0 {
            bits = 0;
        }
        let cursor = address & 0x3FFF == self.crtc.cursor_address()
            && self.crtc.cursor_on_line(line)
            && self.frames & 8 == 0;
        if cursor {
            bits = 0x1FF;
        }
        let bright = attribute >> 3 & INTENSITY;
        let (foreground, background) = match attribute & 0x77 {
            0x00 => (0, 0),
            0x70 if attribute & 0x80 != 0 && !blinks => (bright, VIDEO | INTENSITY),
            0x70 => (bright, VIDEO),
            _ => (VIDEO | bright, 0),
        };
        std::array::from_fn(|dot| {
            if bits << dot & 0x100 != 0 {
                foreground
            } else {
                background
            }
        })
    }

    fn graphics_cell(&self, address: u16) -> [u8; 16] {
        let page = if self.mode & mode::PAGE_1 != 0 && self.config & config::PAGE_1 != 0 {
            PAGE_1
        } else {
            0
        };
        // The two lowest line bits select a quarter of the page
        let quarter = (self.at.line as usize & 3) << 13;
        let at = page | quarter | ((address as usize * 2) & 0x1FFF);
        let bits = u16::from_be_bytes([self.memory[at], self.memory[at + 1]]);
        std::array::from_fn(|dot| if bits << dot & 0x8000 != 0 { VIDEO } else { 0 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: [u8; 14] = [
        0x61, 0x50, 0x52, 0x0F, 0x19, 0x06, 0x19, 0x19, 0x02, 0x0D, 0x0B, 0x0C, 0, 0,
    ];
    const GRAPHICS: [u8; 14] = [
        0x35, 0x2D, 0x2E, 0x07, 0x5B, 0x02, 0x57, 0x57, 0x02, 0x03, 0, 0, 0, 0,
    ];
    /// 882 dots in 370 lines
    const FRAME_NS: u64 = 20_073_814;

    fn card(model: Model, crtc: [u8; 14], config: u8, mode: u8) -> Mda {
        // Character n has the lines n, n, ...
        let mut card = Mda::new(model, &std::array::from_fn(|n| [n as u8; 14]));
        for (register, value) in crtc.into_iter().enumerate() {
            card.io_write(0x3B4, register as u8);
            card.io_write(0x3B5, value);
        }
        card.set_crtc(14, 0x3F); // Cursor far away
        card.io_write(0x3BF, config);
        card.io_write(0x3B8, mode);
        card
    }

    /// Three frames, so that the last one is whole
    fn picture(card: &mut Mda) -> Vec<u8> {
        card.advance(3 * FRAME_NS);
        card.shown.clone()
    }

    fn at(picture: &[u8], x: usize, y: usize) -> u8 {
        picture[y * WIDTH + x]
    }

    #[test]
    fn text_fills_the_picture() {
        for model in [Model::Ibm, Model::Hercules] {
            let mut card = card(model, TEXT, 0, 0x29);
            for i in 0..2000 {
                card.mem_write(BASE + i * 2, 0x81);
                card.mem_write(BASE + i * 2 + 1, 0x07);
            }
            let picture = picture(&mut card);
            for (x, y) in [(0, 0), (7, 0), (0, 349), (718, 349)] {
                assert_eq!(at(&picture, x, y), 2, "{x},{y}");
            }
            assert_eq!([1, 8, 719].map(|x| at(&picture, x, 0)), [0; 3]);
            assert_eq!(picture.iter().filter(|&&c| c == 2).count(), 2 * 80 * 350);
        }
    }

    #[test]
    fn only_lines_and_blocks_have_a_ninth_dot() {
        let mut card = card(Model::Ibm, TEXT, 0, 0x29);
        for (i, character) in [0xBF, 0xC1, 0xDF, 0xE1].into_iter().enumerate() {
            card.mem_write(BASE + i as u32 * 2, character);
            card.mem_write(BASE + i as u32 * 2 + 1, 0x07);
        }
        let picture = picture(&mut card);
        let ninth = [0, 1, 2, 3].map(|i| at(&picture, i * 9 + 8, 5));
        assert_eq!(ninth, [0, 2, 2, 0]);
    }

    #[test]
    fn attributes() {
        // Attribute; foreground and background; in the underlined line; with the
        // blinking turned off
        for (attribute, normal, underlined, steady) in [
            (0x00, [0, 0], 0, [0, 0]),
            (0x88, [0, 0], 0, [0, 0]),
            (0x07, [2, 0], 0, [2, 0]),
            (0x0F, [3, 0], 0, [3, 0]),
            (0x01, [2, 0], 2, [2, 0]),
            (0x79, [3, 0], 3, [3, 0]),
            (0x1F, [3, 0], 0, [3, 0]),
            (0x70, [0, 2], 2, [0, 2]),
            (0x78, [1, 2], 2, [1, 2]),
            (0xF0, [0, 2], 2, [0, 3]),
            (0xF8, [1, 2], 2, [1, 3]),
        ] {
            let mut card = card(Model::Ibm, TEXT, 0, 0x29);
            card.mem_write(BASE, 0x80);
            card.mem_write(BASE + 1, attribute);
            let shown = picture(&mut card);
            let colors = |picture: &[u8], y| [0, 1].map(|x| at(picture, x, y));
            assert_eq!(colors(&shown, 0), normal, "{attribute:02X}");
            assert_eq!(colors(&shown, 12)[1], underlined, "{attribute:02X}");
            card.io_write(0x3B8, 0x09);
            assert_eq!(colors(&picture(&mut card), 0), steady, "{attribute:02X}");
        }
    }

    #[test]
    fn cursor_and_characters_blink() {
        let mut card = card(Model::Ibm, TEXT, 0, 0x29);
        card.mem_write(BASE, 0x80);
        card.mem_write(BASE + 1, 0x87);
        card.mem_write(BASE + 81 * 2 + 1, 0x07);
        card.set_crtc(14, 0);
        card.set_crtc(15, 81); // Second character of the second row
        card.advance(2 * FRAME_NS);
        let (mut character, mut cursor) = (0, 0);
        for _ in 0..64 {
            card.advance(FRAME_NS);
            character += u32::from(at(&card.shown, 0, 0) != 0);
            let lit: Vec<_> = (14 * WIDTH..WIDTH * HEIGHT)
                .filter(|&i| card.shown[i] != 0)
                .collect();
            if !lit.is_empty() {
                cursor += 1;
                assert_eq!((lit[0], lit.len()), ((14 + 11) * WIDTH + 9, 18));
            }
        }
        assert_eq!((character, cursor), (32, 32));
    }

    #[test]
    fn two_pages_of_graphics() {
        let mut card = card(Model::Hercules, GRAPHICS, 3, 0x0A);
        // The first and the last dot of the first page, and one of the second
        card.mem_write(0xB0000, 0x80);
        card.mem_write(0xB6000 + 86 * 90 + 89, 0x01);
        card.mem_write(0xB8000 + 0x2000, 0x40);
        let first = picture(&mut card);
        let lit = |picture: &[u8]| -> Vec<_> {
            let dots = picture.iter().enumerate().filter(|(_, &dot)| dot != 0);
            dots.map(|(i, _)| (i % WIDTH, i / WIDTH)).collect()
        };
        // 348 lines, which the monitor has two lines lower
        assert_eq!(lit(&first), [(0, 2), (719, 349)]);
        card.io_write(0x3B8, 0x8A);
        assert_eq!(lit(&picture(&mut card)), [(1, 3)]);
    }

    #[test]
    fn the_switch_allows_graphics_and_memory() {
        let mut hercules = card(Model::Hercules, TEXT, 0, 0x2A);
        assert!(!hercules.graphics());
        hercules.mem_write(0xB1000, 0x11);
        hercules.mem_write(0xB8000, 0x22);
        assert_eq!(
            [0xB0000, 0xB8000].map(|a| hercules.mem_read(a)),
            [0x11, 0xFF]
        );
        hercules.io_write(0x3BF, 1);
        assert!(hercules.graphics());
        assert_eq!([0xB0000, 0xB1000].map(|a| hercules.mem_read(a)), [0x11, 0]);
        assert_eq!(hercules.mem_read(0xB8000), 0xFF);
        hercules.io_write(0x3BF, 3);
        hercules.mem_write(0xBFFFF, 0x33);
        assert_eq!([0xB7FFF, 0xBFFFF].map(|a| hercules.mem_read(a)), [0, 0x33]);

        let mut ibm = card(Model::Ibm, TEXT, 3, 0x2A);
        assert!(!ibm.graphics());
        ibm.mem_write(0xB7123, 0x44);
        assert_eq!([0xB0123, 0xB8123].map(|a| ibm.mem_read(a)), [0x44, 0xFF]);
        assert_eq!(ibm.mem_read(0xA0000), 0xFF);
    }

    /// Parts of the time that the bits are set
    fn status_bits(card: &mut Mda) -> [u64; 8] {
        let mut counts = [0; 8];
        card.advance(FRAME_NS);
        for _ in 0..FRAME_NS / 1000 {
            card.advance(1000);
            let status = card.io_read(0x3BA);
            for (bit, count) in counts.iter_mut().enumerate() {
                *count += status as u64 >> bit & 1;
            }
        }
        counts.map(|count| count * 1000 / (FRAME_NS / 1000))
    }

    #[test]
    fn status_follows_the_beam() {
        let mut ibm = card(Model::Ibm, TEXT, 0, 0x29);
        let bits = status_bits(&mut ibm);
        // 15 of 98 columns
        assert!((150..156).contains(&bits[0]), "{bits:?}");
        assert_eq!(bits[1..], [0, 0, 0, 1000, 1000, 1000, 1000]);

        let mut hercules = card(Model::Hercules, GRAPHICS, 3, 0x0A);
        (0..0x8000).for_each(|i| hercules.mem_write(BASE + i, 0xFF));
        let bits = status_bits(&mut hercules);
        // 7 of 54 columns, 45 of 54 columns in 348 of 370 lines, all but 16 lines
        assert!((126..133).contains(&bits[0]), "{bits:?}");
        assert!((780..788).contains(&bits[3]), "{bits:?}");
        assert!((953..960).contains(&bits[7]), "{bits:?}");
        assert_eq!([1, 2, 4, 5, 6].map(|bit| bits[bit]), [0; 5]);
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
        let mut card = card(Model::Hercules, TEXT, 0, 0x29);
        for _ in 0..20_000 {
            let port = 0x3B0 + (next() as u16 & 0xF);
            card.io_write(port, next());
            card.io_read(0x3BA);
            card.advance(next() as u64 * 500);
        }
        assert!(card.frames > 30);
    }
}
