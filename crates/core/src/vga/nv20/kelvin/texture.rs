//! Textures: formats, mipmaps, filters and cube maps

use super::output::compare;
use super::{color, four, Registers};
use crate::vga::nv20::graph::Refused;
use crate::vga::nv20::memory::Memory;
use std::borrow::Cow;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    L8,
    I8,
    A8L8,
    A1R5G5B5,
    X1R5G5B5,
    A4R4G4B4,
    R5G6B5,
    A8R8G8B8,
    X8R8G8B8,
    Index8,
    Dxt1,
    Dxt3,
    Dxt5,
    /// Two steps with signs, to move the coordinates of another texture
    Dsdt8,
    /// Two numbers for dot products
    Hilo16,
    Hilo8,
    SignedHilo8,
    Z24,
    Z16,
}

/// What the numbers of a texture are for the next stages
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Nothing,
    Color,
    Steps,
    HighLow,
    SignedHighLow,
}

impl Format {
    /// The format, and whether it is a rectangle: with a pitch, and with coordinates in
    /// pixels
    fn new(v: u32) -> Option<(Self, bool)> {
        use Format::*;
        Some(match v {
            0x00 => (L8, false),
            0x01 => (I8, false),
            0x02 => (A1R5G5B5, false),
            // Not in the sources: Direct3D in Windows XP uses it.
            0x03 => (X1R5G5B5, false),
            0x04 => (A4R4G4B4, false),
            0x05 => (R5G6B5, false),
            0x06 => (A8R8G8B8, false),
            0x07 => (X8R8G8B8, false),
            0x0B => (Index8, false),
            0x0C => (Dxt1, false),
            0x0E => (Dxt3, false),
            0x0F => (Dxt5, false),
            0x10 => (A1R5G5B5, true),
            0x11 => (R5G6B5, true),
            0x12 => (A8R8G8B8, true),
            0x13 => (L8, true),
            0x17 => (Dsdt8, true),
            0x1A => (A8L8, false),
            0x1B => (I8, true),
            0x1D => (A4R4G4B4, true),
            0x1E => (X8R8G8B8, true),
            0x20 => (A8L8, true),
            0x28 => (Dsdt8, false),
            0x2A => (Z24, false),
            0x2B => (Z24, true),
            0x2C => (Z16, false),
            0x2D => (Z16, true),
            0x33 => (Hilo16, false),
            0x36 => (Hilo16, true),
            0x44 => (Hilo8, false),
            0x45 => (SignedHilo8, false),
            0x46 => (Hilo8, true),
            0x47 => (SignedHilo8, true),
            _ => return None,
        })
    }

    /// Bytes of a pixel, or of a block with 4 x 4 pixels
    fn size(self) -> usize {
        use Format::*;
        match self {
            L8 | I8 | Index8 => 1,
            A8L8 | A1R5G5B5 | X1R5G5B5 | A4R4G4B4 | R5G6B5 | Dsdt8 | Hilo8 | SignedHilo8 | Z16 => 2,
            A8R8G8B8 | X8R8G8B8 | Hilo16 | Z24 => 4,
            Dxt1 => 8,
            Dxt3 | Dxt5 => 16,
        }
    }

    fn has_blocks(self) -> bool {
        matches!(self, Self::Dxt1 | Self::Dxt3 | Self::Dxt5)
    }

    fn kind(self) -> Kind {
        match self {
            Self::Dsdt8 => Kind::Steps,
            Self::Hilo16 | Self::Hilo8 => Kind::HighLow,
            Self::SignedHilo8 => Kind::SignedHighLow,
            _ => Kind::Color,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Level {
    offset: usize,
    /// Width, height and depth
    size: [i32; 3],
}

/// What happens to a coordinate outside the texture
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wrap {
    Repeat,
    Mirror,
    /// Only the pixels at the edge
    Edge,
    Border,
    /// The edge, and the border as far as the filter reaches
    Clamp,
}

/// `f32::floor` is a call where the processor may lack an instruction for it. Numbers
/// that are too large for an `i32` have no meaning here.
#[inline(always)]
fn floor(v: f32) -> f32 {
    let whole = v as i32 as f32;
    whole - (whole > v) as u32 as f32
}

impl Wrap {
    fn new(v: u32) -> Self {
        match v & 0xF {
            2 => Self::Mirror,
            3 => Self::Edge,
            4 => Self::Border,
            5 => Self::Clamp,
            _ => Self::Repeat,
        }
    }

    /// The coordinate in pixels. It is brought near the texture, so that a large number
    /// keeps its fraction.
    #[inline(always)]
    fn scale(self, v: f32, size: i32) -> f32 {
        let size = size as f32;
        match self {
            Self::Repeat => (v - floor(v)) * size,
            Self::Mirror => (v - 2.0 * floor(v * 0.5)) * size,
            Self::Clamp => v.clamp(0.0, 1.0) * size,
            _ => v.clamp(-1.0, 2.0) * size,
        }
    }

    /// The pixel with a number, or none for the border
    #[inline(always)]
    fn pixel(self, i: i32, size: i32) -> Option<i32> {
        match self {
            // Only rectangles have other sizes than powers of two.
            Self::Repeat if size & (size - 1) == 0 => Some(i & (size - 1)),
            Self::Repeat => Some(i.rem_euclid(size)),
            Self::Mirror => {
                let i = i.rem_euclid(size * 2);
                Some(i.min(size * 2 - 1 - i))
            }
            Self::Edge => Some(i.clamp(0, size - 1)),
            _ => (0..size).contains(&i).then_some(i),
        }
    }
}

/// A texture as the registers describe it. It has a copy of its bytes if they cannot be
/// used where they are.
#[derive(Debug)]
pub(super) struct Description {
    range: Range<usize>,
    copy: Option<Vec<u8>>,
    format: Format,
    is_rectangle: bool,
    pitch: usize,
    levels: Vec<Level>,
    pub(super) is_cube: bool,
    has_depth: bool,
    /// Bytes of a side of a cube
    side: usize,
    wrap: [Wrap; 3],
    /// Smooth within a level when it is large, and when it is small
    is_smooth: [bool; 2],
    has_mipmaps: bool,
    /// Smooth between two levels
    blends_levels: bool,
    bias: f32,
    limits: [f32; 2],
    border: [f32; 4],
    palette: Vec<[f32; 4]>,
    comparison: u32,
}

/// A texture that can be read
#[derive(Debug)]
pub(super) struct Texture<'a> {
    bytes: Cow<'a, [u8]>,
    description: Description,
    /// Another number for each texture and each time that it is used
    name: u64,
}

impl Description {
    /// The texture of a unit; none if it is off. `used` are the parts of the card's
    /// memory that are drawn in.
    pub(super) fn new(
        r: &Registers,
        unit: usize,
        used: &[Range<usize>],
        memory: &mut Memory,
    ) -> Result<Option<Self>, Refused> {
        let at = 0x1B00 + unit * 0x40;
        let (format, wrap, enable, filter) = (
            r.get(at + 4),
            r.get(at + 8),
            r.get(at + 0xC),
            r.get(at + 0x14),
        );
        if enable & 1 << 30 == 0 {
            return Ok(None);
        }
        let (kind, is_rectangle) = Format::new(format >> 8 & 0xFF).ok_or(Refused::Value)?;
        let logs = [20, 24, 28].map(|shift| format >> shift & 0xF);
        let has_depth = format >> 4 & 0xF == 3 && !is_rectangle;
        let mut size = if is_rectangle {
            let v = r.get(at + 0x1C);
            [(v >> 16).max(1) as i32, (v & 0xFFFF).max(1) as i32, 1]
        } else {
            let depth = if has_depth { logs[2] } else { 0 };
            [
                1 << logs[0].min(12),
                1 << logs[1].min(12),
                1 << depth.min(9),
            ]
        };
        let pitch = (r.get(at + 0x10) >> 16) as usize;

        // Numbers of levels with 8 bits after the point. The sources only have the
        // whole part.
        let limit = |shift: u32| (enable >> shift & 0xFFF) as f32 / 256.0;
        let limits = [limit(18), limit(6)];
        let has_mipmaps = format & 1 << 19 != 0 && !is_rectangle;
        let most = if has_mipmaps {
            limits[1].ceil() as u32
        } else {
            0
        };
        let last = most.min(
            logs[0]
                .max(logs[1])
                .max(if has_depth { logs[2] } else { 0 }),
        );
        let mut levels = Vec::new();
        let mut end = 0;
        for _ in 0..=last {
            levels.push(Level { offset: end, size });
            let [w, h, d] = size.map(|v| v as usize);
            end += if is_rectangle {
                (h - 1) * pitch + w * kind.size()
            } else if kind.has_blocks() {
                w.div_ceil(4) * h.div_ceil(4) * d * kind.size()
            } else {
                w * h * d * kind.size()
            };
            size = size.map(|v| (v / 2).max(1));
        }
        let is_cube = format & 4 != 0 && !is_rectangle;
        // The sources do not say where the next side begins. This is what drivers for
        // later cards do.
        let side = if levels.len() > 1 {
            end.next_multiple_of(128)
        } else {
            end
        };
        let length = if is_cube { side * 5 + end } else { end };

        let object = memory.object(r.get(if format & 2 != 0 { 0x188 } else { 0x184 }));
        let offset = r.get(at);
        let mut description = Self {
            range: 0..0,
            copy: None,
            format: kind,
            is_rectangle,
            pitch,
            levels,
            is_cube,
            has_depth,
            side,
            wrap: [0, 8, 16].map(|shift| Wrap::new(wrap >> shift)),
            is_smooth: [
                filter >> 24 & 0xF != 1,
                matches!(filter >> 16 & 0xF, 2 | 4 | 6),
            ],
            has_mipmaps: has_mipmaps && filter >> 16 & 0xF > 2,
            blends_levels: filter >> 16 & 0xF > 4,
            // 5 bits with a sign and 8 after the point
            bias: ((filter << 19) as i32 >> 19) as f32 / 256.0,
            limits,
            border: color(r.get(at + 0x24)),
            palette: Vec::new(),
            comparison: r.get(0x1E6C),
        };
        let is_free = |range: &Range<usize>| {
            used.iter()
                .all(|used| range.end <= used.start || used.end <= range.start)
        };
        match memory.card_range(&object, offset, length).filter(is_free) {
            Some(range) => description.range = range,
            None => {
                let mut bytes = vec![0; length];
                if !memory.read(&object, offset, &mut bytes) {
                    return Err(Refused::Protection);
                }
                description.copy = Some(bytes);
            }
        }
        if kind == Format::Index8 {
            // The sources only have the offset. Bit 0 is taken as the second object, as
            // for the texture, and the table to have all 256 colors.
            let v = r.get(at + 0x20);
            let object = memory.object(r.get(if v & 1 != 0 { 0x188 } else { 0x184 }));
            let mut bytes = [0; 1024];
            if !memory.read(&object, v & !0x3F, &mut bytes) {
                return Err(Refused::Protection);
            }
            let colors = bytes.as_chunks::<4>().0.iter();
            description.palette = colors.map(|v| color(u32::from_le_bytes(*v))).collect();
        }
        Ok(Some(description))
    }

    /// The texture, still without the bytes that are in the memory of the card
    pub(super) fn texture(mut self) -> Texture<'static> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Texture {
            bytes: Cow::Owned(self.copy.take().unwrap_or_default()),
            description: self,
            name: NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }
}

/// For the card, as `gpu.wgsl` reads it. The numbers of the formats and of what is outside
/// are those of the enumerations.
#[cfg(feature = "gpu")]
impl Texture<'static> {
    /// Whether the card can read it
    pub(super) fn is_aligned(&self) -> bool {
        self.range().start.is_multiple_of(4)
    }

    /// Returns where the unit begins that it is for
    pub(super) fn encode(&self, words: &mut Vec<u32>) -> usize {
        let d = &self.description;
        let pack = |color: &[f32; 4]| {
            let [r, g, b, a] = color.map(|v| (v * 255.0 + 0.5) as u32);
            a << 24 | r << 16 | g << 8 | b
        };
        // The copy and the palette come first.
        let is_copy = d.range.is_empty();
        let (base, length) = match is_copy {
            true => (words.len() * 4, self.bytes.len()),
            false => (d.range.start, d.range.len()),
        };
        if is_copy {
            let bytes = self.bytes.chunks(4);
            words.extend(bytes.map(|bytes| {
                let mut word = [0; 4];
                word[..bytes.len()].copy_from_slice(bytes);
                u32::from_le_bytes(word)
            }));
        }
        let palette = words.len();
        words.extend(d.palette.iter().map(pack));
        let unit = words.len();
        // The place of the texture in its unit
        words.resize(unit + 8, 0);
        let flags = [
            d.is_rectangle,
            d.is_cube,
            d.has_depth,
            d.is_smooth[0],
            d.is_smooth[1],
            d.has_mipmaps,
            d.blends_levels,
            is_copy,
        ];
        let flags = (0..).zip(flags).map(|(bit, flag)| (flag as u32) << bit);
        words.extend([d.format as u32, flags.sum(), d.pitch as u32, d.side as u32]);
        words.extend(d.wrap.map(|wrap| wrap as u32));
        words.extend([d.bias, d.limits[0], d.limits[1]].map(f32::to_bits));
        words.extend([pack(&d.border), d.comparison, d.levels.len() as u32 - 1]);
        words.extend([base, length, palette].map(|v| v as u32));
        for level in &d.levels {
            words.push(level.offset as u32);
            words.extend(level.size.map(|v| v as u32));
        }
        unit
    }
}

impl Texture<'static> {
    /// Where it is in the memory of the card. Empty if it is a copy.
    pub(super) fn range(&self) -> &Range<usize> {
        &self.description.range
    }

    /// Take the bytes from the parts of the memory that are not drawn in
    pub(super) fn attach<'a>(self, parts: &[(usize, &'a [u8])]) -> Texture<'a> {
        let range = self.range();
        let bytes = parts.iter().find_map(|(start, part)| {
            let first = range.start.checked_sub(*start)?;
            part.get(first..first + range.len())
        });
        Texture {
            bytes: match bytes {
                Some(bytes) if !range.is_empty() => Cow::Borrowed(bytes),
                _ => self.bytes,
            },
            description: self.description,
            name: self.name,
        }
    }
}

/// Position in a level where the bits of X and Y alternate, and those of a third
/// coordinate if there is one
fn position([x, y, z]: [i32; 3], [w, h, d]: [i32; 3]) -> usize {
    let (x, y) = (x as u32, y as u32);
    if d > 1 {
        let mut result = 0;
        let mut bit = 0;
        for i in 0..12 {
            for (v, size) in [(x, w), (y, h), (z as u32, d)] {
                if size >> (i + 1) != 0 {
                    result |= (v >> i & 1) << bit;
                    bit += 1;
                }
            }
        }
        return result as usize;
    }
    // Every second bit for as many as both have, and then those of the longer side
    let logs = w.min(h).trailing_zeros();
    let low = (1 << logs) - 1;
    let spread = |v: u32| {
        let v = (v | v << 8) & 0x00FF_00FF;
        let v = (v | v << 4) & 0x0F0F_0F0F;
        let v = (v | v << 2) & 0x3333_3333;
        (v | v << 1) & 0x5555_5555
    };
    let rest = (x >> logs | y >> logs) << (logs * 2);
    (spread(x & low) | spread(y & low) << 1 | rest) as usize
}

#[inline(always)]
fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    four(|i| a[i] + (b[i] - a[i]) * t)
}

fn short(bytes: &[u8], at: usize) -> u32 {
    bytes
        .get(at..at + 2)
        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as u32)
}

fn long(bytes: &[u8], at: usize) -> u32 {
    bytes
        .get(at..at + 4)
        .map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn rgb565(v: u32) -> [f32; 4] {
    [
        (v >> 11) as f32 / 31.0,
        (v >> 5 & 0x3F) as f32 / 63.0,
        (v & 0x1F) as f32 / 31.0,
        1.0,
    ]
}

/// Blocks that are kept: those of two rows of a wide triangle in two levels
const BLOCKS: usize = 256;

/// The last blocks of the compressed textures (S3TC). Pixels beside each other need the same
/// ones.
pub(super) struct Blocks([Block; BLOCKS]);

/// 4 x 4 pixels
#[derive(Clone, Copy, Default)]
struct Block {
    /// The texture that it belongs to, and where it begins there
    name: (u64, usize),
    colors: [[f32; 4]; 4],
    /// Two bits for each pixel
    color_bits: u32,
    /// Three bits for each pixel. The first and third format have no alpha of its own.
    alpha_bits: u64,
    alphas: Option<[f32; 8]>,
}

impl Blocks {
    pub(super) fn new() -> Box<Self> {
        Box::new(Self([Block::default(); BLOCKS]))
    }
}

/// Two colors and two between them, or one between them and nothing
fn block_colors(block: &[u8], may_be_clear: bool) -> [[f32; 4]; 4] {
    let (a, b) = (short(block, 0), short(block, 2));
    let (first, second) = (rgb565(a), rgb565(b));
    if may_be_clear && a <= b {
        return [first, second, mix(first, second, 0.5), [0.0; 4]];
    }
    let between = |part: f32| mix(first, second, part);
    [first, second, between(1.0 / 3.0), between(2.0 / 3.0)]
}

/// Two values, and those between them
fn block_alphas(block: &[u8]) -> [f32; 8] {
    let (a, b) = (block[0] as f32, block[1] as f32);
    let alpha = |i: usize| match (i, a > b) {
        (0, _) => a,
        (1, _) => b,
        (i, true) => (a * (8 - i) as f32 + b * (i - 1) as f32) / 7.0,
        (6, _) => 0.0,
        (7, _) => 255.0,
        (i, _) => (a * (6 - i) as f32 + b * (i - 1) as f32) / 5.0,
    };
    std::array::from_fn(|i| alpha(i) / 255.0)
}

impl Texture<'_> {
    /// A compressed block
    #[cold]
    fn block(&self, start: usize) -> Block {
        let name = (self.name, start);
        let format = self.description.format;
        let Some(block) = self.bytes.get(start..start + format.size()) else {
            return Block {
                name,
                alphas: Some([0.0; 8]),
                ..Default::default()
            };
        };
        let has_alphas = format == Format::Dxt5;
        let colors = &block[format.size() - 8..];
        Block {
            name,
            colors: block_colors(colors, format == Format::Dxt1),
            color_bits: long(colors, 4),
            alpha_bits: match has_alphas {
                true => short(block, 2) as u64 | (long(block, 4) as u64) << 16,
                false => long(block, 0) as u64 | (long(block, 4) as u64) << 32,
            },
            alphas: has_alphas.then(|| block_alphas(block)),
        }
    }

    pub(super) fn is_cube(&self) -> bool {
        self.description.is_cube
    }

    pub(super) fn kind(&self) -> Kind {
        self.description.format.kind()
    }

    /// `third` is compared with a depth.
    #[inline(always)]
    fn pixel(
        &self,
        side: usize,
        level: &Level,
        at: [i32; 3],
        third: f32,
        blocks: &mut Blocks,
    ) -> [f32; 4] {
        let d = &self.description;
        let base = level.offset + side * d.side;
        let bytes = &self.bytes[..];
        if d.format.has_blocks() {
            // Blocks are in rows, as in files.
            let [w, h, _] = level.size.map(|v| v as usize);
            let [x, y, z] = at.map(|v| v as usize);
            let (columns, rows) = (w.div_ceil(4), h.div_ceil(4));
            let block = (z * rows + y / 4) * columns + x / 4;
            let start = base + block * d.format.size();
            // Neighbors have places of their own, and mostly two levels too.
            let level = (w.trailing_zeros() & 1) as usize;
            let place = (x / 4) & 63 | ((y / 4) & 1) << 6 | level << 7;
            let block = &mut blocks.0[place];
            if block.name != (self.name, start) {
                *block = self.block(start);
            }
            let pixel = (y & 3) * 4 + (x & 3);
            let mut color = block.colors[(block.color_bits >> (pixel * 2) & 3) as usize];
            if let Some(alphas) = &block.alphas {
                color[3] = alphas[(block.alpha_bits >> (pixel * 3) & 7) as usize];
            } else if d.format == Format::Dxt3 {
                color[3] = (block.alpha_bits >> (pixel * 4) & 0xF) as f32 / 15.0;
            }
            return color;
        }
        let at = if d.is_rectangle {
            at[1] as usize * d.pitch + at[0] as usize * d.format.size()
        } else {
            position(at, level.size) * d.format.size()
        };
        let at = base + at;
        let byte = || bytes.get(at).copied().unwrap_or(0);
        let part = |v: u32, shift: u32, bits: u32| {
            let most = (1 << bits) - 1;
            (v >> shift & most) as f32 / most as f32
        };
        let signed = |v: u32| (v as u8 as i8 as f32 / 127.0).max(-1.0);
        let shadow = |depth: f32| {
            let is_lit = compare_depths(d.comparison, third, depth);
            [is_lit as u32 as f32; 4]
        };
        match d.format {
            Format::A8R8G8B8 => color(long(bytes, at)),
            Format::X8R8G8B8 => color(long(bytes, at) | 0xFF00_0000),
            Format::R5G6B5 => rgb565(short(bytes, at)),
            Format::A1R5G5B5 | Format::X1R5G5B5 => {
                let v = short(bytes, at);
                let a = part(v, 15, 1).max((d.format == Format::X1R5G5B5) as u32 as f32);
                [part(v, 10, 5), part(v, 5, 5), part(v, 0, 5), a]
            }
            Format::A4R4G4B4 => {
                let v = short(bytes, at);
                [part(v, 8, 4), part(v, 4, 4), part(v, 0, 4), part(v, 12, 4)]
            }
            Format::L8 => {
                let v = byte() as f32 / 255.0;
                [v, v, v, 1.0]
            }
            Format::I8 => [byte() as f32 / 255.0; 4],
            Format::A8L8 => {
                let v = short(bytes, at);
                let l = part(v, 0, 8);
                [l, l, l, part(v, 8, 8)]
            }
            Format::Index8 => d.palette[byte() as usize],
            // The first number is the lower one, as for the blue of a color.
            Format::Dsdt8 | Format::SignedHilo8 => {
                let v = short(bytes, at);
                let (low, high) = (signed(v), signed(v >> 8));
                if d.format == Format::Dsdt8 {
                    [low, high, 0.0, 1.0]
                } else {
                    [high, low, 0.0, 1.0]
                }
            }
            Format::Hilo8 => {
                let v = short(bytes, at);
                [part(v, 8, 8), part(v, 0, 8), 0.0, 1.0]
            }
            Format::Hilo16 => {
                let v = long(bytes, at);
                [part(v, 16, 16), part(v, 0, 16), 0.0, 1.0]
            }
            Format::Z24 => shadow((long(bytes, at) >> 8) as f32 / 16_777_215.0),
            Format::Z16 => shadow(short(bytes, at) as f32 / 65535.0),
            Format::Dxt1 | Format::Dxt3 | Format::Dxt5 => [0.0; 4],
        }
    }

    /// Read a level with a filter
    fn level(
        &self,
        side: usize,
        level: usize,
        at: [f32; 3],
        is_smooth: bool,
        blocks: &mut Blocks,
    ) -> [f32; 4] {
        let d = &self.description;
        let level = &d.levels[level];
        // The pixels along each axis that are read, or none for the border
        let mut places = [[Some(0); 2]; 3];
        let mut rest = [0.0; 3];
        for i in 0..2 + d.has_depth as usize {
            let v = if d.is_rectangle {
                at[i].clamp(-1.0, 8192.0)
            } else {
                d.wrap[i].scale(at[i], level.size[i])
            };
            let v = if is_smooth { v - 0.5 } else { v };
            let whole = floor(v);
            places[i][0] = d.wrap[i].pixel(whole as i32, level.size[i]);
            if is_smooth {
                places[i][1] = d.wrap[i].pixel(whole as i32 + 1, level.size[i]);
            }
            rest[i] = v - whole;
        }
        let mut read = |[x, y, z]: [usize; 3]| match (places[0][x], places[1][y], places[2][z]) {
            (Some(x), Some(y), Some(z)) => self.pixel(side, level, [x, y, z], at[2], blocks),
            _ => d.border,
        };
        if !is_smooth {
            return read([0, 0, 0]);
        }
        let mut slice = |z: usize| {
            let above = mix(read([0, 0, z]), read([1, 0, z]), rest[0]);
            let below = mix(read([0, 1, z]), read([1, 1, z]), rest[0]);
            mix(above, below, rest[1])
        };
        if d.has_depth {
            mix(slice(0), slice(1), rest[2])
        } else {
            slice(0)
        }
    }

    /// Read the texture. `steps` are the changes of the coordinates to the next column
    /// and row of the picture.
    fn read(
        &self,
        side: usize,
        at: [f32; 3],
        steps: [[f32; 3]; 2],
        blocks: &mut Blocks,
    ) -> [f32; 4] {
        let d = &self.description;
        if !d.has_mipmaps && d.is_smooth[0] == d.is_smooth[1] {
            return self.level(side, 0, at, d.is_smooth[0], blocks);
        }
        let size = if d.is_rectangle {
            [1.0; 3]
        } else {
            d.levels[0].size.map(|v| v as f32)
        };
        let length = |step: [f32; 3]| -> f32 { (0..3).map(|i| (step[i] * size[i]).powi(2)).sum() };
        // Half the logarithm of the square
        let longest = length(steps[0]).max(length(steps[1]));
        let level = (longest.log2() * 0.5 + d.bias).max(d.limits[0]);
        let level = if d.has_mipmaps {
            level.min(d.limits[1])
        } else {
            level
        };
        // Not a number is taken as large, too.
        if level.is_nan() || level <= 0.0 {
            return self.level(side, 0, at, d.is_smooth[0], blocks);
        }
        let last = d.levels.len() - 1;
        if !d.has_mipmaps {
            return self.level(side, 0, at, d.is_smooth[1], blocks);
        }
        if !d.blends_levels {
            let level = (level + 0.5) as usize;
            return self.level(side, level.min(last), at, d.is_smooth[1], blocks);
        }
        let first = (level as usize).min(last);
        let near = self.level(side, first, at, d.is_smooth[1], blocks);
        if first == last {
            return near;
        }
        let far = self.level(side, first + 1, at, d.is_smooth[1], blocks);
        mix(near, far, level - first as f32)
    }

    /// Read a flat texture or one with depth
    pub(super) fn sample(
        &self,
        at: [f32; 3],
        steps: [[f32; 3]; 2],
        blocks: &mut Blocks,
    ) -> [f32; 4] {
        self.read(0, at, steps, blocks)
    }

    /// Read a cube map in a direction, whose changes `steps` are
    pub(super) fn sample_cube(
        &self,
        way: [f32; 3],
        steps: [[f32; 3]; 2],
        blocks: &mut Blocks,
    ) -> [f32; 4] {
        let [x, y, z] = way.map(f32::abs);
        // The axis, and which coordinates go to the right and down, with their signs
        let (axis, right, down) = if x >= y && x >= z {
            (0, (2, -way[0].signum()), (1, -1.0))
        } else if y >= z {
            (1, (0, 1.0), (2, way[1].signum()))
        } else {
            (2, (0, way[2].signum()), (1, -1.0))
        };
        let side = axis * 2 + (way[axis] < 0.0) as usize;
        let sign = way[axis].signum();
        let along = way[axis].abs();
        let part = |(from, sign): (usize, f32)| way[from] * sign / along;
        let at = [part(right), part(down)];
        let steps = steps.map(|step| {
            let change = |i: usize, (from, turn): (usize, f32)| {
                (step[from] * turn - at[i] * step[axis] * sign) / along * 0.5
            };
            [change(0, right), change(1, down), 0.0]
        });
        self.read(
            side,
            [at[0] * 0.5 + 0.5, at[1] * 0.5 + 0.5, 0.0],
            steps,
            blocks,
        )
    }
}

/// Compare a coordinate with the depth in a texture. The numbers of the functions are
/// others than for the depth test.
fn compare_depths(function: u32, a: f32, b: f32) -> bool {
    let function = [0, 4, 2, 6, 1, 5, 3, 7][function as usize & 7];
    compare(function, a, b)
}
