//! Integer unit and COP0 instruction execution.

use super::{exc, Access, Mode, TlbEntry, Vr4300, Vr4300Bus};

#[inline(always)]
fn rs(i: u32) -> usize {
    ((i >> 21) & 31) as usize
}
#[inline(always)]
fn rt(i: u32) -> usize {
    ((i >> 16) & 31) as usize
}
#[inline(always)]
fn rd(i: u32) -> usize {
    ((i >> 11) & 31) as usize
}
#[inline(always)]
fn sa(i: u32) -> u32 {
    (i >> 6) & 31
}
#[inline(always)]
fn simm(i: u32) -> u64 {
    i as i16 as i64 as u64
}
#[inline(always)]
fn uimm(i: u32) -> u64 {
    (i & 0xFFFF) as u64
}
#[inline(always)]
fn sext32(v: u32) -> u64 {
    v as i32 as i64 as u64
}

impl<B: Vr4300Bus> Vr4300<B> {
    pub(crate) fn execute(&mut self, i: u32) {
        match i >> 26 {
            0x00 => self.exec_special(i),
            0x01 => self.exec_regimm(i),
            0x02 => {
                let target =
                    (self.delay_slot_pc() & !0x0FFF_FFFF) | (((i & 0x03FF_FFFF) as u64) << 2);
                self.branch(target);
            }
            0x03 => {
                let target =
                    (self.delay_slot_pc() & !0x0FFF_FFFF) | (((i & 0x03FF_FFFF) as u64) << 2);
                self.gpr[31] = self.link_address();
                self.branch(target);
            }
            0x04 => self.cond_branch(self.gpr[rs(i)] == self.gpr[rt(i)], i, false),
            0x05 => self.cond_branch(self.gpr[rs(i)] != self.gpr[rt(i)], i, false),
            0x06 => self.cond_branch((self.gpr[rs(i)] as i64) <= 0, i, false),
            0x07 => self.cond_branch((self.gpr[rs(i)] as i64) > 0, i, false),
            0x08 => {
                // ADDI
                let a = self.gpr[rs(i)] as i32;
                match a.checked_add(i as i16 as i32) {
                    Some(v) => self.gpr[rt(i)] = v as i64 as u64,
                    None => self.raise(exc::OV),
                }
            }
            0x09 => {
                self.gpr[rt(i)] =
                    sext32((self.gpr[rs(i)] as u32).wrapping_add(i as i16 as i32 as u32))
            }
            0x0A => self.gpr[rt(i)] = ((self.gpr[rs(i)] as i64) < (simm(i) as i64)) as u64,
            0x0B => self.gpr[rt(i)] = (self.gpr[rs(i)] < simm(i)) as u64,
            0x0C => self.gpr[rt(i)] = self.gpr[rs(i)] & uimm(i),
            0x0D => self.gpr[rt(i)] = self.gpr[rs(i)] | uimm(i),
            0x0E => self.gpr[rt(i)] = self.gpr[rs(i)] ^ uimm(i),
            0x0F => self.gpr[rt(i)] = sext32((i & 0xFFFF) << 16),
            0x10 => self.exec_cop0(i),
            0x11 => self.exec_cop1(i),
            0x12 => self.exec_cop2(i),
            0x13 => self.raise(exc::RI), // COP3
            0x14 => self.cond_branch(self.gpr[rs(i)] == self.gpr[rt(i)], i, true),
            0x15 => self.cond_branch(self.gpr[rs(i)] != self.gpr[rt(i)], i, true),
            0x16 => self.cond_branch((self.gpr[rs(i)] as i64) <= 0, i, true),
            0x17 => self.cond_branch((self.gpr[rs(i)] as i64) > 0, i, true),
            0x18 => {
                // DADDI
                if !self.check64() {
                    return;
                }
                match (self.gpr[rs(i)] as i64).checked_add(simm(i) as i64) {
                    Some(v) => self.gpr[rt(i)] = v as u64,
                    None => self.raise(exc::OV),
                }
            }
            0x19 => {
                if self.check64() {
                    self.gpr[rt(i)] = self.gpr[rs(i)].wrapping_add(simm(i));
                }
            }
            0x1A => self.op_ldl(i),
            0x1B => self.op_ldr(i),
            0x20 => {
                if let Some(v) = self.load_u8(self.addr(i)) {
                    self.gpr[rt(i)] = v as i8 as i64 as u64;
                }
            }
            0x21 => {
                if let Some(v) = self.load_u16(self.addr(i)) {
                    self.gpr[rt(i)] = v as i16 as i64 as u64;
                }
            }
            0x22 => self.op_lwl(i),
            0x23 => self.op_lw(i),
            0x24 => {
                if let Some(v) = self.load_u8(self.addr(i)) {
                    self.gpr[rt(i)] = v as u64;
                }
            }
            0x25 => self.op_lhu(i),
            0x26 => self.op_lwr(i),
            0x27 => {
                if !self.check64() {
                    return;
                }
                if let Some(v) = self.load_u32(self.addr(i)) {
                    self.gpr[rt(i)] = v as u64;
                }
            }
            0x28 => {
                let v = self.gpr[rt(i)];
                self.store_u8(self.addr(i), v);
            }
            0x29 => self.op_sh(i),
            0x2A => self.op_swl(i),
            0x2B => self.op_sw(i),
            0x2C => self.op_sdl(i),
            0x2D => self.op_sdr(i),
            0x2E => self.op_swr(i),
            0x2F => self.op_cache(i),
            0x30 => self.op_ll(i, false),
            0x31 => self.op_lwc1(rt(i), self.addr(i)),
            0x32 | 0x36 | 0x3A | 0x3E => self.exec_cop2(i), // LWC2/LDC2/SWC2/SDC2
            0x33 | 0x3B => self.raise(exc::RI),             // LWC3/SWC3
            0x34 => {
                if self.check64() {
                    self.op_ll(i, true)
                }
            }
            0x35 => self.op_ldc1(rt(i), self.addr(i)),
            0x37 => {
                if !self.check64() {
                    return;
                }
                if let Some(v) = self.load_u64(self.addr(i)) {
                    self.gpr[rt(i)] = v;
                }
            }
            0x38 => self.op_sc(i, false),
            0x39 => self.op_swc1(rt(i), self.addr(i)),
            0x3C => {
                if self.check64() {
                    self.op_sc(i, true)
                }
            }
            0x3D => self.op_sdc1(rt(i), self.addr(i)),
            0x3F => {
                if !self.check64() {
                    return;
                }
                let v = self.gpr[rt(i)];
                self.store_u64(self.addr(i), v);
            }
            _ => self.raise(exc::RI),
        }
    }

    /// Effective address base + offset.
    #[inline(always)]
    fn addr(&self, i: u32) -> u64 {
        self.gpr[rs(i)].wrapping_add(simm(i))
    }

    /// 64-bit operations raise a reserved instruction exception in 32-bit
    /// user/supervisor mode.
    #[inline(always)]
    fn check64(&mut self) -> bool {
        if self.allow64() {
            true
        } else {
            self.raise(exc::RI);
            false
        }
    }

    fn cond_branch(&mut self, taken: bool, i: u32, likely: bool) {
        if taken {
            let target = self.delay_slot_pc().wrapping_add(simm(i) << 2);
            self.branch(target);
        } else if likely {
            self.skip_delay_slot();
        } else {
            self.no_branch();
        }
    }

    fn exec_special(&mut self, i: u32) {
        let (s, t, d) = (rs(i), rt(i), rd(i));
        match i & 0x3F {
            0x00 => self.gpr[d] = sext32((self.gpr[t] as u32) << sa(i)),
            0x02 => self.gpr[d] = sext32((self.gpr[t] as u32) >> sa(i)),
            // SRA shifts the full 64-bit value, then truncates.
            0x03 => self.gpr[d] = sext32(((self.gpr[t] as i64) >> sa(i)) as u32),
            0x04 => self.gpr[d] = sext32((self.gpr[t] as u32) << (self.gpr[s] & 31)),
            0x06 => self.gpr[d] = sext32((self.gpr[t] as u32) >> (self.gpr[s] & 31)),
            0x07 => self.gpr[d] = sext32(((self.gpr[t] as i64) >> (self.gpr[s] & 31)) as u32),
            0x08 => {
                let target = self.gpr[s];
                self.branch(target);
            }
            0x09 => {
                let target = self.gpr[s];
                self.gpr[d] = self.link_address();
                self.branch(target);
            }
            0x0C => self.raise(exc::SYS),
            0x0D => self.raise(exc::BP),
            0x0F => {} // SYNC
            0x10 => self.gpr[d] = self.hi,
            0x11 => self.hi = self.gpr[s],
            0x12 => self.gpr[d] = self.lo,
            0x13 => self.lo = self.gpr[s],
            0x14 => {
                if self.check64() {
                    self.gpr[d] = self.gpr[t] << (self.gpr[s] & 63);
                }
            }
            0x16 => {
                if self.check64() {
                    self.gpr[d] = self.gpr[t] >> (self.gpr[s] & 63);
                }
            }
            0x17 => {
                if self.check64() {
                    self.gpr[d] = ((self.gpr[t] as i64) >> (self.gpr[s] & 63)) as u64;
                }
            }
            0x18 => {
                // MULT: hardware multiplies the 64-bit rs by a 35-bit rt.
                let a = self.gpr[s] as i64;
                let b = ((self.gpr[t] as i64) << 29) >> 29;
                let r = a.wrapping_mul(b) as u64;
                self.lo = sext32(r as u32);
                self.hi = sext32((r >> 32) as u32);
                self.stall(4);
            }
            0x19 => {
                let r = (self.gpr[s] as u32 as u64) * (self.gpr[t] as u32 as u64);
                self.lo = sext32(r as u32);
                self.hi = sext32((r >> 32) as u32);
                self.stall(4);
            }
            0x1A => {
                // DIV
                let a = self.gpr[s] as i32;
                let b = self.gpr[t] as i64;
                if b != 0 {
                    self.lo = sext32(((a as i64).wrapping_div(b)) as u32);
                    self.hi = sext32(((a as i64).wrapping_rem(b)) as u32);
                } else {
                    self.lo = if a < 0 { 1 } else { u64::MAX };
                    self.hi = a as i64 as u64;
                }
                self.stall(36);
            }
            0x1B => {
                let a = self.gpr[s] as u32;
                let b = self.gpr[t] as u32;
                if let Some(q) = a.checked_div(b) {
                    self.lo = sext32(q);
                    self.hi = sext32(a % b);
                } else {
                    self.lo = u64::MAX;
                    self.hi = sext32(a);
                }
                self.stall(36);
            }
            0x1C => {
                if !self.check64() {
                    return;
                }
                let r = (self.gpr[s] as i64 as i128) * (self.gpr[t] as i64 as i128);
                self.lo = r as u64;
                self.hi = (r >> 64) as u64;
                self.stall(7);
            }
            0x1D => {
                if !self.check64() {
                    return;
                }
                let r = (self.gpr[s] as u128) * (self.gpr[t] as u128);
                self.lo = r as u64;
                self.hi = (r >> 64) as u64;
                self.stall(7);
            }
            0x1E => {
                if !self.check64() {
                    return;
                }
                let a = self.gpr[s] as i64;
                let b = self.gpr[t] as i64;
                if b != 0 {
                    self.lo = (a as i128 / b as i128) as u64;
                    self.hi = (a as i128 % b as i128) as u64;
                } else {
                    self.lo = if a < 0 { 1 } else { u64::MAX };
                    self.hi = a as u64;
                }
                self.stall(68);
            }
            0x1F => {
                if !self.check64() {
                    return;
                }
                let a = self.gpr[s];
                let b = self.gpr[t];
                if let Some(q) = a.checked_div(b) {
                    self.lo = q;
                    self.hi = a % b;
                } else {
                    self.lo = u64::MAX;
                    self.hi = a;
                }
                self.stall(68);
            }
            0x20 => match (self.gpr[s] as i32).checked_add(self.gpr[t] as i32) {
                Some(v) => self.gpr[d] = v as i64 as u64,
                None => self.raise(exc::OV),
            },
            0x21 => self.gpr[d] = sext32((self.gpr[s] as u32).wrapping_add(self.gpr[t] as u32)),
            0x22 => match (self.gpr[s] as i32).checked_sub(self.gpr[t] as i32) {
                Some(v) => self.gpr[d] = v as i64 as u64,
                None => self.raise(exc::OV),
            },
            0x23 => self.gpr[d] = sext32((self.gpr[s] as u32).wrapping_sub(self.gpr[t] as u32)),
            0x24 => self.gpr[d] = self.gpr[s] & self.gpr[t],
            0x25 => self.gpr[d] = self.gpr[s] | self.gpr[t],
            0x26 => self.gpr[d] = self.gpr[s] ^ self.gpr[t],
            0x27 => self.gpr[d] = !(self.gpr[s] | self.gpr[t]),
            0x2A => self.gpr[d] = ((self.gpr[s] as i64) < (self.gpr[t] as i64)) as u64,
            0x2B => self.gpr[d] = (self.gpr[s] < self.gpr[t]) as u64,
            0x2C => {
                if !self.check64() {
                    return;
                }
                match (self.gpr[s] as i64).checked_add(self.gpr[t] as i64) {
                    Some(v) => self.gpr[d] = v as u64,
                    None => self.raise(exc::OV),
                }
            }
            0x2D => {
                if self.check64() {
                    self.gpr[d] = self.gpr[s].wrapping_add(self.gpr[t]);
                }
            }
            0x2E => {
                if !self.check64() {
                    return;
                }
                match (self.gpr[s] as i64).checked_sub(self.gpr[t] as i64) {
                    Some(v) => self.gpr[d] = v as u64,
                    None => self.raise(exc::OV),
                }
            }
            0x2F => {
                if self.check64() {
                    self.gpr[d] = self.gpr[s].wrapping_sub(self.gpr[t]);
                }
            }
            0x30 => self.trap((self.gpr[s] as i64) >= (self.gpr[t] as i64)),
            0x31 => self.trap(self.gpr[s] >= self.gpr[t]),
            0x32 => self.trap((self.gpr[s] as i64) < (self.gpr[t] as i64)),
            0x33 => self.trap(self.gpr[s] < self.gpr[t]),
            0x34 => self.trap(self.gpr[s] == self.gpr[t]),
            0x36 => self.trap(self.gpr[s] != self.gpr[t]),
            0x38 => {
                if self.check64() {
                    self.gpr[d] = self.gpr[t] << sa(i);
                }
            }
            0x3A => {
                if self.check64() {
                    self.gpr[d] = self.gpr[t] >> sa(i);
                }
            }
            0x3B => {
                if self.check64() {
                    self.gpr[d] = ((self.gpr[t] as i64) >> sa(i)) as u64;
                }
            }
            0x3C => {
                if self.check64() {
                    self.gpr[d] = self.gpr[t] << (sa(i) + 32);
                }
            }
            0x3E => {
                if self.check64() {
                    self.gpr[d] = self.gpr[t] >> (sa(i) + 32);
                }
            }
            0x3F => {
                if self.check64() {
                    self.gpr[d] = ((self.gpr[t] as i64) >> (sa(i) + 32)) as u64;
                }
            }
            _ => self.raise(exc::RI),
        }
    }

    #[inline]
    fn trap(&mut self, cond: bool) {
        if cond {
            self.raise(exc::TR);
        }
    }

    fn exec_regimm(&mut self, i: u32) {
        let v = self.gpr[rs(i)];
        let sv = v as i64;
        let imm = simm(i);
        match rt(i) {
            0x00 => self.cond_branch(sv < 0, i, false),
            0x01 => self.cond_branch(sv >= 0, i, false),
            0x02 => self.cond_branch(sv < 0, i, true),
            0x03 => self.cond_branch(sv >= 0, i, true),
            0x08 => self.trap(sv >= imm as i64),
            0x09 => self.trap(v >= imm),
            0x0A => self.trap(sv < imm as i64),
            0x0B => self.trap(v < imm),
            0x0C => self.trap(sv == imm as i64),
            0x0E => self.trap(sv != imm as i64),
            0x10..=0x13 => {
                let taken = if rt(i) & 1 == 0 { sv < 0 } else { sv >= 0 };
                let likely = rt(i) & 2 != 0;
                self.gpr[31] = self.link_address();
                self.cond_branch(taken, i, likely);
            }
            _ => self.raise(exc::RI),
        }
    }

    // ------------------------------------------------------------------
    // Unaligned loads/stores (big-endian)
    // ------------------------------------------------------------------

    /// Byte offset within the aligned unit for partial loads/stores; in
    /// reverse-endian mode the lanes are mirrored.
    fn partial_offset(&self, vaddr: u64, width: u64) -> u64 {
        let k = vaddr & (width - 1);
        if self.reverse_endian {
            k ^ (width - 1)
        } else {
            k
        }
    }

    fn op_lwl(&mut self, i: u32) {
        let vaddr = self.addr(i);
        let x = self.re_xor(4);
        let Some(word) = self.load_u32_x(vaddr & !3, x) else {
            return;
        };
        let sh = 8 * self.partial_offset(vaddr, 4) as u32;
        let keep = if sh == 0 {
            0
        } else {
            (self.gpr[rt(i)] as u32) & ((1u32 << sh) - 1)
        };
        let data = (word << sh) | keep;
        self.gpr[rt(i)] = sext32(data);
    }

    fn op_lwr(&mut self, i: u32) {
        let vaddr = self.addr(i);
        let x = self.re_xor(4);
        let Some(word) = self.load_u32_x(vaddr & !3, x) else {
            return;
        };
        let k = self.partial_offset(vaddr, 4) as u32;
        let sh = 8 * (3 - k);
        let old = self.gpr[rt(i)];
        if k == 3 {
            self.gpr[rt(i)] = sext32(word);
        } else {
            let mask = 0xFFFF_FFFFu32 >> sh;
            let data = ((old as u32) & !mask) | (word >> sh);
            // Partial LWR keeps the upper 32 bits of the register.
            self.gpr[rt(i)] = (old & 0xFFFF_FFFF_0000_0000) | data as u64;
        }
    }

    fn op_ldl(&mut self, i: u32) {
        if !self.check64() {
            return;
        }
        let vaddr = self.addr(i);
        let Some(mem) = self.load_u64_x(vaddr & !7, 0) else {
            return;
        };
        let sh = 8 * self.partial_offset(vaddr, 8) as u32;
        let keep = if sh == 0 {
            0
        } else {
            self.gpr[rt(i)] & ((1u64 << sh) - 1)
        };
        self.gpr[rt(i)] = (mem << sh) | keep;
    }

    fn op_ldr(&mut self, i: u32) {
        if !self.check64() {
            return;
        }
        let vaddr = self.addr(i);
        let Some(mem) = self.load_u64_x(vaddr & !7, 0) else {
            return;
        };
        let sh = 8 * (7 - self.partial_offset(vaddr, 8)) as u32;
        let mask = u64::MAX >> sh;
        self.gpr[rt(i)] = (self.gpr[rt(i)] & !mask) | (mem >> sh);
    }

    /// Store `bytes` (big-endian lanes) starting `offset` bytes into the
    /// `width`-byte aligned unit containing `vaddr`.
    fn store_partial(&mut self, vaddr: u64, offset: u64, bytes: &[u8], width: u64) {
        let Some(paddr) = self.translate(vaddr, Access::Store) else {
            return;
        };
        let base = (paddr & !(width as u32 - 1)) ^ self.re_xor(width as u32);
        for (n, b) in bytes.iter().enumerate() {
            let p = base + offset as u32 + n as u32;
            self.write_data_u8(vaddr, p, *b);
        }
    }

    fn op_swl(&mut self, i: u32) {
        let vaddr = self.addr(i);
        let k = self.partial_offset(vaddr, 4);
        let bytes = (self.gpr[rt(i)] as u32).to_be_bytes();
        let n = (4 - k) as usize;
        self.store_partial(vaddr, k, &bytes[..n], 4);
    }

    fn op_swr(&mut self, i: u32) {
        let vaddr = self.addr(i);
        let k = self.partial_offset(vaddr, 4);
        let bytes = (self.gpr[rt(i)] as u32).to_be_bytes();
        let n = (k + 1) as usize;
        self.store_partial(vaddr, 0, &bytes[4 - n..], 4);
    }

    fn op_sdl(&mut self, i: u32) {
        if !self.check64() {
            return;
        }
        let vaddr = self.addr(i);
        let k = self.partial_offset(vaddr, 8);
        let bytes = self.gpr[rt(i)].to_be_bytes();
        let n = (8 - k) as usize;
        self.store_partial(vaddr, k, &bytes[..n], 8);
    }

    fn op_sdr(&mut self, i: u32) {
        if !self.check64() {
            return;
        }
        let vaddr = self.addr(i);
        let k = self.partial_offset(vaddr, 8);
        let bytes = self.gpr[rt(i)].to_be_bytes();
        let n = (k + 1) as usize;
        self.store_partial(vaddr, 0, &bytes[8 - n..], 8);
    }

    // ------------------------------------------------------------------
    // LL/SC and CACHE
    // ------------------------------------------------------------------

    fn op_ll(&mut self, i: u32, double: bool) {
        let vaddr = self.addr(i);
        let size = if double { 8 } else { 4 };
        if vaddr & (size - 1) != 0 {
            self.set_bad_vaddr(vaddr);
            self.raise(exc::ADEL);
            return;
        }
        let Some(paddr) = self.translate(vaddr, Access::Load) else {
            return;
        };
        let paddr = paddr ^ self.re_xor(size as u32);
        let v = if self.cached {
            let l = self.dcache_line(vaddr, paddr);
            if double {
                u64::from_be_bytes(self.dcache.read(l, paddr))
            } else {
                u32::from_be_bytes(self.dcache.read(l, paddr)) as u64
            }
        } else if double {
            self.bus.read_u64(paddr)
        } else {
            self.bus.read_u32(paddr) as u64
        };
        self.gpr[rt(i)] = if double { v } else { sext32(v as u32) };
        self.cop0.lladdr = (paddr >> 4) as u64;
        self.ll_bit = true;
    }

    fn op_sc(&mut self, i: u32, double: bool) {
        if !self.ll_bit {
            self.gpr[rt(i)] = 0;
            return;
        }
        let vaddr = self.addr(i);
        let ok = if double {
            let v = self.gpr[rt(i)];
            self.store_u64(vaddr, v)
        } else {
            let v = self.gpr[rt(i)] as u32;
            self.store_u32(vaddr, v)
        };
        if ok {
            self.gpr[rt(i)] = 1;
        }
    }

    #[inline(always)]
    pub(crate) fn op_lw(&mut self, i: u32) {
        if let Some(v) = self.load_u32(self.addr(i)) {
            self.gpr[rt(i)] = sext32(v);
        }
    }

    #[inline(always)]
    pub(crate) fn op_lhu(&mut self, i: u32) {
        if let Some(v) = self.load_u16(self.addr(i)) {
            self.gpr[rt(i)] = v as u64;
        }
    }

    #[inline(always)]
    pub(crate) fn op_sh(&mut self, i: u32) {
        let v = self.gpr[rt(i)];
        self.store_u16(self.addr(i), v);
    }

    #[inline(always)]
    pub(crate) fn op_sw(&mut self, i: u32) {
        let v = self.gpr[rt(i)] as u32;
        self.store_u32(self.addr(i), v);
    }

    pub(crate) fn op_cache(&mut self, i: u32) {
        if self.mode != Mode::Kernel && self.cop0.status & (1 << 28) == 0 {
            self.raise_cop_unusable(0);
            return;
        }
        let vaddr = self.addr(i);
        let Some(paddr) = self.data_paddr(vaddr, 4, Access::Load) else {
            return;
        };
        self.cache_op(rt(i) as u32, vaddr, paddr);
    }

    // ------------------------------------------------------------------
    // COP0
    // ------------------------------------------------------------------

    /// COP0 instructions need kernel mode or Status.CU0.
    fn cop0_usable(&mut self) -> bool {
        if self.mode == Mode::Kernel || self.cop0.status & (1 << 28) != 0 {
            true
        } else {
            self.raise_cop_unusable(0);
            false
        }
    }

    fn exec_cop0(&mut self, i: u32) {
        if !self.cop0_usable() {
            return;
        }
        let t = rt(i);
        let d = rd(i);
        match rs(i) {
            0x00 => self.gpr[t] = sext32(self.cop0.read(d) as u32),
            0x01 => {
                if self.mode != Mode::Kernel && !self.addr64 {
                    return self.raise(exc::RI);
                }
                self.gpr[t] = self.cop0.read(d);
            }
            0x02 | 0x06 | 0x08 => {} // CFC0/CTC0/BC0: no effect on the VR4300
            0x04 | 0x05 => {
                if rs(i) == 0x05 && self.mode != Mode::Kernel && !self.addr64 {
                    return self.raise(exc::RI);
                }
                let v = self.gpr[t];
                let asid = self.cop0.entryhi as u8;
                if self.cop0.write(d, v) {
                    self.update_mode();
                }
                if self.cop0.entryhi as u8 != asid {
                    self.translation_changed();
                }
            }
            0x10..=0x1F => match i & 0x3F {
                0x01 => {
                    // TLBR
                    let idx = (self.cop0.index & 0x3F) as usize;
                    if idx < 32 {
                        let e = self.tlb.entries[idx];
                        self.cop0.pagemask = e.page_mask;
                        self.cop0.entryhi = e.entry_hi;
                        self.cop0.entrylo0 = e.read_lo(0);
                        self.cop0.entrylo1 = e.read_lo(1);
                        // EntryHi holds the address space identifier too.
                        self.translation_changed();
                    }
                }
                0x02 => {
                    let idx = (self.cop0.index & 0x3F) as usize;
                    self.tlb_write(idx);
                }
                0x06 => {
                    let idx = (self.cop0.random & 0x3F) as usize;
                    self.tlb_write(idx);
                }
                0x08 => {
                    // TLBP
                    match self.tlb.probe(self.cop0.entryhi) {
                        Some(idx) => self.cop0.index = idx as u64,
                        None => self.cop0.index = 0x8000_0000,
                    }
                }
                0x18 => {
                    // ERET
                    if self.cop0.status & 4 != 0 {
                        let target = self.cop0.errorepc;
                        self.cop0.status &= !4;
                        self.set_pc(target);
                    } else {
                        let target = self.cop0.epc;
                        self.cop0.status &= !2;
                        self.set_pc(target);
                    }
                    self.ll_bit = false;
                    self.update_mode();
                }
                0x10 => self.raise(exc::RI), // RFE does not exist on the VR4300
                _ => {}                      // other CO functions are ignored
            },
            _ => self.raise(exc::RI),
        }
    }

    pub(crate) fn tlb_write(&mut self, idx: usize) {
        if idx >= 32 {
            return;
        }
        let e = TlbEntry::from_regs(
            self.cop0.pagemask,
            self.cop0.entryhi,
            self.cop0.entrylo0,
            self.cop0.entrylo1,
        );
        self.tlb.write(idx, e);
        self.translation_changed();
    }

    // ------------------------------------------------------------------
    // COP2: not present on the N64, but the transfer instructions latch
    // ------------------------------------------------------------------

    fn exec_cop2(&mut self, i: u32) {
        if self.cop0.status & (1 << 30) == 0 {
            self.raise_cop_unusable(2);
            return;
        }
        if i >> 26 == 0x12 {
            match rs(i) {
                0x00 | 0x02 => {
                    self.gpr[rt(i)] = sext32(self.cop2_latch as u32);
                    return;
                }
                0x01 => {
                    self.gpr[rt(i)] = self.cop2_latch;
                    return;
                }
                0x04..=0x06 => {
                    self.cop2_latch = self.gpr[rt(i)];
                    return;
                }
                _ => {}
            }
        }
        self.raise_full(exc::RI, 2, false);
    }
}
