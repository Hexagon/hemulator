//! 80-bit extended precision arithmetic as the x87 does it.
//!
//! All operations work on integers, so results are the same on every host.
//! Each operation takes a [`Ctx`] with the rounding mode and the precision
//! control, and collects the exceptions it causes in it.
//!
//! References: Intel 64 and IA-32 SDM volume 1, chapters 4 and 8; Intel387 DX
//! User's Manual, chapter 3 (rounding, special numbers and exceptions).

use std::cmp::Ordering;

/// Invalid operation
pub const EX_INVALID: u16 = 0x01;
/// Denormal operand
pub const EX_DENORMAL: u16 = 0x02;
/// Division of a finite number by zero
pub const EX_ZERO_DIVIDE: u16 = 0x04;
/// Result too large
pub const EX_OVERFLOW: u16 = 0x08;
/// Result too small to be exact
pub const EX_UNDERFLOW: u16 = 0x10;
/// Rounded result
pub const EX_PRECISION: u16 = 0x20;

/// Exponent bias of the extended format
pub const BIAS: i32 = 16383;
/// Exponent field of infinities and NaNs
const EXP_MAX: i32 = 0x7FFF;
const INT_BIT: u64 = 1 << 63;
const QUIET_BIT: u64 = 1 << 62;

/// How results are rounded (the RC field of the control word)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rounding {
    NearestEven,
    Down,
    Up,
    Zero,
}

/// Rounding settings and the exceptions raised so far
#[derive(Debug, Clone, Copy)]
pub struct Ctx {
    pub rounding: Rounding,
    /// Bits of the significand that arithmetic results keep: 24, 53 or 64
    pub precision: u32,
    /// Exceptions raised (EX_*)
    pub flags: u16,
    /// Exceptions that are not masked. Overflow and underflow give a result
    /// with a wrapped exponent instead of infinity or a denormal then.
    pub unmasked: u16,
    /// The last rounding went away from zero (condition code C1)
    pub rounded_up: bool,
}

impl Default for Ctx {
    fn default() -> Self {
        Self::new(Rounding::NearestEven, 64)
    }
}

impl Ctx {
    pub fn new(rounding: Rounding, precision: u32) -> Self {
        Self {
            rounding,
            precision,
            flags: 0,
            unmasked: 0,
            rounded_up: false,
        }
    }

    fn raise(&mut self, flags: u16) {
        self.flags |= flags;
    }
}

/// An 80-bit extended real: sign, 15-bit exponent and a 64-bit significand
/// with an explicit integer bit
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct F80 {
    /// Sign (bit 15) and biased exponent
    pub se: u16,
    /// Significand; bit 63 is the integer bit
    pub m: u64,
}

/// What a bit pattern stands for
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Zero,
    /// Exponent 0 and a significand that is not 0
    Denormal,
    Normal,
    Infinity,
    QuietNan,
    SignalingNan,
    /// Patterns without the integer bit that the 387 and later reject
    Unsupported,
}

/// A finite number other than zero: `m` has its top bit set and the value is
/// `m * 2^(e - 63)`
#[derive(Clone, Copy)]
struct Num {
    sign: bool,
    e: i32,
    m: u64,
}

impl F80 {
    pub const ZERO: F80 = F80 { se: 0, m: 0 };
    pub const ONE: F80 = F80 {
        se: 0x3FFF,
        m: INT_BIT,
    };
    /// The quiet NaN that masked invalid operations return
    pub const INDEFINITE: F80 = F80 {
        se: 0xFFFF,
        m: 0xC000_0000_0000_0000,
    };

    pub const fn from_bits(se: u16, m: u64) -> F80 {
        F80 { se, m }
    }

    pub fn infinity(sign: bool) -> F80 {
        F80 {
            se: 0x7FFF | (sign as u16) << 15,
            m: INT_BIT,
        }
    }

    pub fn zero(sign: bool) -> F80 {
        F80 {
            se: (sign as u16) << 15,
            m: 0,
        }
    }

    #[inline]
    pub fn sign(self) -> bool {
        self.se & 0x8000 != 0
    }

    #[inline]
    fn exp(self) -> i32 {
        (self.se & 0x7FFF) as i32
    }

    pub fn negate(self) -> F80 {
        F80 {
            se: self.se ^ 0x8000,
            m: self.m,
        }
    }

    pub fn abs(self) -> F80 {
        F80 {
            se: self.se & 0x7FFF,
            m: self.m,
        }
    }

    #[inline]
    pub fn class(self) -> Class {
        let e = self.exp();
        if e == 0 {
            if self.m == 0 {
                Class::Zero
            } else {
                Class::Denormal
            }
        } else if self.m & INT_BIT == 0 {
            Class::Unsupported
        } else if e != EXP_MAX {
            Class::Normal
        } else if self.m == INT_BIT {
            Class::Infinity
        } else if self.m & QUIET_BIT != 0 {
            Class::QuietNan
        } else {
            Class::SignalingNan
        }
    }

    pub fn is_zero(self) -> bool {
        self.class() == Class::Zero
    }

    pub fn is_infinite(self) -> bool {
        self.class() == Class::Infinity
    }

    /// NaN or a pattern that counts as an invalid operand
    pub fn is_nan(self) -> bool {
        matches!(
            self.class(),
            Class::QuietNan | Class::SignalingNan | Class::Unsupported
        )
    }

    /// The number behind a normal or denormal pattern
    #[inline]
    fn num(self) -> Num {
        let shift = self.m.leading_zeros() as i32;
        Num {
            sign: self.sign(),
            e: self.exp().max(1) - BIAS - shift,
            m: self.m << shift,
        }
    }

    /// A denormal with the integer bit set gets the exponent of the normal
    /// number that it equals
    fn canonical(self) -> F80 {
        F80 {
            se: self.se | (self.exp() == 0 && self.m & INT_BIT != 0) as u16,
            m: self.m,
        }
    }

    /// Unbiased exponent and significand (top bit set) of a number that is
    /// neither zero, infinite nor NaN
    pub fn parts(self) -> (i32, u64) {
        let n = self.num();
        (n.e, n.m)
    }

    /// `m * 2^(e - 63)`, exactly; `m` must have its top bit set and `e` must
    /// be in the range of normal numbers
    pub fn from_parts(sign: bool, e: i32, m: u64) -> F80 {
        debug_assert!(m & INT_BIT != 0 && (1 - BIAS..=BIAS).contains(&e));
        F80 {
            se: (e + BIAS) as u16 | (sign as u16) << 15,
            m,
        }
    }
}

/// Whether a rounding step adds one to the last bit that is kept
#[inline]
fn increments(rounding: Rounding, sign: bool, lsb: bool, half: bool, rest: bool) -> bool {
    match rounding {
        Rounding::NearestEven => half && (rest || lsb),
        Rounding::Down => sign && (half || rest),
        Rounding::Up => !sign && (half || rest),
        Rounding::Zero => false,
    }
}

/// Keep the top `bits` bits of `m`:`low`. Returns the significand, whether it
/// overflowed into the next exponent, and whether bits were lost.
#[inline]
fn round_bits(ctx: &mut Ctx, sign: bool, m: u64, low: u64, bits: u32) -> (u64, bool, bool) {
    let (keep, half, rest, unit) = if bits == 64 {
        (m, low >> 63 != 0, low << 1 != 0, 1u64)
    } else {
        let drop = 64 - bits;
        let mask = (1u64 << drop) - 1;
        let top = 1u64 << (drop - 1);
        (
            m & !mask,
            m & top != 0,
            m & (top - 1) != 0 || low != 0,
            1 << drop,
        )
    };
    if !half && !rest {
        ctx.rounded_up = false;
        return (keep, false, false);
    }
    let up = increments(ctx.rounding, sign, keep & unit != 0, half, rest);
    ctx.rounded_up = up;
    if up {
        let (r, carry) = keep.overflowing_add(unit);
        (r, carry, true)
    } else {
        (keep, false, true)
    }
}

/// Shift a 128-bit value right, keeping lost bits as a sticky bit
#[inline]
fn shift_right_sticky(v: u128, n: u32) -> u128 {
    if n == 0 {
        v
    } else if n >= 128 {
        (v != 0) as u128
    } else {
        (v >> n) | (v << (128 - n) != 0) as u128
    }
}

/// Round `v * 2^(e - 127)` (`v` has its top bit set) to the precision of the
/// context and pack it
#[inline]
fn pack(ctx: &mut Ctx, sign: bool, e: i32, v: u128) -> F80 {
    pack_precision(ctx, sign, e, v, ctx.precision)
}

fn pack_precision(ctx: &mut Ctx, sign: bool, e: i32, v: u128, bits: u32) -> F80 {
    debug_assert!(v >> 127 == 1);
    let s = (sign as u16) << 15;
    let mut biased = e + BIAS;
    if biased <= 0 {
        // Tininess is detected after rounding: a number that rounds up to the
        // smallest normal number is not tiny
        let mut trial = *ctx;
        let (_, carry, _) = round_bits(&mut trial, sign, (v >> 64) as u64, v as u64, bits);
        let tiny = biased < 0 || !carry;
        if ctx.unmasked & EX_UNDERFLOW != 0 && tiny {
            ctx.raise(EX_UNDERFLOW);
            biased += 0x6000;
            if biased <= 0 {
                ctx.raise(EX_PRECISION);
                return F80::zero(sign);
            }
        } else {
            let d = shift_right_sticky(v, (1 - biased) as u32);
            let (m, carry, inexact) = round_bits(ctx, sign, (d >> 64) as u64, d as u64, bits);
            debug_assert!(!carry);
            if inexact {
                ctx.raise(EX_PRECISION | if tiny { EX_UNDERFLOW } else { 0 });
            }
            return F80 {
                se: s | (m >> 63) as u16,
                m,
            };
        }
    }
    let (mut m, carry, inexact) = round_bits(ctx, sign, (v >> 64) as u64, v as u64, bits);
    if carry {
        m = INT_BIT;
        biased += 1;
    }
    if inexact {
        ctx.raise(EX_PRECISION);
    }
    if biased >= EXP_MAX {
        ctx.raise(EX_OVERFLOW);
        if ctx.unmasked & EX_OVERFLOW != 0 {
            biased -= 0x6000;
            if biased >= EXP_MAX {
                ctx.raise(EX_PRECISION);
                ctx.rounded_up = true;
                return F80::infinity(sign);
            }
        } else {
            ctx.raise(EX_PRECISION);
            let to_infinity = match ctx.rounding {
                Rounding::NearestEven => true,
                Rounding::Down => sign,
                Rounding::Up => !sign,
                Rounding::Zero => false,
            };
            ctx.rounded_up = to_infinity;
            return if to_infinity {
                F80::infinity(sign)
            } else {
                F80 {
                    se: s | 0x7FFE,
                    m: u64::MAX << (64 - bits),
                }
            };
        }
    }
    F80 {
        se: s | biased as u16,
        m,
    }
}

/// Round `v * 2^(e - 127)` to 64 bits whatever the precision control says
/// (the transcendental instructions ignore it)
pub(super) fn pack_wide(ctx: &mut Ctx, sign: bool, e: i32, v: u128) -> F80 {
    if v == 0 {
        return F80::zero(sign);
    }
    let shift = v.leading_zeros();
    pack_precision(ctx, sign, e - shift as i32, v << shift, 64)
}

/// The NaN that an operation on `a` and `b` gives, at least one of them being
/// a NaN or an unsupported pattern
pub fn propagate_nan(ctx: &mut Ctx, a: F80, b: F80) -> F80 {
    let (ca, cb) = (a.class(), b.class());
    if ca == Class::Unsupported || cb == Class::Unsupported {
        ctx.raise(EX_INVALID);
        return F80::INDEFINITE;
    }
    if ca == Class::SignalingNan || cb == Class::SignalingNan {
        ctx.raise(EX_INVALID);
    }
    let quiet = |x: F80| F80 {
        se: x.se,
        m: x.m | QUIET_BIT,
    };
    let nan = |c: Class| matches!(c, Class::QuietNan | Class::SignalingNan);
    match (nan(ca), nan(cb)) {
        (true, false) => quiet(a),
        (false, true) => quiet(b),
        _ => {
            // A signaling and a quiet NaN: the quiet one. Otherwise the one
            // with the larger significand, or the positive one of equals.
            if ca == Class::SignalingNan && cb == Class::QuietNan {
                b
            } else if ca == Class::QuietNan && cb == Class::SignalingNan {
                a
            } else {
                match (a.m << 1).cmp(&(b.m << 1)) {
                    Ordering::Greater => quiet(a),
                    Ordering::Less => quiet(b),
                    Ordering::Equal => quiet(if a.se < b.se { a } else { b }),
                }
            }
        }
    }
}

/// The result of an operation on one NaN
pub fn propagate_one(ctx: &mut Ctx, a: F80) -> F80 {
    propagate_nan(ctx, a, a)
}

pub(super) fn invalid(ctx: &mut Ctx) -> F80 {
    ctx.raise(EX_INVALID);
    F80::INDEFINITE
}

fn note_denormals(ctx: &mut Ctx, a: Class, b: Class) {
    if a == Class::Denormal || b == Class::Denormal {
        ctx.raise(EX_DENORMAL);
    }
}

pub fn add(ctx: &mut Ctx, a: F80, b: F80) -> F80 {
    let (ca, cb) = (a.class(), b.class());
    if ca == Class::Normal && cb == Class::Normal {
        return add_numbers(ctx, a.num(), b.num());
    }
    if a.is_nan() || b.is_nan() {
        return propagate_nan(ctx, a, b);
    }
    match (ca, cb) {
        (Class::Infinity, Class::Infinity) => {
            if a.sign() == b.sign() {
                a
            } else {
                invalid(ctx)
            }
        }
        (Class::Infinity, _) => {
            note_denormals(ctx, ca, cb);
            a
        }
        (_, Class::Infinity) => {
            note_denormals(ctx, ca, cb);
            b
        }
        (Class::Zero, Class::Zero) => {
            if a.sign() == b.sign() {
                a
            } else {
                F80::zero(ctx.rounding == Rounding::Down)
            }
        }
        (Class::Zero, _) | (_, Class::Zero) => {
            note_denormals(ctx, ca, cb);
            let n = if ca == Class::Zero { b } else { a }.num();
            pack(ctx, n.sign, n.e, (n.m as u128) << 64)
        }
        _ => {
            note_denormals(ctx, ca, cb);
            add_numbers(ctx, a.num(), b.num())
        }
    }
}

pub fn sub(ctx: &mut Ctx, a: F80, b: F80) -> F80 {
    if a.is_nan() || b.is_nan() {
        // The sign of a NaN is not changed
        return propagate_nan(ctx, a, b);
    }
    add(ctx, a, b.negate())
}

#[inline]
fn add_numbers(ctx: &mut Ctx, a: Num, b: Num) -> F80 {
    let (big, small) = if (a.e, a.m) >= (b.e, b.m) {
        (a, b)
    } else {
        (b, a)
    };
    // One bit of headroom for the carry
    let x = (big.m as u128) << 63;
    let y = shift_right_sticky((small.m as u128) << 63, (big.e - small.e) as u32);
    let v = if big.sign == small.sign { x + y } else { x - y };
    if v == 0 {
        return F80::zero(ctx.rounding == Rounding::Down);
    }
    let shift = v.leading_zeros();
    pack(ctx, big.sign, big.e + 1 - shift as i32, v << shift)
}

pub fn mul(ctx: &mut Ctx, a: F80, b: F80) -> F80 {
    let (ca, cb) = (a.class(), b.class());
    let sign = a.sign() != b.sign();
    if ca != Class::Normal || cb != Class::Normal {
        if a.is_nan() || b.is_nan() {
            return propagate_nan(ctx, a, b);
        }
        match (ca, cb) {
            (Class::Infinity, Class::Zero) | (Class::Zero, Class::Infinity) => return invalid(ctx),
            _ => note_denormals(ctx, ca, cb),
        }
        if ca == Class::Infinity || cb == Class::Infinity {
            return F80::infinity(sign);
        }
        if ca == Class::Zero || cb == Class::Zero {
            return F80::zero(sign);
        }
    }
    let (x, y) = (a.num(), b.num());
    let v = x.m as u128 * y.m as u128;
    let shift = v.leading_zeros();
    pack(ctx, sign, x.e + y.e + 1 - shift as i32, v << shift)
}

/// 128-bit quotient of `n`:0 / `d` with a sticky last bit (`n < d`)
fn divide_significands(n: u64, d: u64) -> u128 {
    let hi = ((n as u128) << 64) / d as u128;
    let r = ((n as u128) << 64) - hi * d as u128;
    let lo = (r << 64) / d as u128;
    let rest = (r << 64) - lo * d as u128;
    (hi << 64) | lo | (rest != 0) as u128
}

pub fn div(ctx: &mut Ctx, a: F80, b: F80) -> F80 {
    let (ca, cb) = (a.class(), b.class());
    let sign = a.sign() != b.sign();
    if ca != Class::Normal || cb != Class::Normal {
        if a.is_nan() || b.is_nan() {
            return propagate_nan(ctx, a, b);
        }
        match (ca, cb) {
            (Class::Infinity, Class::Infinity) | (Class::Zero, Class::Zero) => return invalid(ctx),
            (Class::Infinity, _) => {
                note_denormals(ctx, ca, cb);
                return F80::infinity(sign);
            }
            (_, Class::Infinity) => {
                note_denormals(ctx, ca, cb);
                return F80::zero(sign);
            }
            (Class::Zero, _) => {
                note_denormals(ctx, ca, cb);
                return F80::zero(sign);
            }
            (_, Class::Zero) => {
                ctx.raise(EX_ZERO_DIVIDE);
                return F80::infinity(sign);
            }
            _ => note_denormals(ctx, ca, cb),
        }
    }
    let (x, y) = (a.num(), b.num());
    if x.m >= y.m {
        // 1 + rest / divisor
        let v = shift_right_sticky(divide_significands(x.m - y.m, y.m), 1);
        pack(ctx, sign, x.e - y.e, v | 1 << 127)
    } else {
        pack(ctx, sign, x.e - y.e - 1, divide_significands(x.m, y.m))
    }
}

pub fn sqrt(ctx: &mut Ctx, a: F80) -> F80 {
    match a.class() {
        Class::Zero => return a,
        Class::Normal | Class::Denormal | Class::Infinity if a.sign() => return invalid(ctx),
        Class::Infinity => return a,
        Class::Normal => {}
        Class::Denormal => ctx.raise(EX_DENORMAL),
        _ => return propagate_one(ctx, a),
    }
    let n = a.num();
    // An even exponent and a radicand in [2^126, 2^128), so that the root
    // has 64 bits
    let odd = n.e & 1 != 0;
    let v = (n.m as u128) << if odd { 64 } else { 63 };
    let mut root = (v as f64).sqrt() as u128;
    root = root.min(u64::MAX as u128);
    // Newton's method from a 53-bit estimate
    for _ in 0..2 {
        root = ((root + v / root) >> 1).min(u64::MAX as u128);
    }
    while root * root > v {
        root -= 1;
    }
    while root < u64::MAX as u128 && (root + 1) * (root + 1) <= v {
        root += 1;
    }
    // The next bits: is the rest above half a unit, that is, root + 1/2?
    let rest = v - root * root;
    let low = if rest == 0 {
        0
    } else if rest > root {
        INT_BIT | 1
    } else {
        1
    };
    let e = (n.e - odd as i32) / 2;
    pack(ctx, false, e, root << 64 | low as u128)
}

/// Compare; `None` when the operands are unordered. `quiet` comparisons
/// (FUCOM) accept quiet NaNs without an exception.
pub fn compare(ctx: &mut Ctx, a: F80, b: F80, quiet: bool) -> Option<Ordering> {
    let (ca, cb) = (a.class(), b.class());
    if a.is_nan() || b.is_nan() {
        if !quiet || ca != Class::QuietNan && a.is_nan() || cb != Class::QuietNan && b.is_nan() {
            ctx.raise(EX_INVALID);
        }
        return None;
    }
    note_denormals(ctx, ca, cb);
    if ca == Class::Zero && cb == Class::Zero {
        return Some(Ordering::Equal);
    }
    if a.sign() != b.sign() {
        return Some(if a.sign() {
            Ordering::Less
        } else {
            Ordering::Greater
        });
    }
    // Pseudo-denormals have the value of exponent 1
    let key = |x: F80| (if x.m == 0 { 0 } else { x.exp().max(1) }, x.m);
    let order = key(a).cmp(&key(b));
    Some(if a.sign() { order.reverse() } else { order })
}

/// Round to an integral value (FRNDINT)
pub fn round_to_integral(ctx: &mut Ctx, a: F80) -> F80 {
    match a.class() {
        Class::Zero | Class::Infinity => return a,
        Class::Normal => {}
        Class::Denormal => ctx.raise(EX_DENORMAL),
        _ => return propagate_one(ctx, a),
    }
    let n = a.num();
    if n.e >= 63 {
        return a;
    }
    let (v, inexact) = integer_part(ctx, n);
    if inexact {
        ctx.raise(EX_PRECISION);
    }
    if v == 0 {
        return F80::zero(n.sign);
    }
    let shift = v.leading_zeros();
    F80::from_parts(n.sign, 63 - shift as i32, v << shift)
}

/// The magnitude of a number below 2^64 as a rounded integer, and whether it
/// was rounded. The result can be 2^64, which gives 0 with a carry only for
/// exponents of 63, where nothing is rounded.
fn integer_part(ctx: &mut Ctx, n: Num) -> (u64, bool) {
    if n.e >= 63 {
        ctx.rounded_up = false;
        return (n.m, false);
    }
    let v = shift_right_sticky((n.m as u128) << 64, (63 - n.e) as u32);
    let (r, _, inexact) = round_bits(ctx, n.sign, (v >> 64) as u64, v as u64, 64);
    (r, inexact)
}

/// Convert to a signed integer of `bits` bits. An operand that does not fit is
/// an invalid operation and gives the integer indefinite (the most negative
/// number).
pub fn to_int(ctx: &mut Ctx, a: F80, bits: u32) -> i64 {
    let indefinite = i64::MIN >> (64 - bits);
    match a.class() {
        Class::Zero => return 0,
        Class::Normal | Class::Denormal => {}
        _ => {
            ctx.raise(EX_INVALID);
            return indefinite;
        }
    }
    let n = a.num();
    if n.e > 63 {
        ctx.raise(EX_INVALID);
        return indefinite;
    }
    let before = *ctx;
    let (v, inexact) = integer_part(ctx, n);
    let limit = 1u64 << (bits - 1);
    if v > limit || (v == limit && !n.sign) {
        *ctx = before;
        ctx.rounded_up = false;
        ctx.raise(EX_INVALID);
        return indefinite;
    }
    if inexact {
        ctx.raise(EX_PRECISION);
    }
    if n.sign {
        (v as i64).wrapping_neg()
    } else {
        v as i64
    }
}

pub fn from_int(v: i64) -> F80 {
    if v == 0 {
        return F80::ZERO;
    }
    let m = v.unsigned_abs();
    let shift = m.leading_zeros();
    F80::from_parts(v < 0, 63 - shift as i32, m << shift)
}

/// Load a binary interchange format with `frac` fraction bits and `exp`
/// exponent bits from the low bits of `bits`
fn load(ctx: &mut Ctx, bits: u64, frac: u32, exp: u32) -> F80 {
    let sign = bits >> (frac + exp) & 1 != 0;
    let e = (bits >> frac) as i32 & ((1 << exp) - 1);
    let f = bits & ((1 << frac) - 1);
    let bias = (1 << (exp - 1)) - 1;
    let s = (sign as u16) << 15;
    if e == (1 << exp) - 1 {
        let m = INT_BIT | f << (63 - frac);
        if f != 0 && m & QUIET_BIT == 0 {
            ctx.raise(EX_INVALID);
            return F80 {
                se: s | 0x7FFF,
                m: m | QUIET_BIT,
            };
        }
        return F80 { se: s | 0x7FFF, m };
    }
    if e == 0 {
        if f == 0 {
            return F80::zero(sign);
        }
        ctx.raise(EX_DENORMAL);
        let shift = f.leading_zeros();
        return F80::from_parts(sign, 1 - bias - frac as i32 + 63 - shift as i32, f << shift);
    }
    F80 {
        se: s | (e - bias + BIAS) as u16,
        m: INT_BIT | f << (63 - frac),
    }
}

pub fn from_f32(ctx: &mut Ctx, bits: u32) -> F80 {
    load(ctx, bits as u64, 23, 8)
}

pub fn from_f64(ctx: &mut Ctx, bits: u64) -> F80 {
    load(ctx, bits, 52, 11)
}

/// Load a zero or a normal number
#[inline]
pub(super) fn from_normal_f64(v: f64) -> F80 {
    let bits = v.to_bits();
    let sign = (bits >> 48) as u16 & 0x8000;
    if bits << 1 == 0 {
        return F80 { se: sign, m: 0 };
    }
    F80 {
        se: sign | (((bits >> 52) as u16 & 0x7FF) + (BIAS - 1023) as u16),
        m: INT_BIT | bits << 11,
    }
}

/// The same value in double precision if it is a zero or a normal number there
#[inline]
pub(super) fn to_normal_f64(v: F80) -> Option<f64> {
    let sign = (v.se as u64 & 0x8000) << 48;
    let e = (v.se & 0x7FFF).wrapping_sub((BIAS - 1023) as u16);
    if (1..0x7FF).contains(&e) && v.m & INT_BIT != 0 && v.m & 0x7FF == 0 {
        return Some(f64::from_bits(
            sign | (e as u64) << 52 | (v.m & !INT_BIT) >> 11,
        ));
    }
    (v.se & 0x7FFF == 0 && v.m == 0).then(|| f64::from_bits(sign))
}

/// Round to a binary interchange format
fn store(ctx: &mut Ctx, a: F80, frac: u32, exp: u32) -> u64 {
    let s = (a.sign() as u64) << (frac + exp);
    let max = (1u64 << exp) - 1;
    let bias = (1i32 << (exp - 1)) - 1;
    match a.class() {
        Class::Zero => return s,
        Class::Infinity => return s | max << frac,
        Class::Normal | Class::Denormal => {}
        Class::Unsupported => {
            ctx.raise(EX_INVALID);
            return 1 << (frac + exp) | max << frac | 1 << (frac - 1);
        }
        c => {
            if c == Class::SignalingNan {
                ctx.raise(EX_INVALID);
            }
            return s | max << frac | (a.m | QUIET_BIT) << 1 >> (64 - frac);
        }
    }
    let n = a.num();
    let bits = frac + 1;
    let mut e = n.e + bias;
    if e <= 0 {
        let mut trial = *ctx;
        let (_, carry, _) = round_bits(&mut trial, n.sign, n.m, 0, bits);
        let tiny = e < 0 || !carry;
        if tiny && ctx.unmasked & EX_UNDERFLOW != 0 {
            // Nothing is stored
            ctx.raise(EX_UNDERFLOW);
            return s;
        }
        let v = shift_right_sticky((n.m as u128) << 64, (1 - e) as u32);
        let (m, _, inexact) = round_bits(ctx, n.sign, (v >> 64) as u64, v as u64, bits);
        if inexact {
            ctx.raise(EX_PRECISION | if tiny { EX_UNDERFLOW } else { 0 });
        }
        // A carry into the integer bit makes it the smallest normal number
        return s | m >> (64 - bits);
    }
    let (m, carry, inexact) = round_bits(ctx, n.sign, n.m, 0, bits);
    e += carry as i32;
    if e >= max as i32 {
        ctx.raise(EX_OVERFLOW);
        if ctx.unmasked & EX_OVERFLOW != 0 {
            return s;
        }
        ctx.raise(EX_PRECISION);
        let to_infinity = match ctx.rounding {
            Rounding::NearestEven => true,
            Rounding::Down => n.sign,
            Rounding::Up => !n.sign,
            Rounding::Zero => false,
        };
        ctx.rounded_up = to_infinity;
        return if to_infinity {
            s | max << frac
        } else {
            s | ((max << frac) - 1)
        };
    }
    if inexact {
        ctx.raise(EX_PRECISION);
    }
    s | (e as u64) << frac | (m << 1 >> (64 - frac))
}

pub fn to_f32(ctx: &mut Ctx, a: F80) -> u32 {
    store(ctx, a, 23, 8) as u32
}

pub fn to_f64(ctx: &mut Ctx, a: F80) -> u64 {
    store(ctx, a, 52, 11)
}

/// Packed BCD (FBLD): 18 digits and a sign
pub fn from_bcd(b: &[u8; 10]) -> F80 {
    let v = b[..9].iter().rev().fold(0u64, |v, d| {
        v * 100 + (d >> 4) as u64 * 10 + (d & 15) as u64
    });
    let r = from_int(v as i64);
    if b[9] & 0x80 != 0 {
        r.negate()
    } else {
        r
    }
}

/// Convert to packed BCD (FBSTP)
pub fn to_bcd(ctx: &mut Ctx, a: F80) -> [u8; 10] {
    const INDEFINITE: [u8; 10] = [0, 0, 0, 0, 0, 0, 0, 0xC0, 0xFF, 0xFF];
    let before = *ctx;
    let v = to_int(ctx, a, 64);
    if ctx.flags & EX_INVALID != 0 && before.flags & EX_INVALID == 0
        || v.unsigned_abs() > 999_999_999_999_999_999
    {
        *ctx = before;
        ctx.raise(EX_INVALID);
        return INDEFINITE;
    }
    let mut n = v.unsigned_abs();
    let mut out = [0u8; 10];
    for d in &mut out[..9] {
        *d = (n % 10) as u8 | ((n / 10 % 10) as u8) << 4;
        n /= 100;
    }
    out[9] = (a.sign() as u8) << 7;
    out
}

/// An exact result that equals an operand: a denormal is an underflow if that
/// is not masked
fn unchanged(ctx: &mut Ctx, a: F80) -> F80 {
    if a.class() != Class::Denormal {
        return a;
    }
    let n = a.num();
    pack_precision(ctx, n.sign, n.e, (n.m as u128) << 64, 64)
}

/// What a partial remainder knows of the quotient
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quotient {
    /// The low bits
    Bits(u64),
    /// The reduction is not complete (C2)
    Partial,
    /// There is none: an operand was a NaN or invalid
    Undefined,
}

/// Partial remainder (FPREM with `nearest` false, FPREM1 with it true).
pub fn remainder(ctx: &mut Ctx, a: F80, b: F80, nearest: bool) -> (F80, Quotient) {
    let (ca, cb) = (a.class(), b.class());
    if a.is_nan() || b.is_nan() {
        return (propagate_nan(ctx, a, b), Quotient::Undefined);
    }
    if ca == Class::Infinity || cb == Class::Zero {
        return (invalid(ctx), Quotient::Undefined);
    }
    note_denormals(ctx, ca, cb);
    if ca == Class::Zero || cb == Class::Infinity {
        return (a.canonical(), Quotient::Bits(0));
    }
    let (x, y) = (a.num(), b.num());
    let d = x.e - y.e;
    if d < -1 || (d < 0 && !nearest) {
        return (unchanged(ctx, a), Quotient::Bits(0));
    }
    let finish = |ctx: &mut Ctx, sign: bool, e: i32, m: u64| -> F80 {
        if m == 0 {
            return F80::zero(a.sign());
        }
        let shift = m.leading_zeros() as i32;
        // The remainder is exact; it can only be denormal
        let mut wide = *ctx;
        let r = pack_precision(&mut wide, sign, e - shift, (m as u128) << (64 + shift), 64);
        ctx.flags |= wide.flags;
        r
    };
    if d >= 64 {
        // Reduce the exponent difference by 32 to 63 and let the program
        // repeat the instruction
        let steps = 32 + (d & 31);
        let r = reduce(x.m, y.m, steps).0;
        return (finish(ctx, x.sign, x.e - steps, r), Quotient::Partial);
    }
    if d < 0 {
        // |a| is between a quarter of |b| and |b|: the quotient is 0 or 1
        let twice = x.m; // in units of y's exponent minus one
        let half_way = y.m;
        if twice > half_way {
            let r = ((y.m as u128) << 1) - x.m as u128;
            let shift = (r >> 64 != 0) as u32;
            debug_assert!(shift == 0);
            return (finish(ctx, !x.sign, x.e, r as u64), Quotient::Bits(1));
        }
        return (unchanged(ctx, a), Quotient::Bits(0));
    }
    let (mut r, mut q) = reduce(x.m, y.m, d);
    let mut sign = x.sign;
    if nearest {
        // r is below y; go to the other side when it is nearer
        let other = y.m - r;
        if r > other || (r == other && q & 1 != 0) {
            r = other;
            q = q.wrapping_add(1);
            sign = !sign;
        }
    }
    (finish(ctx, sign, y.e, r), Quotient::Bits(q))
}

/// `(x * 2^steps) mod y` and the low bits of the quotient
fn reduce(x: u64, y: u64, steps: i32) -> (u64, u64) {
    let v = (x as u128) << steps;
    ((v % y as u128) as u64, (v / y as u128) as u64)
}

/// `a * 2^n` with `n` the integer part of `b` (FSCALE)
pub fn scale(ctx: &mut Ctx, a: F80, b: F80) -> F80 {
    let (ca, cb) = (a.class(), b.class());
    if a.is_nan() || b.is_nan() {
        return propagate_nan(ctx, a, b);
    }
    match (ca, cb) {
        (Class::Infinity, Class::Infinity) if b.sign() => return invalid(ctx),
        (Class::Zero, Class::Infinity) if !b.sign() => return invalid(ctx),
        (Class::Infinity | Class::Zero, _) => {
            note_denormals(ctx, ca, cb);
            return a.canonical();
        }
        (_, Class::Infinity) => {
            note_denormals(ctx, ca, cb);
            return if b.sign() {
                F80::zero(a.sign())
            } else {
                F80::infinity(a.sign())
            };
        }
        (_, Class::Zero) => {
            note_denormals(ctx, ca, cb);
            return a.canonical();
        }
        _ => note_denormals(ctx, ca, cb),
    }
    let (x, y) = (a.num(), b.num());
    let n = if y.e < 0 {
        0
    } else if y.e > 16 {
        0x1_0000
    } else {
        (y.m >> (63 - y.e)) as i32
    };
    let n = if y.sign { -n } else { n };
    pack_precision(ctx, x.sign, x.e + n, (x.m as u128) << 64, 64)
}

/// Exponent and significand (FXTRACT)
pub fn extract(ctx: &mut Ctx, a: F80) -> (F80, F80) {
    match a.class() {
        Class::Zero => {
            ctx.raise(EX_ZERO_DIVIDE);
            return (F80::infinity(true), a);
        }
        Class::Infinity => return (F80::infinity(false), a),
        Class::Normal => {}
        Class::Denormal => ctx.raise(EX_DENORMAL),
        _ => {
            let n = propagate_one(ctx, a);
            return (n, n);
        }
    }
    let n = a.num();
    (from_int(n.e as i64), F80::from_parts(n.sign, 0, n.m))
}
