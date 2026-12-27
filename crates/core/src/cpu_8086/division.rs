//! The flags after DIV and IDIV
//!
//! Intel leaves them undefined. A 386 has the flags of the last step of the
//! division, where the divisor is taken from what is left of the dividend.
//! The rules here come from the captures of a real 386EX in SingleStepTests
//! (`tests_sst386.rs`), and agree with every one of them that ends without a
//! divide error. There are no such captures of a 486 or a Pentium, so those
//! models do the same. All that is known of them is that they change the flags.

/// The addition (`add`) or subtraction of `a` and `b` that sets the flags. Bits
/// above the width of the operand have no meaning.
#[derive(Clone, Copy)]
pub(super) struct DivisionStep {
    pub add: bool,
    pub a: u32,
    pub b: u32,
}

impl DivisionStep {
    /// DIV. When the last bit of the quotient is 1, the step has already taken
    /// the divisor from the remainder.
    #[inline(always)]
    pub fn unsigned(quotient: u32, remainder: u32, divisor: u32) -> Self {
        DivisionStep {
            add: false,
            a: remainder.wrapping_add(if quotient & 1 != 0 { divisor } else { 0 }),
            b: divisor,
        }
    }

    /// IDIV. The step brings the remainder toward zero or past it, by the sign
    /// of the divisor. A negative dividend that leaves no remainder comes from
    /// one whole divisor below zero.
    #[inline(always)]
    pub fn signed(is_negative: bool, remainder: i32, divisor: i32) -> Self {
        let add = is_negative != (divisor < 0);
        let a = match (is_negative && remainder == 0, add) {
            (false, _) => remainder,
            (true, true) => divisor.wrapping_neg(),
            (true, false) => divisor,
        };
        DivisionStep {
            add,
            a: a as u32,
            b: divisor as u32,
        }
    }
}
