//! The common instructions with the floating point of the host.
//!
//! Every function here gives exactly what the integer arithmetic of the other
//! modules gives, exceptions and condition codes included, or returns without
//! having changed anything, and the caller goes on with [`X87::load`],
//! [`X87::store`] or [`X87::execute_register`].
//!
//! It works on zeros and normal numbers that fit in double precision. When
//! numbers are rounded:
//!
//! - With precision control at 53 bits the host rounds the same way.
//! - At 24 bits, the operands must have 24 bits too. Rounding first to 53 and
//!   then to 24 bits is harmless then, as 53 >= 2 * 24 + 2 (S. Figueroa, When
//!   is double rounding innocuous?, 1995).
//! - At 64 bits only exact results are taken.
//!
//! Numbers that do not fit a double, which is most of them in a program that
//! leaves precision control at 64 bits, go to the integer arithmetic directly
//! (the functions named `wide`), under the same conditions.
//!
//! That a result was rounded is not known here, so the precision exception
//! must have been recorded before and be masked. Which way it was rounded (C1)
//! is worked out when a program reads the status word.
//!
//! The host is expected in its default mode: to the nearest, with denormals.

use super::f80::{
    add, compare, div, from_normal_f64, mul, sqrt, sub, to_f32, to_f64, to_int, to_normal_f64,
    Class,
};
use super::*;

/// The arithmetic instructions by their number in the opcode
pub const ADD: u8 = 0;
pub const MUL: u8 = 1;
pub const SUB: u8 = 4;
pub const SUBR: u8 = 5;
pub const DIV: u8 = 6;
pub const DIVR: u8 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Operation {
    None,
    Add,
    Mul,
    Div,
    Sqrt,
    ToF32,
}

/// An operation that may have rounded its result
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(super) struct Rounded {
    operation: Operation,
    control: u16,
    #[serde(with = "crate::serde_state::f64_bit")]
    a: f64,
    #[serde(with = "crate::serde_state::f64_bit")]
    b: f64,
}

impl Rounded {
    pub(super) const NONE: Self = Self {
        operation: Operation::None,
        control: 0,
        a: 0.0,
        b: 0.0,
    };

    /// Condition code C1: the result was rounded away from zero
    #[inline]
    pub(super) fn c1(&self) -> u16 {
        if self.operation == Operation::None {
            0
        } else {
            self.repeat()
        }
    }

    #[cold]
    fn repeat(&self) -> u16 {
        let mut ctx = context(self.control);
        let (a, b) = (from_normal_f64(self.a), from_normal_f64(self.b));
        match self.operation {
            Operation::None => {}
            Operation::Add => _ = add(&mut ctx, a, b),
            Operation::Mul => _ = mul(&mut ctx, a, b),
            Operation::Div => _ = div(&mut ctx, a, b),
            Operation::Sqrt => _ = sqrt(&mut ctx, a),
            Operation::ToF32 => _ = to_f32(&mut ctx, a),
        }
        if ctx.rounded_up {
            C1
        } else {
            0
        }
    }
}

/// Zero or a normal number
#[inline(always)]
fn is_ordinary(v: F80) -> bool {
    matches!(v.class(), Class::Zero | Class::Normal)
}

/// Whether a value is above the smallest normal number and finite. The
/// smallest one itself may have been rounded from a denormal.
#[inline(always)]
fn in_range(v: f64) -> bool {
    v.abs() > f64::MIN_POSITIVE && v.abs() <= f64::MAX
}

#[inline(always)]
fn in_range_f32(v: f32) -> bool {
    v.abs() > f32::MIN_POSITIVE && v.abs() <= f32::MAX
}

/// Low zero bits of a significand of 53 bits
#[inline(always)]
fn spare_bits(v: f64) -> u32 {
    (v.to_bits() | 1 << 52).trailing_zeros()
}

/// Whether the product of two normal numbers has at most 53 bits
#[inline(always)]
fn product_is_exact(a: f64, b: f64) -> bool {
    spare_bits(a) + spare_bits(b) >= 53
}

/// The integer nearest to `v` in the rounding direction `control` asks for.
/// `v` must be below 2^62.
#[inline(always)]
fn to_integer(control: u16, v: f64) -> i64 {
    let whole = v as i64;
    // Exact, with the sign of `v`
    let rest = v - whole as f64;
    match control >> 10 & 3 {
        0 => {
            let up = rest.abs() > 0.5 || rest.abs() == 0.5 && whole & 1 != 0;
            if !up {
                whole
            } else if rest < 0.0 {
                whole - 1
            } else {
                whole + 1
            }
        }
        1 => whole - (rest < 0.0) as i64,
        2 => whole + (rest > 0.0) as i64,
        _ => whole,
    }
}

/// A value for memory, and what storing it does to the status word
#[derive(Clone, Copy)]
pub struct Stored<T> {
    pub value: T,
    status: u16,
    rounded: Rounded,
}

impl X87 {
    /// `ST(i)` in double precision, if it holds such a number
    #[inline(always)]
    fn double(&mut self, i: u8) -> Option<f64> {
        let n = self.physical(i);
        if self.used & self.is_double & 1 << n != 0 {
            return Some(self.doubles[n]);
        }
        self.make_double(n)
    }

    #[inline(never)]
    fn make_double(&mut self, n: usize) -> Option<f64> {
        if self.used & 1 << n == 0 {
            return None;
        }
        let v = to_normal_f64(self.regs[n])?;
        self.set_double(n, v);
        Some(v)
    }

    /// Set a physical register
    #[inline(always)]
    fn set_double(&mut self, n: usize, v: f64) {
        self.doubles[n] = v;
        self.is_double |= 1 << n;
        self.used |= 1 << n;
    }

    /// Rounded results are allowed: to the nearest, and the exception is
    /// neither new nor a trap
    #[inline(always)]
    fn may_round(&self) -> bool {
        self.control & 0x0C00 == 0 && self.status & self.control & EX_PRECISION != 0
    }

    #[inline(always)]
    fn note_rounded(&mut self, operation: Operation, a: f64, b: f64) {
        self.status &= !C1;
        self.rounded = Rounded {
            operation,
            control: self.control,
            a,
            b,
        };
    }

    /// Calculate `ST(0)` OP `b`, where OP is one of the constants above, and
    /// record how it was rounded
    #[inline(always)]
    fn calculate<const OP: u8>(&mut self, a: f64, b: f64) -> Option<f64> {
        let (a, b) = match OP {
            SUBR | DIVR => (b, a),
            _ => (a, b),
        };
        let b = if OP == SUB || OP == SUBR { -b } else { b };
        let (operation, r) = match OP {
            MUL => (Operation::Mul, a * b),
            DIV | DIVR => (Operation::Div, a / b),
            _ => (Operation::Add, a + b),
        };
        // Results of zero that are not caused by underflow or a division of
        // zero by zero
        let zero = match OP {
            MUL => a == 0.0 || b == 0.0,
            DIV | DIVR => a == 0.0 && b != 0.0,
            _ => r == 0.0,
        };
        if OP >= DIV && b == 0.0 || !in_range(r) && !zero {
            return None;
        }
        let precision = self.control >> 8 & 3;
        if self.may_round() {
            if precision == 2 {
                self.note_rounded(operation, a, b);
                return Some(r);
            }
            if precision == 0 {
                if (a.to_bits() | b.to_bits()) & 0x1FFF_FFFF != 0 {
                    return None;
                }
                let r = r as f32;
                if !in_range_f32(r) && !zero {
                    return None;
                }
                self.note_rounded(operation, a, b);
                return Some(r as f64);
            }
        }
        if precision < 2 || self.control & 0x0C00 != 0 {
            return None;
        }
        let exact = zero
            || match OP {
                MUL => product_is_exact(a, b),
                DIV | DIVR => product_is_exact(r, b) && r * b == a,
                _ => {
                    // The rounding error of a sum (Knuth)
                    let other = r - a;
                    (a - (r - other)) + (b - other) == 0.0
                }
            };
        if !exact {
            return None;
        }
        self.clear_c1();
        Some(r)
    }

    /// `ST(i)` as it is, if it holds zero or a normal number
    #[inline(always)]
    fn wide(&self, i: u8) -> Option<F80> {
        self.st(i).filter(|v| is_ordinary(*v))
    }

    /// What [`X87::finish`] does when an operation raised nothing, or only
    /// a precision exception that is neither new nor a trap. Returns false,
    /// with nothing changed, for everything else.
    #[inline(always)]
    fn finish_wide(&mut self, ctx: &Ctx) -> bool {
        if ctx.flags & !EX_PRECISION != 0
            || ctx.flags != 0 && self.status & self.control & EX_PRECISION == 0
        {
            return false;
        }
        self.clear_c1();
        if ctx.rounded_up {
            self.status |= C1;
        }
        true
    }

    /// [`Self::calculate`] with the integer arithmetic, for numbers with
    /// more bits than a double: only at 64 bits, where nothing else gives
    /// them
    #[inline(never)]
    fn calculate_wide<const OP: u8>(&mut self, a: F80, b: F80) -> Option<F80> {
        if self.control & 0x0300 != 0x0300 {
            return None;
        }
        let mut ctx = self.ctx();
        let c = &mut ctx;
        let r = match OP {
            ADD => add(c, a, b),
            MUL => mul(c, a, b),
            SUB => sub(c, a, b),
            SUBR => sub(c, b, a),
            DIV => div(c, a, b),
            _ => div(c, b, a),
        };
        self.finish_wide(&ctx).then_some(r)
    }

    #[inline(never)]
    fn arithmetic_wide<const OP: u8>(&mut self, i: u8, b: F80, reverse: bool, pop: bool) -> bool {
        let Some(a) = self.wide(0) else {
            return false;
        };
        let Some(r) = self.calculate_wide::<OP>(a, b) else {
            return false;
        };
        self.set(if reverse { i } else { 0 }, r);
        if pop {
            self.pop();
        }
        true
    }

    #[inline(never)]
    fn compare_wide(&mut self, b: F80, pops: u8) -> bool {
        let Some(a) = self.wide(0) else {
            return false;
        };
        let mut ctx = self.ctx();
        let order = compare(&mut ctx, a, b, false);
        if ctx.flags != 0 {
            return false;
        }
        self.set_condition(order);
        for _ in 0..pops {
            self.pop();
        }
        true
    }

    #[inline(never)]
    fn square_root_wide(&mut self) -> bool {
        let Some(a) = self.wide(0) else {
            return false;
        };
        let mut ctx = self.ctx();
        let r = sqrt(&mut ctx, a);
        if !self.finish_wide(&ctx) {
            return false;
        }
        self.set(0, r);
        true
    }

    /// `ST(0)` for a store with `f`, when it is not a double
    #[inline(never)]
    fn store_wide<T>(&mut self, f: impl FnOnce(&mut Ctx, F80) -> T) -> Option<Stored<T>> {
        let a = self.wide(0)?;
        let mut ctx = self.ctx();
        let value = f(&mut ctx, a);
        if ctx.flags & !EX_PRECISION != 0
            || ctx.flags != 0 && self.status & self.control & EX_PRECISION == 0
        {
            return None;
        }
        Some(Stored {
            value,
            status: if ctx.rounded_up { C1 } else { 0 },
            rounded: Rounded::NONE,
        })
    }

    /// Push a number that is loaded from memory
    #[inline(always)]
    pub fn push_f64(&mut self, v: f64) -> bool {
        if !self.empty(7) || !v.is_normal() && v != 0.0 {
            return false;
        }
        self.clear_c1();
        self.top = (self.top + 7) & 7;
        self.set_double(self.top as usize, v);
        true
    }

    /// FILD
    #[inline(always)]
    pub fn push_integer(&mut self, v: i64) -> bool {
        v.unsigned_abs() <= 1 << 53 && self.push_f64(v as f64)
    }

    /// FADD, FMUL, FSUB, FSUBR, FDIV and FDIVR of `ST(0)` and an operand from
    /// memory, which must not be a single precision denormal
    #[inline(always)]
    pub fn arithmetic_f64<const OP: u8>(&mut self, operand: f64) -> bool {
        if !operand.is_normal() && operand != 0.0 {
            return false;
        }
        if let Some(a) = self.double(0) {
            if let Some(r) = self.calculate::<OP>(a, operand) {
                self.set_double(self.top as usize, r);
                return true;
            }
        }
        self.arithmetic_wide::<OP>(0, from_normal_f64(operand), false, false)
    }

    /// The same of `ST(0)` and `ST(i)`, to `ST(i)` if `reverse` is set
    #[inline(always)]
    pub fn arithmetic_registers<const OP: u8>(&mut self, i: u8, reverse: bool, pop: bool) -> bool {
        if let (Some(a), Some(b)) = (self.double(0), self.double(i)) {
            if let Some(r) = self.calculate::<OP>(a, b) {
                let n = self.physical(if reverse { i } else { 0 });
                self.set_double(n, r);
                if pop {
                    self.pop();
                }
                return true;
            }
        }
        match self.wide(i) {
            Some(b) => self.arithmetic_wide::<OP>(i, b, reverse, pop),
            None => false,
        }
    }

    /// FCOM with an operand from memory, which must not be a single precision
    /// denormal, and taking `pops` registers from the stack
    #[inline(always)]
    pub fn compare_f64(&mut self, operand: f64, pops: u8) -> bool {
        if !operand.is_normal() && operand != 0.0 {
            return false;
        }
        let Some(a) = self.double(0) else {
            return self.compare_wide(from_normal_f64(operand), pops);
        };
        self.set_condition(a.partial_cmp(&operand));
        for _ in 0..pops {
            self.pop();
        }
        true
    }

    /// FCOM and FUCOM with `ST(i)`
    #[inline(always)]
    pub fn compare_registers(&mut self, i: u8, pops: u8) -> bool {
        if let Some(b) = self.double(i) {
            return self.compare_f64(b, pops);
        }
        match self.wide(i) {
            Some(b) => self.compare_wide(b, pops),
            None => false,
        }
    }

    /// FSQRT
    #[inline(always)]
    pub fn square_root(&mut self) -> bool {
        let Some(a) = self.double(0) else {
            return self.square_root_wide();
        };
        if a <= 0.0 || !self.may_round() {
            return false;
        }
        let r = match self.control >> 8 & 3 {
            2 => a.sqrt(),
            0 if a.to_bits() & 0x1FFF_FFFF == 0 => {
                let r = a.sqrt() as f32;
                if !in_range_f32(r) {
                    return false;
                }
                r as f64
            }
            _ => return false,
        };
        self.note_rounded(Operation::Sqrt, a, 0.0);
        self.set_double(self.top as usize, r);
        true
    }

    /// FCHS and FABS
    #[inline(always)]
    pub fn change_sign(&mut self, absolute: bool) -> bool {
        let Some(a) = self.double(0) else {
            let Some(a) = self.wide(0) else {
                return false;
            };
            self.clear_c1();
            self.set(0, if absolute { a.abs() } else { a.negate() });
            return true;
        };
        self.clear_c1();
        self.set_double(self.top as usize, if absolute { a.abs() } else { -a });
        true
    }

    /// FRNDINT
    #[inline(always)]
    pub fn round_top(&mut self) -> bool {
        let Some(a) = self.double(0) else {
            return false;
        };
        if a.abs() >= (1u64 << 52) as f64 {
            return false;
        }
        let r = (to_integer(self.control, a) as f64).copysign(a);
        if r != a && self.control & EX_PRECISION == 0 {
            return false;
        }
        self.clear_c1();
        self.status |= Self::rounding_status(a, r);
        self.set_double(self.top as usize, r);
        true
    }

    #[inline(always)]
    fn rounding_status(from: f64, to: f64) -> u16 {
        if from == to {
            0
        } else {
            EX_PRECISION | if to.abs() > from.abs() { C1 } else { 0 }
        }
    }

    /// Exchange `ST(0)` and `ST(i)`; both must be in use
    #[inline(always)]
    pub(super) fn exchange(&mut self, i: u8) {
        let (a, b) = (self.physical(0), self.physical(i));
        self.regs.swap(a, b);
        self.doubles.swap(a, b);
        let differ = (self.is_double >> a ^ self.is_double >> b) & 1;
        self.is_double ^= differ << a;
        self.is_double ^= differ << b;
    }

    /// FXCH
    #[inline(always)]
    pub fn exchange_registers(&mut self, i: u8) -> bool {
        if self.empty(0) || self.empty(i) {
            return false;
        }
        self.clear_c1();
        self.exchange(i);
        true
    }

    /// FLD ST(i)
    #[inline(always)]
    pub fn push_register(&mut self, i: u8) -> bool {
        let Some(v) = self.double(i) else {
            let Some(v) = self.wide(i) else {
                return false;
            };
            if !self.empty(7) {
                return false;
            }
            self.clear_c1();
            self.top = (self.top + 7) & 7;
            self.set(0, v);
            return true;
        };
        self.push_f64(v)
    }

    /// FST ST(i)
    #[inline(always)]
    pub fn copy_top(&mut self, i: u8, pop: bool) -> bool {
        let Some(v) = self.double(0) else {
            let Some(v) = self.wide(0) else {
                return false;
            };
            self.clear_c1();
            self.set(i, v);
            if pop {
                self.pop();
            }
            return true;
        };
        self.clear_c1();
        self.set_double(self.physical(i), v);
        if pop {
            self.pop();
        }
        true
    }

    /// `ST(0)` for FST m64
    #[inline(always)]
    pub fn top_as_f64(&mut self) -> Option<Stored<u64>> {
        let Some(a) = self.double(0) else {
            return self.store_wide(to_f64);
        };
        Some(Stored {
            value: a.to_bits(),
            status: 0,
            rounded: Rounded::NONE,
        })
    }

    /// `ST(0)` for FST m32
    #[inline(always)]
    pub fn top_as_f32(&mut self) -> Option<Stored<u32>> {
        let Some(a) = self.double(0) else {
            return self.store_wide(to_f32);
        };
        let r = a as f32;
        let mut rounded = Rounded::NONE;
        if r as f64 != a {
            if !self.may_round() {
                return None;
            }
            rounded = Rounded {
                operation: Operation::ToF32,
                control: self.control,
                a,
                b: 0.0,
            };
        }
        if !in_range_f32(r) && a != 0.0 {
            return None;
        }
        Some(Stored {
            value: r.to_bits(),
            status: 0,
            rounded,
        })
    }

    /// `ST(0)` for FIST with an operand of `bits` bits
    #[inline(always)]
    pub fn top_as_integer(&mut self, bits: u32) -> Option<Stored<i64>> {
        let Some(a) = self.double(0) else {
            return self.store_wide(|ctx, a| to_int(ctx, a, bits));
        };
        if a.abs() >= (1u64 << 62) as f64 {
            return None;
        }
        let value = to_integer(self.control, a);
        let limit = 1i64 << (bits - 1).min(62);
        let status = Self::rounding_status(a, value as f64);
        if !(-limit..limit).contains(&value) || status != 0 && self.control & EX_PRECISION == 0 {
            return None;
        }
        Some(Stored {
            value,
            status,
            rounded: Rounded::NONE,
        })
    }

    /// The value is in memory now
    #[inline(always)]
    pub fn stored<T>(&mut self, stored: Stored<T>, pop: bool) {
        self.status = self.status & !C1 | stored.status;
        self.rounded = stored.rounded;
        if pop {
            self.pop();
        }
    }
}
