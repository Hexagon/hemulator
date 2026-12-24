//! The transcendental functions of the x87.
//!
//! They are computed with 128-bit significands and rounded once, so results
//! are as good as the 80-bit format allows (the real chips promise an error
//! below one unit in the last place). Trigonometric arguments are reduced
//! with the same 66-bit value of pi as Intel's processors.
//!
//! References: Intel 64 and IA-32 SDM volume 1, section 8.3 (x87 instruction
//! set) and volume 2 (F2XM1, FPATAN, FPTAN, FSIN, FYL2X, FYL2XP1).

use super::f80::*;
use std::sync::OnceLock;

const TOP: u128 = 1 << 127;

/// `m * 2^(e - 127)`; `m` has its top bit set, or is 0
#[derive(Clone, Copy, Debug)]
struct Wide {
    sign: bool,
    e: i32,
    m: u128,
}

fn mul_high(a: u128, b: u128) -> u128 {
    const LOW: u128 = u64::MAX as u128;
    let (a1, a0) = (a >> 64, a & LOW);
    let (b1, b0) = (b >> 64, b & LOW);
    let mid = a1 * b0;
    let mid2 = a0 * b1;
    let carry = ((mid & LOW) + (mid2 & LOW) + ((a0 * b0) >> 64)) >> 64;
    a1 * b1 + (mid >> 64) + (mid2 >> 64) + carry
}

impl Wide {
    const ZERO: Wide = Wide {
        sign: false,
        e: 0,
        m: 0,
    };
    const ONE: Wide = Wide {
        sign: false,
        e: 0,
        m: TOP,
    };

    /// `m * 2^(e - 127)` with any `m`
    fn new(sign: bool, e: i32, m: u128) -> Wide {
        if m == 0 {
            return Wide::ZERO;
        }
        let shift = m.leading_zeros();
        Wide {
            sign,
            e: e - shift as i32,
            m: m << shift,
        }
    }

    fn int(n: i64) -> Wide {
        Wide::new(n < 0, 127, n.unsigned_abs() as u128)
    }

    /// `n / d`
    fn ratio(n: i64, d: i64) -> Wide {
        Wide::int(n).div(Wide::int(d))
    }

    /// From a finite number
    fn from_f80(a: F80) -> Wide {
        if a.is_zero() {
            return Wide::ZERO;
        }
        let (e, m) = a.parts();
        Wide {
            sign: a.sign(),
            e,
            m: (m as u128) << 64,
        }
    }

    fn round(self, ctx: &mut Ctx) -> F80 {
        // The exact result is irrational: it is never one that needs no
        // rounding
        pack_wide(ctx, self.sign, self.e, self.m | 1)
    }

    fn neg(self) -> Wide {
        Wide {
            sign: !self.sign,
            ..self
        }
    }

    /// `self * 2^n`
    fn shift(self, n: i32) -> Wide {
        Wide {
            e: self.e + n,
            ..self
        }
    }

    fn mul(self, b: Wide) -> Wide {
        Wide::new(self.sign != b.sign, self.e + b.e + 1, mul_high(self.m, b.m))
    }

    fn add(self, b: Wide) -> Wide {
        if self.m == 0 {
            return b;
        }
        if b.m == 0 {
            return self;
        }
        let (big, small) = if (self.e, self.m) >= (b.e, b.m) {
            (self, b)
        } else {
            (b, self)
        };
        let x = big.m >> 1;
        let y = small
            .m
            .checked_shr((big.e - small.e) as u32 + 1)
            .unwrap_or(0);
        let v = if big.sign == small.sign { x + y } else { x - y };
        Wide::new(big.sign, big.e + 1, v)
    }

    fn sub(self, b: Wide) -> Wide {
        self.add(b.neg())
    }

    fn div(self, d: Wide) -> Wide {
        // Newton's method for the reciprocal of a significand in [1, 2),
        // from an estimate of 64 bits
        let estimate = u128::MAX / ((d.m >> 64) + 1);
        let divisor = Wide {
            sign: false,
            e: 0,
            m: d.m,
        };
        let mut r = Wide::new(false, 62, estimate);
        for _ in 0..2 {
            let error = Wide::ONE.sub(divisor.mul(r));
            r = r.add(r.mul(error));
        }
        let q = self.mul(r);
        Wide {
            sign: self.sign != d.sign,
            e: q.e - d.e,
            m: q.m,
        }
    }
}

/// `sum(coefficients[k] * x^k)`
fn polynomial(x: Wide, coefficients: &[Wide]) -> Wide {
    let mut last = coefficients.iter().rev();
    let first = *last.next().expect("not empty");
    last.fold(first, |sum, &c| sum.mul(x).add(c))
}

struct Tables {
    /// Series in the square of the argument, after taking out the argument
    /// itself where the function is odd
    sin: Vec<Wide>,
    cos: Vec<Wide>,
    atan: Vec<Wide>,
    atanh: Vec<Wide>,
    /// `(exp(x) - 1) / x` in x
    expm1: Vec<Wide>,
    ln2: Wide,
    pi: Wide,
    /// `atan(i / 16)` for 0..=16
    atan_steps: Vec<Wide>,
    /// `log2(i / 32)` for 22..=46
    log2_steps: Vec<Wide>,
    /// `2^(i / 16)` for -16..=16
    exp2_steps: Vec<Wide>,
}

const LOG2_FIRST: i64 = 22;

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut inverse_factorials = vec![Wide::ONE];
        for n in 1..40 {
            let last = inverse_factorials[n - 1];
            inverse_factorials.push(last.div(Wide::int(n as i64)));
        }
        let alternate = |k: usize, v: Wide| if k % 2 == 1 { v.neg() } else { v };
        let sin = (0..16).map(|k| alternate(k, inverse_factorials[2 * k + 1]));
        let cos = (0..16).map(|k| alternate(k, inverse_factorials[2 * k]));
        let odd = |k: usize| Wide::ratio(1, 2 * k as i64 + 1);
        let atan: Vec<Wide> = (0..16).map(|k| alternate(k, odd(k))).collect();
        let atanh: Vec<Wide> = (0..16).map(odd).collect();
        let atan_of = |x: Wide| x.mul(polynomial(x.mul(x), &atan));
        // ln(n / d) = 2 atanh((n - d) / (n + d))
        let ln_ratio = |n: i64, d: i64| {
            let z = Wide::ratio(n - d, n + d);
            z.mul(polynomial(z.mul(z), &atanh)).shift(1)
        };
        // ln 2 = 7 ln(16/15) + 5 ln(25/24) + 3 ln(81/80)
        let ln2 = Wide::int(7)
            .mul(ln_ratio(16, 15))
            .add(Wide::int(5).mul(ln_ratio(25, 24)))
            .add(Wide::int(3).mul(ln_ratio(81, 80)));
        // ln(i / 32) from products of steps that the series handles well
        let log2_steps = {
            let mut up = vec![Wide::ZERO];
            for i in 33..=46 {
                let last = *up.last().expect("not empty");
                up.push(last.add(ln_ratio(i, i - 1)));
            }
            let mut down = vec![];
            let mut last = Wide::ZERO;
            for i in (LOG2_FIRST..32).rev() {
                last = last.add(ln_ratio(i, i + 1));
                down.push(last);
            }
            down.reverse();
            down.extend(up);
            down.into_iter().map(|v| v.div(ln2)).collect()
        };
        // Machin: pi/4 = 4 atan(1/5) - atan(1/239). The series for 1/5 needs
        // more terms than the others.
        let fifth = Wide::ratio(1, 5);
        let long: Vec<Wide> = (0..32).map(|k| alternate(k, odd(k))).collect();
        let pi = fifth
            .mul(polynomial(fifth.mul(fifth), &long))
            .shift(2)
            .sub(atan_of(Wide::ratio(1, 239)))
            .shift(2);
        // atan(i/16) = atan((i-1)/16) + atan(16 / (256 + i(i-1)))
        let mut atan_steps = vec![Wide::ZERO];
        for i in 1..=16 {
            let last = atan_steps[i as usize - 1];
            atan_steps.push(last.add(atan_of(Wide::ratio(16, 256 + i * (i - 1)))));
        }
        let expm1: Vec<Wide> = inverse_factorials[1..28].to_vec();
        let exp2_steps = (-16..=16)
            .map(|i| {
                let x = ln2.mul(Wide::ratio(i, 16));
                x.mul(polynomial(x, &expm1)).add(Wide::ONE)
            })
            .collect();
        Tables {
            sin: sin.collect(),
            cos: cos.collect(),
            atan,
            atanh,
            expm1: expm1[..20].to_vec(),
            ln2,
            pi,
            atan_steps,
            log2_steps,
            exp2_steps,
        }
    })
}

/// pi/2 as the processors have it: 66 significant bits, times 2^65
const HALF_PI: u128 = 0x3_243F_6A88_85A3_08D3;

/// Reduce an angle below 2^63 to at most pi/4. Returns it with the number of
/// quarter turns taken off.
fn reduce_angle(a: F80) -> (Wide, u32) {
    let (e, m) = a.parts();
    if e < -1 {
        return (Wide::from_f80(a), 0);
    }
    // In units of 2^-65
    let shift = (e + 2) as u32;
    let (mut r, mut quarters) = (m as u128, 0u32);
    if shift <= 62 {
        r <<= shift;
        quarters = (r / HALF_PI) as u32;
        r %= HALF_PI;
    } else {
        let mut left = shift;
        r %= HALF_PI;
        while left > 0 {
            let n = left.min(32);
            r <<= n;
            quarters = (r / HALF_PI) as u32;
            r %= HALF_PI;
            left -= n;
        }
    }
    let mut sign = a.sign();
    if r > HALF_PI / 2 {
        r = HALF_PI - r;
        quarters = quarters.wrapping_add(1);
        sign = !sign;
    }
    let quarters = if a.sign() {
        quarters.wrapping_neg()
    } else {
        quarters
    };
    (Wide::new(sign, 127 - 65, r), quarters & 3)
}

/// Sine and cosine of an angle below 2^63
fn sin_cos_wide(a: F80) -> (Wide, Wide) {
    let t = tables();
    let (x, quarters) = reduce_angle(a);
    let square = x.mul(x);
    let sin = x.mul(polynomial(square, &t.sin));
    let cos = polynomial(square, &t.cos);
    match quarters {
        0 => (sin, cos),
        1 => (cos, sin.neg()),
        2 => (sin.neg(), cos.neg()),
        _ => (cos.neg(), sin),
    }
}

/// Operands that the trigonometric functions do not calculate with.
/// `Err(None)`: out of range (C2).
fn angle(ctx: &mut Ctx, a: F80) -> Result<(), Option<F80>> {
    match a.class() {
        Class::Normal if a.parts().0 >= 63 => Err(None),
        Class::Normal => Ok(()),
        Class::Denormal => {
            ctx.flags |= EX_DENORMAL;
            Ok(())
        }
        Class::Zero => Err(Some(a)),
        Class::Infinity => Err(Some(invalid(ctx))),
        _ => Err(Some(propagate_one(ctx, a))),
    }
}

/// FSIN; `None` when the operand is out of range
pub fn sin(ctx: &mut Ctx, a: F80) -> Option<F80> {
    match angle(ctx, a) {
        Ok(()) => Some(sin_cos_wide(a).0.round(ctx)),
        Err(special) => special,
    }
}

/// FCOS
pub fn cos(ctx: &mut Ctx, a: F80) -> Option<F80> {
    match angle(ctx, a) {
        Ok(()) => Some(sin_cos_wide(a).1.round(ctx)),
        Err(Some(v)) if v.is_zero() => Some(F80::ONE),
        Err(special) => special,
    }
}

/// FSINCOS: sine and cosine
pub fn sin_cos(ctx: &mut Ctx, a: F80) -> Option<(F80, F80)> {
    match angle(ctx, a) {
        Ok(()) => {
            let (s, c) = sin_cos_wide(a);
            let s = s.round(ctx);
            Some((s, c.round(ctx)))
        }
        Err(Some(v)) if v.is_zero() => Some((v, F80::ONE)),
        Err(special) => special.map(|v| (v, v)),
    }
}

/// FPTAN, without the 1 that it pushes
pub fn tan(ctx: &mut Ctx, a: F80) -> Option<F80> {
    match angle(ctx, a) {
        Ok(()) => {
            let (s, c) = sin_cos_wide(a);
            Some(s.div(c).round(ctx))
        }
        Err(special) => special,
    }
}

/// FPATAN: the angle of the point (x, y)
pub fn atan2(ctx: &mut Ctx, y: F80, x: F80) -> F80 {
    if x.is_nan() || y.is_nan() {
        return propagate_nan(ctx, x, y);
    }
    let (cx, cy) = (x.class(), y.class());
    if cx == Class::Denormal || cy == Class::Denormal {
        ctx.flags |= EX_DENORMAL;
    }
    let t = tables();
    let signed = |v: Wide| Wide {
        sign: y.sign(),
        ..v
    };
    let fraction = |n: i64, shift: i32| signed(Wide::int(n).mul(t.pi).shift(shift));
    match (cy, cx) {
        (Class::Infinity, Class::Infinity) => {
            return if x.sign() {
                fraction(3, -2)
            } else {
                fraction(1, -2)
            }
            .round(ctx)
        }
        (Class::Infinity, _) => return fraction(1, -1).round(ctx),
        (Class::Zero, _) | (_, Class::Infinity) => {
            return if x.sign() {
                fraction(1, 0).round(ctx)
            } else {
                F80::zero(y.sign())
            }
        }
        (_, Class::Zero) => return fraction(1, -1).round(ctx),
        _ => {}
    }
    let ax = Wide {
        sign: false,
        ..Wide::from_f80(x)
    };
    let ay = Wide {
        sign: false,
        ..Wide::from_f80(y)
    };
    let swap = (ay.e, ay.m) > (ax.e, ax.m);
    let ratio = if swap { ax.div(ay) } else { ay.div(ax) };
    // Nearest sixteenth
    let i = if ratio.e < -5 {
        0
    } else {
        ((ratio.m >> (122 - ratio.e)) as i64 + 1) >> 1
    };
    let mut angle = if i == 0 {
        ratio.mul(polynomial(ratio.mul(ratio), &t.atan))
    } else {
        let c = Wide::ratio(i, 16);
        let z = ratio.sub(c).div(Wide::ONE.add(ratio.mul(c)));
        t.atan_steps[i as usize].add(z.mul(polynomial(z.mul(z), &t.atan)))
    };
    if swap {
        angle = t.pi.shift(-1).sub(angle);
    }
    if x.sign() {
        angle = t.pi.sub(angle);
    }
    signed(angle).round(ctx)
}

/// F2XM1: `2^x - 1` for x from -1 to 1. Other operands are undefined; they
/// are returned unchanged, as the processors do.
pub fn exp2_m1(ctx: &mut Ctx, a: F80) -> F80 {
    match a.class() {
        Class::Zero => return a,
        Class::Infinity if a.sign() => return F80::ONE.negate(),
        Class::Infinity => return a,
        Class::Normal => {}
        Class::Denormal => ctx.flags |= EX_DENORMAL,
        _ => return propagate_one(ctx, a),
    }
    let x = Wide::from_f80(a);
    if x.e >= 0 {
        return if x.e == 0 && x.m == TOP {
            if x.sign {
                F80::from_parts(true, -1, 1 << 63)
            } else {
                F80::ONE
            }
        } else {
            a
        };
    }
    let t = tables();
    // Nearest sixteenth
    let i = if x.e < -5 {
        0
    } else {
        ((x.m >> (122 - x.e)) as i64 + 1) >> 1
    };
    let i = if x.sign { -i } else { i };
    let rest = x.sub(Wide::ratio(i, 16)).mul(t.ln2);
    let small = rest.mul(polynomial(rest, &t.expm1));
    let r = if i == 0 {
        small
    } else {
        let step = t.exp2_steps[(i + 16) as usize];
        small.mul(step).add(step.sub(Wide::ONE))
    };
    r.round(ctx)
}

/// Base 2 logarithm of `1 + z`, where `m` is `1 + z` between 0.68 and 1.44
fn log2_near_one(m: Wide, z: Wide) -> Wide {
    let t = tables();
    let i = ((m.m >> (121 - m.e)) as i64 + 1) >> 1;
    // atanh((m - c) / (m + c)) with c = i / 32
    let (n, d) = if i == 32 {
        (z, m.add(Wide::ONE))
    } else {
        let c = Wide::ratio(i, 32);
        (m.sub(c), m.add(c))
    };
    let q = n.div(d);
    let ln = q.mul(polynomial(q.mul(q), &t.atanh)).shift(1);
    t.log2_steps[(i - LOG2_FIRST) as usize].add(ln.div(t.ln2))
}

/// FYL2X: `y * log2(x)`
pub fn y_log2_x(ctx: &mut Ctx, y: F80, x: F80) -> F80 {
    if x.is_nan() || y.is_nan() {
        return propagate_nan(ctx, x, y);
    }
    let (cx, cy) = (x.class(), y.class());
    if x.sign() && cx != Class::Zero {
        return invalid(ctx);
    }
    let sign = y.sign();
    match (cx, cy) {
        (Class::Zero, Class::Zero) => return invalid(ctx),
        (Class::Zero, Class::Infinity) => return F80::infinity(!sign),
        (Class::Zero, _) => {
            ctx.flags |= EX_ZERO_DIVIDE;
            return F80::infinity(!sign);
        }
        (Class::Infinity, Class::Zero) => return invalid(ctx),
        _ => {}
    }
    if cx == Class::Denormal || cy == Class::Denormal {
        ctx.flags |= EX_DENORMAL;
    }
    if cx == Class::Infinity {
        return F80::infinity(sign);
    }
    let v = Wide::from_f80(x);
    let one = v.e == 0 && v.m == TOP;
    let below = v.e < 0;
    if cy == Class::Infinity {
        return if one {
            invalid(ctx)
        } else {
            F80::infinity(sign != below)
        };
    }
    if one || cy == Class::Zero {
        return F80::zero(sign != below);
    }
    // x = m * 2^k with m from 0.70 to 1.41
    let up = v.m >= 0xB504_F333_F9DE_6484 << 64;
    let k = v.e + up as i32;
    let m = Wide { e: v.e - k, ..v };
    let log = if m.m == TOP && m.e == 0 {
        // A power of two: the product can be exact
        return mul_wide(ctx, y, from_int(k as i64));
    } else {
        Wide::int(k as i64).add(log2_near_one(m, m.sub(Wide::ONE)))
    };
    log.mul(Wide::from_f80(y)).round(ctx)
}

/// FYL2XP1: `y * log2(x + 1)` for x between -(1 - sqrt(1/2)) and
/// sqrt(2) - 1. Results for other operands are undefined.
pub fn y_log2_x_plus_1(ctx: &mut Ctx, y: F80, x: F80) -> F80 {
    if x.is_nan() || y.is_nan() {
        return propagate_nan(ctx, x, y);
    }
    let (cx, cy) = (x.class(), y.class());
    if cx == Class::Denormal || cy == Class::Denormal {
        ctx.flags |= EX_DENORMAL;
    }
    let sign = x.sign() != y.sign();
    if cx == Class::Infinity {
        return if x.sign() || cy == Class::Zero {
            invalid(ctx)
        } else {
            F80::infinity(sign)
        };
    }
    if cy == Class::Infinity {
        return if cx == Class::Zero {
            invalid(ctx)
        } else {
            F80::infinity(sign)
        };
    }
    if cx == Class::Zero || cy == Class::Zero {
        return F80::zero(sign);
    }
    let z = Wide::from_f80(x);
    if z.sign && z.e >= 0 {
        // Not above -1
        return invalid(ctx);
    }
    let sum = z.add(Wide::ONE);
    let up = sum.m >= 0xB504_F333_F9DE_6484 << 64;
    let k = sum.e + up as i32;
    let log = if k == 0 {
        log2_near_one(sum, z)
    } else {
        let m = sum.shift(-k);
        Wide::int(k as i64).add(log2_near_one(m, m.sub(Wide::ONE)))
    };
    log.mul(Wide::from_f80(y)).round(ctx)
}

/// Multiply with 64 bits of precision
fn mul_wide(ctx: &mut Ctx, a: F80, b: F80) -> F80 {
    let precision = std::mem::replace(&mut ctx.precision, 64);
    let r = mul(ctx, a, b);
    ctx.precision = precision;
    r
}

/// The constants of FLD1, FLDL2T, FLDL2E, FLDPI, FLDLG2, FLDLN2 and FLDZ:
/// 66-bit values that are rounded as the control word says
pub fn constant(rounding: Rounding, index: u8) -> F80 {
    // Rounded down, and whether the next bits are above one half
    let (se, m, above_half) = match index {
        0 => return F80::ONE,
        1 => (0x4000, 0xD49A_784B_CD1B_8AFE, false),
        2 => (0x3FFF, 0xB8AA_3B29_5C17_F0BB, true),
        3 => (0x4000, 0xC90F_DAA2_2168_C234, true),
        4 => (0x3FFD, 0x9A20_9A84_FBCF_F798, true),
        5 => (0x3FFE, 0xB172_17F7_D1CF_79AB, true),
        _ => return F80::ZERO,
    };
    let up = match rounding {
        Rounding::NearestEven => above_half,
        Rounding::Up => true,
        Rounding::Down | Rounding::Zero => false,
    };
    F80::from_bits(se, m + up as u64)
}
