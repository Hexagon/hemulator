//! The operations of the fast core
//!
//! Every handler does its memory accesses first and changes registers and
//! flags after them, so that `BAIL` leaves nothing behind.

use super::*;

pub(super) const ADD: u32 = 0;
pub(super) const OR: u32 = 1;
pub(super) const ADC: u32 = 2;
pub(super) const SBB: u32 = 3;
pub(super) const AND: u32 = 4;
pub(super) const SUB: u32 = 5;
pub(super) const XOR: u32 = 6;
pub(super) const CMP: u32 = 7;
pub(super) const TEST: u32 = 8;

pub(super) const INC: u32 = 0;
pub(super) const DEC: u32 = 1;
pub(super) const NOT: u32 = 2;
pub(super) const NEG: u32 = 3;

const AX: usize = 0;
const CX: usize = 1;
const DX: usize = 2;
const SP: usize = 4;
const BP: usize = 5;
const SI: usize = 6;
const DI: usize = 7;

#[inline(always)]
fn sign_extend<const W: u32>(v: u32) -> u32 {
    match W {
        1 => v as i8 as u32,
        2 => v as i16 as u32,
        _ => v,
    }
}

const fn width_mask(w: u32) -> u32 {
    match w {
        1 => 0xFF,
        2 => 0xFFFF,
        _ => 0xFFFF_FFFF,
    }
}

/// The count that decides CF after SHL and SHR: two or three times the size of
/// a byte gives the same CF as once
#[inline(always)]
fn carry_count<const W: u32>(count: u32) -> u32 {
    if W == 1 && count > 8 && count.is_multiple_of(8) {
        8
    } else {
        count
    }
}

impl<M: Memory8086> Cpu8086<M> {
    #[inline(always)]
    pub(super) fn reg<const W: u32>(&self, n: u8) -> u32 {
        let r = &self.fast.r;
        match W {
            1 => r[n as usize & 3] >> ((n & 4) << 1) & 0xFF,
            2 => r[n as usize & 15] & 0xFFFF,
            _ => r[n as usize & 15],
        }
    }

    #[inline(always)]
    pub(super) fn set_reg<const W: u32>(&mut self, n: u8, v: u32) {
        let r = &mut self.fast.r;
        match W {
            1 => {
                let shift = (n & 4) << 1;
                let r = &mut r[n as usize & 3];
                *r = *r & !(0xFF << shift) | (v & 0xFF) << shift;
            }
            2 => {
                let r = &mut r[n as usize & 7];
                *r = *r & 0xFFFF_0000 | v & 0xFFFF;
            }
            _ => r[n as usize & 7] = v,
        }
    }

    #[inline(always)]
    fn offset(&self, op: &Op) -> u32 {
        let r = &self.fast.r;
        r[op.base as usize & 15]
            .wrapping_add(r[op.index as usize & 15] << (op.scale & 3))
            .wrapping_add(op.disp)
            & op.mask
    }

    #[inline(always)]
    pub(super) fn address(&self, op: &Op) -> Place {
        Place::new(op.seg as usize, self.offset(op))
    }

    // ------------------------------------------------------------------
    // Flags
    // ------------------------------------------------------------------

    #[inline(always)]
    fn set_result<const W: u32>(&mut self, r: u32) {
        let r = sign_extend::<W>(r);
        self.fast.zero = r;
        self.fast.sign = r;
    }

    /// Carries out of each bit of the result
    #[inline(always)]
    fn set_carries<const W: u32>(&mut self, c: u32) {
        self.fast.carry = match W {
            1 => c << 24 | c & 8,
            2 => c << 16 | c & 8,
            _ => c,
        };
    }

    #[inline(always)]
    fn cf(&self) -> u32 {
        self.fast.carry >> 31
    }

    /// AF is kept
    #[inline(always)]
    fn set_cf_of(&mut self, cf: u32, of: u32) {
        self.fast.carry = cf << 31 | (cf ^ of) << 30 | self.fast.carry & 8;
    }

    #[inline(always)]
    fn set_cf(&mut self, cf: u32) {
        let c = self.fast.carry;
        let of = (c ^ c << 1) >> 31;
        self.set_cf_of(cf, of);
    }

    /// Condition code `CC` of Jcc, SETcc and CMOVcc
    #[inline(always)]
    fn condition<const CC: u32>(&self) -> bool {
        let f = &self.fast;
        let of = f.carry ^ f.carry << 1;
        let v = match CC >> 1 {
            0 => (of as i32) < 0,
            1 => (f.carry as i32) < 0,
            2 => f.zero == 0,
            3 => (f.carry as i32) < 0 || f.zero == 0,
            4 => (f.sign as i32) < 0,
            5 => (f.sign as u8).count_ones() & 1 == 0,
            6 => ((of ^ f.sign) as i32) < 0,
            _ => ((of ^ f.sign) as i32) < 0 || f.zero == 0,
        };
        v != (CC & 1 != 0)
    }

    #[inline(always)]
    fn alu<const OP: u32, const W: u32>(&mut self, a: u32, b: u32) -> u32 {
        let r = match OP {
            ADD => a.wrapping_add(b),
            ADC => a.wrapping_add(b).wrapping_add(self.cf()),
            SUB | CMP => a.wrapping_sub(b),
            SBB => a.wrapping_sub(b).wrapping_sub(self.cf()),
            OR => a | b,
            AND | TEST => a & b,
            _ => a ^ b,
        };
        match OP {
            ADD | ADC => self.set_carries::<W>(a & b | (a | b) & !r),
            SUB | CMP | SBB => self.set_carries::<W>(!a & b | !(a ^ b) & r),
            _ => self.fast.carry = 0,
        }
        self.set_result::<W>(r);
        r & width_mask(W)
    }

    #[inline(always)]
    fn unary<const OP: u32, const W: u32>(&mut self, a: u32) -> u32 {
        let top = 1 << (W * 8 - 1);
        match OP {
            INC | DEC => {
                let (r, of, af) = if OP == INC {
                    let r = a.wrapping_add(1) & width_mask(W);
                    (r, r == top, r & 15 == 0)
                } else {
                    let r = a.wrapping_sub(1) & width_mask(W);
                    (r, a == top, a & 15 == 0)
                };
                let cf = self.cf();
                self.fast.carry = cf << 31 | (cf ^ of as u32) << 30 | (af as u32) << 3;
                self.set_result::<W>(r);
                r
            }
            NOT => !a & width_mask(W),
            _ => self.alu::<SUB, W>(0, a),
        }
    }

    // ------------------------------------------------------------------
    // Data transfer
    // ------------------------------------------------------------------

    pub(super) fn nop(&mut self, _: &Op) -> Flow {
        NEXT
    }

    /// For `step`
    pub(super) fn other(&mut self, _: &Op) -> Flow {
        BAIL
    }

    /// Let `step` execute the instruction here
    pub(super) fn slow(&mut self, op: &Op) -> Flow {
        let start = self.ip;
        self.ip = start.wrapping_add(op.at as u32);
        self.fast_leave();
        let interrupts = self.flags & FLAG_IF;
        // `run` counts these cycles
        let (cycles, tsc) = (self.cycles, self.tsc);
        self.fast.extra_cycles += self.step().max(1);
        self.cycles = cycles;
        self.tsc = tsc;
        self.fast_enter();
        self.fast.link = 2;
        if self.halted
            || self.shutdown
            || self.irq_inhibit
            || self.flags & FLAG_IF & !interrupts != 0
            // IRET and POPF may have set the trap flag: `step` single-steps
            || self.is_debugging()
        {
            // `ip` is the next instruction already
            self.ip = self.ip.wrapping_sub(op.next as u32);
            return STOP;
        }
        self.fast.code_changed |= self.memory.code_watch().is_some_and(|w| w.has_changes());
        JUMP
    }

    /// An instruction for `step` that does not change segments, modes or
    /// the instruction pointer
    pub(super) fn slow_inline(&mut self, op: &Op) -> Flow {
        let start = self.ip;
        self.ip = start.wrapping_add(op.at as u32);
        let expected = start.wrapping_add(op.next as u32);
        self.fast_leave();
        let (cycles, tsc, cs) = (self.cycles, self.tsc, self.cs);
        let handler = (self.protected_mode.msw, self.flags & !0xFFF);
        self.fast.extra_cycles += self.step().max(1);
        self.cycles = cycles;
        self.tsc = tsc;
        self.fast_enter();
        self.fast.link = 2;
        if self.is_debugging() {
            self.ip = self.ip.wrapping_sub(op.next as u32);
            return STOP;
        }
        let changed = self.memory.code_watch().is_some_and(|w| w.has_changes());
        if self.ip != expected
            || self.cs != cs
            || self.shutdown
            || handler != (self.protected_mode.msw, self.flags & !0xFFF)
        {
            self.fast.code_changed |= changed;
            return JUMP;
        }
        self.ip = start;
        if changed {
            self.fast.code_changed = true;
            return EXIT;
        }
        NEXT
    }

    pub(super) fn mov_reg_reg<const W: u32>(&mut self, op: &Op) -> Flow {
        let v = self.reg::<W>(op.reg);
        self.set_reg::<W>(op.rm, v);
        NEXT
    }

    pub(super) fn mov_reg_imm<const W: u32>(&mut self, op: &Op) -> Flow {
        self.set_reg::<W>(op.rm, op.imm);
        NEXT
    }

    pub(super) fn mov_reg_mem<const W: u32>(&mut self, op: &Op) -> Flow {
        let v = get!(self.load::<W>(self.address(op)));
        self.set_reg::<W>(op.reg, v);
        NEXT
    }

    pub(super) fn mov_mem_reg<const W: u32>(&mut self, op: &Op) -> Flow {
        self.store::<W>(self.address(op), self.reg::<W>(op.reg))
    }

    pub(super) fn mov_mem_imm<const W: u32>(&mut self, op: &Op) -> Flow {
        self.store::<W>(self.address(op), op.imm)
    }

    /// MOVZX and MOVSX from FROM to TO bytes
    pub(super) fn extend_reg<const SIGNED: bool, const FROM: u32, const TO: u32>(
        &mut self,
        op: &Op,
    ) -> Flow {
        let v = self.reg::<FROM>(op.rm);
        let v = if SIGNED { sign_extend::<FROM>(v) } else { v };
        self.set_reg::<TO>(op.reg, v);
        NEXT
    }

    pub(super) fn extend_mem<const SIGNED: bool, const FROM: u32, const TO: u32>(
        &mut self,
        op: &Op,
    ) -> Flow {
        let v = get!(self.load::<FROM>(self.address(op)));
        let v = if SIGNED { sign_extend::<FROM>(v) } else { v };
        self.set_reg::<TO>(op.reg, v);
        NEXT
    }

    pub(super) fn lea<const W: u32>(&mut self, op: &Op) -> Flow {
        let v = self.offset(op);
        self.set_reg::<W>(op.reg, v);
        NEXT
    }

    pub(super) fn xchg_reg<const W: u32>(&mut self, op: &Op) -> Flow {
        let (a, b) = (self.reg::<W>(op.reg), self.reg::<W>(op.rm));
        self.set_reg::<W>(op.reg, b);
        self.set_reg::<W>(op.rm, a);
        NEXT
    }

    pub(super) fn xchg_mem<const W: u32>(&mut self, op: &Op) -> Flow {
        let mut old = 0;
        let v = self.reg::<W>(op.reg);
        let flow = put!(self.modify::<W>(self.address(op), |_, m| {
            old = m;
            v
        }));
        self.set_reg::<W>(op.reg, old);
        flow
    }

    pub(super) fn xlat(&mut self, op: &Op) -> Flow {
        let at = self.fast.r[3].wrapping_add(self.fast.r[AX] & 0xFF) & op.mask;
        let v = get!(self.load::<1>(Place::new(op.seg as usize, at)));
        self.set_reg::<1>(0, v);
        NEXT
    }

    /// MOV r/m, Sreg
    pub(super) fn mov_reg_seg<const W: u32>(&mut self, op: &Op) -> Flow {
        let v = self.seg_value(op.reg as usize) as u32;
        self.set_reg::<W>(op.rm, v);
        NEXT
    }

    pub(super) fn mov_mem_seg(&mut self, op: &Op) -> Flow {
        let v = self.seg_value(op.reg as usize) as u32;
        self.store::<2>(self.address(op), v)
    }

    /// CBW, CWDE
    pub(super) fn cbw<const W: u32>(&mut self, _: &Op) -> Flow {
        if W == 2 {
            let v = sign_extend::<1>(self.fast.r[AX]);
            self.set_reg::<2>(0, v);
        } else {
            self.fast.r[AX] = sign_extend::<2>(self.fast.r[AX]);
        }
        NEXT
    }

    /// CWD, CDQ
    pub(super) fn cwd<const W: u32>(&mut self, _: &Op) -> Flow {
        let v = sign_extend::<W>(self.reg::<W>(0)) as i32 >> 31;
        self.set_reg::<W>(2, v as u32);
        NEXT
    }

    // ------------------------------------------------------------------
    // Arithmetic and logic
    // ------------------------------------------------------------------

    /// rm = rm OP reg
    pub(super) fn alu_reg_reg<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        let r = self.alu::<OP, W>(self.reg::<W>(op.rm), self.reg::<W>(op.reg));
        if OP < CMP {
            self.set_reg::<W>(op.rm, r);
        }
        NEXT
    }

    pub(super) fn alu_reg_imm<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        let r = self.alu::<OP, W>(self.reg::<W>(op.rm), op.imm);
        if OP < CMP {
            self.set_reg::<W>(op.rm, r);
        }
        NEXT
    }

    /// reg = reg OP memory
    pub(super) fn alu_reg_mem<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        let b = get!(self.load::<W>(self.address(op)));
        let r = self.alu::<OP, W>(self.reg::<W>(op.reg), b);
        if OP < CMP {
            self.set_reg::<W>(op.reg, r);
        }
        NEXT
    }

    #[inline(always)]
    fn alu_mem<const OP: u32, const W: u32>(&mut self, op: &Op, b: u32) -> Flow {
        let at = self.address(op);
        if OP >= CMP {
            let a = get!(self.load::<W>(at));
            self.alu::<OP, W>(a, b);
            return NEXT;
        }
        self.modify::<W>(at, |cpu, a| cpu.alu::<OP, W>(a, b))
    }

    pub(super) fn alu_mem_reg<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        self.alu_mem::<OP, W>(op, self.reg::<W>(op.reg))
    }

    pub(super) fn alu_mem_imm<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        self.alu_mem::<OP, W>(op, op.imm)
    }

    pub(super) fn unary_reg<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        let r = self.unary::<OP, W>(self.reg::<W>(op.rm));
        self.set_reg::<W>(op.rm, r);
        NEXT
    }

    pub(super) fn unary_mem<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        self.modify::<W>(self.address(op), |cpu, a| cpu.unary::<OP, W>(a))
    }

    /// Shift or rotate `OP` (ModR/M reg field) by `count` (0-31, not 0)
    #[inline(always)]
    fn shift<const OP: u32, const W: u32>(&mut self, v: u32, count: u32) -> u32 {
        let bits = W * 8;
        let top = bits - 1;
        let mask = width_mask(W);
        match OP {
            0 | 1 => {
                let n = if OP == 0 {
                    count % bits
                } else {
                    (bits - count % bits) % bits
                };
                let r = if n == 0 {
                    v
                } else {
                    (v << n | v >> (bits - n)) & mask
                };
                if OP == 0 {
                    let cf = r & 1;
                    self.set_cf_of(cf, cf ^ r >> top & 1);
                } else {
                    let cf = r >> top & 1;
                    self.set_cf_of(cf, cf ^ r >> (top - 1) & 1);
                }
                r
            }
            2 | 3 => {
                // Through the carry flag: bits + 1 positions
                let n = count % (bits + 1);
                let wide = v as u64 | (self.cf() as u64) << bits;
                let n = if OP == 2 {
                    n
                } else {
                    (bits + 1 - n) % (bits + 1)
                };
                let r = if n == 0 {
                    wide
                } else {
                    wide << n | wide >> (bits + 1 - n)
                };
                let (r, cf) = (r as u32 & mask, (r >> bits) as u32 & 1);
                if OP == 2 {
                    self.set_cf_of(cf, cf ^ r >> top & 1);
                } else {
                    self.set_cf_of(cf, (r >> top ^ r >> (top - 1)) & 1);
                }
                r
            }
            5 => {
                let cf = v >> (carry_count::<W>(count) - 1) & 1;
                let r = v >> count;
                self.set_cf_of(cf, (r >> top ^ r >> (top - 1)) & 1);
                self.set_result::<W>(r);
                r
            }
            7 => {
                let s = sign_extend::<W>(v) as i32;
                let r = (s >> count) as u32;
                self.set_cf_of((s >> (count - 1)) as u32 & 1, 0);
                self.set_result::<W>(r);
                r & mask
            }
            _ => {
                let wide = (v as u64) << count;
                let cf = ((v as u64) << carry_count::<W>(count) >> bits) as u32 & 1;
                let r = wide as u32 & mask;
                self.set_cf_of(cf, cf ^ r >> top & 1);
                self.set_result::<W>(r);
                r
            }
        }
    }

    pub(super) fn shift_reg_imm<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        let r = self.shift::<OP, W>(self.reg::<W>(op.rm), op.imm);
        self.set_reg::<W>(op.rm, r);
        NEXT
    }

    pub(super) fn shift_reg_cl<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        let count = self.fast.r[CX] & 31;
        if count != 0 {
            let r = self.shift::<OP, W>(self.reg::<W>(op.rm), count);
            self.set_reg::<W>(op.rm, r);
        }
        NEXT
    }

    pub(super) fn shift_mem_imm<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        self.modify::<W>(self.address(op), |cpu, v| cpu.shift::<OP, W>(v, op.imm))
    }

    pub(super) fn shift_mem_cl<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        let count = self.fast.r[CX] & 31;
        self.modify::<W>(self.address(op), |cpu, v| {
            if count == 0 {
                v
            } else {
                cpu.shift::<OP, W>(v, count)
            }
        })
    }

    /// SHLD, SHRD r32, r32 by an immediate, or CL when `imm` is above 31.
    /// Only for 32-bit registers.
    pub(super) fn shift_double<const RIGHT: bool>(&mut self, op: &Op) -> Flow {
        let n = if op.imm > 31 {
            self.fast.r[CX] & 31
        } else {
            op.imm
        };
        if n == 0 {
            return NEXT;
        }
        let (a, b) = (self.reg::<4>(op.rm), self.reg::<4>(op.reg));
        let (r, cf) = if RIGHT {
            (a >> n | b << (32 - n), a >> (n - 1) & 1)
        } else {
            (a << n | b >> (32 - n), a >> (32 - n) & 1)
        };
        self.set_cf_of(cf, (a ^ r) >> 31);
        self.set_result::<4>(r);
        self.set_reg::<4>(op.rm, r);
        NEXT
    }

    /// CF and OF tell whether the upper half is needed
    #[inline(always)]
    fn set_mul_flags(&mut self, wide: bool) {
        self.set_cf_of(wide as u32, wide as u32);
    }

    #[inline(always)]
    fn multiply<const SIGNED: bool, const W: u32>(&mut self, b: u32) {
        let a = self.reg::<W>(0);
        let r = if SIGNED {
            (sign_extend::<W>(a) as i32 as i64 * sign_extend::<W>(b) as i32 as i64) as u64
        } else {
            a as u64 * b as u64
        };
        let low = r as u32 & width_mask(W);
        let high = (r >> (W * 8)) as u32 & width_mask(W);
        match W {
            1 => self.set_reg::<2>(0, r as u32),
            _ => {
                self.set_reg::<W>(0, low);
                self.set_reg::<W>(2, high);
            }
        }
        self.set_mul_flags(if SIGNED {
            sign_extend::<W>(low) as i32 as i64 as u64 != r
        } else {
            high != 0
        });
    }

    pub(super) fn mul_reg<const SIGNED: bool, const W: u32>(&mut self, op: &Op) -> Flow {
        self.multiply::<SIGNED, W>(self.reg::<W>(op.rm));
        NEXT
    }

    pub(super) fn mul_mem<const SIGNED: bool, const W: u32>(&mut self, op: &Op) -> Flow {
        let b = get!(self.load::<W>(self.address(op)));
        self.multiply::<SIGNED, W>(b);
        NEXT
    }

    #[inline(always)]
    fn multiply_to<const W: u32>(&mut self, reg: u8, a: u32, b: u32) {
        let r = sign_extend::<W>(a) as i32 as i64 * sign_extend::<W>(b) as i32 as i64;
        self.set_reg::<W>(reg, r as u32);
        self.set_mul_flags(sign_extend::<W>(r as u32) as i32 as i64 != r);
    }

    /// IMUL reg, reg
    pub(super) fn imul_reg_reg<const W: u32>(&mut self, op: &Op) -> Flow {
        self.multiply_to::<W>(op.reg, self.reg::<W>(op.reg), self.reg::<W>(op.rm));
        NEXT
    }

    pub(super) fn imul_reg_mem<const W: u32>(&mut self, op: &Op) -> Flow {
        let b = get!(self.load::<W>(self.address(op)));
        self.multiply_to::<W>(op.reg, self.reg::<W>(op.reg), b);
        NEXT
    }

    /// IMUL reg, r/m, imm
    pub(super) fn imul_reg_reg_imm<const W: u32>(&mut self, op: &Op) -> Flow {
        self.multiply_to::<W>(op.reg, self.reg::<W>(op.rm), op.imm);
        NEXT
    }

    pub(super) fn imul_reg_mem_imm<const W: u32>(&mut self, op: &Op) -> Flow {
        let a = get!(self.load::<W>(self.address(op)));
        self.multiply_to::<W>(op.reg, a, op.imm);
        NEXT
    }

    /// Quotients that do not fit are left to `step`
    #[inline(always)]
    fn divide<const SIGNED: bool, const W: u32>(&mut self, b: u32) -> Flow {
        if b == 0 {
            return BAIL;
        }
        let a = match W {
            1 => self.reg::<2>(0) as u64,
            _ => self.reg::<W>(0) as u64 | (self.reg::<W>(2) as u64) << (W * 8),
        };
        let (q, r, last) = if SIGNED {
            let a = match W {
                1 => a as i16 as i64,
                2 => a as i32 as i64,
                _ => a as i64,
            };
            let b = sign_extend::<W>(b) as i32 as i64;
            let (Some(q), Some(r)) = (a.checked_div(b), a.checked_rem(b)) else {
                return BAIL;
            };
            if sign_extend::<W>(q as u32) as i32 as i64 != q {
                return BAIL;
            }
            let last = DivisionStep::signed(a < 0, r as i32, b as i32);
            (q as u32, r as u32, last)
        } else {
            if a >> (W * 8) >= b as u64 {
                return BAIL;
            }
            let (q, r) = ((a / b as u64) as u32, (a % b as u64) as u32);
            (q, r, DivisionStep::unsigned(q, r, b))
        };
        if last.add {
            self.alu::<ADD, W>(last.a, last.b);
        } else {
            self.alu::<SUB, W>(last.a, last.b);
        }
        match W {
            1 => self.set_reg::<2>(0, q & 0xFF | (r & 0xFF) << 8),
            _ => {
                self.set_reg::<W>(0, q);
                self.set_reg::<W>(2, r);
            }
        }
        NEXT
    }

    pub(super) fn div_reg<const SIGNED: bool, const W: u32>(&mut self, op: &Op) -> Flow {
        self.divide::<SIGNED, W>(self.reg::<W>(op.rm))
    }

    pub(super) fn div_mem<const SIGNED: bool, const W: u32>(&mut self, op: &Op) -> Flow {
        let b = get!(self.load::<W>(self.address(op)));
        self.divide::<SIGNED, W>(b)
    }

    // ------------------------------------------------------------------
    // Bits
    // ------------------------------------------------------------------

    /// BT, BTS, BTR, BTC (0-3)
    #[inline(always)]
    fn change_bit<const OP: u32>(&mut self, v: u32, bit: u32) -> u32 {
        self.set_cf(v >> bit & 1);
        match OP {
            0 => v,
            1 => v | 1 << bit,
            2 => v & !(1 << bit),
            _ => v ^ 1 << bit,
        }
    }

    pub(super) fn bit_reg_reg<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        let bit = self.reg::<W>(op.reg) & (W * 8 - 1);
        let r = self.change_bit::<OP>(self.reg::<W>(op.rm), bit);
        self.set_reg::<W>(op.rm, r);
        NEXT
    }

    pub(super) fn bit_reg_imm<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        let r = self.change_bit::<OP>(self.reg::<W>(op.rm), op.imm & (W * 8 - 1));
        self.set_reg::<W>(op.rm, r);
        NEXT
    }

    pub(super) fn bit_mem_imm<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        let (at, bit) = (self.address(op), op.imm & (W * 8 - 1));
        if OP == 0 {
            let v = get!(self.load::<W>(at));
            self.change_bit::<OP>(v, bit);
            return NEXT;
        }
        self.modify::<W>(at, |cpu, v| cpu.change_bit::<OP>(v, bit))
    }

    /// The bit number in the register reaches beyond the operand
    pub(super) fn bit_mem_reg<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        let n = sign_extend::<W>(self.reg::<W>(op.reg)) as i32;
        let step = if W == 2 { (n >> 4) * 2 } else { (n >> 5) * 4 };
        let offset = self.offset(op).wrapping_add(step as u32) & op.mask;
        let at = Place::new(op.seg as usize, offset);
        let bit = n as u32 & (W * 8 - 1);
        if OP == 0 {
            let v = get!(self.load::<W>(at));
            self.change_bit::<OP>(v, bit);
            return NEXT;
        }
        self.modify::<W>(at, |cpu, v| cpu.change_bit::<OP>(v, bit))
    }

    /// BSF, BSR: only ZF is defined; the register is kept for 0
    #[inline(always)]
    fn scan_bits<const REVERSE: bool, const W: u32>(&mut self, op: &Op, v: u32) {
        self.fast.zero = v;
        if v != 0 {
            let n = if REVERSE {
                31 - v.leading_zeros()
            } else {
                v.trailing_zeros()
            };
            self.set_reg::<W>(op.reg, n);
        }
    }

    pub(super) fn scan_reg<const REVERSE: bool, const W: u32>(&mut self, op: &Op) -> Flow {
        self.scan_bits::<REVERSE, W>(op, self.reg::<W>(op.rm));
        NEXT
    }

    pub(super) fn scan_mem<const REVERSE: bool, const W: u32>(&mut self, op: &Op) -> Flow {
        let v = get!(self.load::<W>(self.address(op)));
        self.scan_bits::<REVERSE, W>(op, v);
        NEXT
    }

    pub(super) fn set_reg_if<const CC: u32>(&mut self, op: &Op) -> Flow {
        let v = self.condition::<CC>();
        self.set_reg::<1>(op.rm, v as u32);
        NEXT
    }

    pub(super) fn set_mem_if<const CC: u32>(&mut self, op: &Op) -> Flow {
        let v = self.condition::<CC>();
        self.store::<1>(self.address(op), v as u32)
    }

    /// CMOVcc
    pub(super) fn move_reg_if<const W: u32, const CC: u32>(&mut self, op: &Op) -> Flow {
        if self.condition::<CC>() {
            let v = self.reg::<W>(op.rm);
            self.set_reg::<W>(op.reg, v);
        }
        NEXT
    }

    /// CMOVcc from memory, which is read in any case
    pub(super) fn move_mem_if<const W: u32, const CC: u32>(&mut self, op: &Op) -> Flow {
        let v = get!(self.load::<W>(self.address(op)));
        if self.condition::<CC>() {
            self.set_reg::<W>(op.reg, v);
        }
        NEXT
    }

    pub(super) fn bswap(&mut self, op: &Op) -> Flow {
        let r = &mut self.fast.r[op.rm as usize & 7];
        *r = r.swap_bytes();
        NEXT
    }

    // ------------------------------------------------------------------
    // Flags
    // ------------------------------------------------------------------

    /// CLC (0), STC (1), CMC (2)
    pub(super) fn carry_flag<const OP: u32>(&mut self, _: &Op) -> Flow {
        self.set_cf(if OP == 2 { self.cf() ^ 1 } else { OP });
        NEXT
    }

    pub(super) fn direction_flag<const SET: bool>(&mut self, _: &Op) -> Flow {
        if SET {
            self.flags |= FLAG_DF;
        } else {
            self.flags &= !FLAG_DF;
        }
        NEXT
    }

    fn may_change_if(&self) -> bool {
        !self.in_protected_mode() || self.cpl() <= self.iopl()
    }

    /// IN AL, from DX or the port in `imm`. Only ports that the machine
    /// answers without being brought up to date are read here.
    pub(super) fn in_byte<const FROM_DX: bool>(&mut self, op: &Op) -> Flow {
        let port = if FROM_DX {
            self.fast.r[DX] as u16
        } else {
            op.imm as u16 & 0xFF
        };
        // A fault is left to `step`
        let cr2 = self.cr2;
        let allowed = self.io_access_allowed(port, 1);
        if self.pending_fault.take().is_some() {
            self.cr2 = cr2;
            return BAIL;
        }
        if !allowed {
            return BAIL;
        }
        let began =
            self.fast.run_cycles + self.fast.extra_cycles + op.cycles as u32 - (op.imm >> 16);
        let v = get!(self.memory.io_read_in_run(port, began));
        self.set_reg::<1>(0, v as u32);
        NEXT
    }

    pub(super) fn cli(&mut self, _: &Op) -> Flow {
        if !self.may_change_if() {
            return BAIL;
        }
        self.flags &= !FLAG_IF;
        NEXT
    }

    pub(super) fn sti(&mut self, _: &Op) -> Flow {
        if !self.may_change_if() {
            return BAIL;
        }
        if self.flags & FLAG_IF != 0 {
            return NEXT;
        }
        self.flags |= FLAG_IF;
        self.irq_inhibit = true;
        STOP
    }

    pub(super) fn lahf(&mut self, _: &Op) -> Flow {
        let v = self.fast_flags() & 0xD5 | 2;
        self.set_reg::<1>(4, v);
        NEXT
    }

    /// Set SF, ZF, AF, PF, CF from the low byte of `v`; OF is kept
    fn set_low_flags(&mut self, v: u32) {
        let c = self.fast.carry;
        let of = (c ^ c << 1) >> 31;
        self.fast.zero = !v & FLAG_ZF;
        self.fast.sign = (v & FLAG_SF) << 24 | (!v & FLAG_PF) >> 2;
        let cf = v & 1;
        self.fast.carry = cf << 31 | (cf ^ of) << 30 | (v & FLAG_AF) >> 1;
    }

    pub(super) fn sahf(&mut self, _: &Op) -> Flow {
        self.set_low_flags(self.reg::<1>(4));
        NEXT
    }

    // ------------------------------------------------------------------
    // Stack
    // ------------------------------------------------------------------

    /// Stack pointer moved by `n` bytes
    #[inline(always)]
    pub(super) fn moved_sp(&self, n: u32) -> u32 {
        let (sp, m) = (self.fast.r[SP], self.fast.stack_mask);
        sp & !m | sp.wrapping_add(n) & m
    }

    #[inline(always)]
    pub(super) fn stack_top(&self, n: u32) -> Place {
        Place::new(
            SEG_SS,
            self.fast.r[SP].wrapping_add(n) & self.fast.stack_mask,
        )
    }

    #[inline(always)]
    pub(super) fn push_value<const W: u32>(&mut self, v: u32) -> Flow {
        let flow = put!(self.store::<W>(self.stack_top(0u32.wrapping_sub(W)), v));
        self.fast.r[SP] = self.moved_sp(0u32.wrapping_sub(W));
        flow
    }

    pub(super) fn push_reg<const W: u32>(&mut self, op: &Op) -> Flow {
        self.push_value::<W>(self.reg::<W>(op.rm))
    }

    pub(super) fn push_imm<const W: u32>(&mut self, op: &Op) -> Flow {
        self.push_value::<W>(op.imm)
    }

    pub(super) fn push_mem<const W: u32>(&mut self, op: &Op) -> Flow {
        let v = get!(self.load::<W>(self.address(op)));
        self.push_value::<W>(v)
    }

    pub(super) fn push_seg<const W: u32>(&mut self, op: &Op) -> Flow {
        let v = self.seg_value(op.reg as usize) as u32;
        self.push_value::<W>(v)
    }

    pub(super) fn pushf<const W: u32>(&mut self, _: &Op) -> Flow {
        if self.in_v86_mode() {
            return BAIL;
        }
        let v = self.fast_flags() & 0x00FC_FFFF;
        self.push_value::<W>(v)
    }

    pub(super) fn pop_reg<const W: u32>(&mut self, op: &Op) -> Flow {
        let v = get!(self.load::<W>(self.stack_top(0)));
        self.fast.r[SP] = self.moved_sp(W);
        self.set_reg::<W>(op.rm, v);
        NEXT
    }

    /// PUSHA
    pub(super) fn push_all<const W: u32>(&mut self, _: &Op) -> Flow {
        // Both ends first, so that nothing is written if one is missing
        if !self.may_write::<W>(self.stack_top(0u32.wrapping_sub(W)))
            || !self.may_write::<W>(self.stack_top(0u32.wrapping_sub(8 * W)))
        {
            return BAIL;
        }
        let r = self.fast.r;
        let mut result = NEXT;
        for v in &r[..8] {
            result = result.max(self.push_value::<W>(*v));
        }
        result
    }

    /// POPA
    pub(super) fn pop_all<const W: u32>(&mut self, _: &Op) -> Flow {
        let mut r = self.fast.r;
        for i in 0..8 {
            let v = get!(self.load::<W>(self.stack_top(i * W)));
            let n = 7 - i as usize;
            if W == 4 {
                r[n] = v;
            } else if n != SP {
                r[n] = r[n] & 0xFFFF_0000 | v;
            }
        }
        // With a 16-bit stack POPAD does load the upper half of ESP
        let m = self.fast.stack_mask;
        r[SP] = r[SP] & !m | self.moved_sp(8 * W) & m;
        self.fast.r = r;
        NEXT
    }

    /// ENTER size, 0
    pub(super) fn enter_frame<const W: u32>(&mut self, op: &Op) -> Flow {
        let flow = put!(self.push_value::<W>(self.reg::<W>(5)));
        let sp = self.fast.r[SP] & self.fast.stack_mask;
        self.set_reg::<W>(5, sp);
        self.fast.r[SP] = self.moved_sp(0u32.wrapping_sub(op.imm));
        flow
    }

    pub(super) fn leave<const W: u32>(&mut self, _: &Op) -> Flow {
        let m = self.fast.stack_mask;
        let bp = self.fast.r[BP];
        let v = get!(self.load::<W>(Place::new(SEG_SS, bp & m)));
        self.fast.r[SP] = self.fast.r[SP] & !m | bp.wrapping_add(W) & m;
        self.set_reg::<W>(5, v);
        NEXT
    }

    // ------------------------------------------------------------------
    // Control transfer: `imm` is relative to the start of the block, and
    // `reg` is 2 when the target is in another page
    // ------------------------------------------------------------------

    /// Whether a jump to `to` stays inside the segment. If not, `step` raises
    /// the fault.
    #[inline(always)]
    fn may_jump(&self, to: u32) -> bool {
        (to as u64) < self.fast.code_end
    }

    /// The same for the target of [`Self::jump_relative`]
    #[inline(always)]
    fn may_jump_relative(&self, to: u32, mask: u32) -> bool {
        self.may_jump(self.ip.wrapping_add(to) & mask)
    }

    #[inline(always)]
    fn jump_relative(&mut self, to: u32, mask: u32, link: usize) -> Flow {
        let to = self.ip.wrapping_add(to);
        self.fast.link = if to & mask == to { link } else { 2 };
        self.ip = to & mask;
        JUMP
    }

    /// The end of a block without a jump
    pub(super) fn go_on(&mut self, op: &Op) -> Flow {
        self.jump_relative(op.imm, op.mask, op.scale as usize)
    }

    pub(super) fn jmp(&mut self, op: &Op) -> Flow {
        if !self.may_jump_relative(op.imm, op.mask) {
            return BAIL;
        }
        self.jump_relative(op.imm, op.mask, op.reg as usize)
    }

    pub(super) fn jcc<const CC: u32>(&mut self, op: &Op) -> Flow {
        let taken = self.condition::<CC>();
        self.branch(op, taken)
    }

    #[inline(always)]
    fn branch(&mut self, op: &Op, taken: bool) -> Flow {
        if taken {
            if !self.may_jump_relative(op.imm, op.mask) {
                return BAIL;
            }
            self.jump_relative(op.imm, op.mask, op.reg as usize)
        } else {
            self.jump_relative(op.next as u32, u32::MAX, op.scale as usize)
        }
    }

    /// CMP or TEST followed by Jcc. The operands are those of the first
    /// instruction and `disp` is its immediate.
    pub(super) fn cmp_reg_reg_jcc<const OP: u32, const CC: u32>(&mut self, op: &Op) -> Flow {
        self.alu::<OP, 4>(self.reg::<4>(op.rm), self.reg::<4>(op.index));
        let taken = self.condition::<CC>();
        self.branch(op, taken)
    }

    pub(super) fn cmp_reg_imm_jcc<const OP: u32, const CC: u32>(&mut self, op: &Op) -> Flow {
        self.alu::<OP, 4>(self.reg::<4>(op.rm), op.disp);
        let taken = self.condition::<CC>();
        self.branch(op, taken)
    }

    /// LOOPNE (0), LOOPE (1), LOOP (2), JCXZ (3) with a count of W bytes
    pub(super) fn loop_cx<const OP: u32, const W: u32>(&mut self, op: &Op) -> Flow {
        if !self.may_jump_relative(op.imm, op.mask) {
            return BAIL;
        }
        let mut count = self.reg::<W>(1);
        if OP == 3 {
            return self.branch(op, count == 0);
        }
        count = count.wrapping_sub(1) & width_mask(W);
        self.set_reg::<W>(1, count);
        let zf = self.fast.zero == 0;
        let taken = count != 0
            && match OP {
                0 => !zf,
                1 => zf,
                _ => true,
            };
        self.branch(op, taken)
    }

    pub(super) fn call<const W: u32>(&mut self, op: &Op) -> Flow {
        if !self.may_jump_relative(op.imm, op.mask) {
            return BAIL;
        }
        let back = self.ip.wrapping_add(op.next as u32);
        put!(self.push_value::<W>(back));
        self.jump_relative(op.imm, op.mask, op.reg as usize)
    }

    #[inline(always)]
    fn jump_to(&mut self, to: u32) -> Flow {
        self.ip = to;
        self.fast.link = 2;
        JUMP
    }

    pub(super) fn jmp_reg<const W: u32>(&mut self, op: &Op) -> Flow {
        let to = self.reg::<W>(op.rm);
        if !self.may_jump(to) {
            return BAIL;
        }
        self.jump_to(to)
    }

    pub(super) fn jmp_mem<const W: u32>(&mut self, op: &Op) -> Flow {
        let to = get!(self.load::<W>(self.address(op)));
        if !self.may_jump(to) {
            return BAIL;
        }
        self.jump_to(to)
    }

    pub(super) fn call_reg<const W: u32>(&mut self, op: &Op) -> Flow {
        let to = self.reg::<W>(op.rm);
        if !self.may_jump(to) {
            return BAIL;
        }
        let back = self.ip.wrapping_add(op.next as u32);
        put!(self.push_value::<W>(back));
        self.jump_to(to)
    }

    pub(super) fn call_mem<const W: u32>(&mut self, op: &Op) -> Flow {
        let to = get!(self.load::<W>(self.address(op)));
        if !self.may_jump(to) {
            return BAIL;
        }
        let back = self.ip.wrapping_add(op.next as u32);
        put!(self.push_value::<W>(back));
        self.jump_to(to)
    }

    pub(super) fn ret<const W: u32>(&mut self, op: &Op) -> Flow {
        let to = get!(self.load::<W>(self.stack_top(0)));
        if !self.may_jump(to) {
            return BAIL;
        }
        self.fast.r[SP] = self.moved_sp(W + op.imm);
        self.jump_to(to)
    }

    // ------------------------------------------------------------------
    // String instructions: A32 selects ESI, EDI and ECX
    // ------------------------------------------------------------------

    #[inline(always)]
    fn string_step<const W: u32>(&self) -> u32 {
        if self.flags & FLAG_DF != 0 {
            0u32.wrapping_sub(W)
        } else {
            W
        }
    }

    #[inline(always)]
    fn add_index<const A32: bool>(&mut self, n: usize, step: u32) {
        let r = &mut self.fast.r[n];
        let v = r.wrapping_add(step);
        *r = if A32 {
            v
        } else {
            *r & 0xFFFF_0000 | v & 0xFFFF
        };
    }

    #[inline(always)]
    fn index<const A32: bool>(&self, n: usize) -> u32 {
        if A32 {
            self.fast.r[n]
        } else {
            self.fast.r[n] & 0xFFFF
        }
    }

    #[inline(always)]
    fn source<const A32: bool>(&self, op: &Op) -> Place {
        Place::new(op.seg as usize, self.index::<A32>(SI))
    }

    #[inline(always)]
    fn target<const A32: bool>(&self) -> Place {
        Place::new(SEG_ES, self.index::<A32>(DI))
    }

    #[inline(always)]
    fn movs_once<const W: u32, const A32: bool>(&mut self, op: &Op) -> Flow {
        let v = get!(self.load::<W>(self.source::<A32>(op)));
        let flow = put!(self.store::<W>(self.target::<A32>(), v));
        let step = self.string_step::<W>();
        self.add_index::<A32>(SI, step);
        self.add_index::<A32>(DI, step);
        flow
    }

    #[inline(always)]
    fn stos_once<const W: u32, const A32: bool>(&mut self) -> Flow {
        let flow = put!(self.store::<W>(self.target::<A32>(), self.reg::<W>(0)));
        let step = self.string_step::<W>();
        self.add_index::<A32>(DI, step);
        flow
    }

    #[inline(always)]
    fn lods_once<const W: u32, const A32: bool>(&mut self, op: &Op) -> Flow {
        let v = get!(self.load::<W>(self.source::<A32>(op)));
        self.set_reg::<W>(0, v);
        let step = self.string_step::<W>();
        self.add_index::<A32>(SI, step);
        NEXT
    }

    #[inline(always)]
    fn cmps_once<const W: u32, const A32: bool>(&mut self, op: &Op) -> Flow {
        let a = get!(self.load::<W>(self.source::<A32>(op)));
        let b = get!(self.load::<W>(self.target::<A32>()));
        self.alu::<CMP, W>(a, b);
        let step = self.string_step::<W>();
        self.add_index::<A32>(SI, step);
        self.add_index::<A32>(DI, step);
        NEXT
    }

    #[inline(always)]
    fn scas_once<const W: u32, const A32: bool>(&mut self) -> Flow {
        let b = get!(self.load::<W>(self.target::<A32>()));
        self.alu::<CMP, W>(self.reg::<W>(0), b);
        let step = self.string_step::<W>();
        self.add_index::<A32>(DI, step);
        NEXT
    }

    #[inline(always)]
    fn string_once<const OP: u32, const W: u32, const A32: bool>(&mut self, op: &Op) -> Flow {
        match OP {
            0 => self.movs_once::<W, A32>(op),
            1 => self.stos_once::<W, A32>(),
            2 => self.lods_once::<W, A32>(op),
            3 => self.cmps_once::<W, A32>(op),
            _ => self.scas_once::<W, A32>(),
        }
    }

    /// MOVS (0), STOS (1), LODS (2), CMPS (3), SCAS (4)
    pub(super) fn string<const OP: u32, const W: u32, const A32: bool>(&mut self, op: &Op) -> Flow {
        self.string_once::<OP, W, A32>(op)
    }

    /// With REP or REPE (`rm` = 1) or REPNE (`rm` = 0); `imm` is the number
    /// of cycles for each round
    pub(super) fn repeat<const OP: u32, const W: u32, const A32: bool>(&mut self, op: &Op) -> Flow {
        /// Rounds before devices and interrupts get their turn
        const ROUNDS: u32 = 1024;
        let mut left = self.index::<A32>(CX);
        let mut rounds = 0;
        let mut result = NEXT;
        let mut flow = NEXT;
        if OP < 2 && left >= 4 && self.flags & FLAG_DF == 0 {
            // Page by page
            while rounds < ROUNDS && left != 0 && flow != EXIT {
                let n;
                (n, flow) = self.string_run::<OP, W, A32>(op, left.min(ROUNDS - rounds));
                if n == 0 {
                    break;
                }
                rounds += n;
                left -= n;
            }
            if flow == EXIT {
                result = if left == 0 { EXIT } else { AGAIN };
            }
        }
        while left != 0 && flow != EXIT {
            if rounds >= ROUNDS {
                result = AGAIN;
                break;
            }
            let flow = self.string_once::<OP, W, A32>(op);
            if flow == BAIL {
                if rounds == 0 {
                    return BAIL;
                }
                // `step` goes on from here
                result = AGAIN;
                break;
            }
            rounds += 1;
            left -= 1;
            if OP >= 3 && (self.fast.zero == 0) != (op.rm == 1) {
                break;
            }
            if flow == EXIT {
                result = if left == 0 { EXIT } else { AGAIN };
                break;
            }
        }
        self.fast.r[CX] = if A32 {
            left
        } else {
            self.fast.r[CX] & 0xFFFF_0000 | left
        };
        self.fast.extra_cycles += rounds * op.imm;
        result
    }

    /// MOVS or STOS upwards within a page, to RAM or as a block to a device.
    /// Returns the rounds done, and EXIT when the writes changed decoded
    /// instructions.
    fn string_run<const OP: u32, const W: u32, const A32: bool>(
        &mut self,
        op: &Op,
        rounds: u32,
    ) -> (u32, Flow) {
        let (from, to) = (self.source::<A32>(op), self.target::<A32>());
        let left = |offsets: &[Offsets; 8], at: Place| {
            let allowed = &offsets[at.segment];
            let skipped = at.offset.wrapping_sub(allowed.start) as u64;
            allowed.length.saturating_sub(skipped).min(0x1000) as u32
        };
        let mut room = left(&self.fast.writable, to);
        if OP == 0 {
            room = room.min(left(&self.fast.readable, from));
        }
        let (from, to) = (self.linear_of(from), self.linear_of(to));
        room = room.min(0x1000 - (to & 0xFFF));
        if OP == 0 {
            room = room.min(0x1000 - (from & 0xFFF));
        }
        if !A32 {
            room = room.min(0x1_0000 - self.index::<A32>(DI));
            room = room.min(0x1_0000 - self.index::<A32>(SI));
        }
        let n = rounds.min(room / W);
        let bytes = (n * W) as usize;
        let page = self.fast.pages.pages[self.page_index(to)];
        if n == 0 {
            return (0, NEXT);
        }
        if page.write != to & 0xFFFF_F000 {
            if page.device & !DEVICE_READ != to & 0xFFFF_F000 | DEVICE_WRITE {
                return (0, NEXT);
            }
            // A device, such as display memory, gets the bytes as one block
            let to = to.wrapping_add(page.add);
            let mut block = [0u8; 0x1000];
            let block = &mut block[..bytes];
            if OP == 0 {
                let page = self.fast.pages.pages[self.page_index(from)];
                if page.read != from & 0xFFFF_F000 {
                    return (0, NEXT);
                }
                let from = from.wrapping_add(page.add) as usize;
                block.copy_from_slice(&self.memory.ram()[from..from + bytes]);
            } else {
                let v = self.reg::<W>(0).to_le_bytes();
                for part in block.chunks_exact_mut(W as usize) {
                    part.copy_from_slice(&v[..W as usize]);
                }
            }
            if !self.memory.write_block(to, block) {
                return (0, NEXT);
            }
            if OP == 0 {
                self.add_index::<A32>(SI, bytes as u32);
            }
            self.add_index::<A32>(DI, bytes as u32);
            return (n, self.after_slow_store());
        }
        let to = to.wrapping_add(page.add) as usize;
        if OP == 0 {
            let page = self.fast.pages.pages[self.page_index(from)];
            if page.read != from & 0xFFFF_F000 {
                return (0, NEXT);
            }
            let from = from.wrapping_add(page.add) as usize;
            if to > from && to < from + bytes {
                // Overlapping: the copied bytes are copied again
                return (0, NEXT);
            }
            self.memory.ram_mut().copy_within(from..from + bytes, to);
            self.add_index::<A32>(SI, bytes as u32);
        } else {
            let v = self.reg::<W>(0).to_le_bytes();
            let target = &mut self.memory.ram_mut()[to..to + bytes];
            for part in target.chunks_exact_mut(W as usize) {
                part.copy_from_slice(&v[..W as usize]);
            }
        }
        self.add_index::<A32>(DI, bytes as u32);
        (n, NEXT)
    }
}

const _: () = assert!(DX == 2);
