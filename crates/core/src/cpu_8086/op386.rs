//! 80386 instruction forms: 32-bit operand size (0x66 prefix) and 32-bit
//! address size (0x67 prefix) for the one-byte opcodes whose main
//! implementation in `cpu_8086.rs` only handles 16-bit operands, and the
//! complete set of 386 two-byte (0x0F) integer instructions: Jcc rel16/32,
//! IMUL r, r/m, the BT/BTS/BTR/BTC family (including the 0F BA immediate
//! group), BSF/BSR, MOVZX/MOVSX, SHLD/SHRD, LSS/LFS/LGS, PUSH/POP FS/GS and
//! MOV to/from debug and test registers.
//!
//! References: Intel 80386 Programmer's Reference Manual (1986), chapter 17
//! (instruction set), section 17.2.2 (operand-size and address-size
//! attributes) and chapter 12 (debug registers).

use super::*;

/// ALU operation selected by bits 3-5 of the opcode / ModR/M reg field
const ALU_ADD: u8 = 0;
const ALU_OR: u8 = 1;
const ALU_ADC: u8 = 2;
const ALU_SBB: u8 = 3;
const ALU_AND: u8 = 4;
const ALU_SUB: u8 = 5;
const ALU_XOR: u8 = 6;
const ALU_CMP: u8 = 7;

impl<M: Memory8086> Cpu8086<M> {
    #[inline]
    fn op32(&self) -> bool {
        self.operand_size_override
    }

    #[inline]
    fn addr32(&self) -> bool {
        self.address_size_override
    }

    /// Push a dword on the stack
    pub(crate) fn push_u32(&mut self, v: u32) {
        self.sp = self.merge_sp(self.sp.wrapping_sub(4));
        self.write_u32(SEG_SS, self.sp_off(), v);
    }

    /// Pop a dword from the stack
    pub(crate) fn pop_u32(&mut self) -> u32 {
        let v = self.read_u32(SEG_SS, self.sp_off());
        self.sp = self.merge_sp(self.sp.wrapping_add(4));
        v
    }

    /// ENTER imm16, imm8 (80386 PRM): push (E)BP, copy level-1 frame
    /// pointers from the enclosing frame, push the new frame pointer, then
    /// reserve `size` bytes. The operand size selects 16/32-bit pushes and
    /// BP/EBP; the stack size (SS.B) selects SP/ESP addressing.
    pub(crate) fn enter(&mut self) -> u32 {
        let size = self.fetch_u16() as u32;
        let level = (self.fetch_u8() & 0x1F) as u32;
        let op32 = self.op32();
        let width = if op32 { 4 } else { 2 };
        let ptr_mask = self.sp_mask();
        if op32 {
            self.push_u32(self.bp);
        } else {
            self.push(self.bp as u16);
        }
        let frame = self.sp & ptr_mask;
        let mut bp = self.bp;
        for _ in 1..level {
            bp = (bp & !ptr_mask) | (bp.wrapping_sub(width) & ptr_mask);
            if op32 {
                let v = self.read_u32(SEG_SS, bp & ptr_mask);
                self.push_u32(v);
            } else {
                let v = self.read_u16(SEG_SS, bp & ptr_mask);
                self.push(v);
            }
        }
        if level > 0 {
            if op32 {
                self.push_u32(frame);
            } else {
                self.push(frame as u16);
            }
        }
        self.bp = if op32 {
            frame
        } else {
            (self.bp & 0xFFFF_0000) | (frame & 0xFFFF)
        };
        self.sp = self.merge_sp(self.sp.wrapping_sub(size));
        10 + 4 * level
    }

    /// Effective address of a memory ModR/M operand honouring the address
    /// size. The offset is returned as 32 bits; memory accesses still wrap
    /// at 64K (no 32-bit segment limits yet).
    fn ea(&mut self, modbits: u8, rm: u8) -> (usize, u32) {
        if self.addr32() {
            let (seg, off, _) = self.calc_effective_address_32(modbits, rm);
            (seg, off)
        } else {
            let (seg, off, _) = self.calc_effective_address(modbits, rm);
            (seg, off as u32)
        }
    }

    /// Read a 16- or 32-bit register/memory operand
    fn rm_read(&mut self, modbits: u8, rm: u8, op32: bool) -> u32 {
        if op32 {
            self.read_rm32(modbits, rm)
        } else {
            self.read_rm16(modbits, rm) as u32
        }
    }

    fn reg_get(&self, reg: u8, op32: bool) -> u32 {
        if op32 {
            self.get_reg32(reg)
        } else {
            self.get_reg16(reg) as u32
        }
    }

    fn reg_set(&mut self, reg: u8, v: u32, op32: bool) {
        if op32 {
            self.set_reg32(reg, v);
        } else {
            self.set_reg16(reg, v as u16);
        }
    }

    fn mem_read(&mut self, seg: usize, off: u32, op32: bool) -> u32 {
        if op32 {
            self.read_u32(seg, off)
        } else {
            self.read_u16(seg, off) as u32
        }
    }

    fn mem_write(&mut self, seg: usize, off: u32, v: u32, op32: bool) {
        if op32 {
            self.write_u32(seg, off, v);
        } else {
            self.write_u16(seg, off, v as u16);
        }
    }

    fn flags_szp(&mut self, v: u32, op32: bool) {
        if op32 {
            self.update_flags_32(v);
        } else {
            self.update_flags_16(v as u16);
        }
    }

    /// 32-bit ALU operation with flags. Returns the result (CMP returns
    /// the difference too; the caller does not store it).
    pub(crate) fn alu32(&mut self, op: u8, a: u32, b: u32) -> u32 {
        let carry_in = self.get_flag(FLAG_CF) as u32;
        let (r, cf, of, af) = match op {
            ALU_ADD | ALU_ADC => {
                let c = if op == ALU_ADC { carry_in } else { 0 };
                let wide = a as u64 + b as u64 + c as u64;
                let r = wide as u32;
                (
                    r,
                    wide > 0xFFFF_FFFF,
                    ((a ^ r) & (b ^ r) & 0x8000_0000) != 0,
                    ((a ^ b ^ r) & 0x10) != 0,
                )
            }
            ALU_SUB | ALU_SBB | ALU_CMP => {
                let c = if op == ALU_SBB { carry_in } else { 0 };
                let r = a.wrapping_sub(b).wrapping_sub(c);
                (
                    r,
                    (a as u64) < b as u64 + c as u64,
                    ((a ^ b) & (a ^ r) & 0x8000_0000) != 0,
                    ((a ^ b ^ r) & 0x10) != 0,
                )
            }
            ALU_OR => (a | b, false, false, false),
            ALU_AND => (a & b, false, false, false),
            ALU_XOR => (a ^ b, false, false, false),
            _ => unreachable!("ALU op is 3 bits"),
        };
        self.update_flags_32(r);
        self.set_flag(FLAG_CF, cf);
        self.set_flag(FLAG_OF, of);
        self.set_flag(FLAG_AF, af);
        r
    }

    /// One-byte and two-byte opcodes handled here on 80386+ CPUs. Returns
    /// None when the main decoder should execute the instruction.
    pub(crate) fn exec_386(&mut self, opcode: u8) -> Option<u32> {
        let op32 = self.op32();
        let addr32 = self.addr32();
        if opcode == 0x0F {
            return self
                .exec_386_0f()
                .or_else(|| self.exec_486_0f())
                .or_else(|| self.exec_p6_0f());
        }
        if opcode == 0x8C {
            // MOV r/m, Sreg including FS/GS; a 32-bit register destination
            // is zero-extended, memory is always written as 16 bits
            let modrm = self.fetch_u8();
            let (modbits, reg, rm) = Self::decode_modrm(modrm);
            let v = match reg {
                0 => self.es,
                1 => self.cs,
                2 => self.ss,
                3 => self.ds,
                4 => self.fs,
                5 => self.gs,
                _ => {
                    self.raise_ud();
                    return Some(2);
                }
            };
            if modbits == 0b11 {
                self.reg_set(rm, v as u32, op32);
            } else {
                let (seg, off) = self.ea(modbits, rm);
                self.write_u16(seg, off, v);
            }
            self.cycles += 2;
            return Some(2);
        }
        if !op32 && !addr32 {
            return None;
        }
        let cycles = match opcode {
            // ALU EAX, imm32
            0x05 | 0x0D | 0x25 | 0x2D | 0x35 | 0x3D if op32 => {
                let imm = self.fetch_u32();
                let op = (opcode >> 3) & 7;
                let r = self.alu32(op, self.ax, imm);
                if op != ALU_CMP {
                    self.ax = r;
                }
                2
            }
            // PUSH imm32
            0x68 if op32 => {
                let imm = self.fetch_u32();
                self.push_u32(imm);
                2
            }
            // IMUL r32, r/m32, imm32 / imm8
            0x69 | 0x6B if op32 => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                let src = self.read_rm32(modbits, rm) as i32;
                let imm = if opcode == 0x69 {
                    self.fetch_u32() as i32
                } else {
                    self.fetch_u8() as i8 as i32
                };
                self.imul_store(reg, src as i64 * imm as i64, true);
                9
            }
            // XCHG r/m32, r32
            0x87 if op32 => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                let (v, seg, off) = self.read_rmw32(modbits, rm);
                let r = self.get_reg32(reg);
                self.write_rmw32(modbits, rm, r, seg, off);
                self.set_reg32(reg, v);
                3
            }
            // LEA r16/32, m (any address size)
            0x8D => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                if modbits == 0b11 {
                    self.raise_ud();
                    return Some(2);
                }
                let saved = self.segment_override;
                let off = if addr32 {
                    self.calc_effective_address_32(modbits, rm).1
                } else {
                    self.calc_effective_offset(modbits, rm) as u32
                };
                self.segment_override = saved;
                self.reg_set(reg, off, op32);
                2
            }
            // POP r/m32
            0x8F if op32 => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                if reg != 0 {
                    self.raise_ud();
                    return Some(2);
                }
                let v = self.pop_u32();
                self.write_rm32(modbits, rm, v);
                5
            }
            // XCHG EAX, r32
            0x91..=0x97 if op32 => {
                let reg = opcode & 7;
                let v = self.get_reg32(reg);
                self.set_reg32(reg, self.ax);
                self.ax = v;
                3
            }
            // CWDE
            0x98 if op32 => {
                self.ax = self.ax as u16 as i16 as i32 as u32;
                3
            }
            // CDQ
            0x99 if op32 => {
                self.dx = if self.ax & 0x8000_0000 != 0 {
                    0xFFFF_FFFF
                } else {
                    0
                };
                2
            }
            // MOV AL/AX/EAX, moffs and MOV moffs, AL/AX/EAX
            0xA0..=0xA3 => {
                let off = if addr32 {
                    self.fetch_u32()
                } else {
                    self.fetch_u16() as u32
                };
                let seg = self.get_segment_with_override(SEG_DS);
                match opcode {
                    0xA0 => {
                        let v = self.read(seg, off);
                        self.ax = (self.ax & 0xFFFF_FF00) | v as u32;
                    }
                    0xA1 => {
                        if op32 {
                            self.ax = self.read_u32(seg, off);
                        } else {
                            let v = self.read_u16(seg, off);
                            self.ax = (self.ax & 0xFFFF_0000) | v as u32;
                        }
                    }
                    0xA2 => self.write(seg, off, self.ax as u8),
                    _ => {
                        if op32 {
                            self.write_u32(seg, off, self.ax);
                        } else {
                            self.write_u16(seg, off, self.ax as u16);
                        }
                    }
                }
                4
            }
            // TEST EAX, imm32
            0xA9 if op32 => {
                let imm = self.fetch_u32();
                self.alu32(ALU_AND, self.ax, imm);
                2
            }
            // MOV r32, imm32
            0xB8..=0xBF if op32 => {
                let imm = self.fetch_u32();
                self.set_reg32(opcode & 7, imm);
                2
            }
            // LES/LDS r32, m16:32
            0xC4 | 0xC5 if op32 => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                if modbits == 0b11 {
                    self.raise_ud();
                    return Some(2);
                }
                let (seg, off) = self.ea(modbits, rm);
                let offset = self.read_u32(seg, off);
                let sel = self.read_u16(seg, self.offset_add(off, 4));
                let idx = if opcode == 0xC4 { SEG_ES } else { SEG_DS };
                if self.load_segment(idx, sel) {
                    self.set_reg32(reg, offset);
                }
                7
            }
            // ENTER imm16, imm8 with 32-bit operands
            0xC8 if op32 => self.enter(),
            // LEAVE with 32-bit operands (16-bit stack)
            0xC9 if op32 => {
                self.sp = self.merge_sp(self.bp);
                self.bp = self.pop_u32();
                4
            }
            // LOOPNE/LOOPE/LOOP/JECXZ with 32-bit address size use ECX
            0xE0..=0xE3 if addr32 => {
                let disp = self.fetch_u8() as i8 as i32 as u32;
                let take = if opcode == 0xE3 {
                    self.cx == 0
                } else {
                    self.cx = self.cx.wrapping_sub(1);
                    self.cx != 0
                        && match opcode {
                            0xE0 => !self.get_flag(FLAG_ZF),
                            0xE1 => self.get_flag(FLAG_ZF),
                            _ => true,
                        }
                };
                if take {
                    self.ip = self.ip.wrapping_add(disp) & self.ip_op_mask();
                    11
                } else {
                    4
                }
            }
            // Group 5 with 32-bit operands: INC/DEC/CALL/JMP/PUSH r/m32
            // (far CALL/JMP m16:32 are handled by the main decoder)
            0xFF if op32 => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                match reg {
                    3 | 5 => {
                        // Far forms: let the main decoder re-read ModR/M
                        self.ip = self.ip.wrapping_sub(1) & self.code_ip_mask();
                        return None;
                    }
                    0 | 1 => {
                        let (v, seg, off) = self.read_rmw32(modbits, rm);
                        let cf = self.get_flag(FLAG_CF);
                        let r = if reg == 0 {
                            self.alu32(ALU_ADD, v, 1)
                        } else {
                            self.alu32(ALU_SUB, v, 1)
                        };
                        // INC/DEC leave CF alone
                        self.set_flag(FLAG_CF, cf);
                        self.write_rmw32(modbits, rm, r, seg, off);
                        2
                    }
                    2 => {
                        let target = self.read_rm32(modbits, rm);
                        self.push_u32(self.ip);
                        self.ip = target;
                        7
                    }
                    4 => {
                        let target = self.read_rm32(modbits, rm);
                        self.ip = target;
                        7
                    }
                    6 => {
                        let v = self.read_rm32(modbits, rm);
                        self.push_u32(v);
                        5
                    }
                    _ => {
                        self.raise_ud();
                        2
                    }
                }
            }
            // Group 3: TEST/NOT/NEG/MUL/IMUL/DIV/IDIV r/m32
            0xF7 if op32 => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                self.group3_32(modbits, reg, rm)
            }
            _ => return None,
        };
        self.cycles += cycles as u64;
        Some(cycles)
    }

    /// Store a signed product in r16/r32 and set CF/OF when it does not fit
    fn imul_store(&mut self, reg: u8, product: i64, op32: bool) {
        let overflow = if op32 {
            product != product as i32 as i64
        } else {
            product != product as i16 as i64
        };
        self.reg_set(reg, product as u32, op32);
        self.flags_szp(product as u32, op32);
        self.set_flag(FLAG_CF, overflow);
        self.set_flag(FLAG_OF, overflow);
    }

    fn group3_32(&mut self, modbits: u8, reg: u8, rm: u8) -> u32 {
        match reg {
            0 | 1 => {
                let v = self.read_rm32(modbits, rm);
                let imm = self.fetch_u32();
                self.alu32(ALU_AND, v, imm);
                2
            }
            2 => {
                let (v, seg, off) = self.read_rmw32(modbits, rm);
                self.write_rmw32(modbits, rm, !v, seg, off);
                2
            }
            3 => {
                let (v, seg, off) = self.read_rmw32(modbits, rm);
                let r = self.alu32(ALU_SUB, 0, v);
                self.set_flag(FLAG_CF, v != 0);
                self.write_rmw32(modbits, rm, r, seg, off);
                2
            }
            4 => {
                let v = self.read_rm32(modbits, rm);
                let p = self.ax as u64 * v as u64;
                self.ax = p as u32;
                self.dx = (p >> 32) as u32;
                let of = self.dx != 0;
                self.update_flags_32(self.ax);
                self.set_flag(FLAG_CF, of);
                self.set_flag(FLAG_OF, of);
                38
            }
            5 => {
                let v = self.read_rm32(modbits, rm) as i32;
                let p = self.ax as i32 as i64 * v as i64;
                self.ax = p as u32;
                self.dx = (p >> 32) as u32;
                let of = p != p as i32 as i64;
                self.update_flags_32(self.ax);
                self.set_flag(FLAG_CF, of);
                self.set_flag(FLAG_OF, of);
                38
            }
            6 => {
                let v = self.read_rm32(modbits, rm);
                let dividend = ((self.dx as u64) << 32) | self.ax as u64;
                if v == 0 || dividend / v as u64 > 0xFFFF_FFFF {
                    self.trigger_interrupt(0, true);
                    return 38;
                }
                self.ax = (dividend / v as u64) as u32;
                self.dx = (dividend % v as u64) as u32;
                self.set_division_flags(32, DivisionStep::unsigned(self.ax, self.dx, v));
                38
            }
            _ => {
                let v = self.read_rm32(modbits, rm) as i32 as i64;
                let dividend = (((self.dx as u64) << 32) | self.ax as u64) as i64;
                if v == 0 {
                    self.trigger_interrupt(0, true);
                    return 43;
                }
                let q = dividend.wrapping_div(v);
                if q != q as i32 as i64 {
                    self.trigger_interrupt(0, true);
                    return 43;
                }
                self.ax = q as u32;
                self.dx = dividend.wrapping_rem(v) as u32;
                let last = DivisionStep::signed(dividend < 0, self.dx as i32, v as i32);
                self.set_division_flags(32, last);
                43
            }
        }
    }

    /// Two-byte opcodes implemented here (both operand sizes). The 0F byte
    /// has been fetched; the second byte is only consumed when handled.
    fn exec_386_0f(&mut self) -> Option<u32> {
        let op2 = self.read(SEG_CS, self.ip);
        let op32 = self.op32();
        let handled = matches!(
            op2,
            0x21 | 0x23 | 0x24 | 0x26 | 0x80
                ..=0x8F
                    | 0xA3
                    | 0xA4
                    | 0xA5
                    | 0xAB
                    | 0xAC
                    | 0xAD
                    | 0xAF
                    | 0xB3
                    | 0xB6
                    | 0xB7
                    | 0xBA
                    | 0xBB
                    | 0xBC
                    | 0xBD
                    | 0xBE
                    | 0xBF
        ) || (op32 && matches!(op2, 0xA0 | 0xA1 | 0xA8 | 0xA9 | 0xB2 | 0xB4 | 0xB5));
        if !handled {
            return None;
        }
        self.fetch_u8();
        let cycles = match op2 {
            // MOV r32, DRx / MOV DRx, r32
            0x21 | 0x23 => {
                let modrm = self.fetch_u8();
                let (_, reg, rm) = Self::decode_modrm(modrm);
                if !self.check_cpl0() {
                    return Some(10);
                }
                let idx = reg as usize;
                if op2 == 0x21 {
                    // DR4/DR5 alias DR6/DR7 on the 386
                    let v = match idx {
                        4 => self.debug_regs[6],
                        5 => self.debug_regs[7],
                        _ => self.debug_regs[idx],
                    };
                    self.set_reg32(rm, v);
                } else {
                    let v = self.get_reg32(rm);
                    let idx = match idx {
                        4 => 6,
                        5 => 7,
                        _ => idx,
                    };
                    self.debug_regs[idx] = v;
                }
                22
            }
            // MOV r32, TRx / MOV TRx, r32 (386 test registers TR6/TR7)
            0x24 | 0x26 => {
                let modrm = self.fetch_u8();
                let (_, _, rm) = Self::decode_modrm(modrm);
                if !self.check_cpl0() {
                    return Some(10);
                }
                if op2 == 0x24 {
                    self.set_reg32(rm, 0);
                }
                12
            }
            // Jcc rel16/rel32
            0x80..=0x8F => {
                let disp = if op32 {
                    self.fetch_u32()
                } else {
                    self.fetch_u16() as i16 as i32 as u32
                };
                if self.check_condition(op2 & 0x0F) {
                    self.ip = self.ip.wrapping_add(disp) & self.ip_op_mask();
                    7
                } else {
                    3
                }
            }
            // PUSH FS/GS, POP FS/GS with 32-bit operands
            0xA0 | 0xA8 => {
                let v = if op2 == 0xA0 { self.fs } else { self.gs };
                self.push_u32(v as u32);
                2
            }
            0xA1 | 0xA9 => {
                let v = self.read_u16(SEG_SS, self.sp_off());
                let idx = if op2 == 0xA1 { SEG_FS } else { SEG_GS };
                if self.load_segment(idx, v) {
                    self.sp = self.merge_sp(self.sp.wrapping_add(4));
                }
                7
            }
            // BT/BTS/BTR/BTC r/m, r
            0xA3 | 0xAB | 0xB3 | 0xBB => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                let bit = self.reg_get(reg, op32);
                let action = (op2 >> 3) & 3; // A3:0 BT, AB:1 BTS, B3:2 BTR, BB:3 BTC
                self.bit_op(modbits, rm, bit, action, true);
                6
            }
            // Group 8: BT/BTS/BTR/BTC r/m, imm8
            0xBA => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                if reg < 4 {
                    self.raise_ud();
                    return Some(2);
                }
                // The EA is computed before the immediate is fetched
                if modbits == 0b11 {
                    let imm = self.fetch_u8() as u32;
                    self.bit_op(modbits, rm, imm, reg - 4, false);
                } else {
                    let (seg, off) = self.ea(modbits, rm);
                    let imm = self.fetch_u8() as u32;
                    let width = if op32 { 32 } else { 16 };
                    self.bit_op_mem(seg, off, imm % width, reg - 4);
                }
                6
            }
            // SHLD/SHRD r/m, r, imm8 / CL
            0xA4 | 0xA5 | 0xAC | 0xAD => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                let (seg, off) = if modbits == 0b11 {
                    (0, 0)
                } else {
                    self.ea(modbits, rm)
                };
                let count = if op2 & 1 == 0 {
                    self.fetch_u8()
                } else {
                    self.cx as u8
                } & 0x1F;
                let dst = if modbits == 0b11 {
                    self.reg_get(rm, op32)
                } else {
                    self.mem_read(seg, off, op32)
                };
                let src = self.reg_get(reg, op32);
                if count != 0 {
                    let r = self.double_shift(dst, src, count as u32, op2 < 0xAC, op32);
                    if modbits == 0b11 {
                        self.reg_set(rm, r, op32);
                    } else {
                        self.mem_write(seg, off, r, op32);
                    }
                }
                3
            }
            // IMUL r, r/m
            0xAF => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                let product = if op32 {
                    self.read_rm32(modbits, rm) as i32 as i64 * self.get_reg32(reg) as i32 as i64
                } else {
                    self.read_rm16(modbits, rm) as i16 as i64 * self.get_reg16(reg) as i16 as i64
                };
                self.imul_store(reg, product, op32);
                12
            }
            // LSS/LFS/LGS r32, m16:32
            0xB2 | 0xB4 | 0xB5 => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                if modbits == 0b11 {
                    self.raise_ud();
                    return Some(2);
                }
                let (seg, off) = self.ea(modbits, rm);
                let offset = self.read_u32(seg, off);
                let sel = self.read_u16(seg, self.offset_add(off, 4));
                let idx = match op2 {
                    0xB2 => SEG_SS,
                    0xB4 => SEG_FS,
                    _ => SEG_GS,
                };
                if self.load_segment(idx, sel) {
                    self.set_reg32(reg, offset);
                }
                7
            }
            // MOVZX/MOVSX r, r/m8 and r, r/m16
            0xB6 | 0xB7 | 0xBE | 0xBF => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                let v = if op2 & 1 == 0 {
                    let b = self.read_rm8(modbits, rm);
                    if op2 == 0xBE {
                        b as i8 as i32 as u32
                    } else {
                        b as u32
                    }
                } else {
                    let w = self.read_rm16(modbits, rm);
                    if op2 == 0xBF {
                        w as i16 as i32 as u32
                    } else {
                        w as u32
                    }
                };
                self.reg_set(reg, v, op32);
                3
            }
            // BSF/BSR
            0xBC | 0xBD => {
                let modrm = self.fetch_u8();
                let (modbits, reg, rm) = Self::decode_modrm(modrm);
                let v = self.rm_read(modbits, rm, op32);
                if v == 0 {
                    // Destination is left unchanged
                    self.set_flag(FLAG_ZF, true);
                } else {
                    let idx = if op2 == 0xBC {
                        v.trailing_zeros()
                    } else {
                        31 - v.leading_zeros()
                    };
                    self.reg_set(reg, idx, op32);
                    self.set_flag(FLAG_ZF, false);
                }
                10
            }
            _ => unreachable!(),
        };
        self.cycles += cycles as u64;
        Some(cycles)
    }

    /// XADD, CMPXCHG and BSWAP (486) and CMPXCHG8B (Pentium)
    fn exec_486_0f(&mut self) -> Option<u32> {
        if !self.model.supports_80486_instructions() {
            return None;
        }
        let op2 = self.read(SEG_CS, self.ip);
        if !matches!(op2, 0xB0 | 0xB1 | 0xC0 | 0xC1 | 0xC7..=0xCF)
            || op2 == 0xC7 && !self.model.supports_pentium_instructions()
        {
            return None;
        }
        self.fetch_u8();
        if op2 >= 0xC8 {
            let reg = op2 & 7;
            let v = self.get_reg32(reg).swap_bytes();
            self.set_reg32(reg, v);
            self.cycles += 1;
            return Some(1);
        }
        let modrm = self.fetch_u8();
        let (modbits, reg, rm) = Self::decode_modrm(modrm);
        if op2 == 0xC7 {
            // CMPXCHG8B m64
            if reg != 1 || modbits == 0b11 {
                self.raise_ud();
                return Some(2);
            }
            let (seg, off) = self.ea(modbits, rm);
            let high = self.offset_add(off, 4);
            let old = (self.read_u32(seg, off), self.read_u32(seg, high));
            let equal = old == (self.ax, self.dx);
            // The memory is written in both cases
            let new = if equal { (self.bx, self.cx) } else { old };
            self.write_u32(seg, off, new.0);
            self.write_u32(seg, high, new.1);
            if !equal {
                (self.ax, self.dx) = old;
            }
            self.set_flag(FLAG_ZF, equal);
            self.cycles += 10;
            return Some(10);
        }
        let xadd = op2 >= 0xC0;
        // Flags of `a + b` for XADD and of `accumulator - destination` for
        // CMPXCHG, in the operand size
        if op2 & 1 == 0 {
            let r = if reg < 4 {
                self.get_reg8_low(reg)
            } else {
                self.get_reg8_high(reg - 4)
            };
            let (old, seg, off) = self.read_rmw8(modbits, rm);
            let set = |cpu: &mut Self, v: u8| {
                if reg < 4 {
                    cpu.set_reg8_low(reg, v);
                } else {
                    cpu.set_reg8_high(reg - 4, v);
                }
            };
            if xadd {
                let sum = self.alu_sized(ALU_ADD, old as u32, r as u32, 8) as u8;
                set(self, old);
                self.write_rmw8(modbits, rm, sum, seg, off);
            } else {
                let al = self.ax as u8;
                self.alu_sized(ALU_CMP, al as u32, old as u32, 8);
                let equal = al == old;
                self.write_rmw8(modbits, rm, if equal { r } else { old }, seg, off);
                if !equal {
                    self.ax = (self.ax & 0xFFFF_FF00) | old as u32;
                }
            }
        } else {
            let op32 = self.op32();
            let width = if op32 { 32 } else { 16 };
            let r = self.reg_get(reg, op32);
            let (old, seg, off) = if op32 {
                self.read_rmw32(modbits, rm)
            } else {
                let (v, seg, off) = self.read_rmw16(modbits, rm);
                (v as u32, seg, off)
            };
            let new;
            if xadd {
                new = self.alu_sized(ALU_ADD, old, r, width);
                self.reg_set(reg, old, op32);
            } else {
                let accumulator = self.reg_get(0, op32);
                self.alu_sized(ALU_CMP, accumulator, old, width);
                let equal = accumulator == old;
                new = if equal { r } else { old };
                if !equal {
                    self.reg_set(0, old, op32);
                }
            }
            if modbits == 0b11 {
                self.reg_set(rm, new, op32);
            } else {
                self.mem_write(seg, off, new, op32);
            }
        }
        let cycles = if modbits == 0b11 { 3 } else { 6 };
        self.cycles += cycles as u64;
        Some(cycles)
    }

    /// ALU operation on 8, 16 or 32 bits with flags: carry, overflow and sign
    /// come from the top of a 32-bit operation
    fn alu_sized(&mut self, op: u8, a: u32, b: u32, width: u32) -> u32 {
        let shift = 32 - width;
        let r = self.alu32(op, a << shift, b << shift) >> shift;
        if shift != 0 {
            self.set_flag(FLAG_PF, Self::calc_parity(r as u8));
            self.set_flag(FLAG_AF, (a ^ b ^ r) & 0x10 != 0);
        }
        r
    }

    /// BT family on a register or memory operand with bit offset `bit`
    /// taken from a register (`reg_offset`, may address outside the
    /// operand in memory) or an immediate. `action`: 0 BT, 1 BTS, 2 BTR,
    /// 3 BTC.
    fn bit_op(&mut self, modbits: u8, rm: u8, bit: u32, action: u8, reg_offset: bool) {
        let op32 = self.op32();
        let width: u32 = if op32 { 32 } else { 16 };
        if modbits == 0b11 {
            let v = self.reg_get(rm, op32);
            let n = bit % width;
            let (r, old) = Self::apply_bit(v, n, action);
            self.set_flag(FLAG_CF, old);
            if action != 0 {
                self.reg_set(rm, r, op32);
            }
            return;
        }
        let (seg, mut off) = self.ea(modbits, rm);
        let mut n = bit % width;
        if reg_offset {
            // Signed bit offset selects an operand-sized unit relative to EA
            let signed = if op32 {
                bit as i32 as i64
            } else {
                bit as u16 as i16 as i64
            };
            let unit = signed.div_euclid(width as i64);
            off = off.wrapping_add((unit * (width as i64 / 8)) as u32);
            if !self.addr32() {
                off &= 0xFFFF; // 16-bit addressing wraps the adjusted offset
            }
            n = signed.rem_euclid(width as i64) as u32;
        }
        self.bit_op_mem(seg, off, n, action);
    }

    fn bit_op_mem(&mut self, seg: usize, off: u32, n: u32, action: u8) {
        let op32 = self.op32();
        let v = self.mem_read(seg, off, op32);
        let (r, old) = Self::apply_bit(v, n, action);
        self.set_flag(FLAG_CF, old);
        if action != 0 {
            self.mem_write(seg, off, r, op32);
        }
    }

    fn apply_bit(v: u32, n: u32, action: u8) -> (u32, bool) {
        let mask = 1u32 << n;
        let old = v & mask != 0;
        let r = match action {
            1 => v | mask,
            2 => v & !mask,
            3 => v ^ mask,
            _ => v,
        };
        (r, old)
    }

    /// SHLD (`left`) / SHRD of `dst` by `count` (1-31), filling from `src`
    fn double_shift(&mut self, dst: u32, src: u32, count: u32, left: bool, op32: bool) -> u32 {
        let width: u32 = if op32 { 32 } else { 16 };
        let mask: u64 = if op32 { 0xFFFF_FFFF } else { 0xFFFF };
        let (r, cf) = if op32 {
            if left {
                // dst:src, shifted left
                let combined = ((dst as u64 & mask) << width) | (src as u64 & mask);
                let shifted = combined << count;
                let r = ((shifted >> width) & mask) as u32;
                let cf = (combined >> (2 * width - count)) & 1 != 0;
                (r, cf)
            } else {
                // src:dst, shifted right
                let combined = ((src as u64 & mask) << width) | (dst as u64 & mask);
                let r = ((combined >> count) & mask) as u32;
                let cf = (combined >> (count - 1)) & 1 != 0;
                (r, cf)
            }
        } else {
            // 16-bit forms: the 386 shifts the 48-bit pattern dst:src:src
            // (left) or src:src:dst (right), so counts 17-31 shift source
            // bits in again (Intel documents the result as undefined;
            // matches SingleStepTests 80386)
            let (d, sr) = (dst as u64 & 0xFFFF, src as u64 & 0xFFFF);
            if left {
                let combined = (d << 32) | (sr << 16) | sr;
                let r = ((combined << count) >> 32) as u32 & 0xFFFF;
                let cf = (combined >> (48 - count)) & 1 != 0;
                (r, cf)
            } else {
                let combined = (sr << 32) | (sr << 16) | d;
                let r = (combined >> count) as u32 & 0xFFFF;
                let cf = (combined >> (count - 1)) & 1 != 0;
                (r, cf)
            }
        };
        // Counts above the operand width (16-bit forms) leave undefined
        // results on real hardware; this matches the 386's double-width shift
        let sign = 1u32 << (width - 1);
        self.flags_szp(r, op32);
        self.set_flag(FLAG_CF, cf);
        self.set_flag(FLAG_OF, (r ^ dst) & sign != 0);
        r
    }
}
