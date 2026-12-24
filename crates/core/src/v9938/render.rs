//! The picture of the V9938: the background of all display modes and the sprites

use super::{planar, Mode, V9938};
use super::{BORDER, DISPLAY_WIDTH, PICTURE_WIDTH, VRAM_SIZE};

/// Colors of sprites in Graphic 7, which ignores the palette (as `0xGRB`)
const GRAPHIC7_SPRITES: [u16; 16] = [
    0x000, 0x002, 0x030, 0x032, 0x300, 0x302, 0x330, 0x332, 0x472, 0x007, 0x070, 0x077, 0x700,
    0x707, 0x770, 0x777,
];

/// No sprite at a position in [`SpriteLine`]
const NO_SPRITE: u8 = 0xFF;

/// Colors of the sprites on the current line
pub(super) type SpriteLine = [u8; 256];
pub(super) const EMPTY_SPRITE_LINE: SpriteLine = [NO_SPRITE; 256];

/// A sprite that crosses the current line
#[derive(Clone, Copy)]
struct Sprite {
    x: i32,
    /// Dots from the left in the upper bits
    pattern: u32,
    attribute: u8,
}

/// Sprite attribute bits
const EARLY_CLOCK: u8 = 0x80;
const COMBINE: u8 = 0x40;
const IGNORE_COLLISION: u8 = 0x20;

/// ARGB of a color in the format of the palette registers, `0xGRB`
fn argb(grb: u16) -> u32 {
    let level = |shift: u16| (grb >> shift & 7) as u32 * 255 / 7;
    0xFF00_0000 | level(4) << 16 | level(8) << 8 | level(0)
}

/// ARGB of a Graphic 7 dot: 3 bits green, 3 red, 2 blue
fn argb_256(color: u8) -> u32 {
    let color = color as u16;
    let blue = [0, 2, 4, 7][color as usize & 3];
    argb((color >> 5) << 8 | (color >> 2 & 7) << 4 | blue)
}

impl V9938 {
    /// The 16 colors as they are now
    pub(super) fn colors(&self) -> [u32; 16] {
        self.palette.map(argb)
    }

    fn read_table(&self, address: usize) -> u8 {
        self.vram[address % VRAM_SIZE]
    }

    fn name_mask(&self) -> usize {
        (self.registers[2] as usize) << 10 | 0x3FF
    }

    fn color_mask(&self) -> usize {
        (self.registers[10] as usize) << 14 | (self.registers[3] as usize) << 6 | 0x3F
    }

    fn pattern_mask(&self) -> usize {
        (self.registers[4] as usize) << 11 | 0x7FF
    }

    /// R8 bit 5: color 0 is a color like the others
    fn zero_is_opaque(&self) -> bool {
        self.registers[8] & 0x20 != 0
    }

    /// The even page is shown instead of the odd one selected in R2
    fn shows_even_page(&self) -> bool {
        let alternates = self.registers[9] & 0x04 != 0;
        self.blink || alternates && !self.odd_field
    }

    /// Draw the current line with the registers as they are now
    pub(super) fn draw_line(&self, line: &mut [u32; PICTURE_WIDTH]) {
        let colors = self.colors();
        let mode = self.mode;
        let backdrop = self.registers[7];
        let border = match mode {
            Mode::Graphic7 => [argb_256(backdrop); 2],
            Mode::Graphic5 => [backdrop >> 2 & 3, backdrop & 3].map(|c| colors[c as usize]),
            _ => [colors[backdrop as usize & 0x0F]; 2],
        };
        for pair in line.as_chunks_mut::<2>().0 {
            pair.copy_from_slice(&border);
        }
        if !self.shows_picture() {
            return;
        }

        // Color 0 lets the backdrop through; Graphic 5 has another one for
        // every second dot
        let mut opaque = [colors; 2];
        if !self.zero_is_opaque() {
            opaque[0][0] = border[0];
            opaque[1][0] = border[1];
        }

        let shift = (self.horizontal_adjust as i32 - 7) * 2;
        let left = (BORDER as i32 + shift) as usize;
        let y = (self.display_line + self.registers[23] as i32) as usize & 0xFF;
        if mode.is_text() {
            // 480 dots, in V99x8 fashion a bit to the right of the middle
            let text = &mut line[left + 18..left + 18 + 480];
            match mode {
                Mode::Text1 => self.draw_text1(text, y, &opaque[0]),
                _ => self.draw_text2(text, y, &opaque[0]),
            }
            return;
        }
        let display = &mut line[left..left + DISPLAY_WIDTH];
        match mode {
            Mode::Graphic1 => self.draw_graphic1(display, y, &opaque[0]),
            Mode::Graphic2 | Mode::Graphic3 => self.draw_graphic2(display, y, &opaque[0]),
            Mode::Multicolor => self.draw_multicolor(display, y, &opaque[0]),
            Mode::Graphic4 | Mode::Graphic5 => self.draw_bitmap(display, y, &opaque),
            Mode::Graphic6 | Mode::Graphic7 => self.draw_planar(display, y, &opaque[0]),
            Mode::Text1 | Mode::Text2 | Mode::Undefined => display.fill(colors[15]),
        }

        for (x, &color) in self.sprite_line.iter().enumerate() {
            if color != NO_SPRITE {
                let dots = &mut display[x * 2..x * 2 + 2];
                match mode {
                    Mode::Graphic5 => {
                        dots[0] = colors[color as usize >> 2];
                        dots[1] = colors[color as usize & 3];
                    }
                    Mode::Graphic7 => dots.fill(argb(GRAPHIC7_SPRITES[color as usize])),
                    _ => dots.fill(colors[color as usize]),
                }
            }
        }
    }

    /// 40 characters of 6×8 dots
    fn draw_text1(&self, text: &mut [u32], y: usize, colors: &[u32; 16]) {
        let color = self.registers[7];
        let (on, off) = (colors[color as usize >> 4], colors[color as usize & 15]);
        // The rows of characters do not scroll, only the lines in them
        let row = self.display_line as usize / 8;
        for (column, cell) in text.as_chunks_mut::<12>().0.iter_mut().enumerate() {
            let name = self.read_table(self.name_mask() & (0x1_F000 | (0xC00 + row * 40 + column)));
            let pattern =
                self.read_table(self.pattern_mask() & (0x1_F800 | (name as usize * 8) | y & 7));
            for (dot, pair) in cell.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                pair.fill(if pattern & 0x80 >> dot != 0 { on } else { off });
            }
        }
    }

    /// 80 characters of 6×8 dots, each of which can have the colors of R12
    fn draw_text2(&self, text: &mut [u32], y: usize, colors: &[u32; 16]) {
        let pair = |color: u8| [colors[color as usize & 15], colors[color as usize >> 4]];
        let normal = pair(self.registers[7]);
        let blinking = if self.blink {
            // A blinking character of color 0 cannot be seen
            let color = self.registers[12];
            pair(if color < 0x10 { color * 0x11 } else { color })
        } else {
            normal
        };
        let row = self.display_line as usize / 8;
        for (column, cell) in text.as_chunks_mut::<6>().0.iter_mut().enumerate() {
            let index = row * 80 + column;
            let name = self.read_table(self.name_mask() & (0x1_F000 | index));
            let blinks = self.read_table(self.color_mask() & (0x1_FE00 | (index / 8)));
            let pattern =
                self.read_table(self.pattern_mask() & (0x1_F800 | (name as usize * 8) | y & 7));
            let colors = if blinks & 0x80 >> (index % 8) != 0 {
                blinking
            } else {
                normal
            };
            for (dot, pixel) in cell.iter_mut().enumerate() {
                *pixel = colors[(pattern >> (7 - dot) & 1) as usize];
            }
        }
    }

    /// Name of the character at a column (0-31) of the line
    fn name(&self, column: usize, y: usize) -> usize {
        self.read_table(self.name_mask() & (0x1_FC00 | (y / 8 * 32) | column)) as usize
    }

    fn draw_pattern(cell: &mut [u32], pattern: u8, color: u8, colors: &[u32; 16]) {
        let pair = [colors[color as usize & 15], colors[color as usize >> 4]];
        for (dot, pixels) in cell.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            pixels.fill(pair[(pattern >> (7 - dot) & 1) as usize]);
        }
    }

    fn draw_graphic1(&self, display: &mut [u32], y: usize, colors: &[u32; 16]) {
        for (column, cell) in display.as_chunks_mut::<16>().0.iter_mut().enumerate() {
            let name = self.name(column, y);
            let pattern = self.read_table(self.pattern_mask() & (0x1_F800 | (name * 8) | y & 7));
            let color = self.read_table(self.color_mask() & (0x1_FFC0 | (name / 8)));
            Self::draw_pattern(cell, pattern, color, colors);
        }
    }

    fn draw_graphic2(&self, display: &mut [u32], y: usize, colors: &[u32; 16]) {
        for (column, cell) in display.as_chunks_mut::<16>().0.iter_mut().enumerate() {
            // Each quarter of the 256 lines has its own characters
            let name = (y & 0xC0) << 2 | self.name(column, y);
            let index = 0x1_E000 | (name * 8) | y & 7;
            let pattern = self.read_table(self.pattern_mask() & index);
            let color = self.read_table(self.color_mask() & index);
            Self::draw_pattern(cell, pattern, color, colors);
        }
    }

    fn draw_multicolor(&self, display: &mut [u32], y: usize, colors: &[u32; 16]) {
        for (column, cell) in display.as_chunks_mut::<16>().0.iter_mut().enumerate() {
            let index = 0x1_F800 | (self.name(column, y) * 8) | (y / 4) & 7;
            Self::draw_pattern(
                cell,
                0xF0,
                self.read_table(self.pattern_mask() & index),
                colors,
            );
        }
    }

    /// Graphic 4 (256 dots of 16 colors) and Graphic 5 (512 dots of 4)
    fn draw_bitmap(&self, display: &mut [u32], y: usize, colors: &[[u32; 16]; 2]) {
        let mut mask = self.name_mask();
        if self.shows_even_page() {
            mask &= !0x8000;
        }
        let four_colors = self.mode == Mode::Graphic5;
        for (x, dots) in display.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let byte = self.read_table(mask & (0x1_8000 | y << 7 | x));
            if four_colors {
                for (dot, pixel) in dots.iter_mut().enumerate() {
                    *pixel = colors[dot & 1][(byte >> (6 - dot * 2) & 3) as usize];
                }
            } else {
                dots[..2].fill(colors[0][byte as usize >> 4]);
                dots[2..].fill(colors[0][byte as usize & 15]);
            }
        }
    }

    /// Graphic 6 (512 dots of 16 colors) and Graphic 7 (256 dots of 256)
    fn draw_planar(&self, display: &mut [u32], y: usize, colors: &[u32; 16]) {
        let mut mask = (self.registers[2] as usize & 0x3F) << 11 | 0x7FF;
        if self.shows_even_page() {
            mask &= !0x1_0000;
        }
        let palette = self.mode == Mode::Graphic6;
        for (x, dots) in display.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let byte = self.read_table(planar(mask & (0x1_0000 | y << 8 | x)));
            if palette {
                dots[0] = colors[byte as usize >> 4];
                dots[1] = colors[byte as usize & 15];
            } else {
                dots.fill(argb_256(byte));
            }
        }
    }

    /// Find the sprites of the current line, with their effect on the status
    /// registers. The chip does this during the line before.
    pub(super) fn evaluate_sprites(&mut self) {
        self.sprite_line = EMPTY_SPRITE_LINE;
        if !self.shows_picture() || !self.sprites_enabled || !self.mode.has_sprites() {
            return;
        }
        let multicolored = self.mode.has_multicolored_sprites();
        let (limit, end) = if multicolored { (8, 216) } else { (4, 208) };
        let read = |address: usize| {
            let address = address & (VRAM_SIZE - 1);
            self.vram[if self.mode.is_planar() {
                planar(address)
            } else {
                address
            }]
        };
        let attributes =
            (self.registers[11] as usize) << 15 | (self.registers[5] as usize) << 7 | 0x7F;
        let patterns = (self.registers[6] as usize) << 11;
        let large = self.registers[1] & 0x02 != 0;
        let magnified = self.registers[1] & 0x01 != 0;
        let height = if large { 16 } else { 8 } << magnified as u32;
        // Sprites are shown a line below their position
        let y = self.display_line + self.registers[23] as i32 - 1;

        let mut sprites = [Sprite {
            x: 0,
            pattern: 0,
            attribute: 0,
        }; 8];
        let mut count = 0;
        let mut overflow = None;
        let mut number = 0;
        while number < 32 {
            let base = if multicolored {
                attributes & (0x1_FE00 | (number * 4))
            } else {
                attributes & (0x1_FF80 | (number * 4))
            };
            let top = read(base);
            if top == end {
                break;
            }
            let mut row = (y - top as i32) as usize & 0xFF;
            if row < height {
                if count == limit {
                    overflow = Some(number as u8);
                    break;
                }
                if magnified {
                    row /= 2;
                }
                let attribute = if multicolored {
                    read(attributes & (0x1_FC00 | (number * 16) | row))
                } else {
                    read(base + 3)
                };
                let name = read(base + 2) as usize;
                let pattern = if large {
                    let address = patterns | ((name & 0xFC) * 8) | row;
                    (read(address) as u32) << 24 | (read(address + 16) as u32) << 16
                } else {
                    (read(patterns | (name * 8) | row) as u32) << 24
                };
                let shift = if attribute & EARLY_CLOCK != 0 { 32 } else { 0 };
                sprites[count] = Sprite {
                    x: read(base + 1) as i32 - shift,
                    pattern: if magnified { magnify(pattern) } else { pattern },
                    attribute,
                };
                count += 1;
            }
            number += 1;
        }

        // The first sprite too many is kept until the status is read
        let flags = self.status0;
        match overflow {
            Some(sprite) if flags & 0xC0 == 0 => self.status0 = 0x40 | flags & 0x20 | sprite,
            _ if flags & 0x40 == 0 => self.status0 = flags & 0xA0 | number.min(31) as u8,
            _ => {}
        }

        let sprites = &sprites[..count];
        if sprites.is_empty() {
            return;
        }
        self.find_collision(sprites, multicolored);
        self.draw_sprites(sprites, multicolored);
    }

    fn find_collision(&mut self, sprites: &[Sprite], multicolored: bool) {
        if self.status0 & 0x20 != 0 {
            return;
        }
        let mut occupied = [false; 256];
        let mut first = None;
        for sprite in sprites {
            if multicolored && sprite.attribute & (COMBINE | IGNORE_COLLISION) != 0
                || sprite.attribute & 0x0F == 0 && !self.zero_is_opaque()
            {
                continue;
            }
            for x in sprite.dots() {
                if occupied[x] {
                    first = Some(first.map_or(x, |first: usize| first.min(x)));
                }
                occupied[x] = true;
            }
        }
        if let Some(x) = first {
            self.status0 |= 0x20;
            // The coordinates count from the border
            self.collision = [x as u16 + 12, (self.display_line - 1 + 8) as u16];
        }
    }

    fn draw_sprites(&mut self, sprites: &[Sprite], multicolored: bool) {
        let combines = |sprite: &Sprite| multicolored && sprite.attribute & COMBINE != 0;
        // A sprite that combines needs one before it that does not
        let Some(first) = sprites.iter().position(|sprite| !combines(sprite)) else {
            return;
        };
        for index in (first..sprites.len()).rev() {
            let sprite = &sprites[index];
            let color = sprite.attribute & 0x0F;
            if color == 0 && !self.zero_is_opaque() {
                continue;
            }
            for x in sprite.dots() {
                self.sprite_line[x] = color;
                for other in sprites[index + 1..].iter().take_while(|s| combines(s)) {
                    if other.covers(x) {
                        self.sprite_line[x] |= other.attribute & 0x0F;
                    }
                }
            }
        }
    }
}

/// Double the width of a pattern of 16 dots
fn magnify(pattern: u32) -> u32 {
    (0..16)
        .filter(|dot| pattern & 0x8000_0000 >> dot != 0)
        .fold(0, |wide, dot| wide | 0xC000_0000 >> (dot * 2))
}

impl Sprite {
    fn covers(&self, x: usize) -> bool {
        let dot = x as i32 - self.x;
        (0..32).contains(&dot) && self.pattern & 0x8000_0000 >> dot != 0
    }

    /// The positions on the screen that the sprite covers
    fn dots(&self) -> impl Iterator<Item = usize> {
        let Self { x, pattern, .. } = *self;
        (0..32)
            .filter(move |dot| pattern & 0x8000_0000 >> dot != 0)
            .map(move |dot| x + dot)
            .filter(|x| (0..256).contains(x))
            .map(|x| x as usize)
    }
}
