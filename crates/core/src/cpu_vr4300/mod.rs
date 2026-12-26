//! NEC VR4300 (MIPS R4300i) CPU core, as used in the Nintendo 64.
//!
//! This is a complete interpreter for the VR4300 as seen by software:
//!
//! - 64-bit integer unit (MIPS III) with all arithmetic, branch, trap and
//!   load/store instructions, including LL/SC, LWL/LWR/LDL/LDR etc.
//! - Precise exception model: address errors, TLB refill / invalid /
//!   modification, overflow, traps, syscalls, breakpoints, reserved
//!   instructions, coprocessor unusable and floating point exceptions, with
//!   correct vectors (BEV, EXL, 32/64-bit TLB refill), EPC/BD handling and
//!   BadVAddr/Context/XContext/EntryHi updates.
//! - System control coprocessor (COP0) with the full register file, the
//!   unused-register latch, Count/Compare timer and the 32-entry joint TLB.
//! - Kernel/supervisor/user modes and 32/64-bit addressing.
//! - FPU (COP1) with FR=0/1 register layouts, all four rounding modes, IEEE
//!   exception flags and the VR4300's "unimplemented operation" behaviour for
//!   denormals, NaN inputs and out-of-range conversions.
//!
//! The core talks to the outside world through [`Vr4300Bus`] using physical
//! addresses only; address translation is done here, as on the real chip.
//!
//! - 16 KiB instruction cache and 8 KiB write-back data cache with the CACHE
//!   instruction (index/hit invalidate, write back, load/store tag, fill,
//!   create dirty exclusive).
//!
//! - Stalls for multi-cycle instructions, cache misses, write-backs and
//!   uncached reads (typical lengths, not measured per access).
//!
//! Not modelled (see TODO.md): load interlocks, a full write buffer and the
//! bus being busy with DMA.
//!
//! References:
//! - NEC VR4300 User's Manual (U10504EJ7V0UM00)
//! - MIPS R4000 Microprocessor User's Manual, 2nd ed.
//! - n64brew wiki: "VR4300", "COP0", "COP1"
//! - ares N64 core (ISC licence, Copyright (c) 2004-2025 ares team, Near et al):
//!   used as a behavioural reference for hardware quirks verified by
//!   n64-systemtest.

mod block;
mod cache;
mod cop0;
mod exec;
mod fpu;
#[cfg(vr4300_jit)]
mod jit;
mod tlb;

#[cfg(test)]
mod fuzz;
#[cfg(test)]
mod tests;

pub use block::Blocks;
pub use cache::{DCache, DLine, ICache, ILine};
pub use cop0::Cop0;
pub use fpu::Fpu;
pub use tlb::{Tlb, TlbEntry};

use serde::{Deserialize, Serialize};

// Pipeline stalls for memory outside the caches, in PClocks, while nothing
// else uses the memory (see [`Vr4300Bus::memory_wait`]). The usual figure for
// a miss on the Nintendo 64 is 640 ns until the value is in the cache; the
// others are estimates based on it.
/// Reading a 32-byte instruction cache line.
const ICACHE_FILL_PCLOCKS: u64 = 66;
/// Reading a 16-byte data cache line (640 ns at 93.75 MHz).
const DCACHE_FILL_PCLOCKS: u64 = 60;
/// Writing back a 16-byte data cache line.
const DCACHE_WRITEBACK_PCLOCKS: u64 = 40;
/// An uncached read. Uncached writes go to the write buffer and do not stall.
const UNCACHED_READ_PCLOCKS: u64 = 32;

/// Physical memory interface of the VR4300 (the SysAD bus).
///
/// Addresses are 32-bit physical addresses. Accesses are naturally aligned
/// for their size.
pub trait Vr4300Bus {
    fn read_u8(&mut self, paddr: u32) -> u8;
    fn read_u16(&mut self, paddr: u32) -> u16;
    fn read_u32(&mut self, paddr: u32) -> u32;
    fn read_u64(&mut self, paddr: u32) -> u64;
    fn write_u8(&mut self, paddr: u32, val: u8);
    fn write_u16(&mut self, paddr: u32, val: u16);
    fn write_u32(&mut self, paddr: u32, val: u32);
    fn write_u64(&mut self, paddr: u32, val: u64);

    /// Read the 32-byte instruction cache line at `paddr`: the same as
    /// eight [`Self::read_u32`].
    fn read_line32(&mut self, paddr: u32) -> [u32; 8] {
        std::array::from_fn(|n| self.read_u32(paddr + 4 * n as u32))
    }

    /// Read the 16-byte data cache line at `paddr`: the same as four
    /// [`Self::read_u32`].
    fn read_line16(&mut self, paddr: u32) -> [u8; 16] {
        let mut bytes = [0; 16];
        for (n, b) in bytes.as_chunks_mut().0.iter_mut().enumerate() {
            *b = self.read_u32(paddr + 4 * n as u32).to_be_bytes();
        }
        bytes
    }

    /// Write the 16-byte data cache line at `paddr`: the same as four
    /// [`Self::write_u32`].
    fn write_line16(&mut self, paddr: u32, bytes: &[u8; 16]) {
        for (n, &b) in bytes.as_chunks().0.iter().enumerate() {
            self.write_u32(paddr + 4 * n as u32, u32::from_be_bytes(b));
        }
    }

    /// Uncached SB: the RCP sees the whole 32-bit SysAD word, which carries
    /// the register's other bytes too (`reg << shift`). Defaults to a plain
    /// byte write.
    fn write_u8_reg(&mut self, paddr: u32, reg: u64) {
        self.write_u8(paddr, reg as u8);
    }

    /// Uncached SH, see [`Vr4300Bus::write_u8_reg`].
    fn write_u16_reg(&mut self, paddr: u32, reg: u64) {
        self.write_u16(paddr, reg as u16);
    }

    /// Account `cycles` PClocks executed by [`Vr4300::run_block`] without
    /// any other side effect. The block engine reports time before each
    /// memory access and at block end, so the bus sees the same time on
    /// every access as with single steps; the caller then does whatever it
    /// normally does per step (device sync, interrupt lines).
    fn advance(&mut self, _cycles: u32) {}

    /// PClocks a memory access now waits for other users of the memory, on
    /// top of its own duration.
    fn memory_wait(&self) -> u32 {
        0
    }

    /// Counter the bus increments on every access that can change device
    /// state visible to the CPU (interrupt lines). [`Vr4300::run_block`]
    /// ends a block after such an access. A bus that keeps the default
    /// must not change interrupt state on accesses.
    fn io_counter(&self) -> u32 {
        0
    }
}

/// Exception codes (Cause.ExcCode).
pub mod exc {
    pub const INT: u32 = 0;
    pub const MOD: u32 = 1;
    pub const TLBL: u32 = 2;
    pub const TLBS: u32 = 3;
    pub const ADEL: u32 = 4;
    pub const ADES: u32 = 5;
    pub const IBE: u32 = 6;
    pub const DBE: u32 = 7;
    pub const SYS: u32 = 8;
    pub const BP: u32 = 9;
    pub const RI: u32 = 10;
    pub const CPU: u32 = 11;
    pub const OV: u32 = 12;
    pub const TR: u32 = 13;
    pub const FPE: u32 = 15;
    pub const WATCH: u32 = 23;
}

/// Operating mode derived from Status (KSU/EXL/ERL).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Kernel,
    Supervisor,
    User,
}

/// FPU register use, derived from Status (CU1 and FR).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum FpuMode {
    /// Every FPU instruction raises an exception.
    Off = 0,
    /// Odd registers are the upper halves of the even ones.
    Half = 1,
    /// 32 registers of 64 bits.
    Full = 2,
}

/// Entries of the CPU's memory of code page translations.
const ITLB_ENTRIES: usize = 64;

/// Kind of memory access, for translation and exception selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    Fetch,
    Load,
    Store,
}

/// The VR4300 CPU.
pub struct Vr4300<B: Vr4300Bus> {
    /// General purpose registers (r0 is forced to zero after each instruction).
    pub gpr: [u64; 32],
    pub hi: u64,
    pub lo: u64,
    /// Address of the next instruction to execute.
    pub pc: u64,
    /// Address of the instruction after that (branch target once a branch
    /// has been executed).
    next_pc: u64,
    /// The instruction at `pc` is in a branch delay slot.
    next_in_delay: bool,
    /// Address of the instruction currently executing.
    cur_pc: u64,
    /// The instruction currently executing is in a delay slot.
    cur_in_delay: bool,
    /// Address of its branch, when it need not be the instruction before:
    /// the delay slot of a branch that is itself in a delay slot runs at
    /// the outer branch's target. Only set inside [`Self::step`].
    delay_branch: Option<u64>,
    /// Set when an exception was raised by the current instruction.
    exception_raised: bool,
    pub cop0: Cop0,
    pub tlb: Tlb,
    pub fpu: Fpu,
    pub icache: ICache,
    pub dcache: DCache,
    /// Cacheability of the address returned by the last `translate`.
    cached: bool,
    /// The page of that address can be read and written without another look
    /// at the translation (see [`cache::DTag::page`]).
    open_page: bool,
    /// Translations of TLB-mapped code pages, see [`Self::mapped_code`].
    itlb: [u64; ITLB_ENTRIES],
    /// User mode with Status.RE: data and instruction accesses see memory
    /// in little-endian order (address XOR within each doubleword).
    reverse_endian: bool,
    /// COP2 has no unit on the N64, but its transfer instructions latch data.
    cop2_latch: u64,
    /// Load-linked flag.
    ll_bit: bool,
    /// Current operating mode and addressing width, recomputed when Status changes.
    mode: Mode,
    addr64: bool,
    /// How Status lets instructions use the FPU registers.
    fpu_mode: FpuMode,
    /// Pipeline clocks (PClock, 93.75 MHz) executed.
    pub cycles: u64,
    /// How many of them were stalls: every other one executed an
    /// instruction.
    stalled: u64,
    /// Odd PClock pending for the Count register (Count runs at PClock / 2).
    count_half: bool,
    /// Translated code blocks (see [`Self::run_block`]).
    pub blocks: Blocks,
    /// Memory bus.
    pub bus: B,
}

/// State of a [`Vr4300`] in a save state. Translated code is not part of it.
#[derive(Clone, Serialize, Deserialize)]
pub struct Vr4300State {
    gpr: [u64; 32],
    hi: u64,
    lo: u64,
    pc: u64,
    next_pc: u64,
    next_in_delay: bool,
    cur_pc: u64,
    cur_in_delay: bool,
    cop0: Cop0,
    tlb: Tlb,
    fpu: Fpu,
    #[serde(with = "crate::serde_state::big_array")]
    icache: [ILine; 512],
    #[serde(with = "crate::serde_state::big_array")]
    dcache: [DLine; 512],
    cop2_latch: u64,
    ll_bit: bool,
    cycles: u64,
    count_half: bool,
}

impl<B: Vr4300Bus> Vr4300<B> {
    /// Everything the CPU remembers between two instructions.
    pub fn save_state(&self) -> Vr4300State {
        Vr4300State {
            gpr: self.gpr,
            hi: self.hi,
            lo: self.lo,
            pc: self.pc,
            next_pc: self.next_pc,
            next_in_delay: self.next_in_delay,
            // The instruction before only matters when it is the branch the
            // next one belongs to. Otherwise the state would depend on how
            // the CPU got here: native code does not keep track of it.
            cur_pc: if self.next_in_delay {
                self.cur_pc
            } else {
                self.pc.wrapping_sub(4)
            },
            cur_in_delay: self.next_in_delay && self.cur_in_delay,
            cop0: self.cop0.clone(),
            tlb: self.tlb.clone(),
            fpu: self.fpu.clone(),
            icache: *self.icache.lines,
            dcache: std::array::from_fn(|idx| self.dcache.line(idx)),
            cop2_latch: self.cop2_latch,
            ll_bit: self.ll_bit,
            cycles: self.cycles,
            count_half: self.count_half,
        }
    }

    /// Continue from a saved state. The bus is restored separately.
    pub fn load_state(&mut self, state: Vr4300State) {
        self.gpr = state.gpr;
        self.gpr[0] = 0;
        self.hi = state.hi;
        self.lo = state.lo;
        self.pc = state.pc;
        self.next_pc = state.next_pc;
        self.next_in_delay = state.next_in_delay;
        self.cur_pc = state.cur_pc;
        self.cur_in_delay = state.cur_in_delay;
        self.exception_raised = false;
        self.cop0 = state.cop0;
        self.tlb = state.tlb;
        self.fpu = state.fpu;
        self.icache.load(&state.icache);
        for (idx, line) in state.dcache.iter().enumerate() {
            self.dcache.set_line(idx, line);
        }
        self.cop2_latch = state.cop2_latch;
        self.ll_bit = state.ll_bit;
        self.cycles = state.cycles;
        self.count_half = state.count_half;
        self.translation_changed();
        self.update_mode();
    }

    /// Create a CPU in its cold-reset state.
    pub fn new(bus: B) -> Self {
        let mut cpu = Self {
            gpr: [0; 32],
            hi: 0,
            lo: 0,
            pc: 0,
            next_pc: 0,
            next_in_delay: false,
            cur_pc: 0,
            cur_in_delay: false,
            delay_branch: None,
            exception_raised: false,
            cop0: Cop0::new(),
            tlb: Tlb::new(),
            fpu: Fpu::new(),
            icache: ICache::new(),
            dcache: DCache::new(),
            cached: false,
            open_page: false,
            itlb: [0; ITLB_ENTRIES],
            reverse_endian: false,
            cop2_latch: 0,
            ll_bit: false,
            mode: Mode::Kernel,
            addr64: false,
            fpu_mode: FpuMode::Off,
            cycles: 0,
            stalled: 0,
            count_half: false,
            blocks: Blocks::new(),
            bus,
        };
        cpu.reset();
        cpu
    }

    /// Cold reset: start executing at the reset vector 0xBFC00000.
    pub fn reset(&mut self) {
        self.gpr = [0; 32];
        self.hi = 0;
        self.lo = 0;
        self.cur_pc = 0;
        self.cur_in_delay = false;
        self.delay_branch = None;
        self.exception_raised = false;
        self.cop0 = Cop0::new();
        self.tlb = Tlb::new();
        self.fpu = Fpu::new();
        self.icache.load(&[ILine::default(); 512]);
        self.dcache = DCache::new();
        self.cop2_latch = 0;
        self.ll_bit = false;
        self.cycles = 0;
        self.count_half = false;
        self.translation_changed();
        self.set_pc(0xFFFF_FFFF_BFC0_0000);
        self.update_mode();
    }

    /// Jump to `addr` with an empty pipeline (no delay slot pending).
    pub fn set_pc(&mut self, addr: u64) {
        self.pc = addr;
        self.next_pc = addr.wrapping_add(4);
        self.next_in_delay = false;
    }

    /// Current operating mode.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Set or clear one of the external interrupt lines IP2..IP6 (bit 2..6)
    /// in Cause. IP7 is the internal timer and IP0/IP1 are software bits.
    pub fn set_interrupt_line(&mut self, bit: u32, level: bool) {
        let mask = 1u64 << (8 + bit);
        if level {
            self.cop0.cause |= mask;
        } else {
            self.cop0.cause &= !mask;
        }
    }

    /// Recompute the operating mode after Status was changed directly.
    pub fn update_mode_public(&mut self) {
        self.update_mode();
    }

    /// Recompute mode and addressing width from Status.
    pub(crate) fn update_mode(&mut self) {
        let status = self.cop0.status;
        let exl_erl = status & 0b110 != 0;
        self.mode = if exl_erl {
            Mode::Kernel
        } else {
            match (status >> 3) & 3 {
                0 => Mode::Kernel,
                1 => Mode::Supervisor,
                _ => Mode::User,
            }
        };
        self.reverse_endian = self.mode == Mode::User && status & (1 << 25) != 0;
        let addr64 = match self.mode {
            Mode::Kernel => status & (1 << 7) != 0,
            Mode::Supervisor => status & (1 << 6) != 0,
            Mode::User => status & (1 << 5) != 0,
        };
        if addr64 != self.addr64 {
            self.addr64 = addr64;
            self.translation_changed();
        }
        self.fpu_mode = match (status & (1 << 29) != 0, status & (1 << 26) != 0) {
            (false, _) => FpuMode::Off,
            (true, false) => FpuMode::Half,
            (true, true) => FpuMode::Full,
        };
    }

    /// The TLB, the address space identifier or the addressing width
    /// changed: forget what was derived from them.
    pub(crate) fn translation_changed(&mut self) {
        self.itlb = [0; ITLB_ENTRIES];
        self.dcache.translation_changed();
    }

    /// 64-bit operations are allowed in kernel mode or with 64-bit addressing.
    #[inline]
    pub(crate) fn allow64(&self) -> bool {
        self.mode == Mode::Kernel || self.addr64
    }

    /// Execute one instruction (or take one interrupt). Returns PClocks used.
    pub fn step(&mut self) -> u32 {
        let start = self.cycles;
        self.exception_raised = false;
        self.delay_branch = Some(self.cur_pc);
        self.cur_pc = self.pc;
        self.cur_in_delay = self.next_in_delay;

        if self.cop0.interrupt_ready() {
            self.cycles += 1;
            self.raise(exc::INT);
        } else {
            // Advance the pipeline before executing: branches overwrite next_pc.
            self.pc = self.next_pc;
            self.next_pc = self.next_pc.wrapping_add(4);
            self.next_in_delay = false;
            self.cycles += 1;

            if self.cur_pc & 3 != 0 {
                self.set_bad_vaddr(self.cur_pc);
                self.raise(exc::ADEL);
            } else if let Some(paddr) = self.translate(self.cur_pc, Access::Fetch) {
                let paddr = if self.reverse_endian {
                    paddr ^ 4
                } else {
                    paddr
                };
                let instr = if self.cached {
                    self.icache_fetch(self.cur_pc, paddr)
                } else {
                    self.stall_memory(UNCACHED_READ_PCLOCKS);
                    self.bus.read_u32(paddr)
                };
                self.execute(instr);
                self.gpr[0] = 0;
            }
        }

        self.delay_branch = None;
        self.cop0.tick_random();
        let elapsed = self.cycles - start;
        self.advance_count(elapsed);
        elapsed as u32
    }

    /// True when the CPU sits at the top of a `b .` (0x1000FFFF) or `j .`
    /// loop with a NOP delay slot in RDRAM, via KSEG0/KSEG1 or a cached
    /// TLB-mapped page (libultra's idle thread; games such as South Park
    /// run theirs mapped, as a jump).
    /// Such a loop has no side effects, so the caller may fast-forward it
    /// with [`Self::skip_idle`] until an interrupt is due. The loop is
    /// recognised once it has run one iteration (see [`Self::just_looped_back`]).
    pub fn in_idle_loop(&mut self) -> bool {
        if !self.just_looped_back() {
            return false;
        }
        self.at_idle_loop()
    }

    /// True when the last step was the delay slot of a branch back to the
    /// instruction before it (`b .`). Cheap filter for [`Self::in_idle_loop`]
    /// so the per-instruction check needs no memory reads.
    #[inline(always)]
    pub fn just_looped_back(&self) -> bool {
        self.cur_pc == self.pc.wrapping_add(4)
    }

    /// [`Self::in_idle_loop`] without the [`Self::just_looped_back`] filter.
    pub fn at_idle_loop(&mut self) -> bool {
        if self.next_in_delay || self.next_pc != self.pc.wrapping_add(4) {
            return false;
        }
        let pc = self.pc;
        let paddr = if (0xFFFF_FFFF_8000_0000..=0xFFFF_FFFF_BFFF_FFF8).contains(&pc) {
            pc as u32 & 0x1FFF_FFFF
        } else if self.mode == Mode::Kernel && pc & 0xFFF <= 0xFF8 {
            // Both instructions in one cached page: fetches hit the cache.
            match self.mapped_code(pc) {
                Some(paddr) => paddr,
                None => return false,
            }
        } else {
            return false;
        };
        if paddr >= 0x0080_0000 || self.reverse_endian {
            return false;
        }
        let w = self.bus.read_u32(paddr);
        let jump_self = w >> 26 == 2
            && (pc.wrapping_add(4) & !0x0FFF_FFFF) | (((w & 0x03FF_FFFF) as u64) << 2) == pc;
        (w == 0x1000_FFFF || jump_self) && self.bus.read_u32(paddr + 4) == 0
    }

    /// Fast-forward an idle loop by `pclocks` pipeline clocks (one
    /// instruction per clock): advances the cycle counter, Count/Compare and
    /// Random exactly as executing the loop would. `pclocks` must be even so
    /// the loop ends at the same instruction.
    pub fn skip_idle(&mut self, pclocks: u64) {
        debug_assert!(pclocks.is_multiple_of(2));
        self.cycles += pclocks;
        // After at most 64 steps Random is inside its cycle: 31..=Wired
        // (32 - Wired values), or 31..=0 then 63..=Wired (96 - Wired values)
        // when Wired > 31.
        let wired = self.cop0.wired & 0x3F;
        let period = if wired <= 31 { 32 - wired } else { 96 - wired };
        let n = if pclocks > 64 {
            64 + (pclocks - 64) % period
        } else {
            pclocks
        };
        self.cop0.tick_random_n(n);
        self.advance_count(pclocks);
    }

    /// Pipeline clocks until Count reaches Compare.
    pub fn cycles_until_timer(&self) -> u64 {
        let ticks = self
            .cop0
            .compare
            .wrapping_sub(self.cop0.count)
            .wrapping_sub(1) as u64
            + 1;
        2 * ticks - self.count_half as u64
    }

    /// Advance Count by `pclocks / 2` and raise the timer interrupt when it
    /// reaches Compare.
    fn advance_count(&mut self, pclocks: u64) {
        let total = pclocks + self.count_half as u64;
        self.count_half = total & 1 != 0;
        let ticks = total >> 1;
        if ticks == 0 {
            return;
        }
        let count = self.cop0.count;
        let remaining = self.cop0.compare.wrapping_sub(count).wrapping_sub(1) as u64 + 1;
        if ticks >= remaining {
            self.cop0.cause |= 1 << 15;
        }
        self.cop0.count = count.wrapping_add(ticks as u32);
    }

    /// Add extra pipeline clocks for multi-cycle operations.
    #[inline]
    pub(crate) fn stall(&mut self, pclocks: u64) {
        self.cycles += pclocks;
        self.stalled += pclocks;
    }

    /// Stall for a memory access of `pclocks` outside the caches.
    #[inline]
    fn stall_memory(&mut self, pclocks: u64) {
        let wait = self.bus.memory_wait();
        self.stall(pclocks + u64::from(wait));
    }

    // ------------------------------------------------------------------
    // Branch helpers (called while executing the branch instruction)
    // ------------------------------------------------------------------

    /// Address of the delay slot of the executing branch, which its target
    /// is relative to. Like in [`Self::link_address`], this is the outer
    /// branch target when the branch is in a delay slot itself.
    #[inline]
    pub(crate) fn delay_slot_pc(&self) -> u64 {
        self.pc
    }

    /// Return address written by JAL/JALR/BxxAL: the address after the
    /// instruction that will execute next. Normally `cur_pc + 8`, but inside
    /// a delay slot it is the outer branch target + 4.
    #[inline]
    pub(crate) fn link_address(&self) -> u64 {
        self.pc.wrapping_add(4)
    }

    #[inline]
    pub(crate) fn branch(&mut self, target: u64) {
        self.next_pc = target;
        self.next_in_delay = true;
    }

    #[inline]
    pub(crate) fn no_branch(&mut self) {
        self.next_in_delay = true;
    }

    /// Branch-likely not taken: the delay slot is nullified.
    #[inline]
    pub(crate) fn skip_delay_slot(&mut self) {
        self.pc = self.next_pc;
        self.next_pc = self.next_pc.wrapping_add(4);
        self.next_in_delay = false;
    }

    // ------------------------------------------------------------------
    // Exceptions
    // ------------------------------------------------------------------

    pub(crate) fn raise(&mut self, code: u32) {
        self.raise_full(code, 0, false);
    }

    pub(crate) fn raise_cop_unusable(&mut self, cop: u32) {
        self.raise_full(exc::CPU, cop, false);
    }

    /// Take an exception for the current instruction.
    pub(crate) fn raise_full(&mut self, code: u32, coprocessor: u32, tlb_refill: bool) {
        let status = self.cop0.status;
        let exl = status & 2 != 0;
        let bev = status & (1 << 22) != 0;
        let base: u64 = if bev {
            0xFFFF_FFFF_BFC0_0200
        } else {
            0xFFFF_FFFF_8000_0000
        };
        let offset = if tlb_refill && !exl {
            if self.addr64 {
                0x080
            } else {
                0x000
            }
        } else {
            0x180
        };

        if !exl {
            let bd = self.cur_in_delay;
            self.cop0.epc = if bd {
                self.delay_branch.unwrap_or(self.cur_pc.wrapping_sub(4))
            } else {
                self.cur_pc
            };
            if bd {
                self.cop0.cause |= 1 << 31;
            } else {
                self.cop0.cause &= !(1 << 31);
            }
            self.cop0.status |= 2;
        }
        self.cop0.cause = (self.cop0.cause & !0x3000_007C)
            | ((code as u64 & 0x1F) << 2)
            | ((coprocessor as u64 & 3) << 28);

        self.set_pc(base + offset);
        self.exception_raised = true;
        self.update_mode();
    }

    /// Record the faulting address of an address/TLB exception.
    pub(crate) fn set_bad_vaddr(&mut self, vaddr: u64) {
        let canonical = self.translated_vaddr(vaddr);
        // 32-bit user mode reports the ignored address bits only in part,
        // unless bit 31 makes it an address error.
        let (badvaddr, vaddr) = if canonical != vaddr && vaddr & 0x8000_0000 == 0 {
            (vaddr & 0x3FFF_FF00_FFFF_FFFF, canonical)
        } else {
            (vaddr, vaddr)
        };
        self.cop0.badvaddr = badvaddr;
        self.cop0.set_entryhi_vpn(vaddr);
        self.cop0.set_context_badvpn(vaddr);
    }

    // ------------------------------------------------------------------
    // Address translation
    // ------------------------------------------------------------------

    /// The address that takes part in translation: 32-bit user mode ignores
    /// the upper half.
    #[inline]
    fn translated_vaddr(&self, vaddr: u64) -> u64 {
        if self.mode == Mode::User && !self.addr64 {
            vaddr as i32 as i64 as u64
        } else {
            vaddr
        }
    }

    /// Translate `vaddr` for `access`, raising the appropriate exception on
    /// failure. Alignment is checked by the callers.
    pub(crate) fn translate(&mut self, vaddr: u64, access: Access) -> Option<u32> {
        // Fast path: kernel mode KSEG0/KSEG1 (the overwhelming majority).
        if (0xFFFF_FFFF_8000_0000..=0xFFFF_FFFF_BFFF_FFFF).contains(&vaddr)
            && self.mode == Mode::Kernel
        {
            self.cached = vaddr & 0x2000_0000 == 0 && self.kseg0_cached();
            self.open_page = true;
            return Some(vaddr as u32 & 0x1FFF_FFFF);
        }
        self.open_page = false;
        match self.segment(vaddr) {
            Segment::Direct(paddr, cached) => {
                self.cached = cached;
                Some(paddr)
            }
            Segment::Mapped => {
                let asid = self.cop0.entryhi as u8;
                match self.tlb.lookup_mut(self.translated_vaddr(vaddr), asid) {
                    tlb::Lookup::Hit {
                        paddr,
                        dirty,
                        cached,
                    } => {
                        if access == Access::Store && !dirty {
                            self.set_bad_vaddr(vaddr);
                            self.raise(exc::MOD);
                            None
                        } else {
                            self.cached = cached;
                            self.open_page = dirty && self.mode == Mode::Kernel;
                            Some(paddr)
                        }
                    }
                    tlb::Lookup::Invalid => {
                        self.set_bad_vaddr(vaddr);
                        let code = if access == Access::Store {
                            exc::TLBS
                        } else {
                            exc::TLBL
                        };
                        self.raise(code);
                        None
                    }
                    tlb::Lookup::Miss => {
                        self.set_bad_vaddr(vaddr);
                        let code = if access == Access::Store {
                            exc::TLBS
                        } else {
                            exc::TLBL
                        };
                        self.raise_full(code, 0, true);
                        None
                    }
                }
            }
            Segment::Invalid => {
                self.set_bad_vaddr(vaddr);
                self.raise(if access == Access::Store {
                    exc::ADES
                } else {
                    exc::ADEL
                });
                None
            }
        }
    }

    /// Translate without side effects (for debuggers). Returns `None` if the
    /// address is not mapped.
    pub fn translate_debug(&self, vaddr: u64) -> Option<u32> {
        match self.segment(vaddr) {
            Segment::Direct(p, _) => Some(p),
            Segment::Mapped => match self
                .tlb
                .lookup(self.translated_vaddr(vaddr), self.cop0.entryhi as u8)
            {
                tlb::Lookup::Hit { paddr, .. } => Some(paddr),
                _ => None,
            },
            Segment::Invalid => None,
        }
    }

    fn segment(&self, vaddr: u64) -> Segment {
        if !self.addr64 {
            // 32-bit addressing: the low half selects the segment. Mapped
            // addresses below 0x8000_0000 need not be sign-extended; the TLB
            // compares the whole address (see `translated_vaddr` for user
            // mode, where the upper half is ignored).
            let v = vaddr as u32;
            if v & 0x8000_0000 != 0 && vaddr as i32 as i64 as u64 != vaddr {
                return Segment::Invalid;
            }
            return match self.mode {
                Mode::Kernel => match v {
                    0x0000_0000..=0x7FFF_FFFF => Segment::Mapped,
                    0x8000_0000..=0x9FFF_FFFF => {
                        Segment::Direct(v & 0x1FFF_FFFF, self.kseg0_cached())
                    }
                    0xA000_0000..=0xBFFF_FFFF => Segment::Direct(v & 0x1FFF_FFFF, false),
                    _ => Segment::Mapped,
                },
                Mode::Supervisor => match v {
                    0x0000_0000..=0x7FFF_FFFF => Segment::Mapped,
                    0xC000_0000..=0xDFFF_FFFF => Segment::Mapped,
                    _ => Segment::Invalid,
                },
                Mode::User => match v {
                    0x0000_0000..=0x7FFF_FFFF => Segment::Mapped,
                    _ => Segment::Invalid,
                },
            };
        }
        match self.mode {
            Mode::Kernel => match vaddr {
                0x0000_0000_0000_0000..=0x0000_00FF_FFFF_FFFF => Segment::Mapped,
                0x4000_0000_0000_0000..=0x4000_00FF_FFFF_FFFF => Segment::Mapped,
                0x8000_0000_0000_0000..=0xBFFF_FFFF_FFFF_FFFF => {
                    // xkphys: bits 58..32 must be zero (cache attribute in 61..59)
                    if vaddr & 0x07FF_FFFF_0000_0000 == 0 {
                        Segment::Direct(vaddr as u32, (vaddr >> 59) & 7 != 2)
                    } else {
                        Segment::Invalid
                    }
                }
                0xC000_0000_0000_0000..=0xC000_00FF_7FFF_FFFF => Segment::Mapped,
                0xFFFF_FFFF_8000_0000..=0xFFFF_FFFF_9FFF_FFFF => {
                    Segment::Direct(vaddr as u32 & 0x1FFF_FFFF, self.kseg0_cached())
                }
                0xFFFF_FFFF_A000_0000..=0xFFFF_FFFF_BFFF_FFFF => {
                    Segment::Direct(vaddr as u32 & 0x1FFF_FFFF, false)
                }
                0xFFFF_FFFF_C000_0000..=0xFFFF_FFFF_FFFF_FFFF => Segment::Mapped,
                _ => Segment::Invalid,
            },
            Mode::Supervisor => match vaddr {
                0x0000_0000_0000_0000..=0x0000_00FF_FFFF_FFFF => Segment::Mapped,
                0x4000_0000_0000_0000..=0x4000_00FF_FFFF_FFFF => Segment::Mapped,
                0xFFFF_FFFF_C000_0000..=0xFFFF_FFFF_DFFF_FFFF => Segment::Mapped,
                _ => Segment::Invalid,
            },
            Mode::User => match vaddr {
                0x0000_0000_0000_0000..=0x0000_00FF_FFFF_FFFF => Segment::Mapped,
                _ => Segment::Invalid,
            },
        }
    }

    // ------------------------------------------------------------------
    // Data memory access
    // ------------------------------------------------------------------

    /// Check alignment and translate a data address.
    pub(crate) fn data_paddr(&mut self, vaddr: u64, size: u64, access: Access) -> Option<u32> {
        if vaddr & (size - 1) != 0 {
            self.set_bad_vaddr(vaddr);
            self.raise(if access == Access::Store {
                exc::ADES
            } else {
                exc::ADEL
            });
            return None;
        }
        self.translate(vaddr, access)
    }

    pub(crate) fn load_u8(&mut self, vaddr: u64) -> Option<u8> {
        let x = self.re_xor(1);
        self.load_u8_x(vaddr, x)
    }

    /// Load with an explicit physical address XOR (reverse-endian lanes).
    pub(crate) fn load_u8_x(&mut self, vaddr: u64, xor: u32) -> Option<u8> {
        let p = self.data_paddr(vaddr, 1, Access::Load)? ^ xor;
        Some(if self.cached {
            let l = self.dcache_line(vaddr, p);
            u8::from_be_bytes(self.dcache.read(l, p))
        } else {
            self.stall_memory(UNCACHED_READ_PCLOCKS);
            self.bus.read_u8(p)
        })
    }

    pub(crate) fn load_u16(&mut self, vaddr: u64) -> Option<u16> {
        let x = self.re_xor(2);
        self.load_u16_x(vaddr, x)
    }

    /// Load with an explicit physical address XOR (reverse-endian lanes).
    pub(crate) fn load_u16_x(&mut self, vaddr: u64, xor: u32) -> Option<u16> {
        let p = self.data_paddr(vaddr, 2, Access::Load)? ^ xor;
        Some(if self.cached {
            let l = self.dcache_line(vaddr, p);
            u16::from_be_bytes(self.dcache.read(l, p))
        } else {
            self.stall_memory(UNCACHED_READ_PCLOCKS);
            self.bus.read_u16(p)
        })
    }

    pub(crate) fn load_u32(&mut self, vaddr: u64) -> Option<u32> {
        let x = self.re_xor(4);
        self.load_u32_x(vaddr, x)
    }

    /// Load with an explicit physical address XOR (reverse-endian lanes).
    pub(crate) fn load_u32_x(&mut self, vaddr: u64, xor: u32) -> Option<u32> {
        let p = self.data_paddr(vaddr, 4, Access::Load)? ^ xor;
        Some(if self.cached {
            let l = self.dcache_line(vaddr, p);
            u32::from_be_bytes(self.dcache.read(l, p))
        } else {
            self.stall_memory(UNCACHED_READ_PCLOCKS);
            self.bus.read_u32(p)
        })
    }

    pub(crate) fn load_u64(&mut self, vaddr: u64) -> Option<u64> {
        let x = self.re_xor(8);
        self.load_u64_x(vaddr, x)
    }

    /// Load with an explicit physical address XOR (reverse-endian lanes).
    pub(crate) fn load_u64_x(&mut self, vaddr: u64, xor: u32) -> Option<u64> {
        let p = self.data_paddr(vaddr, 8, Access::Load)? ^ xor;
        Some(if self.cached {
            let l = self.dcache_line(vaddr, p);
            u64::from_be_bytes(self.dcache.read(l, p))
        } else {
            self.stall_memory(UNCACHED_READ_PCLOCKS);
            self.bus.read_u64(p)
        })
    }

    /// Store the low bits of register value `reg`.
    pub(crate) fn store_u8(&mut self, vaddr: u64, reg: u64) -> bool {
        match self.data_paddr(vaddr, 1, Access::Store) {
            Some(p) => {
                let p = p ^ self.re_xor(1);
                if self.cached {
                    self.write_data_u8(vaddr, p, reg as u8);
                } else {
                    self.bus.write_u8_reg(p, reg);
                }
                true
            }
            None => false,
        }
    }

    /// Store the low bits of register value `reg`.
    pub(crate) fn store_u16(&mut self, vaddr: u64, reg: u64) -> bool {
        match self.data_paddr(vaddr, 2, Access::Store) {
            Some(p) => {
                let p = p ^ self.re_xor(2);
                if self.cached {
                    self.write_data_u16(vaddr, p, reg as u16);
                } else {
                    self.bus.write_u16_reg(p, reg);
                }
                true
            }
            None => false,
        }
    }

    pub(crate) fn store_u32(&mut self, vaddr: u64, v: u32) -> bool {
        match self.data_paddr(vaddr, 4, Access::Store) {
            Some(p) => {
                let p = p ^ self.re_xor(4);
                self.write_data_u32(vaddr, p, v);
                true
            }
            None => false,
        }
    }

    pub(crate) fn store_u64(&mut self, vaddr: u64, v: u64) -> bool {
        match self.data_paddr(vaddr, 8, Access::Store) {
            Some(p) => {
                let p = p ^ self.re_xor(8);
                self.write_data_u64(vaddr, p, v);
                true
            }
            None => false,
        }
    }

    /// Store through the data cache when the last translation was cacheable.
    pub(crate) fn write_data_u8(&mut self, vaddr: u64, p: u32, v: u8) {
        if self.cached {
            self.dcache_store(vaddr, p, [v]);
        } else {
            self.bus.write_u8(p, v);
        }
    }

    fn write_data_u16(&mut self, vaddr: u64, p: u32, v: u16) {
        if self.cached {
            self.dcache_store(vaddr, p, v.to_be_bytes());
        } else {
            self.bus.write_u16(p, v);
        }
    }

    fn write_data_u32(&mut self, vaddr: u64, p: u32, v: u32) {
        if self.cached {
            self.dcache_store(vaddr, p, v.to_be_bytes());
        } else {
            self.bus.write_u32(p, v);
        }
    }

    fn write_data_u64(&mut self, vaddr: u64, p: u32, v: u64) {
        if self.cached {
            self.dcache_store(vaddr, p, v.to_be_bytes());
        } else {
            self.bus.write_u64(p, v);
        }
    }

    // ------------------------------------------------------------------
    // Caches
    // ------------------------------------------------------------------

    /// Address XOR applied to an access of `size` bytes in reverse-endian
    /// mode (the VR4300 bus is 64 bits wide).
    #[inline]
    pub(crate) fn re_xor(&self, size: u32) -> u32 {
        if self.reverse_endian {
            (8 - size) & 7
        } else {
            0
        }
    }

    /// KSEG0 cacheability from Config.K0.
    #[inline]
    fn kseg0_cached(&self) -> bool {
        self.cop0.config & 7 != 2
    }

    /// Fetch an instruction word through the instruction cache.
    #[inline]
    fn icache_fetch(&mut self, vaddr: u64, paddr: u32) -> u32 {
        let idx = ICache::index(vaddr);
        if !self.icache.lines[idx].hit(paddr) {
            self.icache_fill(idx, paddr);
        }
        self.icache.lines[idx].words[(paddr >> 2) as usize & 7]
    }

    fn icache_fill(&mut self, idx: usize, paddr: u32) {
        self.stall_memory(ICACHE_FILL_PCLOCKS);
        let base = ICache::line_addr(idx, cache::tag_of(paddr));
        let words = self.bus.read_line32(base);
        self.icache.fill(idx, base, words);
    }

    fn icache_writeback(&mut self, idx: usize) {
        let line = self.icache.lines[idx];
        let base = ICache::line_addr(idx, line.tag);
        for (n, w) in line.words.iter().enumerate() {
            self.bus.write_u32(base + 4 * n as u32, *w);
        }
    }

    /// Make the data cache line for `vaddr`/`paddr` resident (writing back a
    /// dirty victim) and return its index.
    #[inline]
    fn dcache_line(&mut self, vaddr: u64, paddr: u32) -> usize {
        let idx = DCache::index(vaddr);
        if !self.dcache.hit(idx, paddr) {
            self.dcache_replace(idx, paddr);
        }
        if self.open_page {
            self.dcache.reached_at(idx, vaddr);
        }
        idx
    }

    fn dcache_replace(&mut self, idx: usize, paddr: u32) {
        let old = self.dcache.tags[idx];
        if old.valid && old.dirty {
            self.dcache_writeback(idx);
        }
        self.stall_memory(DCACHE_FILL_PCLOCKS);
        let base = DCache::line_addr(idx, cache::tag_of(paddr));
        let bytes = self.bus.read_line16(base);
        self.dcache.fill(idx, base, &bytes);
    }

    fn dcache_writeback(&mut self, idx: usize) {
        self.stall_memory(DCACHE_WRITEBACK_PCLOCKS);
        let base = DCache::line_addr(idx, self.dcache.tags[idx].tag);
        self.bus.write_line16(base, self.dcache.bytes(idx));
    }

    #[inline]
    fn dcache_store<const N: usize>(&mut self, vaddr: u64, paddr: u32, data: [u8; N]) {
        let idx = self.dcache_line(vaddr, paddr);
        self.dcache.write(idx, paddr, data);
    }

    /// Write back every dirty data cache line (e.g. before saving state or
    /// when a debugger wants RAM to reflect the CPU's view).
    pub fn flush_dcache(&mut self) {
        for idx in 0..512 {
            if self.dcache.tags[idx].valid && self.dcache.tags[idx].dirty {
                self.dcache_writeback(idx);
                self.dcache.tags[idx].dirty = false;
            }
        }
    }

    /// Execute a CACHE operation (`op` = instruction bits 20..16).
    pub(crate) fn cache_op(&mut self, op: u32, vaddr: u64, paddr: u32) {
        let tag = cache::tag_of(paddr);
        match op {
            0x00 => {
                // I: index invalidate
                let l = &mut self.icache.lines[ICache::index(vaddr)];
                l.tag = tag;
                l.valid = false;
                self.icache.retagged(ICache::index(vaddr));
            }
            0x04 => {
                // I: index load tag
                let l = self.icache.lines[ICache::index(vaddr)];
                self.cop0.taglo = cache::tag_lo(l.tag, if l.valid { 2 } else { 0 });
            }
            0x08 => {
                // I: index store tag
                let taglo = self.cop0.taglo;
                let l = &mut self.icache.lines[ICache::index(vaddr)];
                l.tag = cache::tag_from_tag_lo(taglo);
                l.valid = taglo & 0x80 != 0;
                self.icache.retagged(ICache::index(vaddr));
            }
            0x10 => {
                // I: hit invalidate
                let l = &mut self.icache.lines[ICache::index(vaddr)];
                if l.hit(paddr) {
                    l.valid = false;
                    self.icache.retagged(ICache::index(vaddr));
                }
            }
            0x14 => {
                // I: fill
                self.icache_fill(ICache::index(vaddr), paddr);
            }
            0x18 => {
                // I: hit write back
                let idx = ICache::index(vaddr);
                if self.icache.lines[idx].hit(paddr) {
                    self.icache_writeback(idx);
                }
            }
            0x01 => {
                // D: index write back invalidate
                let idx = DCache::index(vaddr);
                let l = self.dcache.tags[idx];
                if l.valid && l.dirty {
                    self.dcache_writeback(idx);
                }
                // The dirty flag stays set and counts again if INDEX_STORE_TAG
                // makes the line valid.
                self.dcache
                    .set_tag(idx, if l.valid { tag } else { l.tag }, false);
            }
            0x05 => {
                // D: index load tag
                let l = self.dcache.tags[DCache::index(vaddr)];
                self.cop0.taglo = cache::tag_lo(l.tag, if l.valid { 3 } else { 0 });
            }
            0x09 => {
                // D: index store tag
                let taglo = self.cop0.taglo;
                self.dcache.set_tag(
                    DCache::index(vaddr),
                    cache::tag_from_tag_lo(taglo),
                    taglo & 0x80 != 0,
                );
            }
            0x0D => {
                // D: create dirty exclusive (no fill). Despite the name the
                // line only becomes dirty with the first store.
                let idx = DCache::index(vaddr);
                if !self.dcache.hit(idx, paddr) {
                    let l = self.dcache.tags[idx];
                    if l.valid && l.dirty {
                        self.dcache_writeback(idx);
                    }
                    self.dcache.set_tag(idx, tag, true);
                    self.dcache.tags[idx].dirty = false;
                }
            }
            0x11 => {
                // D: hit invalidate
                let idx = DCache::index(vaddr);
                if self.dcache.hit(idx, paddr) {
                    self.dcache.set_tag(idx, tag, false);
                }
            }
            0x15 | 0x19 => {
                // D: hit write back (invalidate)
                let idx = DCache::index(vaddr);
                if self.dcache.hit(idx, paddr) {
                    if self.dcache.tags[idx].dirty {
                        self.dcache_writeback(idx);
                    }
                    if op == 0x15 {
                        self.dcache.set_tag(idx, tag, false);
                    } else {
                        self.dcache.tags[idx].dirty = false;
                    }
                }
            }
            _ => {
                // Secondary cache operations (S/SD) do nothing on the VR4300.
            }
        }
    }

    /// Read a word through the current address translation without side
    /// effects on CPU state (for debuggers and tracers).
    pub fn read_u32_debug(&mut self, vaddr: u64) -> Option<u32> {
        let p = self.translate_debug(vaddr)?;
        Some(self.bus.read_u32(p))
    }
}

enum Segment {
    /// Unmapped: physical address and cacheability.
    Direct(u32, bool),
    Mapped,
    Invalid,
}
