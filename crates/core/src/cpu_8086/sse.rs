//! Arithmetic of the SSE instructions, on four numbers of single precision.
//!
//! The results are rounded as MXCSR says and are the same on every host: they are
//! computed in double precision, from which one more rounding to single precision
//! is always right.
//!
//! References: Intel 64 and IA-32 SDM volume 1, chapters 10 (SSE) and 11.5 (SIMD
//! exceptions), and volume 2. The order of the exceptions, and the results of RCP
//! and RSQRT, for which Intel only gives the largest error, were measured on a
//! Core processor; `tests_sse.rs` compares with the host.

/// The four numbers of a register, the lowest first
pub(super) type Xmm = [u32; 4];

/// MXCSR after a reset: all exceptions masked
pub(super) const MXCSR_RESET: u32 = 0x1F80;
/// For save states from before there was one
pub(super) fn mxcsr_after_reset() -> u32 {
    MXCSR_RESET
}

/// The bits that MXCSR has. Bit 6 (denormals are zeros) came with the Pentium 4.
pub(super) const MXCSR_BITS: u32 = 0xFFBF;

// The exceptions, at their places in MXCSR; the masks are 7 bits higher
const INVALID: u32 = 0x01;
const DENORMAL: u32 = 0x02;
const ZERO_DIVIDE: u32 = 0x04;
const OVERFLOW: u32 = 0x08;
const UNDERFLOW: u32 = 0x10;
const PRECISION: u32 = 0x20;
/// Those that are found before the calculation
const BEFORE: u32 = INVALID | DENORMAL | ZERO_DIVIDE;
const FLUSH_TO_ZERO: u32 = 0x8000;

const DOWN: u32 = 1;
const UP: u32 = 2;
const TO_ZERO: u32 = 3;

const SIGN: u32 = 0x8000_0000;
const INFINITY: u32 = 0x7F80_0000;
const QUIET: u32 = 0x0040_0000;
/// The NaN of invalid operations
const INDEFINITE: u32 = 0xFFC0_0000;

/// The arithmetic instructions, by the byte after 0Fh
const SQRT: u8 = 0x51;
const RSQRT: u8 = 0x52;
const RCP: u8 = 0x53;
const ADD: u8 = 0x58;
const MUL: u8 = 0x59;
const SUB: u8 = 0x5C;
const MIN: u8 = 0x5D;
const DIV: u8 = 0x5E;
const MAX: u8 = 0x5F;

/// The result of the instruction 0Fh `OP` with destination `a`, source `b` and
/// the byte after the operands, and the exceptions. The scalar form changes only
/// the lowest number.
#[inline(always)]
pub(super) fn operate<const OP: u8, const SCALAR: bool>(
    a: Xmm,
    b: Xmm,
    imm: u8,
    mxcsr: u32,
) -> (Xmm, u32) {
    let bits = |f: fn(u32, u32) -> u32| (std::array::from_fn(|i| f(a[i], b[i])), 0);
    match OP {
        // MOVAPS
        0x28 => (b, 0),
        // UNPCKLPS, UNPCKHPS
        0x14 => ([a[0], b[0], a[1], b[1]], 0),
        0x15 => ([a[2], b[2], a[3], b[3]], 0),
        // ANDPS, ANDNPS, ORPS, XORPS
        0x54 => bits(|a, b| a & b),
        0x55 => bits(|a, b| !a & b),
        0x56 => bits(|a, b| a | b),
        0x57 => bits(|a, b| a ^ b),
        // SHUFPS
        0xC6 => {
            let from = |i: u8| (imm >> (2 * i) & 3) as usize;
            ([a[from(0)], a[from(1)], b[from(2)], b[from(3)]], 0)
        }
        _ => {
            let mut result = a;
            let mut exceptions = 0;
            for i in 0..if SCALAR { 1 } else { 4 } {
                let (v, e) = if OP == 0xC2 {
                    compare(a[i], b[i], imm)
                } else {
                    calculate::<OP>(a[i], b[i], mxcsr)
                };
                result[i] = v;
                exceptions |= e;
            }
            (result, exceptions)
        }
    }
}

/// Whether an instruction has a form with F3h, which works on the lowest number
/// only
pub(super) fn has_scalar(op: u8) -> bool {
    matches!(op, SQRT..=RCP | ADD | MUL | SUB..=MAX | 0xC2)
}

/// [`operate`] with an opcode that is not known in advance
pub(super) fn operate_any(op: u8, scalar: bool, a: Xmm, b: Xmm, imm: u8, mxcsr: u32) -> (Xmm, u32) {
    macro_rules! choose {
        ($($op:literal)*) => {
            match (op, scalar) {
                $(
                    ($op, false) => operate::<$op, false>(a, b, imm, mxcsr),
                    ($op, true) => operate::<$op, true>(a, b, imm, mxcsr),
                )*
                _ => unreachable!("not an SSE operation"),
            }
        };
    }
    choose!(0x14 0x15 0x28 0x51 0x52 0x53 0x54 0x55 0x56 0x57 0x58 0x59 0x5C 0x5D 0x5E 0x5F
        0xC2 0xC6)
}

/// Note the exceptions of an instruction in MXCSR. False if one of them is not
/// masked: the instruction then has no result.
#[inline(always)]
pub(super) fn note_exceptions(mxcsr: &mut u32, exceptions: u32) -> bool {
    let unmasked = exceptions & !(*mxcsr >> 7);
    *mxcsr |= if unmasked & BEFORE != 0 {
        // The calculation did not take place
        exceptions & BEFORE
    } else {
        exceptions
    };
    unmasked == 0
}

fn is_denormal(v: u32) -> bool {
    v & INFINITY == 0 && v & !SIGN != 0
}

fn is_nan(v: u32) -> bool {
    v & !SIGN > INFINITY
}

fn is_signaling(v: u32) -> bool {
    is_nan(v) && v & QUIET == 0
}

fn denormal(v: u32) -> u32 {
    if is_denormal(v) {
        DENORMAL
    } else {
        0
    }
}

fn invalid(is: bool) -> u32 {
    if is {
        INVALID
    } else {
        0
    }
}

#[inline(always)]
fn calculate<const OP: u8>(a: u32, b: u32, mxcsr: u32) -> (u32, u32) {
    let (x, y) = (f32::from_bits(a), f32::from_bits(b));
    // The common case, as the host does it: rounding to nearest, no exception that
    // shows, and only ordinary numbers
    if matches!(OP, ADD | SUB | MUL | DIV) && mxcsr & 0x7FA0 == 0x1FA0 {
        let r = match OP {
            ADD => x + y,
            SUB => x - y,
            MUL => x * y,
            _ => x / y,
        };
        let ordinary = |v: f32| v.abs() > f32::MIN_POSITIVE && v.abs() < f32::INFINITY;
        if ordinary(x) && ordinary(y) && ordinary(r) {
            return (r.to_bits(), 0);
        }
    }
    calculate_all::<OP>(a, b, mxcsr)
}

#[inline(never)]
fn calculate_all<const OP: u8>(a: u32, b: u32, mxcsr: u32) -> (u32, u32) {
    // Those with one operand
    match OP {
        RCP => return (reciprocal(b), 0),
        RSQRT => return (reciprocal_root(b), 0),
        SQRT if is_nan(b) => return (b | QUIET, invalid(is_signaling(b))),
        SQRT if b & SIGN != 0 && b != SIGN => return (INDEFINITE, INVALID),
        SQRT => {
            let (r, e) = round((f32::from_bits(b) as f64).sqrt(), mxcsr);
            return (r, e | denormal(b));
        }
        _ => {}
    }
    let (x, y) = (f32::from_bits(a), f32::from_bits(b));
    let denormal = denormal(a) | denormal(b);
    if matches!(OP, MIN | MAX) {
        if is_nan(a) || is_nan(b) {
            return (b, INVALID);
        }
        let first = if OP == MIN { x < y } else { x > y };
        return (if first { a } else { b }, denormal);
    }
    if is_nan(a) || is_nan(b) {
        let nan = if is_nan(a) { a } else { b };
        return (nan | QUIET, invalid(is_signaling(a) || is_signaling(b)));
    }
    let (x, y) = (x as f64, if OP == SUB { -(y as f64) } else { y as f64 });
    let exact = match OP {
        ADD | SUB => {
            if x.is_infinite() && y == -x {
                return (INDEFINITE, INVALID);
            }
            if x == -y && x.is_sign_negative() != y.is_sign_negative() {
                let down = mxcsr >> 13 & 3 == DOWN;
                return (if down { SIGN } else { 0 }, denormal);
            }
            sum(x, y)
        }
        MUL => {
            if (x == 0.0 && y.is_infinite()) || (x.is_infinite() && y == 0.0) {
                return (INDEFINITE, INVALID);
            }
            x * y
        }
        _ => {
            if (x == 0.0 && y == 0.0) || (x.is_infinite() && y.is_infinite()) {
                return (INDEFINITE, INVALID);
            }
            if y == 0.0 && x.is_finite() {
                return ((a ^ b) & SIGN | INFINITY, ZERO_DIVIDE);
            }
            x / y
        }
    };
    let (r, exceptions) = round(exact, mxcsr);
    (r, exceptions | denormal)
}

/// The sum of two numbers of single precision. If it does not fit, its last bit
/// is 1, so that rounding it again gives the right result.
fn sum(x: f64, y: f64) -> f64 {
    let s = x + y;
    if s.is_infinite() {
        return s;
    }
    // What the rounding took away (Knuth's TwoSum)
    let of_y = s - x;
    let rest = (x - (s - of_y)) + (y - of_y);
    if rest == 0.0 || s.to_bits() & 1 != 0 {
        s
    } else if (rest > 0.0) == (s > 0.0) {
        f64::from_bits(s.to_bits() + 1)
    } else {
        f64::from_bits(s.to_bits() - 1)
    }
}

/// Round to single precision, without a limit for small numbers
fn round_to_single(v: f64, mode: u32) -> f32 {
    let r = v as f32;
    let (wide, down) = (r as f64, v < 0.0);
    match mode {
        DOWN if wide > v => r.next_down(),
        UP if wide < v => r.next_up(),
        TO_ZERO if !down && wide > v => r.next_down(),
        TO_ZERO if down && wide < v => r.next_up(),
        _ => r,
    }
}

/// Round a result as MXCSR says, and find the exceptions of that
fn round(v: f64, mxcsr: u32) -> (u32, u32) {
    if v == 0.0 || v.is_infinite() {
        return ((v as f32).to_bits(), 0);
    }
    let mode = mxcsr >> 13 & 3;
    let r = round_to_single(v, mode);
    let exact = r as f64 == v;
    let precision = if exact { 0 } else { PRECISION };
    // 2^128, and 2^64 more than the smallest normal number
    let limit = f32::MAX as f64 + 2f64.powi(104);
    let overflow = r.is_infinite() || v.abs() >= limit;
    if overflow {
        return (r.to_bits(), OVERFLOW | PRECISION);
    }
    // Whether it is too small is decided after rounding to the full precision
    let tiny = v.abs() < f32::MIN_POSITIVE as f64
        && round_to_single(v * 2f64.powi(64), mode).abs() < f32::MIN_POSITIVE * 2f32.powi(64);
    if tiny {
        let masked = mxcsr & UNDERFLOW << 7 != 0;
        if masked && mxcsr & FLUSH_TO_ZERO != 0 {
            let zero = if v < 0.0 { SIGN } else { 0 };
            return (zero, UNDERFLOW | PRECISION);
        }
        if !masked || !exact {
            return (r.to_bits(), UNDERFLOW | precision);
        }
    }
    (r.to_bits(), precision)
}

/// RCPPS: looked up by the 11 highest bits of the fraction, for the middle of
/// their range, with 12 bits
fn reciprocal(v: u32) -> u32 {
    let sign = v & SIGN;
    let exponent = v >> 23 & 0xFF;
    if is_nan(v) {
        return v | QUIET;
    }
    if exponent == 0 {
        return sign | INFINITY;
    }
    // Results below the smallest normal number become zero
    if exponent > 252 {
        return sign;
    }
    // (1 + (index + 0.5) / 2048) is `middle` / 4096
    let middle = 4096 + 2 * (v >> 12 & 0x7FF) + 1;
    // Its reciprocal is between 1/2 and 1
    let result = ((1 << 26) / middle + 1) >> 1;
    sign | (253 - exponent) << 23 | (result - 4096) << 11
}

/// RSQRTPS: by the lowest bit of the exponent and the 10 highest of the fraction
fn reciprocal_root(v: u32) -> u32 {
    if is_nan(v) {
        return v | QUIET;
    }
    let exponent = v >> 23 & 0xFF;
    if exponent == 0 {
        return v & SIGN | INFINITY;
    }
    if v & SIGN != 0 {
        return INDEFINITE;
    }
    if exponent == 255 {
        return 0;
    }
    // The number is `middle` / 2048 * 2^odd * 4^half
    let (odd, half) = ((exponent + 1) & 1, (exponent as i32 - 127) >> 1);
    let middle = (2048 + 2 * (v >> 13 & 0x3FF) + 1) << odd;
    // Its root is between 1 and 2, and the reciprocal between 1/2 and 1
    let result = (8192.0 / (middle as f64 / 2048.0).sqrt()).round() as u32;
    ((126 - half) as u32) << 23 | (result - 4096) << 11
}

/// CMPPS: all ones if the relation is true
fn compare(a: u32, b: u32, relation: u8) -> (u32, u32) {
    let (x, y) = (f32::from_bits(a), f32::from_bits(b));
    let unordered = is_nan(a) || is_nan(b);
    let is = match relation & 3 {
        0 => x == y,
        1 => x < y,
        2 => x <= y,
        _ => unordered,
    };
    let is = is != (relation & 4 != 0);
    // Smaller and larger make no sense with any NaN
    let quiet_is_invalid = matches!(relation & 3, 1 | 2);
    let exceptions = if unordered {
        invalid(quiet_is_invalid || is_signaling(a) || is_signaling(b))
    } else {
        denormal(a) | denormal(b)
    };
    (if is { u32::MAX } else { 0 }, exceptions)
}

/// COMISS and UCOMISS: ZF, PF and CF, and the exceptions
pub(super) fn compare_to_flags(a: u32, b: u32, quiet: bool) -> ([bool; 3], u32) {
    if is_nan(a) || is_nan(b) {
        let e = invalid(!quiet || is_signaling(a) || is_signaling(b));
        return ([true; 3], e);
    }
    let (x, y) = (f32::from_bits(a), f32::from_bits(b));
    ([x == y, false, x < y], denormal(a) | denormal(b))
}

/// CVTPS2PI and CVTSS2SI; CVTTPS2PI and CVTTSS2SI cut the fraction off
#[inline(always)]
pub(super) fn to_integer(v: u32, truncate: bool, mxcsr: u32) -> (u32, u32) {
    let v = f32::from_bits(v) as f64;
    let mode = if truncate { TO_ZERO } else { mxcsr >> 13 & 3 };
    let r = match mode {
        DOWN => v.floor(),
        UP => v.ceil(),
        TO_ZERO => v.trunc(),
        _ => v.round_ties_even(),
    };
    if !(-2147483648.0..=2147483647.0).contains(&r) {
        return (SIGN, INVALID);
    }
    (r as i32 as u32, if r == v { 0 } else { PRECISION })
}

/// CVTPI2PS and CVTSI2SS
#[inline(always)]
pub(super) fn from_integer(v: u32, mxcsr: u32) -> (u32, u32) {
    round(v as i32 as f64, mxcsr)
}
