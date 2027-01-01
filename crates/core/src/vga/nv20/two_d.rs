//! The 2D objects of the drawing engine
//!
//! Each source of pixels (rectangles, bitmaps, pictures) gives rows, which go through
//! clipping, color key, and a raster operation or blending to the destination. What the
//! objects are set to is shared: a channel has one pattern, one surface and so on,
//! whichever object it was set through.

use super::graph::{Object, Outcome, Refused, CLIP, COLOR_KEY, OPERATION, SWIZZLED};
use super::memory::{DmaObject, Memory};
use serde::{Deserialize, Serialize};

/// What an object does, whatever version of its class it is
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Null,
    Beta,
    Beta4,
    /// With the color formats of the NV4, or of the NV1
    ColorKey(bool),
    Pattern(bool),
    Clip,
    Rop,
    Surface,
    SwizzledSurface,
    Copy,
    Gdi,
    Line,
    Triangle,
    Rectangle,
    Blit,
    /// Picture from the processor
    Image,
    /// The same with a color table
    IndexedImage,
    /// The same, scaled
    ScaledImage,
    TextureImage,
    /// Scaled picture from memory
    MemoryImage,
}

impl Kind {
    pub(super) fn of(class: u32) -> Option<Self> {
        Some(match class {
            0x30 => Self::Null,
            0x12 => Self::Beta,
            0x72 => Self::Beta4,
            0x17 => Self::ColorKey(false),
            0x57 => Self::ColorKey(true),
            0x18 => Self::Pattern(false),
            0x44 => Self::Pattern(true),
            0x19 => Self::Clip,
            0x43 => Self::Rop,
            0x42 | 0x62 => Self::Surface,
            0x52 | 0x9E => Self::SwizzledSurface,
            0x39 => Self::Copy,
            0x4A => Self::Gdi,
            0x5C => Self::Line,
            0x5D => Self::Triangle,
            0x5E => Self::Rectangle,
            0x5F | 0x9F => Self::Blit,
            0x61 | 0x65 | 0x8A => Self::Image,
            0x60 | 0x64 => Self::IndexedImage,
            0x36 | 0x66 | 0x76 => Self::ScaledImage,
            0x7B => Self::TextureImage,
            0x37 | 0x63 | 0x77 | 0x89 => Self::MemoryImage,
            _ => return None,
        })
    }

    /// What a method for settings that many objects have is about
    fn setting(self, method: u32) -> Option<Setting> {
        use Setting::*;
        // The settings from 184h, and the methods of the operation and color format
        let (list, operation, format): (&[Setting], u32, u32) = match self {
            Self::Blit => (
                &[ColorKey, Clip, Other, Other, Other, Other, Surface],
                0x2FC,
                0,
            ),
            Self::Image => (
                &[ColorKey, Clip, Other, Other, Other, Other, Surface],
                0x2FC,
                0x300,
            ),
            Self::ScaledImage => (
                &[ColorKey, Other, Other, Other, Other, Surface],
                0x2FC,
                0x300,
            ),
            Self::IndexedImage => (
                &[Memory, ColorKey, Clip, Other, Other, Other, Other, Surface],
                0x3E4,
                0x3E8,
            ),
            Self::MemoryImage => (&[Memory, Other, Other, Other, Other, Surface], 0x304, 0x300),
            Self::Gdi => (&[Memory, Other, Other, Other, Other, Surface], 0x2FC, 0x300),
            Self::Line | Self::Triangle | Self::Rectangle => {
                (&[Clip, Other, Other, Other, Other, Surface], 0x2FC, 0x300)
            }
            Self::TextureImage => (&[Surface], 0, 0x300),
            Self::Copy => (&[Memory, Destination], 0, 0),
            _ => return None,
        };
        if method == operation {
            return Some(Operation);
        }
        if method == format {
            return Some(ColorFormat);
        }
        let index = method.checked_sub(0x184)? as usize / 4;
        list.get(index).copied()
    }

    /// Format of the pixels or colors that the object is given
    fn color_format(self, v: u32) -> Option<Format> {
        use Format::*;
        let formats: &[Format] = match self {
            Self::Gdi | Self::Line | Self::Triangle | Self::Rectangle => {
                &[R5G6B5, X1R5G5B5, X8R8G8B8]
            }
            Self::MemoryImage => &[
                A1R5G5B5, X1R5G5B5, A8R8G8B8, X8R8G8B8, Yuy2, Uyvy, R5G6B5, Y8, Y8,
            ],
            Self::ColorKey(false) | Self::Pattern(false) => &[A8Y8, A1R5G5B5, A8R8G8B8],
            Self::ColorKey(true) | Self::Pattern(true) => &[A16R5G6B5, A1R5G5B5, A8R8G8B8],
            _ => &[R5G6B5, A1R5G5B5, X1R5G5B5, A8R8G8B8, X8R8G8B8],
        };
        formats.get((v as usize).wrapping_sub(1)).copied()
    }
}

/// Methods of the GDI object that set the same as this one: its kinds of rectangles and
/// bitmaps share the clip rectangle, and those of bitmaps also the color, the sizes and the
/// place. The XP driver sets each where it likes, and then gives the bits of its text.
pub(super) fn gdi_same(method: u32) -> &'static [usize] {
    match method {
        0x5F4 | 0x7EC | 0xBE4 => &[0x5F4, 0x7EC, 0xBE4],
        0x5F8 | 0x7F0 | 0xBE8 => &[0x5F8, 0x7F0, 0xBE8],
        0x7F4 | 0xBF0 => &[0x7F4, 0xBF0],
        // The size in the memory and the size that is drawn
        0x7F8 => &[0xBF4, 0xBF8],
        0x7FC | 0xBFC => &[0x7FC, 0xBFC],
        _ => &[],
    }
}

/// Something that an object is set to by its handle or number
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Setting {
    ColorKey,
    Clip,
    Surface,
    /// A memory that the object reads
    Memory,
    /// A memory that it writes
    Destination,
    /// Pattern, raster operation or blend factors, which are used when there is one
    Other,
    Operation,
    ColorFormat,
}

/// Layout of a pixel
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(super) enum Format {
    Y8,
    A8Y8,
    Y16,
    Y32,
    R5G6B5,
    A16R5G6B5,
    A1R5G5B5,
    X1R5G5B5,
    A8R8G8B8,
    #[default]
    X8R8G8B8,
    /// Two pixels with Y, U, Y and V, or U, Y, V and Y
    Yuy2,
    Uyvy,
}

fn wide(v: u32, bits: u32) -> u32 {
    let v = v & ((1 << bits) - 1);
    v << (8 - bits) | v >> (2 * bits - 8)
}

impl Format {
    /// The format of a surface, and its size with 8, 16 or 32 bits
    fn of_surface(v: u32) -> Option<Self> {
        Some(match v {
            1 => Self::Y8,
            2 | 3 => Self::X1R5G5B5,
            4 => Self::R5G6B5,
            5 => Self::Y16,
            6..=9 => Self::X8R8G8B8,
            0xA => Self::A8R8G8B8,
            0xB => Self::Y32,
            _ => return None,
        })
    }

    /// Bytes for a pixel
    fn size(self) -> usize {
        match self {
            Self::Y8 => 1,
            Self::Y32 | Self::A16R5G6B5 | Self::A8R8G8B8 | Self::X8R8G8B8 => 4,
            _ => 2,
        }
    }

    /// The color as A8R8G8B8
    fn color(self, v: u32) -> u32 {
        let (a, r, g, b) = match self {
            Self::Y8 => (0xFF, v & 0xFF, v & 0xFF, v & 0xFF),
            Self::A8Y8 => (v >> 8 & 0xFF, v & 0xFF, v & 0xFF, v & 0xFF),
            Self::R5G6B5 => (0xFF, wide(v >> 11, 5), wide(v >> 5, 6), wide(v, 5)),
            Self::A16R5G6B5 => (v >> 24, wide(v >> 11, 5), wide(v >> 5, 6), wide(v, 5)),
            Self::A1R5G5B5 | Self::X1R5G5B5 => {
                let a = if self == Self::X1R5G5B5 || v & 0x8000 != 0 {
                    0xFF
                } else {
                    0
                };
                (a, wide(v >> 10, 5), wide(v >> 5, 5), wide(v, 5))
            }
            Self::X8R8G8B8 => return v | 0xFF00_0000,
            _ => return v,
        };
        a << 24 | r << 16 | g << 8 | b
    }

    /// A pixel of this format from an A8R8G8B8 color
    fn pixel(self, color: u32) -> u32 {
        let (r, g, b) = (color >> 16 & 0xFF, color >> 8 & 0xFF, color & 0xFF);
        match self {
            Self::Y8 => b,
            Self::R5G6B5 | Self::A16R5G6B5 => r >> 3 << 11 | g >> 2 << 5 | b >> 3,
            Self::A1R5G5B5 | Self::X1R5G5B5 => {
                (color >> 31) << 15 | r >> 3 << 10 | g >> 3 << 5 | b >> 3
            }
            _ => color,
        }
    }

    /// Give a value of this format to a surface with format `to`. Surfaces with a byte
    /// for each pixel take the lowest one as it is.
    fn convert(self, v: u32, to: Self) -> Pixel {
        let color = self.color(v);
        let value = match to {
            Self::Y8 => v & 0xFF,
            Self::Y16 | Self::Y32 => v,
            _ => to.pixel(color),
        };
        Pixel {
            value,
            alpha: (color >> 24) as u8,
        }
    }
}

/// A pixel in the format of the destination, and the alpha that its source had
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Pixel {
    value: u32,
    alpha: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Rect {
    fn new((left, top): (i32, i32), (width, height): (i32, i32)) -> Self {
        Self {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    fn and(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }
}

/// X in the lower half and Y in the upper, with signs
fn point(v: u32) -> (i32, i32) {
    (v as i16 as i32, (v >> 16) as i16 as i32)
}

/// Width in the lower half and height in the upper
fn size(v: u32) -> (i32, i32) {
    (v as u16 as i32, (v >> 16) as i32)
}

/// Two points: left and top, and right and bottom, which are not in the rectangle
fn corners(first: u32, second: u32) -> Rect {
    let ((left, top), (right, bottom)) = (point(first), point(second));
    Rect {
        left,
        top,
        right,
        bottom,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pattern {
    /// Colors instead of a bitmap
    is_color: bool,
    /// 8 by 8 pixels, a line of 64 or a column of 64
    shape: u32,
    /// Each with its format
    bitmap_colors: [(u32, Format); 2],
    /// Bit 0 is at the left.
    bitmap: [u32; 2],
    #[serde(with = "crate::serde_state::big_array")]
    colors: [u32; 64],
}

impl Default for Pattern {
    fn default() -> Self {
        Self {
            is_color: false,
            shape: 0,
            bitmap_colors: Default::default(),
            bitmap: [0; 2],
            colors: [0; 64],
        }
    }
}

impl Pattern {
    fn at(&self, x: i32, y: i32, format: Format) -> u32 {
        let cell = ((y & 7) << 3 | x & 7) as usize;
        if self.is_color {
            return format.pixel(self.colors[cell] | 0xFF00_0000);
        }
        let bit = match self.shape {
            0 => cell,
            1 => x as usize & 63,
            _ => y as usize & 63,
        };
        let is_set = self.bitmap[bit >> 5] >> (bit & 31) & 1;
        let (color, from) = self.bitmap_colors[is_set as usize];
        from.convert(color, format).value
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Surface {
    format: Format,
    source: SurfacePlace,
    destination: SurfacePlace,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct SurfacePlace {
    memory: DmaObject,
    offset: u32,
    pitch: u32,
    /// Base two logarithms of the width and height if it is swizzled
    swizzle: Option<(u32, u32)>,
}

/// Position of a pixel in a surface where the bits of X and Y alternate
pub(super) fn swizzle(x: u32, y: u32, (width, height): (u32, u32)) -> u32 {
    let mut position = 0;
    let mut bit = 0;
    for i in 0..width.max(height) {
        if i < width {
            position |= (x >> i & 1) << bit;
            bit += 1;
        }
        if i < height {
            position |= (y >> i & 1) << bit;
            bit += 1;
        }
    }
    position
}

/// Picture that the processor gives pixel by pixel
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Upload {
    row: Vec<u32>,
    /// The row that is being given; none when the picture is complete
    y: Option<i32>,
}

/// Which picture is shown and which is drawn, for programs that wait until one is free
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub(super) struct Flip {
    read: u32,
    write: u32,
    count: u32,
}

impl Flip {
    fn next(&self, v: u32) -> u32 {
        (v + 1) % self.count.max(1)
    }

    /// The display has gone on to the next picture.
    pub(super) fn shown(&mut self) {
        self.read = self.next(self.read);
    }

    /// Methods of the blit object. The 3D object has the same.
    pub(super) fn method(&mut self, method: u32, v: u32) -> Outcome {
        match method {
            0x120 => self.read = v,
            0x124 => self.write = v,
            0x128 => self.count = v,
            0x12C => self.write = self.next(self.write),
            0x130 if self.read == self.write => return Outcome::Wait,
            0x134 => self.shown(),
            _ => {}
        }
        Outcome::Done
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct TwoD {
    rop: u32,
    /// Fixed point with 31 bits
    beta: u32,
    beta4: u32,
    /// Color with its format
    color_key: (u32, Format),
    pattern: Pattern,
    /// Point and size
    clip: (u32, u32),
    surface: Surface,
    swizzled: Surface,
    upload: Upload,
    pub(super) flip: Flip,
}

/// How rows get to the destination
struct Pipeline<'a> {
    state: &'a TwoD,
    destination: SurfacePlace,
    format: Format,
    operation: u32,
    has_color_key: bool,
    clip: Rect,
}

/// A raster operation on each bit of pattern, source and destination
fn raster(rop: u32, pattern: u32, source: u32, destination: u32) -> u32 {
    let mut result = 0;
    for i in 0..8 {
        if rop >> i & 1 != 0 {
            let part = |bit: u32, v: u32| if i >> bit & 1 != 0 { v } else { !v };
            result |= part(2, pattern) & part(1, source) & part(0, destination);
        }
    }
    result
}

impl Pipeline<'_> {
    /// Offset of a pixel in the memory of the destination
    fn offset(&self, x: i32, y: i32) -> u32 {
        let size = self.format.size() as u32;
        let place = &self.destination;
        let position = match place.swizzle {
            Some(logs) => swizzle(x as u32, y as u32, logs) * size,
            None => (y as u32).wrapping_mul(place.pitch) + x as u32 * size,
        };
        place.offset.wrapping_add(position)
    }

    /// The part of a row from `x` with `width` pixels that is drawn, as offsets in it
    fn visible(&self, x: i32, y: i32, width: usize) -> std::ops::Range<usize> {
        let clip = &self.clip;
        if y < clip.top.max(0) || y >= clip.bottom {
            return 0..0;
        }
        let start = (clip.left.max(0) - x).clamp(0, width as i32) as usize;
        let end = (clip.right - x).clamp(0, width as i32) as usize;
        start..end.max(start)
    }

    fn row(&self, x: i32, y: i32, pixels: &[Pixel], memory: &mut Memory) -> Result<(), Refused> {
        let visible = self.visible(x, y, pixels.len());
        if visible.is_empty() {
            return Ok(());
        }
        let x = x + visible.start as i32;
        let pixels = &pixels[visible];
        if self.destination.swizzle.is_some() {
            for (x, pixel) in (x..).zip(pixels) {
                self.piece(x, y, std::slice::from_ref(pixel), memory)?;
            }
            return Ok(());
        }
        self.piece(x, y, pixels, memory)
    }

    /// Draw pixels that are one after the other in the memory
    fn piece(&self, x: i32, y: i32, pixels: &[Pixel], memory: &mut Memory) -> Result<(), Refused> {
        let size = self.format.size();
        let offset = self.offset(x, y);
        let object = &self.destination.memory;
        let mut bytes = vec![0; pixels.len() * size];
        // Only a plain copy needs nothing of what is there.
        let is_copy = self.operation == 3 && !self.has_color_key;
        if !is_copy && !memory.read(object, offset, &mut bytes) {
            return Err(Refused::Protection);
        }
        for ((x, pixel), bytes) in (x..).zip(pixels).zip(bytes.chunks_exact_mut(size)) {
            let v = if is_copy {
                pixel.value
            } else {
                let mut below = [0; 4];
                below[..size].copy_from_slice(bytes);
                match self.combine(x, y, *pixel, u32::from_le_bytes(below)) {
                    Some(v) => v,
                    None => continue,
                }
            };
            bytes.copy_from_slice(&v.to_le_bytes()[..size]);
        }
        if memory.write(object, offset, &bytes) {
            Ok(())
        } else {
            Err(Refused::Protection)
        }
    }

    /// The new value of a pixel, or none if it stays
    fn combine(&self, x: i32, y: i32, pixel: Pixel, below: u32) -> Option<u32> {
        let state = self.state;
        if self.has_color_key {
            let (key, from) = state.color_key;
            // The highest bit of 16 is not part of the color.
            let mask = match self.format {
                Format::X1R5G5B5 => 0x7FFF,
                Format::X8R8G8B8 | Format::A8R8G8B8 => 0xFF_FFFF,
                _ => u32::MAX,
            };
            if (from.convert(key, self.format).value ^ pixel.value) & mask == 0 {
                return None;
            }
        }
        // The first three operations leave out transparent pixels.
        if self.operation < 3 && pixel.alpha == 0 {
            return None;
        }
        let blend = |source_factor: u32, below_factor: u32| {
            let source = self.format.color(pixel.value);
            let below = self.format.color(below);
            let part = |shift: u32| {
                let sum = (source >> shift & 0xFF) * source_factor
                    + (below >> shift & 0xFF) * below_factor;
                ((sum + 127) / 255).min(255) << shift
            };
            self.format.pixel(part(24) | part(16) | part(8) | part(0))
        };
        let alpha = pixel.alpha as u32;
        Some(match self.operation {
            1 => {
                let pattern = state.pattern.at(x, y, self.format);
                raster(state.rop, pattern, pixel.value, below)
            }
            2 => {
                let factor = alpha * (state.beta >> 23) / 255;
                blend(factor, 255 - factor)
            }
            4 => blend(state.beta4 >> 24, 0),
            5 => {
                let factor = state.beta4 >> 24;
                blend(factor, 255 - alpha * factor / 255)
            }
            _ => pixel.value,
        })
    }

    fn fill(&self, rect: Rect, pixel: Pixel, memory: &mut Memory) -> Result<(), Refused> {
        let rect = rect.and(self.clip);
        if rect.left >= rect.right {
            return Ok(());
        }
        let row = vec![pixel; (rect.right - rect.left) as usize];
        for y in rect.top..rect.bottom {
            self.row(rect.left, y, &row, memory)?;
        }
        Ok(())
    }
}

impl TwoD {
    pub(super) fn stop_upload(&mut self) {
        self.upload = Upload::default();
    }

    /// Where an object draws, and how
    fn pipeline(&self, object: &Object) -> Pipeline<'_> {
        let flags = object.words[0];
        let surface = if flags & SWIZZLED != 0 {
            &self.swizzled
        } else {
            &self.surface
        };
        // The engine draws at most this far.
        let mut clip = Rect::new((0, 0), (0x8000, 0x8000));
        if flags & CLIP != 0 {
            clip = clip.and(Rect::new(point(self.clip.0), size(self.clip.1)));
        }
        Pipeline {
            state: self,
            destination: surface.destination,
            format: surface.format,
            operation: (flags & OPERATION) >> 15,
            has_color_key: flags & COLOR_KEY != 0,
            clip,
        }
    }

    /// A color given to an object, for its destination
    fn solid(&self, kind: Kind, color: u32, object: &Object) -> Pixel {
        let format = self.pipeline(object).format;
        let from = kind.color_format(object.words[1] >> 8 & 0x3F);
        from.unwrap_or_default().convert(color, format)
    }

    pub(super) fn method(
        &mut self,
        kind: Kind,
        method: u32,
        v: u32,
        parameters: &[u32],
        object: &mut Object,
        memory: &mut Memory,
    ) -> Result<Outcome, Refused> {
        if let Some(setting) = kind.setting(method) {
            return self.set(kind, setting, v, object, memory);
        }
        let p = |method: usize| parameters[method >> 2];
        match kind {
            Kind::Null => {}
            Kind::Beta if method == 0x300 => self.beta = if v >> 31 != 0 { 0 } else { v },
            Kind::Beta4 if method == 0x300 => self.beta4 = v,
            Kind::Rop if method == 0x300 => self.rop = v & 0xFF,
            Kind::ColorKey(_) if method == 0x304 => {
                let format = kind.color_format(p(0x300)).ok_or(Refused::Value)?;
                self.color_key = (v, format);
            }
            Kind::Clip => match method {
                0x300 => self.clip.0 = v,
                0x304 => self.clip.1 = v,
                _ => {}
            },
            Kind::Pattern(_) => self.set_pattern(kind, method, v, parameters)?,
            Kind::Surface => match method {
                0x184 => self.surface.source.memory = memory.object(v),
                0x188 => self.surface.destination.memory = memory.object(v),
                0x300 => {
                    self.surface.format = Format::of_surface(v).ok_or(Refused::Value)?;
                }
                0x304 => {
                    self.surface.source.pitch = v & 0xFFFF;
                    self.surface.destination.pitch = v >> 16;
                }
                0x308 => self.surface.source.offset = v,
                0x30C => self.surface.destination.offset = v,
                _ => {}
            },
            Kind::SwizzledSurface => match method {
                0x184 => self.swizzled.destination.memory = memory.object(v),
                0x300 => {
                    self.swizzled.format = Format::of_surface(v & 0xFF).ok_or(Refused::Value)?;
                    self.swizzled.destination.swizzle = Some((v >> 16 & 0xF, v >> 24 & 0xF));
                }
                0x304 => self.swizzled.destination.offset = v,
                _ => {}
            },
            Kind::Copy if method == 0x328 => copy(parameters, object, memory)?,
            Kind::Blit => match method {
                0x120..=0x134 => return Ok(self.flip.method(method, v)),
                0x308 => self.blit(point(p(0x300)), point(p(0x304)), size(v), object, memory)?,
                _ => {}
            },
            Kind::Gdi => self.gdi(method, v, parameters, object, memory)?,
            Kind::Rectangle if (0x400..0x480).contains(&method) && method & 4 != 0 => {
                let rect = Rect::new(point(p(method as usize - 4)), size(v));
                let pixel = self.solid(kind, p(0x304), object);
                self.pipeline(object).fill(rect, pixel, memory)?;
            }
            Kind::Line => self.lines(method, v, parameters, object, memory)?,
            Kind::Triangle => self.triangles(method, v, parameters, object, memory)?,
            Kind::Image | Kind::IndexedImage | Kind::ScaledImage | Kind::TextureImage => {
                self.image(kind, method, v, parameters, object, memory)?;
            }
            Kind::MemoryImage if method == 0x40C => {
                self.memory_image(parameters, object, memory)?;
            }
            _ => {}
        }
        Ok(Outcome::Done)
    }

    /// Methods that attach something to an object
    fn set(
        &mut self,
        kind: Kind,
        setting: Setting,
        v: u32,
        object: &mut Object,
        memory: &mut Memory,
    ) -> Result<Outcome, Refused> {
        match setting {
            Setting::Other => {}
            Setting::Memory => object.set(2, 0xFFFF, v, memory),
            Setting::Destination => object.set(2, 0xFFFF_0000, v << 16, memory),
            Setting::Operation => {
                if v > 5 {
                    return Err(Refused::Value);
                }
                object.set(0, OPERATION, v << 15, memory);
            }
            Setting::ColorFormat => {
                kind.color_format(v).ok_or(Refused::Value)?;
                object.set(1, 0x3F00, v << 8, memory);
                self.stop_upload();
            }
            Setting::ColorKey | Setting::Clip | Setting::Surface => {
                let class = memory.instance(v << 4) & 0xFF;
                let of = Kind::of(class).ok_or(Refused::Value)?;
                match setting {
                    Setting::ColorKey => {
                        let is_on = matches!(of, Kind::ColorKey(_));
                        object.set(0, COLOR_KEY, COLOR_KEY * is_on as u32, memory);
                    }
                    Setting::Clip => {
                        let is_on = of == Kind::Clip;
                        object.set(0, CLIP, CLIP * is_on as u32, memory);
                    }
                    _ => {
                        let is_swizzled = of == Kind::SwizzledSurface;
                        object.set(0, SWIZZLED, SWIZZLED * is_swizzled as u32, memory);
                    }
                }
            }
        }
        Ok(Outcome::Done)
    }

    fn set_pattern(&mut self, kind: Kind, method: u32, v: u32, p: &[u32]) -> Result<(), Refused> {
        let pattern = &mut self.pattern;
        let index = (method as usize & 0xFF) / 4;
        let mut colors = |format: Format, count: usize| {
            let bits = 32 / count;
            for i in 0..count {
                let color = format.color(v >> (i * bits));
                if let Some(cell) = pattern.colors.get_mut(index * count + i) {
                    *cell = color;
                }
            }
        };
        match method {
            0x400..0x440 => colors(Format::Y8, 4),
            0x500..0x580 => colors(Format::R5G6B5, 2),
            0x600..0x680 => colors(Format::X1R5G5B5, 2),
            0x700..0x800 => colors(Format::X8R8G8B8, 1),
            0x308 if v > 2 => return Err(Refused::Value),
            0x308 => pattern.shape = v,
            0x30C => pattern.is_color = v == 2,
            0x310 | 0x314 => {
                // Mesa sets the colors without a format.
                let format = kind.color_format(p[0x300 / 4]).unwrap_or(Format::A8R8G8B8);
                pattern.bitmap_colors[(method >> 2 & 1) as usize] = (v, format);
            }
            0x318 | 0x31C => {
                pattern.bitmap[(method as usize - 0x318) / 4] = bits_from_left(v, p[0x304 / 4]);
            }
            _ => {}
        }
        Ok(())
    }

    fn blit(
        &self,
        from: (i32, i32),
        to: (i32, i32),
        (width, height): (i32, i32),
        object: &Object,
        memory: &mut Memory,
    ) -> Result<(), Refused> {
        let pipeline = self.pipeline(object);
        let source = &self.surface.source;
        let format = self.surface.format;
        let size = format.size();
        let mut bytes = vec![0; width as usize * size];
        let mut row = vec![Pixel::default(); width as usize];
        for i in 0..height {
            // A picture that is moved down over itself begins at the bottom.
            let line = if to.1 > from.1 { height - 1 - i } else { i };
            let y = to.1 + line;
            if pipeline.visible(to.0, y, width as usize).is_empty() {
                continue;
            }
            let start = ((from.1 + line) as u32)
                .wrapping_mul(source.pitch)
                .wrapping_add((from.0 * size as i32) as u32);
            if !memory.read(
                &source.memory,
                source.offset.wrapping_add(start),
                &mut bytes,
            ) {
                return Err(Refused::Protection);
            }
            for (pixel, bytes) in row.iter_mut().zip(bytes.chunks_exact(size)) {
                let mut v = [0; 4];
                v[..size].copy_from_slice(bytes);
                let v = u32::from_le_bytes(v);
                let alpha = (format.color(v) >> 24) as u8;
                *pixel = Pixel { value: v, alpha };
            }
            pipeline.row(to.0, y, &row, memory)?;
        }
        Ok(())
    }

    // TODO: the fonts, methods FF0h to 1FFCh
    fn gdi(
        &mut self,
        method: u32,
        v: u32,
        parameters: &[u32],
        object: &Object,
        memory: &mut Memory,
    ) -> Result<(), Refused> {
        let p = |method: usize| parameters[method >> 2];
        let kind = Kind::Gdi;
        let at = method as usize;
        match at {
            // Rectangles, where X is in the upper half
            0x404..0x500 if at & 4 != 0 => {
                let turned = |v: u32| v.rotate_right(16);
                let rect = Rect::new(point(turned(p(at - 4))), size(turned(v)));
                let pixel = self.solid(kind, p(0x3FC), object);
                self.pipeline(object).fill(rect, pixel, memory)
            }
            0x604..0x700 if at & 4 != 0 => {
                let rect = corners(p(at - 4), v).and(corners(p(0x5F4), p(0x5F8)));
                let pixel = self.solid(kind, p(0x5FC), object);
                self.pipeline(object).fill(rect, pixel, memory)
            }
            // The last parameter of a bitmap
            0x7FC | 0xBFC => {
                self.upload = Upload {
                    row: Vec::new(),
                    y: Some(0),
                };
                Ok(())
            }
            0x800..0xA00 | 0xC00..0xE00 => {
                let has_background = at >= 0xC00;
                let base = if has_background { 0xBE4 } else { 0x7EC };
                let clip = corners(p(base), p(base + 4));
                let (colors, given, shown, place) = if has_background {
                    (
                        [Some(p(0xBEC)), Some(p(0xBF0))],
                        p(0xBF4),
                        p(0xBF8),
                        p(0xBFC),
                    )
                } else {
                    ([None, Some(p(0x7F4))], p(0xBF4), p(0xBF8), p(0x7FC))
                };
                let colors = colors.map(|color| color.map(|c| self.solid(kind, c, object)));
                let bits = bits_from_left(v, p(0x304));
                self.bitmap(
                    bits,
                    colors,
                    size(given),
                    size(shown),
                    point(place),
                    clip,
                    object,
                    memory,
                )
            }
            _ => Ok(()),
        }
    }

    /// 32 pixels of a bitmap, from bit 0 up
    #[allow(clippy::too_many_arguments)]
    fn bitmap(
        &mut self,
        bits: u32,
        colors: [Option<Pixel>; 2],
        (width, height): (i32, i32),
        (shown, _): (i32, i32),
        (left, top): (i32, i32),
        clip: Rect,
        object: &Object,
        memory: &mut Memory,
    ) -> Result<(), Refused> {
        let mut result = Ok(());
        for i in 0..32 {
            let Some(line) = self.upload.y else {
                break;
            };
            self.upload.row.push(bits >> i & 1);
            if self.upload.row.len() < width as usize {
                continue;
            }
            let row = std::mem::take(&mut self.upload.row);
            let mut pipeline = self.pipeline(object);
            pipeline.clip = pipeline.clip.and(clip);
            let row = &row[..row.len().min(shown as usize)];
            // Runs of the same color
            let mut x = 0;
            for run in row.chunk_by(|a, b| a == b) {
                if let Some(pixel) = colors[run[0] as usize] {
                    let pixels = vec![pixel; run.len()];
                    result = result.and(pipeline.row(left + x, top + line, &pixels, memory));
                }
                x += run.len() as i32;
            }
            self.upload.y = Some(line + 1).filter(|line| *line < height);
        }
        result
    }

    fn lines(
        &mut self,
        method: u32,
        v: u32,
        parameters: &[u32],
        object: &Object,
        memory: &mut Memory,
    ) -> Result<(), Refused> {
        let p = |method: usize| parameters[method >> 2];
        let at = method as usize;
        let wide = |x: u32, y: u32| (x as i32, y as i32);
        let color = p(0x304);
        let (from, to, color) = match at {
            0x400..0x480 if at & 4 != 0 => (point(p(at - 4)), point(v), color),
            0x480..0x500 if at & 0xC == 0xC => {
                (wide(p(at - 12), p(at - 8)), wide(p(at - 4), v), color)
            }
            0x504..0x580 => (point(p(at - 4)), point(v), color),
            0x588..0x600 if at & 4 != 0 => (wide(p(at - 12), p(at - 8)), wide(p(at - 4), v), color),
            0x608..0x680 if at & 4 != 0 => (point(p(at - 8)), point(v), p(at - 4)),
            _ => return Ok(()),
        };
        let pixel = self.solid(Kind::Line, color, object);
        let pipeline = self.pipeline(object);
        // Bresenham's algorithm. The last pixel belongs to the next line.
        let (dx, dy) = ((to.0 - from.0).abs(), (to.1 - from.1).abs());
        if dx.max(dy) > 0x1_0000 {
            return Err(Refused::Value);
        }
        let step = ((to.0 - from.0).signum(), (to.1 - from.1).signum());
        let (mut x, mut y) = from;
        let mut error = dx - dy;
        for _ in 0..dx.max(dy) {
            pipeline.row(x, y, &[pixel], memory)?;
            let twice = error * 2;
            if twice > -dy {
                error -= dy;
                x += step.0;
            }
            if twice < dx {
                error += dx;
                y += step.1;
            }
        }
        Ok(())
    }

    fn triangles(
        &mut self,
        method: u32,
        v: u32,
        parameters: &[u32],
        object: &Object,
        memory: &mut Memory,
    ) -> Result<(), Refused> {
        let p = |method: usize| parameters[method >> 2];
        let at = method as usize;
        let wide = |at: usize| (p(at) as i32, p(at + 4) as i32);
        let color = p(0x304);
        let (corners, color) = match at {
            0x318 => ([point(p(0x310)), point(p(0x314)), point(v)], color),
            0x334 => ([wide(0x320), wide(0x328), wide(0x330)], color),
            0x408..0x480 => ([point(p(at - 8)), point(p(at - 4)), point(v)], color),
            0x494..0x500 if at & 4 != 0 => ([wide(at - 20), wide(at - 12), wide(at - 4)], color),
            0x500..0x580 if at & 0xC == 0xC => {
                let corners = [point(p(at - 8)), point(p(at - 4)), point(v)];
                (corners, p(at - 12))
            }
            0x594..0x600 if at & 4 != 0 => {
                let corners = [point(p(at - 16)), point(p(at - 8)), point(v)];
                (corners, p(at - 4))
            }
            _ => return Ok(()),
        };
        let pixel = self.solid(Kind::Triangle, color, object);
        self.pipeline(object).triangle(corners, pixel, memory)
    }

    /// Pictures from the processor
    fn image(
        &mut self,
        kind: Kind,
        method: u32,
        v: u32,
        parameters: &[u32],
        object: &Object,
        memory: &mut Memory,
    ) -> Result<(), Refused> {
        let p = |method: usize| parameters[method >> 2];
        // The method that begins a picture
        let last = match kind {
            Kind::Image => 0x30C,
            Kind::IndexedImage => 0x3FC,
            Kind::ScaledImage => 0x318,
            _ => 0x310,
        };
        if method == last {
            self.upload = Upload {
                row: Vec::new(),
                y: Some(0),
            };
            return Ok(());
        }
        if method < 0x400 {
            return Ok(());
        }
        let format = kind.color_format(object.words[1] >> 8 & 0x3F);
        let format = format.unwrap_or_default();
        let (width, height) = size(match kind {
            Kind::Image => p(0x30C),
            Kind::IndexedImage => p(0x3FC),
            Kind::ScaledImage => p(0x304),
            _ => p(0x308),
        });
        let bits = match kind {
            // A byte or four bits for each pixel
            Kind::IndexedImage if p(0x3EC) == 0 => 8,
            Kind::IndexedImage => 4,
            _ => format.size() * 8,
        };
        let mask = u32::MAX >> (32 - bits);
        let mut result = Ok(());
        for shift in (0..32).step_by(bits) {
            let Some(line) = self.upload.y else {
                break;
            };
            // The left one of two pixels is in the upper half of its byte. The XP driver sends
            // the smooth text of Windows like that.
            let shift = if bits == 4 { shift ^ 4 } else { shift };
            self.upload.row.push(v >> shift & mask);
            if self.upload.row.len() < width as usize {
                continue;
            }
            let mut row = std::mem::take(&mut self.upload.row);
            self.upload.y = Some(line + 1).filter(|line| *line < height);
            if kind == Kind::IndexedImage {
                let table = memory.object(object.words[2] & 0xFFFF);
                for v in &mut row {
                    let mut entry = [0; 4];
                    let at = p(0x3F0).wrapping_add(*v * format.size() as u32);
                    if !memory.read(&table, at, &mut entry[..format.size()]) {
                        result = Err(Refused::Protection);
                    }
                    *v = u32::from_le_bytes(entry);
                }
            }
            result =
                result.and(self.image_row(kind, line, &row, format, parameters, object, memory));
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn image_row(
        &self,
        kind: Kind,
        line: i32,
        row: &[u32],
        format: Format,
        parameters: &[u32],
        object: &Object,
        memory: &mut Memory,
    ) -> Result<(), Refused> {
        let p = |method: usize| parameters[method >> 2];
        let mut pipeline = self.pipeline(object);
        let to = pipeline.format;
        let pixels: Vec<Pixel> = row.iter().map(|v| format.convert(*v, to)).collect();
        match kind {
            Kind::Image | Kind::IndexedImage => {
                let (place, shown) = if kind == Kind::Image {
                    (p(0x304), p(0x308))
                } else {
                    (p(0x3F4), p(0x3F8))
                };
                let (left, top) = point(place);
                pipeline.clip = pipeline.clip.and(Rect::new((left, top), size(shown)));
                pipeline.row(left, top + line, &pixels, memory)
            }
            Kind::TextureImage => {
                pipeline.operation = 3;
                let (left, top) = point(p(0x304));
                let (x, width) = size(p(0x30C));
                let (y, height) = size(p(0x310));
                pipeline.clip = pipeline.clip.and(Rect::new((x, y), (width, height)));
                pipeline.row(left, top + line, &pixels, memory)
            }
            _ => {
                pipeline.clip = pipeline
                    .clip
                    .and(Rect::new(point(p(0x310)), size(p(0x314))));
                // Pixels of the destination for each of the source, with 20 bits after the
                // point, and a place with 4 bits
                let (left, top) = point(p(0x318));
                let edge = |start: i32, step: u32, i: i32| {
                    let at = ((start as i64) << 16) + step as i32 as i64 * i as i64;
                    ((at + (1 << 19)) >> 20) as i32
                };
                let mut wide = Vec::new();
                let start = edge(left, p(0x308), 0);
                for (i, pixel) in pixels.iter().enumerate() {
                    let end = edge(left, p(0x308), i as i32 + 1) - start;
                    wide.resize(end.clamp(wide.len() as i32, 0x8000) as usize, *pixel);
                }
                for y in edge(top, p(0x30C), line)..edge(top, p(0x30C), line + 1).min(0x8000) {
                    pipeline.row(start, y, &wide, memory)?;
                }
                Ok(())
            }
        }
    }

    /// A picture from memory, scaled
    fn memory_image(
        &self,
        parameters: &[u32],
        object: &Object,
        memory: &mut Memory,
    ) -> Result<(), Refused> {
        let p = |method: usize| parameters[method >> 2];
        let format = Kind::MemoryImage
            .color_format(object.words[1] >> 8 & 0x3F)
            .unwrap_or_default();
        let mut pipeline = self.pipeline(object);
        let to = pipeline.format;
        let place = point(p(0x310));
        let shown = Rect::new(place, size(p(0x314)));
        pipeline.clip = pipeline
            .clip
            .and(Rect::new(point(p(0x308)), size(p(0x30C))))
            .and(shown);
        let area = pipeline.clip;
        if area.left >= area.right || area.top >= area.bottom {
            return Ok(());
        }
        let (width, height) = size(p(0x400));
        if width == 0 || height == 0 {
            return Err(Refused::Value);
        }
        let pitch = p(0x404) & 0xFFFF;
        // The first pixel is at its center, or at its corner.
        let is_center = p(0x404) >> 16 & 0xFF == 1;
        let is_smooth = p(0x404) >> 24 == 1;
        let source = memory.object(object.words[2] & 0xFFFF);
        // Coordinates have 20 bits after the point.
        let coordinate = |start: u32, step: u32, i: i32| {
            let step = step as i32 as i64;
            let at = ((start as i16 as i64) << 16) + step * i as i64;
            // The middle of a pixel of the source is where its number is, from here on
            if is_center {
                at
            } else {
                at + step / 2 - (1 << 19)
            }
        };
        let limit = |v: i64, size: i32| v.clamp(0, size as i64 - 1) as i32;
        let mut lines = SourceLines {
            format,
            offset: p(0x408),
            pitch,
            width: width as usize,
            lines: [(-1, Vec::new()), (-1, Vec::new())],
        };
        let start = p(0x40C);
        let mut row = Vec::with_capacity((area.right - area.left) as usize);
        for y in area.top..area.bottom {
            row.clear();
            let v = coordinate(start >> 16, p(0x31C), y - place.1);
            if !is_smooth {
                let line = limit((v + (1 << 19)) >> 20, height);
                lines.load(0, line, &source, memory)?;
                for x in area.left..area.right {
                    let u = coordinate(start, p(0x318), x - place.0);
                    let at = limit((u + (1 << 19)) >> 20, width) as usize;
                    row.push(lines.format_pixel(at, to));
                }
            } else {
                let (first, part_v) = (v >> 20, (v >> 12 & 0xFF) as u32);
                lines.load(0, limit(first, height), &source, memory)?;
                lines.load(1, limit(first + 1, height), &source, memory)?;
                for x in area.left..area.right {
                    let u = coordinate(start, p(0x318), x - place.0);
                    let (left, part_u) = (u >> 20, (u >> 12 & 0xFF) as u32);
                    let columns = [left, left + 1].map(|u| limit(u, width) as usize);
                    let color = lines.smooth(columns, part_u, part_v);
                    row.push(Format::A8R8G8B8.convert(color, to));
                }
            }
            pipeline.row(area.left, y, &row, memory)?;
        }
        Ok(())
    }
}

impl Pipeline<'_> {
    /// Fill the pixels whose middle is in a triangle
    fn triangle(
        &self,
        corners: [(i32, i32); 3],
        pixel: Pixel,
        memory: &mut Memory,
    ) -> Result<(), Refused> {
        let ys = corners.map(|(_, y)| y);
        let top = ys.into_iter().min().unwrap_or(0).max(self.clip.top);
        let bottom = ys.into_iter().max().unwrap_or(0).min(self.clip.bottom);
        for y in top..bottom {
            // Twice the coordinates, to have the middle of the row
            let middle = 2 * y as i64 + 1;
            let mut edges = [i64::MAX, i64::MIN];
            for i in 0..3 {
                let ((x0, y0), (x1, y1)) = (corners[i], corners[(i + 1) % 3]);
                let (y0, y1) = (2 * y0 as i64, 2 * y1 as i64);
                if (y0 < middle) == (y1 < middle) {
                    continue;
                }
                // First pixel whose middle is to the right of the edge
                let (dx, dy) = ((x1 - x0) as i64, y1 - y0);
                let numerator = 2 * (middle - y0) * dx - dy;
                let x = x0 as i64
                    + (numerator * dy.signum() + 2 * dy.abs() - 1).div_euclid(2 * dy.abs());
                edges = [edges[0].min(x), edges[1].max(x)];
            }
            if edges[0] < edges[1] {
                let rect = Rect {
                    left: edges[0] as i32,
                    top: y,
                    right: edges[1] as i32,
                    bottom: y + 1,
                };
                self.fill(rect, pixel, memory)?;
            }
        }
        Ok(())
    }
}

/// Lines of a picture in memory
struct SourceLines {
    format: Format,
    offset: u32,
    pitch: u32,
    width: usize,
    /// Two with their numbers and their values: colors, for formats with several
    /// pixels in a word
    lines: [(i32, Vec<u32>); 2],
}

impl SourceLines {
    fn is_yuv(&self) -> bool {
        matches!(self.format, Format::Yuy2 | Format::Uyvy)
    }

    fn load(
        &mut self,
        place: usize,
        line: i32,
        source: &DmaObject,
        memory: &mut Memory,
    ) -> Result<(), Refused> {
        if self.lines[place].0 == line {
            return Ok(());
        }
        if self.lines[1 - place].0 == line {
            self.lines[place] = self.lines[1 - place].clone();
            return Ok(());
        }
        let size = self.format.size();
        let mut bytes = vec![0; self.width * size];
        let start = (line as u32)
            .wrapping_mul(self.pitch)
            .wrapping_add(self.offset);
        if !memory.read(source, start, &mut bytes) {
            return Err(Refused::Protection);
        }
        let values = if self.is_yuv() {
            let is_yuy2 = self.format == Format::Yuy2;
            let pairs = bytes.chunks(4).flat_map(|pair| {
                let v = |i: usize| pair.get(i).copied().unwrap_or(0x80);
                let ([y0, y1], u, w) = if is_yuy2 {
                    ([v(0), v(2)], v(1), v(3))
                } else {
                    ([v(1), v(3)], v(0), v(2))
                };
                [y0, y1].map(|y| rgb(y, u, w))
            });
            pairs.take(self.width).collect()
        } else {
            let value = |bytes: &[u8]| {
                let mut v = [0; 4];
                v[..size].copy_from_slice(bytes);
                u32::from_le_bytes(v)
            };
            bytes.chunks_exact(size).map(value).collect()
        };
        self.lines[place] = (line, values);
        Ok(())
    }

    fn color(&self, line: usize, column: usize) -> u32 {
        let v = self.lines[line].1[column];
        if self.is_yuv() {
            v
        } else {
            self.format.color(v)
        }
    }

    fn format_pixel(&self, column: usize, to: Format) -> Pixel {
        let v = self.lines[0].1[column];
        if self.is_yuv() {
            Format::A8R8G8B8.convert(v, to)
        } else {
            self.format.convert(v, to)
        }
    }

    /// The color between four pixels
    fn smooth(&self, columns: [usize; 2], part_u: u32, part_v: u32) -> u32 {
        let corners =
            [(0, 0), (0, 1), (1, 0), (1, 1)].map(|(line, i)| self.color(line, columns[i]));
        let mut color = 0;
        for shift in [0, 8, 16, 24] {
            let c = corners.map(|c| c >> shift & 0xFF);
            let row = |a: u32, b: u32| a * (256 - part_u) + b * part_u;
            let sum = row(c[0], c[1]) * (256 - part_v) + row(c[2], c[3]) * part_v;
            color |= ((sum + 0x8000) >> 16) << shift;
        }
        color
    }
}

/// The color of a pixel of a film (ITU-R BT.601)
fn rgb(y: u8, u: u8, v: u8) -> u32 {
    let y = 298 * (y as i32 - 16);
    let (u, v) = (u as i32 - 128, v as i32 - 128);
    let part = |v: i32| ((v + 128) >> 8).clamp(0, 255) as u32;
    let (r, g, b) = (y + 409 * v, y - 100 * u - 208 * v, y + 516 * u);
    0xFF00_0000 | part(r) << 16 | part(g) << 8 | part(b)
}

/// Bits of a bitmap with the leftmost pixel in bit 0. In format 1 it is in bit 7 of
/// each byte.
fn bits_from_left(v: u32, format: u32) -> u32 {
    if format == 2 {
        v
    } else {
        v.reverse_bits().swap_bytes()
    }
}

/// Copy lines between two memories
fn copy(parameters: &[u32], object: &Object, memory: &mut Memory) -> Result<(), Refused> {
    let p = |method: usize| parameters[method >> 2];
    // The object keeps them when another one takes its subchannel for a while.
    let source = memory.object(object.words[2] & 0xFFFF);
    let destination = memory.object(object.words[2] >> 16);
    let format = p(0x324);
    // Bytes from a byte of a line to the next
    let (step_in, step_out) = (format & 0xFF, format >> 8 & 0xFF);
    let (length, count) = (p(0x31C), p(0x320));
    if length > 0x40_0000 || count > 0x7FF {
        return Err(Refused::Value);
    }
    let (mut from, mut to) = (p(0x30C), p(0x310));
    let mut line = vec![0; length as usize];
    for _ in 0..count {
        let mut is_inside = true;
        if step_in <= 1 && step_out <= 1 {
            is_inside &= memory.read(&source, from, &mut line);
            is_inside &= is_inside && memory.write(&destination, to, &line);
        } else {
            for i in 0..length {
                let mut byte = [0];
                is_inside &= memory.read(&source, from + i * step_in.max(1), &mut byte);
                is_inside &=
                    is_inside && memory.write(&destination, to + i * step_out.max(1), &byte);
            }
        }
        if !is_inside {
            return Err(Refused::Protection);
        }
        from = from.wrapping_add(p(0x314));
        to = to.wrapping_add(p(0x318));
    }
    Ok(())
}
