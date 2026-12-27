//! TMU: texture coordinates, level of detail, texel lookup and the texture
//! combine unit

use super::render::{combine, dither4, Argb, Combine};
use std::sync::Arc;

// textureMode
const PERSPECTIVE: u32 = 1;
const MIN_BILINEAR: u32 = 1 << 1;
const MAG_BILINEAR: u32 = 1 << 2;
const CLAMP_NEGATIVE_W: u32 = 1 << 3;
const LOD_DITHER: u32 = 1 << 4;
const NCC_TABLE_1: u32 = 1 << 5;
const CLAMP_S: u32 = 1 << 6;
const CLAMP_T: u32 = 1 << 7;
const TRILINEAR: u32 = 1 << 30;
const SEQUENTIAL_8: u32 = 1 << 31;

// tLOD
const LOD_ODD: u32 = 1 << 18;
const LOD_SPLIT: u32 = 1 << 19;
const S_IS_WIDER: u32 = 1 << 20;
const LOD_ZERO_FRACTION: u32 = 1 << 23;
const MULTI_BASE: u32 = 1 << 24;
const SWIZZLE: u32 = 1 << 25;
const SWAP: u32 = 1 << 26;

/// Smallest level of detail: one texel
const LAST_LEVEL: usize = 8;

/// Registers of one TMU, by the names of the manual
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Registers {
    pub texture_mode: u32,
    pub lod: u32,
    pub detail: u32,
    pub base: [u32; 4],
    pub init: [u32; 2],
    pub ncc: [[u32; 12]; 2],
}

impl Registers {
    /// Colors of the 256 values of the low byte of a texel. All formats with
    /// 8 bits per texel, and those with 8 bits of alpha above, use them.
    pub fn colors(&self, palette: &[u32; 256]) -> [Argb; 256] {
        let table = usize::from(self.texture_mode & NCC_TABLE_1 != 0);
        std::array::from_fn(|index| {
            let value = index as i32;
            match self.format() {
                0 | 8 => {
                    let (r, g, b) = (value >> 5, value >> 2 & 7, value & 3);
                    let three = |v: i32| v << 5 | v << 2 | v >> 1;
                    [255, three(r), three(g), b * 0x55]
                }
                1 | 9 => decompress(&self.ncc[table], index),
                2 => [value; 4],
                4 => {
                    let i = (value & 15) * 17;
                    [(value >> 4) * 17, i, i, i]
                }
                5 | 14 => {
                    let [_, r, g, b] = palette[index].to_be_bytes().map(i32::from);
                    [255, r, g, b]
                }
                6 => {
                    // Four values of 6 bits
                    let color = palette[index];
                    let six = |shift: u32| {
                        let v = (color >> shift & 63) as i32;
                        v << 2 | v >> 4
                    };
                    [six(18), six(12), six(6), six(0)]
                }
                _ => [255, value, value, value],
            }
        })
    }

    pub fn format(&self) -> u32 {
        self.texture_mode >> 8 & 15
    }

    fn texel_bytes(&self) -> u32 {
        1 + u32::from(self.format() >= 8)
    }

    /// Width and height of a level in texels
    fn size(&self, level: usize) -> (u32, u32) {
        let aspect = self.lod >> 21 & 3;
        let long = 256u32 >> level;
        let short = (long >> aspect).max(1);
        if self.lod & S_IS_WIDER != 0 {
            (long, short)
        } else {
            (short, long)
        }
    }

    /// Whether this TMU has the level: of a split texture it has every second
    fn has_level(&self, level: usize) -> bool {
        self.lod & LOD_SPLIT == 0 || (level & 1 == 1) == (self.lod & LOD_ODD != 0)
    }

    /// Byte addresses of the levels in texture memory
    pub fn levels(&self) -> [u32; LAST_LEVEL + 1] {
        let base = |index: usize| (self.base[index] & 0x7_FFFF) << 3;
        let mut address = base(0);
        std::array::from_fn(|level| {
            if self.lod & MULTI_BASE != 0 && (1..=3).contains(&level) {
                address = base(level);
            }
            let start = address;
            if self.has_level(level) {
                let (width, height) = self.size(level);
                // A level takes at least four texels
                address = address.wrapping_add((width * height).max(4) * self.texel_bytes());
            }
            start
        })
    }

    /// Store a 32-bit write to the texture port
    pub fn download(&self, memory: &mut [u8], offset: u32, value: u32) {
        let level = (offset >> 17 & 15) as usize;
        if level > LAST_LEVEL {
            return;
        }
        let value = reorder(value, self.lod & SWIZZLE != 0, self.lod & SWAP != 0);
        let (width, _) = self.size(level);
        let bytes = self.texel_bytes();
        let t = offset >> 9 & 0xFF;
        let s = match bytes {
            2 => offset >> 1 & 0xFE,
            _ if self.texture_mode & SEQUENTIAL_8 != 0 => offset & 0xFC,
            _ => offset >> 1 & 0xFC,
        };
        let address = self.levels()[level].wrapping_add((t * width + s) * bytes) as usize;
        let count = (width * bytes).min(4) as usize;
        let mask = memory.len() - 1;
        for (index, byte) in value.to_le_bytes().into_iter().take(count).enumerate() {
            memory[(address + index) & mask] = byte;
        }
    }
}

/// Reverse the bytes, then exchange the halves, of data from the CPU
pub(super) fn reorder(value: u32, swizzle: bool, swap: bool) -> u32 {
    let value = if swizzle { value.swap_bytes() } else { value };
    if swap {
        value.rotate_left(16)
    } else {
        value
    }
}

/// Color of a texel in narrow channel compression: 4 bits Y, 2 I and 2 Q
fn decompress(table: &[u32; 12], texel: usize) -> Argb {
    let y = (table[texel >> 6] >> ((texel >> 4 & 3) * 8) & 0xFF) as i32;
    let i = table[4 + (texel >> 2 & 3)];
    let q = table[8 + (texel & 3)];
    // Nine bits with sign
    let part = |value: u32, shift: u32| ((value >> shift) << 23) as i32 >> 23;
    let channel = |shift| (y + part(i, shift) + part(q, shift)).clamp(0, 255);
    [255, channel(18), channel(9), channel(0)]
}

/// What a triangle needs to know about one TMU
#[derive(Clone)]
pub(super) struct Sampler {
    mode: u32,
    format: u32,
    colors: Arc<[Argb; 256]>,
    levels: [u32; LAST_LEVEL + 1],
    width_mask: [i32; LAST_LEVEL + 1],
    height_mask: [i32; LAST_LEVEL + 1],
    /// Limits and bias in 1/256
    lod_min: i32,
    lod_max: i32,
    lod_bias: i32,
    split: Option<usize>,
    zero_fraction: bool,
    detail_max: i32,
    detail_bias: i32,
    detail_scale: u32,
    /// Filters of the color, minification and magnification
    bilinear: [bool; 2],
    /// Filters of alpha when they are separate
    alpha_bilinear: Option<[bool; 2]>,
    color: Combine,
    alpha: Combine,
    /// Identification that the TMU sends instead of texels
    config: Option<u32>,
}

impl Sampler {
    pub fn new(registers: &Registers, colors: Arc<[Argb; 256]>, config: u32) -> Self {
        let mode = registers.texture_mode;
        let lod = registers.lod;
        let detail = registers.detail;
        let size = |level| registers.size(level);
        let separate = detail & 1 << 21 != 0;
        let bit = |shift: u32| detail >> shift & 1 != 0;
        Self {
            mode,
            format: registers.format(),
            colors,
            levels: registers.levels(),
            width_mask: std::array::from_fn(|level| size(level).0 as i32 - 1),
            height_mask: std::array::from_fn(|level| size(level).1 as i32 - 1),
            lod_min: ((lod & 63) << 6) as i32,
            lod_max: ((lod >> 6 & 63) << 6).min(8 << 8) as i32,
            lod_bias: ((lod >> 12 & 63) << 26) as i32 >> 20,
            split: (lod & LOD_SPLIT != 0).then_some(usize::from(lod & LOD_ODD != 0)),
            zero_fraction: lod & LOD_ZERO_FRACTION != 0,
            detail_max: (detail & 0xFF) as i32,
            detail_bias: ((detail >> 8 & 63) << 26) as i32 >> 26,
            detail_scale: detail >> 14 & 7,
            bilinear: if separate {
                [bit(17), bit(18)]
            } else {
                [mode & MIN_BILINEAR != 0, mode & MAG_BILINEAR != 0]
            },
            alpha_bilinear: separate.then(|| [bit(19), bit(20)]),
            color: Combine::new(mode >> 12),
            alpha: Combine::new(mode >> 21),
            config: (registers.init[1] & 1 << 18 != 0).then_some(config),
        }
    }

    /// Level of detail of a triangle where W is 1, in 1/256: the logarithm
    /// of the texels per pixel. The gradients have 32 fraction bits.
    pub fn base_lod(&self, gradients: [i64; 4]) -> i32 {
        let [sx, tx, sy, ty] = gradients.map(|value| value as f64 / 4_294_967_296.0);
        let square = (sx * sx + tx * tx).max(sy * sy + ty * ty);
        if square <= 0.0 {
            return i32::MIN / 2;
        }
        (square.log2() * 128.0) as i32
    }

    /// The color for the next unit. S, T and W have 32 fraction bits.
    #[allow(clippy::too_many_arguments)]
    pub fn sample(
        &self,
        memory: &[u8],
        (s, t, w): (i64, i64, i64),
        base_lod: i32,
        (x, y): (i32, i32),
        other: Argb,
    ) -> Argb {
        if let Some(config) = self.config {
            return config.to_be_bytes().map(i32::from);
        }
        // Coordinates in texels of the largest level, 16 fraction bits
        let (mut s, mut t, mut lod) = (s >> 16, t >> 16, base_lod);
        if self.mode & PERSPECTIVE != 0 {
            let w = w as f32;
            let scale = 65536.0 / w;
            // The casts limit what does not fit
            s = ((s as f32) * 65536.0 * scale) as i32 as i64;
            t = ((t as f32) * 65536.0 * scale) as i32 as i64;
            lod = lod.saturating_add(32 * 256 - log2(w));
            if w == 0.0 {
                (s, t) = (0, 0);
            }
        }
        if w < 0 && self.mode & CLAMP_NEGATIVE_W != 0 {
            (s, t) = (0, 0);
        }
        if self.mode & LOD_DITHER != 0 {
            lod = lod.saturating_add((dither4(x, y) >> 2) << 6);
        }
        lod = lod.saturating_add(self.lod_bias);
        let magnified = lod < self.lod_min;
        let lod = lod.max(self.lod_min).min(self.lod_max);
        let whole = (lod >> 8) as usize;
        let level = match self.split {
            Some(odd) if whole & 1 != odd => (whole + 1).min(LAST_LEVEL),
            _ => whole,
        };

        let (s, t) = (s as i32, t as i32);
        let filter = usize::from(magnified);
        let mut local = self.fetch(memory, level, s, t, self.bilinear[filter]);
        if let Some(alpha) = self.alpha_bilinear {
            if alpha[filter] != self.bilinear[filter] {
                local[0] = self.fetch(memory, level, s, t, alpha[filter])[0];
            }
        }

        let fraction = if self.zero_fraction { 0 } else { lod & 0xFF };
        let detail = if self.detail_bias <= whole as i32 {
            0
        } else {
            (((self.detail_bias << 8) - lod) << self.detail_scale >> 8).min(self.detail_max)
        };
        // For trilinear filtering the TMUs of even and odd levels change
        // roles from level to level
        let reverse = self.mode & TRILINEAR != 0 && whole & 1 == 1;
        let run = |unit: &Combine, index: usize| {
            let factor = match unit.select {
                1 => local[index],
                2 => other[0],
                3 => local[0],
                4 => detail,
                5 => fraction,
                _ => 0,
            };
            combine(unit, other[index], local[index], local[0], factor, reverse)
        };
        [
            run(&self.alpha, 0),
            run(&self.color, 1),
            run(&self.color, 2),
            run(&self.color, 3),
        ]
    }

    #[inline]
    fn fetch(&self, memory: &[u8], level: usize, s: i32, t: i32, bilinear: bool) -> Argb {
        let (s, t) = (s >> level, t >> level);
        if !bilinear {
            return self.texel(memory, level, s >> 16, t >> 16);
        }
        // Samples lie in the middle of a texel
        let (s, t) = (s.wrapping_sub(0x8000), t.wrapping_sub(0x8000));
        let (left, top) = (s >> 16, t >> 16);
        let (fs, ft) = (s >> 12 & 15, t >> 12 & 15);
        let a = self.texel(memory, level, left, top);
        let b = self.texel(memory, level, left + 1, top);
        let c = self.texel(memory, level, left, top + 1);
        let d = self.texel(memory, level, left + 1, top + 1);
        let weights = [
            (16 - fs) * (16 - ft),
            fs * (16 - ft),
            (16 - fs) * ft,
            fs * ft,
        ];
        std::array::from_fn(|i| {
            (a[i] * weights[0] + b[i] * weights[1] + c[i] * weights[2] + d[i] * weights[3]) >> 8
        })
    }

    #[inline]
    fn texel(&self, memory: &[u8], level: usize, s: i32, t: i32) -> Argb {
        let (last_s, last_t) = (self.width_mask[level], self.height_mask[level]);
        let s = if self.mode & CLAMP_S != 0 {
            s.clamp(0, last_s)
        } else {
            s & last_s
        };
        let t = if self.mode & CLAMP_T != 0 {
            t.clamp(0, last_t)
        } else {
            t & last_t
        };
        let index = (t * (last_s + 1) + s) as usize;
        let mask = memory.len() - 1;
        let base = self.levels[level] as usize;
        if self.format < 8 {
            return self.colors[usize::from(memory[(base + index) & mask])];
        }
        let address = (base + index * 2) & mask & !1;
        let low = memory[address];
        let high = i32::from(memory[address | 1]);
        let value = i32::from(low) | high << 8;
        let five = |v: i32| (v & 31) << 3 | (v & 31) >> 2;
        match self.format {
            10 => {
                let green = value >> 5 & 63;
                [255, five(value >> 11), green << 2 | green >> 4, five(value)]
            }
            11 => {
                let alpha = -(value >> 15) & 255;
                [alpha, five(value >> 10), five(value >> 5), five(value)]
            }
            12 => [value >> 12, value >> 8 & 15, value >> 4 & 15, value & 15].map(|v| v * 17),
            _ => {
                let [_, r, g, b] = self.colors[usize::from(low)];
                [high, r, g, b]
            }
        }
    }
}

/// Logarithm to base 2, in 1/256, close enough for a level of detail
fn log2(value: f32) -> i32 {
    let bits = value.abs().to_bits();
    let exponent = (bits >> 23) as i32 - 127;
    let m = f32::from_bits(bits & 0x7F_FFFF | 0x3F80_0000) - 1.0;
    exponent * 256 + ((m + 0.3466 * m * (1.0 - m)) * 256.0) as i32
}
