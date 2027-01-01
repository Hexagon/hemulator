// The pixel pipeline of raster.rs and texture.rs for the graphics card, in the resolution of
// the console and in two or four times that. It gives the same pixels in the first, so a
// change in one belongs in the other too. Ported from parallel-rdp (MIT, see
// packaging/licenses/third-party.txt), which has the rules for the higher ones.

// A program for each kind of primitives finds the color, depth and coverage of their pixels,
// square by square and in any order. Another one blends those of a square in the right order.

struct Pass {
    /// Places of the images in `image`, in the resolution of the console and in the other one
    color: vec2<u32>,
    depth: vec2<u32>,
    /// In pixels of the console
    width: u32,
    height: u32,
    /// Pixels in each direction for one of the console: 2 or 4
    scale: u32,
    /// Lowest bits of the number of the image's first pixel in RDRAM
    phase: u32,
    /// Where the squares of this pass start in `data`
    start: u32,
    /// Where the primitives of the squares are
    primitives: u32,
}

/// 16-bit pixels have their 9th bits in bits 16 and 17.
@group(0) @binding(0) var<storage, read_write> image: array<u32>;
@group(0) @binding(1) var<storage, read> data: array<u32>;
@group(0) @binding(2) var<storage, read> tables: array<u32>;
@group(0) @binding(3) var<uniform> job: Pass;
/// What the first programs leave for the last one: 256 pixels for each primitive in a square.
/// The color, then the depth in bits 0 to 17, the coverage from 18 on and the alpha of the
/// shade from 22 on. Or a word for memory, with IS_WORD.
@group(0) @binding(4) var<storage, read_write> pixels: array<vec2<u32>>;

const IS_THERE: u32 = 0x80000000u;
const IS_WORD: u32 = 0x40000000u;
/// A square in the resolution of the console
const IS_NATIVE: u32 = 0x80000000u;
/// The primitive fills the whole square.
const IS_FILLED: u32 = 0x80000000u;
/// The pixels are those in the resolution of the console.
const IS_COARSE: u32 = 0x40000000u;
/// Only the lines that the primitive has on the console count.
const HAS_HALF: u32 = 0x20000000u;

const TILE: u32 = 16u;

// A program for one kind of primitives has what they have in common as constants.
override IS_FIXED: bool = false;
override FIXED_FLAGS: u32 = 0u;
override FIXED_DITHER: u32 = 0u;
override FIXED_RGB0: u32 = 0u;
override FIXED_ALPHA0: u32 = 0u;
override FIXED_RGB1: u32 = 0u;
override FIXED_ALPHA1: u32 = 0u;
override FIXED_RECTANGLE: bool = false;
/// And what is the same for all in a pass
override FORMAT_OF_IMAGE: u32 = 2u;
override HAS_DEPTH: bool = true;
override HAS_TWO_BLENDS: bool = true;
/// Format and size of the tiles, or 0xFFFF if they have different ones
override FIXED_TILE: u32 = 0xFFFFu;

// Places in `tables`
const DITHER: u32 = 64u;
const BLENDER: u32 = 96u;

// RAST_* in mod.rs, and the last ones of sharp.rs
const INTERLACE: u32 = 1u;
const AA: u32 = 4u;
const PERSPECTIVE: u32 = 8u;
const TLUT: u32 = 16u;
const TLUT_IA: u32 = 32u;
const CVG_TIMES_ALPHA: u32 = 64u;
const ALPHA_CVG_SELECT: u32 = 128u;
const MULTI_CYCLE: u32 = 256u;
const TEX_LOD: u32 = 512u;
const SHARPEN: u32 = 1024u;
const DETAIL: u32 = 2048u;
const FILL: u32 = 4096u;
const COPY: u32 = 8192u;
const SAMPLE_QUAD: u32 = 0x4000u;
const ALPHA_TEST: u32 = 0x8000u;
const ALPHA_TEST_DITHER: u32 = 0x10000u;
const MID_TEXEL: u32 = 0x20000u;
const USES_TEXEL0: u32 = 0x40000u;
const USES_TEXEL1: u32 = 0x80000u;
const PIPELINED: u32 = 0x100000u;
const USES_LOD: u32 = 0x200000u;
const CONVERT_ONE: u32 = 0x400000u;
const BILERP0: u32 = 0x800000u;
const BILERP1: u32 = 0x1000000u;
const NEEDS_NOISE: u32 = 0x2000000u;
const NEEDS_NOISE_TWICE: u32 = 0x4000000u;

// DB_*
const DEPTH_TEST: u32 = 1u;
const DEPTH_UPDATE: u32 = 2u;
const FORCE_BLEND: u32 = 8u;
const IMAGE_READ: u32 = 16u;
const COLOR_ON_CVG: u32 = 32u;
const BLEND_TWICE: u32 = 64u;
const BLEND_AA: u32 = 128u;
const DITHERED: u32 = 256u;

// TRI_*, and that it is a rectangle
const FLIP: u32 = 1u;
const DO_OFFSET: u32 = 2u;
const SKIP_XFRAC: u32 = 4u;
const ONE_FIELD: u32 = 8u;
const KEEP_ODD: u32 = 16u;
const RECTANGLE: u32 = 32u;

// Places in a primitive
const SETUP: u32 = 4u;
const ATTRIBUTES: u32 = 15u;

// Places in a state
const COMBINER: u32 = 3u;
const CONSTANTS: u32 = 7u;
const BLEND_MODES: u32 = 15u;
const FOG: u32 = 17u;
const BLEND: u32 = 18u;
const FILL_COLOR: u32 = 19u;
const MIN_LOD: u32 = 20u;
const FACTORS: u32 = 21u;
const SCISSOR: u32 = 25u;
const FORMAT: u32 = 29u;

const RGBA16: u32 = 2u;
const IA16: u32 = 3u;
const RGBA32: u32 = 4u;

// The primitive at hand
var<private> prim: u32;
var<private> state: u32;
var<private> flags: u32;
var<private> shape: u32;
var<private> tmem: u32;
var<private> scale: i32;
/// Its logarithm
var<private> fine: u32;
var<private> noise: u32;

// The tile that is being read
var<private> tile: u32;
var<private> tile_offset: u32;
var<private> tile_stride: u32;
var<private> tile_format: u32;
var<private> tile_size: u32;
var<private> palette: u32;

fn has(bit: u32) -> bool {
    return (select(flags, FIXED_FLAGS, IS_FIXED) & bit) != 0u;
}

fn dither_modes() -> u32 {
    if IS_FIXED {
        return FIXED_DITHER;
    }
    return data[state + 1u] & 255u;
}

fn combiner_word(n: u32) -> u32 {
    if IS_FIXED {
        switch n {
            case 0u: { return FIXED_RGB0; }
            case 1u: { return FIXED_ALPHA0; }
            case 2u: { return FIXED_RGB1; }
            default: { return FIXED_ALPHA1; }
        }
    }
    return data[state + COMBINER + n];
}

fn signed(at: u32) -> i32 {
    return bitcast<i32>(data[at]);
}

fn four(at: u32) -> vec4<i32> {
    return vec4<i32>(signed(at), signed(at + 1u), signed(at + 2u), signed(at + 3u));
}

fn splat(v: u32) -> vec4<u32> {
    return vec4<u32>(v);
}

fn unpack(value: u32) -> vec4<i32> {
    return vec4<i32>((vec4<u32>(value) >> vec4<u32>(24u, 16u, 8u, 0u)) & vec4<u32>(255u));
}

fn byte(value: u32, n: u32) -> u32 {
    return (value >> (n * 8u)) & 255u;
}

fn sext9(v: vec4<i32>) -> vec4<i32> {
    return (v << splat(23u)) >> splat(23u);
}

fn clamp_9bit(c: vec4<i32>) -> vec4<i32> {
    return clamp(sext9(c - 0x80) + 0x80, vec4<i32>(0), vec4<i32>(255));
}

// Lines and coverage ----------------------------------------------------------

struct Span {
    left: vec4<i32>,
    right: vec4<i32>,
    start: i32,
    end: i32,
    is_valid: bool,
}

fn quantize(x: vec4<i32>) -> vec4<i32> {
    return (x >> splat(12u)) | select(vec4<i32>(0), vec4<i32>(1), (x & vec4<i32>(0xFFF)) != vec4<i32>(0));
}

fn span_of(y: i32) -> Span {
    let at = prim + SETUP;
    let xh0 = signed(at);
    let xm0 = signed(at + 1u);
    let xl0 = signed(at + 2u);
    let yh = signed(at + 3u);
    let ym = signed(at + 4u);
    let yl = signed(at + 5u);
    let s = state + SCISSOR;
    let ys = vec4<i32>(y * 4) + vec4<i32>(0, 1, 2, 3);
    let base = (yh & ~3) * scale;
    let xh_all = vec4<i32>(xh0 * scale) + (ys - base) * signed(at + 6u);
    let xm_all = vec4<i32>(xm0 * scale) + (ys - base) * signed(at + 7u);
    let xl_all = vec4<i32>(xl0 * scale) + (ys - ym * scale) * signed(at + 8u);
    let cut = splat(5u - fine);
    let xl = quantize((select(xl_all, xm_all, ys < vec4<i32>(ym * scale)) << cut) >> cut);
    let xh = quantize((xh_all << cut) >> cut);
    let flip = (shape & FLIP) != 0u;
    let left = select(xl, xh, flip);
    let right = select(xh, xl, flip);
    let low = vec4<i32>(signed(s) * 2 * scale);
    let high = vec4<i32>(signed(s + 2u) * 2 * scale);
    let first = max(yh, signed(s + 1u)) * scale;
    let last = min(yl, signed(s + 3u)) * scale;
    let bad = ((left >> splat(1u)) > (right >> splat(1u))) | (ys < vec4<i32>(first)) | (ys >= vec4<i32>(last));
    let is_over = all(min(left, right) >= high);
    let is_under = all(max(left, right) < low);
    var span: Span;
    span.left = select(min(max(left, low), high), vec4<i32>(0xFFFF), bad);
    span.right = select(min(max(right, low), high), vec4<i32>(0), bad);
    span.start = min(min(span.left.x, span.left.y), min(span.left.z, span.left.w)) >> 3u;
    span.end = max(max(span.right.x, span.right.y), max(span.right.z, span.right.w)) >> 3u;
    span.is_valid = !all(bad) && !is_over && !is_under;
    if (shape & ONE_FIELD) != 0u && u32((y >> fine) & 1) != ((shape / KEEP_ODD) & 1u) {
        span.is_valid = false;
    }
    return span;
}

fn coverage_at(span: Span, x: i32) -> u32 {
    let xs = vec4<i32>((x << 3u) & 0xFFFF) + vec4<i32>(0, 4, 2, 6);
    let low = (xs >= span.left.xxyy) & (xs < span.right.xxyy);
    let high = (xs >= span.left.zzww) & (xs < span.right.zzww);
    let bits = vec4<u32>(1u, 2u, 4u, 8u);
    return dot(select(splat(0u), bits, low), splat(1u)) | (dot(select(splat(0u), bits, high), splat(1u)) << 4u);
}

/// Color or texture coordinates at the start of a line, and the column that is for
struct Start {
    values: vec4<i32>,
    x: i32,
}

fn steps(value: vec4<i32>, n: i32) -> vec4<i32> {
    return value * (n >> fine) + (value >> splat(fine)) * (n & (scale - 1));
}

fn start_of(y: i32, at: u32) -> Start {
    let setup = prim + SETUP;
    let dy = y - (signed(setup + 3u) >> 2u) * scale;
    let dxhdy = signed(setup + 6u);
    var xh = signed(setup) * scale + dy * (dxhdy << 2u);
    let dx = four(at + 4u);
    let de = four(at + 8u);
    var offset = vec4<i32>(0);
    if (shape & DO_OFFSET) != 0u {
        xh += 3 * scale * dxhdy;
        let deh = de & vec4<i32>(~0x1FF);
        let dyh = four(at + 12u) & vec4<i32>(~0x1FF);
        offset = deh - (deh >> splat(2u)) - dyh + (dyh >> splat(2u));
    }
    let part = select((xh >> 7u) & 0xFF, 0, (shape & SKIP_XFRAC) != 0u);
    let along = four(at) + steps(de, dy);
    let back = steps((dx >> splat(8u)) & vec4<i32>(~1), part);
    var start: Start;
    start.values = ((along & vec4<i32>(~0x1FF)) + offset - back) & vec4<i32>(~0x3FF);
    start.x = xh >> 15u;
    return start;
}

// Textures --------------------------------------------------------------------

fn read16(index: u32) -> u32 {
    let i = index & 0x7FFu;
    return (data[tmem + (i >> 1u)] >> ((i & 1u) * 16u)) & 0xFFFFu;
}

fn read8(index: u32) -> u32 {
    return (read16(index >> 1u) >> ((index & 1u) * 8u)) & 255u;
}

/// The place in the texture memory, or in its lower half.
///
/// Direct3D's compiler loses the highest bit of `(value & select(mask, mask >> 1u, is_half)) >> 1u`.
fn wrapped(value: u32, mask: u32, is_half: bool) -> u32 {
    if is_half {
        return value % ((mask + 1u) / 2u);
    }
    return value % (mask + 1u);
}

fn use_tile(number: u32) {
    tile = data[prim + 14u] + (number & 7u) * 8u;
    tile_offset = data[tile + 4u];
    tile_stride = data[tile + 5u];
    let kind = data[tile + 6u];
    tile_format = byte(kind, 0u);
    tile_size = byte(kind, 1u);
    if FIXED_TILE != 0xFFFFu {
        tile_format = FIXED_TILE & 255u;
        tile_size = FIXED_TILE >> 8u;
    }
    palette = byte(kind, 2u);
}

/// Wrap and mirror: `axis` is 0 for S and 1 for T.
fn masked(value: i32, axis: u32) -> i32 {
    let bits = (data[tile + 7u] >> (axis * 8u)) & 15u;
    if bits == 0u {
        return value;
    }
    let mask = i32(1u << bits);
    var v = value;
    if (byte(data[tile + 6u], 3u) & (2u << (axis * 2u))) != 0u {
        v ^= max((v & mask) - 1, 0);
    }
    return v & (mask - 1);
}

fn shifted(coordinate: i32, axis: u32) -> i32 {
    let shift = (data[tile + 7u] >> (axis * 8u + 4u)) & 15u;
    let c = clamp(coordinate, -0x8000, 0x7FFF);
    if shift < 11u {
        return c >> shift;
    }
    return (c << (32u - shift)) >> 16u;
}

fn clamped(coordinate: i32, axis: u32) -> i32 {
    let low = signed(tile + axis * 2u);
    let high = signed(tile + axis * 2u + 1u);
    let c = shifted(coordinate, axis);
    if (byte(data[tile + 6u], 3u) & (1u << (axis * 2u))) != 0u {
        if (c >> 3u) >= high {
            return (((high >> 2u) - (low >> 2u)) & 0x3FF) << 5u;
        }
        return max(c - (low << 3u), 0);
    }
    return c - (low << 3u);
}

fn rgba16(word: u32) -> vec4<i32> {
    let c = (splat(word) >> vec4<u32>(11u, 6u, 1u, 0u)) & splat(31u);
    let rgb = (c << splat(3u)) | (c >> splat(2u));
    return vec4<i32>(vec3<i32>(rgb.xyz), i32((word & 1u) * 255u));
}

fn ia16(word: u32) -> vec4<i32> {
    return vec4<i32>(vec3<i32>(i32(word >> 8u)), i32(word & 255u));
}

/// `lut` is the place in an entry of the palette and `lut_xor` the order of those.
fn texel(s: i32, t: i32, lut: u32, lut_xor: u32) -> vec4<i32> {
    let is_lut = has(TLUT);
    let odd = u32(t) & 1u;
    let line = tile_offset + tile_stride * u32(t);
    let is_half = is_lut || (tile_size == 3u && tile_format == 0u);
    var word: u32;
    if tile_size == 0u {
        let index = wrapped(line + (u32(s) >> 1u), 0xFFFu, is_half) ^ (odd << 2u) ^ 3u;
        word = (read8(index) >> ((~u32(s) & 1u) * 4u)) & 15u;
    } else if tile_size == 1u {
        word = read8(wrapped(line + u32(s), 0xFFFu, is_half) ^ (odd << 2u) ^ 3u);
    } else {
        let index = (wrapped(line + u32(s) * 2u, 0xFFFu, is_half) >> 1u) ^ (odd << 1u) ^ 1u;
        word = read16(index);
        if !is_lut && tile_size == 3u && tile_format == 0u {
            let high = read16(index | 0x400u);
            return vec4<i32>(vec4<u32>(word >> 8u, word & 255u, high >> 8u, high & 255u));
        }
    }
    if is_lut {
        var entry: u32;
        if tile_size == 0u {
            entry = (word | (palette << 4u)) << 2u;
        } else if tile_size == 1u {
            entry = word << 2u;
        } else {
            entry = (word >> 6u) & ~3u;
        }
        let color = read16(0x400u | ((entry + lut) ^ lut_xor));
        if has(TLUT_IA) {
            return ia16(color);
        }
        return rgba16(color);
    }
    if tile_size == 0u {
        if tile_format == 3u {
            let i = word & 14u;
            return vec4<i32>(vec3<i32>(i32((i << 4u) | (i << 1u) | (i >> 2u))), i32((word & 1u) * 255u));
        }
        if tile_format == 2u {
            return vec4<i32>(i32(word | (palette << 4u)));
        }
        return vec4<i32>(i32(word * 17u));
    }
    if tile_size == 1u {
        if tile_format == 3u {
            return vec4<i32>(vec3<i32>(i32((word >> 4u) * 17u)), i32((word & 15u) * 17u));
        }
        return vec4<i32>(i32(word));
    }
    if tile_size == 2u {
        if tile_format == 0u {
            return rgba16(word);
        }
        if tile_format == 3u {
            return ia16(word);
        }
    }
    let pair = vec2<i32>(i32(word >> 8u), i32(word & 255u));
    return pair.xyxy;
}

fn converted(value: vec4<i32>) -> vec4<i32> {
    let t = sext9(value);
    let k = four(state + FACTORS);
    return vec4<i32>(
        t.z + ((k.x * t.y + 0x80) >> 8u),
        t.z + ((k.y * t.x + k.z * t.y + 0x80) >> 8u),
        t.z + ((k.w * t.x + 0x80) >> 8u),
        t.z,
    );
}

fn sampled(st: vec2<i32>, bilerp: bool) -> vec4<i32> {
    let quad = has(SAMPLE_QUAD);
    let lut = has(TLUT);
    let at = vec2<i32>(clamped(st.x, 0u), clamped(st.y, 1u));
    var part = vec2<i32>(0);
    if quad || lut {
        part = at & vec2<i32>(31);
    }
    let whole = at >> vec2<u32>(5u);
    let s0 = masked(whole.x, 0u);
    var s1 = masked(whole.x + 1, 0u);
    var t0 = masked(whole.y, 1u);
    var t1 = masked(whole.y + 1, 1u);
    let down = max(t1 - t0, -255);
    t1 = (t0 & 255) + down;
    t0 &= 255;
    let middle = has(MID_TEXEL) && bilerp && part.x == 16 && part.y == 16;
    let sum = part.x + part.y;
    let lut_xor = select(1u, 2u, sum >= 32);
    let upper = sum >= 32 && !middle;
    var base_s = select(s0, s1, upper);
    var base_t = select(t0, t1, upper);
    if lut && !quad {
        base_s = s0;
        base_t = t0;
        s1 = s0;
        t1 = t0;
    }
    let base = texel(base_s, base_t, select(0u, 3u, upper), lut_xor);
    if !bilerp {
        return converted(base);
    }
    if !quad && !lut {
        return base;
    }
    let right = texel(s1, t0, 1u, lut_xor);
    let below = texel(s0, t1, 2u, lut_xor);
    if middle {
        return (base + right + below + texel(s1, t1, 3u, lut_xor) + 2) >> splat(2u);
    }
    let f = select(part, vec2<i32>(32) - part.yx, upper);
    return (((right - base) * f.x + (below - base) * f.y + 16) >> splat(5u)) + base;
}

fn nibble_at(line: u32, s: i32, odd: u32) -> u32 {
    return ((line * 2u + u32(s << min(tile_size, 2u))) & 0x1FFFu) ^ (odd * 8u);
}

/// A word of a texture in copy mode
fn copied(st: vec2<i32>, offset: i32) -> u32 {
    let lut = has(TLUT);
    var s = (shifted(st.x, 0u) - (signed(tile) << 3u)) >> 5u;
    let t = masked((shifted(st.y, 1u) - (signed(tile + 2u) << 3u)) >> 5u, 1u);
    let line = tile_offset + tile_stride * u32(t);
    let odd = u32(t) & 1u;
    let is_half = tile_size == 3u || lut;
    if offset < 2 && tile_size != 2u && !lut {
        s += 2 * offset;
        let n0 = nibble_at(line, masked(s, 0u), odd);
        let n1 = nibble_at(line, masked(s + 1, 0u), odd);
        var a = read16(wrapped(n0 >> 2u, 0x7FFu, is_half) ^ 1u);
        var b = read16(wrapped(n1 >> 2u, 0x7FFu, is_half) ^ 1u);
        if tile_size == 1u {
            a = (a >> (8u - 4u * (n0 & 2u))) & 255u;
            b = (b >> (8u - 4u * (n1 & 2u))) & 255u;
        } else if tile_size == 0u {
            a = ((a >> (12u - 4u * (n0 & 3u))) & 15u) * 17u;
            b = ((b >> (12u - 4u * (n1 & 3u))) & 15u) * 17u;
        } else {
            a >>= 8u;
            b >>= 8u;
        }
        return (a << 8u) | b;
    }
    let n = nibble_at(line, masked(s + offset, 0u), odd);
    var word = read16(wrapped(n >> 2u, 0x7FFu, is_half) ^ 1u);
    if lut {
        if tile_size == 0u {
            word = ((word >> (12u - 4u * (n & 3u))) & 15u) | (palette << 4u);
        } else {
            word = (word >> (8u - 4u * (n & 2u))) & 255u;
        }
        word = read16((((word << 2u) + u32(offset)) | 0x400u) ^ 1u);
    }
    return word;
}

var<private> overflow: bool;

/// Texture coordinates of the upper halves of S, T and W
fn divided(stzw: vec4<i32>) -> vec2<i32> {
    let st = stzw.xy >> vec2<u32>(16u);
    if !has(PERSPECTIVE) {
        return st;
    }
    var w = stzw.w >> 16u;
    let carry = w <= 0;
    w &= 0x7FFF;
    let shift = u32(min(14 - firstLeadingBit(w), 14));
    let normal = (w << shift) & 0x3FFF;
    let entry = tables[u32(normal) >> 8u];
    let slope = bitcast<i32>(entry) >> 16u;
    let reciprocal = ((slope * (normal & 255)) >> 10u) + i32(entry & 0xFFFFu);
    let product = st * reciprocal;
    let mask = vec2<i32>(0x3FFFFFFF & (-((1 << 29u) >> shift)));
    let outside = product & mask;
    var scaled: vec2<i32>;
    var result: vec2<i32>;
    if shift != 14u {
        scaled = product >> vec2<u32>(13u - shift);
        result = scaled;
    } else {
        scaled = product;
        result = product << vec2<u32>(1u);
    }
    let is_out = (outside != mask) & (outside != vec2<i32>(0));
    let limit = select(vec2<i32>(-0x8000), vec2<i32>(0x7FFF), (scaled & vec2<i32>(1 << 29u)) == vec2<i32>(0));
    result = select(result, limit, is_out);
    if carry {
        result = vec2<i32>(0x7FFF);
    }
    overflow = overflow || carry || any(is_out);
    return clamp(result, vec2<i32>(-0x10000), vec2<i32>(0xFFFF));
}

struct Detail {
    tile0: u32,
    tile1: u32,
    part: i32,
}

fn level_of_detail(first: u32, most: u32, st: vec2<i32>, st_dx: vec2<i32>, st_dy: vec2<i32>) -> Detail {
    let sharpen = has(SHARPEN);
    let detail = has(DETAIL);
    var magnify = false;
    var distant = false;
    var offset = 0u;
    var out: Detail;
    if overflow {
        distant = true;
        out.part = 255;
    } else {
        let a = st_dx - st;
        let b = st_dy - st;
        let m = max(a ^ (a >> vec2<u32>(31u)), b ^ (b >> vec2<u32>(31u)));
        let d = max(m.x, m.y);
        if d >= 0x4000 {
            distant = true;
            out.part = 255;
            offset = most;
        } else if d < 32 {
            distant = most == 0u;
            magnify = true;
            if !sharpen && !detail {
                out.part = select(0, 255, distant);
            } else {
                out.part = (max(signed(state + MIN_LOD), d) << 3u) + select(0, -256, sharpen);
            }
        } else {
            let level = u32(firstLeadingBit(d >> 5u));
            distant = level >= most;
            if distant && !sharpen && !detail {
                out.part = 255;
            } else {
                out.part = ((d << 3u) >> level) & 255;
                offset = level;
            }
        }
    }
    out.tile0 = first;
    out.tile1 = first + 1u;
    if has(TEX_LOD) {
        if distant {
            offset = most;
        }
        if !detail {
            out.tile0 = first + offset;
            out.tile1 = out.tile0 + select(1u, 0u, distant || (!sharpen && magnify));
        } else {
            out.tile1 = first + offset + select(2u, 1u, distant || magnify);
            out.tile0 = first + offset + select(1u, 0u, magnify);
        }
    }
    return out;
}

// Combiner --------------------------------------------------------------------

struct Inputs {
    shade: vec4<i32>,
    combined: vec4<i32>,
    texel0: vec4<i32>,
    texel1: vec4<i32>,
    part: i32,
}

fn expanded(v: vec4<i32>) -> vec4<i32> {
    return sext9(v - 0x80) + 0x80;
}

fn combiner_noise() -> i32 {
    return i32(((noise & 7u) << 6u) | 0x20u);
}

fn chosen_alpha(in: Inputs, choice: u32, constant: i32) -> i32 {
    switch choice {
        case 0u: { return in.combined.w; }
        case 1u: { return in.texel0.w; }
        case 2u: { return in.texel1.w; }
        case 4u: { return in.shade.w; }
        case 6u: { return 256; }
        case 255u: { return 0; }
        default: { return constant; }
    }
}

fn combine(in: Inputs, cycle: u32) -> vec4<i32> {
    let rgb = combiner_word(cycle * 2u);
    let alpha = combiner_word(cycle * 2u + 1u);
    let k = state + CONSTANTS + cycle * 4u;
    let ka = unpack(data[k]);
    let kb = unpack(data[k + 1u]);
    let kc = unpack(data[k + 2u]);
    let kd = unpack(data[k + 3u]);
    var a: vec3<i32>;
    switch byte(rgb, 0u) {
        case 0u: { a = in.combined.xyz; }
        case 1u: { a = in.texel0.xyz; }
        case 2u: { a = in.texel1.xyz; }
        case 4u: { a = in.shade.xyz; }
        case 6u: { a = vec3<i32>(256); }
        case 7u: { a = vec3<i32>(combiner_noise()); }
        case 255u: { a = vec3<i32>(0); }
        default: { a = ka.xyz; }
    }
    var b: vec3<i32>;
    switch byte(rgb, 1u) {
        case 0u: { b = in.combined.xyz; }
        case 1u: { b = in.texel0.xyz; }
        case 2u: { b = in.texel1.xyz; }
        case 4u: { b = in.shade.xyz; }
        case 7u: { b = vec3<i32>((kb.y << 8u) | kb.z); }
        case 255u: { b = vec3<i32>(0); }
        default: { b = kb.xyz; }
    }
    var c: vec3<i32>;
    switch byte(rgb, 2u) {
        case 0u: { c = in.combined.xyz; }
        case 1u: { c = in.texel0.xyz; }
        case 2u: { c = in.texel1.xyz; }
        case 4u: { c = in.shade.xyz; }
        case 7u: { c = in.combined.www; }
        case 8u: { c = in.texel0.www; }
        case 9u: { c = in.texel1.www; }
        case 11u: { c = in.shade.www; }
        case 13u: { c = vec3<i32>(in.part); }
        case 15u: { c = vec3<i32>((kc.y << 8u) | kc.z); }
        case 255u: { c = vec3<i32>(0); }
        default: { c = kc.xyz; }
    }
    var d: vec3<i32>;
    switch byte(rgb, 3u) {
        case 0u: { d = in.combined.xyz; }
        case 1u: { d = in.texel0.xyz; }
        case 2u: { d = in.texel1.xyz; }
        case 4u: { d = in.shade.xyz; }
        case 6u: { d = vec3<i32>(256); }
        case 255u: { d = vec3<i32>(0); }
        default: { d = kd.xyz; }
    }
    let aa = chosen_alpha(in, byte(alpha, 0u), ka.w);
    let ba = chosen_alpha(in, byte(alpha, 1u), kb.w);
    let da = chosen_alpha(in, byte(alpha, 3u), kd.w);
    var ca: i32;
    switch byte(alpha, 2u) {
        case 0u: { ca = in.part; }
        case 1u: { ca = in.texel0.w; }
        case 2u: { ca = in.texel1.w; }
        case 4u: { ca = in.shade.w; }
        case 255u: { ca = 0; }
        default: { ca = kc.w; }
    }
    let product = (expanded(vec4<i32>(a, aa)) - expanded(vec4<i32>(b, ba))) * sext9(vec4<i32>(c, ca));
    return ((product + 0x80) >> splat(8u)) + expanded(vec4<i32>(d, da));
}

// The picture -----------------------------------------------------------------

/// As in memory
var<private> color: u32;
var<private> depth: u32;

fn blended(pixel: vec4<i32>, memory: vec4<i32>, modes: u32, shade_alpha: i32, can_blend: bool, wraps: bool, shift: vec2<u32>, is_last: bool) -> vec3<i32> {
    let fog = unpack(data[state + FOG]);
    let blend = unpack(data[state + BLEND]);
    let db = data[state + 2u];
    var second: vec3<i32>;
    switch byte(modes, 2u) {
        case 0u: { second = pixel.xyz; }
        case 1u: { second = memory.xyz; }
        case 2u: { second = blend.xyz; }
        default: { second = fog.xyz; }
    }
    if is_last && (db & COLOR_ON_CVG) != 0u && !wraps {
        return second;
    }
    var first: vec3<i32>;
    switch byte(modes, 0u) {
        case 0u: { first = pixel.xyz; }
        case 1u: { first = memory.xyz; }
        case 2u: { first = blend.xyz; }
        default: { first = fog.xyz; }
    }
    let m0 = byte(modes, 1u);
    let m1 = byte(modes, 3u);
    if is_last && (!can_blend || (m0 == 0u && m1 == 0u && pixel.w == 255)) {
        return first;
    }
    var a0 = 0;
    switch m0 {
        case 0u: { a0 = pixel.w; }
        case 1u: { a0 = fog.w; }
        case 2u: { a0 = shade_alpha; }
        default: {}
    }
    var a1 = 0;
    switch m1 {
        case 0u: { a1 = ~a0 & 255; }
        case 1u: { a1 = memory.w; }
        case 2u: { a1 = 255; }
        default: {}
    }
    a0 >>= 3u;
    a1 >>= 3u;
    if m1 == 1u {
        a0 = (a0 >> shift.x) & 0x3C;
        a1 = (a1 >> shift.y) | 3;
    }
    let sum = first * a0 + second * (a1 + 1);
    if !is_last || (db & FORCE_BLEND) != 0u {
        return (sum >> vec3<u32>(5u)) & vec3<i32>(255);
    }
    let weight = u32((a0 >> 2u) + (a1 >> 2u) + 1) << 11u;
    let index = (vec3<u32>(weight) | (vec3<u32>(sum >> vec3<u32>(2u)) & vec3<u32>(0x7FFu))) & vec3<u32>(0x7FFFu);
    return vec3<i32>(vec3<u32>(
        byte(tables[BLENDER + (index.x >> 2u)], index.x & 3u),
        byte(tables[BLENDER + (index.y >> 2u)], index.y & 3u),
        byte(tables[BLENDER + (index.z >> 2u)], index.z & 3u),
    ));
}

fn memory_color(format: u32) -> vec4<i32> {
    if format == RGBA32 {
        return unpack(color);
    }
    if format == RGBA16 {
        let c = (splat(color) >> vec4<u32>(8u, 3u, 0u, 0u)) & splat(0xF8u);
        let blue = (color << 2u) & 0xF8u;
        let coverage = (((color >> 16u) << 5u) | ((color & 1u) << 7u)) & 255u;
        return vec4<i32>(vec4<u32>(c.x, c.y, blue, coverage));
    }
    let i = i32((color >> 8u) & 255u);
    return vec4<i32>(i, i, i, i32(color & 255u));
}

fn store_color(format: u32, c: vec3<i32>, coverage: i32) {
    let v = vec3<u32>(c);
    if format == RGBA32 {
        color = (v.x << 24u) | (v.y << 16u) | (v.z << 8u) | u32(coverage << 5u);
    } else if format == RGBA16 {
        color = ((v.x & 0xF8u) << 8u) | ((v.y & 0xF8u) << 3u) | ((v.z & 0xF8u) >> 2u)
            | u32(coverage >> 2u) | (u32(coverage & 3) << 16u);
    } else {
        // The alpha is a multiple of 32, so the 9th bits are 0.
        color = ((v.x & 255u) << 8u) | u32(coverage << 5u);
    }
}

/// A whole pixel
fn word_of(word: u32) -> u32 {
    return (word & 0xFFFFu) | (((word & 1u) * 3u) << 16u);
}

fn decompressed(z: i32) -> i32 {
    let exponent = u32(z) >> 11u;
    return ((z & 0x7FF) << u32(max(6 - i32(exponent), 0))) + 0x40000 - (0x40000 >> exponent);
}

fn compressed(z: i32) -> i32 {
    let exponent = clamp(17 - firstLeadingBit(max(0x3FFFF - z, 1)), 0, 7);
    return (exponent << 11u) + ((z >> u32(max(6 - exponent, 0))) & 0x7FF);
}

/// Test the depth, blend and store.
fn depth_blend(pixel_in: vec4<i32>, z: i32, covered: i32, shade_alpha: i32, rgb_dither: u32) {
    let db = data[state + 2u];
    let modes = data[state + 1u];
    let format = FORMAT_OF_IMAGE;
    let force = (db & FORCE_BLEND) != 0u;
    let aa = (db & BLEND_AA) != 0u;
    var memory = memory_color(format);
    memory.w = select(0xE0, memory.w & 0xE0, (db & IMAGE_READ) != 0u);
    let memory_coverage = memory.w >> 5u;
    let dz = signed(prim + 47u);
    let dz_small = signed(prim + 48u);
    var coverage = covered;
    let wraps = coverage + memory_coverage >= 8;
    var can_blend: bool;
    var shift: vec2<u32>;
    if HAS_DEPTH && (db & DEPTH_TEST) != 0u {
        let current = i32((depth & 0xFFFFu) >> 2u);
        let current_dz = i32(((depth >> 16u) & 3u) | ((depth & 3u) << 2u));
        let there = decompressed(current);
        var there_dz = 1 << u32(current_dz);
        let exactness = u32(current >> 11u) & 15u;
        var coplanar = false;
        shift = vec2<u32>(
            u32(clamp(dz_small - current_dz, 0, 4)),
            u32(clamp(current_dz - dz_small, 0, 4)),
        );
        if exactness < 3u {
            if there_dz != 0x8000 {
                there_dz = max(there_dz << 1u, 16 >> exactness);
            } else {
                coplanar = true;
                there_dz = 0xFFFF;
            }
        }
        let both = u32(dz | there_dz);
        var near = 0;
        if both != 0u {
            near = 1 << firstLeadingBit(both);
        }
        let wide = near << 3u;
        let farther = coplanar || z + wide >= there;
        can_blend = force || (!wraps && aa && farther);
        let max_z = there == 0x3FFFF;
        let front = z < there;
        let nearer = coplanar || z - wide <= there;
        var passes: bool;
        switch byte(modes, 2u) {
            case 0u: {
                passes = max_z || select(nearer, front, wraps);
            }
            case 1u: {
                if !front || !farther || !wraps {
                    passes = max_z || select(nearer, front, wraps);
                } else {
                    let by = u32(max(firstLeadingBit(near & 0xFFFF), 0));
                    let share = ((there >> by) - (z >> by)) & 15;
                    coverage = min((share * coverage) >> 3u, 8);
                    passes = true;
                }
            }
            case 2u: {
                passes = front || max_z;
            }
            default: {
                passes = farther && nearer && !max_z;
            }
        }
        if !passes {
            return;
        }
    } else {
        shift = vec2<u32>(0u, u32(min(15 - dz_small, 4)));
        can_blend = force || (!wraps && aa);
    }
    if aa && coverage == 0 {
        return;
    }
    var pixel = pixel_in;
    var mode = data[state + BLEND_MODES];
    if HAS_TWO_BLENDS && (db & BLEND_TWICE) != 0u {
        pixel = vec4<i32>(blended(pixel, memory, mode, shade_alpha, can_blend, wraps, shift, false), pixel.w);
        mode = data[state + BLEND_MODES + 1u];
    }
    var rgb = blended(pixel, memory, mode, shade_alpha, can_blend, wraps, shift, true);
    if (db & DITHERED) != 0u {
        let d = vec3<i32>((vec3<u32>(rgb_dither) >> vec3<u32>(0u, 3u, 6u)) & vec3<u32>(7u));
        let up = select((rgb & vec3<i32>(0xF8)) + 8, vec3<i32>(255), rgb > vec3<i32>(247));
        rgb = select(rgb, up, d < (rgb & vec3<i32>(7)));
    }
    var stored: i32;
    switch byte(modes, 1u) {
        case 0u: {
            stored = select((coverage - 1) & 7, min(memory_coverage + coverage, 7), can_blend);
        }
        case 1u: { stored = (coverage + memory_coverage) & 7; }
        case 2u: { stored = 7; }
        default: { stored = memory_coverage; }
    }
    store_color(format, rgb, stored);
    if HAS_DEPTH && (db & DEPTH_UPDATE) != 0u {
        depth = (u32(compressed(z)) << 2u) | (u32(dz_small) >> 2u) | ((u32(dz_small) & 3u) << 16u);
    }
}

/// Sixteen bits of noise for a place in a picture
fn make_noise(x: u32, y: u32, number: u32) {
    let p = 1103515245u;
    var s = vec3<u32>(x, y, number);
    s = ((s >> vec3<u32>(8u)) ^ s.yzx) * p;
    s = ((s >> vec3<u32>(8u)) ^ s.yzx) * p;
    s = ((s >> vec3<u32>(8u)) ^ s.yzx) * p;
    noise = s.x >> 16u;
}

/// Have the primitive at `place` in `data` and the place of this pixel in it.
fn use_primitive(place: u32, resolution: u32, at: vec2<u32>) -> vec2<i32> {
    prim = place;
    state = data[place];
    shape = data[place + 1u] & 255u;
    flags = data[state];
    tmem = data[place + 13u];
    if IS_FIXED {
        shape = (shape & ~RECTANGLE) | select(0u, RECTANGLE, FIXED_RECTANGLE);
    }
    // Rectangles keep the pixels of the console, so that pictures made of them have no seams.
    fine = 0u;
    var by = firstTrailingBit(resolution);
    if (shape & RECTANGLE) == 0u {
        fine = by;
        by = 0u;
    }
    scale = i32(1u << fine);
    return vec2<i32>(at >> vec2<u32>(by));
}

/// The dither for the three colors
fn rgb_dither_at(at: vec2<i32>) -> u32 {
    let mode = dither_modes() >> 2u;
    let line = at.y >> select(0u, 1u, has(INTERLACE));
    let place = u32((line & 3) * 4 + (at.x & 3));
    if mode < 2u {
        return tables[DITHER + mode * 16u + place] * 0x49u;
    }
    return select(0u, noise & 0x1FFu, mode == 2u);
}

/// A pixel of the console that is filled
fn filled(format: u32, x: i32, y: i32) -> u32 {
    let fill = data[state + FILL_COLOR];
    if format == RGBA32 {
        return fill;
    }
    return word_of(fill >> (((job.phase + u32(x) + job.width * u32(y)) ^ 1u) & 1u) * 16u);
}

/// The pixel of a primitive, for `pixels`
fn shade(place: u32, resolution: u32, is_native: bool, pixel: vec2<u32>) -> vec2<u32> {
    let nothing = vec2<u32>(0u);
    let at = use_primitive(place, resolution, pixel);
    if !is_native {
        // All lines, where the console draws every second one
        shape &= ~ONE_FIELD;
    }
    let x = at.x;
    let y = at.y;
    let lines = data[place + 3u];
    let native_y = y >> fine;
    if native_y < i32(lines & 0xFFFFu) || native_y > i32(lines >> 16u) {
        return nothing;
    }
    let span = span_of(y);
    if !span.is_valid || x < span.start || x > span.end {
        return nothing;
    }
    let format = data[state + FORMAT];
    let flip = (shape & FLIP) != 0u;
    let direction = select(-1, 1, flip);
    let attributes = place + ATTRIBUTES;
    let kind = data[place + 1u] >> 8u;

    if has(FILL) {
        return vec2<u32>(filled(format, x >> fine, y >> fine), IS_THERE | IS_WORD);
    }
    if has(NEEDS_NOISE) {
        make_noise(u32(x), u32(y), data[place + 2u]);
    }
    overflow = false;
    if has(COPY) {
        let start = start_of(y, attributes + 16u);
        let dx = select(span.end - x, x - span.start, flip) >> fine;
        // Only 16-bit images get here.
        let whole = dx & ~3;
        let along = (four(attributes + 20u) & vec4<i32>(~0x1F)) * ((dx >> 2u) * direction);
        let st = divided(start.values + along);
        use_tile(kind & 7u);
        let word = copied(st, dx - whole);
        if has(ALPHA_TEST) && (word & 1u) == 0u {
            return nothing;
        }
        if format == RGBA16 {
            return vec2<u32>(word_of(word), IS_THERE | IS_WORD);
        }
        return nothing;
    }

    let covered = coverage_at(span, x);
    let aa = has(AA);
    if covered == 0u || (!aa && (covered & 1u) == 0u) {
        return nothing;
    }
    var coverage = i32(countOneBits(covered));
    let first = firstTrailingBit(covered);
    let yoff = i32(first >> 1u);
    let xoff = i32((first & 1u) << 1u) + (yoff & 1);

    let colors = start_of(y, attributes);
    let dx = x - colors.x;
    let rgba_dx = four(attributes + 4u);
    let rgba_dy = four(attributes + 12u);
    var shade = ((colors.values + ((rgba_dx & vec4<i32>(~0x1F)) >> splat(fine)) * dx) >> splat(14u)) << splat(2u + fine);
    shade += xoff * (rgba_dx >> splat(14u)) + yoff * (rgba_dy >> splat(14u));
    shade = clamp_9bit(shade >> splat(4u + fine));

    let start = start_of(y, attributes + 16u).values;
    let stzw_dx = four(attributes + 20u);
    let stzw_dy = four(attributes + 28u);
    let step = (stzw_dx & vec4<i32>(~0x1F)) >> splat(fine);
    let stzw = start + step * dx;
    let z_step = stzw_dx.z;
    var z = (start.z + z_step * (dx >> fine) + (z_step >> fine) * (dx & (scale - 1))) >> 10u;
    z = (z << (2u + fine)) + xoff * (z_step >> 10u) + yoff * (stzw_dy.z >> 10u);
    z = z >> (5u + fine);
    z = clamp((((z - 0x20000) << 13u) >> 13u) + 0x20000, 0, 0x3FFFF);

    var in: Inputs;
    in.shade = shade;
    let uses0 = has(USES_TEXEL0);
    let pipelined = has(PIPELINED);
    let uses1 = has(USES_TEXEL1) || pipelined;
    if uses0 || uses1 || has(USES_LOD) {
        var detail: Detail;
        detail.tile0 = kind & 7u;
        detail.tile1 = detail.tile0 + 1u;
        let st = divided(stzw);
        if has(USES_LOD) {
            let right = divided(stzw + step * direction);
            let below = divided(stzw + ((stzw_dy & vec4<i32>(~0x7FFF)) >> splat(fine)));
            detail = level_of_detail(kind & 7u, kind >> 3u, st, right, below);
        }
        in.part = detail.part;
        if uses0 {
            use_tile(detail.tile0);
            in.texel0 = sampled(st, has(BILERP0));
        }
        if uses1 {
            if has(CONVERT_ONE) && !has(BILERP1) {
                in.texel1 = converted(in.texel0);
            } else {
                var st1 = st;
                if pipelined {
                    let length = select(colors.x - span.start, span.end - colors.x, flip);
                    let is_end = x == select(span.start, span.end, flip);
                    st1 = divided(stzw + step * (direction * scale));
                    if is_end && length >= 8 {
                        let next = span_of(y + 1);
                        if next.is_valid {
                            st1 = divided(start_of(y + 1, attributes + 16u).values);
                        }
                    }
                    detail.tile1 = detail.tile0;
                }
                use_tile(detail.tile1);
                in.texel1 = sampled(st1, has(BILERP1));
            }
        }
    }

    let dither = dither_modes();
    let mode_rgb = dither >> 2u;
    let mode_alpha = dither & 3u;
    let rgb_dither = rgb_dither_at(at);
    var alpha_dither = 0u;
    if mode_alpha == 2u {
        alpha_dither = noise & 7u;
    } else if mode_alpha != 3u {
        alpha_dither = rgb_dither & 7u;
        if mode_rgb >= 2u {
            let line = y >> select(0u, 1u, has(INTERLACE));
            alpha_dither = tables[DITHER + (mode_rgb & 1u) * 16u + u32((line & 3) * 4 + (x & 3))];
        }
        if mode_alpha == 1u {
            alpha_dither ^= 7u;
        }
    }
    let alpha_dith = i32(alpha_dither);

    let times_alpha = has(CVG_TIMES_ALPHA);
    let select_cvg = has(ALPHA_CVG_SELECT);
    var reference = 0;
    if has(MULTI_CYCLE) {
        in.combined = combine(in, 0u);
        if has(ALPHA_TEST) {
            let a = clamp_9bit(in.combined).w;
            var wide = a + ((a + 1) >> 8u);
            if select_cvg {
                wide = select(coverage << 5u, (wide * coverage + 4) >> 3u, times_alpha);
            } else {
                wide += alpha_dith;
            }
            reference = clamp(wide, 0, 255);
        }
        let other = in.texel0;
        in.texel0 = in.texel1;
        in.texel1 = other;
        if has(NEEDS_NOISE_TWICE) {
            make_noise(u32(x) + 1023u, u32(y) + 7u, data[place + 2u] + 11u);
        }
    }
    var combined = clamp_9bit(combine(in, 1u));
    var wide = combined.w + ((combined.w + 1) >> 8u);
    var modulated = coverage << 5u;
    if times_alpha {
        modulated = (wide * coverage + 4) >> 3u;
        coverage = modulated >> 5u;
    }
    wide = select(wide + alpha_dith, modulated, select_cvg);
    combined.w = clamp(wide, 0, 255);
    if !has(MULTI_CYCLE) {
        reference = combined.w;
    }
    if aa && coverage == 0 {
        return nothing;
    }
    if has(ALPHA_TEST) {
        let threshold = select(data[state + BLEND] & 255u, noise & 255u, has(ALPHA_TEST_DITHER));
        if reference < i32(threshold) {
            return nothing;
        }
    }
    let c = vec4<u32>(combined);
    let alpha = u32(min(shade.w + alpha_dith, 255));
    return vec2<u32>(
        (c.x << 24u) | (c.y << 16u) | (c.z << 8u) | c.w,
        IS_THERE | u32(z) | (u32(coverage) << 18u) | (alpha << 22u),
    );
}

/// Find the pixels of one primitive in a square. Its number, the primitive and the place in
/// `pixels` are in `data`.
@compute @workgroup_size(16, 16)
fn shade_tile(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let square = job.start + group.x * 3u;
    let corner = data[square];
    let is_native = (corner & IS_NATIVE) != 0u;
    let resolution = select(job.scale, 1u, is_native);
    let at = vec2<u32>(corner & 0x7FFFu, (corner >> 15u) & 0x7FFFu) * TILE + local.xy;
    pixels[data[square + 2u] * 256u + index] = shade(data[square + 1u], resolution, is_native, at);
}

/// Blend the pixels of all primitives in a square.
@compute @workgroup_size(16, 16)
fn blend_tile(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let square = job.start + group.x * 3u;
    let corner = data[square];
    let first = data[square + 1u];
    let end = first + data[square + 2u];
    let is_native = (corner & IS_NATIVE) != 0u;
    let resolution = select(job.scale, 1u, is_native);
    let pixel = vec2<u32>(corner & 0x7FFFu, (corner >> 15u) & 0x7FFFu) * TILE + local.xy;
    if pixel.x >= job.width * resolution || pixel.y >= job.height * resolution {
        return;
    }
    let place = pixel.y * job.width * resolution + pixel.x;
    let color_at = select(job.color.y, job.color.x, is_native) + place;
    let depth_at = select(job.depth.y, job.depth.x, is_native) + place;
    color = image[color_at];
    if HAS_DEPTH {
        depth = image[depth_at];
    }
    let depth_before = depth;
    let coarse = pixel / resolution;
    let coarse_index = (coarse.y & 15u) * TILE + (coarse.x & 15u);
    for (var n = first; n < end; n++) {
        let primitive = data[job.primitives + n * 2u];
        let source = data[job.primitives + n * 2u + 1u];
        if (source & IS_FILLED) != 0u {
            state = data[primitive];
            color = filled(FORMAT_OF_IMAGE, i32(coarse.x), i32(coarse.y));
            continue;
        }
        if (source & HAS_HALF) != 0u && (pixel.y & 1u) != ((data[primitive + 1u] / KEEP_ODD) & 1u) {
            continue;
        }
        let found = pixels[(source & 0xFFFFu) * 256u + select(index, coarse_index, (source & IS_COARSE) != 0u)];
        if (found.y & IS_THERE) == 0u {
            continue;
        }
        if (found.y & IS_WORD) != 0u {
            color = found.x;
            continue;
        }
        let at = use_primitive(primitive, resolution, pixel);
        if has(NEEDS_NOISE) {
            make_noise(u32(at.x), u32(at.y), data[prim + 2u]);
        }
        depth_blend(
            unpack(found.x),
            i32(found.y & 0x3FFFFu),
            i32((found.y >> 18u) & 15u),
            i32((found.y >> 22u) & 255u),
            rgb_dither_at(at),
        );
    }
    image[color_at] = color;
    // It can be the same image if nothing in the pass uses it.
    if HAS_DEPTH && depth != depth_before {
        image[depth_at] = depth;
    }
}

/// Take the pixels in `data` that the picture in the resolution of the console, at
/// `job.color.x`, does not have. Each is a square of them in the other one, at `job.color.y`.
@compute @workgroup_size(16, 16)
fn take_memory(@builtin(global_invocation_id) at: vec3<u32>) {
    if at.x >= job.width || at.y >= job.height {
        return;
    }
    let index = at.y * job.width + at.x;
    let there = data[job.start + index];
    if image[job.color.x + index] == there {
        return;
    }
    image[job.color.x + index] = there;
    let first = (at.y * job.width * job.scale + at.x) * job.scale;
    for (var y = 0u; y < job.scale; y++) {
        for (var x = 0u; x < job.scale; x++) {
            image[job.color.y + first + y * job.width * job.scale + x] = there;
        }
    }
}
