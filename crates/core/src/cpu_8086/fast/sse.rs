//! The instructions of the Pentium III: SSE, and what it adds to MMX

use super::decode::Decoded;
use super::*;
use crate::cpu_8086::sse::{self, Xmm};

/// Choose the handler for the arithmetic and logic opcode
macro_rules! sse_operations {
    ($opcode:expr, $scalar:expr, $register:expr, $($op:literal)*) => {
        match ($opcode, $scalar, $register) {
            $(
                ($op, false, true) => Cpu8086::<M>::sse_registers::<$op, false>,
                ($op, false, false) => Cpu8086::<M>::sse_memory::<$op, false>,
                ($op, true, true) => Cpu8086::<M>::sse_registers::<$op, true>,
                ($op, true, false) => Cpu8086::<M>::sse_memory::<$op, true>,
            )*
            _ => return None,
        }
    };
}

/// Leave it to `step` while the registers belong to another program, and the
/// like
macro_rules! need_sse {
    ($cpu:ident, $op:ident) => {
        if !$cpu.fast.sse {
            return $cpu.slow_inline($op);
        }
    };
}

impl<M: Memory8086> Cpu8086<M> {
    /// Decode an instruction on XMM registers after its ModR/M byte and the rest
    pub(super) fn decode_sse(&self, opcode: u8, scalar: bool, register: bool) -> Decoded<M> {
        let scalar =
            scalar && (sse::has_scalar(opcode) || matches!(opcode, 0x10 | 0x11 | 0x2A..=0x2D));
        match Self::sse_handler(opcode, scalar, register) {
            Some(handler) => self.by_handler(handler, Self::sse_cycles(opcode, scalar) as u16),
            None => self.by_step(false),
        }
    }

    fn sse_handler(opcode: u8, scalar: bool, register: bool) -> Option<Handler<M>> {
        Some(match (opcode, scalar, register) {
            (0x10, true, true) => Self::movss_reg_reg,
            (0x10, true, false) => Self::movss_reg_mem,
            (0x11, true, false) => Self::movss_mem_reg,
            (0x10 | 0x28, false, true) => Self::sse_registers::<0x28, false>,
            (0x10, false, false) => Self::load_four::<false>,
            (0x28, false, false) => Self::load_four::<true>,
            (0x11, false, false) => Self::store_four::<false>,
            (0x29 | 0x2B, false, false) => Self::store_four::<true>,
            (0x12, false, false) => Self::load_two::<0>,
            (0x16, false, false) => Self::load_two::<2>,
            (0x13, false, false) => Self::store_two::<0>,
            (0x17, false, false) => Self::store_two::<2>,
            (0x12, false, true) => Self::move_two::<2, 0>,
            (0x16, false, true) => Self::move_two::<0, 2>,
            (0x2A, true, true) => Self::cvtsi2ss::<true>,
            (0x2A, true, false) => Self::cvtsi2ss::<false>,
            (0x2C, true, true) => Self::cvtss2si::<true, true>,
            (0x2C, true, false) => Self::cvtss2si::<true, false>,
            (0x2D, true, true) => Self::cvtss2si::<false, true>,
            (0x2D, true, false) => Self::cvtss2si::<false, false>,
            (0x2E, false, true) => Self::comiss::<true, true>,
            (0x2E, false, false) => Self::comiss::<true, false>,
            (0x2F, false, true) => Self::comiss::<false, true>,
            (0x2F, false, false) => Self::comiss::<false, false>,
            _ => sse_operations!(opcode, scalar, register,
                0x14 0x15 0x51 0x52 0x53 0x54 0x55 0x56 0x57 0x58 0x59 0x5C 0x5D 0x5E 0x5F
                0xC2 0xC6),
        })
    }

    #[inline(always)]
    fn load_xmm_at(&mut self, at: Place) -> Option<Xmm> {
        let low = self.load_qword(at)?;
        let high = self.load_qword(at.plus(8))?;
        Some([
            low as u32,
            (low >> 32) as u32,
            high as u32,
            (high >> 32) as u32,
        ])
    }

    #[inline(always)]
    fn is_unaligned(&self, at: Place) -> bool {
        self.linear_of(at) & 15 != 0
    }

    /// Finish an instruction with its exceptions, unless one is not masked
    #[inline(always)]
    fn sse_finish(&mut self, op: &Op, exceptions: u32, write: impl FnOnce(&mut Self)) -> Flow {
        let mut mxcsr = self.mxcsr;
        if !sse::note_exceptions(&mut mxcsr, exceptions) {
            return self.slow_inline(op);
        }
        self.mxcsr = mxcsr;
        write(self);
        NEXT
    }

    #[inline(always)]
    fn sse_operate<const OP: u8, const SCALAR: bool>(&mut self, op: &Op, b: Xmm) -> Flow {
        let to = op.reg as usize & 7;
        let a = self.xmm[to];
        let (v, exceptions) = sse::operate::<OP, SCALAR>(a, b, op.imm as u8, self.mxcsr);
        self.sse_finish(op, exceptions, |cpu| cpu.xmm[to] = v)
    }

    fn sse_registers<const OP: u8, const SCALAR: bool>(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        self.sse_operate::<OP, SCALAR>(op, self.xmm[op.rm as usize & 7])
    }

    fn sse_memory<const OP: u8, const SCALAR: bool>(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        let at = self.address(op);
        let b = if SCALAR {
            [get!(self.load::<4>(at)), 0, 0, 0]
        } else if self.is_unaligned(at) {
            return self.slow_inline(op);
        } else {
            get!(self.load_xmm_at(at))
        };
        self.sse_operate::<OP, SCALAR>(op, b)
    }

    fn movss_reg_reg(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        self.xmm[op.reg as usize & 7][0] = self.xmm[op.rm as usize & 7][0];
        NEXT
    }

    fn movss_reg_mem(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        let v = get!(self.load::<4>(self.address(op)));
        self.xmm[op.reg as usize & 7] = [v, 0, 0, 0];
        NEXT
    }

    fn movss_mem_reg(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        let v = self.xmm[op.reg as usize & 7][0];
        put!(self.store::<4>(self.address(op), v))
    }

    /// MOVAPS and MOVUPS
    fn load_four<const ALIGNED: bool>(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        let at = self.address(op);
        if ALIGNED && self.is_unaligned(at) {
            return self.slow_inline(op);
        }
        self.xmm[op.reg as usize & 7] = get!(self.load_xmm_at(at));
        NEXT
    }

    fn store_four<const ALIGNED: bool>(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        let at = self.address(op);
        // Across two pages, the second can fail after the first is written
        if self.is_unaligned(at) && (ALIGNED || self.linear_of(at) & 0xFFF > 0xFF0) {
            return self.slow_inline(op);
        }
        let v = self.xmm[op.reg as usize & 7];
        let low = put!(self.store_qword(at, v[0] as u64 | (v[1] as u64) << 32));
        let high = self.store_qword(at.plus(8), v[2] as u64 | (v[3] as u64) << 32);
        match high {
            // Then `step` does all of it again
            BAIL => BAIL,
            // EXIT is above NEXT
            flow => flow.max(low),
        }
    }

    /// MOVLPS and MOVHPS
    fn load_two<const AT: usize>(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        let v = get!(self.load_qword(self.address(op)));
        let to = &mut self.xmm[op.reg as usize & 7];
        to[AT] = v as u32;
        to[AT + 1] = (v >> 32) as u32;
        NEXT
    }

    fn store_two<const AT: usize>(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        let v = self.xmm[op.reg as usize & 7];
        let v = v[AT] as u64 | (v[AT + 1] as u64) << 32;
        put!(self.store_qword(self.address(op), v))
    }

    /// MOVHLPS and MOVLHPS
    fn move_two<const FROM: usize, const TO: usize>(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        let v = self.xmm[op.rm as usize & 7];
        self.xmm[op.reg as usize & 7][TO..TO + 2].copy_from_slice(&v[FROM..FROM + 2]);
        NEXT
    }

    fn cvtsi2ss<const REGISTER: bool>(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        let v = if REGISTER {
            self.reg::<4>(op.rm)
        } else {
            get!(self.load::<4>(self.address(op)))
        };
        let (v, exceptions) = sse::from_integer(v, self.mxcsr);
        let to = op.reg as usize & 7;
        self.sse_finish(op, exceptions, |cpu| cpu.xmm[to][0] = v)
    }

    fn cvtss2si<const TRUNCATE: bool, const REGISTER: bool>(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        let v = if REGISTER {
            self.xmm[op.rm as usize & 7][0]
        } else {
            get!(self.load::<4>(self.address(op)))
        };
        let (v, exceptions) = sse::to_integer(v, TRUNCATE, self.mxcsr);
        let to = op.reg;
        self.sse_finish(op, exceptions, |cpu| cpu.set_reg::<4>(to, v))
    }

    fn comiss<const QUIET: bool, const REGISTER: bool>(&mut self, op: &Op) -> Flow {
        need_sse!(self, op);
        let b = if REGISTER {
            self.xmm[op.rm as usize & 7][0]
        } else {
            get!(self.load::<4>(self.address(op)))
        };
        let a = self.xmm[op.reg as usize & 7][0];
        let ([zf, pf, cf], exceptions) = sse::compare_to_flags(a, b, QUIET);
        self.sse_finish(op, exceptions, |cpu| {
            cpu.fast.zero = !zf as u32;
            cpu.fast.sign = !pf as u32;
            cpu.fast.carry = if cf { 3 << 30 } else { 0 };
        })
    }
}
