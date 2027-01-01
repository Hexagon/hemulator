//! The instructions that came with the P6 family, as the Pentium II has them:
//! CMOVcc, FCMOVcc, FCOMI and its relatives, SYSENTER and SYSEXIT, FXSAVE and
//! FXRSTOR, RDPMC and UD2, and its model-specific registers.
//!
//! There are no caches, so the memory types (MTRR and PAT) only keep what is
//! written to them, and there is never a machine check to report. The performance
//! counters are always 0. The local APIC is turned off and stays off, as the BIOS
//! left it on many boards for one processor; CPUID then says that there is none.
//!
//! References: Intel 64 and IA-32 SDM volume 2 (instruction set) and volume 3,
//! chapters 4 (paging), 11 (memory types) and 15 (machine check); Intel AP-485
//! (CPUID). The
//! flags of FCOMI and the exceptions of FCMOVcc were measured on a Core
//! processor.

use super::*;
use crate::x87::P6Outcome;

/// CR4 PCE: RDPMC in every ring
const CR4_PCE: u32 = 1 << 8;
/// The bits of CR4 that a Pentium II has here
const CR4_P6: u32 = CR4_PENTIUM | paging::CR4_PAE | paging::CR4_PGE | CR4_PCE | p3::CR4_OSFXSR;

const MSR_SYSENTER_CS: u32 = 0x174;
const MSR_SYSENTER_ESP: u32 = 0x175;
const MSR_SYSENTER_EIP: u32 = 0x176;
/// The two performance counters. They are 0 whatever is written to them, so that a system that
/// tries them leaves them alone. If Linux believed in them, it would use RDPMC, which the
/// processor of the host refuses in a virtual machine: it stopped at the end of a shutdown.
const MSR_PERF_COUNTERS: std::ops::RangeInclusive<u32> = 0xC1..=0xC2;

const MSR_APIC_BASE: u32 = 0x1B;
/// Memory type range registers: how many there are, and the first and last ones
const MSR_MTRR_CAP: u32 = 0xFE;
/// Page attribute table: the memory types that page table entries choose from
const MSR_PAT: u32 = 0x277;
/// Machine check: how many banks of registers there are
const MSR_MCG_CAP: u32 = 0x179;
const MSR_MCG_STATUS: u32 = 0x17A;
/// The control, status, address and miscellaneous registers of five banks
const MSR_MC_BANKS: std::ops::Range<u32> = 0x400..0x414;

/// The registers that say what kind of memory is where: the type of all that no range has,
/// eight ranges with a start and a mask, those with a fixed address below 1 MB, and the PAT
pub const MEMORY_TYPE_REGISTERS: [u32; 29] = [
    0x2FF, 0x200, 0x201, 0x202, 0x203, 0x204, 0x205, 0x206, 0x207, 0x208, 0x209, 0x20A, 0x20B,
    0x20C, 0x20D, 0x20E, 0x20F, 0x250, 0x258, 0x259, 0x268, 0x269, 0x26A, 0x26B, 0x26C, 0x26D,
    0x26E, 0x26F, MSR_PAT,
];

/// What FXSAVE writes for the FPU and MMX, and where the XMM registers follow
const FXSAVE_SIZE: usize = 160;
/// Where it has MXCSR. After that comes the mask of its bits, which is 0 on the
/// Pentium III.
const FXSAVE_MXCSR: u32 = 24;

/// CPUID function 1: family 6, model 5, stepping 2
pub(super) const SIGNATURE: u32 = 0x0652;
/// CPUID function 1, EDX: FPU, PSE, TSC, MSR, PAE, machine check exception,
/// CMPXCHG8B, SYSENTER, MTRR, PGE, machine check registers, CMOV, PAT, PSE-36,
/// MMX and FXSAVE
pub(super) const FEATURES: u32 = 0x0183_F9F9;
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
        if !matches!(op2, 0x0B | 0x18..=0x1F | 0x33..=0x35 | 0x40..=0x4F | 0xAE) {
            return None;
        }
        self.fetch_u8();
        let cycles = match op2 {
            // UD2
            0x0B => {
                self.raise_ud();
                2
            }
            // Set aside for hints, which do nothing. The Pentium III made the first of
            // them PREFETCH.
            0x18..=0x1F => {
                let (modbits, _, rm) = Self::decode_modrm(self.fetch_u8());
                if modbits != 0b11 {
                    self.operand_address(modbits, rm);
                }
                1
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

    /// RDPMC: the counters are 0
    fn rdpmc(&mut self) -> u32 {
        if self.cr4 & CR4_PCE == 0 && !self.check_cpl0() {
            return 2;
        }
        if self.cx > 1 {
            self.raise_gp(0);
            return 2;
        }
        self.ax = 0;
        self.dx = 0;
        10
    }

    /// The bits of CR4 that can be set
    pub(super) fn cr4_bits(&self) -> u32 {
        if self.model.supports_sse_instructions() {
            CR4_P6 | p3::CR4_OSXMMEXCPT
        } else if self.model.supports_p6_instructions() {
            CR4_P6
        } else if self.model.supports_3dnow_instructions() {
            CR4_PENTIUM | paging::CR4_PGE
        } else {
            CR4_PENTIUM
        }
    }

    /// A model-specific register
    pub(super) fn msr(&self, index: u32) -> u64 {
        if MSR_PERF_COUNTERS.contains(&index) && self.model.supports_p6_instructions() {
            return 0;
        }
        if let Some(v) = self.msrs.get(&index) {
            return *v;
        }
        if !self.model.supports_p6_instructions() {
            return 0;
        }
        match index {
            // Its address; the processor that starts first, turned off
            MSR_APIC_BASE => 0xFEE0_0100,
            // Eight ranges, those with a fixed address, and write combining
            MSR_MTRR_CAP => 0x508,
            MSR_PAT => 0x0007_0406_0007_0406,
            // Five banks and a register that turns them on
            MSR_MCG_CAP => 0x105,
            _ => 0,
        }
    }

    /// Whether WRMSR can put a value there; #GP if not
    pub(super) fn may_write_msr(&self, index: u32, value: u64) -> bool {
        if !self.model.supports_p6_instructions() {
            return true;
        }
        match index {
            MSR_MTRR_CAP | MSR_MCG_CAP => false,
            MSR_APIC_BASE => value == self.msr(MSR_APIC_BASE),
            // Eight memory types
            MSR_PAT => value
                .to_le_bytes()
                .iter()
                .all(|t| matches!(t, 0 | 1 | 4..=7)),
            MSR_MCG_STATUS => value < 8,
            // The status of a bank can only be cleared
            _ if MSR_MC_BANKS.contains(&index) && index % 4 == 1 => value == 0,
            _ => true,
        }
    }

    /// Say what kind of memory is where, as the BIOS of a PC with a P6 processor does. Windows
    /// leaves the registers alone when the BIOS has not turned them on, and then tells
    /// drivers that there is no write combining. Some take no for an answer badly.
    pub fn set_up_memory_types(&mut self, ram: u32) {
        const WRITE_PROTECT: u64 = 0x0505_0505_0505_0505;
        const WRITE_BACK: u64 = 0x0606_0606_0606_0606;
        const ON: u64 = 0x800;
        const FIXED_RANGES_ON: u64 = 0x400;
        /// Of the memory modules. Two ranges or more are left for the system.
        const STEP: u32 = 16 << 20;
        if !self.model.supports_p6_instructions() {
            return;
        }
        // A program can start the BIOS again by a jump, and those of the last system are there.
        for register in MEMORY_TYPE_REGISTERS {
            self.msrs.remove(&register);
        }
        let (mut at, mut left) = (0, ram.next_multiple_of(STEP));
        let mut ranges = 0x200..0x210;
        while left != 0 {
            // The largest ones first, so that each starts at a multiple of its size
            let size = 1 << left.ilog2();
            let mask = 0xF_FFFF_FFFF & !(size as u64 - 1);
            for value in [at | 6, mask | ON] {
                let register = ranges.next().expect("at most six ranges for 1 GB");
                self.msrs.insert(register, value);
            }
            at += size as u64;
            left -= size;
        }
        // 640 KB of memory, and the ROMs of the display adapter and the BIOS
        for register in [0x250, 0x258] {
            self.msrs.insert(register, WRITE_BACK);
        }
        for register in [0x268, 0x26E, 0x26F] {
            self.msrs.insert(register, WRITE_PROTECT);
        }
        self.msrs.insert(0x2FF, ON | FIXED_RANGES_ON);
    }

    /// The values of [`MEMORY_TYPE_REGISTERS`], if the processor has them
    pub fn memory_types(&self) -> Option<[u64; 29]> {
        let has_them = self.model.supports_p6_instructions();
        has_them.then(|| MEMORY_TYPE_REGISTERS.map(|register| self.msr(register)))
    }

    pub fn set_memory_types(&mut self, values: &[u64; 29]) {
        self.msrs
            .extend(MEMORY_TYPE_REGISTERS.into_iter().zip(*values));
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
    pub(super) fn flat_code_and_stack(&mut self, cs: u16, ss: u16, ring: u8) {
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

    /// FXSAVE and FXRSTOR, and LDMXCSR, STMXCSR and SFENCE of the Pentium III
    fn fx_state(&mut self) -> u32 {
        let modrm = self.fetch_u8();
        let (modbits, reg, rm) = Self::decode_modrm(modrm);
        if self.model.supports_sse_instructions() {
            match (modbits, reg) {
                // SFENCE: writes are never out of order here
                (0b11, 7) => return 1,
                (0..=2, 2 | 3) => {
                    let address = self.operand_address(modbits, rm);
                    self.exec_mxcsr(reg == 2, address);
                    return 4;
                }
                _ => {}
            }
        }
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
        // The registers of SSE are saved for the systems that know about them
        let sse = self.sse_available();
        let mxcsr = self.offset_add(offset, FXSAVE_MXCSR);
        let xmm = self.offset_add(offset, FXSAVE_SIZE as u32);
        let mut image = [0; FXSAVE_SIZE];
        let mut registers = [0; 128];
        if reg == 0 {
            self.fpu.fxsave(&mut image);
            self.write_block(segment, offset, &image[..24]);
            let floats = self.offset_add(offset, 32);
            self.write_block(segment, floats, &image[32..]);
            if sse {
                self.write_u32(segment, mxcsr, self.mxcsr);
                self.write_u32(segment, self.offset_add(mxcsr, 4), 0);
                for (to, v) in registers.chunks_mut(4).zip(self.xmm.iter().flatten()) {
                    to.copy_from_slice(&v.to_le_bytes());
                }
                self.write_block(segment, xmm, &registers);
            }
        } else {
            self.read_block(segment, offset, &mut image);
            let mut control = self.mxcsr;
            if sse {
                control = self.read_u32(segment, mxcsr);
                self.read_block(segment, xmm, &mut registers);
                if control & !sse::MXCSR_BITS != 0 {
                    self.raise_gp(0);
                }
            }
            if self.pending_fault.is_none() {
                self.fpu.fxrstor(&image);
                if sse {
                    self.mxcsr = control;
                    for (v, from) in self.xmm.iter_mut().zip(registers.chunks(16)) {
                        *v = p3::from_bytes(from);
                    }
                }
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
