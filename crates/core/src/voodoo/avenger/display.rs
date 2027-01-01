//! The picture of the Voodoo3, section 11: the desktop, an overlay and the cursor

use super::super::Chip;
use super::*;

// vidProcCfg
const EXTENDED: u32 = 1;
const X11_CURSOR: u32 = 1 << 1;
const HALF: u32 = 1 << 4;
const COLOR_KEY: u32 = 1 << 5;
const KEY_INVERTED: u32 = 1 << 6;
const DESKTOP: u32 = 1 << 7;
const OVERLAY: u32 = 1 << 8;
const DESKTOP_DIRECT: u32 = 1 << 10;
const OVERLAY_DIRECT: u32 = 1 << 11;
const DESKTOP_UPPER: u32 = 1 << 12;
const OVERLAY_UPPER: u32 = 1 << 13;
const SCALE_X: u32 = 1 << 14;
const SCALE_Y: u32 = 1 << 15;
const DESKTOP_TILED: u32 = 1 << 24;
const OVERLAY_TILED: u32 = 1 << 25;
const CURSOR: u32 = 1 << 27;

/// Largest picture that the registers can give in each direction
const LARGEST: usize = 2048;

/// Color of 24 bits of a pixel in YUV with the ranges of video (BT.601)
pub(super) fn yuv_to_rgb([y, u, v]: [u8; 3]) -> u32 {
    let y = (i32::from(y) - 16) * 298 + 128;
    let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
    let [r, g, b] = [y + 409 * v, y - 100 * u - 208 * v, y + 516 * u]
        .map(|channel| (channel >> 8).clamp(0, 255) as u32);
    r << 16 | g << 8 | b
}

/// Color of 24 bits of a pixel with 16
fn from_16(pixel: u16) -> u32 {
    let pixel = u32::from(pixel);
    let (r, g, b) = (pixel >> 11, pixel >> 5 & 0x3F, pixel & 0x1F);
    (r << 3 | r >> 2) << 16 | (g << 2 | g >> 4) << 8 | b << 3 | b >> 2
}

/// Each channel by its own value in the palette
fn through(palette: &[u32], color: u32) -> u32 {
    let channel = |shift: u32| palette[(color >> shift & 0xFF) as usize] & 0xFF << shift;
    channel(16) | channel(8) | channel(0)
}

/// Mix two colors, with the part of the second in 1/256
fn mixed(a: u32, b: u32, part: u32) -> u32 {
    let channel = |shift: u32| {
        let (a, b) = (a >> shift & 0xFF, b >> shift & 0xFF);
        (a * (256 - part) + b * part) >> 8 << shift
    };
    channel(16) | channel(8) | channel(0)
}

impl Chip {
    pub(super) fn screen(&self) -> Option<(usize, usize)> {
        let io = &self.v3.as_ref()?.io;
        let size = io[SCREEN_SIZE];
        let (width, height) = (size as usize & 0xFFF, size as usize >> 12 & 0xFFF);
        (io[VIDEO_CONFIG] & EXTENDED != 0 && width != 0 && height != 0)
            .then_some((width.min(LARGEST), height.min(LARGEST)))
    }

    pub(super) fn draw_line(&mut self, y: usize, out: &mut [u32]) {
        let config = self.parts().io[VIDEO_CONFIG];
        if config & DESKTOP != 0 {
            self.draw_desktop(y, out);
        } else {
            out.fill(0xFF00_0000);
        }
        if config & OVERLAY != 0 {
            self.draw_overlay(y, out);
        }
        if config & CURSOR != 0 {
            self.draw_cursor(y, out);
        }
    }

    /// The bytes of a line of the desktop
    fn desktop_byte(&self, y: usize) -> impl Fn(usize) -> usize {
        let io = self.v3.as_ref().map(|parts| &parts.io);
        let [config, start, strides] =
            [VIDEO_CONFIG, DESKTOP_START, STRIDES].map(|i| io.map_or(0, |io| io[i] as usize));
        let y = if config as u32 & HALF != 0 { y / 2 } else { y };
        let (start, stride) = (start & 0xFF_FFFF, strides & 0x7FFF);
        move |x| match config as u32 & DESKTOP_TILED {
            0 => start + y * stride + x,
            _ => start + tiled(x, y, stride),
        }
    }

    /// Value of a pixel of the desktop as it is in the memory
    fn desktop_pixel(&self, format: u32, x: usize, at: &impl Fn(usize) -> usize) -> u32 {
        let shared = &self.pool.shared;
        match format {
            0 => u32::from(shared.byte(at(x))),
            1 => u32::from(shared.load(at(x * 2) / 2)),
            2 => {
                let byte = |i: usize| u32::from(shared.byte(at(x * 3 + i)));
                byte(0) | byte(1) << 8 | byte(2) << 16
            }
            _ => shared.dword(at(x * 4)),
        }
    }

    fn draw_desktop(&mut self, y: usize, out: &mut [u32]) {
        if y == 0 {
            self.pool.show();
        }
        let at = self.desktop_byte(y);
        let parts = self.v3.as_ref().expect("a Voodoo3 has it");
        let config = parts.io[VIDEO_CONFIG];
        let format = config >> 18 & 7;
        let first = if config & DESKTOP_UPPER != 0 { 256 } else { 0 };
        let palette = &parts.palette[first..first + 256];
        let direct = config & DESKTOP_DIRECT != 0;
        let color = |pixel: u32| {
            let color = match format {
                0 if direct => return pixel * 0x01_0101,
                0 => return palette[pixel as usize],
                1 => from_16(pixel as u16),
                _ => pixel & 0xFF_FFFF,
            };
            match direct {
                true => color,
                false => through(palette, color),
            }
        };
        // Most pixels of a desktop have the color of the one before.
        let mut last = (0, color(0));
        for (x, out) in out.iter_mut().enumerate() {
            let pixel = self.desktop_pixel(format, x, &at);
            if pixel != last.0 {
                last = (pixel, color(pixel));
            }
            *out = 0xFF00_0000 | last.1;
        }
    }

    /// Whether the desktop lets the overlay through at a pixel
    fn is_open(&self, format: u32, pixel: u32) -> bool {
        let io = &self.v3.as_ref().expect("a Voodoo3 has it").io;
        let config = io[VIDEO_CONFIG];
        if config & COLOR_KEY == 0 {
            return true;
        }
        let fields: &[(u32, u32)] = match format {
            0 => &[(0, 0xFF)],
            1 => &[(11, 31), (5, 63), (0, 31)],
            _ => &[(16, 0xFF), (8, 0xFF), (0, 0xFF)],
        };
        let matches = fields.iter().all(|&(shift, mask)| {
            let [low, high] = [KEY_LOW, KEY_HIGH].map(|i| io[i] >> shift & mask);
            (low..=high).contains(&(pixel >> shift & mask))
        });
        matches != (config & KEY_INVERTED != 0)
    }

    fn draw_overlay(&mut self, y: usize, out: &mut [u32]) {
        let parts = self.v3.as_ref().expect("a Voodoo3 has it");
        let base = (parts.shown & 0xFF_FFFC) as usize;
        // The next picture may still be drawn in another buffer.
        self.pool.sync_buffer(base / 2);
        let io = &parts.io;
        let config = io[VIDEO_CONFIG];
        let corner = |register: usize| {
            let value = io[register] as usize;
            (value & 0xFFF, value >> 12 & 0xFFF)
        };
        let ((left, top), (right, bottom)) = (corner(OVERLAY_START), corner(OVERLAY_END));
        if !(top..=bottom).contains(&y) || left >= out.len() {
            return;
        }
        // Places in the source with 20 fraction bits
        let start = |register: usize| (io[register] as usize & 0x7_FFFF) << 1;
        let step = |register: usize, bit: u32| match config & bit {
            0 => 1 << 20,
            _ => io[register] as usize & 0xF_FFFF,
        };
        let (dx, dy) = (step(OVERLAY_DX, SCALE_X), step(OVERLAY_DY, SCALE_Y));
        let line = (y - top) * dy
            + if config & SCALE_Y != 0 {
                start(OVERLAY_Y)
            } else {
                0
            };
        let first = if config & SCALE_X != 0 {
            start(OVERLAY_X)
        } else {
            0
        };
        let stride = io[STRIDES] as usize >> 16 & 0x7FFF;
        // TODO: the format with a color for four pixels
        let format = config >> 21 & 7;
        let shared = &self.pool.shared;
        let short = |x: usize, line: usize| {
            let offset = match config & OVERLAY_TILED {
                0 => line * stride + x * 2,
                _ => tiled(x * 2, line, stride),
            };
            shared.load((base + offset) / 2)
        };
        let color = |x: usize, line: usize| match format {
            5 | 6 => {
                let pair = [x & !1, x | 1].map(|x| short(x, line).to_le_bytes());
                let (luma, chroma) = if format == 5 { (0, 1) } else { (1, 0) };
                yuv_to_rgb([pair[x & 1][luma], pair[0][chroma], pair[1][chroma]])
            }
            _ => from_16(short(x, line)),
        };
        let smooth = config >> 16 & 3 == 3;
        let last = (io[OVERLAY_X] as usize >> 20).saturating_sub(1);
        let palette_start = if config & OVERLAY_UPPER != 0 { 256 } else { 0 };
        let palette = &parts.palette[palette_start..palette_start + 256];
        let desktop = self.desktop_byte(y);
        let desktop_format = config >> 18 & 7;
        let (row, below) = (line >> 20, (line >> 12 & 0xFF) as u32);
        for x in left..(right + 1).min(out.len()) {
            if config & (DESKTOP | COLOR_KEY) == DESKTOP | COLOR_KEY {
                let pixel = self.desktop_pixel(desktop_format, x, &desktop);
                if !self.is_open(desktop_format, pixel) {
                    continue;
                }
            }
            let at = first + (x - left) * dx;
            let (column, beside) = (at >> 20, (at >> 12 & 0xFF) as u32);
            let mut value = color(column, row);
            if smooth {
                let next = if column < last { column + 1 } else { column };
                if beside != 0 {
                    value = mixed(value, color(next, row), beside);
                }
                if below != 0 {
                    let mut under = color(column, row + 1);
                    if beside != 0 {
                        under = mixed(under, color(next, row + 1), beside);
                    }
                    value = mixed(value, under, below);
                }
            }
            if config & OVERLAY_DIRECT == 0 {
                value = through(palette, value);
            }
            out[x] = 0xFF00_0000 | value;
        }
    }

    fn draw_cursor(&self, y: usize, out: &mut [u32]) {
        let io = &self.v3.as_ref().expect("a Voodoo3 has it").io;
        // The register has the lower right corner.
        let place = io[CURSOR_PLACE] as usize;
        let (right, bottom) = (place & 0x7FF, place >> 16 & 0x7FF);
        let Some(row) = (y + 63).checked_sub(bottom).filter(|row| *row < 64) else {
            return;
        };
        let start = (io[CURSOR_ADDRESS] & 0xFF_FFFF) as usize + row * 16;
        let [first, second] = [0, 8].map(|half| {
            let bytes = std::array::from_fn(|i| self.pool.shared.byte(start + half + i));
            u64::from_be_bytes(bytes)
        });
        let colors = [0, 1].map(|i| 0xFF00_0000 | io[CURSOR_COLOR + i] & 0xFF_FFFF);
        for column in 0..64 {
            let x = (right + column).checked_sub(63);
            let Some(pixel) = x.and_then(|x| out.get_mut(x)) else {
                continue;
            };
            let bit = |pattern: u64| (pattern >> (63 - column) & 1) as usize;
            let (first, second) = (bit(first), bit(second));
            if io[VIDEO_CONFIG] & X11_CURSOR != 0 {
                if first == 1 {
                    *pixel = colors[second];
                }
            } else if first == 0 {
                *pixel = colors[second];
            } else if second == 1 {
                *pixel ^= 0xFF_FFFF;
            }
        }
    }
}
