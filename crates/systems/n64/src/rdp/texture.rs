//! RDP texture unit: TMEM storage, TMEM loads (LOAD_TILE / LOAD_BLOCK /
//! LOAD_TLUT), texel fetch, filtering, colour conversion and LOD selection.
//!
//! Ported from parallel-rdp (Copyright (c) 2020 Themaister, MIT licence):
//! `shaders/texture.h`, `shaders/tmem_update.comp` and
//! `Renderer::load_tile*` in `rdp_renderer.cpp`.
//!
//! TMEM is stored exactly like parallel-rdp stores it: as 2048 16-bit words
//! where index `i` holds N64 big-endian halfword `i ^ 1` (and byte `b` of
//! the little-endian view holds N64 byte `b ^ 3`). Keeping that layout lets
//! the address arithmetic below stay identical to the reference.

use super::{sext, TextureImage};
use serde::{Deserialize, Serialize};

pub const FMT_RGBA: u8 = 0;
pub const FMT_YUV: u8 = 1;
pub const FMT_CI: u8 = 2;
pub const FMT_IA: u8 = 3;
pub const FMT_I: u8 = 4;

pub const TILE_CLAMP_S: u8 = 1 << 0;
pub const TILE_MIRROR_S: u8 = 1 << 1;
pub const TILE_CLAMP_T: u8 = 1 << 2;
pub const TILE_MIRROR_T: u8 = 1 << 3;

/// Tile descriptor (SET_TILE + SET_TILE_SIZE / load coordinates).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct TileInfo {
    pub slo: u32,
    pub shi: u32,
    pub tlo: u32,
    pub thi: u32,
    /// TMEM byte offset.
    pub offset: u32,
    /// Line stride in bytes.
    pub stride: u32,
    pub fmt: u8,
    pub size: u8,
    pub palette: u8,
    pub mask_s: u8,
    pub shift_s: u8,
    pub mask_t: u8,
    pub shift_t: u8,
    pub flags: u8,
}

/// Texture memory (4 KiB).
#[derive(Clone, Serialize, Deserialize)]
pub struct Tmem {
    #[serde(with = "emu_core::serde_state::blob_array")]
    pub(crate) words: Box<[u16; 2048]>,
}

impl Default for Tmem {
    fn default() -> Self {
        Self::new()
    }
}

impl Tmem {
    pub fn new() -> Self {
        Self {
            words: Box::new([0; 2048]),
        }
    }

    #[inline]
    pub fn r16(&self, index: u32) -> i32 {
        self.words[(index & 0x7FF) as usize] as i32
    }

    #[inline]
    pub fn r8(&self, index: u32) -> i32 {
        let w = self.words[((index >> 1) & 0x7FF) as usize];
        ((w >> ((index & 1) * 8)) & 0xFF) as i32
    }

    /// Byte view in N64 (big-endian) order, for debugging/inspection.
    #[allow(dead_code)]
    pub fn n64_byte(&self, addr: u32) -> u8 {
        self.r8((addr & 0xFFF) ^ 3) as u8
    }
}

// ---------------------------------------------------------------------------
// Texel fetch
// ---------------------------------------------------------------------------

type Texel = [i32; 4];

#[inline]
fn texel_mask_s(tile: &TileInfo, mut s: i32) -> i32 {
    if tile.mask_s != 0 {
        let mask = 1 << tile.mask_s;
        if tile.flags & TILE_MIRROR_S != 0 {
            s ^= ((s & mask) - 1).max(0);
        }
        s &= mask - 1;
    }
    s
}

#[inline]
fn texel_mask_t(tile: &TileInfo, mut t: i32) -> i32 {
    if tile.mask_t != 0 {
        let mask = 1 << tile.mask_t;
        if tile.flags & TILE_MIRROR_T != 0 {
            t ^= ((t & mask) - 1).max(0);
        }
        t &= mask - 1;
    }
    t
}

#[inline]
fn convert_rgba16(word: u32) -> Texel {
    let c = |shift: u32| {
        let v = (word >> shift) & 31;
        ((v << 3) | (v >> 2)) as i32
    };
    [c(11), c(6), c(1), ((word & 1) * 0xFF) as i32]
}

#[inline]
fn convert_ia16(word: u32) -> Texel {
    let i = (word >> 8) as i32;
    [i, i, i, (word & 0xFF) as i32]
}

#[inline]
fn line_offset(tile: &TileInfo, t: u32) -> u32 {
    tile.offset.wrapping_add(tile.stride.wrapping_mul(t))
}

#[inline]
fn byte_index(tile: &TileInfo, s_bytes: u32, t: u32, mask: u32) -> u32 {
    let off = line_offset(tile, t).wrapping_add(s_bytes) & mask;
    off ^ ((t & 1) << 2) ^ 3
}

#[inline]
fn half_index(tile: &TileInfo, s_bytes: u32, t: u32, mask: u32) -> u32 {
    let off = line_offset(tile, t).wrapping_add(s_bytes) & mask;
    (off >> 1) ^ ((t & 1) << 1) ^ 1
}

fn texel_4bit(tmem: &Tmem, tile: &TileInfo, s: u32, t: u32, mask: u32) -> u32 {
    let index = byte_index(tile, s >> 1, t, mask);
    let shift = (!s & 1) * 4;
    ((tmem.r8(index) as u32) >> shift) & 0xF
}

fn sample_rgba4(tmem: &Tmem, tile: &TileInfo, s: u32, t: u32) -> Texel {
    let w = texel_4bit(tmem, tile, s, t, 0xFFF);
    let v = (w | (w << 4)) as i32;
    [v; 4]
}

fn sample_ia4(tmem: &Tmem, tile: &TileInfo, s: u32, t: u32) -> Texel {
    let w = texel_4bit(tmem, tile, s, t, 0xFFF);
    let i = w & 0xE;
    let i = ((i << 4) | (i << 1) | (i >> 2)) as i32;
    [i, i, i, ((w & 1) * 0xFF) as i32]
}

fn sample_ci4(tmem: &Tmem, tile: &TileInfo, s: u32, t: u32, pal: u32) -> Texel {
    let w = texel_4bit(tmem, tile, s, t, 0xFFF) | (pal << 4);
    [w as i32; 4]
}

fn lut_lookup(tmem: &Tmem, entry: u32, lut_offset: u32, addr_xor: u32, ia: bool) -> Texel {
    let lut_entry = ((entry << 2) + lut_offset) ^ addr_xor;
    let word = tmem.r16(0x400 | lut_entry) as u32;
    if ia {
        convert_ia16(word)
    } else {
        convert_rgba16(word)
    }
}

#[allow(clippy::too_many_arguments)]
fn sample_ci4_tlut(
    tmem: &Tmem,
    tile: &TileInfo,
    s: u32,
    t: u32,
    pal: u32,
    lut_offset: u32,
    addr_xor: u32,
    ia: bool,
) -> Texel {
    let w = texel_4bit(tmem, tile, s, t, 0x7FF) | (pal << 4);
    lut_lookup(tmem, w, lut_offset, addr_xor, ia)
}

fn sample_ci8_tlut(
    tmem: &Tmem,
    tile: &TileInfo,
    s: u32,
    t: u32,
    lut_offset: u32,
    addr_xor: u32,
    ia: bool,
) -> Texel {
    let w = tmem.r8(byte_index(tile, s, t, 0x7FF)) as u32;
    lut_lookup(tmem, w, lut_offset, addr_xor, ia)
}

fn sample_ci32(tmem: &Tmem, tile: &TileInfo, s: u32, t: u32) -> Texel {
    let w = tmem.r16(half_index(tile, s.wrapping_mul(2), t, 0xFFF));
    let (a, b) = (w >> 8, w & 0xFF);
    [a, b, a, b]
}

fn sample_ci32_tlut(
    tmem: &Tmem,
    tile: &TileInfo,
    s: u32,
    t: u32,
    lut_offset: u32,
    addr_xor: u32,
    ia: bool,
) -> Texel {
    let w = tmem.r16(half_index(tile, s.wrapping_mul(2), t, 0x7FF)) as u32;
    let lut_entry = (((w >> 6) & !3) + lut_offset) ^ addr_xor;
    let word = tmem.r16(0x400 | lut_entry) as u32;
    if ia {
        convert_ia16(word)
    } else {
        convert_rgba16(word)
    }
}

fn sample_rgba8(tmem: &Tmem, tile: &TileInfo, s: u32, t: u32) -> Texel {
    [tmem.r8(byte_index(tile, s, t, 0xFFF)); 4]
}

fn sample_ia8(tmem: &Tmem, tile: &TileInfo, s: u32, t: u32) -> Texel {
    let w = tmem.r8(byte_index(tile, s, t, 0xFFF));
    let i = (w >> 4) | ((w >> 4) << 4);
    let a = (w & 0xF) | ((w & 0xF) << 4);
    [i, i, i, a]
}

fn sample_yuv16(tmem: &Tmem, tile: &TileInfo, s: u32, t: u32, chroma_x: u32) -> Texel {
    let base = line_offset(tile, t);
    let luma_off = base.wrapping_add(s) & 0x7FF;
    let chroma_off = base.wrapping_add(chroma_x.wrapping_mul(2)) & 0x7FF;
    let luma_index = luma_off ^ ((t & 1) << 2) ^ 3;
    let chroma_index = (chroma_off >> 1) ^ ((t & 1) << 1) ^ 1;
    let luma = tmem.r8(luma_index | 0x800);
    let chroma = tmem.r16(chroma_index);
    let u = (chroma >> 8) & 0xFF;
    let v = chroma & 0xFF;
    [u - 0x80, v - 0x80, luma, luma]
}

fn sample_rgba16(tmem: &Tmem, tile: &TileInfo, s: u32, t: u32) -> Texel {
    convert_rgba16(tmem.r16(half_index(tile, s.wrapping_mul(2), t, 0xFFF)) as u32)
}

fn sample_ia16(tmem: &Tmem, tile: &TileInfo, s: u32, t: u32) -> Texel {
    convert_ia16(tmem.r16(half_index(tile, s.wrapping_mul(2), t, 0xFFF)) as u32)
}

fn sample_rgba32(tmem: &Tmem, tile: &TileInfo, s: u32, t: u32) -> Texel {
    let index = half_index(tile, s.wrapping_mul(2), t, 0x7FF);
    let lo = tmem.r16(index);
    let hi = tmem.r16(index | 0x400);
    [lo >> 8, lo & 0xFF, hi >> 8, hi & 0xFF]
}

fn shift_coord_inner(coord: i32, shift: u8) -> i32 {
    // Clamp 17-bit coordinate to 16-bit coordinate here.
    let coord = coord.clamp(-0x8000, 0x7FFF);
    if shift < 11 {
        coord >> shift
    } else {
        (coord << (32 - shift as u32)) >> 16
    }
}

fn clamp_and_shift_coord(clamp_bit: bool, coord: i32, lo: i32, hi: i32, shift: u8) -> i32 {
    let coord = shift_coord_inner(coord, shift);
    if clamp_bit {
        if (coord >> 3) >= hi {
            (((hi >> 2) - (lo >> 2)) & 0x3FF) << 5
        } else {
            (coord - (lo << 3)).max(0)
        }
    } else {
        coord - (lo << 3)
    }
}

fn shift_coord(coord: i32, lo: i32, shift: u8) -> i32 {
    shift_coord_inner(coord, shift) - (lo << 3)
}

/// One 16-bit word read by the copy pipe (4 per 64-bit TMEM fetch).
fn sample_copy_word(
    tmem: &Tmem,
    tile: &TileInfo,
    mut st: (i32, i32),
    s_offset: i32,
    tlut: bool,
) -> i32 {
    let high_word = s_offset < 2;
    let replicate_8bpp = high_word && tile.size != 2 && !tlut;
    let s_shamt = (tile.size as i32).min(2);
    let large_texel = tile.size == 3;
    let idx_mask: u32 = if large_texel || tlut { 0x3FF } else { 0x7FF };

    if replicate_8bpp {
        st.0 += 2 * s_offset;
        let s0 = texel_mask_s(tile, st.0);
        let s1 = texel_mask_s(tile, st.0 + 1);
        let t = texel_mask_t(tile, st.1);
        let tbase = line_offset(tile, t as u32);
        let nib = |s: i32| -> u32 {
            (tbase.wrapping_mul(2).wrapping_add((s << s_shamt) as u32) & 0x1FFF)
                ^ ((t as u32 & 1) * 8)
        };
        let (n0, n1) = (nib(s0), nib(s1));
        let mut samp0 = tmem.r16(((n0 >> 2) & idx_mask) ^ 1);
        let mut samp1 = tmem.r16(((n1 >> 2) & idx_mask) ^ 1);
        if tile.size == 1 {
            samp0 = (samp0 >> (8 - 4 * (n0 & 2) as i32)) & 0xFF;
            samp1 = (samp1 >> (8 - 4 * (n1 & 2) as i32)) & 0xFF;
        } else if tile.size == 0 {
            samp0 = ((samp0 >> (12 - 4 * (n0 & 3) as i32)) & 0xF) * 0x11;
            samp1 = ((samp1 >> (12 - 4 * (n1 & 3) as i32)) & 0xF) * 0x11;
        } else {
            samp0 >>= 8;
            samp1 >>= 8;
        }
        (samp0 << 8) | samp1
    } else {
        st.0 += s_offset;
        let s = texel_mask_s(tile, st.0);
        let t = texel_mask_t(tile, st.1);
        let tbase = line_offset(tile, t as u32);
        let nibble = (tbase.wrapping_mul(2).wrapping_add((s << s_shamt) as u32) & 0x1FFF)
            ^ ((t as u32 & 1) * 8);
        let index = (nibble >> 2) & idx_mask;
        let mut samp = tmem.r16(index ^ 1);
        if tlut {
            if tile.size == 0 {
                samp >>= 12 - 4 * (nibble & 3) as i32;
                samp &= 0xF;
                samp |= (tile.palette as i32) << 4;
            } else {
                samp >>= 8 - 4 * (nibble & 2) as i32;
                samp &= 0xFF;
            }
            samp <<= 2;
            samp += s_offset;
            samp = tmem.r16(((samp as u32) | 0x400) ^ 1);
        }
        samp
    }
}

/// Copy-mode texel fetch. `fb_size` is 0 (4bpp), 1 (8bpp), 2 (16bpp) or 4.
pub fn sample_texture_copy(
    tmem: &Tmem,
    tile: &TileInfo,
    st: (i32, i32),
    s_offset: i32,
    tlut: bool,
    fb_size: u32,
) -> i32 {
    let s = shift_coord(st.0, tile.slo as i32, tile.shift_s) >> 5;
    let t = shift_coord(st.1, tile.tlo as i32, tile.shift_t) >> 5;
    match fb_size {
        0 => 0,
        1 => {
            let samp = sample_copy_word(tmem, tile, (s, t), s_offset >> 1, tlut);
            (samp >> (8 - 8 * (s_offset & 1))) & 0xFF
        }
        _ => sample_copy_word(tmem, tile, (s, t), s_offset, tlut),
    }
}

fn bilinear_3tap(
    t00: [i32; 2],
    t10: [i32; 2],
    t01: [i32; 2],
    t11: [i32; 2],
    frac: (i32, i32),
) -> [i32; 2] {
    let sum = frac.0 + frac.1;
    let base = if sum >= 32 { t11 } else { t00 };
    let ff = if sum >= 32 {
        (32 - frac.1, 32 - frac.0)
    } else {
        frac
    };
    let mut out = [0; 2];
    for i in 0..2 {
        let acc = (t10[i] - base[i]) * ff.0 + (t01[i] - base[i]) * ff.1 + 0x10;
        out[i] = (acc >> 5) + base[i];
    }
    out
}

/// Colour-space conversion stage (SET_CONVERT K0..K3), used when the
/// texture filter is not bilerping.
pub fn texture_convert_factors(texel_in: Texel, factors: [i32; 4]) -> Texel {
    let t = texel_in.map(|v| sext(v, 9));
    let r = t[2] + ((factors[0] * t[1] + 0x80) >> 8);
    let g = t[2] + ((factors[1] * t[0] + factors[2] * t[1] + 0x80) >> 8);
    let b = t[2] + ((factors[3] * t[0] + 0x80) >> 8);
    [r, g, b, t[2]]
}

/// Sampler configuration that is constant for one primitive.
#[derive(Clone, Copy)]
pub struct SampleMode {
    pub tlut: bool,
    pub tlut_ia: bool,
    pub sample_quad: bool,
    pub mid_texel: bool,
}

/// Fetch + filter one texel (one texture pipeline cycle).
#[allow(clippy::too_many_arguments)]
pub fn sample_texture(
    tmem: &Tmem,
    tile: &TileInfo,
    st_in: (i32, i32),
    mode: SampleMode,
    convert_one: bool,
    bilerp: bool,
    factors: [i32; 4],
    prev_cycle: Texel,
) -> Texel {
    let SampleMode {
        tlut,
        tlut_ia,
        sample_quad,
        mid_texel: mid_texel_state,
    } = mode;
    let mut st = (
        clamp_and_shift_coord(
            tile.flags & TILE_CLAMP_S != 0,
            st_in.0,
            tile.slo as i32,
            tile.shi as i32,
            tile.shift_s,
        ),
        clamp_and_shift_coord(
            tile.flags & TILE_CLAMP_T != 0,
            st_in.1,
            tile.tlo as i32,
            tile.thi as i32,
            tile.shift_t,
        ),
    );

    let frac = if sample_quad || tlut {
        (st.0 & 31, st.1 & 31)
    } else {
        (0, 0)
    };
    let mut sum_frac = frac.0 + frac.1;
    st = (st.0 >> 5, st.1 >> 5);

    let s0 = texel_mask_s(tile, st.0);
    let mut t0 = texel_mask_t(tile, st.1);
    let mut s1 = texel_mask_s(tile, st.0 + 1);
    let mut t1 = texel_mask_t(tile, st.1 + 1);

    // Very specific weird logic going on with t0 and t1.
    let tdiff = (t1 - t0).max(-255);
    t1 = (t0 & 0xFF) + tdiff;
    t0 &= 0xFF;

    let mid_texel = mid_texel_state && bilerp && frac.0 == 0x10 && frac.1 == 0x10;
    let upper_lut = sum_frac >= 0x20;
    if mid_texel {
        sum_frac = 0;
    }

    let yuv = tile.fmt == FMT_YUV;
    let mut base_st = if sum_frac >= 0x20 { (s1, t1) } else { (s0, t0) };
    let chroma_frac = ((s0 & 1) << 4) | (frac.0 >> 1);

    let mut t_base: Texel = [0; 4];
    let mut t10: Texel = [0; 4];
    let mut t01: Texel = [0; 4];
    let mut t11: Texel = [0; 4];

    let u = |v: i32| v as u32;

    if tlut {
        if !sample_quad {
            base_st = (s0, t0);
            s1 = s0;
            t1 = t0;
        }
        if tile.fmt != FMT_YUV {
            let upper = sum_frac >= 0x20;
            let addr_xor = if upper_lut { 2 } else { 1 };
            let base_off = if upper { 3 } else { 0 };
            let pal = tile.palette as u32;
            let f = |s: i32, t: i32, off: u32| -> Texel {
                match tile.size {
                    0 => sample_ci4_tlut(tmem, tile, u(s), u(t), pal, off, addr_xor, tlut_ia),
                    1 => sample_ci8_tlut(tmem, tile, u(s), u(t), off, addr_xor, tlut_ia),
                    _ => sample_ci32_tlut(tmem, tile, u(s), u(t), off, addr_xor, tlut_ia),
                }
            };
            t_base = f(base_st.0, base_st.1, base_off);
            if bilerp {
                t10 = f(s1, t0, 1);
                t01 = f(s0, t1, 2);
            }
            if mid_texel {
                t11 = f(s1, t1, 3);
            }
        }
    } else if yuv {
        let chroma_x0 = u(s0) >> 1;
        let chroma_x1 = u(s1 + (s1 - s0)) >> 1;
        t_base = sample_yuv16(tmem, tile, u(s0), u(t0), chroma_x0);
        if sample_quad {
            t10 = sample_yuv16(tmem, tile, u(s1), u(t0), chroma_x1);
            t01 = sample_yuv16(tmem, tile, u(s0), u(t1), chroma_x0);
            t11 = sample_yuv16(tmem, tile, u(s1), u(t1), chroma_x1);
        }
    } else {
        let fetch: fn(&Tmem, &TileInfo, u32, u32) -> Texel = match (tile.fmt, tile.size) {
            (FMT_RGBA, 0) | (FMT_I, 0) => sample_rgba4,
            (FMT_RGBA, 1) | (FMT_CI, 1) | (FMT_I, 1) => sample_rgba8,
            (FMT_RGBA, 2) => sample_rgba16,
            (FMT_RGBA, 3) => sample_rgba32,
            (FMT_CI, 0) => {
                // Needs the palette; handled below.
                sample_rgba4
            }
            (FMT_IA, 0) => sample_ia4,
            (FMT_IA, 1) => sample_ia8,
            (FMT_IA, 2) => sample_ia16,
            (FMT_IA, 3) => sample_ci32,
            (FMT_CI, _) | (FMT_I, _) => sample_ci32,
            // Formats 5..7 behave like I (the format field decodes as I).
            (_, 0) => sample_rgba4,
            (_, 1) => sample_rgba8,
            _ => sample_ci32,
        };
        let ci4 = tile.fmt == FMT_CI && tile.size == 0;
        let pal = tile.palette as u32;
        let f = |s: i32, t: i32| -> Texel {
            if ci4 {
                sample_ci4(tmem, tile, u(s), u(t), pal)
            } else {
                fetch(tmem, tile, u(s), u(t))
            }
        };
        t_base = f(base_st.0, base_st.1);
        if sample_quad {
            t10 = f(s1, t0);
            t01 = f(s0, t1);
        }
        if mid_texel {
            t11 = f(s1, t1);
        }
    }

    let mut accum: Texel;
    if convert_one {
        let prev = prev_cycle.map(|v| sext(v, 9));
        if sample_quad {
            let mid_rg = if yuv {
                mid_texel_state && chroma_frac == 0x10 && frac.1 == 0x10
            } else {
                mid_texel
            };
            let mid_ba = mid_texel;
            let upper_ba = sum_frac >= 32;
            let upper_rg = if yuv {
                (chroma_frac + frac.1) >= 32 && !mid_rg
            } else {
                upper_ba
            };
            let factors_rg = if upper_rg {
                (prev[1], prev[0])
            } else {
                (prev[0], prev[1])
            };
            let factors_ba = if upper_ba {
                (prev[1], prev[0])
            } else {
                (prev[0], prev[1])
            };
            let mut conv = [0i32; 4];
            for i in 0..2 {
                conv[i] = if mid_rg {
                    factors_rg.0 * (t01[i] - t11[i])
                        + factors_rg.1 * (t10[i] - t11[i])
                        + ((t_base[i] - t11[i]) << 6)
                        + 0x80
                } else {
                    let base = if upper_rg && yuv { t11[i] } else { t_base[i] };
                    factors_rg.0 * (t10[i] - base) + factors_rg.1 * (t01[i] - base) + 0x80
                };
            }
            for i in 2..4 {
                conv[i] = if mid_ba {
                    factors_ba.0 * (t01[i] - t11[i])
                        + factors_ba.1 * (t10[i] - t11[i])
                        + ((t_base[i] - t11[i]) << 6)
                        + 0x80
                } else {
                    let base = if upper_ba && yuv { t11[i] } else { t_base[i] };
                    factors_ba.0 * (t10[i] - base) + factors_ba.1 * (t01[i] - base) + 0x80
                };
            }
            accum = conv.map(|v| (v >> 8) + prev[2]);
        } else {
            accum = [prev[2]; 4];
        }
    } else if yuv {
        if sample_quad {
            let (chroma, luma);
            if bilerp {
                let mid_chroma = mid_texel_state && chroma_frac == 0x10 && frac.1 == 0x10;
                chroma = if mid_chroma {
                    [0, 1].map(|i| (t_base[i] + t10[i] + t11[i] + t01[i] + 2) >> 2)
                } else {
                    bilinear_3tap(
                        [t_base[0], t_base[1]],
                        [t10[0], t10[1]],
                        [t01[0], t01[1]],
                        [t11[0], t11[1]],
                        (chroma_frac, frac.1),
                    )
                };
                luma = if mid_texel {
                    [2, 3].map(|i| (t_base[i] + t10[i] + t11[i] + t01[i] + 2) >> 2)
                } else {
                    bilinear_3tap(
                        [t_base[2], t_base[3]],
                        [t10[2], t10[3]],
                        [t01[2], t01[3]],
                        [t11[2], t11[3]],
                        frac,
                    )
                };
            } else {
                luma = if frac.0 + frac.1 >= 32 {
                    [t11[2], t11[3]]
                } else {
                    [t_base[2], t_base[3]]
                };
                chroma = if chroma_frac + frac.1 >= 32 {
                    [t11[0], t11[1]]
                } else {
                    [t_base[0], t_base[1]]
                };
            }
            accum = [chroma[0], chroma[1], luma[0], luma[1]];
        } else {
            accum = t_base;
        }
    } else if mid_texel {
        accum = [0, 1, 2, 3].map(|i| (t_base[i] + t01[i] + t10[i] + t11[i] + 2) >> 2);
    } else if bilerp && (sample_quad || tlut) {
        let ff = if sum_frac >= 32 {
            (32 - frac.1, 32 - frac.0)
        } else {
            frac
        };
        accum = [0, 1, 2, 3].map(|i| {
            let a = (t10[i] - t_base[i]) * ff.0 + (t01[i] - t_base[i]) * ff.1 + 0x10;
            (a >> 5) + t_base[i]
        });
    } else {
        accum = t_base;
    }

    if !bilerp && !convert_one {
        accum = texture_convert_factors(accum, factors);
    }
    accum
}

/// LOD calculation for one pixel (2-cycle/LOD mode). Updates `tile0` and
/// `tile1` and returns the LOD fraction.
#[allow(clippy::too_many_arguments)]
pub fn compute_lod_2cycle(
    tile0: &mut u32,
    tile1: &mut u32,
    max_level: u32,
    min_lod: i32,
    st: (i32, i32),
    st_dx: (i32, i32),
    st_dy: (i32, i32),
    perspective_overflow: bool,
    tex_lod_en: bool,
    sharpen: bool,
    detail: bool,
) -> i32 {
    let mut magnify = false;
    let distant;
    let mut tile_offset = 0u32;
    let lod_frac;

    if perspective_overflow {
        distant = true;
        lod_frac = 0xFF;
    } else {
        let abs_ish = |v: i32| v ^ (v >> 31);
        let dx = (abs_ish(st_dx.0 - st.0), abs_ish(st_dx.1 - st.1));
        let dy = (abs_ish(st_dy.0 - st.0), abs_ish(st_dy.1 - st.1));
        let max_d = dx.0.max(dy.0).max(dx.1.max(dy.1));

        if max_d >= 0x4000 {
            distant = true;
            lod_frac = 0xFF;
            tile_offset = max_level;
        } else if max_d < 32 {
            distant = max_level == 0;
            magnify = true;
            if !sharpen && !detail {
                lod_frac = if distant { 0xFF } else { 0 };
            } else {
                lod_frac = (min_lod.max(max_d) << 3) + if sharpen { -0x100 } else { 0 };
            }
        } else {
            let v = max_d >> 5;
            let mip_base = if v > 0 {
                31 - v.leading_zeros() as i32
            } else {
                0
            };
            distant = mip_base as u32 >= max_level;
            if distant && !sharpen && !detail {
                lod_frac = 0xFF;
            } else {
                lod_frac = ((max_d << 3) >> mip_base) & 0xFF;
                tile_offset = mip_base as u32;
            }
        }
    }

    if tex_lod_en {
        if distant {
            tile_offset = max_level;
        }
        if !detail {
            *tile0 = (*tile0 + tile_offset) & 7;
            if distant || (!sharpen && magnify) {
                *tile1 = *tile0;
            } else {
                *tile1 = (*tile0 + 1) & 7;
            }
        } else {
            *tile1 = (*tile0 + tile_offset + if distant || magnify { 1 } else { 2 }) & 7;
            *tile0 = (*tile0 + tile_offset + if magnify { 0 } else { 1 }) & 7;
        }
    }
    lod_frac
}

// ---------------------------------------------------------------------------
// TMEM loads
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UploadMode {
    Tile = 0,
    Tlut = 1,
    Block = 2,
}

/// Parameters of a LOAD_* command.
#[derive(Clone, Copy, Debug)]
pub struct LoadTileInfo {
    pub image: TextureImage,
    pub slo: u32,
    pub shi: u32,
    pub tlo: u32,
    pub thi: u32,
    pub mode: UploadMode,
}

/// Normalised description of one TMEM upload (parallel-rdp `UploadInfo`).
#[derive(Clone, Copy, Debug, Default)]
struct UploadInfo {
    width: i32,
    height: i32,
    min_t_mod: f32,
    max_t_mod: f32,
    vram_addr: i32,
    vram_width: i32,
    vram_size: i32,
    vram_effective_width: i32,
    tmem_offset: i32,
    tmem_stride_words: i32,
    tmem_size: i32,
    tmem_fmt: i32,
    mode: i32,
    inv_tmem_stride_words: f32,
    dxt: i32,
}

/// RDRAM reader used by TMEM loads (addresses wrap at the RDRAM size).
struct Vram<'a> {
    rdram: &'a [u8],
    mask: usize,
    /// [`load_source_range`] of the load, checked in debug builds: the
    /// threaded RDP relies on it to order loads against RDP writes.
    #[cfg(debug_assertions)]
    bound: Option<(u32, u32)>,
}

impl Vram<'_> {
    #[inline]
    fn byte(&self, addr: i32) -> u32 {
        #[cfg(debug_assertions)]
        if let Some((start, len)) = self.bound {
            let off = (addr as u32).wrapping_sub(start) & self.mask as u32;
            debug_assert!(off < len, "TMEM load reads outside load_source_range");
        }
        self.rdram[(addr as u32 as usize) & self.mask] as u32
    }
    fn half(&self, addr: i32) -> u32 {
        (self.byte(addr) << 8) | self.byte(addr.wrapping_add(1))
    }
    /// `len` bytes, if they do not wrap at the end of RDRAM.
    fn bytes(&self, addr: i32, len: usize) -> Option<&[u8]> {
        let start = addr as u32 as usize & self.mask;
        #[cfg(debug_assertions)]
        if len != 0 {
            self.byte(addr);
            self.byte(addr.wrapping_add(len as i32 - 1));
        }
        self.rdram.get(start..start + len)
    }
    fn word(&self, addr: i32) -> u32 {
        (self.half(addr) << 16) | self.half(addr.wrapping_add(2))
    }
}

/// RDRAM bytes a LOAD_TILE / LOAD_BLOCK / LOAD_TLUT may read, as
/// `(start, length)` with `start` not yet wrapped to the RDRAM size.
/// Conservative: it covers every line of the loaded rectangle plus slack
/// for the word-aligned fetches of the TMEM gather. `None` when the load
/// reads nothing (4bpp source images are not loadable).
pub fn load_source_range(info: &LoadTileInfo) -> Option<(u32, u32)> {
    const SLACK: u32 = 64;
    let isz = info.image.size as u32;
    if isz == 0 {
        return None;
    }
    let bpp_shift = isz - 1;
    let width = info.image.width;
    let (x, y, texels, lines) = if info.mode == UploadMode::Block {
        let count = (info.shi.wrapping_sub(info.slo) + 1) & 0xFFF;
        (info.slo, info.tlo, count, 1)
    } else {
        if (info.thi >> 2) < (info.tlo >> 2) {
            return None;
        }
        let count = ((info.shi >> 2).wrapping_sub(info.slo >> 2) + 1) & 0xFFF;
        (
            info.slo >> 2,
            info.tlo >> 2,
            count,
            (info.thi >> 2) - (info.tlo >> 2) + 1,
        )
    };
    let start = info
        .image
        .addr
        .wrapping_add(width.wrapping_mul(y).wrapping_add(x) << bpp_shift);
    // Lines are `width` texels apart; each line reads up to `texels`
    // texels, rounded up to whole 64-bit words.
    let len = ((lines - 1) * width + texels + 8) << bpp_shift;
    Some((start.wrapping_sub(SLACK), len + 2 * SLACK))
}

/// Execute a LOAD_TILE / LOAD_BLOCK / LOAD_TLUT. Updates the tile's size
/// registers as a side effect, like the hardware.
pub fn load_tile(
    tmem: &mut Tmem,
    tiles: &mut [TileInfo; 8],
    tile: usize,
    info: &LoadTileInfo,
    rdram: &[u8],
) {
    // Detect no-op cases.
    if info.mode != UploadMode::Block {
        if (info.thi >> 2) < (info.tlo >> 2) {
            return;
        }
        let pixel_count = (((info.shi >> 2).wrapping_sub(info.slo >> 2)) + 1) & 0xFFF;
        if pixel_count == 0 {
            return;
        }
    } else {
        let pixel_count = (info.shi.wrapping_sub(info.slo) + 1) & 0xFFF;
        if pixel_count == 0 || pixel_count > 2048 {
            return;
        }
    }

    if info.mode == UploadMode::Tile {
        let meta = tiles[tile];
        let pixels_per_line = (((info.shi >> 2).wrapping_sub(info.slo >> 2)) + 1) & 0xFFF;
        let mut qwords_per_line = ((pixels_per_line << meta.size) + 15) >> 4;
        let isz = info.image.size as u32;
        let msz = meta.size as u32;
        if msz > isz {
            qwords_per_line <<= msz - isz;
        } else if msz < isz {
            qwords_per_line >>= isz - msz;
        }
        let bytes_per_line = (qwords_per_line * 8).max(meta.stride);
        let mut max_bytes = 0x1000;
        if meta.fmt == FMT_YUV {
            max_bytes /= 2;
        }
        let num_lines = ((info.thi >> 2) - (info.tlo >> 2)) + 1;
        let total = bytes_per_line * num_lines;
        if total > max_bytes {
            let mut lines_per_iter = max_bytes / bytes_per_line.max(1);
            lines_per_iter &= !1;
            if lines_per_iter == 0 {
                log::warn("RDP: LOAD_TILE line larger than 2 KiB of TMEM, ignored");
                return;
            }
            let mut line = 0;
            while line < num_lines {
                let n = (num_lines - line).min(lines_per_iter);
                let mut tmp = *info;
                tmp.tlo = info.tlo + (line << 2);
                tmp.thi = tmp.tlo + ((n - 1) << 2);
                load_tile_iteration(tmem, tiles, tile, &tmp, line * meta.stride, rdram);
                line += lines_per_iter;
            }
            let t = &mut tiles[tile];
            t.slo = info.slo;
            t.shi = info.shi;
            t.tlo = info.tlo;
            t.thi = info.thi;
            return;
        }
    }
    load_tile_iteration(tmem, tiles, tile, info, 0, rdram);
}

fn load_tile_iteration(
    tmem: &mut Tmem,
    tiles: &mut [TileInfo; 8],
    tile: usize,
    info: &LoadTileInfo,
    tmem_offset: u32,
    rdram: &[u8],
) {
    {
        let t = &mut tiles[tile];
        t.slo = info.slo;
        t.shi = info.shi;
        t.tlo = info.tlo;
        t.thi = info.thi;
    }
    let meta = tiles[tile];
    let isz = info.image.size;

    // TODO(N64 M3): the unsupported size/format combinations below produce
    // "insane" results on hardware and are not modelled (parallel-rdp
    // doesn't either). No known commercial content relies on them.
    if meta.fmt == FMT_YUV && (meta.size != 2 || isz != 2) {
        log::warn("RDP: YUV TMEM upload with non-16bpp size ignored");
        return;
    }
    if isz == 0 {
        log::warn("RDP: 4bpp texture image load (crashes real RDP) ignored");
        return;
    }
    if meta.size == 3 && meta.fmt != FMT_RGBA {
        return;
    }
    if info.mode == UploadMode::Tlut && meta.size == 3 {
        return;
    }
    if info.mode != UploadMode::Tlut
        && ((isz == 3 && meta.size == 1)
            || (isz == 2 && meta.size == 0)
            || (isz == 3 && meta.size == 0))
    {
        log::warn("RDP: load with mismatched texture/tile size ignored");
        return;
    }

    let mut up = UploadInfo {
        tmem_stride_words: (meta.stride >> 1) as i32,
        ..Default::default()
    };
    let mut upload_mode = info.mode;
    let (upload_x, upload_y);

    if upload_mode == UploadMode::Block {
        upload_x = info.slo;
        upload_y = info.tlo;
        let pixel_count = (info.shi.wrapping_sub(info.slo) + 1) & 0xFFF;
        let dt = info.thi;
        let max_tmem_iteration = (pixel_count - 1) >> (4 - isz as u32);
        let max_t = (max_tmem_iteration * dt) >> 11;

        if max_t != 0 {
            let mut max_before_wrap = (1u32 << 11).div_ceil(dt);
            let mut min_before_wrap = (1u32 << 11) / dt;
            let mut uneven_dt = max_before_wrap != min_before_wrap;
            if uneven_dt {
                let mut overflow_amt = dt * max_before_wrap - (1 << 11);
                overflow_amt = overflow_amt.wrapping_mul(max_t);
                if overflow_amt < dt {
                    min_before_wrap = max_before_wrap;
                    uneven_dt = false;
                }
            }
            up.dxt = (dt << 5) as i32;
            if meta.size == 3 || meta.fmt == FMT_YUV {
                up.tmem_stride_words <<= 1;
                if uneven_dt && meta.size != isz {
                    return;
                }
            }
            if meta.size > isz {
                let shamt = (meta.size - isz) as u32;
                max_before_wrap <<= shamt;
                min_before_wrap <<= shamt;
                up.dxt >>= shamt;
            } else if isz > meta.size {
                // TODO(N64 M3): LOAD_BLOCK with image bpp > tile bpp.
                log::warn("RDP: LOAD_BLOCK with image bpp > tile bpp ignored");
                return;
            }
            let max_line = max_before_wrap as i32 + (up.tmem_stride_words >> 2);
            let min_line = min_before_wrap as i32 + (up.tmem_stride_words >> 2);
            up.min_t_mod = 1.0 / max_line as f32;
            up.max_t_mod = 1.0 / min_line as f32;
            up.width = pixel_count as i32;
            up.height = 1;
            up.tmem_stride_words >>= 2;
        } else {
            up.width = pixel_count as i32;
            up.height = 1;
            up.tmem_stride_words = 0;
            upload_mode = UploadMode::Tile;
        }
    } else {
        upload_x = info.slo >> 2;
        upload_y = info.tlo >> 2;
        up.width = ((((info.shi >> 2).wrapping_sub(info.slo >> 2)) + 1) & 0xFFF) as i32;
        up.height = ((info.thi >> 2) - (info.tlo >> 2)) as i32 + 1;
    }

    if up.width == 0 {
        return;
    }

    up.vram_effective_width = match isz {
        1 => (up.width + 7) & !7,
        2 => {
            if upload_mode == UploadMode::Tlut {
                up.width
            } else {
                (up.width + 3) & !3
            }
        }
        3 => (up.width + 1) & !1,
        _ => 0,
    };

    up.width = match meta.size {
        0 => ((up.width + 15) & !15) >> 2,
        1 => ((up.width + 7) & !7) >> 1,
        2 => {
            let w = (up.width + 3) & !3;
            if meta.fmt == FMT_YUV {
                w >> 1
            } else {
                w
            }
        }
        _ => (up.width + 1) & !1,
    };

    if up.height > 1 && upload_mode == UploadMode::Tlut {
        // TODO(N64 M3): multi-line LOAD_TLUT.
        log::warn("RDP: multi-line LOAD_TLUT ignored");
        return;
    }

    let img = &info.image;
    up.vram_addr = img
        .addr
        .wrapping_add((img.width.wrapping_mul(upload_y).wrapping_add(upload_x)) << (isz as u32 - 1))
        as i32;
    up.vram_width = if upload_mode == UploadMode::Block {
        up.vram_effective_width
    } else {
        img.width as i32
    };
    up.vram_size = isz as i32;
    up.tmem_offset = ((meta.offset + tmem_offset) & 0xFFF) as i32;
    up.tmem_size = meta.size as i32;
    up.tmem_fmt = meta.fmt as i32;
    up.mode = upload_mode as i32;
    up.inv_tmem_stride_words = 1.0 / up.tmem_stride_words as f32;

    let vram = Vram {
        rdram,
        mask: rdram.len() - 1,
        #[cfg(debug_assertions)]
        bound: load_source_range(info),
    };
    apply_upload(tmem, &up, &vram);
}

/// Apply one upload to TMEM.
fn apply_upload(tmem: &mut Tmem, info: &UploadInfo, vram: &Vram) {
    #[cfg(test)]
    let mut expected = tmem.clone();
    if !copy(tmem, info, vram).unwrap_or(false) {
        gather(tmem, info, vram);
    }
    #[cfg(test)]
    {
        gather(&mut expected, info, vram);
        assert!(tmem.words == expected.words, "copied wrongly: {info:?}");
    }
}

/// Apply an upload that only copies 64-bit words, or 16-bit words four times
/// for a palette, which is what nearly all of them do. Returns nothing or
/// false if this one is different, and it is left to [`gather`].
fn copy(tmem: &mut Tmem, info: &UploadInfo, vram: &Vram) -> Option<bool> {
    let first = (info.tmem_offset >> 1) as usize;
    let words = &mut tmem.words;
    if info.mode == UploadMode::Tlut as i32 {
        if (info.vram_size, info.tmem_size) != (2, 0) || info.vram_addr & 1 != 0 {
            return None;
        }
        let entries = info.vram_effective_width.min(512) as usize;
        let colors = vram.bytes(info.vram_addr, 2 * entries)?;
        for (n, &color) in colors.as_chunks().0.iter().enumerate() {
            let to = (first + 4 * n) & 0x7FC;
            words[to..to + 4].fill(u16::from_be_bytes(color));
        }
        return Some(true);
    }
    let block = info.mode == UploadMode::Block as i32;
    if info.tmem_size != info.vram_size
        || !matches!(info.tmem_size, 1 | 2)
        || info.tmem_fmt == FMT_YUV as i32
        || block && info.tmem_stride_words != 0
    {
        return None;
    }
    let pitch = info.vram_width << (info.vram_size - 1);
    let line = |y: i32| {
        let address = info.vram_addr.wrapping_add(y.wrapping_mul(pitch));
        vram.bytes(address, 2 * info.width as usize)
    };
    // Look first: TMEM must not change if a line cannot be copied.
    if (0..info.height).any(|y| line(y).is_none()) {
        return None;
    }
    // Lines can be longer than the stride: the next one wins.
    for y in 0..info.height {
        let start = (y * info.tmem_stride_words) as usize;
        for (n, bytes) in line(y)?.as_chunks::<8>().0.iter().enumerate() {
            if start + 4 * n >= 2048 {
                break;
            }
            // Halves of the 64-bit words of odd lines are swapped.
            let odd = if block {
                (n as i32).wrapping_mul(info.dxt) >> 16
            } else {
                y
            } & 1;
            let half = |k: usize| u16::from_be_bytes([bytes[2 * k], bytes[2 * k + 1]]);
            let word = [half(1), half(0), half(3), half(2)];
            let to = (first + start + 4 * n) & 0x7FC;
            if odd != 0 {
                words[to..to + 4].copy_from_slice(&[word[2], word[3], word[0], word[1]]);
            } else {
                words[to..to + 4].copy_from_slice(&word);
            }
        }
    }
    Some(true)
}

/// Apply any upload. This is parallel-rdp's formulation (each TMEM word finds
/// the RDRAM word that writes it last), executed for all 2048 TMEM words.
fn gather(tmem: &mut Tmem, info: &UploadInfo, vram: &Vram) {
    let yuv = info.tmem_fmt == FMT_YUV as i32;
    for gid in 0..2048u32 {
        let tmem16_index = (gid ^ 1) as i32;
        let upper = tmem16_index >= 0x400;
        let value = if info.mode == UploadMode::Tlut as i32 {
            update_tmem_lut(info, tmem16_index, vram)
        } else if info.tmem_size == 3 || yuv {
            update_tmem_32(info, tmem16_index & 0x3FF, upper, yuv, vram)
        } else {
            update_tmem_16(info, tmem16_index, vram)
        };
        if let Some(v) = value {
            tmem.words[gid as usize] = v as u16;
        }
    }
}

fn compute_upload_t(offset: i32, inv_stride: f32) -> i32 {
    ((offset as f32 + 0.5) * inv_stride) as i32
}

fn read_vram16(vram: &Vram, rdram_addr: i32) -> u32 {
    vram.half(rdram_addr)
}

// Branches mirror parallel-rdp's shader structure (early returns per case).
#[allow(clippy::needless_late_init)]
fn update_tmem_32(
    info: &UploadInfo,
    tmem16_index: i32,
    upper_tmem: bool,
    yuv: bool,
    vram: &Vram,
) -> Option<u32> {
    let tmem16_offset = (info.tmem_offset & 0x7FF) >> 1;
    let stride = info.tmem_stride_words;
    let mut pixel_offset = (tmem16_index - tmem16_offset) & 0x3FF;
    let (mut upload_x, mut upload_y);
    let mut upload_x_xor = 0;

    if info.mode == UploadMode::Block as i32 {
        let word_offset = pixel_offset >> 1;
        if stride == 0 {
            let first = word_offset & !1;
            let second = first + 1;
            let first_t = (first.wrapping_mul(info.dxt)) >> 16;
            let second_t = (second.wrapping_mul(info.dxt)) >> 16;
            if first_t != second_t {
                let first_wi = first ^ (first_t & 1);
                let second_wi = second ^ (second_t & 1);
                if second_wi == word_offset {
                    upload_x_xor = (second_t & 1) << 1;
                } else if first_wi == word_offset {
                    upload_x_xor = (first_t & 1) << 1;
                } else {
                    return None;
                }
            } else {
                upload_x_xor ^= (first_t & 1) << 1;
            }
        } else {
            let mut min_t = compute_upload_t(word_offset & !1, info.min_t_mod);
            let mut max_t = compute_upload_t(word_offset | 1, info.max_t_mod);
            let max_cand = (word_offset | 1) - stride * min_t;
            let min_cand = (word_offset & !1) - stride * max_t;
            min_t = min_t.max((min_cand.wrapping_mul(info.dxt)) >> 16);
            max_t = max_t.min((max_cand.wrapping_mul(info.dxt)) >> 16);
            let mut found = false;
            let mut t = max_t;
            while t >= min_t {
                let c_first = (word_offset & !1) - stride * t;
                let c_second = (word_offset | 1) - stride * t;
                let t_first = (c_first.wrapping_mul(info.dxt)) >> 16;
                let t_second = (c_second.wrapping_mul(info.dxt)) >> 16;
                if ((c_second + t_second * stride) ^ (t_second & 1)) == word_offset {
                    found = true;
                    pixel_offset = (c_second << 1) + (pixel_offset & 1);
                    break;
                } else if ((c_first + t_first * stride) ^ (t_first & 1)) == word_offset {
                    found = true;
                    pixel_offset = (c_first << 1) + (pixel_offset & 1);
                    break;
                }
                t -= 1;
            }
            if !found {
                return None;
            }
        }
        upload_x = pixel_offset;
        upload_y = 0;
    } else if stride == 0 {
        upload_x = pixel_offset;
        upload_y = info.height - 1;
    } else {
        upload_y = compute_upload_t(pixel_offset, info.inv_tmem_stride_words);
        upload_x = pixel_offset - upload_y * stride;
        if upload_y >= info.height {
            upload_x += stride * (upload_y - info.height + 1);
            upload_y = info.height - 1;
        }
    }

    let last_line_x = upload_x ^ ((upload_y & 1) << 1);
    if last_line_x >= info.width && upload_y > 0 {
        upload_y -= 1;
        upload_x += stride;
    }

    upload_x ^= ((upload_y & 1) << 1) | upload_x_xor;

    let iteration_offset;
    if info.vram_size == 3 || yuv {
        iteration_offset = 4 * (upload_x & !1);
    } else if info.vram_size == 2 {
        if upload_x & 2 != 0 {
            if upload_y > 0 {
                upload_y -= 1;
                upload_x += stride;
                upload_x ^= 2;
            } else {
                return None;
            }
        }
        iteration_offset = 2 * (upload_x & !1);
    } else if info.vram_size == 1 {
        let mut i = 0;
        while i < 4 && upload_y > 0 && (upload_x & 6) != 0 {
            upload_y -= 1;
            upload_x += stride;
            upload_x ^= 2;
            i += 1;
        }
        if upload_x & 6 != 0 {
            return None;
        }
        iteration_offset = upload_x & !1;
    } else {
        return None;
    }

    if upload_x >= info.width {
        return None;
    }

    let line_addr = info
        .vram_addr
        .wrapping_add((upload_y.wrapping_mul(info.vram_width)) << (info.vram_size - 1));
    let rdram_addr = line_addr + iteration_offset + 4 * (upload_x & 1);
    let word = vram.word(rdram_addr);

    Some(if yuv {
        if upper_tmem {
            let y0 = (word >> 16) & 0xFF;
            let y1 = word & 0xFF;
            (y0 << 8) | y1
        } else {
            let u = (word >> 24) & 0xFF;
            let v = (word >> 8) & 0xFF;
            (u << 8) | v
        }
    } else {
        (word >> (16 - 16 * upper_tmem as u32)) & 0xFFFF
    })
}

fn update_tmem_16(info: &UploadInfo, tmem16_index: i32, vram: &Vram) -> Option<u32> {
    let tmem16_offset = (info.tmem_offset & 0xFFF) >> 1;
    let stride = info.tmem_stride_words;
    let mut pixel_offset = (tmem16_index - tmem16_offset) & 0x7FF;
    let (mut upload_x, mut upload_y);
    let mut upload_x_xor = 0;

    if info.mode == UploadMode::Block as i32 {
        let word_offset = pixel_offset >> 2;
        if stride == 0 {
            upload_x_xor = (((word_offset.wrapping_mul(info.dxt)) >> 16) & 1) << 1;
        } else {
            let mut min_t = compute_upload_t(word_offset, info.min_t_mod);
            let mut max_t = compute_upload_t(word_offset, info.max_t_mod);
            let max_cand = word_offset - stride * min_t;
            let min_cand = word_offset - stride * max_t;
            min_t = min_t.max((min_cand.wrapping_mul(info.dxt)) >> 16);
            max_t = max_t.min((max_cand.wrapping_mul(info.dxt)) >> 16);
            let mut found = false;
            let mut t = max_t;
            while t >= min_t {
                let cand = word_offset - stride * t;
                let computed_t = (cand.wrapping_mul(info.dxt)) >> 16;
                if cand + computed_t * stride == word_offset {
                    found = true;
                    upload_x_xor = (computed_t & 1) << 1;
                    pixel_offset = (cand << 2) + (pixel_offset & 3);
                }
                t -= 1;
            }
            if !found {
                return None;
            }
        }
        upload_x = pixel_offset;
        upload_y = 0;
    } else if stride == 0 {
        upload_x = pixel_offset;
        upload_y = info.height - 1;
    } else {
        upload_y = compute_upload_t(pixel_offset, info.inv_tmem_stride_words);
        upload_x = pixel_offset - upload_y * stride;
        if upload_y >= info.height {
            upload_x += stride * (upload_y - info.height + 1);
            upload_y = info.height - 1;
        }
    }

    let iteration_offset;
    if info.tmem_size != info.vram_size {
        if info.vram_size - info.tmem_size == 1 {
            let mut off = (upload_x & !3) * 4;
            if (upload_x & !3) + 2 < (info.vram_effective_width >> (3 - info.vram_size)) {
                off += 8;
            }
            iteration_offset = off;
        } else if info.tmem_size == 2 && info.vram_size == 1 {
            if upload_x & 4 != 0 {
                if (stride & 4) != 0 && upload_y > 0 {
                    upload_y -= 1;
                    upload_x += stride;
                } else {
                    return None;
                }
            }
            iteration_offset = upload_x & !3;
        } else {
            return None;
        }
    } else {
        iteration_offset = (upload_x & !3) * 2;
    }

    if upload_x >= info.width {
        return None;
    }

    let line_addr = info
        .vram_addr
        .wrapping_add((upload_y.wrapping_mul(info.vram_width)) << (info.vram_size - 1));
    upload_x ^= ((upload_y & 1) << 1) | upload_x_xor;
    let rdram_addr = line_addr + iteration_offset + 2 * (upload_x & 3);
    Some(read_vram16(vram, rdram_addr))
}

// Branches mirror parallel-rdp's shader structure (early returns per case).
#[allow(clippy::needless_late_init)]
fn update_tmem_lut(info: &UploadInfo, tmem16_index: i32, vram: &Vram) -> Option<u32> {
    let tmem16_offset = (info.tmem_offset & 0xFFF) >> 1;
    let pixel_offset = (tmem16_index - tmem16_offset) & 0x7FF;
    let diff = info.vram_size - info.tmem_size;
    let splat;

    if diff == 2 {
        let s = (pixel_offset >> 2) << (info.vram_size - 2);
        if s >= info.vram_effective_width {
            return None;
        }
        splat = s;
    } else if diff == 1 {
        if pixel_offset & 4 != 0 {
            return None;
        }
        let shamt = info.tmem_size + if info.vram_size == 2 { 2 } else { 0 };
        let s = (pixel_offset & !7) >> shamt;
        if s >= info.vram_effective_width {
            return None;
        }
        splat = s;
    } else if diff == 0 {
        if pixel_offset & 0xC != 0 {
            return None;
        }
        let shamt = info.tmem_size + if info.vram_size == 2 { 2 } else { 0 };
        let s = (pixel_offset & !3) >> shamt;
        if s >= info.vram_effective_width {
            return None;
        }
        splat = s;
    } else if diff == -1 {
        if pixel_offset & 0x1C != 0 {
            return None;
        }
        let s = (pixel_offset >> info.tmem_size) & !7;
        if s >= info.vram_effective_width {
            return None;
        }
        splat = s;
    } else {
        // 4bpp tile, 32bpp VRAM. Mirrored writes.
        let span_iteration = (pixel_offset >> 2) * 2;
        let mut span_pixel = span_iteration * 2;
        if span_pixel + 2 < info.vram_effective_width {
            span_pixel += 2;
        }
        if span_pixel >= info.vram_effective_width {
            return None;
        }
        splat = span_pixel;
    }

    let mut rdram_addr = info.vram_addr.wrapping_add(splat << (info.vram_size - 1));
    // Odd behaviour with unaligned TLUT uploads.
    rdram_addr += 2 * (rdram_addr & 1) * (pixel_offset & 3);
    Some(read_vram16(vram, rdram_addr))
}

mod log {
    use emu_core::logging::{log, LogCategory, LogLevel};

    pub fn warn(msg: &'static str) {
        log(LogCategory::PPU, LogLevel::Warn, || msg.to_string());
    }
}
