//! Colors of the pixels: texture shaders and register combiners
//!
//! Each of the four texture units is a stage that reads a texture or works with what an
//! earlier stage has read. The combiners then multiply and add the results, the colors
//! of the vertices and constants in up to eight stages and a final one.

use super::raster::{Numbers, Shape, COLORS, DISTANCE, TEXTURES};
use super::texture::{Blocks, Description, Kind, Texture};
use super::{color, four, limit, Registers};
use crate::vga::nv20::graph::Refused;
use crate::vga::nv20::memory::Memory;
use std::ops::Range;

/// Registers of the combiners
const CONSTANT_0: usize = 1;
const CONSTANT_1: usize = 2;
const FOG: usize = 3;
const PRIMARY: usize = 4;
const SECONDARY: usize = 5;
const TEXTURE_0: usize = 8;
const SPARE_0: usize = 0xC;
const SUM: usize = 0xE;
const PRODUCT: usize = 0xF;

type Files = [[f32; 4]; 16];

/// An input of a combiner. The eight mappings are all limits, a factor and a sum, which
/// is faster than a choice for each number.
#[derive(Debug, Clone, Copy)]
struct Input {
    register: usize,
    is_alpha: bool,
    limits: [f32; 2],
    scale: f32,
    bias: f32,
}

impl Input {
    fn new(v: u32) -> Self {
        let most = f32::MAX;
        let (low, high, scale, bias) = match v >> 5 & 7 {
            0 => (0.0, most, 1.0, 0.0),
            // Inverted: 1 - v
            1 => (0.0, 1.0, -1.0, 1.0),
            // From 0 to 1 becomes from -1 to 1, and the same negated
            2 => (0.0, most, 2.0, -1.0),
            3 => (0.0, most, -2.0, 1.0),
            // Less a half, and negated
            4 => (0.0, most, 1.0, -0.5),
            5 => (0.0, most, -1.0, 0.5),
            // With its sign, and negated
            6 => (-most, most, 1.0, 0.0),
            _ => (-most, most, -1.0, 0.0),
        };
        Self {
            register: v as usize & 0xF,
            is_alpha: v & 0x10 != 0,
            limits: [low, high],
            scale,
            bias,
        }
    }

    /// The inputs A to D from the highest byte
    fn four(v: u32) -> [Self; 4] {
        v.to_be_bytes().map(|byte| Self::new(byte as u32))
    }

    #[inline(always)]
    fn map(self, v: f32) -> f32 {
        limit(v, self.limits[0], self.limits[1]) * self.scale + self.bias
    }

    #[inline(always)]
    fn rgb(self, files: &Files) -> [f32; 3] {
        let v = &files[self.register];
        if self.is_alpha {
            [self.map(v[3]); 3]
        } else {
            [self.map(v[0]), self.map(v[1]), self.map(v[2])]
        }
    }

    /// One number: alpha, or blue
    #[inline(always)]
    fn single(self, files: &Files) -> f32 {
        self.map(files[self.register][if self.is_alpha { 3 } else { 2 }])
    }
}

/// The constants and the fog cannot be written.
#[inline(always)]
fn is_written(register: usize) -> bool {
    matches!(register, 4 | 5 | 8..=0xD)
}

/// Where the results of a stage go
#[derive(Debug, Clone, Copy)]
struct Results {
    is_used: bool,
    cd: usize,
    ab: usize,
    sum: usize,
    cd_is_dot: bool,
    ab_is_dot: bool,
    /// One of the products instead of the sum
    is_choice: bool,
    bias: f32,
    scale: f32,
}

impl Results {
    fn new(v: u32) -> Self {
        let register = |shift: u32| (v >> shift & 0xF) as usize;
        Self {
            is_used: [0, 4, 8].into_iter().map(register).any(is_written),
            cd: register(0),
            ab: register(4),
            sum: register(8),
            cd_is_dot: v & 1 << 12 != 0,
            ab_is_dot: v & 1 << 13 != 0,
            is_choice: v & 1 << 14 != 0,
            bias: if v & 1 << 15 != 0 { -0.5 } else { 0.0 },
            scale: [1.0, 2.0, 4.0, 0.5][(v >> 16 & 3) as usize],
        }
    }

    /// Products and sum with their registers
    #[inline(always)]
    fn finish<const N: usize>(
        &self,
        ab: [f32; N],
        cd: [f32; N],
        chooses_cd: bool,
    ) -> [(usize, [f32; N]); 3] {
        let sum = match (self.is_choice, chooses_cd) {
            (false, _) => std::array::from_fn(|i| ab[i] + cd[i]),
            (true, false) => ab,
            (true, true) => cd,
        };
        let limit = |mut v: [f32; N]| {
            for v in &mut v {
                *v = limit((*v + self.bias) * self.scale, -1.0, 1.0);
            }
            v
        };
        [
            (self.ab, limit(ab)),
            (self.cd, limit(cd)),
            (self.sum, limit(sum)),
        ]
    }
}

#[derive(Debug, Clone, Copy)]
struct Stage {
    rgb: [Input; 4],
    alpha: [Input; 4],
    rgb_results: Results,
    alpha_results: Results,
    constants: [[f32; 4]; 2],
}

impl Stage {
    #[inline(always)]
    fn run(&self, files: &mut Files) {
        files[CONSTANT_0] = self.constants[0];
        files[CONSTANT_1] = self.constants[1];
        let chooses_cd = files[SPARE_0][3] >= 0.5;
        let product = |a: Input, b: Input, is_dot: bool| {
            let (a, b) = (a.rgb(files), b.rgb(files));
            if is_dot {
                [a[0] * b[0] + a[1] * b[1] + a[2] * b[2]; 3]
            } else {
                [a[0] * b[0], a[1] * b[1], a[2] * b[2]]
            }
        };
        let [a, b, c, d] = self.rgb;
        let r = &self.rgb_results;
        let mut rgb = [(0, [0.0; 3]); 3];
        if r.is_used {
            let ab = product(a, b, r.ab_is_dot);
            let cd = product(c, d, r.cd_is_dot);
            rgb = r.finish(ab, cd, chooses_cd);
        }
        if self.alpha_results.is_used {
            let [a, b, c, d] = self.alpha;
            let ab = a.single(files) * b.single(files);
            let cd = c.single(files) * d.single(files);
            for (register, [v]) in self.alpha_results.finish([ab], [cd], chooses_cd) {
                if is_written(register) {
                    files[register][3] = v;
                }
            }
        }
        for (register, v) in rgb {
            if is_written(register) {
                files[register][..3].copy_from_slice(&v);
            }
        }
    }
}

/// What a texture unit does
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operation {
    Nothing,
    Texture,
    PassThrough,
    Cull,
    Offset,
    DotTexture,
    DotDepth,
    AlphaRed,
    GreenBlue,
    Dot,
}

impl Operation {
    fn new(v: u32) -> Self {
        match v & 0x1F {
            1..=3 => Self::Texture,
            4 => Self::PassThrough,
            5 => Self::Cull,
            6 => Self::Offset,
            9 => Self::DotTexture,
            0xA => Self::DotDepth,
            0xF => Self::AlphaRed,
            0x10 => Self::GreenBlue,
            0x11 => Self::Dot,
            // TODO: the others, whose numbers the sources do not have: offsets with a
            // scale, and dot products for cube maps, volumes and reflections
            _ => Self::Nothing,
        }
    }

    fn has_texture(self) -> bool {
        matches!(
            self,
            Self::Texture | Self::Offset | Self::DotTexture | Self::AlphaRed | Self::GreenBlue
        )
    }
}

#[derive(Debug, Clone, Copy)]
struct Fog {
    mode: u32,
    k: [f32; 2],
}

impl Fog {
    /// How much of the color of the pixel is left
    fn factor(self, distance: f32) -> f32 {
        let distance = match self.mode {
            0x802..=0x804 => distance.abs(),
            _ => distance,
        };
        // How the driver chooses the numbers shows what is done with them.
        let v = self.k[0] + self.k[1] * distance;
        let factor = match self.mode {
            0x800 | 0x802 => (16.0 * (v - 1.5)).exp2(),
            0x801 | 0x803 => (-32.0 * (v - 1.5) * (v - 1.5)).exp2(),
            _ => v - 1.0,
        };
        limit(factor, 0.0, 1.0)
    }
}

#[derive(Debug)]
struct Unit<'a> {
    index: usize,
    operation: Operation,
    texture: Option<Texture<'a>>,
    /// The stage whose result this one uses
    previous: usize,
    /// Colors are from -1 to 1 for the dot products.
    expands: bool,
    is_less: [bool; 4],
    matrix: [f32; 4],
}

#[derive(Debug)]
pub(super) struct Shader<'a> {
    /// Only those that do something
    units: Vec<Unit<'a>>,
    stages: Vec<Stage>,
    last: [Input; 7],
    limits_sum: bool,
    uses_sum: bool,
    uses_product: bool,
    last_constants: [[f32; 4]; 2],
    fog_color: [f32; 4],
    fog: Option<Fog>,
}

fn operation(r: &Registers, unit: usize) -> Operation {
    Operation::new(r.get(0x1E70) >> (unit * 5))
}

impl Shader<'static> {
    /// Where its textures are in the memory of the card
    pub(super) fn ranges(&self) -> impl Iterator<Item = &Range<usize>> {
        let textures = self.units.iter().filter_map(|unit| unit.texture.as_ref());
        textures
            .map(Texture::range)
            .filter(|range| !range.is_empty())
    }

    /// Give the textures their bytes, from the parts of the memory that are not drawn in
    pub(super) fn attach<'a>(self, parts: &[(usize, &'a [u8])]) -> Shader<'a> {
        let units = self.units.into_iter().map(|unit| Unit {
            texture: unit.texture.map(|texture| texture.attach(parts)),
            ..unit
        });
        Shader {
            units: units.collect(),
            ..self
        }
    }
}

/// For the card, as `gpu.wgsl` reads it
#[cfg(feature = "gpu")]
impl Shader<'static> {
    /// Whether the card can read the textures
    pub(super) fn is_aligned(&self) -> bool {
        let mut textures = self.units.iter().filter_map(|unit| unit.texture.as_ref());
        textures.all(Texture::is_aligned)
    }

    /// Add the units. Returns their places
    pub(super) fn encode_units(&self, words: &mut Vec<u32>) -> Vec<u32> {
        let mut places = Vec::new();
        for unit in &self.units {
            let operation = match unit.operation {
                // Nothing to read
                operation if operation.has_texture() && unit.texture.is_none() => continue,
                Operation::Nothing => continue,
                Operation::Texture => 1,
                Operation::PassThrough => 2,
                Operation::Cull => 3,
                Operation::Offset => 4,
                Operation::AlphaRed => 5,
                Operation::GreenBlue => 6,
                Operation::Dot => 7,
                Operation::DotTexture => 8,
                Operation::DotDepth => 9,
            };
            let start = match &unit.texture {
                Some(texture) => texture.encode(words),
                None => {
                    words.resize(words.len() + 24, 0);
                    words.len() - 24
                }
            };
            let signs = (0..).zip(unit.is_less.into_iter().chain([unit.expands]));
            let signs = signs.map(|(bit, sign)| (sign as u32) << bit).sum();
            let previous = unit.previous as u32;
            words[start..start + 4].copy_from_slice(&[
                unit.index as u32,
                operation,
                previous,
                signs,
            ]);
            words[start + 4..start + 8].copy_from_slice(&unit.matrix.map(f32::to_bits));
            places.push(start as u32);
        }
        places
    }
}

impl Shader<'_> {
    /// The textures that are needed, with copies of those that cannot be read where
    /// they are
    pub(super) fn describe(
        r: &Registers,
        used: &[Range<usize>],
        memory: &mut Memory,
    ) -> Result<[Option<Description>; 4], Refused> {
        let mut result = [const { None }; 4];
        for (unit, description) in result.iter_mut().enumerate() {
            if operation(r, unit).has_texture() {
                *description = Description::new(r, unit, used, memory)?;
            }
        }
        Ok(result)
    }

    pub(super) fn new(r: &Registers, descriptions: [Option<Description>; 4]) -> Shader<'static> {
        let mut unit = 0;
        let units = descriptions.map(|description| {
            let i = unit;
            unit += 1;
            let previous = r.get(0x1E78);
            Unit {
                index: i,
                operation: operation(r, i),
                texture: description.map(Description::texture),
                previous: match i {
                    2 => previous >> 16 & 1,
                    3 => (previous >> 20 & 3).min(2),
                    _ => 0,
                } as usize,
                // Taken as the number for the mapping that D3D and OpenGL both have
                expands: r.get(0x1E74) >> (i * 4) & 0xF == 1,
                is_less: [0, 1, 2, 3].map(|part| r.get(0x17F8) >> (i * 4 + part) & 1 != 0),
                matrix: [0, 4, 8, 12].map(|part| r.float(0x1B28 + i * 0x40 + part)),
            }
        });
        // Bits 8, 12 and 16 of the number of stages are not known. With them or
        // without, each stage has constants of its own here.
        let count = (r.get(0x1E60) & 0xF).clamp(1, 8) as usize;
        let stages = (0..count)
            .map(|i| i * 4)
            .map(|i| Stage {
                rgb: Input::four(r.get(0xAC0 + i)),
                alpha: Input::four(r.get(0x260 + i)),
                rgb_results: Results::new(r.get(0x1E40 + i)),
                alpha_results: Results::new(r.get(0xAA0 + i) & !(3 << 12)),
                constants: [color(r.get(0xA60 + i)), color(r.get(0xA80 + i))],
            })
            .collect();
        let [a, b, c, d] = Input::four(r.get(0x288));
        let [e, f, g, _] = Input::four(r.get(0x28C));
        let fog = r.get(0x2A8).to_le_bytes().map(|v| v as f32 / 255.0);
        Shader {
            units: units
                .into_iter()
                .filter(|unit| unit.operation != Operation::Nothing)
                .collect(),
            stages,
            last: [a, b, c, d, e, f, g],
            limits_sum: r.get(0x28C) & 0x80 != 0,
            uses_sum: [a, b, c, d, e, f].iter().any(|input| input.register == SUM),
            uses_product: [a, b, c, d].iter().any(|input| input.register == PRODUCT),
            last_constants: [color(r.get(0x1E20)), color(r.get(0x1E24))],
            fog_color: fog,
            fog: r.on(0x2A4).then(|| Fog {
                mode: r.get(0x29C),
                k: [r.float(0x9C0), r.float(0x9C4)],
            }),
        }
    }

    /// Whether a pixel can be left out, or get another depth
    pub(super) fn can_discard(&self) -> bool {
        self.units
            .iter()
            .any(|unit| matches!(unit.operation, Operation::Cull | Operation::DotDepth))
    }

    /// Color of a pixel and its depth if a texture gives one, or none if it is left out
    pub(super) fn run(
        &self,
        numbers: &Numbers,
        shape: &Shape,
        blocks: &mut Blocks,
    ) -> Option<([f32; 4], Option<f32>)> {
        let w = 1.0 / numbers[0];
        let mut files: Files = [[0.0; 4]; 16];
        let limited = |i: usize| limit(numbers[i] * w, 0.0, 1.0);
        files[PRIMARY] = four(|i| limited(COLORS + i));
        files[SECONDARY] = four(|i| limited(COLORS + 4 + i));
        files[FOG] = self.fog_color;
        files[FOG][3] = self
            .fog
            .map_or(1.0, |fog| fog.factor(numbers[DISTANCE] * w));
        let depth = if self.units.is_empty() {
            None
        } else {
            self.textures(numbers, w, shape, &mut files, blocks)?
        };
        files[SPARE_0][3] = files[TEXTURE_0][3];
        for stage in &self.stages {
            stage.run(&mut files);
        }

        files[CONSTANT_0] = self.last_constants[0];
        files[CONSTANT_1] = self.last_constants[1];
        let [a, b, c, d, e, f, g] = self.last;
        if self.uses_sum {
            let most = if self.limits_sum { 1.0 } else { 2.0 };
            for i in 0..3 {
                let part = |register: usize| limit(files[register][i], 0.0, 1.0);
                files[SUM][i] = (part(SPARE_0) + part(SECONDARY)).min(most);
            }
        }
        if self.uses_product {
            let (e, f) = (e.rgb(&files), f.rgb(&files));
            files[PRODUCT][..3].copy_from_slice(&[e[0] * f[0], e[1] * f[1], e[2] * f[2]]);
        }
        let (a, b, c, d) = (a.rgb(&files), b.rgb(&files), c.rgb(&files), d.rgb(&files));
        let part = |i: usize| {
            let v = a[i] * b[i] + (1.0 - a[i]) * c[i] + d[i];
            limit(v, 0.0, 1.0)
        };
        let alpha = limit(g.single(&files), 0.0, 1.0);
        Some(([part(0), part(1), part(2), alpha], depth))
    }

    /// Run the stages of the textures. None if the pixel is left out, or a new depth if
    /// there is one.
    fn textures(
        &self,
        numbers: &Numbers,
        w: f32,
        shape: &Shape,
        files: &mut Files,
        blocks: &mut Blocks,
    ) -> Option<Option<f32>> {
        let mut depth = None;
        let mut results = [(Kind::Nothing, [0.0f32; 4]); 4];
        let mut dots = [0.0; 4];
        for unit in &self.units {
            let i = unit.index;
            let at = TEXTURES + i * 4;
            let numbers_of = |from: &Numbers| four(|i| from[at + i]);
            let raw = numbers_of(numbers);
            let coordinates = four(|i| raw[i] * w);
            let changes = [numbers_of(&shape.dx), numbers_of(&shape.dy)];
            // The changes of a coordinate that is divided by another
            let steps = |at: [f32; 3], below: f32, change_below: [f32; 2]| {
                let mut steps = [[0.0; 3]; 2];
                for (way, step) in steps.iter_mut().enumerate() {
                    for (part, v) in step.iter_mut().enumerate() {
                        *v = (changes[way][part] - at[part] * change_below[way]) / below;
                    }
                }
                steps
            };
            let previous = results[unit.previous];
            if matches!(
                unit.operation,
                Operation::Dot | Operation::DotTexture | Operation::DotDepth
            ) {
                dots[i] = dot(coordinates, previous, unit.expands);
            }
            let color = match unit.operation {
                Operation::PassThrough => coordinates.map(|v| limit(v, 0.0, 1.0)),
                Operation::Cull => {
                    let passes = |part: usize| (coordinates[part] < 0.0) == unit.is_less[part];
                    if !(0..4).all(passes) {
                        return None;
                    }
                    continue;
                }
                Operation::Dot => continue,
                Operation::DotDepth => {
                    let above = if i > 0 { dots[i - 1] } else { 0.0 };
                    depth = Some(above / dots[i]);
                    continue;
                }
                _ => {
                    let Some(texture) = &unit.texture else {
                        continue;
                    };
                    let still = [[0.0; 3]; 2];
                    // TODO: the size of the pixel for coordinates from other stages,
                    // which read the largest level now
                    match unit.operation {
                        Operation::Offset => {
                            if previous.0 != Kind::Steps {
                                continue;
                            }
                            let ([ds, dt, ..], m) = (previous.1, unit.matrix);
                            let [s, t, r, _] = coordinates;
                            let below = [shape.dx[0], shape.dy[0]];
                            let steps = steps([s, t, r], numbers[0], below);
                            let s = s + m[0] * ds + m[2] * dt;
                            let t = t + m[1] * ds + m[3] * dt;
                            texture.sample([s, t, r], steps, blocks)
                        }
                        Operation::DotTexture => {
                            let s = if i > 0 { dots[i - 1] } else { 0.0 };
                            texture.sample([s, dots[i], 0.0], still, blocks)
                        }
                        Operation::AlphaRed => {
                            texture.sample([previous.1[3], previous.1[0], 0.0], still, blocks)
                        }
                        Operation::GreenBlue => {
                            texture.sample([previous.1[1], previous.1[2], 0.0], still, blocks)
                        }
                        _ if texture.is_cube() => {
                            let first = |v: [f32; 4]| [v[0], v[1], v[2]];
                            texture.sample_cube(first(raw), changes.map(first), blocks)
                        }
                        _ => {
                            let q = raw[3];
                            let at = [raw[0] / q, raw[1] / q, raw[2] / q];
                            let below = [changes[0][3], changes[1][3]];
                            texture.sample(at, steps(at, q, below), blocks)
                        }
                    }
                }
            };
            let kind = unit.texture.as_ref().map_or(Kind::Color, Texture::kind);
            results[i] = (kind, color);
            // Numbers for other stages are no color.
            if kind == Kind::Color {
                files[TEXTURE_0 + i] = color;
            }
        }
        Some(depth)
    }
}

/// The product of coordinates with what a stage has read
fn dot(coordinates: [f32; 4], (kind, v): (Kind, [f32; 4]), expands: bool) -> f32 {
    let [s, t, r, _] = coordinates;
    let third = match kind {
        Kind::HighLow => 1.0,
        Kind::SignedHighLow => (1.0 - v[0] * v[0] - v[1] * v[1]).max(0.0).sqrt(),
        _ => v[2],
    };
    let v = [v[0], v[1], third];
    let v = if expands && kind == Kind::Color {
        v.map(|v| 2.0 * v - 1.0)
    } else {
        v
    };
    s * v[0] + t * v[1] + r * v[2]
}
