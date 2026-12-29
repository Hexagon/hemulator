//! The instructions that came with the Pentium III: SSE, with eight registers of
//! four numbers of single precision, and what it adds to MMX.
//!
//! The instructions on XMM registers need CR4.OSFXSR, with which an operating
//! system says that it saves these registers. An operand size prefix, which is a
//! part of SSE2 instructions, has no effect here, and F2h does the same as F3h.
//!
//! Not there: the serial number of the processor, which most BIOSes turned off.
//!
//! References: Intel 64 and IA-32 SDM volume 2, and volume 3, section 13.1 (what
//! an operating system has to do for SSE); Intel AP-485 (CPUID).

use super::sse::Xmm;
use super::*;

/// CR4 OSFXSR: the operating system saves the XMM registers
pub(super) const CR4_OSFXSR: u32 = 1 << 9;
/// CR4 OSXMMEXCPT: it has a handler for SIMD exceptions
pub(super) const CR4_OSXMMEXCPT: u32 = 1 << 10;

/// SIMD floating point exception
const EXC_XM: u8 = 19;

/// CR0.EM and CR0.TS
const CR0_EM: u16 = 4;
const CR0_TS: u16 = 8;

/// CPUID function 1: family 6, model 7, stepping 3
pub(super) const SIGNATURE: u32 = 0x0673;
/// CPUID function 1, EDX: SSE
pub(super) const FEATURE_SSE: u32 = 1 << 25;

fn dwords(v: u64) -> [u32; 2] {
    [v as u32, (v >> 32) as u32]
}

fn qword(low: u32, high: u32) -> u64 {
    low as u64 | (high as u64) << 32
}

impl<M: Memory8086> Cpu8086<M> {
    /// XMM register `i`, the lowest number first
    pub fn xmm(&self, i: u8) -> [u32; 4] {
        self.xmm[i as usize & 7]
    }

    /// The control and status register of SSE
    pub fn mxcsr(&self) -> u32 {
        self.mxcsr
    }

    /// The second bytes of instructions on XMM registers, after 0Fh
    pub(super) fn is_sse_opcode(op: u8) -> bool {
        matches!(op, 0x10..=0x17 | 0x28..=0x2F | 0x50..=0x59 | 0x5C..=0x5F | 0xC2 | 0xC6)
    }

    /// The second bytes of the instructions that the Pentium III adds to MMX
    pub(super) fn is_new_mmx_opcode(op: u8) -> bool {
        matches!(op, 0x70 | 0xC4 | 0xC5 | 0xD7 | 0xE7 | 0xF7) || mmx::is_new_operation(op)
    }

    /// Two-byte instructions of the Pentium III. None if it is another one.
    pub(super) fn exec_p3_0f(&mut self) -> Option<u32> {
        if !self.model.supports_sse_instructions() {
            return None;
        }
        let op2 = self.read(SEG_CS, self.ip);
        let cycles = if Self::is_sse_opcode(op2) {
            self.fetch_u8();
            self.exec_sse(op2)
        } else if Self::is_new_mmx_opcode(op2) {
            self.fetch_u8();
            self.exec_new_mmx(op2)
        } else {
            return None;
        };
        self.cycles += cycles as u64;
        Some(cycles)
    }

    /// Whether [`Self::sse_ready`] says so without an exception
    pub(super) fn sse_available(&self) -> bool {
        self.model.supports_sse_instructions()
            && self.protected_mode.msw & (CR0_EM | CR0_TS) == 0
            && self.cr4 & CR4_OSFXSR != 0
    }

    /// Whether instructions on XMM registers can be executed
    fn sse_ready(&mut self) -> bool {
        if self.protected_mode.msw & CR0_EM != 0 || self.cr4 & CR4_OSFXSR == 0 {
            self.raise_ud();
            return false;
        }
        if self.protected_mode.msw & CR0_TS != 0 {
            self.raise(pmode::EXC_NM, None);
            return false;
        }
        true
    }

    /// Add the exceptions to MXCSR. False if the instruction has no result.
    fn sse_exceptions(&mut self, exceptions: u32) -> bool {
        if sse::note_exceptions(&mut self.mxcsr, exceptions) {
            return true;
        }
        if self.cr4 & CR4_OSXMMEXCPT != 0 {
            self.raise(EXC_XM, None);
        } else {
            self.raise_ud();
        }
        false
    }

    /// Whether an address is a multiple of 16; #GP if not
    fn aligned(&mut self, segment: usize, offset: u32) -> bool {
        if self.linear(segment, offset) & 15 == 0 {
            return true;
        }
        self.raise_gp(0);
        false
    }

    /// The `size` lowest bytes of an operand in memory, as a register; None after
    /// a fault
    fn load_xmm(&mut self, modbits: u8, rm: u8, size: usize, align: bool) -> Option<Xmm> {
        let (segment, offset) = self.operand_address(modbits, rm);
        if align && !self.aligned(segment, offset) {
            return None;
        }
        let mut bytes = [0; 16];
        self.read_block(segment, offset, &mut bytes[..size]);
        self.pending_fault.is_none().then(|| from_bytes(&bytes))
    }

    fn store_xmm(&mut self, modbits: u8, rm: u8, data: &[u32], align: bool) {
        let (segment, offset) = self.operand_address(modbits, rm);
        if align && !self.aligned(segment, offset) {
            return;
        }
        for (i, v) in (0..).zip(data) {
            let to = self.offset_add(offset, 4 * i);
            self.write_u32(segment, to, *v);
        }
    }

    /// Execute an instruction on XMM registers; `op` is the byte after 0Fh
    fn exec_sse(&mut self, op: u8) -> u32 {
        // With F3h, an instruction works on the lowest number only
        let scalar = self.has_ignored_rep;
        let modrm = self.fetch_u8();
        let (modbits, reg, rm) = Self::decode_modrm(modrm);
        let register = modbits == 0b11;
        let r = reg as usize;
        if !self.sse_ready() {
            return 1;
        }
        match (op, scalar) {
            // MOVSS
            (0x10, true) if register => self.xmm[r][0] = self.xmm[rm as usize][0],
            (0x10, true) => {
                if let Some(v) = self.load_xmm(modbits, rm, 4, false) {
                    self.xmm[r] = v;
                }
            }
            (0x11, true) if register => self.xmm[rm as usize][0] = self.xmm[r][0],
            (0x11, true) => self.store_xmm(modbits, rm, &[self.xmm[r][0]], false),
            // MOVUPS, MOVAPS, MOVNTPS
            (0x10 | 0x28, _) if register => self.xmm[r] = self.xmm[rm as usize],
            (0x10 | 0x28, _) => {
                if let Some(v) = self.load_xmm(modbits, rm, 16, op == 0x28) {
                    self.xmm[r] = v;
                }
            }
            (0x11 | 0x29, _) if register => self.xmm[rm as usize] = self.xmm[r],
            (0x2B, _) if register => self.raise_ud(),
            (0x11 | 0x29 | 0x2B, _) => {
                let v = self.xmm[r];
                self.store_xmm(modbits, rm, &v, op != 0x11);
            }
            // MOVLPS and MOVHPS; between registers MOVHLPS and MOVLHPS
            (0x12 | 0x16, _) => {
                let high = op == 0x16;
                let v = if register {
                    let from = self.xmm[rm as usize];
                    let at = if high { 0 } else { 2 };
                    Some([from[at], from[at + 1], 0, 0])
                } else {
                    self.load_xmm(modbits, rm, 8, false)
                };
                if let Some(v) = v {
                    let at = if high { 2 } else { 0 };
                    self.xmm[r][at..at + 2].copy_from_slice(&v[..2]);
                }
            }
            (0x13 | 0x17, _) if register => self.raise_ud(),
            (0x13 | 0x17, _) => {
                let at = if op == 0x17 { 2 } else { 0 };
                let v = self.xmm[r];
                self.store_xmm(modbits, rm, &v[at..at + 2], false);
            }
            (0x2A, _) => self.integers_to_floats(modbits, reg, rm, scalar),
            (0x2C | 0x2D, _) => self.floats_to_integers(modbits, reg, rm, scalar, op == 0x2C),
            // UCOMISS and COMISS
            (0x2E | 0x2F, _) => {
                let b = if register {
                    self.xmm[rm as usize]
                } else {
                    match self.load_xmm(modbits, rm, 4, false) {
                        Some(v) => v,
                        None => return 1,
                    }
                };
                let (flags, exceptions) = sse::compare_to_flags(self.xmm[r][0], b[0], op == 0x2E);
                if self.sse_exceptions(exceptions) {
                    for (flag, value) in [FLAG_ZF, FLAG_PF, FLAG_CF].into_iter().zip(flags) {
                        self.set_flag(flag, value);
                    }
                    for flag in [FLAG_OF, FLAG_SF, FLAG_AF] {
                        self.set_flag(flag, false);
                    }
                }
            }
            // MOVMSKPS
            (0x50, _) if register => {
                let v = self.xmm[rm as usize];
                let signs = (0..4).fold(0, |m, i| m | (v[i] >> 31) << i);
                self.set_reg32(reg, signs);
            }
            (0x50, _) => self.raise_ud(),
            _ => {
                let scalar = scalar && sse::has_scalar(op);
                let address = (!register).then(|| self.operand_address(modbits, rm));
                let imm = if matches!(op, 0xC2 | 0xC6) {
                    self.fetch_u8()
                } else {
                    0
                };
                let b = if let Some((segment, offset)) = address {
                    if !scalar && !self.aligned(segment, offset) {
                        return 1;
                    }
                    let mut bytes = [0; 16];
                    self.read_block(segment, offset, &mut bytes[..if scalar { 4 } else { 16 }]);
                    if self.pending_fault.is_some() {
                        return 1;
                    }
                    from_bytes(&bytes)
                } else {
                    self.xmm[rm as usize]
                };
                let (v, exceptions) = sse::operate_any(op, scalar, self.xmm[r], b, imm, self.mxcsr);
                if self.sse_exceptions(exceptions) {
                    self.xmm[r] = v;
                }
            }
        }
        Self::sse_cycles(op, scalar)
    }

    /// Clock cycles until the next instruction of the kind can start
    pub(super) fn sse_cycles(op: u8, scalar: bool) -> u32 {
        match (op, scalar) {
            (0x51, true) => 29,
            (0x51, false) => 56,
            (0x5E, true) => 17,
            (0x5E, false) => 34,
            (_, true) => 1,
            (0x12..=0x17 | 0x2E | 0x2F | 0x50 | 0x54..=0x57, _) => 1,
            _ => 2,
        }
    }

    /// CVTPI2PS and CVTSI2SS
    fn integers_to_floats(&mut self, modbits: u8, reg: u8, rm: u8, scalar: bool) {
        // Those with an MMX register are MMX instructions too
        if !scalar && !self.fpu_ready() {
            return;
        }
        let count = if scalar { 1 } else { 2 };
        let from = if modbits != 0b11 {
            match self.load_xmm(modbits, rm, 4 * count, false) {
                Some(v) => [v[0], v[1]],
                None => return,
            }
        } else if scalar {
            [self.get_reg32(rm), 0]
        } else {
            dwords(self.fpu.mmx(rm))
        };
        let results = from.map(|v| sse::from_integer(v, self.mxcsr));
        let exceptions = results[..count].iter().fold(0, |e, r| e | r.1);
        if self.sse_exceptions(exceptions) {
            for (to, v) in self.xmm[reg as usize].iter_mut().zip(&results[..count]) {
                *to = v.0;
            }
        }
        if !scalar {
            self.fpu.start_mmx();
        }
    }

    /// CVTPS2PI and CVTSS2SI, and with truncation CVTTPS2PI and CVTTSS2SI
    fn floats_to_integers(&mut self, modbits: u8, reg: u8, rm: u8, scalar: bool, truncate: bool) {
        if !scalar && !self.fpu_ready() {
            return;
        }
        let count = if scalar { 1 } else { 2 };
        let from = if modbits != 0b11 {
            match self.load_xmm(modbits, rm, 4 * count, false) {
                Some(v) => v,
                None => return,
            }
        } else {
            self.xmm[rm as usize]
        };
        let results = [from[0], from[1]].map(|v| sse::to_integer(v, truncate, self.mxcsr));
        let exceptions = results[..count].iter().fold(0, |e, r| e | r.1);
        if !self.sse_exceptions(exceptions) {
            return;
        }
        if scalar {
            self.set_reg32(reg, results[0].0);
        } else {
            self.fpu.set_mmx(reg, qword(results[0].0, results[1].0));
            self.fpu.start_mmx();
        }
    }

    /// Execute one of the instructions that the Pentium III adds to MMX
    fn exec_new_mmx(&mut self, op: u8) -> u32 {
        if mmx::is_new_operation(op) {
            return self.exec_mmx(op);
        }
        if self.protected_mode.msw & CR0_EM != 0 {
            self.raise_ud();
            return 1;
        }
        if self.protected_mode.msw & CR0_TS != 0 {
            self.raise(pmode::EXC_NM, None);
            return 1;
        }
        if !self.fpu_ready() {
            return 1;
        }
        let modrm = self.fetch_u8();
        let (modbits, reg, rm) = Self::decode_modrm(modrm);
        let register = modbits == 0b11;
        // Only PSHUFW and PINSRW take both; MOVNTQ needs memory
        if register == (op == 0xE7) && !matches!(op, 0x70 | 0xC4) {
            self.raise_ud();
            return 1;
        }
        let address = (!register).then(|| self.operand_address(modbits, rm));
        let imm = if matches!(op, 0x70 | 0xC4 | 0xC5) {
            self.fetch_u8()
        } else {
            0
        };
        match op {
            // PSHUFW and PINSRW
            0x70 | 0xC4 => {
                let source = if let Some((segment, offset)) = address {
                    let mut bytes = [0; 8];
                    self.read_block(
                        segment,
                        offset,
                        &mut bytes[..if op == 0x70 { 8 } else { 2 }],
                    );
                    if self.pending_fault.is_some() {
                        return 1;
                    }
                    u64::from_le_bytes(bytes)
                } else if op == 0x70 {
                    self.fpu.mmx(rm)
                } else {
                    self.get_reg32(rm) as u64
                };
                let v = if op == 0x70 {
                    mmx::shuffle_words(source, imm)
                } else {
                    let shift = 16 * (imm & 3);
                    self.fpu.mmx(reg) & !(0xFFFF << shift) | (source & 0xFFFF) << shift
                };
                self.fpu.set_mmx(reg, v);
            }
            // PEXTRW
            0xC5 => {
                let v = self.fpu.mmx(rm) >> (16 * (imm & 3)) & 0xFFFF;
                self.set_reg32(reg, v as u32);
            }
            // PMOVMSKB
            0xD7 => {
                let signs = mmx::signs(self.fpu.mmx(rm));
                self.set_reg32(reg, signs);
            }
            // MOVNTQ
            0xE7 => {
                let (segment, offset) = address.expect("a memory operand");
                let v = self.fpu.mmx(reg).to_le_bytes();
                self.write_block(segment, offset, &v);
            }
            // MASKMOVQ: the bytes with a sign bit in the mask go to DS:EDI
            _ => {
                let (v, mask) = (self.fpu.mmx(reg), mmx::signs(self.fpu.mmx(rm)));
                let segment = self.get_segment_with_override(SEG_DS);
                let start = if self.addr32() {
                    self.di
                } else {
                    self.di & 0xFFFF
                };
                for i in (0..8).filter(|i| mask >> i & 1 != 0) {
                    let to = self.offset_add(start, i);
                    self.write(segment, to, (v >> (8 * i)) as u8);
                }
            }
        }
        if self.pending_fault.is_none() {
            self.fpu.start_mmx();
        }
        1
    }

    /// LDMXCSR and STMXCSR, with the address after the ModR/M byte
    pub(super) fn exec_mxcsr(&mut self, load: bool, (segment, offset): (usize, u32)) {
        if !self.sse_ready() {
            return;
        }
        if load {
            let v = self.read_u32(segment, offset);
            if self.pending_fault.is_none() {
                if v & !sse::MXCSR_BITS != 0 {
                    self.raise_gp(0);
                } else {
                    self.mxcsr = v;
                }
            }
        } else {
            self.write_u32(segment, offset, self.mxcsr);
        }
    }
}

pub(super) fn from_bytes(bytes: &[u8]) -> Xmm {
    std::array::from_fn(|i| {
        let b = &bytes[4 * i..4 * i + 4];
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    })
}
