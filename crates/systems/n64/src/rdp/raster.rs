//! RDP rasterizer: span setup, coverage, attribute interpolation,
//! texturing, colour combiner, depth test, blender, dither and
//! framebuffer access.
//!
//! Sequential port of parallel-rdp (Copyright (c) 2020 Themaister, MIT
//! licence): `span_setup.comp`, `shading.h`, `interpolation.h`,
//! `perspective.h`, `clamping.h`, `coverage.h`, `combiner.h`, `dither.h`,
//! `noise.h`, `blender.h`, `depth_test.h`, `z_encode.h` and
//! `memory_interfacing.h`, plus the per-primitive setup from
//! `Renderer::draw_shaded_primitive` (`rdp_renderer.cpp`).

use super::texture::{self, SampleMode, TileInfo};
use super::*;
use batch::Batch;

mod batch;
#[cfg(test)]
mod fuzz;
#[cfg(feature = "gpu")]
pub(crate) mod sharp;

static BLENDER_LUT: &[u8; 0x8000] = include_bytes!("blender_lut.dat");

const PERSPECTIVE_TABLE: [(i32, i32); 64] = [
    (0x4000, -252 * 4),
    (0x3f04, -244 * 4),
    (0x3e10, -238 * 4),
    (0x3d22, -230 * 4),
    (0x3c3c, -223 * 4),
    (0x3b5d, -218 * 4),
    (0x3a83, -210 * 4),
    (0x39b1, -205 * 4),
    (0x38e4, -200 * 4),
    (0x381c, -194 * 4),
    (0x375a, -189 * 4),
    (0x369d, -184 * 4),
    (0x35e5, -179 * 4),
    (0x3532, -175 * 4),
    (0x3483, -170 * 4),
    (0x33d9, -166 * 4),
    (0x3333, -162 * 4),
    (0x3291, -157 * 4),
    (0x31f4, -155 * 4),
    (0x3159, -150 * 4),
    (0x30c3, -147 * 4),
    (0x3030, -143 * 4),
    (0x2fa1, -140 * 4),
    (0x2f15, -137 * 4),
    (0x2e8c, -134 * 4),
    (0x2e06, -131 * 4),
    (0x2d83, -128 * 4),
    (0x2d03, -125 * 4),
    (0x2c86, -123 * 4),
    (0x2c0b, -120 * 4),
    (0x2b93, -117 * 4),
    (0x2b1e, -115 * 4),
    (0x2aab, -113 * 4),
    (0x2a3a, -110 * 4),
    (0x29cc, -108 * 4),
    (0x2960, -106 * 4),
    (0x28f6, -104 * 4),
    (0x288e, -102 * 4),
    (0x2828, -100 * 4),
    (0x27c4, -98 * 4),
    (0x2762, -96 * 4),
    (0x2702, -94 * 4),
    (0x26a4, -92 * 4),
    (0x2648, -91 * 4),
    (0x25ed, -89 * 4),
    (0x2594, -87 * 4),
    (0x253d, -86 * 4),
    (0x24e7, -85 * 4),
    (0x2492, -83 * 4),
    (0x243f, -81 * 4),
    (0x23ee, -80 * 4),
    (0x239e, -79 * 4),
    (0x234f, -77 * 4),
    (0x2302, -76 * 4),
    (0x22b6, -74 * 4),
    (0x226c, -74 * 4),
    (0x2222, -72 * 4),
    (0x21da, -71 * 4),
    (0x2193, -70 * 4),
    (0x214d, -69 * 4),
    (0x2108, -67 * 4),
    (0x20c5, -67 * 4),
    (0x2082, -65 * 4),
    (0x2041, -65 * 4),
];

const DITHER_MATRICES: [[i32; 16]; 2] = [
    [0, 6, 1, 7, 4, 2, 5, 3, 3, 5, 2, 4, 7, 1, 6, 0],
    [0, 4, 1, 5, 4, 0, 5, 1, 3, 7, 2, 6, 7, 3, 6, 2],
];

// Combiner selector values (hardware encoding).
const RGB_MULADD_COMBINED: u8 = 0;
const RGB_MULADD_TEXEL0: u8 = 1;
const RGB_MULADD_TEXEL1: u8 = 2;
const RGB_MULADD_SHADE: u8 = 4;
const RGB_MULADD_ONE: u8 = 6;
const RGB_MULADD_NOISE: u8 = 7;
const RGB_MULSUB_KEY_CENTER: u8 = 6;
const RGB_MULSUB_K4: u8 = 7;
const RGB_MUL_COMBINED_ALPHA: u8 = 7;
const RGB_MUL_TEXEL0_ALPHA: u8 = 8;
const RGB_MUL_TEXEL1_ALPHA: u8 = 9;
const RGB_MUL_PRIM_ALPHA: u8 = 10;
const RGB_MUL_SHADE_ALPHA: u8 = 11;
const RGB_MUL_ENV_ALPHA: u8 = 12;
const RGB_MUL_LOD_FRAC: u8 = 13;
const RGB_MUL_PRIM_LOD_FRAC: u8 = 14;
const RGB_MUL_K5: u8 = 15;
const RGB_MUL_KEY_SCALE: u8 = 6;
const ALPHA_ONE: u8 = 6;
const ALPHA_MUL_LOD_FRAC: u8 = 0;
const ALPHA_MUL_PRIM_LOD_FRAC: u8 = 6;
/// "Zero" after normalisation.
const ZERO: u8 = 0xFF;

/// Per-scanline span coefficients (parallel-rdp `SpanSetup`).
#[derive(Clone, Copy, Default)]
struct SpanSetup {
    rgba: [i32; 4],
    stzw: [i32; 4],
    xleft: [i32; 4],
    xright: [i32; 4],
    interpolation_base_x: i32,
    start_x: i32,
    end_x: i32,
    lodlength: i32,
    valid_line: bool,
}

/// Constant combiner inputs for one cycle (u8x4 each).
#[derive(Clone, Copy, Default)]
struct ConstantInputs {
    muladd: [i32; 4],
    mulsub: [i32; 4],
    mul: [i32; 4],
    add: [i32; 4],
}

/// Per-primitive derived state (parallel-rdp `DerivedSetup` plus the
/// normalised static state).
struct Prim {
    flags: u32,
    dither: u8,
    combiner: [CombinerInputs; 2],
    constants: [ConstantInputs; 2],
    db_flags: u32,
    coverage_mode: u8,
    z_mode: u8,
    blend_modes: [[u8; 4]; 2],
    fog_color: [i32; 4],
    blend_color: [i32; 4],
    fill_color: u32,
    dz: i32,
    dz_compressed: i32,
    min_lod: i32,
    factors: [i32; 4],
    uses_texel0: bool,
    uses_texel1: bool,
    uses_pipelined_texel1: bool,
    uses_lod: bool,
    need_noise: bool,
    need_noise_dual: bool,
}

impl Prim {
    /// The depth image is read or written.
    fn uses_depth(&self) -> bool {
        self.flags & (RAST_FILL | RAST_COPY) == 0
            && self.db_flags & (DB_DEPTH_TEST | DB_DEPTH_UPDATE) != 0
    }
}

/// Framebuffer description for one primitive.
#[derive(Clone, Copy)]
struct Fb {
    fmt: FbFormat,
    addr_index: u32,
    depth_index: u32,
    width: u32,
    alias: bool,
    /// The depth buffer is read (depth test in 1/2-cycle mode). Otherwise
    /// the memory depth is never used, and the RDP must not touch it (the
    /// threaded RDP only fences the pages that a draw really accesses).
    read_depth: bool,
    /// Copy-mode configuration (parallel-rdp `GlobalFBInfo`).
    fb_size: u32,
    dx_shift: i32,
    dx_mask: i32,
}

impl Fb {
    fn pixel_bytes(&self) -> usize {
        match self.fmt {
            FbFormat::I4 | FbFormat::I8 => 1,
            FbFormat::Rgba5551 | FbFormat::Ia88 => 2,
            FbFormat::Rgba8888 => 4,
        }
    }

    /// The images of a primitive are ordinary in the lines `first..=last`:
    /// inside RDRAM (they go on at its start otherwise), and not in the same
    /// place.
    fn is_ordinary(&self, prim: &Prim, (first, last): (i32, i32), rdram_len: usize) -> bool {
        let range = |start: u32, pixel_bytes: usize| {
            let at = |y: i32| (start as usize + self.width as usize * y as usize) * pixel_bytes;
            at(first)..at(last + 1)
        };
        let color = range(self.addr_index, self.pixel_bytes());
        let depth = range(self.depth_index, 2);
        let apart = color.end <= depth.start || depth.end <= color.start;
        color.end <= rdram_len
            && (!prim.uses_depth() || (depth.end <= rdram_len && apart && !self.alias))
    }
}

/// What drawing changes: RDRAM and its 9th bits.
struct Memory<'a> {
    rdram: &'a mut [u8],
    hidden: &'a mut HiddenRam,
}

/// Output of the shading stage for one pixel.
#[derive(Clone, Copy, Default)]
struct Shaded {
    combined: [i32; 4],
    z_dith: i32,
    coverage_count: i32,
    shade_alpha: i32,
}

enum PixelKind {
    Fill,
    Copy(u32),
    Blend(Shaded),
}

/// Colour and depth of the current pixel, loaded from RDRAM.
struct PixelMem {
    color: [i32; 4],
    color_dirty: bool,
    depth: i32,
    dz: i32,
    depth_dirty: bool,
    color_index: u32,
}

/// Sixteen bits of noise for a place in a picture (parallel-rdp `noise.h`).
#[inline(always)]
pub(crate) fn noise(x: u32, y: u32, number: u32) -> u32 {
    const P: u32 = 1103515245;
    let mut s = [x, y, number];
    for _ in 0..3 {
        let yzx = [s[1], s[2], s[0]];
        s = [0, 1, 2].map(|i| ((s[i] >> 8) ^ yzx[i]).wrapping_mul(P));
    }
    s[0] >> 16
}

/// Noise generator state.
#[derive(Default)]
struct Noise(u32);

impl Noise {
    fn reseed(&mut self, x: u32, y: u32, prim: u32) {
        self.0 = noise(x, y, prim);
    }
    fn combiner(&self) -> i32 {
        (((self.0 & 7) << 6) | 0x20) as i32
    }
    fn dither_alpha(&self) -> i32 {
        (self.0 & 7) as i32
    }
    fn dither_color(&self) -> i32 {
        (self.0 & 0x1FF) as i32
    }
    fn blend_threshold(&self) -> i32 {
        (self.0 & 0xFF) as i32
    }
}

fn combiner_accesses_texel0(c: &CombinerInputs) -> bool {
    c.rgb[0] == 1
        || c.rgb[1] == 1
        || c.rgb[2] == 1
        || c.rgb[3] == 1
        || c.rgb[2] == RGB_MUL_TEXEL0_ALPHA
        || c.alpha[0] == 1
        || c.alpha[1] == 1
        || c.alpha[2] == 1
        || c.alpha[3] == 1
}

fn combiner_accesses_texel1(c: &CombinerInputs) -> bool {
    c.rgb[0] == 2
        || c.rgb[1] == 2
        || c.rgb[2] == 2
        || c.rgb[3] == 2
        || c.rgb[2] == RGB_MUL_TEXEL1_ALPHA
        || c.alpha[0] == 2
        || c.alpha[1] == 2
        || c.alpha[2] == 2
        || c.alpha[3] == 2
}

fn combiner_accesses_lod_frac(c: &CombinerInputs) -> bool {
    c.rgb[2] == RGB_MUL_LOD_FRAC || c.alpha[2] == ALPHA_MUL_LOD_FRAC
}

/// Map selectors that read constants or nothing to the normalised form
/// used by the per-pixel combiner (parallel-rdp `normalize_combiner`).
/// Constant inputs stay as-is (they read from [`ConstantInputs`]); invalid
/// selectors become [`ZERO`].
fn normalize(c: CombinerInputs) -> CombinerInputs {
    let muladd = match c.rgb[0] {
        0..=7 => c.rgb[0],
        _ => ZERO,
    };
    let mulsub = match c.rgb[1] {
        0..=7 => c.rgb[1],
        _ => ZERO,
    };
    let mul = match c.rgb[2] {
        0..=15 => c.rgb[2],
        _ => ZERO,
    };
    let add = c.rgb[3]; // 0..7, 7 = zero
    CombinerInputs {
        rgb: [muladd, mulsub, mul, if add == 7 { ZERO } else { add }],
        alpha: [
            if c.alpha[0] == 7 { ZERO } else { c.alpha[0] },
            if c.alpha[1] == 7 { ZERO } else { c.alpha[1] },
            if c.alpha[2] == 7 { ZERO } else { c.alpha[2] },
            if c.alpha[3] == 7 { ZERO } else { c.alpha[3] },
        ],
    }
}

fn rgba_bytes(c: u32) -> [i32; 4] {
    [
        (c >> 24) as i32 & 0xFF,
        (c >> 16) as i32 & 0xFF,
        (c >> 8) as i32 & 0xFF,
        c as i32 & 0xFF,
    ]
}

fn dz_compress(dz: i32) -> i32 {
    let mut v = 0;
    if dz & 0xFF00 != 0 {
        v |= 8;
    }
    if dz & 0xF0F0 != 0 {
        v |= 4;
    }
    if dz & 0xCCCC != 0 {
        v |= 2;
    }
    if dz & 0xAAAA != 0 {
        v |= 1;
    }
    v
}

fn normalize_dzpix(dz: i32) -> i32 {
    if dz >= 0x8000 {
        0x8000
    } else if dz == 0 {
        1
    } else {
        let bit = 31 - (dz as u32).leading_zeros();
        1 << (bit + 1)
    }
}

#[inline]
fn find_msb(v: i32) -> i32 {
    if v == 0 {
        -1
    } else if v > 0 {
        31 - v.leading_zeros() as i32
    } else {
        31 - (!v).leading_zeros() as i32
    }
}

#[inline]
fn clamp_9bit(c: i32) -> i32 {
    (sext(c.wrapping_sub(0x80), 9) + 0x80).clamp(0, 0xFF)
}

#[inline]
fn clamp_z(z: i32) -> i32 {
    let z = sext(z.wrapping_sub(1 << 17), 19) + (1 << 17);
    z.clamp(0, 0x3FFFF)
}

fn perspective_get_lut(w: i32) -> (i32, i32) {
    let shift = (14 - find_msb(w)).min(14);
    let normout = (w << shift) & 0x3FFF;
    let wnorm = normout & 0xFF;
    let (base, slope) = PERSPECTIVE_TABLE[(normout >> 8) as usize];
    (((slope * wnorm) >> 10) + base, shift)
}

/// s16 divided by s1.15 using the hardware's reciprocal LUT.
fn perspective_divide(stw: [i32; 3], overflow: &mut bool) -> (i32, i32) {
    let mut w = stw[2];
    let w_carry = w <= 0;
    w &= 0x7FFF;
    let (rcp, shift) = perspective_get_lut(w);
    let mut prod = [stw[0].wrapping_mul(rcp), stw[1].wrapping_mul(rcp)];
    let temp_mask = ((1i32 << 30) - 1) & (-((1i32 << 29) >> shift));
    let oob = [prod[0] & temp_mask, prod[1] & temp_mask];
    let mut temp;
    if shift != 14 {
        prod = [prod[0] >> (13 - shift), prod[1] >> (13 - shift)];
        temp = prod;
    } else {
        temp = [prod[0] << 1, prod[1] << 1];
    }
    for i in 0..2 {
        if oob[i] != temp_mask && oob[i] != 0 {
            temp[i] = if prod[i] & (1 << 29) == 0 {
                0x7FFF
            } else {
                -0x8000
            };
            *overflow = true;
        }
    }
    if w_carry {
        temp = [0x7FFF, 0x7FFF];
        *overflow = true;
    }
    (
        temp[0].clamp(-0x10000, 0xFFFF),
        temp[1].clamp(-0x10000, 0xFFFF),
    )
}

#[inline]
fn st_of(stw: [i32; 3], perspective: bool, overflow: &mut bool) -> (i32, i32) {
    if perspective {
        perspective_divide(stw, overflow)
    } else {
        (stw[0], stw[1])
    }
}

fn quantize_x(x: i32) -> i32 {
    let sticky = (x & 0xFFF != 0) as i32;
    (x >> 12) | sticky
}

fn compute_coverage(xleft: &[i32; 4], xright: &[i32; 4], x: i32) -> i32 {
    let xs = |o: i32| ((x << 3) + o) & 0xFFFF;
    let offs = [0, 4, 2, 6];
    let mut cov = 0;
    for (bit, &o) in offs.iter().enumerate() {
        let line01 = bit >> 1; // 0,0,1,1
        let v = xs(o);
        // Sub-lines 0/1 -> bits 0..3, sub-lines 2/3 -> bits 4..7.
        if !(v < xleft[line01] || v >= xright[line01]) {
            cov |= 1 << bit;
        }
        if !(v < xleft[line01 + 2] || v >= xright[line01 + 2]) {
            cov |= 1 << (bit + 4);
        }
    }
    cov
}

fn blend_coverage(coverage: i32, memory_coverage: i32, blend_en: bool, mode: u8) -> i32 {
    match mode {
        0 => {
            if blend_en {
                (memory_coverage + coverage).min(7)
            } else {
                (coverage - 1) & 7
            }
        }
        1 => (coverage + memory_coverage) & 7,
        2 => 7,
        _ => memory_coverage,
    }
}

fn z_decompress(z: i32) -> i32 {
    let exponent = z >> 11;
    let mantissa = z & 0x7FF;
    let shift = (6 - exponent).max(0);
    let base = 0x40000 - (0x40000 >> exponent);
    (mantissa << shift) + base
}

fn z_compress(z: i32) -> i32 {
    let inv_z = (0x3FFFF - z).max(1);
    let exponent = (17 - find_msb(inv_z)).clamp(0, 7);
    let shift = (6 - exponent).max(0);
    let mantissa = (z >> shift) & 0x7FF;
    (exponent << 11) + mantissa
}

fn rgb_dither(orig: [i32; 3], dith: i32) -> [i32; 3] {
    let mut out = [0; 3];
    for i in 0..3 {
        let d = (dith >> (3 * i)) & 7;
        let o = orig[i];
        let rgb = if o > 247 { 255 } else { (o & 0xF8) + 8 };
        let replace_sign = (d - (o & 7)) >> 31;
        out[i] = (o + ((rgb - o) & replace_sign)) & 0xFF;
    }
    out
}

fn dither_coefficients(
    x: i32,
    y: i32,
    mode_rgb: i32,
    mode_alpha: i32,
    noise: &Noise,
) -> (i32, i32) {
    const SPLAT: i32 = 1 | (1 << 3) | (1 << 6);
    let idx = ((y & 3) * 4 + (x & 3)) as usize;
    let rgb = if mode_rgb < 2 {
        DITHER_MATRICES[mode_rgb as usize][idx] * SPLAT
    } else if mode_rgb == 2 {
        noise.dither_color()
    } else {
        0
    };
    let alpha = if mode_alpha == 3 {
        0
    } else if mode_alpha == 2 {
        noise.dither_alpha()
    } else {
        let a = if mode_rgb >= 2 {
            DITHER_MATRICES[(mode_rgb & 1) as usize][idx]
        } else {
            rgb & 7
        };
        if mode_alpha == 1 {
            !a & 7
        } else {
            a
        }
    };
    (rgb, alpha)
}

#[inline]
fn special_expand(v: i32) -> i32 {
    sext(v - 0x80, 9) + 0x80
}

fn combiner_equation(a: [i32; 4], b: [i32; 4], c: [i32; 4], d: [i32; 4]) -> [i32; 4] {
    [0, 1, 2, 3].map(|i| {
        let cc = sext(c[i], 9);
        let color = (special_expand(a[i]) - special_expand(b[i])) * cc + 0x80;
        (color >> 8) + special_expand(d[i])
    })
}

/// Inputs to one combiner cycle.
struct CombIn {
    k: ConstantInputs,
    shade: [i32; 4],
    combined: [i32; 4],
    texel0: [i32; 4],
    texel1: [i32; 4],
    lod_frac: i32,
    noise: i32,
}

fn sel_alpha_addsub(i: &CombIn, s: u8, konst: i32) -> i32 {
    match s {
        0 => i.combined[3],
        1 => i.texel0[3],
        2 => i.texel1[3],
        4 => i.shade[3],
        ALPHA_ONE => 0x100,
        ZERO => 0,
        _ => konst,
    }
}

fn combiner_inputs(i: &CombIn, rgb: [u8; 4], alpha: [u8; 4]) -> [[i32; 4]; 4] {
    let rgb3 = |v: [i32; 4]| [v[0], v[1], v[2]];
    let splat = |v: i32| [v, v, v];
    // A (muladd)
    let a_rgb = match rgb[0] {
        RGB_MULADD_COMBINED => rgb3(i.combined),
        RGB_MULADD_TEXEL0 => rgb3(i.texel0),
        RGB_MULADD_TEXEL1 => rgb3(i.texel1),
        RGB_MULADD_SHADE => rgb3(i.shade),
        RGB_MULADD_NOISE => splat(i.noise),
        RGB_MULADD_ONE => splat(0x100),
        ZERO => splat(0),
        _ => rgb3(i.k.muladd),
    };
    // B (mulsub)
    let b_rgb = match rgb[1] {
        0 => rgb3(i.combined),
        1 => rgb3(i.texel0),
        2 => rgb3(i.texel1),
        4 => rgb3(i.shade),
        RGB_MULSUB_K4 => splat((i.k.mulsub[1] << 8) | i.k.mulsub[2]),
        ZERO => splat(0),
        _ => rgb3(i.k.mulsub),
    };
    // C (mul)
    let c_rgb = match rgb[2] {
        0 => rgb3(i.combined),
        RGB_MUL_COMBINED_ALPHA => splat(i.combined[3]),
        1 => rgb3(i.texel0),
        2 => rgb3(i.texel1),
        4 => rgb3(i.shade),
        RGB_MUL_TEXEL0_ALPHA => splat(i.texel0[3]),
        RGB_MUL_TEXEL1_ALPHA => splat(i.texel1[3]),
        RGB_MUL_SHADE_ALPHA => splat(i.shade[3]),
        RGB_MUL_LOD_FRAC => splat(i.lod_frac),
        RGB_MUL_K5 => splat((i.k.mul[1] << 8) | i.k.mul[2]),
        ZERO => splat(0),
        _ => rgb3(i.k.mul),
    };
    // D (add)
    let d_rgb = match rgb[3] {
        0 => rgb3(i.combined),
        1 => rgb3(i.texel0),
        2 => rgb3(i.texel1),
        4 => rgb3(i.shade),
        6 => splat(0x100),
        ZERO => splat(0),
        _ => rgb3(i.k.add),
    };
    let a_a = sel_alpha_addsub(i, alpha[0], i.k.muladd[3]);
    let b_a = sel_alpha_addsub(i, alpha[1], i.k.mulsub[3]);
    let c_a = match alpha[2] {
        ALPHA_MUL_LOD_FRAC => i.lod_frac,
        1 => i.texel0[3],
        2 => i.texel1[3],
        4 => i.shade[3],
        ZERO => 0,
        _ => i.k.mul[3],
    };
    let d_a = sel_alpha_addsub(i, alpha[3], i.k.add[3]);
    let q = |v: [i32; 3], a: i32| [v[0], v[1], v[2], a];
    [q(a_rgb, a_a), q(b_rgb, b_a), q(c_rgb, c_a), q(d_rgb, d_a)]
}

#[allow(clippy::too_many_arguments)]
fn combiner_cycle0(
    i: &CombIn,
    c: &CombinerInputs,
    alpha_dith: i32,
    coverage: i32,
    cvg_times_alpha: bool,
    alpha_cvg_select: bool,
    alpha_test: bool,
    alpha_ref: &mut i32,
) -> [i32; 4] {
    let [a, b, cc, d] = combiner_inputs(i, c.rgb, c.alpha);
    let combined = combiner_equation(a, b, cc, d);
    if alpha_test {
        let clamped = clamp_9bit(combined[3]);
        let mut expanded = clamped + ((clamped + 1) >> 8);
        if alpha_cvg_select {
            expanded = if cvg_times_alpha {
                (expanded * coverage + 4) >> 3
            } else {
                coverage << 5
            };
        } else {
            expanded += alpha_dith;
        }
        *alpha_ref = expanded.clamp(0, 0xFF);
    } else {
        *alpha_ref = 0;
    }
    combined
}

/// `raw` receives the result before clamping, which the next pixel can read.
#[allow(clippy::too_many_arguments)]
fn combiner_cycle1(
    i: &CombIn,
    c: &CombinerInputs,
    alpha_dith: i32,
    coverage: &mut i32,
    cvg_times_alpha: bool,
    alpha_cvg_select: bool,
    raw: &mut [i32; 4],
) -> [i32; 4] {
    let [a, b, cc, d] = combiner_inputs(i, c.rgb, c.alpha);
    *raw = combiner_equation(a, b, cc, d);
    let mut combined = raw.map(clamp_9bit);
    let mut expanded = combined[3] + ((combined[3] + 1) >> 8);
    let modulated = if cvg_times_alpha {
        let m = (expanded * *coverage + 4) >> 3;
        *coverage = m >> 5;
        m
    } else {
        *coverage << 5
    };
    if alpha_cvg_select {
        expanded = modulated;
    } else {
        expanded += alpha_dith;
    }
    combined[3] = expanded.clamp(0, 0xFF);
    combined
}

struct BlendInputs {
    pixel: [i32; 4],
    memory: [i32; 4],
    fog: [i32; 4],
    blend: [i32; 4],
    shade_alpha: i32,
}

#[allow(clippy::too_many_arguments)]
fn blender(
    inp: &BlendInputs,
    modes: [u8; 4],
    force_blend: bool,
    blend_en: bool,
    color_on_coverage: bool,
    coverage_wrap: bool,
    blend_shift: (i32, i32),
    final_cycle: bool,
) -> [i32; 3] {
    let pick = |m: u8| -> [i32; 3] {
        let v = match m {
            0 => inp.pixel,
            1 => inp.memory,
            2 => inp.blend,
            _ => inp.fog,
        };
        [v[0], v[1], v[2]]
    };
    let rgb1 = pick(modes[2]);
    if final_cycle && color_on_coverage && !coverage_wrap {
        return rgb1;
    }
    let rgb0 = pick(modes[0]);
    if final_cycle && (!blend_en || (modes[1] == 0 && modes[3] == 0 && inp.pixel[3] == 0xFF)) {
        return rgb0;
    }
    let mut a0 = match modes[1] {
        0 => inp.pixel[3],
        1 => inp.fog[3],
        2 => inp.shade_alpha,
        _ => 0,
    };
    let mut a1 = match modes[3] {
        0 => !a0 & 0xFF,
        1 => inp.memory[3],
        2 => 0xFF,
        _ => 0,
    };
    a0 >>= 3;
    a1 >>= 3;
    if modes[3] == 1 {
        a0 = (a0 >> blend_shift.0) & 0x3C;
        a1 = (a1 >> blend_shift.1) | 3;
    }
    let blended = [0, 1, 2].map(|i| rgb0[i] * a0 + rgb1[i] * (a1 + 1));
    if !final_cycle || force_blend {
        blended.map(|v| (v >> 5) & 0xFF)
    } else {
        let blend_sum = (a0 >> 2) + (a1 >> 2) + 1;
        blended.map(|v| {
            let idx = ((blend_sum << 11) | ((v >> 2) & 0x7FF)) as usize;
            BLENDER_LUT[idx & 0x7FFF] as i32
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn depth_test(
    z: i32,
    dz: i32,
    dz_compressed: i32,
    current_depth: i32,
    current_dz: i32,
    coverage_count: &mut i32,
    current_coverage_count: i32,
    z_compare: bool,
    z_mode: u8,
    force_blend: bool,
    aa_enable: bool,
    blend_en: &mut bool,
    coverage_wrap: &mut bool,
    blend_shift: &mut (i32, i32),
) -> bool {
    if z_compare {
        let memory_z = z_decompress(current_depth);
        let mut memory_dz = 1 << current_dz;
        let precision_factor = (current_depth >> 11) & 0xF;
        let mut coplanar = false;
        *blend_shift = (
            (dz_compressed - current_dz).clamp(0, 4),
            (current_dz - dz_compressed).clamp(0, 4),
        );
        if precision_factor < 3 {
            if memory_dz != 0x8000 {
                memory_dz = (memory_dz << 1).max(16 >> precision_factor);
            } else {
                coplanar = true;
                memory_dz = 0xFFFF;
            }
        }
        let cdz = dz | memory_dz;
        let mut combined_dz = if cdz != 0 { 1 << find_msb(cdz) } else { 0 };
        let combined_dz_interpenetrate = combined_dz;
        combined_dz <<= 3;

        let farther = coplanar || (z + combined_dz) >= memory_z;
        let overflow = (*coverage_count + current_coverage_count) >= 8;
        *blend_en = force_blend || (!overflow && aa_enable && farther);
        *coverage_wrap = overflow;

        let max_z = memory_z == 0x3FFFF;
        let front = z < memory_z;
        let nearer = coplanar || (z - combined_dz) <= memory_z;
        match z_mode {
            0 => max_z || if overflow { front } else { nearer },
            1 => {
                if !front || !farther || !overflow {
                    max_z || if overflow { front } else { nearer }
                } else {
                    let shift = (find_msb(combined_dz_interpenetrate & 0xFFFF)).max(0);
                    let coeff = ((memory_z >> shift) - (z >> shift)) & 0xF;
                    *coverage_count = ((coeff * *coverage_count) >> 3).min(8);
                    true
                }
            }
            2 => front || max_z,
            _ => farther && nearer && !max_z,
        }
    } else {
        *blend_shift = (0, (0xF - dz_compressed).min(4));
        let overflow = (*coverage_count + current_coverage_count) >= 8;
        *blend_en = force_blend || (!overflow && aa_enable);
        *coverage_wrap = overflow;
        true
    }
}

fn span_setup(sc: &Scissor, setup: &TriangleSetup, attr: &AttributeSetup, y: i32) -> SpanSetup {
    let flip = setup.flags & TRI_FLIP != 0;
    let mut span = SpanSetup::default();

    // Interpolate RGBA and STZW to the scanline.
    {
        let do_offset = setup.flags & TRI_DO_OFFSET != 0;
        let skip_xfrac = setup.flags & TRI_SKIP_XFRAC != 0;
        let dy = y - (setup.yh >> 2);
        let mut xh = setup.xh.wrapping_add(dy.wrapping_mul(setup.dxhdy << 2));
        let mut drgba_diff = [0i32; 4];
        let mut dstzw_diff = [0i32; 4];
        if do_offset {
            xh = xh.wrapping_add(3i32.wrapping_mul(setup.dxhdy));
            for i in 0..4 {
                let deh = attr.drgba_de[i] & !0x1FF;
                let dyh = attr.drgba_dy[i] & !0x1FF;
                drgba_diff[i] = deh
                    .wrapping_sub(deh >> 2)
                    .wrapping_sub(dyh)
                    .wrapping_add(dyh >> 2);
                let deh = attr.dstzw_de[i] & !0x1FF;
                let dyh = attr.dstzw_dy[i] & !0x1FF;
                dstzw_diff[i] = deh
                    .wrapping_sub(deh >> 2)
                    .wrapping_sub(dyh)
                    .wrapping_add(dyh >> 2);
            }
        }
        let base_x = xh >> 15;
        let xfrac = if skip_xfrac { 0 } else { (xh >> 7) & 0xFF };
        for i in 0..4 {
            let v = attr.rgba[i].wrapping_add(dy.wrapping_mul(attr.drgba_de[i]));
            span.rgba[i] = ((v & !0x1FF)
                .wrapping_add(drgba_diff[i])
                .wrapping_sub(xfrac.wrapping_mul((attr.drgba_dx[i] >> 8) & !1)))
                & !0x3FF;
            let v = attr.stzw[i].wrapping_add(dy.wrapping_mul(attr.dstzw_de[i]));
            span.stzw[i] = ((v & !0x1FF)
                .wrapping_add(dstzw_diff[i])
                .wrapping_sub(xfrac.wrapping_mul((attr.dstzw_dx[i] >> 8) & !1)))
                & !0x3FF;
        }
        span.interpolation_base_x = base_x;
    }

    let yh_base = setup.yh & !3;
    let ylo = setup.yh.max(sc.ylo);
    let yhi = setup.yl.min(sc.yhi);
    let mut xleft = [0i32; 4];
    let mut xright = [0i32; 4];
    let mut invalid = [false; 4];
    let mut clip_y = [false; 4];
    for i in 0..4 {
        let ys = y * 4 + i as i32;
        clip_y[i] = ys < ylo || ys >= yhi;
        let xh = setup
            .xh
            .wrapping_add((ys - yh_base).wrapping_mul(setup.dxhdy));
        let xm = setup
            .xm
            .wrapping_add((ys - yh_base).wrapping_mul(setup.dxmdy));
        let mut xl = setup
            .xl
            .wrapping_add((ys - setup.ym).wrapping_mul(setup.dxldy));
        if ys < setup.ym {
            xl = xm;
        }
        let xl = quantize_x(sext(xl, 27));
        let xh = quantize_x(sext(xh, 27));
        if flip {
            xleft[i] = xh;
            xright[i] = xl;
        } else {
            xleft[i] = xl;
            xright[i] = xh;
        }
        invalid[i] = (xleft[i] >> 1) > (xright[i] >> 1);
    }
    let lo = sc.xlo << 1;
    let hi = sc.xhi << 1;
    let all_over = (0..4).all(|i| xleft[i].min(xright[i]) >= hi);
    let all_under = (0..4).all(|i| xleft[i].max(xright[i]) < lo);
    for i in 0..4 {
        xleft[i] = xleft[i].max(lo).min(hi);
        xright[i] = xright[i].max(lo).min(hi);
        invalid[i] |= clip_y[i];
        if invalid[i] {
            xleft[i] = 0xFFFF;
            xright[i] = 0;
        }
    }
    span.start_x = xleft.iter().copied().min().unwrap_or(0) >> 3;
    span.end_x = xright.iter().copied().max().unwrap_or(0) >> 3;
    span.xleft = xleft;
    span.xright = xright;
    span.valid_line = !invalid.iter().all(|&v| v) && !all_over && !all_under;
    if setup.flags & TRI_INTERLACE_FIELD != 0
        && (y & 1) != (setup.flags & TRI_INTERLACE_KEEP_ODD != 0) as i32
    {
        span.valid_line = false;
    }
    span.lodlength = if flip {
        span.end_x - span.interpolation_base_x
    } else {
        span.interpolation_base_x - span.start_x
    };
    span
}

impl Renderer {
    fn build_constants(&self, cycle: usize) -> ConstantInputs {
        let c = &self.constants;
        let comb = &self.combiner[cycle];
        let mut out = ConstantInputs::default();
        let rgb = |dst: &mut [i32; 4], color: u32| {
            let b = rgba_bytes(color);
            dst[0] = b[0];
            dst[1] = b[1];
            dst[2] = b[2];
        };
        let prim = c.primitive_color;
        let env = c.env_color;
        match comb.rgb[0] {
            5 => rgb(&mut out.muladd, env),
            3 => rgb(&mut out.muladd, prim),
            _ => {}
        }
        match comb.rgb[1] {
            5 => rgb(&mut out.mulsub, env),
            3 => rgb(&mut out.mulsub, prim),
            RGB_MULSUB_K4 => rgb(&mut out.mulsub, (c.convert[4] as u32) << 8),
            RGB_MULSUB_KEY_CENTER => {
                out.mulsub[0] = c.key_center[0] as i32;
                out.mulsub[1] = c.key_center[1] as i32;
                out.mulsub[2] = c.key_center[2] as i32;
            }
            _ => {}
        }
        match comb.rgb[2] {
            3 => rgb(&mut out.mul, prim),
            5 => rgb(&mut out.mul, env),
            RGB_MUL_PRIM_ALPHA => rgb(&mut out.mul, 0x0101_0101 * (prim & 0xFF)),
            RGB_MUL_ENV_ALPHA => rgb(&mut out.mul, 0x0101_0101 * (env & 0xFF)),
            RGB_MUL_PRIM_LOD_FRAC => rgb(&mut out.mul, 0x0101_0101 * c.prim_lod_frac as u32),
            RGB_MUL_K5 => rgb(&mut out.mul, (c.convert[5] as u32) << 8),
            RGB_MUL_KEY_SCALE => {
                out.mul[0] = c.key_scale[0] as i32;
                out.mul[1] = c.key_scale[1] as i32;
                out.mul[2] = c.key_scale[2] as i32;
            }
            _ => {}
        }
        match comb.rgb[3] {
            3 => rgb(&mut out.add, prim),
            5 => rgb(&mut out.add, env),
            _ => {}
        }
        let alpha = |s: u8| -> i32 {
            match s {
                3 => (prim & 0xFF) as i32,
                5 => (env & 0xFF) as i32,
                _ => 0,
            }
        };
        out.muladd[3] = alpha(comb.alpha[0]);
        out.mulsub[3] = alpha(comb.alpha[1]);
        out.mul[3] = match comb.alpha[2] {
            ALPHA_MUL_PRIM_LOD_FRAC => c.prim_lod_frac as i32,
            s => alpha(s),
        };
        out.add[3] = alpha(comb.alpha[3]);
        out
    }

    fn build_prim(&self, attr: &AttributeSetup) -> Prim {
        let c = &self.constants;
        let (dz, dz_compressed) = if c.use_prim_depth {
            (c.prim_dz, dz_compress(c.prim_dz))
        } else {
            let dzdx = attr.dstzw_dx[2] >> 16;
            let dzdy = attr.dstzw_dy[2] >> 16;
            let a = if dzdx < 0 { !dzdx & 0x7FFF } else { dzdx };
            let b = if dzdy < 0 { !dzdy & 0x7FFF } else { dzdy };
            let dzpix = normalize_dzpix(a + b);
            (dzpix, dz_compress(dzpix))
        };

        let mut flags = self.static_flags;
        let multi = flags & RAST_MULTI_CYCLE != 0;
        let fill = flags & RAST_FILL != 0;
        let copy = flags & RAST_COPY != 0;
        let comb = self.combiner;

        // deduce_static_texture_state (uses-flags only; the static format
        // part is an optimisation).
        let (mut uses_texel0, uses_texel1, uses_pipelined_texel1, uses_lod_frac) = if multi {
            (
                combiner_accesses_texel0(&comb[0]) || combiner_accesses_texel1(&comb[1]),
                combiner_accesses_texel1(&comb[0]) || combiner_accesses_texel0(&comb[1]),
                false,
                combiner_accesses_lod_frac(&comb[0]) || combiner_accesses_lod_frac(&comb[1]),
            )
        } else {
            // parallel-rdp leaves LOD_FRAC undefined in 1-cycle mode; real
            // hardware (krom's Cycle1Texture* captures) computes it, so run
            // the LOD unit when the combiner reads it.
            // TODO(N64 M3): 1-cycle LOD uses the 2-cycle derivative path;
            // verify against hardware for minified textures.
            (
                combiner_accesses_texel0(&comb[1]),
                false,
                combiner_accesses_texel1(&comb[1]),
                combiner_accesses_lod_frac(&comb[1]),
            )
        };
        if uses_texel1 && flags & RAST_CONVERT_ONE != 0 {
            uses_texel0 = true;
        }
        let uses_lod = uses_lod_frac || flags & RAST_TEX_LOD != 0;

        // deduce_noise_state
        let mut need_noise = false;
        let mut need_noise_dual = false;
        if (self.dither & 3) == 2 || ((self.dither >> 2) & 3) == 2 {
            need_noise = true;
        } else if !fill && !copy {
            if (multi && comb[0].rgb[0] == RGB_MULADD_NOISE) || comb[1].rgb[0] == RGB_MULADD_NOISE {
                need_noise = true;
            }
            if multi && comb[0].rgb[0] == RGB_MULADD_NOISE && comb[1].rgb[0] == RGB_MULADD_NOISE {
                need_noise_dual = true;
            }
            if flags & (RAST_ALPHA_TEST | RAST_ALPHA_TEST_DITHER)
                == (RAST_ALPHA_TEST | RAST_ALPHA_TEST_DITHER)
            {
                need_noise = true;
            }
        }

        // normalize_static_state
        let mut combiner = [normalize(comb[0]), normalize(comb[1])];
        if fill {
            flags = RAST_FILL;
        } else if copy {
            flags &= RAST_COPY
                | RAST_TLUT
                | RAST_TLUT_TYPE
                | RAST_TEX_LOD
                | RAST_DETAIL_LOD
                | RAST_PERSPECTIVE
                | RAST_ALPHA_TEST;
            combiner = [CombinerInputs::default(); 2];
        } else if !multi && !uses_pipelined_texel1 {
            flags &= !(RAST_BILERP1 | RAST_CONVERT_ONE);
        }

        Prim {
            flags,
            dither: if fill { 0 } else { self.dither },
            combiner,
            constants: [self.build_constants(0), self.build_constants(1)],
            db_flags: self.depth_blend_flags,
            coverage_mode: self.coverage_mode,
            z_mode: self.z_mode,
            blend_modes: self.blend_modes,
            fog_color: rgba_bytes(c.fog_color),
            blend_color: rgba_bytes(c.blend_color),
            fill_color: c.fill_color,
            dz,
            dz_compressed,
            min_lod: c.min_level as i32,
            factors: [c.convert[0], c.convert[1], c.convert[2], c.convert[3]],
            uses_texel0,
            uses_texel1,
            uses_pipelined_texel1,
            uses_lod,
            need_noise,
            need_noise_dual,
        }
    }

    fn fb_info(&self) -> Fb {
        let (fb_size, dx_mask, dx_shift, addr_index) = match self.fb_fmt {
            FbFormat::I4 => (0, 0, 0, self.fb_addr),
            FbFormat::I8 => (1, !7, 3, self.fb_addr),
            FbFormat::Rgba5551 | FbFormat::Ia88 => (2, !3, 2, self.fb_addr >> 1),
            FbFormat::Rgba8888 => (4, !1, 1, self.fb_addr >> 2),
        };
        Fb {
            fmt: self.fb_fmt,
            addr_index,
            depth_index: self.depth_addr >> 1,
            width: self.fb_width,
            alias: self.fb_addr == self.depth_addr,
            read_depth: self.reads_depth(),
            fb_size,
            dx_shift,
            dx_mask,
        }
    }

    /// Complete the shape and the gradients with the state.
    fn prepare(&self, setup: &mut TriangleSetup, attr: &mut AttributeSetup) -> Prim {
        // fixup_triangle_setup
        let start_y = setup.yh & !3;
        if setup.ym < start_y {
            setup.ym = i16::MAX as i32;
        }
        if self.static_flags & RAST_INTERLACE_FIELD != 0 {
            setup.flags |= TRI_INTERLACE_FIELD;
            if self.static_flags & RAST_INTERLACE_KEEP_ODD != 0 {
                setup.flags |= TRI_INTERLACE_KEEP_ODD;
            }
        }

        let prim = self.build_prim(attr);
        if self.constants.use_prim_depth {
            attr.stzw[2] = self.constants.prim_depth;
            attr.dstzw_dx[2] = 0;
            attr.dstzw_de[2] = 0;
            attr.dstzw_dy[2] = 0;
        }
        prim
    }

    /// Rasterize a triangle/rectangle (parallel-rdp
    /// `draw_shaded_primitive` + span setup + shading + depth/blend) in the
    /// lines that [`Self::own_lines`] has for it.
    pub(super) fn draw_primitive(
        &mut self,
        setup: &mut TriangleSetup,
        attr: &mut AttributeSetup,
        lines: Lines,
        rdram: &mut [u8],
    ) {
        let prim = self.prepare(setup, attr);
        let (setup, attr) = (&*setup, &*attr);

        let fb = self.fb_info();
        if self.drawing != Drawing::Single {
            let range = self.primitive_lines(setup).unwrap_or_default();
            if fb.is_ordinary(&prim, range, rdram.len()) {
                let memory = &mut Memory {
                    rdram,
                    hidden: &mut self.hidden_rdram,
                };
                if prim.flags & RAST_FILL != 0 {
                    return fill(&self.scissor, setup, attr, &prim, &fb, lines, memory);
                }
                let (scissor, tiles, tmem) = (&self.scissor, &self.tiles, &self.tmem);
                let batch = Batch::new(scissor, tiles, tmem, setup, attr, &prim, &fb);
                if let Some(batch) = batch {
                    return batch.draw(self.drawing, lines, memory);
                }
            }
        }

        let mut noise = Noise::default();
        for y in lines {
            let span = span_setup(&self.scissor, setup, attr, y);
            if !span.valid_line {
                continue;
            }
            let next = match prim.uses_pipelined_texel1 {
                true => span_setup(&self.scissor, setup, attr, y + 1),
                false => SpanSetup::default(),
            };
            let x0 = span.start_x.max(0);
            let x1 = span.end_x.min(fb.width as i32 - 1);
            let mut previous = [0; 4];
            for i in x0..=x1 {
                // The hardware draws away from the major edge.
                let x = if setup.flags & TRI_FLIP != 0 {
                    i
                } else {
                    x0 + x1 - i
                };
                if let Some(kind) = self.shade_pixel(
                    x,
                    y,
                    setup,
                    attr,
                    &prim,
                    &span,
                    &next,
                    &fb,
                    &mut noise,
                    &mut previous,
                ) {
                    self.write_pixel(x, y, kind, &prim, &fb, rdram);
                }
            }
        }
    }

    /// `previous` is the combiner's output for the pixel before this one in
    /// the span: the first (or only) cycle reads that as COMBINED.
    #[allow(clippy::too_many_arguments)]
    fn shade_pixel(
        &self,
        x: i32,
        y: i32,
        setup: &TriangleSetup,
        attr: &AttributeSetup,
        prim: &Prim,
        span: &SpanSetup,
        next_span: &SpanSetup,
        fb: &Fb,
        noise: &mut Noise,
        previous: &mut [i32; 4],
    ) -> Option<PixelKind> {
        let f = prim.flags;
        let flag = |b: u32| f & b != 0;
        let tlut = flag(RAST_TLUT);
        let mode = SampleMode {
            tlut,
            tlut_ia: flag(RAST_TLUT_TYPE),
            sample_quad: flag(RAST_SAMPLE_QUAD),
            mid_texel: flag(RAST_MID_TEXEL),
        };
        let perspective = flag(RAST_PERSPECTIVE);
        let aa_enable = flag(RAST_AA);
        let alpha_test = flag(RAST_ALPHA_TEST);

        if prim.need_noise {
            noise.reseed(x as u32, y as u32, self.primitive_count);
        }
        let flip = setup.flags & TRI_FLIP != 0;

        if flag(RAST_COPY) {
            if x < span.start_x || x > span.end_x {
                return None;
            }
            // interpolate_st_copy
            let dx = if flip {
                x - span.start_x
            } else {
                span.end_x - x
            };
            let snapped = dx & fb.dx_mask;
            let s_offset = dx - snapped;
            let lerp_dx = (dx >> fb.dx_shift) * if flip { 1 } else { -1 };
            let stw = [0, 1, 3].map(|i| {
                span.stzw[i].wrapping_add((attr.dstzw_dx[i] & !0x1F).wrapping_mul(lerp_dx))
            });
            let mut ov = false;
            let st = st_of(stw.map(|v| v >> 16), perspective, &mut ov);
            let tile = &self.tiles[(setup.tile & 7) as usize];
            let texel =
                texture::sample_texture_copy(&self.tmem, tile, st, s_offset, tlut, fb.fb_size);
            if alpha_test && fb.fb_size == 2 && texel & 1 == 0 {
                return None;
            }
            return Some(PixelKind::Copy(texel as u32));
        }
        if flag(RAST_FILL) {
            return if x >= span.start_x && x <= span.end_x {
                Some(PixelKind::Fill)
            } else {
                None
            };
        }

        let coverage = compute_coverage(&span.xleft, &span.xright, x);
        if coverage == 0 {
            return None;
        }
        let mut coverage_count = coverage.count_ones() as i32;
        if !aa_enable && coverage & 1 == 0 {
            return None;
        }

        let dx = x - span.interpolation_base_x;
        let dir = if flip { 1 } else { -1 };
        let first = coverage.trailing_zeros() as i32;
        let yoff = first >> 1;
        let xoff = ((first & 1) << 1) + (yoff & 1);

        // interpolate_rgba
        let shade = [0, 1, 2, 3].map(|i| {
            let rgba = span.rgba[i].wrapping_add((attr.drgba_dx[i] & !0x1F).wrapping_mul(dx));
            let mut s = rgba >> 14;
            s <<= 2;
            s = s
                .wrapping_add(xoff * (attr.drgba_dx[i] >> 14))
                .wrapping_add(yoff * (attr.drgba_dy[i] >> 14));
            clamp_9bit(s >> 4)
        });

        // interpolate_stz
        let mut perspective_overflow = false;
        let stw = [0, 1, 3]
            .map(|i| span.stzw[i].wrapping_add((attr.dstzw_dx[i] & !0x1F).wrapping_mul(dx)));
        let st = st_of(stw.map(|v| v >> 16), perspective, &mut perspective_overflow);
        let (mut st_dx, mut st_dy) = ((0, 0), (0, 0));
        if prim.uses_lod {
            let sdx =
                [0, 1, 3].map(|i| stw_idx(&stw, i).wrapping_add(dir * (attr.dstzw_dx[i] & !0x1F)));
            let sdy = [0, 1, 3].map(|i| stw_idx(&stw, i).wrapping_add(attr.dstzw_dy[i] & !0x7FFF));
            st_dx = st_of(sdx.map(|v| v >> 16), perspective, &mut perspective_overflow);
            st_dy = st_of(sdy.map(|v| v >> 16), perspective, &mut perspective_overflow);
        }
        let z = {
            let zz = span.stzw[2].wrapping_add(attr.dstzw_dx[2].wrapping_mul(dx));
            let mut s = zz >> 10;
            s <<= 2;
            s = s
                .wrapping_add(xoff * (attr.dstzw_dx[2] >> 10))
                .wrapping_add(yoff * (attr.dstzw_dy[2] >> 10));
            clamp_z(s >> 5)
        };

        // Texturing.
        let mut tile0 = (setup.tile & 7) as u32;
        let mut tile1 = (tile0 + 1) & 7;
        let max_level = (setup.tile >> 3) as u32;
        let mut lod_frac = 0;
        if prim.uses_lod {
            lod_frac = texture::compute_lod_2cycle(
                &mut tile0,
                &mut tile1,
                max_level,
                prim.min_lod,
                st,
                st_dx,
                st_dy,
                perspective_overflow,
                flag(RAST_TEX_LOD),
                flag(RAST_SHARPEN_LOD),
                flag(RAST_DETAIL_LOD),
            );
        }

        let convert_one = flag(RAST_CONVERT_ONE);
        let bilerp0 = flag(RAST_BILERP0);
        let bilerp1 = flag(RAST_BILERP1);
        let mut texel0 = [0; 4];
        let mut texel1 = [0; 4];
        if prim.uses_texel0 {
            let t: &TileInfo = &self.tiles[tile0 as usize];
            texel0 = texture::sample_texture(
                &self.tmem,
                t,
                st,
                mode,
                false,
                bilerp0,
                prim.factors,
                [0; 4],
            );
        }
        let mut uses_texel1 = prim.uses_texel1;
        let mut st1 = st;
        if prim.uses_pipelined_texel1 {
            let long_span = span.lodlength >= 8;
            let end_span = x == if flip { span.end_x } else { span.start_x };
            let mut ov = false;
            if end_span && long_span && next_span.valid_line {
                let stw = [0, 1, 3].map(|i| next_span.stzw[i] >> 16);
                st1 = st_of(stw, perspective, &mut ov);
            } else {
                let ndx = dx + dir;
                let stw = [0, 1, 3].map(|i| {
                    span.stzw[i].wrapping_add((attr.dstzw_dx[i] & !0x1F).wrapping_mul(ndx)) >> 16
                });
                st1 = st_of(stw, perspective, &mut ov);
            }
            tile1 = tile0;
            uses_texel1 = true;
        }
        if uses_texel1 {
            if convert_one && !bilerp1 {
                texel1 = texture::texture_convert_factors(texel0, prim.factors);
            } else {
                let t: &TileInfo = &self.tiles[tile1 as usize];
                texel1 = texture::sample_texture(
                    &self.tmem,
                    t,
                    st1,
                    mode,
                    convert_one,
                    bilerp1,
                    prim.factors,
                    texel0,
                );
            }
        }

        let interlace = flag(RAST_INTERLACE_FIELD) as i32;
        let (rgb_dith, alpha_dith) = dither_coefficients(
            x,
            y >> interlace,
            (prim.dither >> 2) as i32,
            (prim.dither & 3) as i32,
            noise,
        );

        let cvg_times_alpha = flag(RAST_CVG_TIMES_ALPHA);
        let alpha_cvg_select = flag(RAST_ALPHA_CVG_SELECT);
        let combined;
        let alpha_reference;
        if flag(RAST_MULTI_CYCLE) {
            let mut inputs = CombIn {
                k: prim.constants[0],
                shade,
                combined: *previous,
                texel0,
                texel1,
                lod_frac,
                noise: noise.combiner(),
            };
            let mut aref = 0;
            inputs.combined = combiner_cycle0(
                &inputs,
                &prim.combiner[0],
                alpha_dith,
                coverage_count,
                cvg_times_alpha,
                alpha_cvg_select,
                alpha_test,
                &mut aref,
            );
            alpha_reference = aref;
            inputs.k = prim.constants[1];
            std::mem::swap(&mut inputs.texel0, &mut inputs.texel1);
            if prim.need_noise_dual {
                noise.reseed(x as u32 + 1023, y as u32 + 7, self.primitive_count + 11);
                inputs.noise = noise.combiner();
            }
            combined = combiner_cycle1(
                &inputs,
                &prim.combiner[1],
                alpha_dith,
                &mut coverage_count,
                cvg_times_alpha,
                alpha_cvg_select,
                previous,
            );
        } else {
            let inputs = CombIn {
                k: prim.constants[1],
                shade,
                combined: *previous,
                texel0,
                texel1,
                lod_frac,
                noise: noise.combiner(),
            };
            combined = combiner_cycle1(
                &inputs,
                &prim.combiner[1],
                alpha_dith,
                &mut coverage_count,
                cvg_times_alpha,
                alpha_cvg_select,
                previous,
            );
            alpha_reference = combined[3];
        }

        if aa_enable && coverage_count == 0 {
            return None;
        }
        if alpha_test {
            let threshold = if flag(RAST_ALPHA_TEST_DITHER) {
                noise.blend_threshold()
            } else {
                prim.blend_color[3]
            };
            if alpha_reference < threshold {
                return None;
            }
        }

        Some(PixelKind::Blend(Shaded {
            combined,
            z_dith: (z << 9) | rgb_dith,
            coverage_count,
            shade_alpha: (shade[3] + alpha_dith).min(0xFF),
        }))
    }

    // -----------------------------------------------------------------
    // Framebuffer access (memory_interfacing.h)
    // -----------------------------------------------------------------

    fn load_pixel(&self, fb: &Fb, x: i32, y: i32, rdram: &[u8]) -> PixelMem {
        let mask8 = rdram.len() as u32 - 1;
        let line = fb.width.wrapping_mul(y as u32).wrapping_add(x as u32);
        let index = fb.addr_index.wrapping_add(line);
        let mut px = PixelMem {
            color: [0; 4],
            color_dirty: false,
            depth: 0,
            dz: 0,
            depth_dirty: false,
            color_index: index,
        };
        let hidden = |i: u32| self.hidden_rdram[(i & (mask8 >> 1)) as usize] as i32;
        match fb.fmt {
            FbFormat::I4 | FbFormat::I8 => {
                let i = index & mask8;
                let b = rdram[i as usize] as i32;
                px.color = [b, b, b, hidden(i >> 1)];
            }
            FbFormat::Rgba5551 => {
                let i = index & (mask8 >> 1);
                let w = rd16(rdram, i);
                px.color = [
                    (w >> 8) & 0xF8,
                    (w >> 3) & 0xF8,
                    (w << 2) & 0xF8,
                    ((hidden(i) << 5) | ((w & 1) << 7)) & 0xFF,
                ];
            }
            FbFormat::Ia88 => {
                let i = index & (mask8 >> 1);
                let w = rd16(rdram, i);
                px.color = [w >> 8, w >> 8, w >> 8, w & 0xFF];
            }
            FbFormat::Rgba8888 => {
                let i = (index & (mask8 >> 2)) as usize * 4;
                px.color = [
                    rdram[i] as i32,
                    rdram[i + 1] as i32,
                    rdram[i + 2] as i32,
                    rdram[i + 3] as i32,
                ];
            }
        }
        if fb.read_depth {
            let di = fb.depth_index.wrapping_add(line) & (mask8 >> 1);
            let w = rd16(rdram, di);
            px.depth = w >> 2;
            px.dz = hidden(di) | ((w & 3) << 2);
        }
        px
    }

    fn store_pixel(&mut self, fb: &Fb, px: &PixelMem, x: i32, y: i32, rdram: &mut [u8]) {
        let mask8 = rdram.len() as u32 - 1;
        let hmask = mask8 >> 1;
        if px.color_dirty {
            let index = px.color_index;
            let c = px.color;
            match fb.fmt {
                FbFormat::I4 => {
                    let i = index & mask8;
                    rdram[i as usize] = 0;
                    if i & 1 != 0 {
                        self.hidden_rdram[((i >> 1) & hmask) as usize] = c[3] as u8;
                    }
                }
                FbFormat::I8 => {
                    let i = index & mask8;
                    let col = if i & 1 != 0 { c[1] } else { c[0] };
                    rdram[i as usize] = col as u8;
                    if i & 1 != 0 {
                        self.hidden_rdram[((i >> 1) & hmask) as usize] = ((col & 1) * 3) as u8;
                    }
                }
                FbFormat::Rgba5551 => {
                    let i = index & hmask;
                    let cov = (c[3] as u32) >> 5;
                    let word = ((c[0] as u32 & 0xF8) << 8)
                        | ((c[1] as u32 & 0xF8) << 3)
                        | ((c[2] as u32 & 0xF8) >> 2)
                        | (cov >> 2);
                    wr16(rdram, i, word as u16);
                    self.hidden_rdram[i as usize] = (cov & 3) as u8;
                }
                FbFormat::Ia88 => {
                    let i = index & hmask;
                    let word = ((c[0] as u32 & 0xFF) << 8) | (c[3] as u32 & 0xFF);
                    wr16(rdram, i, word as u16);
                    self.hidden_rdram[i as usize] = ((c[3] & 1) * 3) as u8;
                }
                FbFormat::Rgba8888 => {
                    let i = index & (mask8 >> 2);
                    let o = i as usize * 4;
                    rdram[o] = c[0] as u8;
                    rdram[o + 1] = c[1] as u8;
                    rdram[o + 2] = c[2] as u8;
                    rdram[o + 3] = c[3] as u8;
                    self.hidden_rdram[((2 * i) & hmask) as usize] = ((c[1] & 1) * 3) as u8;
                    self.hidden_rdram[((2 * i + 1) & hmask) as usize] = ((c[3] & 1) * 3) as u8;
                }
            }
        }
        if !fb.alias && px.depth_dirty {
            let line = fb.width.wrapping_mul(y as u32).wrapping_add(x as u32);
            let di = fb.depth_index.wrapping_add(line) & hmask;
            wr16(rdram, di, ((px.depth << 2) | (px.dz >> 2)) as u16);
            self.hidden_rdram[di as usize] = (px.dz & 3) as u8;
        }
    }

    fn write_pixel(
        &mut self,
        x: i32,
        y: i32,
        kind: PixelKind,
        prim: &Prim,
        fb: &Fb,
        rdram: &mut [u8],
    ) {
        let mut px = self.load_pixel(fb, x, y, rdram);
        match kind {
            PixelKind::Fill => fill_color(&mut px, fb, prim.fill_color),
            PixelKind::Copy(word) => copy_pipeline(&mut px, fb, word),
            PixelKind::Blend(sh) => depth_blend(&mut px, fb, prim, sh),
        }
        self.store_pixel(fb, &px, x, y, rdram);
    }
}

#[inline]
fn stw_idx(stw: &[i32; 3], i: usize) -> i32 {
    stw[if i == 3 { 2 } else { i }]
}

#[inline]
fn rd16(rdram: &[u8], half_index: u32) -> i32 {
    let o = half_index as usize * 2;
    ((rdram[o] as i32) << 8) | rdram[o + 1] as i32
}

#[inline]
fn wr16(rdram: &mut [u8], half_index: u32, v: u16) {
    let o = half_index as usize * 2;
    rdram[o] = (v >> 8) as u8;
    rdram[o + 1] = v as u8;
}

fn write_color(px: &mut PixelMem, fb: &Fb, col: [i32; 4]) {
    if fb.fmt == FbFormat::I4 {
        px.color[0] = col[0];
        px.color[1] = col[1];
        px.color[2] = col[2];
    } else {
        px.color = col;
    }
    px.color_dirty = true;
}

fn alias_color_to_depth(px: &mut PixelMem, fb: &Fb) {
    let c = px.color;
    match fb.fmt {
        FbFormat::Rgba5551 => {
            px.dz = (c[3] >> 3) | (c[2] & 8);
            px.depth = ((c[0] & 0xF8) << 6) | ((c[1] & 0xF8) << 1) | ((c[2] & 0xF8) >> 4);
        }
        FbFormat::Ia88 => {
            let word = (c[0] << 8) | c[3];
            px.depth = word >> 2;
            px.dz = ((word & 3) << 2) | ((word & 1) * 3);
        }
        _ => {}
    }
}

fn alias_depth_to_color(px: &mut PixelMem, fb: &Fb) {
    let word = (px.depth << 4) | px.dz;
    match fb.fmt {
        FbFormat::Rgba5551 => {
            px.color[0] = (word >> 10) & 0xF8;
            px.color[1] = (word >> 5) & 0xF8;
            px.color[2] = word & 0xF8;
            px.color[3] = (word & 7) << 5;
        }
        FbFormat::Ia88 => {
            px.color[0] = (word >> 10) & 0xFF;
            px.color[3] = (word >> 2) & 0xFF;
        }
        _ => {}
    }
    px.color_dirty = true;
}

fn fill_color(px: &mut PixelMem, fb: &Fb, col: u32) {
    match fb.fmt {
        FbFormat::Rgba8888 => write_color(px, fb, rgba_bytes(col)),
        FbFormat::Rgba5551 => {
            let c = col >> (((px.color_index & 1) ^ 1) * 16);
            let c = c as i32;
            write_color(
                px,
                fb,
                [
                    (c >> 8) & 0xF8,
                    (c >> 3) & 0xF8,
                    (c << 2) & 0xF8,
                    (c & 1) * 0xE0,
                ],
            );
        }
        FbFormat::Ia88 => {
            let c = ((col >> (((px.color_index & 1) ^ 1) * 16)) & 0xFFFF) as i32;
            let r = (c >> 8) & 0xFF;
            write_color(px, fb, [r, r, r, c & 0xFF]);
        }
        FbFormat::I8 => {
            let c = ((col >> (((px.color_index & 3) ^ 3) * 8)) & 0xFF) as i32;
            write_color(px, fb, [c; 4]);
        }
        FbFormat::I4 => {}
    }
    if fb.alias {
        alias_color_to_depth(px, fb);
    }
}

/// [`fill_color`] for whole lines of an ordinary image.
fn fill(
    scissor: &Scissor,
    setup: &TriangleSetup,
    attr: &AttributeSetup,
    prim: &Prim,
    fb: &Fb,
    lines: Lines,
    memory: &mut Memory,
) {
    if fb.fmt == FbFormat::I4 {
        return;
    }
    let color = prim.fill_color.to_be_bytes();
    // The 9th bits copy the lowest bit of a 16-bit word: they belong to the
    // bytes with odd addresses.
    let hidden = [color[1], color[3]].map(|byte| 3 * (byte & 1));
    for y in lines {
        let span = span_setup(scissor, setup, attr, y);
        let first = span.start_x.max(0);
        let last = span.end_x.min(fb.width as i32 - 1);
        if !span.valid_line || first > last {
            continue;
        }
        let line = fb.addr_index as usize + fb.width as usize * y as usize;
        let at = |x: i32| (line + x as usize) * fb.pixel_bytes();
        let (from, to) = (at(first), at(last + 1));
        repeat(&mut memory.rdram[from..to], color, from);
        let (from, to) = (from / 2, to / 2);
        repeat(memory.hidden.get_mut(from, to - from), hidden, from);
    }
}

/// Fill `to` with a pattern that starts at the multiples of `N`, where `at`
/// is the address of the first byte.
fn repeat<const N: usize>(to: &mut [u8], mut pattern: [u8; N], at: usize) {
    pattern.rotate_left(at % N);
    let (parts, rest) = to.as_chunks_mut();
    parts.fill(pattern);
    rest.copy_from_slice(&pattern[..rest.len()]);
}

fn copy_pipeline(px: &mut PixelMem, fb: &Fb, word: u32) {
    match fb.fmt {
        FbFormat::I4 => {
            px.color = [0; 4];
            px.color_dirty = true;
        }
        FbFormat::I8 => write_color(px, fb, [(word & 0xFF) as i32; 4]),
        FbFormat::Rgba5551 => {
            let w = word as i32;
            write_color(
                px,
                fb,
                [
                    (w >> 8) & 0xF8,
                    (w >> 3) & 0xF8,
                    (w << 2) & 0xF8,
                    (w & 1) * 0xE0,
                ],
            );
        }
        _ => {}
    }
    if fb.alias {
        alias_color_to_depth(px, fb);
    }
}

fn decode_memory_color(px: &PixelMem, fb: &Fb, image_read_en: bool) -> [i32; 4] {
    let mut cov = if image_read_en {
        px.color[3] & 0xE0
    } else {
        0xE0
    };
    let c = px.color;
    let rgb = match fb.fmt {
        FbFormat::I4 => {
            cov = 0xE0;
            [0, 0, 0]
        }
        FbFormat::I8 => {
            cov = 0xE0;
            [c[0]; 3]
        }
        FbFormat::Rgba5551 => [c[0] & 0xF8, c[1] & 0xF8, c[2] & 0xF8],
        FbFormat::Ia88 => [c[0]; 3],
        FbFormat::Rgba8888 => [c[0], c[1], c[2]],
    };
    [rgb[0], rgb[1], rgb[2], cov]
}

fn depth_blend(px: &mut PixelMem, fb: &Fb, prim: &Prim, sh: Shaded) {
    let z = sh.z_dith >> 9;
    let dith = sh.z_dith & 0x1FF;
    let mut coverage_count = sh.coverage_count;
    let db = prim.db_flags;
    let flag = |b: u32| db & b != 0;
    let force_blend = flag(DB_FORCE_BLEND);
    let aa_enable = flag(DB_AA);

    let memory_color = decode_memory_color(px, fb, flag(DB_IMAGE_READ));
    let memory_coverage = memory_color[3] >> 5;

    let mut blend_en = false;
    let mut coverage_wrap = false;
    let mut blend_shift = (0, 0);
    let z_pass = depth_test(
        z,
        prim.dz,
        prim.dz_compressed,
        px.depth,
        px.dz,
        &mut coverage_count,
        memory_coverage,
        flag(DB_DEPTH_TEST),
        prim.z_mode,
        force_blend,
        aa_enable,
        &mut blend_en,
        &mut coverage_wrap,
        &mut blend_shift,
    );

    if z_pass && (!aa_enable || coverage_count != 0) {
        let mut inputs = BlendInputs {
            pixel: sh.combined,
            memory: memory_color,
            fog: prim.fog_color,
            blend: prim.blend_color,
            shade_alpha: sh.shade_alpha,
        };
        let color_on_cvg = flag(DB_COLOR_ON_CVG);
        let mut modes = prim.blend_modes[0];
        if flag(DB_MULTI_CYCLE) {
            let rgb = blender(
                &inputs,
                modes,
                force_blend,
                blend_en,
                color_on_cvg,
                coverage_wrap,
                blend_shift,
                false,
            );
            inputs.pixel = [rgb[0], rgb[1], rgb[2], inputs.pixel[3]];
            modes = prim.blend_modes[1];
        }
        let mut rgb = blender(
            &inputs,
            modes,
            force_blend,
            blend_en,
            color_on_cvg,
            coverage_wrap,
            blend_shift,
            true,
        );
        if flag(DB_DITHER) {
            rgb = rgb_dither(rgb, dith);
        }
        let new_cov = blend_coverage(
            coverage_count,
            memory_coverage,
            blend_en,
            prim.coverage_mode,
        );
        write_color(px, fb, [rgb[0], rgb[1], rgb[2], new_cov << 5]);

        if flag(DB_DEPTH_UPDATE) {
            px.depth = z_compress(z);
            px.dz = prim.dz_compressed;
            px.depth_dirty = true;
            if fb.alias {
                alias_depth_to_color(px, fb);
            }
        } else if fb.alias {
            alias_color_to_depth(px, fb);
        }
    }
}

#[cfg(test)]
pub(super) mod test_hooks {
    pub fn z_compress(z: i32) -> i32 {
        super::z_compress(z)
    }
    pub fn z_decompress(z: i32) -> i32 {
        super::z_decompress(z)
    }
}
