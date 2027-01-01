// The pixel pipeline of render.rs and texture.rs for the graphics card. It gives the same
// pixels, so a change in one belongs in the other too.
//
// A line with the constant SHARED_TEXTURES comes before this text: whether the textures are
// in the frame buffer memory, as on a Voodoo3.

struct Pass {
    /// Base and pitch of the color and depth buffers, and whether they have tiles
    color: vec4<u32>,
    aux: vec4<u32>,
    frame_mask: u32,
    /// Where the work of this pass starts in `data`, and how much there is
    start: u32,
    count: u32,
    /// Where the lists of the tiles point from
    lists: u32,
}

/// A pixel of 16 bits in each word
@group(0) @binding(0) var<storage, read_write> frame: array<u32>;
/// Bytes of the texture memories, one after the other
@group(0) @binding(1) var<storage, read> texture: array<u32>;
/// Everything else, as gpu.rs writes it
@group(0) @binding(2) var<storage, read> data: array<u32>;
@group(0) @binding(3) var<storage, read_write> counters: array<atomic<u32>, 4>;
@group(0) @binding(4) var<uniform> job: Pass;

const TILE: u32 = 16u;

const KIND_CLEAR: u32 = 1u;

// Places in a state
const COLOR_PATH: u32 = 0u;
const FOG_MODE: u32 = 1u;
const ALPHA_MODE: u32 = 2u;
const FBZ_MODE: u32 = 3u;
const ZA_COLOR: u32 = 4u;
const CHROMA_KEY: u32 = 5u;
const CHROMA_RANGE: u32 = 6u;
const FOG_COLOR: u32 = 7u;
const STIPPLE: u32 = 8u;
const COLOR0: u32 = 9u;
const COLOR1: u32 = 10u;
const WINDOW: u32 = 11u;
const Y_ORIGIN: u32 = 16u;
const SAMPLERS: u32 = 17u;
const FOG_TABLE: u32 = 18u;
const FIRST_SAMPLER: u32 = 50u;
const SAMPLER_SIZE: u32 = 61u;

/// The state of the job at hand
var<private> state: u32;
var<private> path: u32;
var<private> fbz: u32;
var<private> tally: vec4<u32>;

/// Position and depth of a pixel
struct Pixel {
    x: i32,
    y: i32,
    line: i32,
    z: i32,
    w: vec2<u32>,
}

fn signed(at: u32) -> i32 {
    return bitcast<i32>(data[at]);
}

/// Alpha, red, green, blue
fn argb(value: u32) -> vec4<i32> {
    return vec4<i32>(vec4<u32>(value >> 24u, value >> 16u, value >> 8u, value) & vec4<u32>(255u));
}

// Whole numbers with 64 bits: the low half comes first

fn add64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    let low = a.x + b.x;
    return vec2<u32>(low, a.y + b.y + select(0u, 1u, low < a.x));
}

fn negative64(a: vec2<u32>) -> vec2<u32> {
    return vec2<u32>(~a.x + 1u, ~a.y + select(0u, 1u, a.x == 0u));
}

/// The product of two numbers with 32 bits
fn wide(a: u32, b: u32) -> vec2<u32> {
    let low = (a & 0xFFFFu) * (b & 0xFFFFu);
    let first = (a >> 16u) * (b & 0xFFFFu) + (low >> 16u);
    let second = (a & 0xFFFFu) * (b >> 16u) + (first & 0xFFFFu);
    return vec2<u32>(a * b, (a >> 16u) * (b >> 16u) + (first >> 16u) + (second >> 16u));
}

fn mul64(a: vec2<u32>, b: i32) -> vec2<u32> {
    let size = u32(abs(b));
    var product = wide(a.x, size);
    product.y += a.y * size;
    if b < 0 {
        return negative64(product);
    }
    return product;
}

/// A value with 64 bits: start, change per pixel and change per line
fn gradient64(at: u32, dx: i32, dy: i32) -> vec2<u32> {
    let start = vec2<u32>(data[at], data[at + 1u]);
    let across = mul64(vec2<u32>(data[at + 2u], data[at + 3u]), dx);
    let down = mul64(vec2<u32>(data[at + 4u], data[at + 5u]), dy);
    return add64(start, add64(across, down));
}

fn gradient32(at: u32, dx: i32, dy: i32) -> i32 {
    return signed(at) + signed(at + 1u) * dx + signed(at + 2u) * dy;
}

// Floating point numbers as the processor calculates with them. The division of a graphics
// card may round in another way, which would move texels.

struct Float {
    /// 24 bits with the highest one set, or 0
    mantissa: u32,
    exponent: i32,
    negative: bool,
}

/// The closest number with 24 bits
fn rounded(value: vec2<u32>, exponent: i32, negative: bool) -> Float {
    var high = value.y;
    var low = value.x;
    if high == 0u && low == 0u {
        return Float(0u, 0, negative);
    }
    var empty = countLeadingZeros(high);
    if high == 0u {
        empty = 32u + countLeadingZeros(low);
    }
    // The highest bit to the top
    if empty >= 32u {
        high = low << (empty - 32u);
        low = 0u;
    } else if empty > 0u {
        high = high << empty | low >> (32u - empty);
        low = low << empty;
    }
    var mantissa = high >> 8u;
    var power = exponent + 40 - i32(empty);
    let rest = high & 0xFFu;
    if rest > 0x80u || rest == 0x80u && (low != 0u || (mantissa & 1u) != 0u) {
        mantissa += 1u;
        if mantissa == 0x1000000u {
            mantissa = 0x800000u;
            power += 1;
        }
    }
    return Float(mantissa, power, negative);
}

fn to_float(value: vec2<u32>) -> Float {
    if (value.y >> 31u) != 0u {
        return rounded(negative64(value), 0, true);
    }
    return rounded(value, 0, false);
}

/// 65536 divided by a number that is not 0
fn reciprocal(w: Float) -> Float {
    if w.mantissa == 0x800000u {
        return Float(0x800000u, 16 - 46 - w.exponent, w.negative);
    }
    // 2^47 divided by the mantissa. The card comes close, and the remainder says how close.
    var quotient = u32(140737488355328.0 / f32(w.mantissa));
    var rest = bitcast<i32>(0u - quotient * w.mantissa);
    let divisor = i32(w.mantissa);
    for (var i = 0; i < 16 && rest < 0; i++) {
        quotient -= 1u;
        rest += divisor;
    }
    for (var i = 0; i < 16 && rest >= divisor; i++) {
        quotient += 1u;
        rest -= divisor;
    }
    if rest * 2 >= divisor {
        quotient += 1u;
    }
    return rounded(vec2<u32>(quotient, 0u), 16 - 47 - w.exponent, w.negative);
}

/// 65536 a b without its fraction, within the limits of 32 bits
fn scaled(a: Float, b: Float) -> i32 {
    let product = rounded(wide(a.mantissa, b.mantissa), a.exponent + b.exponent + 16, false);
    let negative = a.negative != b.negative;
    var size: u32;
    if product.mantissa == 0u || product.exponent <= -24 {
        return 0;
    } else if product.exponent >= 8 {
        return select(0x7FFFFFFF, i32(-0x7FFFFFFF - 1), negative);
    } else if product.exponent >= 0 {
        size = product.mantissa << u32(product.exponent);
    } else {
        size = product.mantissa >> u32(-product.exponent);
    }
    return select(i32(size), -i32(size), negative);
}

/// Logarithm to base 2, in 1/256
fn log2_of(value: Float) -> i32 {
    if value.mantissa == 0u {
        return -127 * 256;
    }
    let m = (value.mantissa & 0x7FFFFFu) >> 7u;
    let curve = (m * (0x10000u - m) >> 14u) * 22715u >> 18u;
    return (value.exponent + 23) * 256 + i32((m + curve) >> 8u);
}

// Shared by the units

fn dither4(x: i32, y: i32) -> i32 {
    let diagonal = x ^ y;
    return (diagonal & 1) << 3u | (y & 1) << 2u | (diagonal & 2) | (y >> 1u & 1);
}

fn dither2(x: i32, y: i32) -> i32 {
    return ((x ^ y) & 1) << 3u | (y & 1) << 2u | 2;
}

fn combine(unit: u32, other: i32, local: i32, local_alpha: i32, factor: i32, turned: bool) -> i32 {
    var value = select(other, 0, (unit & 1u) != 0u);
    if (unit & 2u) != 0u {
        value -= local;
    }
    let size = select(factor ^ 0xFF, factor, ((unit & 32u) != 0u) != turned);
    value = (value * (size + 1)) >> 8u;
    if (unit & 64u) != 0u {
        value += local;
    } else if (unit & 128u) != 0u {
        value += local_alpha;
    }
    value = clamp(value, 0, 255);
    return select(value, value ^ 0xFF, (unit & 256u) != 0u);
}

/// The eight functions of the depth and alpha tests
fn compare(function: u32, new_value: i32, old: i32) -> bool {
    if new_value < old {
        return (function & 1u) != 0u;
    }
    if new_value == old {
        return (function & 2u) != 0u;
    }
    return (function & 4u) != 0u;
}

// Textures

fn texture_short(at: u32, address: u32) -> u32 {
    let place = address & data[at + 15u] & ~1u;
    if SHARED_TEXTURES {
        return frame[place >> 1u];
    }
    let bytes = data[at + 14u] + place;
    return texture[bytes >> 2u] >> ((bytes & 2u) * 8u) & 0xFFFFu;
}

fn wrapped(position: i32, last: i32, limit: bool, mirror: bool) -> i32 {
    var at = position;
    if mirror && (at & (last + 1)) != 0 {
        at = ~at;
    }
    if limit {
        return clamp(at, 0, last);
    }
    return at & last;
}

fn five(value: u32) -> u32 {
    return (value & 31u) << 3u | (value & 31u) >> 2u;
}

fn texel(at: u32, level: u32, s_in: i32, t_in: i32) -> vec4<i32> {
    let mode = data[at];
    let format = data[at + 1u];
    let flags = data[at + 4u];
    let last_s = signed(at + 25u + level);
    let last_t = signed(at + 34u + level);
    let s = u32(wrapped(s_in, last_s, (mode & 64u) != 0u, (flags & 1u) != 0u));
    let t = u32(wrapped(t_in, last_t, (mode & 128u) != 0u, (flags & 2u) != 0u));
    let bytes = select(1u, 2u, format >= 8u);
    let stride = data[at + 3u];
    var address = data[at + 16u + level];
    if stride == 0u {
        address += (t * u32(last_s + 1) + s) * bytes;
    } else {
        let x = data[at + 43u + level] + s * bytes;
        let y = data[at + 52u + level] + t;
        address += (y / 32u * stride + x / 128u) * 4096u + y % 32u * 128u + x % 128u;
    }
    let short = texture_short(at, address);
    let colors = data[at + 2u];
    if format < 8u {
        return argb(data[colors + (short >> ((address & 1u) * 8u) & 0xFFu)]);
    }
    switch format {
        case 10u: {
            let green = short >> 5u & 63u;
            return vec4<i32>(vec4<u32>(255u, five(short >> 11u), green << 2u | green >> 4u, five(short)));
        }
        case 11u: {
            let alpha = (short >> 15u) * 255u;
            return vec4<i32>(vec4<u32>(alpha, five(short >> 10u), five(short >> 5u), five(short)));
        }
        case 12u: {
            let parts = vec4<u32>(short >> 12u, short >> 8u, short >> 4u, short) & vec4<u32>(15u);
            return vec4<i32>(parts * 17u);
        }
        default: {
            let color = argb(data[colors + (short & 0xFFu)]);
            return vec4<i32>(i32(short >> 8u), color.yzw);
        }
    }
}

fn fetch(at: u32, level: u32, s_in: i32, t_in: i32, bilinear: bool) -> vec4<i32> {
    var s = s_in >> level;
    var t = t_in >> level;
    if !bilinear {
        return texel(at, level, s >> 16u, t >> 16u);
    }
    s -= 0x8000;
    t -= 0x8000;
    let left = s >> 16u;
    let top = t >> 16u;
    let fs = s >> 12u & 15;
    let ft = t >> 12u & 15;
    let sum = texel(at, level, left, top) * ((16 - fs) * (16 - ft))
        + texel(at, level, left + 1, top) * (fs * (16 - ft))
        + texel(at, level, left, top + 1) * ((16 - fs) * ft)
        + texel(at, level, left + 1, top + 1) * (fs * ft);
    return sum >> vec4<u32>(8u);
}

/// A part of the combine unit of a TMU
fn texture_part(
    unit: u32, index: u32, local: vec4<i32>, other: vec4<i32>, detail: i32, fraction: i32, turned: bool,
) -> i32 {
    var factor = 0;
    switch unit >> 2u & 7u {
        case 1u: { factor = local[index]; }
        case 2u: { factor = other.x; }
        case 3u: { factor = local.x; }
        case 4u: { factor = detail; }
        case 5u: { factor = fraction; }
        default: {}
    }
    return combine(unit, other[index], local[index], local.x, factor, turned);
}

/// The color for the next unit. S, T and W have 32 fraction bits.
fn sample_texture(
    at: u32, s_in: vec2<u32>, t_in: vec2<u32>, w: vec2<u32>, base_lod: i32, x: i32, y: i32, other: vec4<i32>,
) -> vec4<i32> {
    let mode = data[at];
    let flags = data[at + 4u];
    if (flags & 8u) != 0u {
        return argb(data[at + 13u]);
    }
    // Without 16 of the fraction bits
    let wide_s = vec2<u32>(s_in.x >> 16u | s_in.y << 16u, bitcast<u32>(bitcast<i32>(s_in.y) >> 16u));
    let wide_t = vec2<u32>(t_in.x >> 16u | t_in.y << 16u, bitcast<u32>(bitcast<i32>(t_in.y) >> 16u));
    var s = bitcast<i32>(wide_s.x);
    var t = bitcast<i32>(wide_t.x);
    var lod = base_lod;
    if (mode & 1u) != 0u {
        let depth = to_float(w);
        lod += 32 * 256 - log2_of(depth);
        if depth.mantissa == 0u {
            s = 0;
            t = 0;
        } else {
            let scale = reciprocal(depth);
            s = scaled(to_float(wide_s), scale);
            t = scaled(to_float(wide_t), scale);
        }
    }
    if (w.y >> 31u) != 0u && (mode & 8u) != 0u {
        s = 0;
        t = 0;
    }
    if (mode & 16u) != 0u {
        lod += (dither4(x, y) >> 2u) << 6u;
    }
    lod += signed(at + 7u);
    let magnified = lod < signed(at + 5u);
    lod = min(max(lod, signed(at + 5u)), signed(at + 6u));
    let whole = u32(lod >> 8u);
    var level = whole;
    if (flags & 512u) != 0u && (whole & 1u) != (flags >> 10u & 1u) {
        level = min(whole + 1u, 8u);
    }

    let filter_bit = select(0u, 1u, magnified);
    let bilinear = (flags >> (4u + filter_bit) & 1u) != 0u;
    var local = fetch(at, level, s, t, bilinear);
    let alpha_bilinear = (flags >> (7u + filter_bit) & 1u) != 0u;
    if (flags & 64u) != 0u && alpha_bilinear != bilinear {
        local.x = fetch(at, level, s, t, alpha_bilinear).x;
    }

    let fraction = select(lod & 0xFF, 0, (flags & 4u) != 0u);
    let detail_bias = signed(at + 9u);
    var detail = 0;
    if detail_bias > i32(whole) {
        detail = min((((detail_bias << 8u) - lod) << data[at + 10u]) >> 8u, signed(at + 8u));
    }
    let turned = (mode & 0x40000000u) != 0u && (whole & 1u) == 1u;
    let color = data[at + 11u];
    return vec4<i32>(
        texture_part(data[at + 12u], 0u, local, other, detail, fraction, turned),
        texture_part(color, 1u, local, other, detail, fraction, turned),
        texture_part(color, 2u, local, other, detail, fraction, turned),
        texture_part(color, 3u, local, other, detail, fraction, turned),
    );
}

// Pixels

fn chroma_hidden(color: vec4<i32>) -> bool {
    let key = argb(data[state + CHROMA_KEY]);
    let range = data[state + CHROMA_RANGE];
    if (range & 0x10000000u) == 0u {
        return all(color.yzw == key.yzw);
    }
    let last = argb(range);
    let inside = (color.yzw >= key.yzw) & (color.yzw <= last.yzw);
    let exclusive = (vec3<u32>(range) >> vec3<u32>(26u, 25u, 24u) & vec3<u32>(1u)) != vec3<u32>(0u);
    let hit = inside != exclusive;
    if (range & 0x08000000u) != 0u {
        return any(hit);
    }
    return all(hit);
}

/// Integer Z and the integer part of W for the alpha path and the fog
fn depth_parts(pixel: Pixel) -> vec2<i32> {
    if (path & 0x10000000u) != 0u {
        return vec2<i32>(clamp(pixel.z >> 12u, 0, 0xFFFF), clamp(bitcast<i32>(pixel.w.y), 0, 255));
    }
    var z = bitcast<u32>(pixel.z) >> 12u;
    if z == 0xFFFFFu {
        z = 0u;
    } else if z == 0x10000u {
        z = 0xFFFFu;
    }
    var w = pixel.w.y & 0xFFFFu;
    if w == 0xFFFFu {
        w = 0u;
    } else if w == 0x100u {
        w = 255u;
    }
    return vec2<i32>(i32(z & 0xFFFFu), i32(w & 0xFFu));
}

/// W as a floating point number that grows with the distance
fn float_depth(value: vec2<u32>) -> i32 {
    if (value.y & 0xFFFFu) != 0u {
        return 0;
    }
    if (value.x >> 16u) == 0u {
        return 0xFFFF;
    }
    let exponent = countLeadingZeros(value.x);
    let mantissa = ~(value.x >> (19u - exponent)) & 0xFFFu;
    return i32(min((exponent << 12u | mantissa) + 1u, 0xFFFFu));
}

fn factor_of(select_bits: u32, index: u32, local: vec4<i32>, other_alpha: i32, color: vec4<i32>) -> i32 {
    switch select_bits {
        case 1u: { return local[index]; }
        case 2u: { return other_alpha; }
        case 3u: { return local.x; }
        case 4u: { return color.x; }
        case 5u: { return color[index]; }
        default: { return 0; }
    }
}

/// Whether a pixel is left after the tests before the combine units
fn passes(color: vec4<i32>) -> bool {
    if (fbz & 2u) != 0u && chroma_hidden(color) {
        tally.x += 1u;
        return false;
    }
    return true;
}

fn passes_mask(alpha: i32) -> bool {
    if (fbz & 8192u) != 0u && (alpha & 1) == 0 {
        tally.z += 1u;
        return false;
    }
    return true;
}

/// Texture or iterated color through the color and alpha combine units
fn combined(values: vec4<i32>, pixel: Pixel, color: vec4<i32>, hidden: ptr<function, bool>) -> vec4<i32> {
    var iterated: vec4<i32>;
    if (path & 0x10000000u) != 0u {
        iterated = clamp(values >> vec4<u32>(12u), vec4<i32>(0), vec4<i32>(255));
    } else {
        let parts = values >> vec4<u32>(12u) & vec4<i32>(0xFFF);
        iterated = select(parts & vec4<i32>(0xFF), vec4<i32>(0), parts == vec4<i32>(0xFFF));
        iterated = select(iterated, vec4<i32>(255), parts == vec4<i32>(0x100));
    }
    let color0 = argb(data[state + COLOR0]);
    let color1 = argb(data[state + COLOR1]);
    var other = vec4<i32>(0);
    switch path & 3u {
        case 0u: { other = iterated; }
        case 1u: { other = color; }
        case 2u: { other = color1; }
        default: {}
    }
    *hidden = true;
    if !passes(other) {
        return other;
    }
    switch path >> 2u & 3u {
        case 0u: { other.x = iterated.x; }
        case 1u: { other.x = color.x; }
        case 2u: { other.x = color1.x; }
        default: { other.x = 0; }
    }
    if !passes_mask(other.x) {
        return other;
    }
    *hidden = false;
    var constant = (path & 16u) != 0u;
    if (path & 128u) != 0u {
        constant = (color.x & 0x80) != 0;
    }
    var local = select(iterated, color0, constant);
    switch path >> 5u & 3u {
        case 0u: { local.x = iterated.x; }
        case 1u: { local.x = color0.x; }
        case 2u: { local.x = depth_parts(pixel).x >> 8u; }
        default: { local.x = depth_parts(pixel).y; }
    }

    let alpha_unit = path >> 17u;
    let selected = alpha_unit >> 2u & 7u;
    let alpha_factor = factor_of(select(selected, 0u, selected == 5u), 0u, local, other.x, color);
    let unit = path >> 8u;
    let chosen = unit >> 2u & 7u;
    return vec4<i32>(
        combine(alpha_unit, other.x, local.x, local.x, alpha_factor, false),
        combine(unit, other.y, local.y, local.x, factor_of(chosen, 1u, local, other.x, color), false),
        combine(unit, other.z, local.z, local.x, factor_of(chosen, 2u, local, other.x, color), false),
        combine(unit, other.w, local.w, local.x, factor_of(chosen, 3u, local, other.x, color), false),
    );
}

fn fogged(color: vec4<i32>, pixel: Pixel, w: i32, alpha: i32) -> vec4<i32> {
    let mode = data[state + FOG_MODE];
    let fog_color = argb(data[state + FOG_COLOR]);
    if (mode & 32u) != 0u {
        return vec4<i32>(color.x, min(color.yzw + fog_color.yzw, vec3<i32>(255)));
    }
    var factor: i32;
    switch mode >> 3u & 3u {
        case 0u: {
            let index = u32(w >> 10u);
            let pair = data[state + FOG_TABLE + index / 2u] >> ((index & 1u) * 16u);
            let delta = i32(pair & 0xFFu);
            var part = (delta & 0xFC) * (w >> 2u & 0xFF);
            if (mode & 128u) != 0u && (delta & 2) != 0 {
                part = -part;
            }
            part = part >> 6u;
            if (mode & 64u) != 0u {
                part += dither4(pixel.x, pixel.y);
            }
            factor = i32(pair >> 8u & 0xFFu) + (part >> 4u);
        }
        case 1u: { factor = alpha; }
        case 2u: { factor = depth_parts(pixel).x >> 8u; }
        default: { factor = depth_parts(pixel).y; }
    }
    let fog = select(fog_color.yzw, vec3<i32>(0), (mode & 2u) != 0u);
    let source = select(color.yzw, vec3<i32>(0), (mode & 4u) != 0u);
    let mixed = ((fog - source) * (factor + 1) >> vec3<u32>(8u)) + source;
    return vec4<i32>(color.x, clamp(mixed, vec3<i32>(0), vec3<i32>(255)));
}

fn blend_factor(number: u32, color_alpha: i32, other: vec3<i32>, target_alpha: i32) -> vec3<i32> {
    switch number {
        case 1u: { return vec3<i32>(color_alpha); }
        case 2u: { return other; }
        case 3u: { return vec3<i32>(target_alpha); }
        case 4u: { return vec3<i32>(255); }
        case 5u: { return vec3<i32>(255 - color_alpha); }
        case 6u: { return 255 - other; }
        case 7u: { return vec3<i32>(255 - target_alpha); }
        // 0 after the multiplication
        default: { return vec3<i32>(-1); }
    }
}

fn blended(color: vec4<i32>, before_fog: vec4<i32>, old: vec4<i32>) -> vec4<i32> {
    let mode = data[state + ALPHA_MODE];
    var new_factor = blend_factor(mode >> 8u & 15u, color.x, old.yzw, old.x);
    if (mode >> 8u & 15u) == 15u {
        new_factor = vec3<i32>(min(color.x, 255 - old.x));
    }
    var old_factor = blend_factor(mode >> 12u & 15u, color.x, color.yzw, old.x);
    if (mode >> 12u & 15u) == 15u {
        old_factor = before_fog.yzw;
    }
    let sum = (color.yzw * (new_factor + 1) >> vec3<u32>(8u)) + (old.yzw * (old_factor + 1) >> vec3<u32>(8u));
    let alpha = select(0, color.x, (mode >> 16u & 15u) == 4u) + select(0, old.x, (mode >> 20u & 15u) == 4u);
    return vec4<i32>(min(alpha, 255), min(sum, vec3<i32>(255)));
}

fn expanded(pixel: u32) -> vec4<i32> {
    let green = pixel >> 5u & 63u;
    return vec4<i32>(vec4<u32>(255u, five(pixel >> 11u), green << 2u | green >> 4u, five(pixel)));
}

fn stored(color: vec4<i32>, x: i32, y: i32) -> u32 {
    if (fbz & 256u) == 0u {
        let c = vec4<u32>(color);
        return (c.y >> 3u) << 11u | (c.z >> 2u) << 5u | c.w >> 3u;
    }
    var d = dither4(x, y);
    if (fbz & 2048u) != 0u {
        d = dither2(x, y);
    }
    let c5 = ((color << vec4<u32>(1u)) - (color >> vec4<u32>(4u)) + (color >> vec4<u32>(7u)) + d) >> vec4<u32>(4u);
    let green = ((color.z << 2u) - (color.z >> 4u) + (color.z >> 6u) + d) >> 4u;
    return u32(c5.y << 11u | green << 5u | c5.w);
}

/// The pipeline of one pixel after its color is known. `old` has the pixel and its depth as
/// they are stored.
fn finished(before_fog: vec4<i32>, pixel: Pixel, w: i32, depth: i32, old: ptr<function, vec2<u32>>) {
    let alpha_mode = data[state + ALPHA_MODE];
    if (alpha_mode & 1u) != 0u && !compare(alpha_mode >> 1u, before_fog.x, i32(alpha_mode >> 24u)) {
        tally.z += 1u;
        return;
    }
    var color = before_fog;
    if (data[state + FOG_MODE] & 1u) != 0u {
        color = fogged(color, pixel, w, before_fog.x);
    }
    let planes = (fbz & 0x40000u) != 0u;
    let has_aux = job.aux.w != 0u;
    if (alpha_mode & 16u) != 0u {
        var before = expanded((*old).x);
        if (fbz & 0x80000u) != 0u && (fbz & 256u) != 0u {
            var pattern = dither4(pixel.x, pixel.y);
            if (fbz & 2048u) != 0u {
                pattern = dither2(pixel.x, pixel.y);
            }
            let part = 8 - pattern;
            let change = vec3<i32>(part >> 1u, part >> 2u, part >> 1u);
            before = vec4<i32>(before.x, clamp(before.yzw + change, vec3<i32>(0), vec3<i32>(255)));
        }
        if has_aux && planes {
            before.x = i32((*old).y & 0xFFu);
        }
        color = blended(color, before_fog, before);
    }
    if (fbz & 512u) != 0u {
        (*old).x = stored(color, pixel.x, pixel.y);
    }
    if has_aux && (fbz & 1024u) != 0u {
        (*old).y = u32(select(depth, color.x, planes)) & 0xFFFFu;
    }
    tally.w += 1u;
}

/// W for the depth buffer and the fog, and the depth
fn depths(pixel: Pixel) -> vec2<i32> {
    let needs_w = (fbz & 0x200008u) == 8u || (data[state + FOG_MODE] & 0x39u) == 1u;
    var w = 0;
    if needs_w {
        w = float_depth(pixel.w);
    }
    var depth = w;
    if (fbz & 8u) == 0u {
        depth = depth_parts(pixel).x;
    } else if (fbz & 0x200000u) != 0u {
        depth = float_depth(vec2<u32>(bitcast<u32>(pixel.z) << 4u, bitcast<u32>(pixel.z >> 28u)));
    }
    if (fbz & 0x10000u) != 0u {
        depth = clamp(depth + extractBits(signed(state + ZA_COLOR), 0u, 16u), 0, 0xFFFF);
    }
    return vec2<i32>(w, depth);
}

fn is_in_front(depth: i32, old: u32) -> bool {
    if job.aux.w == 0u || (fbz & 16u) == 0u {
        return true;
    }
    let new_depth = select(depth, i32(data[state + ZA_COLOR] & 0xFFFFu), (fbz & 0x100000u) != 0u);
    if compare(fbz >> 5u, new_depth, i32(old)) {
        return true;
    }
    tally.y += 1u;
    return false;
}

fn is_stippled(x: i32, y: i32) -> bool {
    return (fbz & 0x1004u) == 0x1004u
        && (data[state + STIPPLE] >> u32((y & 3) * 8 + 7 - (x & 7)) & 1u) == 0u;
}

/// Whether the second clip rectangle hides a pixel
fn outside_window(x: i32, line: i32) -> bool {
    let kind = data[state + WINDOW];
    if kind == 0u {
        return false;
    }
    let inside = x >= signed(state + WINDOW + 1u) && x < signed(state + WINDOW + 2u)
        && line >= signed(state + WINDOW + 3u) && line < signed(state + WINDOW + 4u);
    return inside == (kind == 2u);
}

/// Place in the memory
fn place(surface: vec4<u32>, x: u32, line: u32) -> u32 {
    if surface.z != 0u {
        let tile = line / 32u * surface.y + x / 64u;
        return (surface.x + tile * 2048u + line % 32u * 64u + x % 64u) & job.frame_mask;
    }
    return (surface.x + line * surface.y + x) & job.frame_mask;
}

fn use_state(at: u32) {
    state = at;
    path = data[at + COLOR_PATH];
    fbz = data[at + FBZ_MODE];
}

fn count_all() {
    if tally.x != 0u {
        atomicAdd(&counters[0], tally.x);
    }
    if tally.y != 0u {
        atomicAdd(&counters[1], tally.y);
    }
    if tally.z != 0u {
        atomicAdd(&counters[2], tally.z);
    }
    if tally.w != 0u {
        atomicAdd(&counters[3], tally.w);
    }
}

fn old_pixel(x: u32, line: u32) -> vec2<u32> {
    var old = vec2<u32>(frame[place(job.color, x, line)], 0u);
    if job.aux.w != 0u {
        old.y = frame[place(job.aux, x, line)];
    }
    return old;
}

fn keep(x: u32, line: u32, before: vec2<u32>, now: vec2<u32>) {
    if before.x != now.x {
        frame[place(job.color, x, line)] = now.x;
    }
    if job.aux.w != 0u && before.y != now.y {
        frame[place(job.aux, x, line)] = now.y;
    }
}

/// A pixel of a triangle
fn triangle_pixel(at: u32, x: i32, y: i32, line: i32, old: ptr<function, vec2<u32>>) {
    let dx = x - signed(at + 4u);
    let dy = y - signed(at + 5u);
    let pixel = Pixel(x, y, line, gradient32(at + 18u, dx, dy), gradient64(at + 21u, dx, dy));
    let depth = depths(pixel);
    if !is_in_front(depth.y, (*old).y) {
        return;
    }
    var color = vec4<i32>(0);
    if (path & 0x8000000u) != 0u {
        for (var i = data[state + SAMPLERS]; i > 0u; i--) {
            let index = i - 1u;
            let from_here = at + 27u + index * 18u;
            color = sample_texture(
                state + FIRST_SAMPLER + index * SAMPLER_SIZE,
                gradient64(from_here, dx, dy),
                gradient64(from_here + 6u, dx, dy),
                gradient64(from_here + 12u, dx, dy),
                signed(at + 63u + index),
                x,
                y,
                color,
            );
        }
    }
    let values = vec4<i32>(
        gradient32(at + 6u, dx, dy),
        gradient32(at + 9u, dx, dy),
        gradient32(at + 12u, dx, dy),
        gradient32(at + 15u, dx, dy),
    );
    var hidden: bool;
    let result = combined(values, pixel, color, &hidden);
    if !hidden {
        finished(result, pixel, depth.x, depth.y, old);
    }
}

/// Triangles and cleared rectangles. Each square of the picture has a list of those that
/// touch it, and each pixel goes through the list in order.
@compute @workgroup_size(16, 16)
fn draw_tile(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_id) local: vec3<u32>) {
    let entry = job.start + group.x * 3u;
    let corner = data[entry];
    let x = (corner & 0xFFFFu) * TILE + local.x;
    let line = (corner >> 16u) * TILE + local.y;
    let list = job.lists + data[entry + 1u];
    let count = data[entry + 2u];
    let before = old_pixel(x, line);
    var now = before;
    for (var i = 0u; i < count; i++) {
        let at = data[list + i];
        // The pixels of each line
        let row = line - data[at + 2u];
        if row >= data[at + 65u] {
            continue;
        }
        let span = data[data[at + 3u] + row];
        if x < (span & 0xFFFFu) || x >= span >> 16u {
            continue;
        }
        use_state(data[at]);
        let px = i32(x);
        let pl = i32(line);
        var y = pl;
        if (fbz & 0x20000u) != 0u {
            y = signed(state + Y_ORIGIN) - pl;
        }
        if outside_window(px, pl) {
            continue;
        }
        if data[at + 1u] == KIND_CLEAR {
            if (fbz & 512u) != 0u {
                now.x = stored(argb(data[state + COLOR1]), px, y);
            }
            if (fbz & 1024u) != 0u {
                now.y = data[state + ZA_COLOR] & 0xFFFFu;
            }
        } else if !is_stippled(px, y) {
            triangle_pixel(at, px, y, pl, &now);
        }
    }
    keep(x, line, before, now);
    count_all();
}

/// Pixels from the CPU that go through the pipeline, each at another place
@compute @workgroup_size(64)
fn draw_pixels(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= job.count {
        return;
    }
    let at = job.start + id.x * 8u;
    use_state(data[at]);
    let pixel = Pixel(
        signed(at + 1u), signed(at + 2u), signed(at + 3u), signed(at + 4u),
        vec2<u32>(data[at + 5u], data[at + 6u]),
    );
    let before = old_pixel(u32(pixel.x), u32(pixel.line));
    var now = before;
    let depth = depths(pixel);
    let color = argb(data[at + 7u]);
    if is_in_front(depth.y, now.y) && passes(color) && passes_mask(color.x) {
        finished(color, pixel, depth.x, depth.y, &now);
    }
    keep(u32(pixel.x), u32(pixel.line), before, now);
    count_all();
}

/// Values from the CPU, each at another place
@compute @workgroup_size(64)
fn store_pixels(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x < job.count {
        let at = job.start + id.x * 2u;
        frame[data[at] & job.frame_mask] = data[at + 1u];
    }
}
