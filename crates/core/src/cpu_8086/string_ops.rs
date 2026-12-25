//! String instructions (MOVS, CMPS, STOS, LODS, SCAS, INS, OUTS) with
//! REP/REPE/REPNE, for all operand sizes (8/16/32-bit) and address sizes
//! (SI/DI/CX or ESI/EDI/ECX).
//!
//! References: Intel 80386 Programmer's Reference Manual, chapter 17 (MOVS,
//! CMPS, SCAS, LODS, STOS, INS, OUTS, REP prefixes).

use super::*;

/// Repeat prefix of a string instruction
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rep {
    None,
    /// F3: REP (or REPE/REPZ for CMPS/SCAS)
    Equal,
    /// F2: REPNE/REPNZ (plain REP for the non-comparing instructions)
    NotEqual,
}

impl<M: Memory8086> Cpu8086<M> {
    /// Whether `op` is a string instruction this module executes
    pub(crate) fn is_string_op(&self, op: u8) -> bool {
        match op {
            0xA4..=0xA7 | 0xAA..=0xAF => true,
            0x6C..=0x6F => self.model.supports_80186_instructions(),
            _ => false,
        }
    }

    fn string_linear(&self, seg: u16, offset: u32, addr32: bool) -> u32 {
        let off = if addr32 { offset } else { offset & 0xFFFF };
        self.seg_base(seg).wrapping_add(off) & self.address_mask()
    }

    fn string_read(&mut self, seg: u16, offset: u32, addr32: bool, size: u32) -> u32 {
        let mut v = 0u32;
        for i in 0..size {
            let off = offset.wrapping_add(i);
            let lin = self.string_linear(seg, off, addr32);
            let b = if self.paging() {
                self.paged_read8(lin, false)
            } else {
                self.memory.read(lin)
            };
            v |= (b as u32) << (8 * i);
        }
        v
    }

    fn string_write(&mut self, seg: u16, offset: u32, addr32: bool, size: u32, v: u32) {
        for i in 0..size {
            let off = offset.wrapping_add(i);
            let lin = self.string_linear(seg, off, addr32);
            if self.paging() {
                self.paged_write8(lin, (v >> (8 * i)) as u8, false);
            } else {
                self.memory.write(lin, (v >> (8 * i)) as u8);
            }
        }
    }

    /// Flags of `a - b` at the given size (CMPS/SCAS)
    fn string_compare_flags(&mut self, a: u32, b: u32, size: u32) {
        match size {
            1 => {
                let (a, b) = (a as u8, b as u8);
                let r = a.wrapping_sub(b);
                self.update_flags_8(r);
                self.set_flag(FLAG_CF, a < b);
                self.set_flag(FLAG_OF, ((a ^ b) & (a ^ r) & 0x80) != 0);
                self.set_flag(FLAG_AF, Self::calc_af_sub_8(a, b));
            }
            2 => {
                let (a, b) = (a as u16, b as u16);
                let r = a.wrapping_sub(b);
                self.update_flags_16(r);
                self.set_flag(FLAG_CF, a < b);
                self.set_flag(FLAG_OF, ((a ^ b) & (a ^ r) & 0x8000) != 0);
                self.set_flag(FLAG_AF, Self::calc_af_sub_16(a, b));
            }
            _ => {
                let r = a.wrapping_sub(b);
                self.update_flags_32(r);
                self.set_flag(FLAG_CF, a < b);
                self.set_flag(FLAG_OF, ((a ^ b) & (a ^ r) & 0x8000_0000) != 0);
                self.set_flag(FLAG_AF, Self::calc_af_sub_32(a, b));
            }
        }
    }

    fn index_get(reg: u32, addr32: bool) -> u32 {
        if addr32 {
            reg
        } else {
            reg & 0xFFFF
        }
    }

    fn index_step(reg: u32, delta: u32, down: bool, addr32: bool) -> u32 {
        let new = if down {
            reg.wrapping_sub(delta)
        } else {
            reg.wrapping_add(delta)
        };
        if addr32 {
            new
        } else {
            (reg & 0xFFFF_0000) | (new & 0xFFFF)
        }
    }

    /// Execute string instruction `op` (prefixes already consumed: segment
    /// override, operand/address size, repeat). Returns cycles.
    pub(crate) fn exec_string_op(&mut self, op: u8, rep: Rep) -> u32 {
        let size: u32 = if op & 1 == 0 {
            1
        } else if self.operand_size_override && self.model.supports_80386_instructions() {
            4
        } else {
            2
        };
        let addr32 = self.address_size_override && self.model.supports_80386_instructions();
        let is_io = (0x6C..=0x6F).contains(&op);
        if is_io && !self.check_io_access(self.dx as u16, size) {
            return 14;
        }
        let src_seg = self.get_segment_with_override(self.ds);
        let down = self.get_flag(FLAG_DF);
        let compares = matches!(op, 0xA6 | 0xA7 | 0xAE | 0xAF);
        let acc_mask = match size {
            1 => 0xFF,
            2 => 0xFFFF,
            _ => 0xFFFF_FFFF,
        };
        let per_iter: u32 = match op {
            0xA4 | 0xA5 => 17,
            0xA6 | 0xA7 => 22,
            0xAA | 0xAB => 10,
            0xAC | 0xAD => 13,
            0xAE | 0xAF => 15,
            _ => 14,
        };
        let mut cycles: u32 = if rep == Rep::None { 0 } else { 9 };

        loop {
            if rep != Rep::None && Self::index_get(self.cx, addr32) == 0 {
                break;
            }
            let si = Self::index_get(self.si, addr32);
            let di = Self::index_get(self.di, addr32);
            let before = (self.si, self.di, self.ax, self.flags);
            match op {
                0xA4 | 0xA5 => {
                    let v = self.string_read(src_seg, si, addr32, size);
                    self.string_write(self.es, di, addr32, size, v);
                    self.si = Self::index_step(self.si, size, down, addr32);
                    self.di = Self::index_step(self.di, size, down, addr32);
                }
                0xA6 | 0xA7 => {
                    let a = self.string_read(src_seg, si, addr32, size);
                    let b = self.string_read(self.es, di, addr32, size);
                    self.string_compare_flags(a, b, size);
                    self.si = Self::index_step(self.si, size, down, addr32);
                    self.di = Self::index_step(self.di, size, down, addr32);
                }
                0xAA | 0xAB => {
                    let v = self.ax & acc_mask;
                    self.string_write(self.es, di, addr32, size, v);
                    self.di = Self::index_step(self.di, size, down, addr32);
                }
                0xAC | 0xAD => {
                    let v = self.string_read(src_seg, si, addr32, size);
                    self.ax = (self.ax & !acc_mask) | v;
                    self.si = Self::index_step(self.si, size, down, addr32);
                }
                0xAE | 0xAF => {
                    let b = self.string_read(self.es, di, addr32, size);
                    self.string_compare_flags(self.ax & acc_mask, b, size);
                    self.di = Self::index_step(self.di, size, down, addr32);
                }
                0x6C | 0x6D => {
                    let port = self.dx as u16;
                    let v = match size {
                        1 => self.io_read(port) as u32,
                        2 => self.memory.io_read_word(port) as u32,
                        _ => self.memory.io_read_dword(port),
                    };
                    self.string_write(self.es, di, addr32, size, v);
                    self.di = Self::index_step(self.di, size, down, addr32);
                }
                _ => {
                    // 0x6E / 0x6F OUTS
                    let port = self.dx as u16;
                    let v = self.string_read(src_seg, si, addr32, size);
                    match size {
                        1 => self.io_write(port, v as u8),
                        2 => self.memory.io_write_word(port, v as u16),
                        _ => self.memory.io_write_dword(port, v),
                    }
                    self.si = Self::index_step(self.si, size, down, addr32);
                }
            }
            if self.pending_fault.is_some() {
                // A fault in this iteration: keep the registers of the
                // iterations already done so a REP restarts where it stopped
                (self.si, self.di, self.ax, self.flags) = before;
                self.keep_string_progress = rep != Rep::None;
                break;
            }
            cycles += per_iter;
            if rep == Rep::None {
                break;
            }
            // Count register: CX or ECX
            if addr32 {
                self.cx = self.cx.wrapping_sub(1);
            } else {
                self.cx = (self.cx & 0xFFFF_0000) | (self.cx.wrapping_sub(1) & 0xFFFF);
            }
            if compares {
                let zf = self.get_flag(FLAG_ZF);
                if (rep == Rep::Equal && !zf) || (rep == Rep::NotEqual && zf) {
                    break;
                }
            }
        }
        self.cycles += cycles as u64;
        cycles
    }

    /// REP/REPNE prefix: apply any prefixes that follow it (segment
    /// override, operand/address size, a second repeat prefix), then run
    /// the string instruction. A repeat prefix on any other instruction is
    /// ignored.
    pub(crate) fn exec_rep_prefix(&mut self, mut rep: Rep) -> u32 {
        loop {
            let op = self.fetch_u8();
            match op {
                0x26 => self.segment_override = Some(SegmentOverride::ES),
                0x2E => self.segment_override = Some(SegmentOverride::CS),
                0x36 => self.segment_override = Some(SegmentOverride::SS),
                0x3E => self.segment_override = Some(SegmentOverride::DS),
                0x64 if self.model.supports_80386_instructions() => {
                    self.segment_override = Some(SegmentOverride::FS)
                }
                0x65 if self.model.supports_80386_instructions() => {
                    self.segment_override = Some(SegmentOverride::GS)
                }
                0x66 if self.model.supports_80386_instructions() => {
                    self.operand_size_override = !self.code32()
                }
                0x67 if self.model.supports_80386_instructions() => {
                    self.address_size_override = !self.code32()
                }
                0xF2 => rep = Rep::NotEqual,
                0xF3 => rep = Rep::Equal,
                op if self.is_string_op(op) => return self.exec_string_op(op, rep),
                _ => {
                    // Not a string instruction: the repeat prefix is ignored
                    self.ip = self.ip.wrapping_sub(1) & self.code_ip_mask();
                    self.has_ignored_rep = true;
                    let cycles = self.step_inner();
                    self.has_ignored_rep = false;
                    return cycles;
                }
            }
        }
    }
}
