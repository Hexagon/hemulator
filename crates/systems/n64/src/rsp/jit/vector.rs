//! The vector unit's instructions in Cranelift's IR. What they do is
//! documented where the interpreter does it (`vu.rs`).
//!
//! The 48-bit accumulators are kept in parts that fit the multiplications,
//! whose results have 32 bits: the upper 32 bits of the even and of the odd
//! lanes, and the lower 16 bits as 32-bit sums whose carries have not been
//! added to the upper bits yet. Instructions that multiply and accumulate
//! work on these; carries and saturated results only cost something if
//! somebody looks at them.
//!
//! The VCO, VCC and VCE flags are lane masks here (all bits of a lane set or
//! clear) and get back into one bit per lane when they are written back.

use super::translate::{dmem_flags, flags, Address, Translator};
use super::{divide, vu};
use crate::rsp::vu::{VReg, VectorUnit};
use cranelift_codegen::ir::condcodes::IntCC;
use cranelift_codegen::ir::types::{I16, I16X8, I32, I32X4, I64, I64X2, I8, I8X16};
use cranelift_codegen::ir::{Endianness, InstBuilder, MemFlagsData, Type, Value};
use std::mem::{offset_of, size_of};

/// 32-bit numbers for the even and for the odd lanes.
type Pair = [Value; 2];

/// Other forms of a register's value, which often serve several instructions.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    /// Lanes chosen by an instruction's element field.
    Select(u8),
    /// The even or the odd lanes as 32-bit numbers.
    EvenUnsigned,
    OddUnsigned,
    EvenSigned,
    OddSigned,
    /// The odd lanes in the upper halves of 32-bit numbers.
    OddHigh,
}

/// Flags, in the order they are written back.
const COH: usize = 0;
const COL: usize = 1;
const CCH: usize = 2;
const CCL: usize = 3;
const CE: usize = 4;
const FLAGS: [usize; 5] = [
    offset_of!(VectorUnit, vcoh),
    offset_of!(VectorUnit, vcol),
    offset_of!(VectorUnit, vcch),
    offset_of!(VectorUnit, vccl),
    offset_of!(VectorUnit, vce),
];

#[derive(Clone, Copy)]
enum Flag {
    /// Still where the interpreter has it.
    Memory,
    Clear,
    Mask(Value),
}

/// Bits 47..16 of the accumulators, without the carries of [`Low::Sums`].
#[derive(Clone, Copy)]
enum High {
    Memory,
    Zero,
    Wide(Pair),
}

/// Bits 15..0 of the accumulators.
#[derive(Clone, Copy)]
enum Low {
    Memory,
    Zero,
    Lanes(Value),
    /// The upper halves have to be added to [`High`]; they are zero unless
    /// the flag is set. They cannot overflow: a trace is far too short.
    Sums(Pair, bool),
}

/// What is known about the vector unit's registers.
#[derive(Clone, Copy)]
struct State {
    regs: [Option<Value>; 32],
    flags: [Flag; 5],
    high: High,
    low: Low,
    /// What has to be written back.
    regs_changed: u32,
    flags_changed: [bool; 5],
    high_changed: bool,
    low_changed: bool,
}

pub(super) struct Vectors {
    state: State,
    /// Results of [`Translator::form`].
    forms: Vec<(Value, Form, Value)>,
}

pub(super) struct Saved(State, usize);

impl Vectors {
    pub(super) fn new() -> Self {
        Self {
            state: State {
                regs: [None; 32],
                flags: [Flag::Memory; 5],
                high: High::Memory,
                low: Low::Memory,
                regs_changed: 0,
                flags_changed: [false; 5],
                high_changed: false,
                low_changed: false,
            },
            forms: Vec::new(),
        }
    }

    pub(super) fn save(&self) -> Saved {
        Saved(self.state, self.forms.len())
    }

    pub(super) fn restore(&mut self, saved: Saved) {
        self.state = saved.0;
        self.forms.truncate(saved.1);
    }
}

fn register(r: usize) -> i32 {
    vu(offset_of!(VectorUnit, r) + r * size_of::<VReg>())
}

/// Bytes of a vector load or store, for each kind: what its offset counts in.
fn scale(kind: u32) -> i32 {
    match kind {
        0x00 => 1,
        0x01 => 2,
        0x02 => 4,
        0x03 | 0x06 | 0x07 => 8,
        _ => 16,
    }
}

/// Swaps the bytes of 16-bit lanes.
const SWAP: [u8; 16] = [1, 0, 3, 2, 5, 4, 7, 6, 9, 8, 11, 10, 13, 12, 15, 14];

impl Translator<'_> {
    // ------------------------------------------------------------------
    // Vectors in general

    fn cast(&mut self, ty: Type, v: Value) -> Value {
        if self.fb.func.dfg.value_type(v) == ty {
            return v;
        }
        let little = MemFlagsData::new().with_endianness(Endianness::Little);
        self.fb.ins().bitcast(ty, little, v)
    }

    fn lanes_of(&mut self, lanes: [u16; 8]) -> Value {
        let bytes: Vec<u8> = lanes.iter().flat_map(|l| l.to_le_bytes()).collect();
        let constant = self.fb.func.dfg.constants.insert(bytes.into());
        self.fb.ins().vconst(I16X8, constant)
    }

    fn every_lane(&mut self, v: u16) -> Value {
        self.lanes_of([v; 8])
    }

    /// The same number in all 32-bit lanes.
    fn every_wide(&mut self, v: u32) -> Value {
        let (low, high) = (v as u16, (v >> 16) as u16);
        let v = self.lanes_of([low, high, low, high, low, high, low, high]);
        self.cast(I32X4, v)
    }

    /// Bytes chosen from `a` (0..15) and `b` (16..31).
    fn shuffle(&mut self, a: Value, b: Value, bytes: [u8; 16]) -> Value {
        let (a, b) = (self.cast(I8X16, a), self.cast(I8X16, b));
        let bytes = self.fb.func.dfg.immediates.push(bytes.to_vec().into());
        let v = self.fb.ins().shuffle(a, b, bytes);
        self.cast(I16X8, v)
    }

    /// Lanes of `v` in another order.
    fn reorder(&mut self, v: Value, lanes: [u8; 8]) -> Value {
        let bytes = std::array::from_fn(|i| 2 * lanes[i / 2] + (i & 1) as u8);
        self.shuffle(v, v, bytes)
    }

    /// The lanes of `b` whose bits are set in `mask`, the others of `a`.
    fn blend(&mut self, a: Value, b: Value, mask: u8) -> Value {
        let bytes = std::array::from_fn(|i| i as u8 + 16 * (mask >> (i / 2) & 1));
        self.shuffle(a, b, bytes)
    }

    fn shift_left(&mut self, v: Value, n: i64) -> Value {
        let n = self.fb.ins().iconst(I32, n);
        self.fb.ins().ishl(v, n)
    }

    fn shift_right(&mut self, v: Value, n: i64) -> Value {
        let n = self.fb.ins().iconst(I32, n);
        self.fb.ins().ushr(v, n)
    }

    fn shift_right_signed(&mut self, v: Value, n: i64) -> Value {
        let n = self.fb.ins().iconst(I32, n);
        self.fb.ins().sshr(v, n)
    }

    /// All bits of a lane set where it is negative.
    fn negative(&mut self, v: Value) -> Value {
        self.shift_right_signed(v, 15)
    }

    fn form(&mut self, v: Value, form: Form) -> Value {
        let known = self.vectors.forms.iter().rev();
        if let Some((.., result)) = known.clone().find(|(of, f, _)| (*of, *f) == (v, form)) {
            return *result;
        }
        let wide = self.cast(I32X4, v);
        let result = match form {
            Form::Select(e) => match e & 15 {
                0 | 1 => v,
                e @ (2 | 3) => {
                    let k = e & 1;
                    self.reorder(v, [k, k, 2 + k, 2 + k, 4 + k, 4 + k, 6 + k, 6 + k])
                }
                e @ 4..=7 => {
                    let (a, b) = (e & 3, 4 + (e & 3));
                    self.reorder(v, [a, a, a, a, b, b, b, b])
                }
                e => self.reorder(v, [e & 7; 8]),
            },
            Form::EvenUnsigned => {
                let mask = self.every_wide(0xFFFF);
                self.fb.ins().band(wide, mask)
            }
            Form::OddUnsigned => self.shift_right(wide, 16),
            Form::EvenSigned => {
                let high = self.shift_left(wide, 16);
                self.shift_right_signed(high, 16)
            }
            Form::OddSigned => self.shift_right_signed(wide, 16),
            Form::OddHigh => {
                let mask = self.every_wide(0xFFFF_0000);
                self.fb.ins().band(wide, mask)
            }
        };
        self.vectors.forms.push((v, form, result));
        result
    }

    /// Lanes from the lower halves of 32-bit numbers.
    fn lower_halves(&mut self, [even, odd]: Pair) -> Value {
        let odd = self.shift_left(odd, 16);
        self.blend(even, odd, 0xAA)
    }

    /// Lanes from the upper halves of 32-bit numbers.
    fn upper_halves(&mut self, [even, odd]: Pair) -> Value {
        let even = self.shift_right(even, 16);
        self.blend(even, odd, 0xAA)
    }

    fn add(&mut self, a: Pair, b: Pair) -> Pair {
        [
            self.fb.ins().iadd(a[0], b[0]),
            self.fb.ins().iadd(a[1], b[1]),
        ]
    }

    // ------------------------------------------------------------------
    // Registers

    fn vector_register(&mut self, r: usize) -> Value {
        if let Some(v) = self.vectors.state.regs[r] {
            return v;
        }
        let v = self.fb.ins().load(I16X8, flags(), self.rsp, register(r));
        self.vectors.state.regs[r] = Some(v);
        v
    }

    fn set_vector(&mut self, r: usize, v: Value) {
        self.vectors.state.regs[r] = Some(v);
        self.vectors.state.regs_changed |= 1 << r;
    }

    /// Write `count` registers back, if they have changed.
    fn write_back(&mut self, first: usize, count: usize) {
        for r in first..first + count {
            if let Some(v) = self.vectors.state.regs[r] {
                if self.vectors.state.regs_changed >> r & 1 != 0 {
                    self.fb.ins().store(flags(), v, self.rsp, register(r));
                }
            }
        }
    }

    /// The lanes where a flag is set; `None`: nowhere.
    fn flag(&mut self, flag: usize) -> Option<Value> {
        let mask = match self.vectors.state.flags[flag] {
            Flag::Clear => return None,
            Flag::Mask(v) => v,
            Flag::Memory => {
                let bits = self.flag_bits(flag);
                let bits = self.fb.ins().ireduce(I16, bits);
                let bits = self.fb.ins().splat(I16X8, bits);
                let lanes = self.lanes_of([1, 2, 4, 8, 16, 32, 64, 128]);
                let bits = self.fb.ins().band(bits, lanes);
                self.fb.ins().icmp(IntCC::Equal, bits, lanes)
            }
        };
        self.vectors.state.flags[flag] = Flag::Mask(mask);
        Some(mask)
    }

    /// One bit per lane.
    fn flag_bits(&mut self, flag: usize) -> Value {
        match self.vectors.state.flags[flag] {
            Flag::Clear => self.int(0),
            Flag::Mask(v) => self.fb.ins().vhigh_bits(I32, v),
            Flag::Memory => self
                .fb
                .ins()
                .uload8(I32, flags(), self.rsp, vu(FLAGS[flag])),
        }
    }

    fn set_flag(&mut self, flag: usize, mask: Option<Value>) {
        self.vectors.state.flags[flag] = mask.map_or(Flag::Clear, Flag::Mask);
        self.vectors.state.flags_changed[flag] = true;
    }

    fn clear_flags(&mut self, flags: &[usize]) {
        for f in flags {
            self.set_flag(*f, None);
        }
    }

    /// Write back all vector registers that have changed.
    pub(super) fn flush_vectors(&mut self) {
        self.write_back(0, 32);
        let state = self.vectors.state;
        for (f, field) in FLAGS.into_iter().enumerate() {
            if state.flags_changed[f] {
                let bits = self.flag_bits(f);
                self.fb.ins().istore8(flags(), bits, self.rsp, vu(field));
            }
        }
        if state.high_changed || matches!(state.low, Low::Sums(_, true)) {
            let high = self.high_lanes();
            let middle = self.middle_lanes();
            self.set_accumulator(offset_of!(VectorUnit, acch), high);
            self.set_accumulator(offset_of!(VectorUnit, accm), middle);
        }
        if state.low_changed {
            let low = self.low_lanes();
            self.set_accumulator(offset_of!(VectorUnit, accl), low);
        }
    }

    // ------------------------------------------------------------------
    // Accumulators

    fn accumulator(&mut self, field: usize) -> Value {
        self.fb.ins().load(I16X8, flags(), self.rsp, vu(field))
    }

    fn set_accumulator(&mut self, field: usize, v: Value) {
        self.fb.ins().store(flags(), v, self.rsp, vu(field));
    }

    /// Bits 47..16 without the carries; `None`: zero.
    fn high_sums(&mut self) -> Option<Pair> {
        let pair = match self.vectors.state.high {
            High::Zero => return None,
            High::Wide(pair) => pair,
            High::Memory => {
                let high = self.accumulator(offset_of!(VectorUnit, acch));
                let middle = self.accumulator(offset_of!(VectorUnit, accm));
                let (high_wide, middle_wide) = (self.cast(I32X4, high), self.cast(I32X4, middle));
                let high_even = self.shift_left(high_wide, 16);
                let middle_odd = self.shift_right(middle_wide, 16);
                let even = self.blend(middle, high_even, 0xAA);
                let odd = self.blend(middle_odd, high, 0xAA);
                [self.cast(I32X4, even), self.cast(I32X4, odd)]
            }
        };
        self.vectors.state.high = High::Wide(pair);
        Some(pair)
    }

    /// Bits 47..16; `None`: zero.
    fn high(&mut self) -> Option<Pair> {
        let high = self.high_sums();
        let Low::Sums(low, true) = self.vectors.state.low else {
            return high;
        };
        let carries = low.map(|sums| self.shift_right(sums, 16));
        Some(match high {
            Some(high) => self.add(high, carries),
            None => carries,
        })
    }

    /// Bits 15..0, and whether they are sums with carries; `None`: zero.
    fn low_sums(&mut self) -> Option<(Pair, bool)> {
        match self.vectors.state.low {
            Low::Zero => None,
            Low::Sums(pair, carries) => Some((pair, carries)),
            Low::Lanes(_) | Low::Memory => {
                let low = self.low_lanes();
                let forms = [Form::EvenUnsigned, Form::OddUnsigned];
                Some((forms.map(|f| self.form(low, f)), false))
            }
        }
    }

    fn high_lanes(&mut self) -> Value {
        let state = &self.vectors.state;
        if matches!((state.high, state.low), (High::Memory, Low::Memory)) {
            return self.accumulator(offset_of!(VectorUnit, acch));
        }
        match self.high() {
            Some(high) => self.upper_halves(high),
            None => self.every_lane(0),
        }
    }

    fn middle_lanes(&mut self) -> Value {
        let state = &self.vectors.state;
        if matches!((state.high, state.low), (High::Memory, Low::Memory)) {
            return self.accumulator(offset_of!(VectorUnit, accm));
        }
        match self.high() {
            Some(high) => self.lower_halves(high),
            None => self.every_lane(0),
        }
    }

    fn low_lanes(&mut self) -> Value {
        match self.vectors.state.low {
            Low::Zero => self.every_lane(0),
            Low::Lanes(v) => v,
            Low::Sums(sums, _) => self.lower_halves(sums),
            Low::Memory => {
                let low = self.accumulator(offset_of!(VectorUnit, accl));
                self.vectors.state.low = Low::Lanes(low);
                low
            }
        }
    }

    fn set_accumulators(&mut self, high: High, low: Low) {
        let state = &mut self.vectors.state;
        (state.high, state.high_changed) = (high, true);
        (state.low, state.low_changed) = (low, true);
    }

    /// Set the lower bits only.
    fn set_low(&mut self, lanes: Value) {
        if let Low::Sums(_, true) = self.vectors.state.low {
            // Their carries stay.
            let high = self.high().map_or(High::Zero, High::Wide);
            self.vectors.state.high = high;
            self.vectors.state.high_changed = true;
        }
        self.vectors.state.low = Low::Lanes(lanes);
        self.vectors.state.low_changed = true;
    }

    fn add_high(&mut self, more: Pair) {
        let high = match self.high_sums() {
            Some(high) => self.add(high, more),
            None => more,
        };
        self.vectors.state.high = High::Wide(high);
        self.vectors.state.high_changed = true;
    }

    /// Add 16-bit numbers.
    fn add_low(&mut self, more: Pair) {
        self.vectors.state.low = match self.low_sums() {
            Some((low, _)) => Low::Sums(self.add(low, more), true),
            None => Low::Sums(more, false),
        };
        self.vectors.state.low_changed = true;
    }

    /// Bits 31..16, clamped to a signed number if bits 47..16 are none.
    fn clamped_middle(&mut self) -> Value {
        let Some([even, odd]) = self.high() else {
            return self.every_lane(0);
        };
        let v = self.fb.ins().snarrow(even, odd);
        self.reorder(v, [0, 4, 1, 5, 2, 6, 3, 7])
    }

    /// The same for VMULU and VMACU: 0 if it is negative, all bits set if it
    /// is not a positive signed number.
    fn unsigned_middle(&mut self) -> Value {
        let Some(high) = self.high() else {
            return self.every_lane(0);
        };
        let v = high.map(|v| {
            let (zero, max) = (self.every_wide(0), self.every_wide(0x7FFF));
            let positive = self.fb.ins().smax(v, zero);
            let above = self.fb.ins().icmp(IntCC::SignedGreaterThan, v, max);
            self.fb.ins().bor(positive, above)
        });
        self.lower_halves(v)
    }

    /// Bits 15..0, or 0 or all bits set where bits 47..16 are not a signed
    /// 16-bit number.
    fn clamped_low(&mut self) -> Value {
        let (Some(high), Some((low, _))) = (self.high(), self.low_sums()) else {
            // VMADL after VMUDL has nothing to clamp, and VMADN and VMADL
            // always have lower bits.
            return self.low_lanes();
        };
        let v = [0, 1].map(|i| {
            let (min, max) = (self.every_wide(0xFFFF_8000), self.every_wide(0x7FFF));
            let below = self.fb.ins().icmp(IntCC::SignedGreaterThan, min, high[i]);
            let above = self.fb.ins().icmp(IntCC::SignedGreaterThan, high[i], max);
            let v = self.fb.ins().bor(low[i], above);
            self.fb.ins().band_not(v, below)
        });
        self.lower_halves(v)
    }

    // ------------------------------------------------------------------
    // Computational instructions

    pub(super) fn vector(&mut self, op: u32) {
        let e = (op >> 21 & 15) as u8;
        let [vt, vs, vd] = [16, 11, 6].map(|n| (op >> n) as usize & 31);
        let f = op & 0x3F;
        match f {
            // VRNDP, VMULQ, VRNDN, VMACQ: only for video decoding.
            0x02 | 0x03 | 0x0A | 0x0B => {
                self.flush_vectors();
                let zero = self.int(0);
                self.call_stub(self.env.stubs.vector, op, zero, zero);
                let state = &mut self.vectors.state;
                state.regs_changed = 0;
                state.flags_changed = [false; 5];
                state.regs[vd] = None;
                (state.high, state.high_changed) = (High::Memory, false);
                (state.low, state.low_changed) = (Low::Memory, false);
                return;
            }
            0x1D => {
                let v = match e {
                    8 => self.high_lanes(),
                    9 => self.middle_lanes(),
                    10 => self.low_lanes(),
                    _ => self.every_lane(0),
                };
                return self.set_vector(vd, v);
            }
            0x37 | 0x3F => return, // VNOP, VNULL
            _ => {}
        }
        let whole = self.vector_register(vt);
        let t = self.form(whole, Form::Select(e));
        if matches!(f, 0x30..=0x36) {
            let v = self.single_lane(op, whole, t);
            self.set_low(t);
            return self.set_vector(vd, v);
        }
        let s = self.vector_register(vs);
        let v = match f {
            0x00..=0x0F => self.multiply(f, s, t),
            0x10 => self.vadd(s, t),
            0x11 => self.vsub(s, t),
            0x13 => self.vabs(s, t),
            0x24 => self.vcl(s, t),
            0x25 => self.vch(s, t),
            0x26 => self.vcr(s, t),
            _ => {
                let low = self.low_result(f, s, t);
                self.set_low(low);
                if matches!(f, 0x14 | 0x15 | 0x20..=0x23 | 0x27..=0x2D) {
                    low
                } else {
                    self.every_lane(0)
                }
            }
        };
        self.set_vector(vd, v);
    }

    /// Products of signed lanes.
    fn signed_products(&mut self, s: Value, t: Value) -> Pair {
        // Multiplies lanes and adds the results of neighbours, one of which
        // is zero.
        [Form::EvenUnsigned, Form::OddHigh].map(|form| {
            let t = self.form(t, form);
            let t = self.cast(I16X8, t);
            let (a, b) = (self.fb.ins().swiden_low(s), self.fb.ins().swiden_low(t));
            let low = self.fb.ins().imul(a, b);
            let (a, b) = (self.fb.ins().swiden_high(s), self.fb.ins().swiden_high(t));
            let high = self.fb.ins().imul(a, b);
            self.fb.ins().iadd_pairwise(low, high)
        })
    }

    /// Products of signed and unsigned lanes.
    fn mixed_products(&mut self, signed: Value, unsigned: Value) -> Pair {
        [
            (Form::EvenSigned, Form::EvenUnsigned),
            (Form::OddSigned, Form::OddUnsigned),
        ]
        .map(|(a, b)| {
            let (a, b) = (self.form(signed, a), self.form(unsigned, b));
            self.fb.ins().imul(a, b)
        })
    }

    fn unsigned_products(&mut self, s: Value, t: Value) -> Pair {
        [Form::EvenUnsigned, Form::OddUnsigned].map(|form| {
            let (a, b) = (self.form(s, form), self.form(t, form));
            self.fb.ins().imul(a, b)
        })
    }

    /// Lower halves of 32-bit numbers, as 32-bit numbers.
    fn low_parts(&mut self, v: Pair) -> Pair {
        v.map(|v| {
            let mask = self.every_wide(0xFFFF);
            self.fb.ins().band(v, mask)
        })
    }

    /// VMULF, VMULU, VMUDL, VMUDM, VMUDN, VMUDH and the same with VMAC and
    /// VMAD, which add to the accumulators.
    fn multiply(&mut self, f: u32, s: Value, t: Value) -> Value {
        match f {
            0x00 | 0x01 => {
                // 2 * s * t + 0x8000
                let p = self.signed_products(s, t);
                let high = p.map(|p| {
                    let half = self.every_wide(0x4000);
                    let p = self.fb.ins().iadd(p, half);
                    self.shift_right_signed(p, 15)
                });
                let low = p.map(|p| {
                    let half = self.every_wide(0x8000);
                    let p = self.shift_left(p, 1);
                    self.fb.ins().iadd(p, half)
                });
                let low = self.low_parts(low);
                self.set_accumulators(High::Wide(high), Low::Sums(low, false));
            }
            0x04 => {
                let p = self.unsigned_products(s, t);
                let low = p.map(|p| self.shift_right(p, 16));
                self.set_accumulators(High::Zero, Low::Sums(low, false));
                return self.low_lanes();
            }
            0x05 | 0x06 => {
                let p = if f == 0x05 {
                    self.mixed_products(s, t)
                } else {
                    self.mixed_products(t, s)
                };
                let high = p.map(|p| self.shift_right_signed(p, 16));
                let low = self.fb.ins().imul(s, t);
                self.set_accumulators(High::Wide(high), Low::Lanes(low));
                return if f == 0x05 { self.upper_halves(p) } else { low };
            }
            0x07 => {
                let p = self.signed_products(s, t);
                self.set_accumulators(High::Wide(p), Low::Zero);
            }
            0x08 | 0x09 => {
                let p = self.signed_products(s, t);
                let high = p.map(|p| self.shift_right_signed(p, 15));
                let low = p.map(|p| self.shift_left(p, 1));
                let low = self.low_parts(low);
                self.add_high(high);
                self.add_low(low);
            }
            0x0C => {
                let p = self.unsigned_products(s, t);
                let low = p.map(|p| self.shift_right(p, 16));
                self.add_low(low);
            }
            0x0D | 0x0E => {
                let p = if f == 0x0D {
                    self.mixed_products(s, t)
                } else {
                    self.mixed_products(t, s)
                };
                let high = p.map(|p| self.shift_right_signed(p, 16));
                let low = self.low_parts(p);
                self.add_high(high);
                self.add_low(low);
            }
            _ => {
                let p = self.signed_products(s, t);
                self.add_high(p);
            }
        }
        match f {
            0x01 | 0x09 => self.unsigned_middle(),
            0x0C | 0x0E => self.clamped_low(),
            _ => self.clamped_middle(),
        }
    }

    fn vadd(&mut self, s: Value, t: Value) -> Value {
        let sum = self.fb.ins().iadd(s, t);
        let (low, v) = match self.flag(COL) {
            None => (sum, self.fb.ins().sadd_sat(s, t)),
            Some(carry) => {
                // The carry cannot saturate the smaller one, unless both are
                // as large as can be.
                let min = self.fb.ins().smin(s, t);
                let max = self.fb.ins().smax(s, t);
                let min = self.fb.ins().ssub_sat(min, carry);
                let v = self.fb.ins().sadd_sat(min, max);
                (self.fb.ins().isub(sum, carry), v)
            }
        };
        self.set_low(low);
        self.clear_flags(&[COL, COH]);
        v
    }

    fn vsub(&mut self, s: Value, t: Value) -> Value {
        let (low, v) = match self.flag(COL) {
            None => (self.fb.ins().isub(s, t), self.fb.ins().ssub_sat(s, t)),
            Some(borrow) => {
                let sum = self.fb.ins().isub(t, borrow);
                let clamped = self.fb.ins().ssub_sat(t, borrow);
                // Where the sum is 32768, one is missing.
                let missing = self.fb.ins().icmp(IntCC::SignedGreaterThan, clamped, sum);
                let v = self.fb.ins().ssub_sat(s, clamped);
                let v = self.fb.ins().sadd_sat(v, missing);
                (self.fb.ins().isub(s, sum), v)
            }
        };
        self.set_low(low);
        self.clear_flags(&[COL, COH]);
        v
    }

    fn vabs(&mut self, s: Value, t: Value) -> Value {
        let zero = self.every_lane(0);
        let nothing = self.fb.ins().icmp(IntCC::Equal, s, zero);
        let negative = self.negative(s);
        let v = self.fb.ins().band_not(t, nothing);
        let v = self.fb.ins().bxor(v, negative);
        let low = self.fb.ins().isub(v, negative);
        self.set_low(low);
        self.fb.ins().ssub_sat(v, negative)
    }

    /// Instructions that only set the lower bits of the accumulators (and
    /// flags).
    fn low_result(&mut self, f: u32, s: Value, t: Value) -> Value {
        match f {
            0x14 => {
                let v = self.fb.ins().iadd(s, t);
                let carry = self.fb.ins().icmp(IntCC::UnsignedLessThan, v, s);
                self.set_flag(COL, Some(carry));
                self.set_flag(COH, None);
                v
            }
            0x15 => {
                let borrow = self.fb.ins().icmp(IntCC::UnsignedLessThan, s, t);
                let different = self.fb.ins().icmp(IntCC::NotEqual, s, t);
                self.set_flag(COL, Some(borrow));
                self.set_flag(COH, Some(different));
                self.fb.ins().isub(s, t)
            }
            0x20..=0x23 => {
                let condition = self.condition(f, s, t);
                self.set_flag(CCL, Some(condition));
                self.clear_flags(&[CCH, COL, COH]);
                self.fb.ins().bitselect(condition, s, t)
            }
            0x27 => {
                let v = match self.flag(CCL) {
                    Some(mask) => self.fb.ins().bitselect(mask, s, t),
                    None => t,
                };
                self.clear_flags(&[COL, COH]);
                v
            }
            0x28..=0x2D => {
                let v = match f & !1 {
                    0x28 => self.fb.ins().band(s, t),
                    0x2A => self.fb.ins().bor(s, t),
                    _ => self.fb.ins().bxor(s, t),
                };
                if f & 1 != 0 {
                    self.fb.ins().bnot(v)
                } else {
                    v
                }
            }
            // Opcodes that behave like VZERO.
            _ => self.fb.ins().iadd(s, t),
        }
    }

    /// Condition of VLT, VEQ, VNE and VGE.
    fn condition(&mut self, f: u32, s: Value, t: Value) -> Value {
        let equal = self.fb.ins().icmp(IntCC::Equal, s, t);
        match f {
            0x21 => match self.flag(COH) {
                Some(high) => self.fb.ins().band_not(equal, high),
                None => equal,
            },
            0x22 => {
                let different = self.fb.ins().icmp(IntCC::NotEqual, s, t);
                match self.flag(COH) {
                    Some(high) => self.fb.ins().bor(different, high),
                    None => different,
                }
            }
            _ => {
                let both = match (self.flag(COL), self.flag(COH)) {
                    (Some(low), Some(high)) => Some(self.fb.ins().band(low, high)),
                    _ => None,
                };
                let (cc, equal) = match (f, both) {
                    (0x20, None) => (IntCC::SignedLessThan, None),
                    (0x20, Some(both)) => {
                        let equal = self.fb.ins().band(equal, both);
                        (IntCC::SignedLessThan, Some(equal))
                    }
                    (_, None) => (IntCC::SignedGreaterThan, Some(equal)),
                    (_, Some(both)) => {
                        let equal = self.fb.ins().band_not(equal, both);
                        (IntCC::SignedGreaterThan, Some(equal))
                    }
                };
                let v = self.fb.ins().icmp(cc, s, t);
                match equal {
                    Some(equal) => self.fb.ins().bor(v, equal),
                    None => v,
                }
            }
        }
    }

    /// `yes` where `mask` is set, else `no`.
    fn select(&mut self, mask: Value, yes: Value, no: Value) -> Value {
        self.fb.ins().bitselect(mask, yes, no)
    }

    fn vch(&mut self, s: Value, t: Value) -> Value {
        let (zero, ones) = (self.every_lane(0), self.every_lane(0xFFFF));
        // Where the signs differ, s is compared with -t.
        let x = self.fb.ins().bxor(s, t);
        let differ = self.negative(x);
        let x = self.fb.ins().bxor(t, differ);
        let limit = self.fb.ins().isub(x, differ);
        let rest = self.fb.ins().isub(s, limit);
        let none = self.fb.ins().icmp(IntCC::Equal, rest, zero);
        let above = self.fb.ins().icmp(IntCC::SignedGreaterThan, rest, zero);
        let not_above = self.fb.ins().bnot(above);
        let not_below = self.fb.ins().bor(above, none);
        let negative = self.negative(t);
        let low = self.select(differ, not_above, negative);
        let high = self.select(differ, negative, not_below);
        let clamp = self.select(differ, not_above, not_below);
        let v = self.select(clamp, limit, s);
        let minus_one = self.fb.ins().icmp(IntCC::Equal, rest, ones);
        let extension = self.fb.ins().band(minus_one, differ);
        let equal = self.fb.ins().bor(none, extension);
        let unequal = self.fb.ins().bnot(equal);
        self.set_flag(CCL, Some(low));
        self.set_flag(CCH, Some(high));
        self.set_flag(COL, Some(differ));
        self.set_flag(COH, Some(unequal));
        self.set_flag(CE, Some(extension));
        self.set_low(v);
        v
    }

    fn vcr(&mut self, s: Value, t: Value) -> Value {
        // Where the signs differ, s is compared with !t.
        let x = self.fb.ins().bxor(s, t);
        let differ = self.negative(x);
        let limit = self.fb.ins().bxor(t, differ);
        let cc = IntCC::SignedLessThanOrEqual;
        let not_above = self.fb.ins().icmp(cc, s, limit);
        let not_below = self.fb.ins().icmp(cc, limit, s);
        let negative = self.negative(t);
        let low = self.select(differ, not_above, negative);
        let high = self.select(differ, negative, not_below);
        let clamp = self.select(differ, not_above, not_below);
        let v = self.select(clamp, limit, s);
        self.set_flag(CCL, Some(low));
        self.set_flag(CCH, Some(high));
        self.clear_flags(&[COL, COH, CE]);
        self.set_low(v);
        v
    }

    fn vcl(&mut self, s: Value, t: Value) -> Value {
        let zero = self.every_lane(0);
        let [high, low, above, below, extension] =
            [COH, COL, CCH, CCL, CE].map(|f| self.flag(f).unwrap_or(zero));
        // Where VCO is set, s is compared with -t.
        let x = self.fb.ins().bxor(t, low);
        let limit = self.fb.ins().isub(x, low);
        let sum = self.fb.ins().iadd(s, t);
        let none = self.fb.ins().icmp(IntCC::Equal, sum, zero);
        let cc = IntCC::UnsignedGreaterThanOrEqual;
        let no_carry = self.fb.ins().icmp(cc, sum, s);
        let either = self.fb.ins().bor(none, no_carry);
        let both = self.fb.ins().band(none, no_carry);
        let new_below = self.select(extension, either, both);
        let new_above = self.fb.ins().icmp(cc, s, t);
        // Lanes that were unequal keep their result.
        let keep = self.fb.ins().bor(high, low);
        let new_above = self.select(keep, above, new_above);
        let change = self.fb.ins().band_not(low, high);
        let new_below = self.select(change, new_below, below);
        let clamp = self.select(low, new_below, new_above);
        let v = self.select(clamp, limit, s);
        self.set_flag(CCL, Some(new_below));
        self.set_flag(CCH, Some(new_above));
        self.clear_flags(&[COL, COH, CE]);
        self.set_low(v);
        v
    }

    /// VMOV and the divide unit's instructions, which set one lane of a
    /// register; `whole` is `vt`, `t` the selected lanes.
    fn single_lane(&mut self, op: u32, whole: Value, t: Value) -> Value {
        let (element, lane) = ((op >> 21 & 7) as u8, (op >> 11 & 7) as u8);
        let old = self.vector_register((op >> 6) as usize & 31);
        let v = match op & 0x3F {
            0x33 => return self.blend(old, t, 1 << lane),
            0x32 | 0x36 => {
                let input = self.fb.ins().extractlane(whole, element);
                let one = self.fb.ins().iconst(I8, 1);
                let (to, double) = (
                    vu(offset_of!(VectorUnit, divin)),
                    vu(offset_of!(VectorUnit, divdp)),
                );
                self.fb.ins().store(flags(), input, self.rsp, to);
                self.fb.ins().store(flags(), one, self.rsp, double);
                let from = vu(offset_of!(VectorUnit, divout));
                self.fb.ins().load(I16, flags(), self.rsp, from)
            }
            _ => {
                let input = self.fb.ins().extractlane(whole, element);
                let input = self.fb.ins().uextend(I32, input);
                let v = self.call_helper(divide, op, input);
                self.fb.ins().ireduce(I16, v)
            }
        };
        self.fb.ins().insertlane(old, v, lane)
    }

    // ------------------------------------------------------------------
    // Moves, loads and stores

    /// MFC2, CFC2, MTC2 and CTC2.
    pub(super) fn vector_move(&mut self, op: u32) {
        let (r, vs) = ((op >> 16) as usize & 31, (op >> 11) as usize & 31);
        let e = (op >> 7 & 15) as u8;
        // A pair of flags for CFC2 and CTC2.
        let (high, low) = match vs & 3 {
            0 => (Some(COH), COL),
            1 => (Some(CCH), CCL),
            _ => (None, CE),
        };
        match op >> 21 & 15 {
            0x00 => {
                let v = self.vector_register(vs);
                let mut half = self.fb.ins().extractlane(v, e / 2);
                if e & 1 != 0 {
                    let next = self.fb.ins().extractlane(v, e.div_ceil(2) & 7);
                    let high = self.fb.ins().ishl_imm_s(half, 8);
                    let low = self.fb.ins().ushr_imm_s(next, 8);
                    half = self.fb.ins().bor(high, low);
                }
                let v = self.fb.ins().sextend(I32, half);
                self.set(r, v);
            }
            0x02 => {
                let mut v = self.flag_bits(low);
                if let Some(high) = high {
                    let high = self.flag_bits(high);
                    let high = self.fb.ins().ishl_imm_s(high, 24);
                    let high = self.fb.ins().sshr_imm_s(high, 16);
                    v = self.fb.ins().bor(v, high);
                }
                self.set(r, v);
            }
            0x04 => {
                let (old, v) = (self.vector_register(vs), self.get(r));
                let new = if e & 1 == 0 {
                    let v = self.fb.ins().ireduce(I16, v);
                    self.fb.ins().insertlane(old, v, e / 2)
                } else {
                    let bytes = self.cast(I8X16, old);
                    let first = self.fb.ins().ushr_imm_s(v, 8);
                    let first = self.fb.ins().ireduce(I8, first);
                    let mut bytes = self.fb.ins().insertlane(bytes, first, e ^ 1);
                    if e != 15 {
                        let second = self.fb.ins().ireduce(I8, v);
                        bytes = self.fb.ins().insertlane(bytes, second, (e + 1) ^ 1);
                    }
                    self.cast(I16X8, bytes)
                };
                self.set_vector(vs, new);
            }
            0x06 => {
                let v = self.get(r);
                let mut bits = v;
                for flag in [Some(low), high].into_iter().flatten() {
                    let to = vu(FLAGS[flag]);
                    self.fb.ins().istore8(flags(), bits, self.rsp, to);
                    self.vectors.state.flags[flag] = Flag::Memory;
                    self.vectors.state.flags_changed[flag] = false;
                    bits = self.fb.ins().ushr_imm_s(v, 8);
                }
            }
            _ => {}
        }
    }

    /// Address of a vector load or store.
    fn vector_address(&mut self, op: u32) -> (Address, Value) {
        let offset = ((op as i32) << 25 >> 25) * scale(op >> 11 & 31);
        let base = (op >> 21) as usize & 31;
        (self.address(base, offset), self.get(base))
    }

    pub(super) fn vector_load(&mut self, op: u32) {
        let (kind, vt, e) = (op >> 11 & 31, (op >> 16) as usize & 31, op >> 7 & 15);
        if kind > 0x0B || kind == 0x0A {
            return; // does not exist
        }
        let (address, base) = self.vector_address(op);
        if kind == 0x0B {
            // LTV loads lanes of eight registers.
            self.write_back(vt & !7, 8);
            let zero = self.int(0);
            self.call_stub(self.env.stubs.vector_load, op, base, zero);
            for r in vt & !7..(vt & !7) + 8 {
                self.vectors.state.regs[r] = None;
                self.vectors.state.regs_changed &= !(1 << r);
            }
            return;
        }
        // The way for all odd cases: the interpreter does it.
        let rarely = |t: &mut Self| {
            t.write_back(vt, 1);
            let zero = t.int(0);
            t.call_stub(t.env.stubs.vector_load, op, base, zero);
            Some(t.fb.ins().load(I16X8, flags(), t.rsp, register(vt)))
        };
        let v = match kind {
            0x00..=0x03 if e + (1 << kind) <= 16 => {
                let old = self.vector_register(vt);
                let bytes = self.bytes(address, 1 << kind, false);
                self.access(
                    bytes,
                    Some(I16X8),
                    |t, base, offset| Some(t.load_part(old, e as u8, 1 << kind, base, offset)),
                    rarely,
                )
            }
            0x04 if e == 0 => {
                let bytes = self.bytes(address, 16, true);
                self.access(
                    bytes,
                    Some(I16X8),
                    |t, base, offset| {
                        let v = t.fb.ins().load(I8X16, dmem_flags(), base, offset);
                        Some(t.shuffle(v, v, SWAP))
                    },
                    rarely,
                )
            }
            0x06 | 0x07 if e == 0 => {
                let bytes = self.bytes(address, 8, true);
                self.access(
                    bytes,
                    Some(I16X8),
                    |t, base, offset| {
                        let v = t.fb.ins().load(I64, dmem_flags(), base, offset);
                        let v = t.fb.ins().scalar_to_vector(I64X2, v);
                        let v = t.cast(I8X16, v);
                        let v = t.fb.ins().uwiden_low(v);
                        Some(t.shift_left(v, if kind == 0x06 { 8 } else { 7 }))
                    },
                    rarely,
                )
            }
            _ => rarely(self),
        };
        if let Some(v) = v {
            self.set_vector(vt, v);
        }
    }

    /// LBV, LSV, LLV and LDV: `size` bytes from byte `e` of `old` on.
    fn load_part(&mut self, old: Value, e: u8, size: u8, base: Value, offset: i32) -> Value {
        let ty = Type::int(8 * u16::from(size)).expect("a power of two");
        let v = self.fb.ins().load(ty, dmem_flags(), base, offset);
        match (size, e & 1) {
            (1, _) => {
                let bytes = self.cast(I8X16, old);
                let bytes = self.fb.ins().insertlane(bytes, v, e ^ 1);
                return self.cast(I16X8, bytes);
            }
            (2, 0) => {
                let v = self.fb.ins().bswap(v);
                return self.fb.ins().insertlane(old, v, e / 2);
            }
            _ => {}
        }
        let v = match size {
            8 => self.fb.ins().scalar_to_vector(I64X2, v),
            4 => self.fb.ins().scalar_to_vector(I32X4, v),
            _ => {
                let v = self.fb.ins().uextend(I32, v);
                self.fb.ins().scalar_to_vector(I32X4, v)
            }
        };
        // Byte n of a register, counted as the RSP does, is byte n ^ 1 here.
        let loaded = |i: u8| Some(i ^ 1).filter(|n| (e..e + size).contains(n));
        let bytes = std::array::from_fn(|i| loaded(i as u8).map_or(0, |n| n - e));
        let v = self.shuffle(v, v, bytes);
        let bytes = std::array::from_fn(|i| i as u8 + loaded(i as u8).map_or(0, |_| 16));
        self.shuffle(old, v, bytes)
    }

    pub(super) fn vector_store(&mut self, op: u32) {
        let (kind, vt, e) = (op >> 11 & 31, (op >> 16) as usize & 31, op >> 7 & 15);
        if kind > 0x0B {
            return; // does not exist
        }
        let (address, base) = self.vector_address(op);
        let rarely = |t: &mut Self| {
            if kind == 0x0B {
                // STV stores lanes of eight registers.
                t.write_back(vt & !7, 8);
            } else {
                t.write_back(vt, 1);
            }
            let zero = t.int(0);
            t.call_stub(t.env.stubs.vector_store, op, base, zero);
            None
        };
        match kind {
            0x00..=0x03 => {
                let v = self.vector_register(vt);
                let bytes = self.bytes(address, 1 << kind, false);
                self.access(
                    bytes,
                    None,
                    |t, base, offset| {
                        t.store_part(v, e as u8, 1 << kind, base, offset);
                        None
                    },
                    rarely,
                );
            }
            0x04 if e == 0 => {
                let v = self.vector_register(vt);
                let bytes = self.bytes(address, 16, true);
                self.access(
                    bytes,
                    None,
                    |t, base, offset| {
                        let v = t.shuffle(v, v, SWAP);
                        t.fb.ins().store(dmem_flags(), v, base, offset);
                        None
                    },
                    rarely,
                );
            }
            0x06 | 0x07 if e == 0 => {
                let v = self.vector_register(vt);
                let bytes = self.bytes(address, 8, false);
                self.access(
                    bytes,
                    None,
                    |t, base, offset| {
                        let mut v = t.shift_right(v, if kind == 0x06 { 8 } else { 7 });
                        if kind == 0x07 {
                            let mask = t.every_lane(0xFF);
                            v = t.fb.ins().band(v, mask);
                        }
                        let v = t.fb.ins().unarrow(v, v);
                        let v = t.cast(I64X2, v);
                        let v = t.fb.ins().extractlane(v, 0);
                        t.fb.ins().store(dmem_flags(), v, base, offset);
                        None
                    },
                    rarely,
                );
            }
            _ => {
                rarely(self);
            }
        }
    }

    /// SBV, SSV, SLV and SDV: `size` bytes from byte `e` of `v` on, which go
    /// on with the first byte after the last one.
    fn store_part(&mut self, v: Value, e: u8, size: u8, base: Value, offset: i32) {
        let v = match (size, e & 1) {
            (1, _) => {
                let v = self.cast(I8X16, v);
                self.fb.ins().extractlane(v, e ^ 1)
            }
            (2, 0) => {
                let v = self.fb.ins().extractlane(v, e / 2);
                self.fb.ins().bswap(v)
            }
            _ => {
                let bytes = std::array::from_fn(|i| (e + i as u8) & 15 ^ 1);
                let v = self.shuffle(v, v, bytes);
                let ty = match size {
                    8 => I64X2,
                    4 => I32X4,
                    _ => I16X8,
                };
                let v = self.cast(ty, v);
                self.fb.ins().extractlane(v, 0)
            }
        };
        self.fb.ins().store(dmem_flags(), v, base, offset);
    }
}
