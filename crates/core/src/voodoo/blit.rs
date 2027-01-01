//! 2D blitter of the Voodoo2, sections 5.93 to 5.105

use super::registers::*;
use super::render::{dither2, dither4, dithered, truncated};
use super::texture::reorder;
use super::Chip;

// bltCommand
const SOURCE_RANGE: u32 = 1 << 10;
const TARGET_RANGE: u32 = 1 << 12;
const SOURCE_TILED: u32 = 1 << 14;
const TARGET_TILED: u32 = 1 << 15;
const CLIP: u32 = 1 << 16;
const TRANSPARENT: u32 = 1 << 17;
const START: u32 = 1 << 31;

/// Place of the next data of a blit from the CPU, from the first pixel
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Blitter {
    x: u32,
    y: u32,
}

/// An area of memory: address of the first pixel and pixels per line
#[derive(Clone, Copy)]
struct Area {
    base: usize,
    pitch: usize,
}

impl Area {
    fn new(base: u32, stride: u32, tiled: bool) -> Self {
        if tiled {
            // Pages of 4 KB, and tiles of 32 pixels
            Self {
                base: (base & 0x3FF) as usize * 2048,
                pitch: (stride & 0x3F) as usize * 32,
            }
        } else {
            Self {
                base: (base & 0x3F_FFF8) as usize / 2,
                pitch: (stride & 0xFF8) as usize / 2,
            }
        }
    }

    fn address(&self, x: i32, y: i32) -> usize {
        self.base
            .wrapping_add_signed(y as isize * self.pitch as isize + x as isize)
    }
}

/// Whether each channel of a color lies in the range
fn in_range(color: u16, range: u32) -> bool {
    let parts = |value: u16| [value >> 11, value >> 5 & 63, value & 31];
    let (low, high) = (parts(range as u16), parts((range >> 16) as u16));
    parts(color)
        .into_iter()
        .zip(low.into_iter().zip(high))
        .all(|(value, (low, high))| (low..=high).contains(&value))
}

fn raster(operation: u32, source: u16, target: u16) -> u16 {
    let (s, d) = (source, target);
    let mut out = 0;
    for (bit, value) in [(0, !s & !d), (1, !s & d), (2, s & !d), (3, s & d)] {
        if operation >> bit & 1 != 0 {
            out |= value;
        }
    }
    out
}

/// Position of 11 bits each, X below
fn position(value: u32) -> (i32, i32) {
    ((value & 0x7FF) as i32, (value >> 16 & 0x7FF) as i32)
}

impl Chip {
    pub(super) fn set_blitter(&mut self, register: usize, value: u32) {
        self.registers[register] = value;
        match register {
            BLT_DATA => self.blit_data(value),
            BLT_COMMAND | BLT_DST_XY | BLT_SIZE if value & START != 0 => self.start_blit(),
            _ => {}
        }
    }

    fn blit_target(&self) -> Area {
        Area::new(
            self.registers[BLT_DST_BASE],
            self.registers[BLT_STRIDES] >> 16,
            self.registers[BLT_COMMAND] & TARGET_TILED != 0,
        )
    }

    /// Store a pixel after clipping, the range tests and the operation
    fn blit_pixel(&self, x: i32, y: i32, source: u16) {
        let registers = &self.registers;
        let command = registers[BLT_COMMAND];
        let inside = |clip: u32, value: i32| {
            ((clip >> 16 & 0xFFF) as i32..(clip & 0xFFF) as i32).contains(&value)
        };
        if command & CLIP != 0
            && !(inside(registers[BLT_CLIP_X], x) && inside(registers[BLT_CLIP_Y], y))
        {
            return;
        }
        let address = self.blit_target().address(x, y);
        let target = self.pool.shared.load(address);
        let source_hit = command & SOURCE_RANGE != 0 && in_range(source, registers[BLT_SRC_CHROMA]);
        let target_hit = command & TARGET_RANGE != 0 && in_range(target, registers[BLT_DST_CHROMA]);
        let index = u32::from(source_hit) * 2 + u32::from(target_hit);
        let operation = registers[BLT_ROP] >> (index * 4);
        self.pool
            .shared
            .store(address, raster(operation, source, target));
    }

    fn start_blit(&mut self) {
        self.pool.sync();
        let command = self.registers[BLT_COMMAND];
        let size = self.registers[BLT_SIZE];
        let color = self.registers[BLT_COLOR] as u16;
        // 12 bits with sign, less one
        let signed = |value: u32| (value << 20) as i32 >> 20;
        let (width, height) = (signed(size), signed(size >> 16));
        let (step_x, step_y) = (
            if width < 0 { -1 } else { 1 },
            if height < 0 { -1 } else { 1 },
        );
        let (x0, y0) = position(self.registers[BLT_DST_XY]);
        let (columns, rows) = (width.abs() + 1, height.abs() + 1);
        match command & 7 {
            0 => {
                let source = Area::new(
                    self.registers[BLT_SRC_BASE],
                    self.registers[BLT_STRIDES],
                    command & SOURCE_TILED != 0,
                );
                let (sx, sy) = position(self.registers[BLT_SRC_XY]);
                for row in 0..rows {
                    for column in 0..columns {
                        let (dx, dy) = (column * step_x, row * step_y);
                        let pixel = self.pool.shared.load(source.address(sx + dx, sy + dy));
                        self.blit_pixel(x0 + dx, y0 + dy, pixel);
                    }
                }
            }
            1 => self.blitter = Blitter::default(),
            2 => {
                for row in 0..rows {
                    for column in 0..columns {
                        self.blit_pixel(x0 + column * step_x, y0 + row * step_y, color);
                    }
                }
            }
            3 => {
                // Columns of 8 bytes in pages of 4 KB. The drivers give both
                // counts less one, as for the other commands.
                let target = self.registers[BLT_DST_XY];
                let field = |value: u32| (value & 0x1FF) as usize;
                for page in 0..=field(size >> 16) {
                    let start = (field(target >> 16) + page) * 2048 + field(target) * 4;
                    for pixel in 0..(field(size) + 1) * 4 {
                        self.pool.shared.store(start + pixel, color);
                    }
                }
            }
            _ => {}
        }
    }

    /// Data for a blit from the CPU
    fn blit_data(&mut self, value: u32) {
        let command = self.registers[BLT_COMMAND];
        if command & 7 != 1 {
            return;
        }
        self.pool.sync();
        let value = reorder(value, command & 1 << 8 != 0, command & 1 << 9 != 0);
        let size = self.registers[BLT_SIZE];
        let (width, height) = ((size & 0x7FF) + 1, (size >> 16 & 0x7FF) + 1);
        let (x0, y0) = position(self.registers[BLT_DST_XY]);
        let Blitter { x, y } = self.blitter;
        if y >= height {
            return;
        }
        let colors = self.registers[BLT_COLOR];
        let bit = |chip: &Self, x: u32, y: u32, index: u32| {
            // The leftmost pixel is the highest bit of the lowest byte
            let set = value >> (index ^ 7) & 1 != 0;
            if x < width && y < height && (set || command & TRANSPARENT == 0) {
                let color = if set { colors } else { colors >> 16 };
                chip.blit_pixel(x0 + x as i32, y0 + y as i32, color as u16);
            }
        };
        let swapped = command & 1 << 6 != 0;
        let (count, lines) = match command >> 3 & 7 {
            0 => {
                for index in 0..32 {
                    bit(self, x + index, y, index);
                }
                (32, 1)
            }
            1 => {
                for index in 0..32 {
                    bit(self, x + index % 8, y + index / 8, index);
                }
                (8, 4)
            }
            2 => {
                for index in 0..2 {
                    let mut pixel = (value >> (index * 16)) as u16;
                    if swapped {
                        pixel = pixel << 11 | pixel & 0x7E0 | pixel >> 11;
                    }
                    if x + index < width {
                        self.blit_pixel(x0 + (x + index) as i32, y0 + y as i32, pixel);
                    }
                }
                (2, 1)
            }
            format => {
                let value = if command & 1 << 7 != 0 {
                    value >> 8
                } else {
                    value
                };
                let [_, r, g, b] = value.to_be_bytes().map(i32::from);
                let color = if swapped { [0, b, g, r] } else { [0, r, g, b] };
                let (x, y) = (x0 + x as i32, y0 + y as i32);
                let pixel = match format {
                    4 => dithered(color, dither2(x, y)),
                    5 => dithered(color, dither4(x, y)),
                    _ => truncated(color),
                };
                self.blit_pixel(x, y, pixel);
                (1, 1)
            }
        };
        self.blitter.x += count;
        if self.blitter.x >= width {
            self.blitter = Blitter { x: 0, y: y + lines };
        }
    }
}
