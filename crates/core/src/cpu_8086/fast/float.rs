//! Floating point and MMX instructions
//!
//! The common x87 instructions are tried with the host's floating point
//! first ([`crate::x87::host`]) and then with the integer arithmetic of
//! [`crate::x87`]. `step` always takes the second way, so that it stays the
//! reference.

use super::decode::Decoded;
use super::*;
use crate::cpu_8086::{k6, mmx::operate};
use crate::x87::host::{ADD, DIV, DIVR, MUL, SUB, SUBR};
use crate::x87::{Access, Layout, Outcome, MAX_OPERAND, X87};

/// For the operands here the layout makes no difference
const LAYOUT: Layout = Layout {
    op32: true,
    protected: true,
};

/// Choose a handler by the arithmetic operation in the opcode
macro_rules! arithmetic {
    ($op:expr, $f:ident $(, $c:tt)*) => {
        match $op {
            ADD => Cpu8086::<M>::$f::<ADD $(, $c)*>,
            MUL => Cpu8086::<M>::$f::<MUL $(, $c)*>,
            SUB => Cpu8086::<M>::$f::<SUB $(, $c)*>,
            SUBR => Cpu8086::<M>::$f::<SUBR $(, $c)*>,
            DIV => Cpu8086::<M>::$f::<DIV $(, $c)*>,
            _ => Cpu8086::<M>::$f::<DIVR $(, $c)*>,
        }
    };
}

/// Choose the MMX handler for the opcode
macro_rules! mmx_operations {
    ($opcode:expr, $register:expr, $($op:literal)*) => {
        match ($opcode, $register) {
            $(
                ($op, true) => Cpu8086::<M>::mmx_registers::<$op>,
                ($op, false) => Cpu8086::<M>::mmx_memory::<$op>,
            )*
            _ => unreachable!("not an MMX operation"),
        }
    };
}

/// Choose the 3DNow! handler for the last byte of the instruction
macro_rules! now_operations {
    ($opcode:expr, $register:expr, $($op:literal)*) => {
        match ($opcode, $register) {
            $(
                ($op, true) => Some(Cpu8086::<M>::now_registers::<$op>),
                ($op, false) => Some(Cpu8086::<M>::now_memory::<$op>),
            )*
            _ => None,
        }
    };
}

/// A number of W bytes in memory. The formats do not have the same limits, so
/// denormals of single precision are left out.
#[inline(always)]
fn to_double<const W: u32>(bits: u64) -> Option<f64> {
    if W == 8 {
        return Some(f64::from_bits(bits));
    }
    let v = f32::from_bits(bits as u32);
    (v.is_normal() || v == 0.0).then_some(v as f64)
}

impl<M: Memory8086> Cpu8086<M> {
    /// Handler for an ESC instruction
    pub(super) fn decode_esc(&self, opcode: u8, modrm: u8, op: &mut Op) -> Decoded<M> {
        if modrm >= 0xC0 && self.model.supports_p6_instructions() && X87::is_p6(opcode, modrm) {
            return self.by_step(false);
        }
        op.imm = (opcode as u32 & 7) << 8 | modrm as u32;
        let (reg, i) = (op.reg, op.rm);
        let handler: Handler<M> = if modrm >= 0xC0 {
            // Whether FNINIT and the like
            op.scale = X87::is_control(opcode, modrm) as u8;
            match (opcode, reg) {
                (0xD8, 2) => Self::fcom_reg::<0>,
                (0xD8, 3) => Self::fcom_reg::<1>,
                (0xD8, _) => arithmetic!(reg, float_reg, false, false),
                (0xDC, 0 | 1 | 4..=7) => arithmetic!(reg, float_reg, true, false),
                (0xDE, 0 | 1 | 4..=7) => arithmetic!(reg, float_reg, true, true),
                (0xDE, 3) if i == 1 => Self::fcom_reg::<2>,
                (0xDA, 5) if i == 1 => Self::fcom_reg::<2>,
                (0xDD, 4) => Self::fcom_reg::<0>,
                (0xDD, 5) => Self::fcom_reg::<1>,
                (0xD9, 0) => Self::fld_reg,
                (0xD9, 1) => Self::fxch,
                (0xDD, 2) => Self::fst_reg::<false>,
                (0xDD, 3) => Self::fst_reg::<true>,
                (0xD9, 4..=7) => match modrm {
                    0xE0 => Self::float_sign::<false>,
                    0xE1 => Self::float_sign::<true>,
                    0xE4 => Self::ftst,
                    0xE8 => Self::float_constant::<1>,
                    0xEE => Self::float_constant::<0>,
                    0xFA => Self::fsqrt,
                    0xFC => Self::frndint,
                    _ => Self::esc_reg,
                },
                (0xDF, 4) if i == 0 => Self::fnstsw_ax,
                _ => Self::esc_reg,
            }
        } else {
            match (opcode, reg) {
                (0xD8, 2) => Self::fcom_mem::<4, 0>,
                (0xD8, 3) => Self::fcom_mem::<4, 1>,
                (0xD8, _) => arithmetic!(reg, float_mem, 4),
                (0xDC, 2) => Self::fcom_mem::<8, 0>,
                (0xDC, 3) => Self::fcom_mem::<8, 1>,
                (0xDC, _) => arithmetic!(reg, float_mem, 8),
                (0xD9, 0) => Self::fld_mem::<4>,
                (0xDD, 0) => Self::fld_mem::<8>,
                (0xD9, 2) => Self::fst_mem::<4, false>,
                (0xD9, 3) => Self::fst_mem::<4, true>,
                (0xDD, 2) => Self::fst_mem::<8, false>,
                (0xDD, 3) => Self::fst_mem::<8, true>,
                (0xDF, 0) => Self::fild::<2>,
                (0xDB, 0) => Self::fild::<4>,
                (0xDF, 5) => Self::fild::<8>,
                (0xDF, 2) => Self::fist::<2, false>,
                (0xDF, 3) => Self::fist::<2, true>,
                (0xDB, 2) => Self::fist::<4, false>,
                (0xDB, 3) => Self::fist::<4, true>,
                (0xDF, 7) => Self::fist::<8, true>,
                (0xDA, _) => Self::esc_load::<4>,
                (0xDE, _) => Self::esc_load::<2>,
                (0xD9, 5) => Self::esc_load::<2>,
                (0xD9, 7) => Self::fnstcw,
                (0xDD, 7) => Self::esc_store::<2>,
                _ => match X87::memory_access(opcode, modrm, LAYOUT) {
                    // 80-bit numbers, BCD, whole states and undefined opcodes
                    Access::Load(10) if opcode == 0xDB => Self::fld_extended,
                    Access::Store(10) if opcode == 0xDB => Self::fstp_extended,
                    _ => return self.by_step(false),
                },
            }
        };
        self.by_handler(handler, Self::esc_cycles(opcode, modrm) as u16)
    }

    #[inline(always)]
    fn fpu_usable(&self) -> bool {
        self.fast.fpu && !self.fpu.exception_pending()
    }

    /// Remember the address of an instruction that is not a control
    /// instruction
    #[inline(always)]
    fn note_float(&mut self, op: &Op) {
        let ip = self.ip.wrapping_add(op.at as u32);
        self.fpu.note_instruction(op.imm as u16, (self.cs, ip));
    }

    #[inline(always)]
    fn note_float_mem(&mut self, op: &Op, at: Place) {
        self.note_float(op);
        self.fpu
            .note_operand((self.seg_value(at.segment), at.offset));
    }

    /// The opcode and ModR/M byte of an instruction
    #[inline(always)]
    fn esc_bytes(op: &Op) -> (u8, u8) {
        (0xD8 | (op.imm >> 8) as u8, op.imm as u8)
    }

    /// WAIT
    pub(super) fn wait(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        self.fpu_error_told = false;
        NEXT
    }

    // ------------------------------------------------------------------
    // Any x87 instruction, with the integer arithmetic
    // ------------------------------------------------------------------

    pub(super) fn esc_reg(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let (opcode, modrm) = Self::esc_bytes(op);
        match self.fpu.execute_register(opcode, modrm) {
            Outcome::Done => {}
            Outcome::StatusToAx(v) => self.set_reg::<2>(0, v as u32),
            // Nothing was changed
            Outcome::Invalid => return self.slow_inline(op),
        }
        if op.scale == 0 {
            self.note_float(op);
        }
        NEXT
    }

    fn esc_load<const W: u32>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let at = self.address(op);
        let v = get!(self.load_number::<W>(at));
        self.finish_load(op, at, v)
    }

    #[inline(always)]
    fn load_number<const W: u32>(&mut self, at: Place) -> Option<u64> {
        if W == 8 {
            self.load_qword(at)
        } else {
            self.load::<W>(at).map(|v| v as u64)
        }
    }

    #[inline(always)]
    fn store_number<const W: u32>(&mut self, at: Place, v: u64) -> Flow {
        if W == 8 {
            self.store_qword(at, v)
        } else {
            self.store::<W>(at, v as u32)
        }
    }

    #[inline(never)]
    fn finish_load(&mut self, op: &Op, at: Place, v: u64) -> Flow {
        let (opcode, modrm) = Self::esc_bytes(op);
        self.fpu.load(opcode, modrm, &v.to_le_bytes(), LAYOUT);
        if !X87::is_control(opcode, modrm) {
            self.note_float_mem(op, at);
        }
        NEXT
    }

    #[inline(never)]
    fn esc_store<const W: u32>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let at = self.address(op);
        let (opcode, modrm) = Self::esc_bytes(op);
        let mut after = self.fpu.clone();
        let mut data = [0; MAX_OPERAND];
        let mut flow = NEXT;
        if after.store(opcode, modrm, &mut data, LAYOUT) {
            let v = u64::from_le_bytes(data[..8].try_into().unwrap());
            flow = put!(self.store_number::<W>(at, v));
        }
        self.fpu = after;
        if !X87::is_control(opcode, modrm) {
            self.note_float_mem(op, at);
        }
        flow
    }

    /// FLD m80
    fn fld_extended(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let at = self.address(op);
        let high = get!(self.load::<2>(at.plus(8)));
        let low = get!(self.load_qword(at));
        let mut data = [0; 10];
        data[..8].copy_from_slice(&low.to_le_bytes());
        data[8..].copy_from_slice(&(high as u16).to_le_bytes());
        let (opcode, modrm) = Self::esc_bytes(op);
        self.fpu.load(opcode, modrm, &data, LAYOUT);
        self.note_float_mem(op, at);
        NEXT
    }

    /// FSTP m80
    fn fstp_extended(&mut self, op: &Op) -> Flow {
        let at = self.address(op);
        if !self.fpu_usable() || !self.may_write::<2>(at.plus(8)) {
            return self.slow_inline(op);
        }
        let (opcode, modrm) = Self::esc_bytes(op);
        let mut after = self.fpu.clone();
        let mut data = [0; MAX_OPERAND];
        let mut flow = NEXT;
        if after.store(opcode, modrm, &mut data, LAYOUT) {
            let low = u64::from_le_bytes(data[..8].try_into().unwrap());
            let high = u16::from_le_bytes([data[8], data[9]]);
            flow = put!(self.store_qword(at, low));
            flow = flow.max(self.store::<2>(at.plus(8), high as u32));
        }
        self.fpu = after;
        self.note_float_mem(op, at);
        flow
    }

    // ------------------------------------------------------------------
    // Common instructions, with the floating point of the host
    // ------------------------------------------------------------------

    fn fld_mem<const W: u32>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let at = self.address(op);
        let bits = get!(self.load_number::<W>(at));
        if !to_double::<W>(bits).is_some_and(|v| self.fpu.push_f64(v)) {
            return self.finish_load(op, at, bits);
        }
        self.note_float_mem(op, at);
        NEXT
    }

    fn fild<const W: u32>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let at = self.address(op);
        let bits = get!(self.load_number::<W>(at));
        let v = match W {
            2 => bits as i16 as i64,
            4 => bits as i32 as i64,
            _ => bits as i64,
        };
        if !self.fpu.push_integer(v) {
            return self.finish_load(op, at, bits);
        }
        self.note_float_mem(op, at);
        NEXT
    }

    fn float_mem<const OP: u8, const W: u32>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let at = self.address(op);
        let bits = get!(self.load_number::<W>(at));
        if !to_double::<W>(bits).is_some_and(|v| self.fpu.arithmetic_f64::<OP>(v)) {
            return self.finish_load(op, at, bits);
        }
        self.note_float_mem(op, at);
        NEXT
    }

    fn fcom_mem<const W: u32, const POPS: u8>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let at = self.address(op);
        let bits = get!(self.load_number::<W>(at));
        if !to_double::<W>(bits).is_some_and(|v| self.fpu.compare_f64(v, POPS)) {
            return self.finish_load(op, at, bits);
        }
        self.note_float_mem(op, at);
        NEXT
    }

    fn fst_mem<const W: u32, const POP: bool>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let at = self.address(op);
        let flow;
        if W == 8 {
            let Some(v) = self.fpu.top_as_f64() else {
                return self.esc_store::<W>(op);
            };
            flow = put!(self.store_qword(at, v.value));
            self.fpu.stored(v, POP);
        } else {
            let Some(v) = self.fpu.top_as_f32() else {
                return self.esc_store::<W>(op);
            };
            flow = put!(self.store::<4>(at, v.value));
            self.fpu.stored(v, POP);
        }
        self.note_float_mem(op, at);
        flow
    }

    fn fist<const W: u32, const POP: bool>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let Some(v) = self.fpu.top_as_integer(W * 8) else {
            return self.esc_store::<W>(op);
        };
        let at = self.address(op);
        let flow = put!(self.store_number::<W>(at, v.value as u64));
        self.fpu.stored(v, POP);
        self.note_float_mem(op, at);
        flow
    }

    fn fnstcw(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        self.store::<2>(self.address(op), self.fpu.control_word() as u32)
    }

    fn fnstsw_ax(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let v = self.fpu.status_word();
        self.set_reg::<2>(0, v as u32);
        NEXT
    }

    /// An instruction on registers that `f` does if it returns true
    #[inline(always)]
    fn float_registers(&mut self, op: &Op, f: impl FnOnce(&mut X87) -> bool) -> Flow {
        if !self.fpu_usable() || !f(&mut self.fpu) {
            return self.esc_reg(op);
        }
        self.note_float(op);
        NEXT
    }

    fn float_reg<const OP: u8, const REVERSE: bool, const POP: bool>(&mut self, op: &Op) -> Flow {
        self.float_registers(op, |fpu| {
            fpu.arithmetic_registers::<OP>(op.rm, REVERSE, POP)
        })
    }

    fn fcom_reg<const POPS: u8>(&mut self, op: &Op) -> Flow {
        self.float_registers(op, |fpu| fpu.compare_registers(op.rm, POPS))
    }

    fn ftst(&mut self, op: &Op) -> Flow {
        self.float_registers(op, |fpu| fpu.compare_f64(0.0, 0))
    }

    fn fld_reg(&mut self, op: &Op) -> Flow {
        self.float_registers(op, |fpu| fpu.push_register(op.rm))
    }

    fn fst_reg<const POP: bool>(&mut self, op: &Op) -> Flow {
        self.float_registers(op, |fpu| fpu.copy_top(op.rm, POP))
    }

    fn fxch(&mut self, op: &Op) -> Flow {
        self.float_registers(op, |fpu| fpu.exchange_registers(op.rm))
    }

    /// FCHS and FABS
    fn float_sign<const ABSOLUTE: bool>(&mut self, op: &Op) -> Flow {
        self.float_registers(op, |fpu| fpu.change_sign(ABSOLUTE))
    }

    /// FLDZ and FLD1
    fn float_constant<const VALUE: u32>(&mut self, op: &Op) -> Flow {
        self.float_registers(op, |fpu| fpu.push_f64(VALUE as f64))
    }

    fn fsqrt(&mut self, op: &Op) -> Flow {
        self.float_registers(op, |fpu| fpu.square_root())
    }

    fn frndint(&mut self, op: &Op) -> Flow {
        self.float_registers(op, |fpu| fpu.round_top())
    }

    // ------------------------------------------------------------------
    // MMX
    // ------------------------------------------------------------------

    pub(super) fn mmx_handler(opcode: u8, register: bool) -> Handler<M> {
        match (opcode, register) {
            (0x6E, true) => Self::movd_mm_reg,
            (0x6E, false) => Self::movd_mm_mem,
            (0x6F, true) => Self::movq_mm_mm,
            (0x6F, false) => Self::movq_mm_mem,
            (0x7E, true) => Self::movd_reg_mm,
            (0x7E, false) => Self::movd_mem_mm,
            (0x7F, true) => Self::movq_mm_mm_store,
            (0x7F, false) => Self::movq_mem_mm,
            _ => mmx_operations!(opcode, register,
                0x60 0x61 0x62 0x63 0x64 0x65 0x66 0x67 0x68 0x69 0x6A 0x6B 0x74 0x75 0x76
                0xD1 0xD2 0xD3 0xD5 0xD8 0xD9 0xDB 0xDC 0xDD 0xDF 0xE1 0xE2 0xE5 0xE8 0xE9
                0xEB 0xEC 0xED 0xEF 0xF1 0xF2 0xF3 0xF5 0xF8 0xF9 0xFA 0xFC 0xFD 0xFE
                0xDA 0xDE 0xE0 0xE3 0xE4 0xEA 0xEE 0xF6),
        }
    }

    /// Shifts by an immediate count, by the opcode and the reg field
    pub(super) fn mmx_shift(opcode: u8, reg: u8) -> Option<Handler<M>> {
        Some(match (opcode, reg) {
            (0x71, 2) => Self::mmx_shift_immediate::<0xD1>,
            (0x72, 2) => Self::mmx_shift_immediate::<0xD2>,
            (0x73, 2) => Self::mmx_shift_immediate::<0xD3>,
            (0x71, 4) => Self::mmx_shift_immediate::<0xE1>,
            (0x72, 4) => Self::mmx_shift_immediate::<0xE2>,
            (0x71, 6) => Self::mmx_shift_immediate::<0xF1>,
            (0x72, 6) => Self::mmx_shift_immediate::<0xF2>,
            (0x73, 6) => Self::mmx_shift_immediate::<0xF3>,
            _ => return None,
        })
    }

    #[inline(always)]
    fn set_mm(&mut self, n: u8, v: u64) -> Flow {
        self.fpu.set_mmx(n, v);
        self.end_of_mmx()
    }

    #[inline(always)]
    fn end_of_mmx(&mut self) -> Flow {
        self.fpu.start_mmx();
        self.fpu_error_told = false;
        NEXT
    }

    fn mmx_registers<const OP: u8>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let v = operate(OP, self.fpu.mmx(op.reg), self.fpu.mmx(op.rm));
        self.set_mm(op.reg, v)
    }

    fn mmx_memory<const OP: u8>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let at = self.address(op);
        // PUNPCKLxx reads 32 bits
        let b = if OP <= 0x62 {
            get!(self.load::<4>(at)) as u64
        } else {
            get!(self.load_qword(at))
        };
        let v = operate(OP, self.fpu.mmx(op.reg), b);
        self.set_mm(op.reg, v)
    }

    pub(super) fn now_handler(opcode: u8, register: bool) -> Option<Handler<M>> {
        now_operations!(opcode, register,
            0x0D 0x1D 0x90 0x94 0x96 0x97 0x9A 0x9E 0xA0 0xA4 0xA6 0xA7 0xAA 0xAE 0xB0 0xB4 0xB6
            0xB7 0xBF)
    }

    fn now_registers<const OP: u8>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let v = k6::operate(OP, self.fpu.mmx(op.reg), self.fpu.mmx(op.rm));
        self.set_mm(op.reg, v)
    }

    fn now_memory<const OP: u8>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let b = get!(self.load_qword(self.address(op)));
        let v = k6::operate(OP, self.fpu.mmx(op.reg), b);
        self.set_mm(op.reg, v)
    }

    fn mmx_shift_immediate<const OP: u8>(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let v = operate(OP, self.fpu.mmx(op.rm), op.imm as u64);
        self.set_mm(op.rm, v)
    }

    fn movd_mm_reg(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        self.set_mm(op.reg, self.reg::<4>(op.rm) as u64)
    }

    fn movd_mm_mem(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let v = get!(self.load::<4>(self.address(op)));
        self.set_mm(op.reg, v as u64)
    }

    fn movq_mm_mm(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        self.set_mm(op.reg, self.fpu.mmx(op.rm))
    }

    fn movq_mm_mem(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let v = get!(self.load_qword(self.address(op)));
        self.set_mm(op.reg, v)
    }

    fn movd_reg_mm(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let v = self.fpu.mmx(op.reg);
        self.set_reg::<4>(op.rm, v as u32);
        self.end_of_mmx()
    }

    fn movd_mem_mm(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let v = self.fpu.mmx(op.reg) as u32;
        let flow = put!(self.store::<4>(self.address(op), v));
        self.end_of_mmx();
        flow
    }

    fn movq_mm_mm_store(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        self.set_mm(op.rm, self.fpu.mmx(op.reg))
    }

    fn movq_mem_mm(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        let v = self.fpu.mmx(op.reg);
        let flow = put!(self.store_qword(self.address(op), v));
        self.end_of_mmx();
        flow
    }

    pub(super) fn emms(&mut self, op: &Op) -> Flow {
        if !self.fpu_usable() {
            return self.slow_inline(op);
        }
        self.fpu.end_mmx();
        self.fpu_error_told = false;
        NEXT
    }
}
