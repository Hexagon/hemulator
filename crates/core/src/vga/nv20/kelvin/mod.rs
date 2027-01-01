//! The 3D objects, classes 96h and 97h ("Kelvin")
//!
//! Vertices come one by one, from arrays in memory or in the push buffer. Each goes
//! through the fixed transformation and lighting or through a vertex program, and
//! waits here until the primitives are drawn: `assemble` makes triangles of them,
//! `raster` finds the pixels, `shader` gives them colors from textures and register
//! combiners, and `output` tests, blends and writes them.
//!
//! Most methods only set something. All values are kept as they come, and are read when
//! something is drawn.
//!
//! What the sources leave open is marked where it matters. Not emulated: weighted
//! vertices, point parameters, smooth points, lines and polygons, several samples for
//! a pixel, texture borders in memory, anisotropic filters, and the texture shader
//! operations whose numbers the sources do not have.
//!
//! References: envytools (rnndb/graph/nv20_3d.xml, docs/hw/graph/xf), the nouveau
//! driver of Mesa 8.0.4 (nv10 and nv20 files, Francisco Jerez), and the OpenGL
//! extensions NV_vertex_program, NV_vertex_program1_1, NV_register_combiners,
//! NV_register_combiners2, NV_texture_shader and NV_fog_distance.
// TODO: what is not emulated, as above

mod assemble;
#[cfg(feature = "gpu")]
mod gpu;
mod output;
mod program;
mod raster;
mod shader;
#[cfg(test)]
mod tests;
mod texture;
mod transform;

use super::graph::{Outcome, Refused};
use super::memory::{DmaObject, Memory};
use super::two_d::Flip;
use crate::serde_state::blob;
#[cfg(feature = "gpu")]
pub(super) use gpu::Card;
use program::{Instruction, CONSTANTS, INSTRUCTIONS};
pub(super) use raster::Batch;
use serde::{Deserialize, Serialize};
use transform::Fixed;

/// A vertex on its way to the picture: the numbers that are interpolated, at the
/// places below. The position is multiplied by W, so that it can be clipped.
type Vertex = [f32; VERTEX];
const VERTEX: usize = 40;
const COLOR: usize = 4;
const SECOND_COLOR: usize = 8;
const BACK_COLOR: usize = 12;
const BACK_SECOND_COLOR: usize = 16;
const TEXTURE: usize = 20;
const FOG: usize = 36;
const POINT_SIZE: usize = 37;

/// Vertices that wait before those that are complete are drawn
const MOST_VERTICES: usize = 5000 * assemble::WHOLE;

/// The last value of each method
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
struct Registers(#[serde(with = "blob")] Vec<u32>);

impl Registers {
    fn get(&self, method: usize) -> u32 {
        self.0[method >> 2]
    }

    fn on(&self, method: usize) -> bool {
        self.get(method) & 1 != 0
    }

    fn float(&self, method: usize) -> f32 {
        f32::from_bits(self.get(method))
    }

    fn vector(&self, method: usize) -> [f32; 3] {
        [0, 4, 8].map(|i| self.float(method + i))
    }
}

/// Colors with 8 bits for each part as red, green, blue and alpha
fn color(argb: u32) -> [f32; 4] {
    [16, 8, 0, 24].map(|shift| (argb >> shift & 0xFF) as f32 * (1.0 / 255.0))
}

/// A number between two limits, or the lower one for not a number. It is faster than
/// `f32::max` and `f32::min`, which have to let the other number win.
/// `std::array::from_fn` and `map` for what is done for each pixel: as a loop it is done with
/// one instruction for all four.
#[inline(always)]
fn four(f: impl Fn(usize) -> f32) -> [f32; 4] {
    let mut result = [0.0; 4];
    for (i, v) in result.iter_mut().enumerate() {
        *v = f(i);
    }
    result
}

#[inline(always)]
fn limit(v: f32, low: f32, high: f32) -> f32 {
    let v = if v > low { v } else { low };
    if v < high {
        v
    } else {
        high
    }
}

/// Vertex numbers from memory
#[derive(Debug, Clone, Copy)]
struct Array {
    attribute: usize,
    object: DmaObject,
    offset: u32,
    kind: u32,
    count: usize,
    stride: u32,
}

impl Array {
    /// Bytes of a vertex
    fn size(&self) -> usize {
        match self.kind {
            0 | 4 => self.count,
            1 | 5 => self.count * 2,
            // One number of 32 bits has them all.
            6 => 4,
            _ => self.count * 4,
        }
    }

    fn decode(&self, bytes: &[u8]) -> [f32; 4] {
        let mut v = [0.0, 0.0, 0.0, 1.0];
        let short = |i: usize| i16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]) as f32;
        let word = |i: usize| u32::from_le_bytes([0, 1, 2, 3].map(|byte| bytes[i * 4 + byte]));
        if self.kind == 6 {
            // 11, 11 and 10 bits with signs, only known from the NV30
            let packed = word(0) as i32;
            v[0] = (packed << 21 >> 21) as f32 / 1023.0;
            v[1] = (packed << 10 >> 21) as f32 / 1023.0;
            v[2] = (packed >> 22) as f32 / 511.0;
            return v;
        }
        for (i, v) in v.iter_mut().enumerate().take(self.count) {
            *v = match self.kind {
                0 | 4 => bytes[i] as f32 / 255.0,
                1 => (short(i) / 32767.0).max(-1.0),
                5 => short(i),
                _ => f32::from_bits(word(i)),
            };
        }
        if self.kind == 0 {
            // Colors as they are in pictures: blue comes first.
            v.swap(0, 2);
        }
        v
    }
}

/// What the vertices of a primitive go through, worked out when the first one comes
#[derive(Debug, Clone)]
struct Pipeline {
    arrays: Vec<Array>,
    /// None for a vertex program
    fixed: Option<Box<Fixed>>,
    /// The last vertices of arrays, by the lowest bits of their numbers
    cache: Vec<(u32, Vertex)>,
}

const CACHE: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Kelvin {
    registers: Registers,
    #[serde(with = "blob")]
    program: Vec<u32>,
    #[serde(with = "blob")]
    constants: Vec<f32>,
    /// Where the next instruction and constant are written
    upload: [usize; 2],
    #[serde(with = "blob")]
    attributes: Vec<f32>,
    /// The kind of primitive between begin and end
    primitive: u32,
    #[serde(with = "blob")]
    vertices: Vec<f32>,
    /// Some of the primitive has been drawn.
    has_begun: bool,
    /// Words of a vertex in the push buffer
    inline: Vec<u32>,
    #[serde(skip)]
    decoded: Vec<Instruction>,
    #[serde(skip)]
    pipeline: Option<Box<Pipeline>>,
    /// Draw with this number of threads instead of as many as fit
    #[cfg(test)]
    #[serde(skip)]
    threads: Option<usize>,
}

impl Default for Kelvin {
    fn default() -> Self {
        Self {
            registers: Registers(vec![0; super::graph::PARAMETERS]),
            program: vec![0; INSTRUCTIONS * 4],
            constants: vec![0.0; CONSTANTS * 4],
            upload: [0; 2],
            attributes: [0.0, 0.0, 0.0, 1.0].repeat(16),
            primitive: 0,
            vertices: Vec::new(),
            has_begun: false,
            inline: Vec::new(),
            decoded: Vec::new(),
            pipeline: None,
            #[cfg(test)]
            threads: None,
        }
    }
}

/// Where a method of the fixed transformation is in the constants. The hardware has
/// one memory for both, and drivers let programs read the viewport from there.
fn constant_of(method: usize) -> Option<usize> {
    let word = method >> 2 & 0xF;
    // Matrices for 40h bytes each, and 32 numbers from one to the next
    let matrix = |first: usize, start: usize| Some(first * 4 + ((method - start) >> 6) * 32 + word);
    match method {
        0x440..=0x47C => matrix(0x04, 0x440),
        0x480..=0x57C => matrix(0x08, 0x480),
        0x580..=0x67C => matrix(0x0C, 0x580),
        0x680..=0x6BC => matrix(0x00, 0x680),
        0x6C0..=0x7BC => matrix(0x44, 0x6C0),
        0x840..=0x93C => matrix(0x40, 0x840),
        0xA20..=0xA2C => Some(0x3B * 4 + (word & 3)),
        0xAF0..=0xAFC => Some(0x3A * 4 + (word & 3)),
        0x1000..=0x13FC => match method & 0x7F {
            part @ 0x5C..=0x64 => Some((0x28 + (method >> 7 & 7)) * 4 + (part - 0x5C) / 4),
            _ => None,
        },
        _ => None,
    }
}

impl Kelvin {
    pub(super) fn method(
        &mut self,
        method: u32,
        v: u32,
        flip: &mut Flip,
        memory: &mut Memory,
    ) -> Result<Outcome, Refused> {
        let method = method as usize & 0x1FFC;
        self.registers.0[method >> 2] = v;
        let float = f32::from_bits(v);
        match method {
            0x120..=0x134 => return Ok(flip.method(method as u32, v)),
            0xB00..=0xB7C => {
                let word = method >> 2 & 3;
                if let Some(place) = self.program.get_mut(self.upload[0] * 4 + word) {
                    *place = v;
                }
                self.upload[0] += (word == 3) as usize;
                self.decoded.clear();
            }
            0xB80..=0xBFC => {
                let word = method >> 2 & 3;
                if let Some(place) = self.constants.get_mut(self.upload[1] * 4 + word) {
                    *place = float;
                }
                self.upload[1] += (word == 3) as usize;
            }
            0x1E9C => self.upload[0] = v as usize & 0xFF,
            0x1EA4 => self.upload[1] = v as usize & 0xFF,
            0x1500..=0x16BC | 0x1A00..=0x1AFC => {
                if self.attribute(method, v) && self.primitive != 0 {
                    self.vertex(self.current(), memory)?;
                }
                return Ok(Outcome::Done);
            }
            0x17FC => {
                self.finish(memory, true)?;
                self.primitive = v & 0xF;
                self.pipeline = None;
            }
            0x1800 => {
                self.element(v & 0xFFFF, memory)?;
                self.element(v >> 16, memory)?;
                return Ok(Outcome::Done);
            }
            0x1808 => {
                self.element(v, memory)?;
                return Ok(Outcome::Done);
            }
            0x1810 => {
                let first = v & 0xFF_FFFF;
                for index in first..=first + (v >> 24) {
                    self.element(index, memory)?;
                }
                return Ok(Outcome::Done);
            }
            0x1818 => {
                self.inline.push(v);
                self.inline_vertex(memory)?;
                return Ok(Outcome::Done);
            }
            // The last vertex again, for a triangle that begins where the one before it
            // ended. The sources only say that it is about indices, and Direct3D in
            // Windows XP only uses the number 0.
            0x1828 => {
                let last = self.vertices.last_chunk().copied();
                if let (0, Some(vertex)) = (v, last) {
                    self.add(&vertex, memory)?;
                }
                return Ok(Outcome::Done);
            }
            // The program sees with this how far the card has come. All that came before
            // has been drawn already.
            0x1D70 | 0x1D74 => {
                let fence = memory.object(self.registers.get(0x1A4));
                if !memory.write(&fence, self.registers.get(0x1D6C), &v.to_le_bytes()) {
                    return Err(Refused::Protection);
                }
            }
            0x1D94 => raster::clear(&self.registers, v, memory)?,
            _ => {
                if let Some(at) = constant_of(method) {
                    self.constants[at] = float;
                }
            }
        }
        self.pipeline = None;
        Ok(Outcome::Done)
    }

    /// Methods that set the numbers of the next vertices. True if a vertex is complete:
    /// the last number of a position makes one.
    fn attribute(&mut self, method: usize, v: u32) -> bool {
        let float = f32::from_bits(v);
        let shorts = [v as i16 as f32, (v >> 16) as i16 as f32];
        let bytes = v.to_le_bytes().map(|byte| byte as f32 / 255.0);
        // Attribute, first number of it and values, and the method that completes it
        let mut set = |attribute: usize, at: usize, values: &[f32]| {
            let place = &mut self.attributes[attribute * 4..][..4];
            if at == 0 {
                place.copy_from_slice(&[0.0, 0.0, 0.0, 1.0]);
            }
            for (place, v) in place[at..].iter_mut().zip(values) {
                *place = *v;
            }
        };
        let word = |first: usize| (method - first) / 4;
        match method {
            0x1500..=0x1508 => set(0, word(0x1500), &[float]),
            0x1518..=0x1524 => set(0, word(0x1518), &[float]),
            0x1528 => set(0, 0, &shorts),
            0x152C => set(0, 2, &shorts[..1]),
            0x1530..=0x1538 => set(2, word(0x1530), &[float]),
            0x1540 | 0x1544 => {
                let normal = shorts.map(|v| (v / 32767.0).max(-1.0));
                let at = word(0x1540) * 2;
                set(2, at, &normal[..2 - at / 2]);
            }
            0x1550..=0x155C => set(3, word(0x1550), &[float]),
            0x1560..=0x1568 => set(3, word(0x1560), &[float]),
            0x156C => set(3, 0, &bytes),
            0x1580..=0x1588 => set(4, word(0x1580), &[float]),
            0x158C => set(4, 0, &bytes[..3]),
            0x1590..=0x1634 => {
                let (unit, at) = ((method - 0x1590) / 0x28, (method - 0x1590) % 0x28);
                // The last one has a gap.
                let at = if method >= 0x1620 {
                    method - 0x1610
                } else {
                    at
                };
                match at {
                    0x00..=0x04 => set(9 + unit.min(3), at / 4, &[float]),
                    0x08 => set(9 + unit, 0, &shorts),
                    0x10..=0x1C => set(9 + unit.min(3), (at - 0x10) / 4, &[float]),
                    0x20..=0x24 => set(9 + unit.min(3), (at - 0x20) / 2, &shorts),
                    _ => {}
                }
            }
            0x1698 => set(5, 0, &[float]),
            0x1A00..=0x1AFC => set(method >> 4 & 0xF, method >> 2 & 3, &[float]),
            _ => {}
        }
        if let Some(pipeline) = &mut self.pipeline {
            pipeline.cache.clear();
        }
        matches!(method, 0x1508 | 0x1524 | 0x152C | 0x1A0C)
    }

    /// The numbers that are set for the next vertex
    fn current(&self) -> [[f32; 4]; 16] {
        std::array::from_fn(|i| std::array::from_fn(|part| self.attributes[i * 4 + part]))
    }

    /// The arrays that are on, in the order in which they are in a vertex
    fn arrays(&self, memory: &Memory) -> Vec<Array> {
        let objects = [0x19C, 0x1A0].map(|method| memory.object(self.registers.get(method)));
        (0..16)
            .filter_map(|attribute| {
                let place = self.registers.get(0x1720 + attribute * 4);
                let format = self.registers.get(0x1760 + attribute * 4);
                let count = (format >> 4 & 0xF) as usize;
                (count != 0).then_some(Array {
                    attribute,
                    object: objects[(place >> 31) as usize],
                    offset: place & 0x0FFF_FFFF,
                    kind: format & 0xF,
                    count: count.min(4),
                    stride: format >> 8 & 0xFF,
                })
            })
            .collect()
    }

    fn prepare(&mut self, memory: &Memory) -> &mut Pipeline {
        if self.decoded.is_empty() {
            let words = self.program.chunks(4);
            self.decoded = words.map(Instruction::decode).collect();
        }
        if self.pipeline.is_none() {
            let arrays = self.arrays(memory);
            // Bit 1 of the engine is for programs, and bit 2 for the fixed functions.
            let fixed = (self.registers.get(0x1E94) & 2 == 0)
                .then(|| Box::new(Fixed::new(&self.registers, &self.constants)));
            self.pipeline = Some(Box::new(Pipeline {
                arrays,
                fixed,
                cache: Vec::new(),
            }));
        }
        self.pipeline.as_mut().unwrap()
    }

    fn transform(&mut self, inputs: &[[f32; 4]; 16], memory: &Memory) -> Vertex {
        let start = self.registers.get(0x1EA0) as usize & 0xFF;
        self.prepare(memory);
        match &self.pipeline.as_ref().unwrap().fixed {
            Some(fixed) => fixed.transform(inputs),
            None => {
                let outputs = program::run(&self.decoded, start, inputs, &mut self.constants);
                transform::from_program(&outputs)
            }
        }
    }

    fn vertex(&mut self, inputs: [[f32; 4]; 16], memory: &mut Memory) -> Result<(), Refused> {
        let vertex = self.transform(&inputs, memory);
        self.add(&vertex, memory)
    }

    fn add(&mut self, vertex: &Vertex, memory: &mut Memory) -> Result<(), Refused> {
        // Before the vertex, so that the last one stays for method 1828h
        let result = if self.vertices.len() >= MOST_VERTICES * VERTEX {
            self.finish(memory, false)
        } else {
            Ok(())
        };
        self.vertices.extend_from_slice(vertex);
        result
    }

    /// A vertex from the arrays
    fn element(&mut self, index: u32, memory: &mut Memory) -> Result<(), Refused> {
        if self.primitive == 0 {
            return Ok(());
        }
        let pipeline = self.prepare(memory);
        let slot = index as usize % CACHE;
        if let Some((_, vertex)) = pipeline.cache.get(slot).filter(|(of, _)| *of == index) {
            let vertex = *vertex;
            return self.add(&vertex, memory);
        }
        let mut inputs = self.current();
        for array in &self.pipeline.as_ref().unwrap().arrays {
            let mut bytes = [0; 16];
            let offset = array.offset.wrapping_add(index.wrapping_mul(array.stride));
            let bytes = &mut bytes[..array.size()];
            if !memory.read(&array.object, offset, bytes) {
                return Err(Refused::Protection);
            }
            inputs[array.attribute] = array.decode(bytes);
        }
        let vertex = self.transform(&inputs, memory);
        let cache = &mut self.pipeline.as_mut().unwrap().cache;
        if cache.is_empty() {
            // No vertex has this number in the first slot.
            cache.resize(CACHE, (1, [0.0; VERTEX]));
            cache[1].0 = 0;
        }
        cache[slot] = (index, vertex);
        self.add(&vertex, memory)
    }

    /// Take a vertex from the words in the push buffer when it is complete. Each array
    /// begins with a word of its own.
    fn inline_vertex(&mut self, memory: &mut Memory) -> Result<(), Refused> {
        if self.primitive == 0 {
            self.inline.clear();
            return Ok(());
        }
        let arrays = &self.prepare(memory).arrays;
        let words: usize = arrays.iter().map(|array| array.size().div_ceil(4)).sum();
        if words == 0 || self.inline.len() < words {
            return Ok(());
        }
        let mut inputs = self.current();
        let bytes: Vec<u8> = self.inline.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut at = 0;
        for array in &self.pipeline.as_ref().unwrap().arrays {
            inputs[array.attribute] = array.decode(&bytes[at..at + array.size()]);
            at += array.size().next_multiple_of(4);
        }
        self.inline.clear();
        self.vertex(inputs, memory)
    }

    /// Draw the vertices that wait. Before the end of the primitive those stay that are
    /// needed again.
    fn finish(&mut self, memory: &mut Memory, is_end: bool) -> Result<(), Refused> {
        let mut waiting = std::mem::take(&mut self.vertices);
        if waiting.is_empty() {
            self.has_begun = false;
            self.inline.clear();
            return Ok(());
        }
        let vertices = waiting.as_chunks::<VERTEX>().0;
        let count = vertices.len();
        let shapes = assemble::shapes(
            &self.registers,
            self.primitive,
            vertices,
            self.has_begun,
            is_end,
        );
        let result = raster::draw(&self.registers, shapes, self.threads(), memory);
        self.has_begun = !is_end;
        if is_end {
            self.inline.clear();
            waiting.clear();
        } else {
            let (first, last) = assemble::needed_again(self.primitive);
            waiting.drain(first * VERTEX..(count - last) * VERTEX);
        }
        self.vertices = waiting;
        result
    }

    /// Threads that may draw
    fn threads(&self) -> usize {
        #[cfg(test)]
        if let Some(threads) = self.threads {
            return threads;
        }
        0
    }
}
