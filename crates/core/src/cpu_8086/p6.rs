//! The instructions that came with the P6 family, as the Pentium II has them:
//! CMOVcc, FCMOVcc, FCOMI and its relatives, SYSENTER and SYSEXIT, FXSAVE and
//! FXRSTOR, RDPMC and UD2.
//!
//! Not there: the performance counters stand still, and the processor says
//! with CPUID that it has no local APIC, machine check, memory type range
//! registers or addresses above 4 GB.
//!
//! References: Intel 64 and IA-32 SDM volume 2 (instruction set) and volume 3,
//! sections 4.3 (4 MB pages) and 4.10 (global pages); Intel AP-485 (CPUID). The
//! flags of FCOMI and the exceptions of FCMOVcc were measured on a Core
//! processor.

use super::*;
use crate::x87::P6Outcome;

/// CR4 PCE: RDPMC in every ring
const CR4_PCE: u32 = 1 << 8;
/// The bits of CR4 that a Pentium II has here: those of the Pentium, PGE, PCE
/// and OSFXSR
pub(super) const CR4_P6: u32 = CR4_PENTIUM | paging::CR4_PGE | CR4_PCE | 1 << 9;

const MSR_SYSENTER_CS: u32 = 0x174;
const MSR_SYSENTER_ESP: u32 = 0x175;
const MSR_SYSENTER_EIP: u32 = 0x176;
/// The first of the two performance counters
const MSR_PERF_COUNTER: u32 = 0xC1;

/// What FXSAVE writes, without the part that is only for SSE
const FXSAVE_SIZE: usize = 160;

/// CPUID function 1: family 6, model 5, stepping 2
pub(super) const SIGNATURE: u32 = 0x0652;
/// CPUID function 1, EDX: FPU, PSE, TSC, MSR, CMPXCHG8B, SYSENTER, PGE, CMOV,
/// MMX and FXSAVE
pub(super) const FEATURES: u32 = 0x0180_A939;
/// CPUID function 2, EAX and EDX: two caches of 16 KB, 512 KB of second level
/// cache, and the TLBs
pub(super) const CACHES: (u32, u32) = (0x0302_0101, 0x0C04_0843);

impl<M: Memory8086> Cpu8086<M> {
    /// Two-byte instructions of the P6 family. None if it is another one.
    pub(super) fn exec_p6_0f(&mut self) -> Option<u32> {
        if !self.model.supports_p6_instructions() {
            return None;
        }
        let op2 = self.read(SEG_CS, self.ip);
        if !matches!(op2, 0x0B | 0x33..=0x35 | 0x40..=0x4F | 0xAE) {
            return None;
        }
        self.fetch_u8();
        let cycles = match op2 {
            // UD2
            0x0B => {
                self.raise_ud();
                2
            }
            0x33 => self.rdpmc(),
            0x34 => self.sysenter(),
            0x35 => self.sysexit(),
            0xAE => self.fx_state(),
            _ => self.cmov(op2),
        };
        self.cycles += cycles as u64;
        Some(cycles)
    }

    /// CMOVcc reg, r/m: the memory is read, and can fault, in any case
    fn cmov(&mut self, op2: u8) -> u32 {
        let modrm = self.fetch_u8();
        let (modbits, reg, rm) = Self::decode_modrm(modrm);
        let moves = self.check_condition(op2 & 15);
        if self.operand_size_override {
            let v = self.read_rm32(modbits, rm);
            if moves && self.pending_fault.is_none() {
                self.set_reg32(reg, v);
            }
        } else {
            let v = self.read_rm16(modbits, rm);
            if moves && self.pending_fault.is_none() {
                self.set_reg16(reg, v);
            }
        }
        1
    }

    /// RDPMC: the counters have what WRMSR put there
    fn rdpmc(&mut self) -> u32 {
        if self.cr4 & CR4_PCE == 0 && !self.check_cpl0() {
            return 2;
        }
        if self.cx > 1 {
            self.raise_gp(0);
            return 2;
        }
        let v = self.msr(MSR_PERF_COUNTER + self.cx);
        self.ax = v as u32;
        self.dx = (v >> 32) as u32 & 0xFF;
        10
    }

    fn msr(&self, index: u32) -> u64 {
        self.msrs.get(&index).copied().unwrap_or(0)
    }

    /// SYSENTER: to ring 0, at the address in the model-specific registers
    fn sysenter(&mut self) -> u32 {
        let cs = self.msr(MSR_SYSENTER_CS) as u16 & !3;
        if !self.in_protected_mode() || cs == 0 {
            self.raise_gp(0);
            return 2;
        }
        self.flags &= !(pmode::FLAG_VM | FLAG_IF);
        self.flat_code_and_stack(cs, cs.wrapping_add(8), 0);
        self.sp = self.msr(MSR_SYSENTER_ESP) as u32;
        self.ip = self.msr(MSR_SYSENTER_EIP) as u32;
        20
    }

    /// SYSEXIT: to ring 3, at EDX with the stack at ECX
    fn sysexit(&mut self) -> u32 {
        let cs = self.msr(MSR_SYSENTER_CS) as u16 & !3;
        if !self.in_protected_mode() || cs == 0 || self.cpl() != 0 {
            self.raise_gp(0);
            return 2;
        }
        self.flat_code_and_stack(cs.wrapping_add(16), cs.wrapping_add(24), 3);
        self.sp = self.cx;
        self.ip = self.dx;
        20
    }

    /// CS and SS with 32-bit segments of 4 GB. No descriptor is read.
    fn flat_code_and_stack(&mut self, cs: u16, ss: u16, ring: u8) {
        for (index, selector, access) in [(SEG_CS, cs, 0x9B), (SEG_SS, ss, 0x93)] {
            let selector = selector | ring as u16;
            self.set_seg_value(index, selector);
            self.seg_cache[index] = SegmentCache {
                selector,
                base: 0,
                limit: u32::MAX,
                access: access | ring << 5,
                flags: 0xC,
                valid: true,
                real_mode: false,
            };
        }
        self.cache_dirty = true;
    }

    /// FXSAVE and FXRSTOR
    fn fx_state(&mut self) -> u32 {
        let modrm = self.fetch_u8();
        let (modbits, reg, rm) = Self::decode_modrm(modrm);
        if modbits == 0b11 || reg > 1 {
            self.raise_ud();
            return 2;
        }
        // CR0.EM and CR0.TS
        if self.protected_mode.msw & 0x0C != 0 {
            self.raise(pmode::EXC_NM, None);
            return 2;
        }
        let (segment, offset) = self.operand_address(modbits, rm);
        if self.linear(segment, offset) & 15 != 0 {
            self.raise_gp(0);
            return 2;
        }
        let mut image = [0; FXSAVE_SIZE];
        if reg == 0 {
            self.fpu.fxsave(&mut image);
            // The gap is MXCSR, which came with SSE
            self.write_block(segment, offset, &image[..24]);
            let registers = self.offset_add(offset, 32);
            self.write_block(segment, registers, &image[32..]);
        } else {
            self.read_block(segment, offset, &mut image);
            if self.pending_fault.is_none() {
                self.fpu.fxrstor(&image);
            }
        }
        60
    }

    /// FCMOVcc, FCOMI, FCOMIP, FUCOMI and FUCOMIP
    pub(super) fn exec_esc_p6(&mut self, opcode: u8, modrm: u8) -> u32 {
        let flags = self.flags;
        let set = |mask| flags & mask != 0;
        let condition = match modrm >> 3 & 3 {
            0 => set(FLAG_CF),
            1 => set(FLAG_ZF),
            2 => set(FLAG_CF | FLAG_ZF),
            _ => set(FLAG_PF),
        };
        if let P6Outcome::Flags { zf, pf, cf } = self.fpu.execute_p6(opcode, modrm, condition) {
            for (flag, value) in [
                (FLAG_ZF, zf),
                (FLAG_PF, pf),
                (FLAG_CF, cf),
                (FLAG_OF, false),
                (FLAG_SF, false),
                (FLAG_AF, false),
            ] {
                self.set_flag(flag, value);
            }
        }
        1
    }
}
