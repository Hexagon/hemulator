//! 2D engine of the Voodoo3, section 7: rectangles, copies inside the memory and from
//! the CPU, stretching, lines and polygons, with patterns, color keys and the ternary
//! raster operations of Windows
//!
//! TODO: waiting for the retrace before a command (commandExtra bit 2).

use super::super::render::Shared;
use super::super::texture::{reorder, tiled};
use super::display::yuv_to_rgb;

// Registers: addresses divided by 4
pub(super) const CLIP0_MIN: usize = 0x02;
const DST_BASE: usize = 0x04;
const DST_FORMAT: usize = 0x05;
const SRC_KEY_MIN: usize = 0x06;
const DST_KEY_MIN: usize = 0x08;
const ERROR0: usize = 0x0A;
const ERROR1: usize = 0x0B;
const ROP: usize = 0x0C;
const SRC_BASE: usize = 0x0D;
const COMMAND_EXTRA: usize = 0x0E;
const LINE_STIPPLE: usize = 0x0F;
const LINE_STYLE: usize = 0x10;
const PATTERN_ALIAS: usize = 0x11;
const CLIP1_MIN: usize = 0x13;
const SRC_FORMAT: usize = 0x15;
const SRC_SIZE: usize = 0x16;
const SRC_XY: usize = 0x17;
const COLOR_BACK: usize = 0x18;
const COLOR_FORE: usize = 0x19;
const DST_SIZE: usize = 0x1A;
const DST_XY: usize = 0x1B;
const COMMAND: usize = 0x1C;
const LAUNCH: usize = 0x20;
const PATTERN: usize = 0x40;
pub(super) const REGISTERS: usize = 0x80;

// Bits of the command
const START: u32 = 1 << 8;
const REVERSIBLE: u32 = 1 << 9;
const ADVANCE_X: u32 = 1 << 10;
const ADVANCE_Y: u32 = 1 << 11;
const STIPPLED: u32 = 1 << 12;
const MONO_PATTERN: u32 = 1 << 13;
const RIGHT_TO_LEFT: u32 = 1 << 14;
const BOTTOM_TO_TOP: u32 = 1 << 15;
const TRANSPARENT: u32 = 1 << 16;
const SECOND_CLIP: u32 = 1 << 23;

// commandExtra
const SOURCE_KEY: u32 = 1;
const TARGET_KEY: u32 = 1 << 1;
const PATTERN_ROW_0: u32 = 1 << 3;

const COPY: u8 = 0xCC;

/// Two values of 13 bits with sign, X below
fn position(value: u32) -> (i32, i32) {
    let signed = |value: u32| (value << 19) as i32 >> 19;
    (signed(value), signed(value >> 16))
}

fn packed((x, y): (i32, i32)) -> u32 {
    x as u32 & 0x1FFF | (y as u32 & 0x1FFF) << 16
}

fn size(value: u32) -> (i32, i32) {
    ((value & 0x1FFF) as i32, (value >> 16 & 0x1FFF) as i32)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Format {
    Mono,
    Index,
    /// 1-5-5-5
    Rgb15,
    Rgb16,
    Rgb24,
    Rgb32,
    Yuyv,
    Uyvy,
}

impl Format {
    fn new(bits: u32) -> Self {
        match bits & 15 {
            0 => Self::Mono,
            1 => Self::Index,
            2 => Self::Rgb15,
            4 => Self::Rgb24,
            5 => Self::Rgb32,
            8 => Self::Yuyv,
            9 => Self::Uyvy,
            _ => Self::Rgb16,
        }
    }

    fn bits(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Index => 8,
            Self::Rgb24 => 24,
            Self::Rgb32 => 32,
            _ => 16,
        }
    }

    /// Red, green and blue of a pixel, at full size
    fn channels(self, color: u32) -> [u32; 3] {
        let five = |shift: u32| {
            let v = color >> shift & 31;
            v << 3 | v >> 2
        };
        match self {
            Self::Rgb15 => [five(10), five(5), five(0)],
            Self::Rgb16 => {
                let green = color >> 5 & 63;
                [five(11), green << 2 | green >> 4, five(0)]
            }
            _ => [color >> 16 & 0xFF, color >> 8 & 0xFF, color & 0xFF],
        }
    }

    fn color(self, [r, g, b]: [u32; 3]) -> u32 {
        match self {
            Self::Rgb15 => (r >> 3) << 10 | (g >> 3) << 5 | b >> 3,
            Self::Rgb16 => (r >> 3) << 11 | (g >> 2) << 5 | b >> 3,
            _ => r << 16 | g << 8 | b,
        }
    }

    /// Whether a color lies in the range of a color key
    fn in_range(self, color: u32, low: u32, high: u32) -> bool {
        if self == Self::Index {
            return (low & 0xFF..=high & 0xFF).contains(&(color & 0xFF));
        }
        let [color, low, high] = [color, low, high].map(|color| self.channels(color));
        (0..3).all(|i| (low[i]..=high[i]).contains(&color[i]))
    }
}

/// An area of the memory that pixels are in
#[derive(Clone, Copy)]
struct Area {
    base: usize,
    stride: usize,
    tiled: bool,
    format: Format,
}

impl Area {
    fn new(base: u32, stride: usize, format: Format) -> Self {
        let tiled = base >> 31 != 0;
        Self {
            base: (base & 0xFF_FFFF) as usize,
            stride: stride & if tiled { 0x7F } else { 0x3FFF },
            tiled,
            format,
        }
    }

    /// Address of byte `x` of a line
    #[inline]
    fn at(&self, x: usize, y: i32) -> usize {
        if self.tiled {
            self.base + tiled(x, y as usize & 0x1FFF, self.stride)
        } else {
            (self.base + x).wrapping_add_signed(y as isize * self.stride as isize)
        }
    }
}

#[inline]
fn load(memory: &Shared, address: usize, format: Format) -> u32 {
    let byte = |i: usize| u32::from(memory.byte(address + i));
    match format {
        Format::Mono | Format::Index => byte(0),
        Format::Rgb24 => byte(0) | byte(1) << 8 | byte(2) << 16,
        Format::Rgb32 if address.is_multiple_of(2) => memory.dword(address),
        Format::Rgb32 => byte(0) | byte(1) << 8 | byte(2) << 16 | byte(3) << 24,
        _ if address.is_multiple_of(2) => u32::from(memory.load(address / 2)),
        _ => byte(0) | byte(1) << 8,
    }
}

#[inline]
fn store(memory: &Shared, address: usize, format: Format, color: u32) {
    match format {
        Format::Rgb32 if address.is_multiple_of(2) => memory.set_dword(address, color),
        Format::Rgb15 | Format::Rgb16 if address.is_multiple_of(2) => {
            memory.store(address / 2, color as u16);
        }
        _ => {
            for (i, byte) in color.to_le_bytes().into_iter().enumerate() {
                if i < format.bits() / 8 {
                    memory.set_byte(address + i, byte);
                }
            }
        }
    }
}

fn raster(operation: u8, pattern: u32, source: u32, target: u32) -> u32 {
    let mut out = 0;
    for index in (0..8).filter(|index| operation >> index & 1 != 0) {
        let part = |value: u32, bit: u32| if index & bit != 0 { value } else { !value };
        out |= part(pattern, 4) & part(source, 2) & part(target, 1);
    }
    out
}

/// A pixel of the source, in the format of the target
#[derive(Clone, Copy)]
struct Texel {
    color: u32,
    /// Matches the color key
    key: bool,
    /// Leaves the target as it is
    hidden: bool,
}

impl Texel {
    fn plain(color: u32) -> Self {
        Self {
            color,
            key: false,
            hidden: false,
        }
    }
}

/// The registers of a command in the form that it needs
struct Target {
    area: Area,
    /// Left, top, right, bottom
    clip: [i32; 4],
    operations: [u8; 4],
    /// Of the target, if it is on
    key: Option<[u32; 2]>,
    /// Without pattern, target and color keys
    plain: bool,
    command: u32,
    single_row: bool,
    pattern: [u32; 64],
    colors: [u32; 2],
}

impl Target {
    fn new(registers: &[u32; REGISTERS]) -> Self {
        let command = registers[COMMAND];
        let first = match command & SECOND_CLIP {
            0 => CLIP0_MIN,
            _ => CLIP1_MIN,
        };
        let pair = |v: u32| ((v & 0xFFF) as i32, (v >> 16 & 0xFFF) as i32);
        let ((left, top), (right, bottom)) = (pair(registers[first]), pair(registers[first + 1]));
        let format = registers[DST_FORMAT];
        let [second, third, fourth, _] = registers[ROP].to_le_bytes();
        let extra = registers[COMMAND_EXTRA];
        let operation = (command >> 24) as u8;
        Self {
            area: Area::new(
                registers[DST_BASE],
                format as usize,
                Format::new(format >> 16 & 7),
            ),
            clip: [left, top, right, bottom],
            operations: [operation, second, third, fourth],
            key: (extra & TARGET_KEY != 0)
                .then(|| [registers[DST_KEY_MIN], registers[DST_KEY_MIN + 1]]),
            plain: operation == COPY
                && extra & (SOURCE_KEY | TARGET_KEY) == 0
                && command & (MONO_PATTERN | TRANSPARENT) != MONO_PATTERN | TRANSPARENT,
            command,
            single_row: extra & PATTERN_ROW_0 != 0,
            pattern: std::array::from_fn(|i| registers[PATTERN + i]),
            colors: [registers[COLOR_BACK], registers[COLOR_FORE]],
        }
    }

    /// Color of the pattern, or nothing where it is transparent
    fn pattern(&self, x: i32, y: i32) -> Option<u32> {
        let px = (x + (self.command >> 17 & 7) as i32) as usize & 7;
        let py = match self.single_row {
            true => 0,
            false => (y + (self.command >> 20 & 7) as i32) as usize & 7,
        };
        let byte = |i: usize| self.pattern[(i / 4) & 63] >> (i % 4 * 8) & 0xFF;
        if self.command & MONO_PATTERN != 0 {
            let set = byte(py) >> (7 - px) & 1;
            return (set != 0 || self.command & TRANSPARENT == 0)
                .then(|| self.colors[set as usize]);
        }
        let bytes = self.area.format.bits() / 8;
        let first = (py * 8 + px) * bytes;
        Some((0..bytes).fold(0, |color, i| color | byte(first + i) << (i * 8)))
    }

    fn put(&self, memory: &Shared, x: i32, y: i32, texel: Texel) {
        let [left, top, right, bottom] = self.clip;
        if texel.hidden || !(left..right).contains(&x) || !(top..bottom).contains(&y) {
            return;
        }
        let format = self.area.format;
        let address = self.area.at(x as usize * format.bits() / 8, y);
        if self.plain {
            return store(memory, address, format, texel.color);
        }
        let target = load(memory, address, format);
        let hit = (self.key).is_some_and(|[low, high]| format.in_range(target, low, high));
        let operation = self.operations[usize::from(texel.key) * 2 + usize::from(hit)];
        let Some(pattern) = self.pattern(x, y) else {
            return;
        };
        let color = raster(operation, pattern, texel.color, target);
        store(memory, address, format, color);
    }
}

/// Place of the next data in a copy from the CPU
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Host {
    /// Lines that are done
    row: i32,
    /// What has come of the line, from the double word that it starts in
    data: Vec<u8>,
    /// Address of the line, if the data came from a memory
    address: usize,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Blitter {
    #[serde(with = "crate::serde_state::big_array")]
    registers: [u32; REGISTERS],
    host: Host,
    /// Upper ends of the edges of a polygon on the left and the right. The lower ones
    /// are srcXY and dstXY.
    edges: [(i32, i32); 2],
}

impl Default for Blitter {
    fn default() -> Self {
        Self {
            registers: [0; REGISTERS],
            host: Host::default(),
            edges: [(0, 0); 2],
        }
    }
}

impl Blitter {
    pub fn read(&self, register: usize) -> u32 {
        self.registers[register]
    }

    pub fn write(&mut self, memory: &Shared, register: usize, value: u32) {
        if (LAUNCH..PATTERN).contains(&register) {
            return self.launch(memory, value);
        }
        self.registers[register] = value;
        self.host = Host::default();
        match register {
            PATTERN_ALIAS | 0x12 => self.registers[PATTERN + register - PATTERN_ALIAS] = value,
            SRC_XY => self.edges[0] = position(value),
            DST_XY => self.edges[1] = position(value),
            COMMAND if value & START != 0 => self.start(memory),
            _ => {}
        }
    }

    /// The bit that starts a command without a write to the launch area
    fn start(&mut self, memory: &Shared) {
        match self.registers[COMMAND] & 15 {
            1 | 2 => self.launch(memory, self.registers[SRC_XY]),
            5..=7 => self.launch(memory, self.registers[DST_XY]),
            8 => {
                self.registers[DST_XY] = self.registers[SRC_XY];
                self.edges = [position(self.registers[SRC_XY]); 2];
            }
            _ => {}
        }
    }

    fn launch(&mut self, memory: &Shared, value: u32) {
        match self.registers[COMMAND] & 15 {
            1 | 2 => {
                self.registers[SRC_XY] = value;
                self.copy(memory);
                self.advance();
            }
            3 | 4 => self.host_data(memory, value),
            5 => {
                self.registers[DST_XY] = value;
                self.fill(memory);
                self.advance();
            }
            mode @ (6 | 7) => {
                self.registers[DST_XY] = value;
                self.line(memory, mode == 6);
                self.registers[SRC_XY] = value;
            }
            8 => self.corner(memory, value),
            _ => {}
        }
    }

    /// Move on after a rectangle
    fn advance(&mut self) {
        let command = self.registers[COMMAND];
        let (width, height) = size(self.registers[DST_SIZE]);
        let (mut x, mut y) = position(self.registers[DST_XY]);
        if command & ADVANCE_X != 0 {
            x += width;
        }
        if command & ADVANCE_Y != 0 {
            y += height;
        }
        self.registers[DST_XY] = packed((x, y));
    }

    fn fill(&self, memory: &Shared) {
        let target = Target::new(&self.registers);
        let (x, y) = position(self.registers[DST_XY]);
        let (width, height) = size(self.registers[DST_SIZE]);
        let [left, top, right, bottom] = target.clip;
        let texel = Texel::plain(self.registers[COLOR_FORE]);
        for y in y.max(top)..(y + height).min(bottom) {
            for x in x.max(left)..(x + width).min(right) {
                target.put(memory, x, y, texel);
            }
        }
    }

    fn source_format(&self) -> Format {
        Format::new(self.registers[SRC_FORMAT] >> 16)
    }

    /// Bytes from a line of the source to the next, for lines of `width` pixels
    fn source_stride(&self, width: i32) -> usize {
        let register = self.registers[SRC_FORMAT];
        let bits = width as usize * self.source_format().bits();
        match register >> 22 & 3 {
            0 => (register & 0x3FFF) as usize,
            1 => bits.div_ceil(8),
            2 => bits.div_ceil(16) * 2,
            _ => bits.div_ceil(32) * 4,
        }
    }

    /// Pixel `x` of a line whose bytes `byte` gives
    fn texel(&self, to: Format, x: usize, byte: impl Fn(usize) -> u8) -> Texel {
        let from = self.source_format();
        let bytes = from.bits() / 8;
        let raw = match from {
            Format::Mono => {
                let set = byte(x / 8) >> (7 - x % 8) & 1 != 0;
                return Texel {
                    color: self.registers[if set { COLOR_FORE } else { COLOR_BACK }],
                    key: false,
                    hidden: !set && self.registers[COMMAND] & TRANSPARENT != 0,
                };
            }
            Format::Yuyv | Format::Uyvy => {
                // Two pixels share the colors.
                let first = x / 2 * 4;
                let (luma, chroma) = match from {
                    Format::Yuyv => (0, 1),
                    _ => (1, 0),
                };
                yuv_to_rgb([
                    byte(first + x % 2 * 2 + luma),
                    byte(first + chroma),
                    byte(first + chroma + 2),
                ])
            }
            _ => (0..bytes).fold(0, |v, i| v | u32::from(byte(x * bytes + i)) << (i * 8)),
        };
        let is_yuv = matches!(from, Format::Yuyv | Format::Uyvy);
        let key = !is_yuv
            && self.registers[COMMAND_EXTRA] & SOURCE_KEY != 0
            && from.in_range(
                raw,
                self.registers[SRC_KEY_MIN],
                self.registers[SRC_KEY_MIN + 1],
            );
        let color = if from == to {
            raw
        } else if is_yuv {
            to.color(Format::Rgb32.channels(raw))
        } else {
            to.color(from.channels(raw))
        };
        Texel {
            color,
            key,
            hidden: false,
        }
    }

    /// Copies inside the memory, with or without stretching
    fn copy(&self, memory: &Shared) {
        let target = Target::new(&self.registers);
        let command = self.registers[COMMAND];
        let stretched = command & 15 == 2;
        let (width, height) = size(self.registers[DST_SIZE]);
        let (columns, rows) = match stretched {
            true => size(self.registers[SRC_SIZE]),
            false => (width, height),
        };
        let format = self.source_format();
        let source = Area::new(
            self.registers[SRC_BASE],
            self.source_stride(columns),
            format,
        );
        let (mut sx, sy) = position(self.registers[SRC_XY]);
        let (mut dx, mut dy) = position(self.registers[DST_XY]);
        // The specification says that there is no direction when it stretches, but 3dfx's
        // driver gives the lowest lines and this bit.
        let upwards = command & BOTTOM_TO_TOP != 0;
        if !stretched && command & RIGHT_TO_LEFT != 0 {
            // The corner is on the right. A line is read whole before it is written, so
            // that the order in it does not matter.
            sx -= width - 1;
            dx -= width - 1;
        }
        let across: Vec<i32> = if stretched {
            stretch(columns, width, self.registers[ERROR1]).collect()
        } else {
            (0..width).collect()
        };
        let down: Vec<i32> = if stretched {
            stretch(rows, height, self.registers[ERROR0]).collect()
        } else {
            (0..height).collect()
        };
        let [left, top, right, bottom] = target.clip;
        let visible = (left - dx).clamp(0, width)..(right - dx).clamp(0, width);
        if visible.is_empty() {
            return;
        }
        let same = target.plain && format == target.area.format;
        let bytes = format.bits() / 8;
        let mut line = Vec::with_capacity(visible.len());
        for (row, from) in down.into_iter().enumerate() {
            if row != 0 {
                dy += if upwards { -1 } else { 1 };
            }
            if !(top..bottom).contains(&dy) {
                continue;
            }
            let from = sy + if upwards { -from } else { from };
            line.clear();
            for column in visible.clone() {
                let x = (sx + across[column as usize]).max(0) as usize;
                line.push(if same {
                    Texel::plain(load(memory, source.at(x * bytes, from), format))
                } else {
                    self.texel(target.area.format, x, |i| memory.byte(source.at(i, from)))
                });
            }
            for (x, texel) in (dx + visible.start..).zip(&line) {
                target.put(memory, x, dy, *texel);
            }
        }
    }

    /// Data for a copy from the CPU
    fn host_data(&mut self, memory: &Shared, value: u32) {
        let (width, height) = size(self.registers[DST_SIZE]);
        let stretched = self.registers[COMMAND] & 15 == 4;
        let columns = match stretched {
            true => size(self.registers[SRC_SIZE]).0,
            false => width,
        };
        // What comes after the last line is lost.
        if self.host.row >= height || columns == 0 {
            return;
        }
        let format = self.registers[SRC_FORMAT];
        let value = reorder(value, format & 1 << 20 != 0, format & 1 << 21 != 0);
        self.host.data.extend(value.to_le_bytes());
        let mono = self.source_format() == Format::Mono;
        let start = self.registers[SRC_XY] as usize;
        let (first_byte, first_bit) = match mono {
            true => (start >> 3 & 3, start & 7),
            false => (start & 3, 0),
        };
        let bits = first_bit + columns as usize * self.source_format().bits();
        let length = bits.div_ceil(8);
        let stride = self.source_stride(columns);
        if self.host.data.len() < (first_byte + self.host.address) % 4 + length {
            return;
        }
        let across: Vec<i32> = match stretched {
            true => stretch(columns, width, self.registers[ERROR1]).collect(),
            false => (0..width).collect(),
        };
        let target = Target::new(&self.registers);
        loop {
            let begin = (first_byte + self.host.address) % 4;
            if self.host.data.len() < begin + length || self.host.row >= height {
                break;
            }
            let (x, y) = position(self.registers[DST_XY]);
            let y = match self.registers[COMMAND] & BOTTOM_TO_TOP {
                0 => y + self.host.row,
                _ => y - self.host.row,
            };
            let data = &self.host.data;
            for (x, from) in (x..).zip(&across) {
                let from = *from as usize + first_bit;
                let byte = |i: usize| data.get(begin + i).copied().unwrap_or(0);
                target.put(memory, x, y, self.texel(target.area.format, from, byte));
            }
            // Packed lines follow each other, and the next one may start in the double word
            // that this one ends in. With a stride, each line has double words of its own:
            // 3dfx's driver then sends one again for the other line in it.
            let is_packed = self.registers[SRC_FORMAT] >> 22 & 3 != 0;
            let address = first_byte + self.host.address;
            let (last, next) = ((address + length - 1) / 4, (address + stride) / 4);
            let kept = if is_packed && next == last {
                self.host.data.len() - 4..self.host.data.len()
            } else {
                0..0
            };
            self.host.data = self.host.data[kept].to_vec();
            self.host.address += stride;
            self.host.row += 1;
        }
        if self.host.row >= height {
            self.advance();
            // Until a register is written
            self.host.row = i32::MAX;
        }
    }

    /// From srcXY to dstXY
    fn line(&mut self, memory: &Shared, with_end: bool) {
        let target = Target::new(&self.registers);
        let command = self.registers[COMMAND];
        let (mut x, mut y) = position(self.registers[SRC_XY]);
        let (to_x, to_y) = position(self.registers[DST_XY]);
        let (width, height) = ((to_x - x).abs(), (to_y - y).abs());
        let (step_x, step_y) = ((to_x - x).signum(), (to_y - y).signum());
        let (long, short) = (width.max(height), width.min(height));
        let steep = height > width;
        let mut error = match self.registers[ERROR0] {
            given if given >> 31 != 0 => (given << 15) as i32 >> 15,
            _ => 2 * short - long,
        };
        // A line back takes the same pixels where two are as close.
        let backwards = if steep { step_y < 0 } else { step_x < 0 };
        let limit = i32::from(command & REVERSIBLE != 0 && backwards);

        let style = self.registers[LINE_STYLE];
        let (repeat, last_bit) = (style & 0xFF, style >> 8 & 31);
        let (mut part, mut bit) = (style >> 16 & 0xFF, style >> 24 & 31);
        let pattern = self.registers[LINE_STIPPLE];
        for _ in 0..long + i32::from(with_end) {
            let set = command & STIPPLED == 0 || pattern >> bit & 1 != 0;
            if set || command & TRANSPARENT == 0 {
                let color = self.registers[if set { COLOR_FORE } else { COLOR_BACK }];
                target.put(memory, x, y, Texel::plain(color));
            }
            if command & STIPPLED != 0 {
                if part == repeat {
                    part = 0;
                    bit = if bit == last_bit { 0 } else { (bit + 1) & 31 };
                } else {
                    part = (part + 1) & 0xFF;
                }
            }
            if error >= limit {
                if steep {
                    x += step_x;
                } else {
                    y += step_y;
                }
                error -= 2 * long;
            }
            error += 2 * short;
            if steep {
                y += step_y;
            } else {
                x += step_x;
            }
        }
        self.registers[LINE_STYLE] = style & 0xFFFF | part << 16 | bit << 24;
    }

    /// The next corner of a polygon: on the side that has come less far down
    fn corner(&mut self, memory: &Shared, value: u32) {
        let ends = [SRC_XY, DST_XY].map(|register| position(self.registers[register]));
        let side = usize::from(ends[1].1 < ends[0].1);
        self.registers[[SRC_XY, DST_XY][side]] = value;
        let ends = [SRC_XY, DST_XY].map(|register| position(self.registers[register]));

        let target = Target::new(&self.registers);
        let texel = Texel::plain(self.registers[COLOR_FORE]);
        let first = self.edges[0].1.max(self.edges[1].1);
        let last = ends[0].1.min(ends[1].1);
        for y in first..last {
            let [left, right] = [0, 1].map(|side| {
                let ((x0, y0), (x1, y1)) = (self.edges[side], ends[side]);
                let height = (y1 - y0).max(1);
                x0 + (2 * (y - y0) * (x1 - x0) + height).div_euclid(2 * height)
            });
            for x in left..right {
                target.put(memory, x, y, texel);
            }
        }
        for side in 0..2 {
            if ends[side].1 == last {
                self.edges[side] = ends[side];
            }
        }
    }
}

/// Which pixel of a line of `from` each of `to` pixels takes
fn stretch(from: i32, to: i32, register: u32) -> impl Iterator<Item = i32> {
    // Its own error term takes the pixel below the middle of each one.
    let mut error = match register >> 31 {
        0 => from - 2 * to,
        _ => ((register << 15) as i32 >> 15) - 2 * to,
    };
    let mut at = 0;
    (0..to).map(move |_| {
        while error >= 0 {
            at += 1;
            error -= 2 * to;
        }
        error += 2 * from;
        at.min((from - 1).max(0))
    })
}
