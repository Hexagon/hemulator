//! The picture, drawn one line at a time when the beam reaches the line
//!
//! A line is drawn from the registers as they are at that moment, so everything
//! that a program changes between lines, by HDMA or interrupts, has its effect.
//!
//! Each layer is turned into dots, and every dot competes for its place on the
//! main and the sub screen by its height ([`heights`]). After that color math
//! combines the two screens. In the high resolution modes they are shown next to
//! each other instead: the sub screen has the left half of every pixel.
//!
//! Sources: <https://snes.nesdev.org/wiki/PPU_registers>,
//! <https://snes.nesdev.org/wiki/Backgrounds>, <https://snes.nesdev.org/wiki/Mode_7>,
//! <https://snes.nesdev.org/wiki/Offset-per-tile>, <https://snes.nesdev.org/wiki/Color_math>
//! and <https://snes.nesdev.org/wiki/Sprites>.

use super::{Ppu, VRAM_SIZE};
use emu_core::types::Frame;

const WIDTH: usize = 256;
/// Most lines that a picture can have
const LINES: usize = 239;

const OBJ: usize = 4;
const BACKDROP: usize = 5;

/// Sprites and 8x8 tiles of them that fit on a line
const SPRITES_PER_LINE: usize = 32;
const TILES_PER_LINE: usize = 34;
const LEFTMOST: i32 = -256;

/// The picture as the beam has left it on the screen
pub(super) struct Picture {
    /// Two pixels for each dot of 256, two rows for each line of the fields
    pixels: Vec<u32>,
    /// Since the first line: whether a line used both pixels of a dot, or
    /// the fields differ
    wide: bool,
    interlaced: bool,
    /// Lines drawn so far
    lines: usize,
    /// First line of the current row of mosaic blocks, and lines until the
    /// next. A new size waits for the current row to end.
    block_top: usize,
    block_left: usize,
}

impl Default for Picture {
    fn default() -> Self {
        Self {
            pixels: vec![0xFF00_0000; 2 * WIDTH * 2 * LINES],
            wide: false,
            interlaced: false,
            lines: 224,
            block_top: 1,
            block_left: 0,
        }
    }
}

/// What one of the two screens shows at a dot
#[derive(Clone, Copy)]
struct Dot {
    height: u8,
    /// 15 bits: blue, green, red
    color: u16,
    layer: usize,
    /// Color math leaves the sprites of the first four palettes alone
    math: bool,
}

/// A dot of a background before it is placed
#[derive(Clone, Copy, Default)]
struct BgDot {
    /// `None` where the background is transparent
    color: Option<u16>,
    high: bool,
}

type Screen = [Dot; WIDTH];

/// How a background is stored in the current mode
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Tiles with this number of bits per pixel
    Tiles(usize),
    Mode7,
    /// The second background of mode 7
    Mode7Priority,
}

/// Heights of the backgrounds for tiles of low and high priority, and of the
/// sprites for their four priorities. The highest is seen.
fn heights(mode: u8, bg3_on_top: bool) -> ([[u8; 2]; 4], [u8; 4]) {
    match mode {
        0 => ([[8, 11], [7, 10], [2, 5], [1, 4]], [3, 6, 9, 12]),
        1 if bg3_on_top => ([[5, 8], [4, 7], [1, 10], [0, 0]], [2, 3, 6, 9]),
        1 => ([[6, 9], [5, 8], [1, 3], [0, 0]], [2, 4, 7, 10]),
        7 => ([[3, 3], [1, 5], [0, 0], [0, 0]], [2, 4, 6, 8]),
        _ => ([[3, 7], [1, 5], [0, 0], [0, 0]], [2, 4, 6, 8]),
    }
}

impl Ppu {
    /// Lines with a picture: 224, or 239 when a program asks for them
    pub fn visible_lines(&self) -> usize {
        if self.setini & 0x04 != 0 {
            LINES
        } else {
            224
        }
    }

    /// Draw line `v` of the picture. The first one is 1: nothing is seen while
    /// the beam is on line 0.
    pub fn render_line(&mut self, v: usize) {
        let row = v - 1;
        if row == 0 {
            self.picture.wide = false;
            self.picture.interlaced = false;
            self.picture.block_left = 0;
        }
        if self.picture.block_left == 0 {
            self.picture.block_top = v;
            self.picture.block_left = usize::from(self.mosaic >> 4) + 1;
        }
        self.picture.block_left -= 1;
        if row >= LINES {
            return;
        }
        self.picture.lines = v;
        let interlaced = self.setini & 0x01 != 0;
        self.picture.interlaced |= interlaced;
        let line = if self.screen_display & 0x80 != 0 {
            [0xFF00_0000; 2 * WIDTH]
        } else {
            self.draw_line(v)
        };
        for field in 0..2 {
            if !interlaced || field == self.interlace_field as usize {
                let start = (row * 2 + field) * 2 * WIDTH;
                self.picture.pixels[start..start + 2 * WIDTH].copy_from_slice(&line);
            }
        }
    }

    /// The picture as far as it has been drawn
    pub fn picture(&self) -> Frame {
        let columns = if self.picture.wide { 1 } else { 2 };
        let rows = if self.picture.interlaced { 1 } else { 2 };
        let (width, height) = (2 * WIDTH / columns, 2 * self.picture.lines / rows);
        let lines = self.picture.pixels.chunks(2 * WIDTH).step_by(rows);
        Frame {
            width: width as u32,
            height: height as u32,
            pixels: lines
                .take(height)
                .flat_map(|line| line.iter().step_by(columns).copied())
                .collect(),
        }
    }

    fn draw_line(&mut self, v: usize) -> [u32; 2 * WIDTH] {
        let mode = self.bgmode & 0x07;
        let high_resolution = mode == 5 || mode == 6;
        let wide = high_resolution || self.setini & 0x08 != 0;
        self.picture.wide |= wide;

        let windows = self.window_regs();
        let backdrop = Dot {
            height: 0,
            color: self.cgram_color(0),
            layer: BACKDROP,
            math: true,
        };
        let mut main = [backdrop; WIDTH];
        let mut sub = [backdrop; WIDTH];
        let (bg_heights, sprite_heights) = heights(mode, self.bgmode & 0x08 != 0);

        let mode7_priority = if self.setini & 0x40 != 0 {
            Some(Kind::Mode7Priority)
        } else {
            None
        };
        use Kind::{Mode7, Tiles};
        let backgrounds: [Option<Kind>; 4] = match mode {
            0 => [Some(Tiles(2)); 4],
            1 => [Some(Tiles(4)), Some(Tiles(4)), Some(Tiles(2)), None],
            2 => [Some(Tiles(4)), Some(Tiles(4)), None, None],
            3 => [Some(Tiles(8)), Some(Tiles(4)), None, None],
            4 => [Some(Tiles(8)), Some(Tiles(2)), None, None],
            5 => [Some(Tiles(4)), Some(Tiles(2)), None, None],
            6 => [Some(Tiles(4)), None, None, None],
            _ => [Some(Mode7), mode7_priority, None, None],
        };
        for (bg, kind) in backgrounds.into_iter().enumerate() {
            let Some(kind) = kind.filter(|_| (self.tm | self.ts) & 1 << bg != 0) else {
                continue;
            };
            let mut dots = [BgDot::default(); 2 * WIDTH];
            match kind {
                Tiles(bits) => self.tile_dots(bg, bits, v, high_resolution, &mut dots),
                _ => self.mode7_dots(bg, kind, v, &mut dots),
            }
            // In high resolution the screens show different dots
            let left = |x: usize| if high_resolution { 2 * x } else { x };
            let right = |x: usize| if high_resolution { 2 * x + 1 } else { x };
            let place =
                |screen: &mut Screen, enable: u8, masked: u8, at: &dyn Fn(usize) -> usize| {
                    if enable & 1 << bg == 0 {
                        return;
                    }
                    let mask = layer_mask(&windows, bg, masked);
                    for (x, dot) in screen.iter_mut().enumerate() {
                        let new = dots[at(x)];
                        let height = bg_heights[bg][new.high as usize];
                        if let Some(color) = new.color {
                            if height > dot.height && !mask.is_some_and(|mask| mask[x]) {
                                *dot = Dot {
                                    height,
                                    color,
                                    layer: bg,
                                    math: true,
                                };
                            }
                        }
                    }
                };
            place(&mut main, self.tm, self.tmw, &right);
            place(&mut sub, self.ts, self.tsw, &left);
        }
        self.place_sprites(v, sprite_heights, &windows, &mut main, &mut sub);
        self.mix(&windows, wide, &main, &sub)
    }

    /// Color math, brightness and conversion to pixels
    fn mix(&self, windows: &WindowRegs, wide: bool, main: &Screen, sub: &Screen) -> [u32; 512] {
        let window: [bool; WIDTH] = std::array::from_fn(|x| {
            windows.combined(windows.wobjsel >> 4, windows.wobjlog >> 2, x)
        });
        // Where something happens: never, outside the window, inside it, always
        let applies = |choice: u8, x: usize| match choice & 0x03 {
            0 => false,
            1 => !window[x],
            2 => window[x],
            _ => true,
        };
        let fixed = u16::from(self.fixed_color_b) << 10
            | u16::from(self.fixed_color_g) << 5
            | u16::from(self.fixed_color_r);
        let add_screen = self.cgwsel & 0x02 != 0;
        let halve = self.cgadsub & 0x40 != 0;
        let subtract = self.cgadsub & 0x80 != 0;
        let combine = |dot: &Dot, other: &Dot, x: usize| {
            let black = applies(self.cgwsel >> 6, x);
            let color = if black { 0 } else { dot.color };
            if self.cgadsub & 1 << dot.layer == 0 || !dot.math || applies(self.cgwsel >> 4, x) {
                return color;
            }
            // An empty sub screen has the fixed color, but in high resolution
            // both screens have the first color of CGRAM
            let empty = add_screen && other.layer == BACKDROP;
            let addend = if add_screen && (wide || !empty) {
                other.color
            } else {
                fixed
            };
            color_math(color, addend, subtract, halve && !empty && !black)
        };

        let brightness = u32::from(self.screen_display & 0x0F);
        let mut line = [0; 2 * WIDTH];
        for x in 0..WIDTH {
            let right = combine(&main[x], &sub[x], x);
            let left = if wide {
                combine(&sub[x], &main[x], x)
            } else {
                right
            };
            line[2 * x] = to_rgb(left, brightness);
            line[2 * x + 1] = to_rgb(right, brightness);
        }
        line
    }

    /// The dots of a background made of tiles. In high resolution all 512 of
    /// `dots` are used.
    fn tile_dots(
        &self,
        bg: usize,
        bits: usize,
        v: usize,
        high_resolution: bool,
        dots: &mut [BgDot; 2 * WIDTH],
    ) {
        let mode = self.bgmode & 0x07;
        let scale = if high_resolution { 2 } else { 1 };
        let large = self.bgmode & 0x10 << bg != 0;
        let tile_width = if large || high_resolution { 16 } else { 8 };
        let (mosaic_x, line) = self.mosaic(bg, v);
        // With interlace a high resolution background has 448 lines
        let line = if high_resolution && self.setini & 0x01 != 0 {
            2 * line + self.interlace_field as usize
        } else {
            line
        };

        // A coarsened background has whole dots also in high resolution
        let block = if self.mosaic & 1 << bg != 0 {
            mosaic_x * scale
        } else {
            1
        };

        let (scroll_x, scroll_y) = self.scroll(bg);
        let scroll_x = scroll_x * scale;
        let per_tile = matches!(mode, 2 | 4 | 6);
        let direct = bits == 8 && self.cgwsel & 0x01 != 0;
        let palettes = if mode == 0 { bg * 32 } else { 0 };

        // The row of the tile that was read last, for the eight dots from `first`
        let mut cached = None;
        let mut row = [0u8; 8];
        let mut entry = 0;
        for (x, dot) in dots.iter_mut().enumerate().take(WIDTH * scale) {
            let x = x - x % block;
            let (from_x, from_y) = if per_tile {
                self.offset_per_tile(bg, x / scale, x, scale, line, (scroll_x, scroll_y))
            } else {
                (x + scroll_x, line + scroll_y)
            };
            if cached != Some((from_x / 8, from_y)) {
                cached = Some((from_x / 8, from_y));
                entry =
                    self.map_entry(bg, from_x / tile_width, from_y / if large { 16 } else { 8 });
                let mut tile = entry as usize & 0x3FF;
                let (flip_x, flip_y) = (entry & 0x4000 != 0, entry & 0x8000 != 0);
                if tile_width == 16 && (from_x & 8 != 0) != flip_x {
                    tile += 1;
                }
                if large && (from_y & 8 != 0) != flip_y {
                    tile += 16;
                }
                let tile_row = if flip_y { 7 - from_y % 8 } else { from_y % 8 };
                let base = usize::from([self.bg12nba, self.bg34nba][bg / 2] >> (bg % 2 * 4) & 0x0F);
                let address = (base << 13) + (tile & 0x3FF) * 8 * bits + tile_row * 2;
                row = self.tile_row(address, bits, flip_x);
            }
            let index = row[from_x % 8];
            if index == 0 {
                continue;
            }
            let palette = usize::from(entry >> 10 & 0x07);
            let color = if direct {
                direct_color(index, palette as u16)
            } else if bits == 8 {
                self.cgram_color(index as usize)
            } else {
                self.cgram_color(palettes + (palette << bits) + index as usize)
            };
            *dot = BgDot {
                color: Some(color),
                high: entry & 0x2000 != 0,
            };
        }
    }

    /// Eight pixels of a tile, from the left. `address` is that of the first two
    /// bit planes.
    fn tile_row(&self, address: usize, bits: usize, flip_x: bool) -> [u8; 8] {
        let mut row = [0; 8];
        for plane in 0..bits {
            let byte = self.vram[(address + plane / 2 * 16 + plane % 2) % VRAM_SIZE];
            for (x, pixel) in row.iter_mut().enumerate() {
                let bit = if flip_x { x } else { 7 - x };
                *pixel |= (byte >> bit & 1) << plane;
            }
        }
        row
    }

    /// Entry of the tile map of a background
    fn map_entry(&self, bg: usize, tile_x: usize, tile_y: usize) -> u16 {
        let control = [self.bg1sc, self.bg2sc, self.bg3sc, self.bg4sc][bg];
        // Up to four maps of 32x32 tiles, after each other
        let right = control & 0x01 != 0 && tile_x & 32 != 0;
        let below = control & 0x02 != 0 && tile_y & 32 != 0;
        let maps_per_row = if control & 0x01 != 0 { 2 } else { 1 };
        let map = right as usize + if below { maps_per_row } else { 0 };
        let address =
            (usize::from(control >> 2) << 11) + (map << 11) + (tile_y % 32 * 32 + tile_x % 32) * 2;
        u16::from_le_bytes([0, 1].map(|byte| self.vram[(address + byte) % VRAM_SIZE]))
    }

    fn scroll(&self, bg: usize) -> (usize, usize) {
        let (x, y) = [
            (self.bg1_hofs, self.bg1_vofs),
            (self.bg2_hofs, self.bg2_vofs),
            (self.bg3_hofs, self.bg3_vofs),
            (self.bg4_hofs, self.bg4_vofs),
        ][bg];
        (x as usize, y as usize)
    }

    /// Position in the background for modes 2, 4 and 6, where the third background
    /// holds a scroll position for each column but the first
    fn offset_per_tile(
        &self,
        bg: usize,
        dot: usize,
        x: usize,
        scale: usize,
        line: usize,
        (scroll_x, scroll_y): (usize, usize),
    ) -> (usize, usize) {
        let mut position = (x + scroll_x, line + scroll_y);
        let column = dot + (scroll_x / scale) % 8;
        if column < 8 {
            return position;
        }
        let (map_x, map_y) = self.scroll(2);
        let large = self.bgmode & 0x40 != 0;
        let size = if large { 16 } else { 8 };
        let entry_x = (column - 8 + (map_x & !7)) / size;
        let entry = |row: usize| self.map_entry(2, entry_x, (map_y + row) / size) as usize;
        let applies = |entry: usize| entry & 0x2000 << bg != 0;
        // The low bits of the column's position are those of the normal scrolling
        let horizontal = |entry: usize| (column + (entry & 0x3F8)) * scale + x % scale;

        let first = entry(0);
        if self.bgmode & 0x07 == 4 {
            if applies(first) {
                if first & 0x8000 != 0 {
                    position.1 = line + (first & 0x3FF);
                } else {
                    position.0 = horizontal(first);
                }
            }
        } else {
            let second = entry(8);
            if applies(first) {
                position.0 = horizontal(first);
            }
            if applies(second) {
                position.1 = line + (second & 0x3FF);
            }
        }
        position
    }

    /// Width of the blocks that a background is coarsened to, and the line that it
    /// shows on line `v`
    fn mosaic(&self, bg: usize, v: usize) -> (usize, usize) {
        if self.mosaic & 1 << bg == 0 {
            return (1, v);
        }
        (usize::from(self.mosaic >> 4) + 1, self.picture.block_top)
    }

    fn mode7_dots(&self, bg: usize, kind: Kind, v: usize, dots: &mut [BgDot; 2 * WIDTH]) {
        // 13 bits with a sign
        let signed = |value: i16| i32::from(value << 3 >> 3);
        // The difference to the center loses bits in the hardware
        let clip = |value: i32| {
            if value & 0x2000 != 0 {
                value | !0x3FF
            } else {
                value & 0x3FF
            }
        };
        let [a, b, c, d] = [self.m7a, self.m7b, self.m7c, self.m7d].map(i32::from);
        let (center_x, center_y) = (signed(self.m7x), signed(self.m7y));
        let from_x = clip(signed(self.m7hofs) - center_x);
        let from_y = clip(signed(self.m7vofs) - center_y);
        let (mosaic_x, line) = self.mosaic(bg, v);
        let y = if self.m7sel & 0x02 != 0 {
            255 - line as i32
        } else {
            line as i32
        };
        let start = |along: i32, across: i32, center: i32| {
            ((along * from_x) & !63)
                + ((across * y) & !63)
                + ((across * from_y) & !63)
                + (center << 8)
        };
        let (start_x, start_y) = (start(a, b, center_x), start(c, d, center_y));
        let direct = self.cgwsel & 0x01 != 0 && kind == Kind::Mode7;

        for (x, dot) in dots.iter_mut().enumerate().take(WIDTH) {
            let x = (x - x % mosaic_x) as i32;
            let x = if self.m7sel & 0x01 != 0 { 255 - x } else { x };
            let map_x = (start_x + a * x) >> 8;
            let map_y = (start_y + c * x) >> 8;
            let outside = (map_x | map_y) & !0x3FF != 0;
            if outside && self.m7sel >> 6 == 2 {
                continue;
            }
            let (map_x, map_y) = ((map_x & 0x3FF) as usize, (map_y & 0x3FF) as usize);
            let tile = if outside && self.m7sel >> 6 == 3 {
                0
            } else {
                self.vram[(map_y / 8 * 128 + map_x / 8) * 2] as usize
            };
            let index = self.vram[(tile * 64 + map_y % 8 * 8 + map_x % 8) * 2 + 1];
            let (index, high) = if kind == Kind::Mode7Priority {
                (index & 0x7F, index & 0x80 != 0)
            } else {
                (index, false)
            };
            if index != 0 {
                let color = if direct {
                    direct_color(index, 0)
                } else {
                    self.cgram_color(index as usize)
                };
                *dot = BgDot {
                    color: Some(color),
                    high,
                };
            }
        }
    }

    /// Find the sprites on line `v` and place their dots on both screens
    fn place_sprites(
        &mut self,
        v: usize,
        heights: [u8; 4],
        windows: &WindowRegs,
        main: &mut Screen,
        sub: &mut Screen,
    ) {
        let first = if self.oam_priority_rotation {
            usize::from(self.oam_addr.get() >> 2 & 0x7F)
        } else {
            0
        };
        // The sprites of a line are found during the line before
        let line = v - 1;
        let mut found = [Sprite::default(); SPRITES_PER_LINE];
        let mut count = 0;
        for i in 0..128 {
            let sprite = self.sprite((first + i) % 128);
            if !sprite.is_on(line, self.setini & 0x02 != 0) {
                continue;
            }
            if count == SPRITES_PER_LINE {
                self.sprite_range_over = true;
                break;
            }
            found[count] = sprite;
            count += 1;
        }

        // Tiles are read from the last sprite to the first, so when there are too
        // many the first sprites lose theirs
        let mut dots: [Option<(u8, usize)>; WIDTH] = [None; WIDTH];
        let mut tiles = 0;
        'sprites: for sprite in found[..count].iter().rev() {
            let mut row = (line.wrapping_sub(sprite.y)) % 256;
            if self.setini & 0x02 != 0 {
                row = 2 * row + self.interlace_field as usize;
            }
            if sprite.flip_y {
                // The halves of a tall sprite are mirrored on their own
                row = row / sprite.width * sprite.width + (sprite.width - 1 - row % sprite.width);
            }
            for column in 0..sprite.width / 8 {
                let left = sprite.x + 8 * column as i32;
                // The tiles of a sprite at the leftmost position are read, although
                // nothing of it is seen
                if sprite.x != LEFTMOST && (left <= -8 || left >= WIDTH as i32) {
                    continue;
                }
                if tiles == TILES_PER_LINE {
                    self.sprite_time_over = true;
                    break 'sprites;
                }
                tiles += 1;
                let from = if sprite.flip_x {
                    sprite.width / 8 - 1 - column
                } else {
                    column
                };
                let tile = (sprite.tile + ((row / 8) << 4)) & 0xF0 | (sprite.tile + from) & 0x0F;
                let address = sprite.page + tile * 32 + row % 8 * 2;
                let pixels = self.tile_row(address, 4, sprite.flip_x);
                for (x, pixel) in (left..).zip(pixels) {
                    if pixel != 0 && (0..WIDTH as i32).contains(&x) {
                        let color = 128 + sprite.palette * 16 + pixel as usize;
                        dots[x as usize] = Some((sprite.priority, color));
                    }
                }
            }
        }

        for (screen, enable, masked) in [(main, self.tm, self.tmw), (sub, self.ts, self.tsw)] {
            if enable & 1 << OBJ == 0 {
                continue;
            }
            let mask = layer_mask(windows, OBJ, masked);
            for (x, dot) in screen.iter_mut().enumerate() {
                let Some((priority, color)) = dots[x] else {
                    continue;
                };
                let height = heights[priority as usize];
                if height > dot.height && !mask.is_some_and(|mask| mask[x]) {
                    *dot = Dot {
                        height,
                        color: self.cgram_color(color),
                        layer: OBJ,
                        math: color >= 192,
                    };
                }
            }
        }
    }

    fn sprite(&self, index: usize) -> Sprite {
        let [x, y, tile, attributes] = std::array::from_fn(|i| self.oam[index * 4 + i]);
        let extra = self.oam[512 + index / 4] >> (index % 4 * 2);
        let sizes = match self.obsel >> 5 {
            0 => [(8, 8), (16, 16)],
            1 => [(8, 8), (32, 32)],
            2 => [(8, 8), (64, 64)],
            3 => [(16, 16), (32, 32)],
            4 => [(16, 16), (64, 64)],
            5 => [(32, 32), (64, 64)],
            6 => [(16, 32), (32, 64)],
            _ => [(16, 32), (32, 32)],
        };
        let large = extra >> 1 & 1 != 0;
        let (width, mut height) = sizes[usize::from(large)];
        if self.setini & 0x02 != 0 && !large && self.obsel >= 0xC0 {
            // The small sprites of the two odd sizes lose half in this mode
            height = 16;
        }
        let mut page = usize::from(self.obsel & 0x07) << 14;
        if attributes & 0x01 != 0 {
            page += (usize::from(self.obsel >> 3 & 0x03) + 1) << 13;
        }
        Sprite {
            x: i32::from(x) - i32::from(extra & 1) * 256,
            y: y as usize,
            width,
            height,
            tile: tile as usize,
            page,
            palette: usize::from(attributes >> 1 & 0x07),
            priority: attributes >> 4 & 0x03,
            flip_x: attributes & 0x40 != 0,
            flip_y: attributes & 0x80 != 0,
        }
    }

    fn window_regs(&self) -> WindowRegs {
        WindowRegs {
            wh: [self.wh0, self.wh1, self.wh2, self.wh3],
            w12sel: self.w12sel,
            w34sel: self.w34sel,
            wobjsel: self.wobjsel,
            wbglog: self.wbglog,
            wobjlog: self.wobjlog,
        }
    }

    fn cgram_color(&self, index: usize) -> u16 {
        u16::from_le_bytes([self.cgram[index * 2], self.cgram[index * 2 + 1]]) & 0x7FFF
    }
}

/// Window registers ($2123-$212B).
#[derive(Clone, Copy)]
struct WindowRegs {
    /// Window 1 left/right ($2126/$2127) and window 2 left/right ($2128/$2129).
    wh: [u8; 4],
    w12sel: u8,
    w34sel: u8,
    wobjsel: u8,
    wbglog: u8,
    wobjlog: u8,
}

impl WindowRegs {
    /// Whether `x` lies inside window `n` (0 or 1). A window whose left edge
    /// is to the right of its right edge is empty.
    #[inline]
    fn inside(&self, n: usize, x: usize) -> bool {
        let (left, right) = (self.wh[n * 2] as usize, self.wh[n * 2 + 1] as usize);
        left <= x && x <= right
    }

    /// Combine both windows for one layer.
    ///
    /// `select` holds the layer's four bits (bit 0 = window 1 invert, bit 1 =
    /// window 1 enable, bit 2 = window 2 invert, bit 3 = window 2 enable) and
    /// `logic` its two-bit combination mode (OR, AND, XOR, XNOR), which only
    /// applies when both windows are enabled.
    #[inline]
    fn combined(&self, select: u8, logic: u8, x: usize) -> bool {
        let w1 = self.inside(0, x) ^ (select & 0x01 != 0);
        let w2 = self.inside(1, x) ^ (select & 0x04 != 0);
        match (select & 0x02 != 0, select & 0x08 != 0) {
            (false, false) => false,
            (true, false) => w1,
            (false, true) => w2,
            (true, true) => match logic & 0x03 {
                0 => w1 || w2,
                1 => w1 && w2,
                2 => w1 ^ w2,
                _ => !(w1 ^ w2),
            },
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Sprite {
    /// Can be to the left of the picture
    x: i32,
    y: usize,
    width: usize,
    height: usize,
    tile: usize,
    /// Address of the first of the 256 tiles it can use
    page: usize,
    palette: usize,
    priority: u8,
    flip_x: bool,
    flip_y: bool,
}

impl Sprite {
    /// `half_height`: each field shows every other line of it
    fn is_on(&self, line: usize, half_height: bool) -> bool {
        let seen = self.x > -(self.width as i32) || self.x == LEFTMOST;
        let height = if half_height {
            self.height / 2
        } else {
            self.height
        };
        seen && line.wrapping_sub(self.y) % 256 < height
    }
}

/// Where the windows hide a layer. `None` if they are not used for it on a screen
/// with these `masked` layers.
fn layer_mask(windows: &WindowRegs, layer: usize, masked: u8) -> Option<[bool; WIDTH]> {
    if masked & 1 << layer == 0 {
        return None;
    }
    let (select, logic) = match layer {
        0 => (windows.w12sel, windows.wbglog),
        1 => (windows.w12sel >> 4, windows.wbglog >> 2),
        2 => (windows.w34sel, windows.wbglog >> 4),
        3 => (windows.w34sel >> 4, windows.wbglog >> 6),
        _ => (windows.wobjsel, windows.wobjlog),
    };
    Some(std::array::from_fn(|x| windows.combined(select, logic, x)))
}

/// A color made of the pixel itself (BBGGGRRR) and the palette of its tile (bgr)
fn direct_color(pixel: u8, palette: u16) -> u16 {
    let pixel = u16::from(pixel);
    (pixel & 0x07) << 2
        | (palette & 0x01) << 1
        | (pixel & 0x38) << 4
        | (palette & 0x02) << 5
        | (pixel & 0xC0) << 7
        | (palette & 0x04) << 10
}

fn color_math(color: u16, addend: u16, subtract: bool, halve: bool) -> u16 {
    [0, 5, 10].into_iter().fold(0, |result, shift| {
        let (a, b) = (color >> shift & 0x1F, addend >> shift & 0x1F);
        let sum = if subtract { a.saturating_sub(b) } else { a + b };
        let sum = if halve { sum / 2 } else { sum };
        result | sum.min(0x1F) << shift
    })
}

fn to_rgb(color: u16, brightness: u32) -> u32 {
    [0, 5, 10].into_iter().fold(0xFF, |rgb, shift| {
        let level = u32::from(color >> shift & 0x1F);
        (rgb << 8) | ((level << 3 | level >> 2) * brightness / 15)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: u32 = 0xFFFF_0000;
    const GREEN: u32 = 0xFF00_FF00;
    const BLUE: u32 = 0xFF00_00FF;
    const BLACK: u32 = 0xFF00_0000;

    fn word(ppu: &mut Ppu, address: usize, value: u16) {
        ppu.vram[address..address + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn color(ppu: &mut Ppu, index: usize, value: u16) {
        ppu.cgram[index * 2..index * 2 + 2].copy_from_slice(&value.to_le_bytes());
    }

    /// Mode 1 with the first background on. Tile 1 is all color 1 (red) and tile
    /// 2 all color 2 (green). The tile map is at $0000 and the tiles at $2000.
    fn ppu() -> Ppu {
        let mut ppu = Ppu::new();
        ppu.write_register(0x2105, 0x01);
        ppu.write_register(0x210B, 0x11);
        ppu.write_register(0x212C, 0x01);
        for line in 0..8 {
            word(&mut ppu, 0x2020 + line * 2, 0x00FF);
            word(&mut ppu, 0x2040 + line * 2, 0xFF00);
        }
        color(&mut ppu, 1, 0x001F);
        color(&mut ppu, 2, 0x03E0);
        // Backgrounds start one line above the picture
        for register in [0x210E, 0x2110] {
            ppu.write_register(register, 0xFF);
            ppu.write_register(register, 0x03);
        }
        ppu.write_register(0x2100, 0x0F);
        ppu
    }

    fn write_twice(ppu: &mut Ppu, register: u16, value: u16) {
        for byte in value.to_le_bytes() {
            ppu.write_register(register, byte);
        }
    }

    /// Draw a frame. `change` can write to registers before each line.
    fn draw(ppu: &mut Ppu, mut change: impl FnMut(&mut Ppu, usize)) -> Frame {
        for v in 1..=ppu.visible_lines() {
            change(ppu, v);
            ppu.render_line(v);
        }
        ppu.picture()
    }

    fn still(ppu: &mut Ppu) -> Frame {
        draw(ppu, |_, _| {})
    }

    fn at(frame: &Frame, x: usize, y: usize) -> u32 {
        frame.pixels[y * frame.width as usize + x]
    }

    #[test]
    fn test_forced_blank_and_brightness_per_line() {
        let mut ppu = ppu();
        color(&mut ppu, 0, 0x7C00);
        let frame = draw(&mut ppu, |ppu, v| {
            ppu.write_register(0x2100, [0x0F, 0x80, 0x00][v % 3]);
        });
        assert_eq!((frame.width, frame.height), (256, 224));
        assert_eq!([0, 1, 2].map(|y| at(&frame, 0, y)), [BLACK, BLACK, BLUE]);
    }

    #[test]
    fn test_tile_map_scrolling_and_flipping() {
        let mut ppu = ppu();
        // A tile with one dot, in its upper left corner
        word(&mut ppu, 0x2060, 0x0080);
        for (i, entry) in [3, 3 | 0x4000, 3 | 0x8000, 1].into_iter().enumerate() {
            word(&mut ppu, i * 2, entry);
        }
        let frame = still(&mut ppu);
        let dots: Vec<_> = (0..24 * 8)
            .map(|i| (i % 24, i / 24))
            .filter(|&(x, y)| at(&frame, x, y) == RED)
            .collect();
        assert_eq!(dots, [(0, 0), (15, 0), (16, 7)]);

        write_twice(&mut ppu, 0x210D, 25);
        let frame = still(&mut ppu);
        assert_eq!([0, 6, 7].map(|x| at(&frame, x, 0)), [RED, RED, BLACK]);
    }

    #[test]
    fn test_maps_of_64_tiles_and_large_tiles() {
        for (size, x, y, address) in [
            (1, 256, 0, 0x800),
            (2, 0, 256, 0x800),
            (3, 256, 0, 0x800),
            (3, 0, 256, 0x1000),
            (3, 256, 256, 0x1800),
        ] {
            let mut ppu = ppu();
            ppu.write_register(0x2107, size);
            word(&mut ppu, address, 1);
            write_twice(&mut ppu, 0x210D, x);
            write_twice(&mut ppu, 0x210E, (y + 0x3FF) & 0x3FF);
            assert_eq!(at(&still(&mut ppu), 0, 0), RED, "size {size} {x} {y}");
        }

        // 16x16: the tile, the next one, and those 16 further on
        let mut ppu = ppu();
        ppu.write_register(0x2105, 0x11);
        word(&mut ppu, 0, 1);
        let frame = still(&mut ppu);
        assert_eq!([0, 8, 16].map(|x| at(&frame, x, 0)), [RED, GREEN, BLACK]);
        assert_eq!(at(&frame, 0, 8), BLACK);
    }

    #[test]
    fn test_order_of_layers() {
        // The third background is above everything only when BGMODE says so
        for (bgmode, expected) in [(0x01, RED), (0x09, GREEN)] {
            let mut ppu = ppu();
            ppu.write_register(0x2105, bgmode);
            ppu.write_register(0x2109, 0x04);
            ppu.write_register(0x210C, 0x03);
            write_twice(&mut ppu, 0x2112, 0x3FF);
            ppu.write_register(0x212C, 0x05);
            word(&mut ppu, 0, 1 | 0x2000);
            word(&mut ppu, 0x800, 1 | 0x2000);
            word(&mut ppu, 0x6010, 0xFF00);
            assert_eq!(at(&still(&mut ppu), 0, 0), expected);
        }
    }

    #[test]
    fn test_mode_7_matrix_and_mode_change_between_lines() {
        let mut ppu = Ppu::new();
        // Each column of tiles has its own color
        for tile in 0..128 {
            for row in 0..128 {
                ppu.vram[(row * 128 + tile) * 2] = tile as u8;
            }
            for dot in 0..64 {
                ppu.vram[(tile * 64 + dot) * 2 + 1] = tile as u8;
            }
            color(&mut ppu, tile, tile as u16);
        }
        color(&mut ppu, 0, 0x7C00);
        ppu.write_register(0x2100, 0x0F);
        ppu.write_register(0x212C, 0x01);
        ppu.write_register(0x2105, 0x07);
        write_twice(&mut ppu, 0x211E, 0x100);
        let frame = draw(&mut ppu, |ppu, v| {
            // Twice as wide on each line; the last lines are in mode 0, where
            // the same memory shows nothing
            write_twice(ppu, 0x211B, 0x100 << (v - 1).min(3));
            ppu.write_register(0x2105, if v < 200 { 7 } else { 0 });
            ppu.write_register(0x212C, u8::from(v < 200));
        });
        let level = |x, y| (at(&frame, x, y) >> 16 & 0xFF) >> 3;
        assert_eq!([0, 1, 2, 3].map(|y| level(24, y)), [3, 6, 12, 24]);
        assert_eq!(at(&frame, 24, 198), at(&frame, 24, 3));
        assert_eq!(at(&frame, 24, 199), BLUE);
    }

    #[test]
    fn test_mode_7_outside_the_map() {
        for (m7sel, expected) in [(0x00, GREEN), (0x80, BLACK), (0xC0, RED)] {
            let mut ppu = Ppu::new();
            ppu.write_register(0x2105, 0x07);
            ppu.write_register(0x2100, 0x0F);
            ppu.write_register(0x212C, 0x01);
            ppu.write_register(0x211A, m7sel);
            color(&mut ppu, 1, 0x001F);
            color(&mut ppu, 2, 0x03E0);
            for i in 0..128 * 128 {
                ppu.vram[i * 2] = 1;
            }
            for dot in 0..64 {
                ppu.vram[dot * 2 + 1] = 1;
                ppu.vram[(64 + dot) * 2 + 1] = 2;
            }
            // One line to the left of the map
            write_twice(&mut ppu, 0x210D, 0x1FFF);
            let frame = still(&mut ppu);
            assert_eq!(at(&frame, 0, 0), expected);
            assert_eq!(at(&frame, 1, 0), GREEN);
        }
    }

    #[test]
    fn test_high_resolution_has_512_dots() {
        let mut ppu = ppu();
        ppu.write_register(0x2105, 0x05);
        ppu.write_register(0x212D, 0x01);
        // Every other dot, twice as close as in the other modes
        word(&mut ppu, 0x2020, 0x00AA);
        word(&mut ppu, 0, 1);
        let frame = still(&mut ppu);
        assert_eq!((frame.width, frame.height), (512, 224));
        assert_eq!(
            [0, 1, 2, 3].map(|x| at(&frame, x, 0)),
            [RED, BLACK, RED, BLACK]
        );

        // Pseudo high resolution: the sub screen has the left halves
        let mut ppu = self::ppu();
        ppu.write_register(0x2133, 0x08);
        word(&mut ppu, 0, 1);
        let frame = still(&mut ppu);
        assert_eq!(frame.width, 512);
        assert_eq!([0, 1].map(|x| at(&frame, x, 0)), [BLACK, RED]);
    }

    #[test]
    fn test_interlace_keeps_both_fields() {
        let mut ppu = ppu();
        ppu.write_register(0x2133, 0x01);
        for backdrop in [0x001F, 0x03E0] {
            color(&mut ppu, 0, backdrop);
            still(&mut ppu);
            ppu.interlace_field = !ppu.interlace_field;
        }
        let frame = ppu.picture();
        assert_eq!((frame.width, frame.height), (256, 448));
        assert_eq!([0, 1, 2].map(|y| at(&frame, 0, y)), [RED, GREEN, RED]);
    }

    #[test]
    fn test_offset_per_tile() {
        let mut ppu = ppu();
        ppu.write_register(0x2105, 0x02);
        ppu.write_register(0x2109, 0x04);
        // Nothing but column 10 of the background has dots
        word(&mut ppu, 20, 1);
        // The third column of the picture is moved there, by whole tiles. The
        // entry of the fourth is meant for the other background.
        word(&mut ppu, 0x802, 0x2000 | (64 + 7));
        word(&mut ppu, 0x804, 0x4000 | 56);
        let frame = still(&mut ppu);
        let lit = [0, 8, 15, 16, 23, 24, 80].map(|x| at(&frame, x, 0) == RED);
        assert_eq!(lit, [false, false, false, true, true, false, true]);
    }

    #[test]
    fn test_mosaic() {
        let mut ppu = ppu();
        word(&mut ppu, 2, 1);
        word(&mut ppu, 66, 2);
        ppu.write_register(0x2106, 0x51);
        let frame = still(&mut ppu);
        // Blocks of 6: 6-11 are as 6, 12-17 as 12
        let row = [8, 11, 12, 17, 18].map(|x| at(&frame, x, 0));
        assert_eq!(row, [BLACK, BLACK, RED, RED, BLACK]);
        assert_eq!([11, 12].map(|y| at(&frame, 12, y)), [RED, GREEN]);
    }

    #[test]
    fn test_windows() {
        let mut ppu = ppu();
        for x in 0..32 {
            word(&mut ppu, x * 2, 1);
        }
        for (register, value) in [(0x2126, 30), (0x2127, 80), (0x2128, 60), (0x2129, 120)] {
            ppu.write_register(register, value);
        }
        let seen = |ppu: &mut Ppu, w12sel, wbglog, tmw| {
            ppu.write_register(0x2123, w12sel);
            ppu.write_register(0x212A, wbglog);
            ppu.write_register(0x212E, tmw);
            let frame = still(ppu);
            [29, 30, 70, 80, 81, 120, 121].map(|x| u8::from(at(&frame, x, 0) == RED))
        };
        // Not used, one window, inverted, and one with a logic that needs two
        assert_eq!(seen(&mut ppu, 0x02, 0, 0), [1, 1, 1, 1, 1, 1, 1]);
        assert_eq!(seen(&mut ppu, 0x02, 0, 1), [1, 0, 0, 0, 1, 1, 1]);
        assert_eq!(seen(&mut ppu, 0x03, 0, 1), [0, 1, 1, 1, 0, 0, 0]);
        assert_eq!(seen(&mut ppu, 0x02, 1, 1), [1, 0, 0, 0, 1, 1, 1]);
        // Both: or, and, exclusive or, and its opposite
        assert_eq!(seen(&mut ppu, 0x0A, 0, 1), [1, 0, 0, 0, 0, 0, 1]);
        assert_eq!(seen(&mut ppu, 0x0A, 1, 1), [1, 1, 0, 0, 1, 1, 1]);
        assert_eq!(seen(&mut ppu, 0x0A, 2, 1), [1, 0, 1, 1, 0, 0, 1]);
        assert_eq!(seen(&mut ppu, 0x0A, 3, 1), [0, 1, 0, 0, 1, 1, 0]);
    }

    #[test]
    fn test_color_math() {
        assert_eq!(color_math(0x001F, 0x03E1, false, false), 0x03FF);
        // The sum is not cut off before it is halved
        assert_eq!(color_math(0x001F, 0x001F, false, true), 0x001F);
        assert_eq!(color_math(0x0005, 0x001F, true, false), 0);
        assert_eq!(direct_color(0b11_101_010, 0b101), 0b11100_10100_01010);

        let mut ppu = ppu();
        ppu.write_register(0x2131, 0x61);
        ppu.write_register(0x2132, 0x80 | 31);
        word(&mut ppu, 0, 1);
        let level = |half| if half { 0x7B } else { 0xFF };
        // Fixed color: halved. The sub screen when it is empty: not halved.
        for (cgwsel, half) in [(0x00, true), (0x02, false)] {
            ppu.write_register(0x2130, cgwsel);
            let expected = 0xFF00_0000 | level(half) << 16 | level(half);
            assert_eq!(at(&still(&mut ppu), 0, 0), expected);
        }
        // Black inside of the window, and then not halved either
        ppu.write_register(0x2125, 0x20);
        ppu.write_register(0x2127, 3);
        ppu.write_register(0x2130, 0x80);
        let frame = still(&mut ppu);
        assert_eq!([3, 4].map(|x| at(&frame, x, 0)), [BLUE, 0xFF7B_007B]);
    }

    /// Sprites that show tile 1 of $2000
    fn sprites(ppu: &mut Ppu, sprites: &[(u8, u8, u8)]) {
        ppu.write_register(0x212C, 0x10);
        for sprite in ppu.oam[..512].chunks_mut(4) {
            sprite[1] = 240;
        }
        for line in 0..8 {
            word(ppu, 0x20 + line * 2, 0x00FF);
        }
        for (i, &(x, y, attributes)) in sprites.iter().enumerate() {
            ppu.oam[i * 4..i * 4 + 4].copy_from_slice(&[x, y, 1, attributes]);
        }
        color(ppu, 129, 0x001F);
        color(ppu, 193, 0x03E0);
    }

    #[test]
    fn test_sprites_position_order_and_color_math() {
        let mut ppu = ppu();
        // The first sprite wins, whatever the priorities say
        sprites(&mut ppu, &[(10, 20, 0x00), (14, 20, 0x38)]);
        ppu.write_register(0x2131, 0x10);
        ppu.write_register(0x2132, 0x80 | 31);
        let frame = still(&mut ppu);
        // Only the last four palettes take part in color math
        let row = [9, 10, 17, 18, 21, 22].map(|x| at(&frame, x, 20));
        assert_eq!(row, [BLACK, RED, RED, 0xFF00_FFFF, 0xFF00_FFFF, BLACK]);
        assert_eq!([19, 27, 28].map(|y| at(&frame, 10, y)), [BLACK, RED, BLACK]);
    }

    #[test]
    fn test_sprite_limits_per_line() {
        let mut ppu = ppu();
        let line: Vec<_> = (0..33).map(|i| (i * 7, 20, 0)).collect();
        sprites(&mut ppu, &line);
        let frame = still(&mut ppu);
        // The last one is not seen
        assert_eq!(
            [31 * 7 + 7, 32 * 7 + 7].map(|x| at(&frame, x, 20)),
            [RED, BLACK]
        );
        assert_eq!(ppu.read_register(0x213E) & 0xC0, 0x40);

        // 9 sprites of 4 tiles are 36: the first sprite loses its last two
        let mut ppu = self::ppu();
        let line: Vec<_> = (0..9).map(|i| (i * 28, 20, 0)).collect();
        sprites(&mut ppu, &line);
        for line in 0..8 {
            word(&mut ppu, 0x80 + line * 2, 0x00FF);
        }
        ppu.write_register(0x2101, 0x60);
        ppu.oam[512..515].fill(0xAA);
        let frame = still(&mut ppu);
        assert_eq!(ppu.read_register(0x213E) & 0xC0, 0x80);
        assert_eq!([0, 24, 52].map(|x| at(&frame, x, 20)), [RED, BLACK, RED]);
    }
}
