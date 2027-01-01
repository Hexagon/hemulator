// The pixels of raster.rs, shader.rs, texture.rs and output.rs for the graphics card. A
// change there belongs here too. The depth is the same to the last bit. Colors can differ by
// a step, since cards round some calculations in other ways.

struct Pass {
    /// First byte, bytes in a row, bytes of a pixel, and the logarithms of the sides in two
    /// halves if the bits of X and Y alternate (plus 1 << 31)
    color: vec4<u32>,
    depth: vec4<u32>,
    /// Where the squares of this pass start in `data`, and where their lists point from
    start: u32,
    lists: u32,
}

/// The memory of the emulated card
@group(0) @binding(0) var<storage, read_write> memory: array<u32>;
/// Everything else, as gpu.rs writes it
@group(0) @binding(1) var<storage, read> data: array<u32>;
@group(0) @binding(2) var<uniform> job: Pass;

const TILE: u32 = 16u;

// Places in a shape
const SHAPE_STATE: u32 = 0u;
const SHAPE_FIRST: u32 = 1u;
const SHAPE_SPANS: u32 = 3u;
const SHAPE_ROWS: u32 = 4u;
const SHAPE_DEPTH: u32 = 6u;
const SHAPE_START: u32 = 12u;
const NUMBERS: u32 = 26u;

// Places in a state
const FLAGS: u32 = 0u;
const FORMAT: u32 = 1u;
const ALPHA: u32 = 2u;
const DEPTH_FUNCTION: u32 = 4u;
const STENCIL: u32 = 5u;
const BLEND: u32 = 12u;
const LOGIC: u32 = 19u;
const MASK: u32 = 20u;
const DEPTHS: u32 = 21u;
const DEEPEST: u32 = 25u;
const STAGE_COUNT: u32 = 26u;
const UNIT_COUNT: u32 = 27u;
const LAST: u32 = 28u;
const LAST_CONSTANTS: u32 = 30u;
const FOG_COLOR: u32 = 32u;
const FOG: u32 = 33u;
const UNITS: u32 = 36u;
const STIPPLE: u32 = 40u;
const STAGES: u32 = 72u;

const SHORT_DEPTH: u32 = 1u;
const TESTS_DEPTH: u32 = 2u;
const WRITES_DEPTH: u32 = 4u;
const HAS_STENCIL: u32 = 8u;
const BLENDS: u32 = 16u;
const HAS_LOGIC: u32 = 32u;
const DITHERS: u32 = 64u;
const TESTS_ALPHA: u32 = 128u;
const IS_EARLY: u32 = 256u;
const HAS_STIPPLE: u32 = 512u;
const HAS_FOG: u32 = 1024u;
const USES_COLOR: u32 = 2048u;
const USES_DEPTH: u32 = 4096u;
/// All else in the state are the bits that change and their values, of the color and the depth.
const FILLS: u32 = 8192u;

// Places in a texture unit
const UNIT_OPERATION: u32 = 1u;
const UNIT_PREVIOUS: u32 = 2u;
const UNIT_SIGNS: u32 = 3u;
const UNIT_MATRIX: u32 = 4u;
const TEXTURE: u32 = 8u;

// Places in a texture
const T_FORMAT: u32 = 0u;
const T_FLAGS: u32 = 1u;
const T_PITCH: u32 = 2u;
const T_SIDE: u32 = 3u;
const T_WRAP: u32 = 4u;
const T_BIAS: u32 = 7u;
const T_LIMITS: u32 = 8u;
const T_BORDER: u32 = 10u;
const T_COMPARISON: u32 = 11u;
const T_LAST: u32 = 12u;
const T_BASE: u32 = 13u;
const T_LENGTH: u32 = 14u;
const T_PALETTE: u32 = 15u;
const T_LEVELS: u32 = 16u;

const RECTANGLE: u32 = 1u;
const CUBE: u32 = 2u;
const VOLUME: u32 = 4u;
const SMOOTH_NEAR: u32 = 8u;
const SMOOTH_FAR: u32 = 16u;
const MIPMAPS: u32 = 32u;
const BLENDS_LEVELS: u32 = 64u;
/// The bytes are in `data`.
const COPY: u32 = 128u;

const KIND_NOTHING: u32 = 0u;
const KIND_COLOR: u32 = 1u;
const KIND_STEPS: u32 = 2u;
const KIND_HIGH_LOW: u32 = 3u;
const KIND_SIGNED_HIGH_LOW: u32 = 4u;

const MOST: f32 = 3.4e38;

/// The shape and the state at hand, and the place in the shape
var<private> shape: u32;
var<private> state: u32;
var<private> column: f32;
var<private> row: f32;
var<private> files: array<vec4<f32>, 16>;

fn float(at: u32) -> f32 {
    return bitcast<f32>(data[at]);
}

fn has(flags: u32, flag: u32) -> bool {
    return (flags & flag) != 0u;
}

/// The lower limit for not a number
fn limit(v: f32, low: f32, high: f32) -> f32 {
    if v > low {
        return min(v, high);
    }
    return low;
}

fn limit4(v: vec4<f32>) -> vec4<f32> {
    return vec4(limit(v.x, 0.0, 1.0), limit(v.y, 0.0, 1.0), limit(v.z, 0.0, 1.0), limit(v.w, 0.0, 1.0));
}

/// Red, green, blue and alpha of a color with 8 bits each
fn color(argb: u32) -> vec4<f32> {
    return vec4<f32>(vec4(argb >> 16u, argb >> 8u, argb, argb >> 24u) & vec4(255u)) * (1.0 / 255.0);
}

fn rgb565(v: u32) -> vec4<f32> {
    return vec4(f32(v >> 11u & 31u) / 31.0, f32(v >> 5u & 63u) / 63.0, f32(v & 31u) / 31.0, 1.0);
}

fn compare_numbers(function: u32, is_less: bool, is_equal: bool) -> bool {
    return has(function, 1u) && is_less
        || has(function, 2u) && is_equal
        || has(function, 4u) && !is_less && !is_equal;
}

fn compare(function: u32, a: u32, b: u32) -> bool {
    return compare_numbers(function, a < b, a == b);
}

/// A number with its changes, interpolated
fn number(i: u32) -> f32 {
    let at = shape + SHAPE_START + i;
    return float(at) + float(at + 2u * NUMBERS) * row + float(at + NUMBERS) * column;
}

fn number4(i: u32) -> vec4<f32> {
    return vec4(number(i), number(i + 1u), number(i + 2u), number(i + 3u));
}

/// Changes of four numbers to the next column (1) or row (2)
fn change4(i: u32, way: u32) -> vec4<f32> {
    let at = shape + SHAPE_START + way * NUMBERS + i;
    return vec4(float(at), float(at + 1u), float(at + 2u), float(at + 3u));
}

// Textures

/// The texture at hand
var<private> t: u32;
var<private> t_format: u32;
var<private> t_flags: u32;

/// The word with a byte of the texture, which then is the lowest one
fn bytes(at: u32) -> u32 {
    if at >= data[t + T_LENGTH] {
        return 0u;
    }
    let place = data[t + T_BASE] + at;
    if has(t_flags, COPY) {
        return data[place >> 2u] >> ((place & 3u) * 8u);
    }
    return memory[place >> 2u] >> ((place & 3u) * 8u);
}

fn spread(v: u32) -> u32 {
    let a = (v | v << 8u) & 0x00FF00FFu;
    let b = (a | a << 4u) & 0x0F0F0F0Fu;
    let c = (b | b << 2u) & 0x33333333u;
    return (c | c << 1u) & 0x55555555u;
}

/// Position where the bits of X and Y alternate
fn swizzle(x: u32, y: u32, logs: u32) -> u32 {
    let low = (1u << logs) - 1u;
    return spread(x & low) | spread(y & low) << 1u | (x >> logs | y >> logs) << (logs * 2u);
}

fn position(at: vec3<u32>, size: vec3<u32>) -> u32 {
    if size.z > 1u {
        var result = 0u;
        var bit = 0u;
        for (var i = 0u; i < 12u; i++) {
            for (var axis = 0u; axis < 3u; axis++) {
                if size[axis] >> (i + 1u) != 0u {
                    result |= (at[axis] >> i & 1u) << bit;
                    bit += 1u;
                }
            }
        }
        return result;
    }
    return swizzle(at.x, at.y, countTrailingZeros(min(size.x, size.y)));
}

fn part(v: u32, shift: u32, bits: u32) -> f32 {
    let most = (1u << bits) - 1u;
    return f32(v >> shift & most) / f32(most);
}

fn signed_byte(v: u32) -> f32 {
    return max(f32(bitcast<i32>(v << 24u) >> 24u) / 127.0, -1.0);
}

/// A pixel of a compressed block
fn block_pixel(start: u32, x: u32, y: u32) -> vec4<f32> {
    let size = select(16u, 8u, t_format == 10u);
    if start + size > data[t + T_LENGTH] {
        return vec4(0.0);
    }
    let pixel = (y & 3u) * 4u + (x & 3u);
    let colors = bytes(start + size - 8u);
    let a = colors & 0xFFFFu;
    let b = colors >> 16u;
    let which = bytes(start + size - 4u) >> (pixel * 2u) & 3u;
    let first = rgb565(a);
    let second = rgb565(b);
    var result: vec4<f32>;
    if t_format == 10u && a <= b && which >= 2u {
        if which == 3u {
            return vec4(0.0);
        }
        result = first + (second - first) * 0.5;
    } else {
        switch which {
            case 0u: { result = first; }
            case 1u: { result = second; }
            case 2u: { result = first + (second - first) * (1.0 / 3.0); }
            default: { result = first + (second - first) * (2.0 / 3.0); }
        }
    }
    if t_format == 11u {
        result.w = f32(bytes(start + (y & 3u) * 2u) >> ((x & 3u) * 4u) & 15u) / 15.0;
    } else if t_format == 12u {
        let ends = bytes(start);
        let low = f32(ends & 255u);
        let high = f32(ends >> 8u & 255u);
        // 48 bits after the two values, three for each pixel
        let bit = 16u + pixel * 3u;
        let word = bit / 32u;
        var index = bytes(start + word * 4u) >> (bit % 32u);
        if bit % 32u > 29u {
            index |= bytes(start + word * 4u + 4u) << (32u - bit % 32u);
        }
        let i = f32(index & 7u);
        var alpha: f32;
        if (index & 7u) == 0u {
            alpha = low;
        } else if (index & 7u) == 1u {
            alpha = high;
        } else if low > high {
            alpha = (low * (8.0 - i) + high * (i - 1.0)) / 7.0;
        } else if (index & 7u) == 6u {
            alpha = 0.0;
        } else if (index & 7u) == 7u {
            alpha = 255.0;
        } else {
            alpha = (low * (6.0 - i) + high * (i - 1.0)) / 5.0;
        }
        result.w = alpha / 255.0;
    }
    return result;
}

/// Bytes of a pixel, by format
fn pixel_size() -> u32 {
    switch t_format {
        case 0u, 1u, 9u: { return 1u; }
        case 7u, 8u, 14u, 17u: { return 4u; }
        default: { return 2u; }
    }
}

/// `third` is compared with a depth.
fn texel(base: u32, size: vec3<u32>, at: vec3<u32>, third: f32) -> vec4<f32> {
    if t_format >= 10u && t_format <= 12u {
        let columns = (size.x + 3u) / 4u;
        let rows = (size.y + 3u) / 4u;
        let block = (at.z * rows + at.y / 4u) * columns + at.x / 4u;
        return block_pixel(base + block * select(16u, 8u, t_format == 10u), at.x, at.y);
    }
    var place = base;
    if has(t_flags, RECTANGLE) {
        place += at.y * data[t + T_PITCH] + at.x * pixel_size();
    } else {
        place += position(at, size) * pixel_size();
    }
    let v = bytes(place);
    switch t_format {
        // L8, I8, A8L8
        case 0u: {
            let l = f32(v & 255u) / 255.0;
            return vec4(l, l, l, 1.0);
        }
        case 1u: { return vec4(f32(v & 255u) / 255.0); }
        case 2u: {
            let l = part(v, 0u, 8u);
            return vec4(l, l, l, part(v, 8u, 8u));
        }
        // A1R5G5B5, X1R5G5B5, A4R4G4B4, R5G6B5
        case 3u: { return vec4(part(v, 10u, 5u), part(v, 5u, 5u), part(v, 0u, 5u), part(v, 15u, 1u)); }
        case 4u: { return vec4(part(v, 10u, 5u), part(v, 5u, 5u), part(v, 0u, 5u), 1.0); }
        case 5u: { return vec4(part(v, 8u, 4u), part(v, 4u, 4u), part(v, 0u, 4u), part(v, 12u, 4u)); }
        case 6u: { return rgb565(v & 0xFFFFu); }
        // A8R8G8B8, X8R8G8B8, and 256 colors
        case 7u: { return color(v); }
        case 8u: { return color(v | 0xFF000000u); }
        case 9u: { return color(data[data[t + T_PALETTE] + (v & 255u)]); }
        // Steps, and two numbers
        case 13u: { return vec4(signed_byte(v), signed_byte(v >> 8u), 0.0, 1.0); }
        case 14u: { return vec4(part(v, 16u, 16u), part(v, 0u, 16u), 0.0, 1.0); }
        case 15u: { return vec4(part(v, 8u, 8u), part(v, 0u, 8u), 0.0, 1.0); }
        case 16u: { return vec4(signed_byte(v >> 8u), signed_byte(v), 0.0, 1.0); }
        // Depths
        default: {
            var depth = f32(v & 0xFFFFu) / 65535.0;
            if t_format == 17u {
                depth = f32(v >> 8u) / 16777215.0;
            }
            var functions = array<u32, 8>(0u, 4u, 2u, 6u, 1u, 5u, 3u, 7u);
            let function = functions[data[t + T_COMPARISON] & 7u];
            return vec4(select(0.0, 1.0, compare_numbers(function, third < depth, third == depth)));
        }
    }
}

fn wrap_scale(wrap: u32, v: f32, size: f32) -> f32 {
    switch wrap {
        case 0u: { return (v - floor(v)) * size; }
        case 1u: { return (v - 2.0 * floor(v * 0.5)) * size; }
        case 4u: { return clamp(v, 0.0, 1.0) * size; }
        default: { return clamp(v, -1.0, 2.0) * size; }
    }
}

/// The pixel with a number, or -1 for the border
fn wrap_pixel(wrap: u32, i: i32, size: i32) -> i32 {
    switch wrap {
        case 0u: { return ((i % size) + size) % size; }
        case 1u: {
            let twice = size * 2;
            let at = ((i % twice) + twice) % twice;
            return min(at, twice - 1 - at);
        }
        case 2u: { return clamp(i, 0, size - 1); }
        default: { return select(-1, i, i >= 0 && i < size); }
    }
}

/// Two pixels next to each other along an axis, and the share of the second one
struct Pair {
    near: i32,
    far: i32,
    rest: f32,
}

fn pair(axis: u32, at: f32, size: u32, is_smooth: bool) -> Pair {
    let wrap = data[t + T_WRAP + axis];
    var v: f32;
    if has(t_flags, RECTANGLE) {
        v = clamp(at, -1.0, 8192.0);
    } else {
        v = wrap_scale(wrap, at, f32(size));
    }
    if is_smooth {
        v -= 0.5;
    }
    let whole = floor(v);
    return Pair(
        wrap_pixel(wrap, i32(whole), i32(size)),
        wrap_pixel(wrap, i32(whole) + 1, i32(size)),
        v - whole,
    );
}

/// Read a level with a filter. Programs for graphics cards have no calls, so each function
/// that reads is used in one place only.
fn read_level(side: u32, level: u32, at: vec3<f32>, is_smooth: bool) -> vec4<f32> {
    let place = t + T_LEVELS + level * 4u;
    let base = data[place] + side * data[t + T_SIDE];
    let size = vec3(data[place + 1u], data[place + 2u], data[place + 3u]);
    // No loop that writes to `v[i]`: Direct3D's compiler gives up on those.
    let x = pair(0u, at.x, size.x, is_smooth);
    let y = pair(1u, at.y, size.y, is_smooth);
    var z = Pair();
    if has(t_flags, VOLUME) {
        z = pair(2u, at.z, size.z, is_smooth);
    }
    let axes = select(2u, 3u, has(t_flags, VOLUME));
    let near = vec3(x.near, y.near, z.near);
    let far = vec3(x.far, y.far, z.far);
    let rest = vec3(x.rest, y.rest, z.rest);
    var sum = vec4(0.0);
    for (var i = 0u; i < select(1u, 1u << axes, is_smooth); i++) {
        let corner = vec3((i & 1u) != 0u, (i & 2u) != 0u, (i & 4u) != 0u);
        let pixel = select(near, far, corner);
        var part = vec4(0.0);
        if any(pixel < vec3(0)) {
            part = color(data[t + T_BORDER]);
        } else {
            part = texel(base, size, vec3<u32>(pixel), at.z);
        }
        if !is_smooth {
            return part;
        }
        let share = select(1.0 - rest, rest, corner);
        sum += part * (share.x * share.y * share.z);
    }
    return sum;
}

/// Read the texture. The steps are the changes of the coordinates to the next column and row
/// of the picture.
fn read_texture(side: u32, at: vec3<f32>, step_x: vec3<f32>, step_y: vec3<f32>) -> vec4<f32> {
    let mipmaps = has(t_flags, MIPMAPS);
    var is_smooth = has(t_flags, SMOOTH_NEAR);
    var level = 0.0;
    if mipmaps || is_smooth != has(t_flags, SMOOTH_FAR) {
        var size = vec3(1.0);
        if !has(t_flags, RECTANGLE) {
            let first = t + T_LEVELS;
            size = vec3(f32(data[first + 1u]), f32(data[first + 2u]), f32(data[first + 3u]));
        }
        let a = step_x * size;
        let b = step_y * size;
        let longest = max(dot(a, a), dot(b, b));
        level = float(t + T_LIMITS);
        if longest > 0.0 {
            level = max(log2(longest) * 0.5 + float(t + T_BIAS), level);
        }
        if mipmaps {
            level = min(level, float(t + T_LIMITS + 1u));
        }
        if level > 0.0 {
            is_smooth = has(t_flags, SMOOTH_FAR);
        } else {
            level = 0.0;
        }
    }
    let last = data[t + T_LAST];
    var first = 0u;
    var both = false;
    if mipmaps && level > 0.0 {
        both = has(t_flags, BLENDS_LEVELS);
        first = min(u32(select(level + 0.5, level, both)), last);
        both = both && first < last;
    }
    var result = vec4(0.0);
    for (var i = 0u; i < select(1u, 2u, both); i++) {
        let read = read_level(side, first + i, at, is_smooth);
        if i == 0u {
            result = read;
        } else {
            result += (read - result) * (level - f32(first));
        }
    }
    return result;
}

fn sign_of(v: f32) -> f32 {
    return select(1.0, -1.0, v < 0.0);
}

/// Where a texture is read: the side of a cube, the place and its changes
struct Place {
    side: u32,
    at: vec3<f32>,
    step_x: vec3<f32>,
    step_y: vec3<f32>,
}

/// The place in a cube map for a direction
fn cube_place(way: vec3<f32>, change_x: vec3<f32>, change_y: vec3<f32>) -> Place {
    let size = abs(way);
    var axis = 2u;
    var right = 0u;
    var right_sign = sign_of(way.z);
    var down = 1u;
    var down_sign = -1.0;
    if size.x >= size.y && size.x >= size.z {
        axis = 0u;
        right = 2u;
        right_sign = -sign_of(way.x);
    } else if size.y >= size.z {
        axis = 1u;
        right_sign = 1.0;
        down = 2u;
        down_sign = sign_of(way.y);
    }
    let sign = sign_of(way[axis]);
    let along = size[axis];
    let at = vec2(way[right] * right_sign, way[down] * down_sign) / along;
    let step_x = vec2(change_x[right] * right_sign, change_x[down] * down_sign) - at * change_x[axis] * sign;
    let step_y = vec2(change_y[right] * right_sign, change_y[down] * down_sign) - at * change_y[axis] * sign;
    return Place(
        axis * 2u + select(0u, 1u, way[axis] < 0.0),
        vec3(at * 0.5 + 0.5, 0.0),
        vec3(step_x / along * 0.5, 0.0),
        vec3(step_y / along * 0.5, 0.0),
    );
}

fn texture_kind() -> u32 {
    switch t_format {
        case 13u: { return KIND_STEPS; }
        case 14u, 15u: { return KIND_HIGH_LOW; }
        case 16u: { return KIND_SIGNED_HIGH_LOW; }
        default: { return KIND_COLOR; }
    }
}

/// The product of coordinates with what a stage has read
fn dot_product(at: vec3<f32>, kind: u32, v: vec4<f32>, expands: bool) -> f32 {
    var a = v.xyz;
    if kind == KIND_HIGH_LOW {
        a.z = 1.0;
    } else if kind == KIND_SIGNED_HIGH_LOW {
        a.z = sqrt(max(1.0 - v.x * v.x - v.y * v.y, 0.0));
    } else if kind == KIND_COLOR && expands {
        a = 2.0 * a - 1.0;
    }
    return at.x * a.x + at.y * a.y + at.z * a.z;
}

var<private> has_new_depth: bool;
var<private> new_depth: f32;

/// The stages of the textures. False if the pixel is left out
fn textures(below: f32, w: f32) -> bool {
    var kinds: array<u32, 4>;
    var results: array<vec4<f32>, 4>;
    var dots: array<f32, 4>;
    for (var n = 0u; n < data[state + UNIT_COUNT]; n++) {
        let unit = data[state + UNITS + n];
        let i = data[unit];
        let operation = data[unit + UNIT_OPERATION];
        let raw = number4(9u + i * 4u);
        let at = raw * w;
        let previous = results[data[unit + UNIT_PREVIOUS]];
        let previous_kind = kinds[data[unit + UNIT_PREVIOUS]];
        let signs = data[unit + UNIT_SIGNS];
        // Dot products: alone, for a texture, for the depth
        if operation >= 7u {
            dots[i] = dot_product(at.xyz, previous_kind, previous, has(signs, 16u));
        }
        var above = 0.0;
        if i > 0u {
            above = dots[i - 1u];
        }
        t = unit + TEXTURE;
        t_format = data[t + T_FORMAT];
        t_flags = data[t + T_FLAGS];
        var place = Place();
        var result = vec4(0.0);
        let x = change4(9u + i * 4u, 1u);
        let y = change4(9u + i * 4u, 2u);
        switch operation {
            // A texture
            case 1u: {
                if has(t_flags, CUBE) {
                    place = cube_place(raw.xyz, x.xyz, y.xyz);
                } else {
                    place.at = raw.xyz / raw.w;
                    place.step_x = (x.xyz - place.at * x.w) / raw.w;
                    place.step_y = (y.xyz - place.at * y.w) / raw.w;
                }
            }
            // The coordinates
            case 2u: { result = limit4(at); }
            case 3u: {
                for (var part = 0u; part < 4u; part++) {
                    if (at[part] < 0.0) != has(signs, 1u << part) {
                        return false;
                    }
                }
                continue;
            }
            // Moved by what another has read
            case 4u: {
                if previous_kind != KIND_STEPS {
                    continue;
                }
                let m = vec4(
                    float(unit + UNIT_MATRIX), float(unit + UNIT_MATRIX + 1u),
                    float(unit + UNIT_MATRIX + 2u), float(unit + UNIT_MATRIX + 3u),
                );
                place.step_x = (x.xyz - at.xyz * float(shape + SHAPE_START + NUMBERS)) / below;
                place.step_y = (y.xyz - at.xyz * float(shape + SHAPE_START + 2u * NUMBERS)) / below;
                place.at = at.xyz + vec3(m.xy * previous.x + m.zw * previous.y, 0.0);
            }
            // Alpha and red, or green and blue, as the place
            case 5u: { place.at = vec3(previous.w, previous.x, 0.0); }
            case 6u: { place.at = vec3(previous.y, previous.z, 0.0); }
            case 8u: { place.at = vec3(above, dots[i], 0.0); }
            case 9u: {
                has_new_depth = true;
                new_depth = above / dots[i];
                continue;
            }
            default: { continue; }
        }
        var kind = KIND_COLOR;
        if operation != 2u {
            result = read_texture(place.side, place.at, place.step_x, place.step_y);
            kind = texture_kind();
        }
        kinds[i] = kind;
        results[i] = result;
        // Numbers for other stages are no color.
        if kind == KIND_COLOR {
            files[8u + i] = result;
        }
    }
    return true;
}

// The combiners

/// One of the eight mappings of an input
fn mapped(mapping: u32, v: vec3<f32>) -> vec3<f32> {
    let low = max(v, vec3(0.0));
    switch mapping {
        case 0u: { return low; }
        case 1u: { return 1.0 - min(low, vec3(1.0)); }
        case 2u: { return low * 2.0 - 1.0; }
        case 3u: { return 1.0 - low * 2.0; }
        case 4u: { return low - 0.5; }
        case 5u: { return 0.5 - low; }
        case 6u: { return v; }
        default: { return -v; }
    }
}

/// An input by its byte
fn input(byte: u32) -> vec3<f32> {
    let v = files[byte & 15u];
    return mapped(byte >> 5u & 7u, select(v.xyz, v.www, has(byte, 16u)));
}

/// One number: alpha, or blue
fn single(byte: u32) -> f32 {
    let v = files[byte & 15u];
    return mapped(byte >> 5u & 7u, vec3(select(v.z, v.w, has(byte, 16u)))).x;
}

/// The constants and the fog cannot be written.
fn is_written(file: u32) -> bool {
    return (0x3F30u >> file & 1u) != 0u;
}

fn product(a: u32, b: u32, is_dot: bool) -> vec3<f32> {
    let v = input(a) * input(b);
    return select(v, vec3(v.x + v.y + v.z), is_dot);
}

fn finished(results: u32, v: vec3<f32>) -> vec3<f32> {
    var scales = array<f32, 4>(1.0, 2.0, 4.0, 0.5);
    let bias = select(0.0, -0.5, has(results, 0x8000u));
    return clamp((v + bias) * scales[results >> 16u & 3u], vec3(-1.0), vec3(1.0));
}

fn sum_of(results: u32, ab: vec3<f32>, cd: vec3<f32>, chooses_cd: bool) -> vec3<f32> {
    if has(results, 0x4000u) {
        return select(ab, cd, chooses_cd);
    }
    return ab + cd;
}

fn stage(at: u32) {
    let inputs = data[at];
    let alphas = data[at + 1u];
    let results = data[at + 2u];
    let alpha_results = data[at + 3u];
    files[1] = color(data[at + 4u]);
    files[2] = color(data[at + 5u]);
    let chooses_cd = files[12].w >= 0.5;
    let ab = product(inputs >> 24u, inputs >> 16u, has(results, 0x2000u));
    let cd = product(inputs >> 8u, inputs, has(results, 0x1000u));
    let alpha_ab = vec3(single(alphas >> 24u) * single(alphas >> 16u));
    let alpha_cd = vec3(single(alphas >> 8u) * single(alphas));
    var values = array<vec3<f32>, 3>(alpha_ab, alpha_cd, sum_of(alpha_results, alpha_ab, alpha_cd, chooses_cd));
    var registers = array<u32, 3>(alpha_results >> 4u, alpha_results, alpha_results >> 8u);
    for (var i = 0u; i < 3u; i++) {
        let file = registers[i] & 15u;
        if is_written(file) {
            files[file].w = finished(alpha_results, values[i]).x;
        }
    }
    values = array<vec3<f32>, 3>(ab, cd, sum_of(results, ab, cd, chooses_cd));
    registers = array<u32, 3>(results >> 4u, results, results >> 8u);
    for (var i = 0u; i < 3u; i++) {
        let file = registers[i] & 15u;
        if is_written(file) {
            files[file] = vec4(finished(results, values[i]), files[file].w);
        }
    }
}

/// How much of the color of the pixel is left in the fog
fn fog(mode: u32, distance: f32) -> f32 {
    let size = select(distance, abs(distance), mode >= 0x802u && mode <= 0x804u);
    let v = float(state + FOG + 1u) + float(state + FOG + 2u) * size;
    var factor = v - 1.0;
    if mode == 0x800u || mode == 0x802u {
        factor = exp2(16.0 * (v - 1.5));
    } else if mode == 0x801u || mode == 0x803u {
        factor = exp2(-32.0 * (v - 1.5) * (v - 1.5));
    }
    return limit(factor, 0.0, 1.0);
}

var<private> result_color: vec4<f32>;

/// Color of the pixel in `result_color`. False if it is left out
fn shade(flags: u32) -> bool {
    let below = number(0u);
    let w = 1.0 / below;
    files = array<vec4<f32>, 16>();
    files[4] = limit4(number4(1u) * w);
    files[5] = limit4(number4(5u) * w);
    files[3] = color(data[state + FOG_COLOR]);
    files[3].w = 1.0;
    if has(flags, HAS_FOG) {
        files[3].w = fog(data[state + FOG], number(25u) * w);
    }
    has_new_depth = false;
    if data[state + UNIT_COUNT] != 0u && !textures(below, w) {
        return false;
    }
    files[12].w = files[8].w;
    for (var i = 0u; i < data[state + STAGE_COUNT]; i++) {
        stage(state + STAGES + i * 6u);
    }
    files[1] = color(data[state + LAST_CONSTANTS]);
    files[2] = color(data[state + LAST_CONSTANTS + 1u]);
    let first = data[state + LAST];
    let second = data[state + LAST + 1u];
    let most = select(2.0, 1.0, has(second, 0x80u));
    let sum = clamp(files[12].xyz, vec3(0.0), vec3(1.0)) + clamp(files[5].xyz, vec3(0.0), vec3(1.0));
    files[14] = vec4(min(sum, vec3(most)), files[14].w);
    files[15] = vec4(input(second >> 24u) * input(second >> 16u), files[15].w);
    let a = input(first >> 24u);
    let v = a * input(first >> 16u) + (1.0 - a) * input(first >> 8u) + input(first);
    result_color = limit4(vec4(v, single(second >> 8u)));
    return true;
}

// The end of a pixel

var<private> old_color: u32;
var<private> old_depth: u32;
var<private> has_color: bool;
var<private> has_depth: bool;

fn operate(which: u32, old: u32) -> u32 {
    let reference = data[state + STENCIL + 1u];
    let mask = data[state + STENCIL + 3u];
    var new_value = old;
    switch data[state + STENCIL + 4u + which] {
        case 0u: { new_value = 0u; }
        case 0x150Au: { new_value = ~old; }
        case 0x1E01u: { new_value = reference; }
        case 0x1E02u: { new_value = min(old + 1u, 255u); }
        case 0x1E03u: { new_value = max(old, 1u) - 1u; }
        case 0x8507u: { new_value = old + 1u; }
        case 0x8508u: { new_value = old - 1u; }
        default: {}
    }
    return old & ~mask | new_value & mask & 255u;
}

/// Test the depth and the stencil, and write them
fn depth_passes(flags: u32, depth: u32) -> bool {
    let is_short = has(flags, SHORT_DEPTH);
    var deep = old_depth;
    var old_stencil = 0u;
    if !is_short {
        deep = old_depth >> 8u;
        old_stencil = old_depth & 255u;
    }
    var stencil = old_stencil;
    var new_deep = deep;
    var passes = true;
    if has(flags, HAS_STENCIL) {
        let mask = data[state + STENCIL + 2u];
        if !compare(data[state + STENCIL], data[state + STENCIL + 1u] & mask, old_stencil & mask) {
            stencil = operate(0u, old_stencil);
            passes = false;
        }
    }
    if passes {
        if has(flags, TESTS_DEPTH) {
            passes = compare(data[state + DEPTH_FUNCTION], depth, deep);
            if passes && has(flags, WRITES_DEPTH) {
                new_deep = depth;
            }
        }
        if has(flags, HAS_STENCIL) {
            stencil = operate(1u + select(0u, 1u, passes), old_stencil);
        }
    }
    let result = select(new_deep << 8u | stencil, new_deep, is_short);
    if result != old_depth {
        old_depth = result;
        has_depth = true;
    }
    return passes;
}

fn decode(format: u32, v: u32) -> vec4<f32> {
    switch format {
        case 0u: { return rgb565(v); }
        case 1u, 4u: { return color(v | 0xFF000000u); }
        case 2u: { return color(v); }
        case 5u, 6u: {
            return vec4(vec3<f32>(vec3(v >> 10u, v >> 5u, v) & vec3(31u)) / 31.0, 1.0);
        }
        default: { return vec4(0.0, 0.0, f32(v & 255u) / 255.0, 1.0); }
    }
}

fn encode(format: u32, v: vec4<f32>, threshold: f32) -> u32 {
    if format == 0u {
        let most = vec3(31.0, 63.0, 31.0);
        let parts = min(vec3<u32>(v.xyz * most + threshold), vec3(31u, 63u, 31u));
        return parts.x << 11u | parts.y << 5u | parts.z;
    }
    if format >= 5u {
        let parts = min(vec3<u32>(v.xyz * 31.0 + threshold), vec3(31u));
        return (format - 5u) << 15u | parts.x << 10u | parts.y << 5u | parts.z;
    }
    var parts = min(vec4<u32>(v * 255.0 + 0.5), vec4(255u));
    if format == 3u {
        return parts.z;
    }
    if format == 1u {
        parts.w = 255u;
    } else if format == 4u {
        parts.w = 0u;
    }
    return parts.w << 24u | parts.x << 16u | parts.y << 8u | parts.z;
}

fn blend_factor(factor: u32, source: vec4<f32>, old: vec4<f32>) -> vec4<f32> {
    let at = state + BLEND + 3u;
    let constant = vec4(float(at), float(at + 1u), float(at + 2u), float(at + 3u));
    switch factor {
        case 0u: { return vec4(0.0); }
        case 0x300u: { return source; }
        case 0x301u: { return 1.0 - source; }
        case 0x302u: { return source.wwww; }
        case 0x303u: { return 1.0 - source.wwww; }
        case 0x304u: { return old.wwww; }
        case 0x305u: { return 1.0 - old.wwww; }
        case 0x306u: { return old; }
        case 0x307u: { return 1.0 - old; }
        case 0x308u: { return vec4(vec3(min(source.w, 1.0 - old.w)), 1.0); }
        case 0x8001u: { return constant; }
        case 0x8002u: { return 1.0 - constant; }
        case 0x8003u: { return constant.wwww; }
        case 0x8004u: { return 1.0 - constant.wwww; }
        default: { return vec4(1.0); }
    }
}

fn blended(source: vec4<f32>, old: vec4<f32>) -> vec4<f32> {
    let a = source * blend_factor(data[state + BLEND], source, old);
    let b = old * blend_factor(data[state + BLEND + 1u], source, old);
    switch data[state + BLEND + 2u] {
        case 0x8007u: { return limit4(min(source, old)); }
        case 0x8008u: { return limit4(max(source, old)); }
        case 0x800Au: { return limit4(a - b); }
        case 0x800Bu: { return limit4(b - a); }
        default: { return limit4(a + b); }
    }
}

fn logic(operation: u32, source: u32, old: u32) -> u32 {
    switch operation & 15u {
        case 0u: { return 0u; }
        case 1u: { return source & old; }
        case 2u: { return source & ~old; }
        case 3u: { return source; }
        case 4u: { return ~source & old; }
        case 5u: { return old; }
        case 6u: { return source ^ old; }
        case 7u: { return source | old; }
        case 8u: { return ~(source | old); }
        case 9u: { return ~(source ^ old); }
        case 10u: { return ~old; }
        case 11u: { return source | ~old; }
        case 12u: { return ~source; }
        case 13u: { return ~source | old; }
        case 14u: { return ~(source & old); }
        default: { return 0xFFFFFFFFu; }
    }
}

fn write_color(flags: u32, x: u32, y: u32) {
    let format = data[state + FORMAT];
    var v = result_color;
    if has(flags, BLENDS) && !has(flags, HAS_LOGIC) {
        v = blended(v, decode(format, old_color));
    }
    var threshold = 0.5;
    if has(flags, DITHERS) {
        // Two bits of the place, as in the table of output.rs
        let a = (x ^ y) & 1u;
        let b = ((x >> 1u) ^ (y >> 1u)) & 1u;
        let step = a * 8u + (y & 1u) * 4u + b * 2u + (y >> 1u & 1u);
        threshold = (f32(step) + 0.5) / 16.0;
    }
    var result = encode(format, v, threshold);
    if has(flags, HAS_LOGIC) {
        result = logic(data[state + LOGIC], result, old_color);
    }
    let mask = data[state + MASK];
    old_color = old_color & ~mask | result & mask;
    has_color = true;
}

// Numbers with a sign, 32 bits before the point and 32 after it

fn add64(a: vec2<u32>, b: vec2<u32>) -> vec2<u32> {
    let low = a.x + b.x;
    return vec2(low, a.y + b.y + select(0u, 1u, low < a.x));
}

/// `b` has 16 bits at most.
fn mul64(a: vec2<u32>, b: u32) -> vec2<u32> {
    let low = (a.x & 0xFFFFu) * b;
    let high = (a.x >> 16u) * b + (low >> 16u);
    return vec2(high << 16u | low & 0xFFFFu, a.y * b + (high >> 16u));
}

fn is_less64(a: vec2<u32>, b: vec2<u32>) -> bool {
    return bitcast<i32>(a.y) < bitcast<i32>(b.y) || a.y == b.y && a.x < b.x;
}

/// Within the limits of the depth, and rounded
fn limited_depth(v: vec2<u32>) -> u32 {
    let low = vec2(data[state + DEPTHS], data[state + DEPTHS + 1u]);
    let high = vec2(data[state + DEPTHS + 2u], data[state + DEPTHS + 3u]);
    var depth = v;
    if is_less64(depth, low) {
        depth = low;
    }
    if is_less64(high, depth) {
        depth = high;
    }
    return add64(depth, vec2(0x80000000u, 0u)).y;
}

fn depth_part(i: u32) -> vec2<u32> {
    let at = shape + SHAPE_DEPTH + i * 2u;
    return vec2(data[at], data[at + 1u]);
}

/// Draw the shape at hand in a pixel
fn draw(x: u32, y: u32) {
    let line = y - data[shape + SHAPE_ROWS];
    if y < data[shape + SHAPE_ROWS] || line >= data[shape + SHAPE_ROWS + 1u] {
        return;
    }
    let span = data[data[shape + SHAPE_SPANS] + line];
    if x < (span & 0xFFFFu) || x >= span >> 16u {
        return;
    }
    state = data[shape + SHAPE_STATE];
    let flags = data[state + FLAGS];
    if has(flags, FILLS) {
        let masks = vec2(data[state + 1u], data[state + 2u]);
        old_color = old_color & ~masks.x | data[state + 3u] & masks.x;
        old_depth = old_depth & ~masks.y | data[state + 4u] & masks.y;
        has_color |= masks.x != 0u;
        has_depth |= masks.y != 0u;
        return;
    }
    if has(flags, HAS_STIPPLE) && (data[state + STIPPLE + (y & 31u)] >> (31u - (x & 31u)) & 1u) == 0u {
        return;
    }
    let across = x - data[shape + SHAPE_FIRST];
    let down = y - data[shape + SHAPE_FIRST + 1u];
    column = f32(across);
    row = f32(down);
    let exact = add64(depth_part(0u), add64(mul64(depth_part(1u), across), mul64(depth_part(2u), down)));
    var depth = limited_depth(exact);
    let is_early = has(flags, IS_EARLY);
    if is_early {
        if has(flags, USES_DEPTH) && !depth_passes(flags, depth) {
            return;
        }
        if !has(flags, USES_COLOR) {
            return;
        }
    }
    if !shade(flags) {
        return;
    }
    if !is_early {
        if has(flags, TESTS_ALPHA) {
            let alpha = u32(result_color.w * 255.0 + 0.5);
            if !compare(data[state + ALPHA], alpha, data[state + ALPHA + 1u]) {
                return;
            }
        }
        if has_new_depth {
            if !(new_depth >= 0.0 && new_depth <= 1.0) {
                return;
            }
            let v = new_depth * f32(data[state + DEEPEST]);
            let whole = floor(v);
            depth = limited_depth(vec2(u32((v - whole) * 65536.0) << 16u, u32(whole)));
        }
        if has(flags, USES_DEPTH) && !depth_passes(flags, depth) {
            return;
        }
    }
    if has(flags, USES_COLOR) {
        write_color(flags, x, y);
    }
}

fn place(plane: vec4<u32>, x: u32, y: u32) -> u32 {
    if has(plane.w, 0x80000000u) {
        let logs = vec2(plane.w & 255u, plane.w >> 8u & 255u);
        return plane.x + swizzle(x, y, min(logs.x, logs.y)) * plane.z;
    }
    return plane.x + y * plane.y + x * plane.z;
}

/// What the pixels of the square have become, and whether they were drawn: two of them are in
/// one word when they have 16 bits.
var<workgroup> colors: array<u32, 256>;
var<workgroup> depths: array<u32, 256>;
var<workgroup> drawn: array<u32, 256>;

fn load(plane: vec4<u32>, at: u32) -> u32 {
    let word = memory[at >> 2u];
    return select(word, word >> ((at & 2u) * 8u) & 0xFFFFu, plane.z == 2u);
}

@compute @workgroup_size(16, 16)
fn draw_tile(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) local: vec3<u32>,
    @builtin(local_invocation_index) index: u32,
) {
    let square = job.start + group.x * 3u;
    let tile = data[square];
    let x = (tile & 0xFFFFu) * TILE + local.x;
    let y = (tile >> 16u) * TILE + local.y;
    let color_at = place(job.color, x, y);
    let depth_at = place(job.depth, x, y);
    if job.color.z != 0u {
        old_color = load(job.color, color_at);
    }
    if job.depth.z != 0u {
        old_depth = load(job.depth, depth_at);
    }
    let first = job.lists + data[square + 1u];
    let count = data[square + 2u];
    for (var i = 0u; i < count; i++) {
        shape = data[first + i];
        draw(x, y);
    }
    if job.color.z == 4u && has_color {
        memory[color_at >> 2u] = old_color;
    }
    if job.depth.z == 4u && has_depth {
        memory[depth_at >> 2u] = old_depth;
    }
    colors[index] = old_color;
    depths[index] = old_depth;
    drawn[index] = select(0u, 1u, has_color) | select(0u, 2u, has_depth);
    workgroupBarrier();
    if (index & 1u) == 0u {
        let both = drawn[index] | drawn[index + 1u];
        if job.color.z == 2u && has(both, 1u) {
            memory[color_at >> 2u] = colors[index] & 0xFFFFu | colors[index + 1u] << 16u;
        }
        if job.depth.z == 2u && has(both, 2u) {
            memory[depth_at >> 2u] = depths[index] & 0xFFFFu | depths[index + 1u] << 16u;
        }
    }
}
