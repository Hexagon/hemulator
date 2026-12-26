//! VR4300 floating point unit (COP1).
//!
//! Arithmetic is computed with the host's IEEE-754 operations in
//! round-to-nearest; exactness, the other rounding modes and the IEEE
//! exception flags are derived with error-free transformations (TwoSum and
//! fused multiply-add residuals), so results are bit-exact for every MIPS
//! rounding mode without changing the host FPU state.
//!
//! Nearly all operations of games are plain: zero or normal operands and
//! results, round to nearest, no trap on inexact results. [`Fpu::quick`]
//! does those; the general code takes the rest.

use super::{exc, FpuMode, Vr4300, Vr4300Bus};
use serde::{Deserialize, Serialize};

// FCR31 bits
const FLAG_SHIFT: u32 = 2;
const ENABLE_SHIFT: u32 = 7;
const CAUSE_SHIFT: u32 = 12;
const CAUSE_E: u32 = 1 << 17;
const FCR31_C: u32 = 1 << 23;
const FCR31_FS: u32 = 1 << 24;
const FCR31_MASK: u32 = 0x0183_FFFF;

/// IEEE exception bits in flag/enable/cause order.
pub(crate) const X_I: u32 = 1 << 0; // inexact
pub(crate) const X_U: u32 = 1 << 1; // underflow
pub(crate) const X_O: u32 = 1 << 2; // overflow
pub(crate) const X_Z: u32 = 1 << 3; // division by zero
pub(crate) const X_V: u32 = 1 << 4; // invalid operation

/// FPU register file and control/status register.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Fpu {
    /// Floating point registers, always stored in the FR=1 (32 x 64-bit) layout.
    pub fpr: [u64; 32],
    /// Control/status register (FCR31).
    pub fcr31: u32,
}

impl Default for Fpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Fpu {
    pub fn new() -> Self {
        Self {
            fpr: [0; 32],
            fcr31: 0,
        }
    }

    #[inline]
    fn rounding(&self) -> Round {
        match self.fcr31 & 3 {
            0 => Round::Nearest,
            1 => Round::Zero,
            2 => Round::Up,
            _ => Round::Down,
        }
    }
}

/// Operations [`Fpu::quick`] knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Quick {
    AddS,
    SubS,
    MulS,
    DivS,
    SqrtS,
    AbsS,
    NegS,
    TruncWS,
    CvtDS,
    CompareS,
    AddD,
    SubD,
    MulD,
    CvtSD,
    CvtSW,
}

impl Quick {
    /// How many operations there are.
    #[cfg(vr4300_jit)]
    pub(crate) const COUNT: usize = Quick::CvtSW as usize + 1;

    /// The operation COP1 instruction `w` asks for, with its stall in
    /// PClocks.
    #[inline(always)]
    pub(crate) fn of(w: u32) -> Option<(Self, u32)> {
        Some(match ((w >> 21) & 0x1F, w & 0x3F) {
            (0x10, 0x00) => (Quick::AddS, 2),
            (0x10, 0x01) => (Quick::SubS, 2),
            (0x10, 0x02) => (Quick::MulS, 4),
            (0x10, 0x03) => (Quick::DivS, 28),
            (0x10, 0x04) => (Quick::SqrtS, 28),
            (0x10, 0x05) => (Quick::AbsS, 0),
            (0x10, 0x07) => (Quick::NegS, 0),
            (0x10, 0x0D) => (Quick::TruncWS, 4),
            (0x10, 0x21) => (Quick::CvtDS, 0),
            (0x10, 0x30..=0x3F) => (Quick::CompareS, 0),
            (0x11, 0x00) => (Quick::AddD, 2),
            (0x11, 0x01) => (Quick::SubD, 2),
            (0x11, 0x02) => (Quick::MulD, 7),
            (0x11, 0x20) => (Quick::CvtSD, 1),
            (0x14, 0x20) => (Quick::CvtSW, 4),
            _ => return None,
        })
    }
}

/// `bits` is a zero or normal single.
#[inline(always)]
fn plain_s(bits: u32) -> bool {
    (bits & 0x7FFF_FFFF).wrapping_sub(0x0080_0000) < 0x7F00_0000 || bits << 1 == 0
}

/// `bits` is a normal single, and not so small that rounding could have made
/// it normal.
#[inline(always)]
fn safe_s(bits: u32) -> bool {
    (bits & 0x7FFF_FFFF).wrapping_sub(0x0100_0000) < 0x7E80_0000
}

/// `bits` is a normal double far from the ends of the range, where sums and
/// products of such doubles and the errors of these are normal too.
#[inline(always)]
fn medium_d(bits: u64) -> bool {
    ((bits >> 52) & 0x7FF).wrapping_sub(0x300) < 0x200
}

impl Fpu {
    /// Do `op` as asked for by instruction `w` with registers `fs`, `ft` and
    /// `fd` (as `fpr` index) if it is a plain case; `false`: nothing done.
    /// Coprocessor 1 must be usable. The caller accounts for the stall.
    #[inline(always)]
    pub(crate) fn quick(&mut self, op: Quick, w: u32, fs: usize, ft: usize, fd: usize) -> bool {
        let fcr31 = self.fcr31;
        let (x, y) = (self.fpr[fs] as u32, self.fpr[ft] as u32);
        let (a, b) = (f32::from_bits(x), f32::from_bits(y));
        if op == Quick::CompareS {
            if a.is_nan() || b.is_nan() {
                return false;
            }
            let c = (w & 4 != 0 && a < b) || (w & 2 != 0 && a == b);
            self.fcr31 = (fcr31 & !(0x3F << CAUSE_SHIFT | FCR31_C)) | u32::from(c) << 23;
            return true;
        }
        // Round to nearest, inexact results do not trap.
        if fcr31 & (3 | X_I << ENABLE_SHIFT) != 0 {
            return false;
        }
        let (result, inexact) = match op {
            Quick::AddS | Quick::SubS => {
                if !plain_s(x) || !plain_s(y) {
                    return false;
                }
                let (a, b) = (
                    f64::from(a),
                    f64::from(if op == Quick::SubS { -b } else { b }),
                );
                let s = a + b;
                let r = s as f32;
                if !safe_s(r.to_bits()) && s != 0.0 {
                    return false;
                }
                // TwoSum: the error of `s`.
                let v = s - a;
                let error = (a - (s - v)) + (b - v);
                (u64::from(r.to_bits()), f64::from(r) != s || error != 0.0)
            }
            Quick::MulS => {
                if !plain_s(x) || !plain_s(y) {
                    return false;
                }
                let p = f64::from(a) * f64::from(b); // exact
                let r = p as f32;
                if !safe_s(r.to_bits()) && p != 0.0 {
                    return false;
                }
                (u64::from(r.to_bits()), f64::from(r) != p)
            }
            Quick::DivS => {
                if !plain_s(x) || !plain_s(y) || b == 0.0 {
                    return false;
                }
                let r = a / b;
                if !safe_s(r.to_bits()) && a != 0.0 {
                    return false;
                }
                (
                    u64::from(r.to_bits()),
                    f64::from(r) * f64::from(b) != f64::from(a),
                )
            }
            Quick::SqrtS => {
                if !plain_s(x) || a < 0.0 {
                    return false;
                }
                let r = a.sqrt();
                (
                    u64::from(r.to_bits()),
                    f64::from(r) * f64::from(r) != f64::from(a),
                )
            }
            Quick::AbsS | Quick::NegS | Quick::CvtDS => {
                if !plain_s(x) {
                    return false;
                }
                let r = match op {
                    Quick::AbsS => u64::from(x & 0x7FFF_FFFF),
                    Quick::NegS => u64::from(x ^ 0x8000_0000),
                    _ => f64::from(a).to_bits(),
                };
                (r, false)
            }
            Quick::TruncWS => {
                // The conversion refuses what does not fit; so does this.
                if !plain_s(x) || a.abs() >= 2_147_483_648.0 {
                    return false;
                }
                let r = a as i32;
                (u64::from(r as u32), f64::from(r) != f64::from(a))
            }
            Quick::CvtSW => {
                let v = x as i32;
                let r = v as f32;
                (u64::from(r.to_bits()), f64::from(r) != f64::from(v))
            }
            Quick::AddD | Quick::SubD => {
                let (x, y) = (self.fpr[fs], self.fpr[ft]);
                if !medium_d(x) || !medium_d(y) {
                    return false;
                }
                let a = f64::from_bits(x);
                let b = f64::from_bits(y);
                let b = if op == Quick::SubD { -b } else { b };
                let r = a + b;
                if !medium_d(r.to_bits()) {
                    return false;
                }
                let v = r - a;
                let error = (a - (r - v)) + (b - v);
                (r.to_bits(), error != 0.0)
            }
            Quick::MulD => {
                let (x, y) = (self.fpr[fs], self.fpr[ft]);
                if !medium_d(x) || !medium_d(y) {
                    return false;
                }
                let r = f64::from_bits(x) * f64::from_bits(y);
                // 53 bits times 53 bits: the result has the upper 53 of the
                // product's 105 or 106.
                let mantissa = |bits: u64| u128::from((bits & ((1 << 52) - 1)) | 1 << 52);
                let p = mantissa(x) * mantissa(y);
                let dropped = 52 + (p >> 105) as u32;
                (r.to_bits(), p & ((1 << dropped) - 1) != 0)
            }
            Quick::CvtSD => {
                let a = f64::from_bits(self.fpr[fs]);
                let r = a as f32;
                if !safe_s(r.to_bits()) && a != 0.0 {
                    return false;
                }
                (u64::from(r.to_bits()), f64::from(r) != a)
            }
            Quick::CompareS => return false,
        };
        self.fpr[fd] = result;
        self.fcr31 = (fcr31 & !(0x3F << CAUSE_SHIFT))
            | (u32::from(inexact) * ((X_I << CAUSE_SHIFT) | (X_I << FLAG_SHIFT)));
        true
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Round {
    Nearest,
    Zero,
    Up,
    Down,
}

/// Minimal float abstraction so the same code handles single and double.
pub(crate) trait Fp: Copy + PartialOrd + core::ops::Neg<Output = Self> {
    type Bits: Copy;
    const MAX: Self;
    const MIN_POSITIVE: Self;
    const ZERO: Self;
    const INFINITY: Self;
    const CANONICAL_NAN: u64;
    const QUIET_BIT: u64;
    fn to_bits64(self) -> u64;
    fn from_bits64(b: u64) -> Self;
    fn add(self, o: Self) -> Self;
    fn sub(self, o: Self) -> Self;
    fn mul(self, o: Self) -> Self;
    fn div(self, o: Self) -> Self;
    fn fma(self, a: Self, b: Self) -> Self;
    fn sqrt(self) -> Self;
    fn is_nan(self) -> bool;
    fn is_infinite(self) -> bool;
    fn is_subnormal(self) -> bool;
    fn is_zero(self) -> bool;
    fn is_sign_negative(self) -> bool;
    fn abs(self) -> Self;
    fn next_up(self) -> Self;
    fn next_down(self) -> Self;
    fn to_f64(self) -> f64;
}

macro_rules! impl_fp {
    ($t:ty, $bits:ty, $nan:expr, $quiet:expr) => {
        impl Fp for $t {
            type Bits = $bits;
            const MAX: Self = <$t>::MAX;
            const MIN_POSITIVE: Self = <$t>::MIN_POSITIVE;
            const ZERO: Self = 0.0;
            const INFINITY: Self = <$t>::INFINITY;
            const CANONICAL_NAN: u64 = $nan;
            const QUIET_BIT: u64 = $quiet;
            #[inline]
            fn to_bits64(self) -> u64 {
                self.to_bits() as u64
            }
            #[inline]
            fn from_bits64(b: u64) -> Self {
                <$t>::from_bits(b as $bits)
            }
            #[inline]
            fn add(self, o: Self) -> Self {
                self + o
            }
            #[inline]
            fn sub(self, o: Self) -> Self {
                self - o
            }
            #[inline]
            fn mul(self, o: Self) -> Self {
                self * o
            }
            #[inline]
            fn div(self, o: Self) -> Self {
                self / o
            }
            #[inline]
            fn fma(self, a: Self, b: Self) -> Self {
                self.mul_add(a, b)
            }
            #[inline]
            fn sqrt(self) -> Self {
                <$t>::sqrt(self)
            }
            #[inline]
            fn is_nan(self) -> bool {
                <$t>::is_nan(self)
            }
            #[inline]
            fn is_infinite(self) -> bool {
                <$t>::is_infinite(self)
            }
            #[inline]
            fn is_subnormal(self) -> bool {
                <$t>::is_subnormal(self)
            }
            #[inline]
            fn is_zero(self) -> bool {
                self == 0.0
            }
            #[inline]
            fn is_sign_negative(self) -> bool {
                <$t>::is_sign_negative(self)
            }
            #[inline]
            fn abs(self) -> Self {
                <$t>::abs(self)
            }
            fn next_up(self) -> Self {
                let b = self.to_bits();
                if self.is_nan() || self == <$t>::INFINITY {
                    self
                } else if self == 0.0 {
                    <$t>::from_bits(1)
                } else if self > 0.0 {
                    <$t>::from_bits(b + 1)
                } else {
                    <$t>::from_bits(b - 1)
                }
            }
            fn next_down(self) -> Self {
                -(-self).next_up()
            }
            #[inline]
            fn to_f64(self) -> f64 {
                self as f64
            }
        }
    };
}

impl_fp!(f32, u32, 0x7FBF_FFFF, 1 << 22);
impl_fp!(f64, u64, 0x7FF7_FFFF_FFFF_FFFF, 1 << 51);

/// MIPS legacy NaN encoding: the most significant fraction bit set means
/// *signalling*.
#[inline]
fn is_snan<T: Fp>(f: T) -> bool {
    f.is_nan() && f.to_bits64() & T::QUIET_BIT != 0
}

/// Apply a directed rounding correction. `s` is the round-to-nearest result
/// and `err_sign` the sign of (exact - s): +1, -1 or 0.
fn directed<T: Fp>(s: T, err_sign: i32, mode: Round) -> T {
    if err_sign == 0 {
        return s;
    }
    match mode {
        Round::Nearest => s,
        Round::Up => {
            if err_sign > 0 {
                s.next_up()
            } else {
                s
            }
        }
        Round::Down => {
            if err_sign < 0 {
                s.next_down()
            } else {
                s
            }
        }
        Round::Zero => {
            if s.is_sign_negative() {
                if err_sign > 0 {
                    s.next_up()
                } else {
                    s
                }
            } else if err_sign < 0 {
                s.next_down()
            } else {
                s
            }
        }
    }
}

/// Result of an overflow in the given rounding mode, for a value of sign `neg`.
fn overflow_result<T: Fp>(neg: bool, mode: Round) -> T {
    let mag = match (mode, neg) {
        (Round::Nearest, _) => T::INFINITY,
        (Round::Zero, _) => T::MAX,
        (Round::Up, false) => T::INFINITY,
        (Round::Up, true) => T::MAX,
        (Round::Down, false) => T::MAX,
        (Round::Down, true) => T::INFINITY,
    };
    if neg {
        -mag
    } else {
        mag
    }
}

#[inline]
fn sign_of<T: Fp>(x: T) -> i32 {
    if x.is_zero() || x.is_nan() {
        0
    } else if x.is_sign_negative() {
        -1
    } else {
        1
    }
}

/// Finish a finite (non-NaN) round-to-nearest result `s` whose exact value
/// differs from it by a quantity of sign `err_sign`: apply the rounding
/// mode and compute overflow / underflow / inexact flags.
fn finish<T: Fp>(s: T, err_sign: i32, mode: Round) -> (T, u32) {
    if s.is_infinite() {
        // Overflow in round-to-nearest; other modes may saturate.
        return (overflow_result(s.is_sign_negative(), mode), X_O | X_I);
    }
    let r = directed(s, err_sign, mode);
    let mut flags = 0;
    if err_sign != 0 {
        flags |= X_I;
        if r.is_infinite() {
            flags |= X_O;
        } else if r.abs() < T::MIN_POSITIVE {
            flags |= X_U;
        }
    }
    (r, flags)
}

pub(crate) fn fadd<T: Fp>(a: T, b: T, mode: Round) -> (T, u32) {
    let s = a.add(b);
    if s.is_nan() {
        return (s, X_V);
    }
    if s.is_infinite() && (a.is_infinite() || b.is_infinite()) {
        return (s, 0);
    }
    if s.is_infinite() {
        return finish(s, 1, mode);
    }
    // TwoSum: exact error of the rounded sum.
    let bb = s.sub(a);
    let err = a.sub(s.sub(bb)).add(b.sub(bb));
    if s.is_zero() && err.is_zero() {
        // Exact zero: -0 in round-down unless both operands are +0.
        let both_pos_zero =
            a.is_zero() && b.is_zero() && !a.is_sign_negative() && !b.is_sign_negative();
        let both_neg_zero =
            a.is_zero() && b.is_zero() && a.is_sign_negative() && b.is_sign_negative();
        if both_neg_zero || (mode == Round::Down && !both_pos_zero) {
            return (-T::ZERO, 0);
        }
        return (T::ZERO, 0);
    }
    finish(s, sign_of(err), mode)
}

pub(crate) fn fsub<T: Fp>(a: T, b: T, mode: Round) -> (T, u32) {
    fadd(a, -b, mode)
}

pub(crate) fn fmul<T: Fp>(a: T, b: T, mode: Round) -> (T, u32) {
    let p = a.mul(b);
    if p.is_nan() {
        return (p, X_V);
    }
    if a.is_infinite() || b.is_infinite() || a.is_zero() || b.is_zero() {
        return (p, 0);
    }
    if p.is_infinite() {
        return finish(p, 1, mode);
    }
    let err = a.fma(b, -p);
    if p.is_zero() {
        // Total underflow: the exact product is tiny and non-zero.
        let neg = a.is_sign_negative() != b.is_sign_negative();
        let r = directed(p, if neg { -1 } else { 1 }, mode);
        return (r, X_U | X_I);
    }
    finish(p, sign_of(err), mode)
}

pub(crate) fn fdiv<T: Fp>(a: T, b: T, mode: Round) -> (T, u32) {
    let q = a.div(b);
    if q.is_nan() {
        return (q, X_V);
    }
    if b.is_zero() {
        // Finite non-zero / 0
        return (q, if a.is_infinite() { 0 } else { X_Z });
    }
    if a.is_infinite() || b.is_infinite() || a.is_zero() {
        return (q, 0);
    }
    if q.is_infinite() {
        return finish(q, 1, mode);
    }
    // Residual a - q*b is exact; exact quotient = q + r/b.
    let r = (-q).fma(b, a);
    if q.is_zero() {
        let neg = a.is_sign_negative() != b.is_sign_negative();
        let rr = directed(q, if neg { -1 } else { 1 }, mode);
        return (rr, X_U | X_I);
    }
    let sign = sign_of(r) * sign_of(b);
    finish(q, sign, mode)
}

pub(crate) fn fsqrt<T: Fp>(a: T, mode: Round) -> (T, u32) {
    if a.is_zero() {
        return (a, 0);
    }
    if a.is_sign_negative() || a.is_nan() {
        return (T::from_bits64(T::CANONICAL_NAN), X_V);
    }
    if a.is_infinite() {
        return (a, 0);
    }
    let s = a.sqrt();
    let r = (-s).fma(s, a); // a - s*s, exact
    finish(s, sign_of(r), mode)
}

// ----------------------------------------------------------------------
// Exactly rounded single precision (via f64) and tiny double results
// ----------------------------------------------------------------------

/// Round `x + e` (with `e` an infinitesimal of sign `e_sign`) to f32 with
/// round-to-nearest-even. Returns the result and the sign of
/// (exact - result). `x` may itself be inexact as long as `e_sign` gives the
/// sign of the remaining error.
fn nearest_f32(x: f64, e_sign: i32) -> (f32, i32) {
    let r = x as f32;
    let rf = r as f64;
    if rf == x {
        return (r, e_sign);
    }
    if r.is_infinite() {
        return (r, if x > 0.0 { -1 } else { 1 });
    }
    // Neighbour on the other side of x.
    let other = if x > rf { r.next_up() } else { r.next_down() };
    let of = other as f64;
    if !other.is_infinite() && (x - rf).abs() == (of - x).abs() && e_sign != 0 {
        // x is a midpoint: the true value lies on the e_sign side of it.
        let up = if e_sign > 0 { rf.max(of) } else { rf.min(of) };
        let pick = if up == rf { r } else { other };
        let pf = pick as f64;
        return (pick, if x > pf { 1 } else { -1 });
    }
    (r, if x > rf { 1 } else { -1 })
}

/// Round an exact value represented as `x` (+ infinitesimal of sign `e_sign`)
/// to f32 in `mode`, with flags. Tininess is detected after rounding with
/// an unbounded exponent, like the x86/SSE behaviour the hardware matches.
fn round_to_f32(x: f64, e_sign: i32, mode: Round) -> (f32, u32) {
    if x == 0.0 && e_sign == 0 {
        return (x as f32, 0);
    }
    let (r, sign) = nearest_f32(x, e_sign);
    if sign == 0 {
        return (r, 0);
    }
    // Unbounded-exponent rounding: scale into the normal range.
    let (big, bsign) = nearest_f32(x * 2f64.powi(100), e_sign);
    let big = directed(big, bsign, mode);
    let tiny = (big.abs() as f64) < f32::MIN_POSITIVE as f64 * 2f64.powi(100);
    finish_tiny(r, sign, mode, tiny)
}

/// Like `finish` but with an explicit tininess decision.
fn finish_tiny<T: Fp>(s: T, err_sign: i32, mode: Round, tiny: bool) -> (T, u32) {
    if s.is_infinite() {
        return (overflow_result(s.is_sign_negative(), mode), X_O | X_I);
    }
    let r = directed(s, err_sign, mode);
    let mut flags = 0;
    if err_sign != 0 {
        flags |= X_I;
        if r.is_infinite() {
            flags |= X_O;
        } else if tiny {
            flags |= X_U;
        }
    }
    (r, flags)
}

pub(crate) fn fadd32(a: f32, b: f32, mode: Round) -> (f32, u32) {
    let (a, b) = (a as f64, b as f64);
    let s = a + b;
    if s.is_nan() {
        return (s as f32, X_V);
    }
    if s.is_infinite() {
        return (s as f32, 0);
    }
    let bb = s - a;
    let err = (a - (s - bb)) + (b - bb);
    if s == 0.0 && err == 0.0 {
        let (r, _) = fadd(a as f32, b as f32, mode);
        return (r, 0);
    }
    round_to_f32(s, sign_of(err), mode)
}

pub(crate) fn fsub32(a: f32, b: f32, mode: Round) -> (f32, u32) {
    fadd32(a, -b, mode)
}

pub(crate) fn fmul32(a: f32, b: f32, mode: Round) -> (f32, u32) {
    let p = a as f64 * b as f64; // exact
    if p.is_nan() {
        return (p as f32, X_V);
    }
    if a.is_infinite() || b.is_infinite() || p == 0.0 {
        return (p as f32, 0);
    }
    round_to_f32(p, 0, mode)
}

pub(crate) fn fdiv32(a: f32, b: f32, mode: Round) -> (f32, u32) {
    let (a, b) = (a as f64, b as f64);
    let q = a / b;
    if q.is_nan() {
        return (q as f32, X_V);
    }
    if b == 0.0 {
        return (q as f32, if a.is_infinite() { 0 } else { X_Z });
    }
    if a.is_infinite() || b.is_infinite() || a == 0.0 {
        return (q as f32, 0);
    }
    let r = (-q).mul_add(b, a);
    round_to_f32(q, sign_of(r) * sign_of(b), mode)
}

pub(crate) fn fsqrt32(a: f32, mode: Round) -> (f32, u32) {
    if a == 0.0 {
        return (a, 0);
    }
    if a.is_sign_negative() || a.is_nan() {
        return (f32::from_bits(0x7FBF_FFFF), X_V);
    }
    if a.is_infinite() {
        return (a, 0);
    }
    let a = a as f64;
    let s = a.sqrt();
    let r = (-s).mul_add(s, a);
    round_to_f32(s, sign_of(r), mode)
}

/// Round a double result whose magnitude is below 2^-1000. `scaled` is the
/// round-to-nearest result computed with inputs scaled by 2^1000 (so it is
/// in the normal range) and `e_sign` the sign of its exact residual.
fn round_tiny_f64(scaled: f64, e_sign: i32, mode: Round) -> (f64, u32) {
    const K: i32 = 1000;
    // Unbounded rounding decides tininess and normal-range results.
    let unbounded = directed(scaled, e_sign, mode);
    let tiny = unbounded.abs() < f64::MIN_POSITIVE * 2f64.powi(K);
    if !tiny {
        let r = unbounded * 2f64.powi(-K); // exact: still normal
        return (r, if e_sign != 0 { X_I } else { 0 });
    }
    // Subnormal grid: multiples of 2^-1074 -> 2^(K-1074) in scaled space.
    let neg = scaled < 0.0;
    let m = scaled.abs() * 2f64.powi(1074 - K); // exact, < 2^52
    let er = if neg { -e_sign } else { e_sign };
    let fl = m.floor();
    let frac = m - fl;
    let toward_inf_mag = match mode {
        Round::Nearest => None,
        Round::Zero => Some(false),
        Round::Up => Some(!neg),
        Round::Down => Some(neg),
    };
    let exact = frac == 0.0 && er == 0;
    let n = if exact {
        fl
    } else {
        match toward_inf_mag {
            None => {
                if frac > 0.5 || (frac == 0.5 && er > 0) {
                    fl + 1.0
                } else if frac < 0.5 || er < 0 || fl % 2.0 == 0.0 {
                    fl
                } else {
                    fl + 1.0
                }
            }
            Some(true) => {
                if frac > 0.0 || er > 0 {
                    fl + 1.0
                } else {
                    fl
                }
            }
            Some(false) => {
                if frac == 0.0 && er < 0 {
                    fl - 1.0
                } else {
                    fl
                }
            }
        }
    };
    let bits = n as u64 | if neg { 1 << 63 } else { 0 };
    let r = f64::from_bits(bits);
    (r, if exact { 0 } else { X_I | X_U })
}

/// Split a normal f64 into a mantissa in [1, 2) and an exponent.
fn frexp(x: f64) -> (f64, i32) {
    let bits = x.to_bits();
    let e = ((bits >> 52) & 0x7FF) as i32 - 1023;
    let m = f64::from_bits((bits & !(0x7FF << 52)) | (1023 << 52));
    (m, e)
}

/// `x * 2^n`, exact while every intermediate stays normal.
fn ldexp(mut x: f64, mut n: i32) -> f64 {
    while n > 1000 {
        x *= 2f64.powi(1000);
        n -= 1000;
    }
    while n < -1000 {
        x *= 2f64.powi(-1000);
        n += 1000;
    }
    x * 2f64.powi(n)
}

/// Finish a finite, non-zero double result. `p` is the hardware's
/// round-to-nearest result, `v0 * 2^e` the same value computed from
/// normalised operands and `sign` the sign of its exact residual.
fn finish_f64(p: f64, v0: f64, e: i32, sign: i32, mode: Round) -> (f64, u32) {
    if p.is_infinite() {
        return finish(p, 1, mode);
    }
    if p == 0.0 {
        // Total underflow: the exact value is below half the smallest subnormal.
        let r = directed(p, if v0 < 0.0 { -1 } else { 1 }, mode);
        return (r, X_U | X_I);
    }
    if p.abs() >= 2f64.powi(-1000) {
        return finish(p, sign, mode);
    }
    round_tiny_f64(ldexp(v0, e + 1000), sign, mode)
}

pub(crate) fn fmul64(a: f64, b: f64, mode: Round) -> (f64, u32) {
    let p = a * b;
    if p.is_nan() || a.is_infinite() || b.is_infinite() || a == 0.0 || b == 0.0 {
        return fmul(a, b, mode);
    }
    let (ma, ea) = frexp(a.abs());
    let (mb, eb) = frexp(b.abs());
    let p0 = ma * mb;
    let e0 = ma.mul_add(mb, -p0);
    let neg = a.is_sign_negative() != b.is_sign_negative();
    let (v0, sign) = if neg {
        (-p0, -sign_of(e0))
    } else {
        (p0, sign_of(e0))
    };
    finish_f64(p, v0, ea + eb, sign, mode)
}

pub(crate) fn fdiv64(a: f64, b: f64, mode: Round) -> (f64, u32) {
    let q = a / b;
    if q.is_nan() || !a.is_finite() || !b.is_finite() || a == 0.0 || b == 0.0 {
        return fdiv(a, b, mode);
    }
    let (ma, ea) = frexp(a.abs());
    let (mb, eb) = frexp(b.abs());
    let q0 = ma / mb;
    let r = (-q0).mul_add(mb, ma);
    let neg = a.is_sign_negative() != b.is_sign_negative();
    let (v0, sign) = if neg {
        (-q0, -sign_of(r))
    } else {
        (q0, sign_of(r))
    };
    finish_f64(q, v0, ea - eb, sign, mode)
}

pub(crate) fn fsqrt64(a: f64, mode: Round) -> (f64, u32) {
    if a == 0.0 || a.is_nan() || a.is_sign_negative() || a.is_infinite() {
        return fsqrt(a, mode);
    }
    let (m, e) = frexp(a);
    // Make the exponent even so the root scales exactly.
    let m = if e & 1 != 0 { m * 2.0 } else { m };
    let s0 = m.sqrt();
    let r = (-s0).mul_add(s0, m);
    let s = a.sqrt();
    finish(s, sign_of(r), mode)
}

/// Round `x` to an integral value with the given mode.
fn round_integral(x: f64, mode: Round) -> f64 {
    match mode {
        Round::Nearest => x.round_ties_even(),
        Round::Zero => x.trunc(),
        Round::Up => x.ceil(),
        Round::Down => x.floor(),
    }
}

/// Convert an f64 (exactly representing the f32/f64 source) to f32 with
/// the rounding mode.
pub(crate) fn f64_to_f32(x: f64, mode: Round) -> (f32, u32) {
    if !x.is_finite() {
        // Infinities convert exactly; NaN handling is up to the caller.
        return (x as f32, 0);
    }
    round_to_f32(x, 0, mode)
}

/// Convert an integer to f32/f64 with the rounding mode.
pub(crate) fn int_to_f32(v: i64, mode: Round) -> (f32, u32) {
    let r = v as f32;
    let back = r as f64 as i128;
    let diff = v as i128 - back;
    finish(r, diff.signum() as i32, mode)
}

pub(crate) fn int_to_f64(v: i64, mode: Round) -> (f64, u32) {
    let r = v as f64;
    let back = r as i128;
    let diff = v as i128 - back;
    finish(r, diff.signum() as i32, mode)
}

impl<B: Vr4300Bus> Vr4300<B> {
    // ------------------------------------------------------------------
    // Register access in the VR4300's FR=0 / FR=1 layouts
    // ------------------------------------------------------------------

    #[inline(always)]
    fn fr(&self) -> bool {
        self.cop0.status & (1 << 26) != 0
    }

    /// 32-bit transfer register (MTC1/MFC1/LWC1/SWC1, "ft"-style access):
    /// with FR=0 odd registers are the upper half of the even pair.
    fn fpr_t_u32(&self, i: usize) -> u32 {
        if self.fr() {
            self.fpu.fpr[i] as u32
        } else if i & 1 != 0 {
            (self.fpu.fpr[i & !1] >> 32) as u32
        } else {
            self.fpu.fpr[i] as u32
        }
    }

    fn set_fpr_t_u32(&mut self, i: usize, v: u32) {
        if self.fr() {
            self.fpu.fpr[i] = (self.fpu.fpr[i] & !0xFFFF_FFFF) | v as u64;
        } else if i & 1 != 0 {
            let e = i & !1;
            self.fpu.fpr[e] = (self.fpu.fpr[e] & 0xFFFF_FFFF) | ((v as u64) << 32);
        } else {
            self.fpu.fpr[i] = (self.fpu.fpr[i] & !0xFFFF_FFFF) | v as u64;
        }
    }

    /// 64-bit transfer register (DMTC1/DMFC1/LDC1/SDC1).
    fn fpr_t_u64(&self, i: usize) -> u64 {
        if self.fr() {
            self.fpu.fpr[i]
        } else {
            self.fpu.fpr[i & !1]
        }
    }

    fn set_fpr_t_u64(&mut self, i: usize, v: u64) {
        if self.fr() {
            self.fpu.fpr[i] = v;
        } else {
            self.fpu.fpr[i & !1] = v;
        }
    }

    /// Source operand "fs" (32-bit value): even register with FR=0.
    fn fs32(&self, i: usize) -> u32 {
        if self.fr() {
            self.fpu.fpr[i] as u32
        } else {
            self.fpu.fpr[i & !1] as u32
        }
    }

    /// Source operand "fs" (64-bit value): even register with FR=0.
    fn fs64(&self, i: usize) -> u64 {
        self.fpr_t_u64(i)
    }

    /// Source operand "ft" for arithmetic: the register as numbered.
    fn ft32(&self, i: usize) -> u32 {
        self.fpu.fpr[i] as u32
    }

    fn ft64(&self, i: usize) -> u64 {
        self.fpu.fpr[i]
    }

    /// Destination "fd": 32-bit results zero the upper half.
    fn set_fd32(&mut self, i: usize, v: u32) {
        self.fpu.fpr[i] = v as u64;
    }

    fn set_fd64(&mut self, i: usize, v: u64) {
        self.fpu.fpr[i] = v;
    }

    // ------------------------------------------------------------------
    // Exception plumbing
    // ------------------------------------------------------------------

    /// COP1 usable check that also clears the cause bits (start of an FPU op).
    fn fpu_start(&mut self) -> bool {
        if self.cop0.status & (1 << 29) == 0 {
            self.raise_cop_unusable(1);
            return false;
        }
        self.fpu.fcr31 &= !(0x3F << CAUSE_SHIFT);
        true
    }

    fn cu1(&mut self) -> bool {
        if self.cop0.status & (1 << 29) == 0 {
            self.raise_cop_unusable(1);
            return false;
        }
        true
    }

    /// Set cause bits for `x`; set flags for those not enabled. Returns true
    /// (and raises FPE) if any is enabled.
    fn fpe(&mut self, x: u32) -> bool {
        if x == 0 {
            return false;
        }
        let enables = (self.fpu.fcr31 >> ENABLE_SHIFT) & 0x1F;
        self.fpu.fcr31 |= x << CAUSE_SHIFT;
        let trapped = x & enables;
        self.fpu.fcr31 |= (x & !enables) << FLAG_SHIFT;
        if trapped != 0 {
            self.raise(exc::FPE);
            true
        } else {
            false
        }
    }

    /// Unimplemented operation: always traps.
    fn fpe_unimplemented(&mut self) {
        self.fpu.fcr31 |= CAUSE_E;
        self.raise(exc::FPE);
    }

    fn flush_allowed(&self) -> bool {
        let enables = (self.fpu.fcr31 >> ENABLE_SHIFT) & 0x1F;
        self.fpu.fcr31 & FCR31_FS != 0 && enables & (X_U | X_I) == 0
    }

    /// Single-operand input check (denormal / NaN). Returns false if trapped.
    fn check_input<T: Fp>(&mut self, f: T) -> bool {
        if f.is_subnormal() {
            self.fpe_unimplemented();
            return false;
        }
        if f.is_nan() {
            if is_snan(f) {
                return !self.fpe(X_V);
            }
            self.fpe_unimplemented();
            return false;
        }
        true
    }

    fn check_inputs<T: Fp>(&mut self, a: T, b: T) -> bool {
        if (a.is_nan() && !is_snan(a)) || (b.is_nan() && !is_snan(b)) {
            self.fpe_unimplemented();
            return false;
        }
        if a.is_subnormal() || b.is_subnormal() {
            self.fpe_unimplemented();
            return false;
        }
        if is_snan(a) || is_snan(b) {
            return !self.fpe(X_V);
        }
        true
    }

    /// Apply arithmetic flags; underflow becomes an unimplemented-operation
    /// trap unless flushing is enabled. Returns false if trapped.
    fn apply_flags(&mut self, flags: u32) -> bool {
        if flags & X_U != 0 && !self.flush_allowed() {
            self.fpe_unimplemented();
            return false;
        }
        !self.fpe(flags)
    }

    /// Output check: denormal results trap or flush, NaNs become canonical.
    fn check_output<T: Fp>(&mut self, f: T) -> Option<T> {
        if f.is_subnormal() {
            if !self.flush_allowed() {
                self.fpe_unimplemented();
                return None;
            }
            self.fpe(X_U | X_I);
            let neg = f.is_sign_negative();
            let r = match self.fpu.rounding() {
                Round::Nearest | Round::Zero => {
                    if neg {
                        -T::ZERO
                    } else {
                        T::ZERO
                    }
                }
                Round::Up => {
                    if neg {
                        -T::ZERO
                    } else {
                        T::MIN_POSITIVE
                    }
                }
                Round::Down => {
                    if neg {
                        -T::MIN_POSITIVE
                    } else {
                        T::ZERO
                    }
                }
            };
            return Some(r);
        }
        if f.is_nan() {
            return Some(T::from_bits64(T::CANONICAL_NAN));
        }
        Some(f)
    }

    /// Input check for float -> integer conversions.
    fn check_conv_input(
        &mut self,
        x: f64,
        is_nan_inf_den: bool,
        limit: f64,
        inclusive_neg: bool,
    ) -> bool {
        if is_nan_inf_den {
            self.fpe_unimplemented();
            return false;
        }
        let out = if inclusive_neg {
            x >= limit || x < -limit
        } else {
            x >= limit || x <= -limit
        };
        if out {
            self.fpe_unimplemented();
            return false;
        }
        true
    }

    // ------------------------------------------------------------------
    // Instruction execution
    // ------------------------------------------------------------------

    pub(crate) fn op_lwc1(&mut self, ft: usize, vaddr: u64) {
        if !self.cu1() {
            return;
        }
        if let Some(v) = self.load_u32(vaddr) {
            self.set_fpr_t_u32(ft, v);
        }
    }

    pub(crate) fn op_ldc1(&mut self, ft: usize, vaddr: u64) {
        if !self.cu1() {
            return;
        }
        if let Some(v) = self.load_u64(vaddr) {
            self.set_fpr_t_u64(ft, v);
        }
    }

    pub(crate) fn op_swc1(&mut self, ft: usize, vaddr: u64) {
        if !self.cu1() {
            return;
        }
        let v = self.fpr_t_u32(ft);
        self.store_u32(vaddr, v);
    }

    pub(crate) fn op_sdc1(&mut self, ft: usize, vaddr: u64) {
        if !self.cu1() {
            return;
        }
        let v = self.fpr_t_u64(ft);
        self.store_u64(vaddr, v);
    }

    /// COP1 opcode (0x11).
    pub(crate) fn exec_cop1(&mut self, instr: u32) {
        let fmt = (instr >> 21) & 0x1F;
        let rt = ((instr >> 16) & 0x1F) as usize;
        let fs = ((instr >> 11) & 0x1F) as usize;
        let fd = ((instr >> 6) & 0x1F) as usize;
        let ft = rt;
        if fmt >= 0x10 && self.fpu_mode != FpuMode::Off {
            if let Some((op, stall)) = Quick::of(instr) {
                let fs = fs & !usize::from(self.fpu_mode == FpuMode::Half);
                if self.fpu.quick(op, instr, fs, ft, fd) {
                    self.stall(u64::from(stall));
                    return;
                }
            }
        }
        match fmt {
            0x00 => {
                // MFC1
                if self.cu1() {
                    self.gpr[rt] = self.fpr_t_u32(fs) as i32 as u64;
                }
            }
            0x01 => {
                // DMFC1
                if self.cu1() {
                    self.gpr[rt] = self.fs64(fs);
                }
            }
            0x02 => {
                // CFC1
                if self.cu1() {
                    let v = match fs {
                        0 => 0x0000_0A00,
                        31 => self.fpu.fcr31,
                        _ => 0,
                    };
                    self.gpr[rt] = v as i32 as u64;
                }
            }
            0x04 => {
                // MTC1
                if self.cu1() {
                    let v = self.gpr[rt] as u32;
                    self.set_fpr_t_u32(fs, v);
                }
            }
            0x05 => {
                // DMTC1
                if self.cu1() {
                    let v = self.gpr[rt];
                    self.set_fpr_t_u64(fs, v);
                }
            }
            0x06 => {
                // CTC1
                if self.cu1() && fs == 31 {
                    self.fpu.fcr31 = self.gpr[rt] as u32 & FCR31_MASK;
                    let cause = (self.fpu.fcr31 >> CAUSE_SHIFT) & 0x3F;
                    let enables = ((self.fpu.fcr31 >> ENABLE_SHIFT) & 0x1F) | 0x20;
                    if cause & enables != 0 {
                        self.raise(exc::FPE);
                    }
                }
            }
            0x08 => {
                // BC1F/BC1T/BC1FL/BC1TL
                if rt >= 4 {
                    return self.cop1_unimplemented();
                }
                if !self.fpu_start() {
                    return;
                }
                let want = rt & 1 != 0;
                let likely = rt & 2 != 0;
                let c = self.fpu.fcr31 & FCR31_C != 0;
                let offset = ((instr as i16 as i64) << 2) as u64;
                if c == want {
                    let target = self.delay_slot_pc().wrapping_add(offset);
                    self.branch(target);
                } else if likely {
                    self.skip_delay_slot();
                } else {
                    self.no_branch();
                }
            }
            0x10 => self.cop1_single(instr, fd, fs, ft),
            0x11 => self.cop1_double(instr, fd, fs, ft),
            0x14 => self.cop1_word(instr, fd, fs),
            0x15 => self.cop1_long(instr, fd, fs),
            _ => self.cop1_unimplemented(),
        }
    }

    fn cop1_unimplemented(&mut self) {
        if self.fpu_start() {
            self.fpe_unimplemented();
        }
    }

    fn compare<T: Fp>(&mut self, a: T, b: T, cond: u32) {
        let unordered = a.is_nan() || b.is_nan();
        if unordered {
            // Signalling compares (cond bit 3) trap on any NaN, quiet
            // compares only on signalling NaNs.
            let signalling = cond & 8 != 0;
            if a.is_nan() && (signalling || is_snan(a)) && self.fpe(X_V) {
                return;
            }
            if b.is_nan() && (signalling || is_snan(b)) && self.fpe(X_V) {
                return;
            }
        }
        let less = !unordered && a < b;
        let equal = !unordered && a == b;
        let result =
            (cond & 4 != 0 && less) || (cond & 2 != 0 && equal) || (cond & 1 != 0 && unordered);
        if result {
            self.fpu.fcr31 |= FCR31_C;
        } else {
            self.fpu.fcr31 &= !FCR31_C;
        }
    }

    fn cop1_single(&mut self, instr: u32, fd: usize, fs: usize, ft: usize) {
        let funct = instr & 0x3F;
        if funct == 0x06 {
            // MOV.S behaves as a 64-bit move
            if self.cu1() {
                let v = self.fs64(fs);
                self.set_fd64(fd, v);
            }
            return;
        }
        if !self.fpu_start() {
            return;
        }
        let mode = self.fpu.rounding();
        let a = f32::from_bits(self.fs32(fs));
        let b = f32::from_bits(self.ft32(ft));
        match funct {
            0x00..=0x03 => {
                if !self.check_inputs(a, b) {
                    return;
                }
                let (r, fl) = match funct {
                    0x00 => fadd32(a, b, mode),
                    0x01 => fsub32(a, b, mode),
                    0x02 => fmul32(a, b, mode),
                    _ => fdiv32(a, b, mode),
                };
                if !self.apply_flags(fl) {
                    return;
                }
                if let Some(r) = self.check_output(r) {
                    self.set_fd32(fd, r.to_bits());
                }
                self.stall(match funct {
                    0x00 | 0x01 => 2,
                    0x02 => 4,
                    _ => 28,
                });
            }
            0x04 => {
                // SQRT.S
                if !self.check_input(a) {
                    return;
                }
                let (r, fl) = fsqrt32(a, mode);
                if !self.apply_flags(fl) {
                    return;
                }
                if let Some(r) = self.check_output(r) {
                    self.set_fd32(fd, r.to_bits());
                }
                self.stall(28);
            }
            0x05 | 0x07 => {
                // ABS.S / NEG.S
                if !self.check_input(a) {
                    return;
                }
                let r = if funct == 0x05 { a.abs() } else { -a };
                if let Some(r) = self.check_output(r) {
                    self.set_fd32(fd, r.to_bits());
                }
            }
            0x08..=0x0F | 0x24 | 0x25 => self.float_to_int(
                a.to_f64(),
                a.is_nan() || a.is_infinite() || a.is_subnormal(),
                funct,
                fd,
                false,
            ),
            0x21 => {
                // CVT.D.S (exact)
                if !self.check_input(a) {
                    return;
                }
                if let Some(r) = self.check_output(a as f64) {
                    self.set_fd64(fd, r.to_bits());
                }
            }
            0x20 => self.fpe_unimplemented(), // CVT.S.S
            0x30..=0x3F => self.compare(a, b, funct & 0xF),
            _ => self.fpe_unimplemented(),
        }
    }

    fn cop1_double(&mut self, instr: u32, fd: usize, fs: usize, ft: usize) {
        let funct = instr & 0x3F;
        if funct == 0x06 {
            if self.cu1() {
                let v = self.fs64(fs);
                self.set_fd64(fd, v);
            }
            return;
        }
        if !self.fpu_start() {
            return;
        }
        let mode = self.fpu.rounding();
        let a = f64::from_bits(self.fs64(fs));
        let b = f64::from_bits(self.ft64(ft));
        match funct {
            0x00..=0x03 => {
                if !self.check_inputs(a, b) {
                    return;
                }
                let (r, fl) = match funct {
                    0x00 => fadd(a, b, mode),
                    0x01 => fsub(a, b, mode),
                    0x02 => fmul64(a, b, mode),
                    _ => fdiv64(a, b, mode),
                };
                if !self.apply_flags(fl) {
                    return;
                }
                if let Some(r) = self.check_output(r) {
                    self.set_fd64(fd, r.to_bits());
                }
                self.stall(match funct {
                    0x00 | 0x01 => 2,
                    0x02 => 7,
                    _ => 57,
                });
            }
            0x04 => {
                if !self.check_input(a) {
                    return;
                }
                let (r, fl) = fsqrt64(a, mode);
                if !self.apply_flags(fl) {
                    return;
                }
                if let Some(r) = self.check_output(r) {
                    self.set_fd64(fd, r.to_bits());
                }
                self.stall(57);
            }
            0x05 | 0x07 => {
                if !self.check_input(a) {
                    return;
                }
                let r = if funct == 0x05 { a.abs() } else { -a };
                if let Some(r) = self.check_output(r) {
                    self.set_fd64(fd, r.to_bits());
                }
            }
            0x08..=0x0F | 0x24 | 0x25 => self.float_to_int(
                a,
                a.is_nan() || a.is_infinite() || a.is_subnormal(),
                funct,
                fd,
                true,
            ),
            0x20 => {
                // CVT.S.D
                if !self.check_input(a) {
                    return;
                }
                let (r, fl) = f64_to_f32(a, mode);
                if !self.apply_flags(fl) {
                    return;
                }
                if let Some(r) = self.check_output(r) {
                    self.set_fd32(fd, r.to_bits());
                }
                self.stall(1);
            }
            0x21 => self.fpe_unimplemented(), // CVT.D.D
            0x30..=0x3F => self.compare(a, b, funct & 0xF),
            _ => self.fpe_unimplemented(),
        }
    }

    /// ROUND/TRUNC/CEIL/FLOOR/CVT to W or L.
    fn float_to_int(&mut self, x: f64, bad: bool, funct: u32, fd: usize, _double: bool) {
        let to_long = matches!(funct, 0x08..=0x0B | 0x25);
        let mode = match funct {
            0x08 | 0x0C => Round::Nearest,
            0x09 | 0x0D => Round::Zero,
            0x0A | 0x0E => Round::Up,
            0x0B | 0x0F => Round::Down,
            _ => self.fpu.rounding(),
        };
        if to_long {
            if !self.check_conv_input(x, bad, 9_007_199_254_740_992.0, false) {
                return;
            }
        } else if !self.check_conv_input(x, bad, 2_147_483_648.0, true) {
            return;
        }
        let r = round_integral(x, mode);
        if !to_long && !(-2_147_483_648.0..2_147_483_648.0).contains(&r) {
            // Host conversion would be invalid: the VR4300 reports E.
            self.fpe_unimplemented();
            return;
        }
        if r != x && self.fpe(X_I) {
            return;
        }
        if to_long {
            self.set_fd64(fd, r as i64 as u64);
        } else {
            self.set_fd32(fd, r as i32 as u32);
        }
        self.stall(4);
    }

    fn cop1_word(&mut self, instr: u32, fd: usize, fs: usize) {
        let funct = instr & 0x3F;
        if !self.fpu_start() {
            return;
        }
        let mode = self.fpu.rounding();
        let v = self.fs32(fs) as i32 as i64;
        match funct {
            0x20 => {
                let (r, fl) = int_to_f32(v, mode);
                if !self.apply_flags(fl) {
                    return;
                }
                if let Some(r) = self.check_output(r) {
                    self.set_fd32(fd, r.to_bits());
                }
                self.stall(4);
            }
            0x21 => {
                let (r, fl) = int_to_f64(v, mode);
                if !self.apply_flags(fl) {
                    return;
                }
                if let Some(r) = self.check_output(r) {
                    self.set_fd64(fd, r.to_bits());
                }
                self.stall(4);
            }
            _ => self.fpe_unimplemented(),
        }
    }

    fn cop1_long(&mut self, instr: u32, fd: usize, fs: usize) {
        let funct = instr & 0x3F;
        if !self.fpu_start() {
            return;
        }
        let mode = self.fpu.rounding();
        let v = self.fs64(fs) as i64;
        match funct {
            0x20 | 0x21 => {
                if !(-0x0080_0000_0000_0000..0x0080_0000_0000_0000).contains(&v) {
                    self.fpe_unimplemented();
                    return;
                }
                if funct == 0x20 {
                    let (r, fl) = int_to_f32(v, mode);
                    if !self.apply_flags(fl) {
                        return;
                    }
                    if let Some(r) = self.check_output(r) {
                        self.set_fd32(fd, r.to_bits());
                    }
                } else {
                    let (r, fl) = int_to_f64(v, mode);
                    if !self.apply_flags(fl) {
                        return;
                    }
                    if let Some(r) = self.check_output(r) {
                        self.set_fd64(fd, r.to_bits());
                    }
                }
                self.stall(4);
            }
            _ => self.fpe_unimplemented(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_rounding_modes() {
        let a = 1.0f32;
        let b = f32::from_bits(1); // tiny, inexact
        assert_eq!(fadd(a, b, Round::Nearest), (1.0, X_I));
        assert_eq!(fadd(a, b, Round::Up).0, 1.0f32.next_up());
        assert_eq!(fadd(a, b, Round::Down).0, 1.0);
        assert_eq!(fadd(-a, -b, Round::Down).0, -(1.0f32.next_up()));
        assert_eq!(fadd(-a, -b, Round::Zero).0, -1.0);
    }

    #[test]
    fn exact_zero_sign() {
        assert!(fadd(1.0f64, -1.0, Round::Down).0.is_sign_negative());
        assert!(!fadd(1.0f64, -1.0, Round::Nearest).0.is_sign_negative());
        assert!(fadd(-0.0f64, -0.0, Round::Nearest).0.is_sign_negative());
    }

    #[test]
    fn overflow_saturates_in_directed_modes() {
        let (r, f) = fmul(f32::MAX, 2.0, Round::Zero);
        assert_eq!(r, f32::MAX);
        assert_eq!(f, X_O | X_I);
        assert!(fmul(f32::MAX, 2.0, Round::Nearest).0.is_infinite());
    }

    #[test]
    fn div_flags() {
        assert_eq!(fdiv(1.0f64, 0.0, Round::Nearest).1, X_Z);
        assert_eq!(fdiv(0.0f64, 0.0, Round::Nearest).1, X_V);
        let (r, f) = fdiv(1.0f64, 3.0, Round::Up);
        assert_eq!(f, X_I);
        assert!(r > 1.0 / 3.0);
        assert_eq!(fdiv(1.0f64, 4.0, Round::Up), (0.25, 0));
    }

    #[test]
    fn sqrt_exact_and_inexact() {
        assert_eq!(fsqrt(4.0f32, Round::Nearest), (2.0, 0));
        let (r, f) = fsqrt(2.0f64, Round::Down);
        assert_eq!(f, X_I);
        assert!(r * r <= 2.0);
        assert_eq!(fsqrt(-1.0f32, Round::Nearest).1, X_V);
    }

    /// Where [`Fpu::quick`] does something, it does what the general code does.
    #[test]
    fn quick_paths_match_the_general_code() {
        let singles = [
            0.0f32,
            1.0,
            1.5,
            0.1,
            3.0,
            1.0e-10,
            1.0e10,
            16_777_217.0,
            2_147_483_648.0,
            f32::MAX,
            f32::MIN_POSITIVE,
            f32::MIN_POSITIVE * 1.5,
            f32::MIN_POSITIVE / 2.0,
            f32::INFINITY,
            f32::NAN,
            1.000_000_1,
            0.999_999_94,
            123_456.79,
            7.0e-38,
            1.9e19,
        ];
        let doubles = [
            0.0f64,
            1.0,
            0.1,
            3.0,
            1.0 + f64::EPSILON,
            1.0e-300,
            1.0e300,
            1.0e-39,
            1.2e-38,
            6.0e38,
            f64::MIN_POSITIVE,
            f64::INFINITY,
            f64::NAN,
            123_456.789,
            16_777_217.0,
            0.5,
        ];
        let mut values: Vec<u64> = Vec::new();
        for v in singles {
            values.extend([v, -v].map(|v| u64::from(v.to_bits())));
        }
        for v in doubles {
            values.extend([v, -v].map(f64::to_bits));
        }
        // Mixed exponents and mantissas.
        let mut s = 0x1234_5678_9ABC_DEF1u64;
        for _ in 0..60 {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            values.push(s & 0x8FFF_FFFF_FFFF_FFFF | 0x3000_0000_0000_0000);
            values.push(s >> 32);
        }
        let mut cpu = super::super::tests::cpu_with(&[]);
        let mut done = [0; 64];
        for fmt in [0x10u32, 0x11, 0x14] {
            for funct in 0..0x40 {
                let w = (0x11 << 26) | (fmt << 21) | (2 << 16) | (4 << 6) | funct;
                let Some((op, stall)) = Quick::of(w) else {
                    continue;
                };
                let one_operand = !matches!(funct, 0..=3 | 0x30..);
                for &a in &values {
                    for &b in &values[..if one_operand { 1 } else { values.len() }] {
                        for fcr31 in [0u32, 0x0100_0800, 0x0080_0000, 1, 0x80] {
                            let mut quick = Fpu::new();
                            quick.fpr[0] = a;
                            quick.fpr[2] = b;
                            quick.fcr31 = fcr31;
                            cpu.fpu = quick.clone();
                            if !quick.quick(op, w, 0, 2, 4) {
                                continue;
                            }
                            done[funct as usize] += 1;
                            let before = cpu.cycles;
                            match fmt {
                                0x10 => cpu.cop1_single(w, 4, 0, 2),
                                0x11 => cpu.cop1_double(w, 4, 0, 2),
                                _ => cpu.cop1_word(w, 4, 0),
                            }
                            let context = format!("{op:?} {a:X} {b:X} {fcr31:X}");
                            assert_eq!(quick.fpr, cpu.fpu.fpr, "{context}");
                            assert_eq!(quick.fcr31, cpu.fpu.fcr31, "{context}");
                            assert_eq!(u64::from(stall), cpu.cycles - before, "{context}");
                        }
                    }
                }
            }
        }
        for funct in [0, 1, 2, 3, 4, 5, 7, 0x0D, 0x20, 0x21, 0x3C] {
            assert!(
                done[funct] > 0,
                "function {funct:X} never took the quick path"
            );
        }
    }

    #[test]
    fn conversions() {
        assert_eq!(int_to_f32(16_777_217, Round::Nearest), (16_777_216.0, X_I));
        assert_eq!(int_to_f32(16_777_217, Round::Up).0, 16_777_218.0);
        assert_eq!(f64_to_f32(0.1, Round::Nearest).1, X_I);
        assert_eq!(f64_to_f32(0.5, Round::Nearest), (0.5, 0));
    }
}
