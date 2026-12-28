//! Runs of instructions: [`Vr4300::run_block`] executes cached kernel code
//! without the per-instruction overhead of [`Vr4300::step`].
//!
//! Code that runs often is compiled to native code (`jit.rs`); the rest is
//! interpreted here, straight from the instruction cache. Both leave exactly
//! the state single steps leave, whatever the instruction a run stops at, so
//! results do not depend on which of them ran a piece of code or on when the
//! compiler thread was done with it.
//!
//! A run is equivalent to calling `step` once per instruction, provided the
//! caller keeps its own per-step work to the ends of runs:
//!
//! - The caller passes a cycle budget: the run stops at the first
//!   instruction that reaches it, so device syncs and scanline ends happen at
//!   the same instruction as with single steps.
//! - No interrupt becomes pending unnoticed: a run stops at the instruction
//!   where Count reaches Compare and after any bus access the bus reports as
//!   I/O ([`Vr4300Bus::io_counter`]), so that the caller can update the
//!   external interrupt lines, and looks for interrupts itself after
//!   exceptions and after COP0 instructions that can let one in.
//! - Count and Random advance in bulk; they are brought up to date before
//!   any COP0 instruction that could tell, as software has no other way to
//!   read them.
//! - Cycles are reported to the bus with [`Vr4300Bus::advance`] before each
//!   memory access that leaves the CPU, so the bus sees the same time as with
//!   single steps.
//!
//! RAM writes are not visible to instruction fetch until the cache line is
//! filled again, as on the real CPU: the interpreter reads the cache, and
//! native code checks that every line it runs holds what it was made from.

use super::{ICache, Mode, Vr4300, Vr4300Bus, ITLB_ENTRIES};

/// With fewer cycles left than this, a run ends in the interpreter: entering
/// native code costs more than interpreting the last few instructions.
const SHORT_RUN: u64 = 16;

/// Bookkeeping of the run in progress.
#[derive(Clone, Copy, Default)]
pub(crate) struct Run {
    /// Cycle count that ends the run.
    pub(crate) end: u64,
    /// The same as far as the caller's budget is concerned; `end` is earlier
    /// when Count reaches Compare first.
    budget_end: u64,
    /// Cycles reported to the bus.
    bus_cycles: u64,
    /// Cycles, and stalls among them, applied to Count and Random.
    timed_cycles: u64,
    timed_stalls: u64,
    /// I/O counter of the bus when the run started.
    io: u32,
    /// Cycles at which native code last started and finished the fetch of a
    /// cache line. The fetch is part of the instruction after it.
    fetch: (u64, u64),
}

/// The run engine's part of a CPU.
pub struct Blocks {
    /// Run code in blocks at all (off: every instruction goes through `step`).
    pub enabled: bool,
    pub(crate) run: Run,
    /// The next run starts where runs keep starting (the target of a jump,
    /// or after an instruction that always ends a run), and not somewhere in
    /// the middle of code because time was up there.
    entry: bool,
    #[cfg(vr4300_jit)]
    pub(crate) native: super::jit::Native,
}

impl Blocks {
    pub(crate) fn new() -> Self {
        Self {
            enabled: true,
            run: Run::default(),
            entry: true,
            #[cfg(vr4300_jit)]
            native: super::jit::Native::new(),
        }
    }

    /// Whether hot code is compiled to native code: blocks are enabled, the
    /// host supports the recompiler and it has not been turned off or failed
    /// to start.
    pub fn jit_active(&self) -> bool {
        #[cfg(vr4300_jit)]
        {
            self.enabled && self.native.enabled()
        }
        #[cfg(not(vr4300_jit))]
        {
            false
        }
    }

    /// Turn native code on or off (everything is interpreted without it).
    pub fn set_jit(&mut self, on: bool) {
        #[cfg(vr4300_jit)]
        self.native.enable(on);
        #[cfg(not(vr4300_jit))]
        let _ = on;
    }
}

/// Why a piece of a run ended.
pub(crate) enum Pause {
    /// The next instruction may start native code. `true`: it was jumped to.
    Entry(bool),
    /// Mode, interrupts or timers may have changed.
    Check,
    /// The run is over.
    Stop,
}

/// Instruction is a load, store or CACHE (can touch the bus).
#[inline(always)]
pub(crate) fn is_memory(w: u32) -> bool {
    let op = w >> 26;
    op == 0x1A || op == 0x1B || op >= 0x20
}

impl<B: Vr4300Bus> Vr4300<B> {
    /// Run instructions starting at `pc`, stopping no later than the one at
    /// which `budget` PClocks have elapsed. Returns the PClocks used, already
    /// reported to the bus with [`Vr4300Bus::advance`], or `None` (nothing
    /// executed) when the CPU must take a single [`Self::step`] instead.
    ///
    /// The run also stops wherever the caller may have work to do between
    /// instructions: after an I/O access and after a jump back to the
    /// previous instruction (a possible idle loop, see
    /// [`Self::in_idle_loop`]).
    pub fn run_block(&mut self, budget: u32) -> Option<u32> {
        if !self.blocks.enabled {
            return None;
        }
        let start = self.cycles;
        self.blocks.run = Run {
            end: start,
            budget_end: start + u64::from(budget),
            bus_cycles: start,
            timed_cycles: start,
            timed_stalls: self.stalled,
            io: self.bus.io_counter(),
            fetch: (start, start),
        };
        self.run();
        if self.cycles == start {
            return None;
        }
        self.run_timers(self.cycles, self.stalled);
        self.bus
            .advance((self.cycles - self.blocks.run.bus_cycles) as u32);
        Some((self.cycles - start) as u32)
    }

    fn run(&mut self) {
        #[cfg(vr4300_jit)]
        self.blocks.native.collect(false);
        let mut entry = std::mem::replace(&mut self.blocks.entry, false);
        loop {
            // Only COP0 instructions and exceptions change these.
            if self.mode != Mode::Kernel || !self.kseg0_cached() || self.cop0.interrupt_ready() {
                return;
            }
            self.set_run_end();
            loop {
                if self.cycles >= self.blocks.run.end {
                    return;
                }
                match self.run_piece(entry) {
                    Pause::Entry(jumped) => entry = jumped,
                    Pause::Check => break,
                    Pause::Stop => return,
                }
            }
            entry = true;
        }
    }

    /// The run ends with the caller's budget, or at the instruction where
    /// Count reaches Compare.
    fn set_run_end(&mut self) {
        let to_compare = self.cycles_until_timer();
        let run = &mut self.blocks.run;
        run.end = run.budget_end.min(run.timed_cycles + to_compare);
    }

    /// Bring Count and Random up to the time at which `cycles` had passed,
    /// `stalled` of them stalls.
    fn run_timers(&mut self, cycles: u64, stalled: u64) {
        let run = &mut self.blocks.run;
        let pclocks = cycles - run.timed_cycles;
        let instructions = pclocks - (stalled - run.timed_stalls);
        run.timed_cycles = cycles;
        run.timed_stalls = stalled;
        self.cop0.tick_random_n(instructions);
        self.advance_count(pclocks);
    }

    /// Execute at least one instruction. `entry`: runs keep starting at the
    /// current one.
    #[inline(always)]
    fn run_piece(&mut self, entry: bool) -> Pause {
        #[cfg(vr4300_jit)]
        if !self.next_in_delay {
            if let Some(code) = self.native_code(entry) {
                return self.run_native(code);
            }
        }
        #[cfg(not(vr4300_jit))]
        let _ = entry;
        self.interpret()
    }

    /// Interpret at least one instruction, then go on until one that may
    /// start native code or until the run has to pause.
    fn interpret(&mut self) -> Pause {
        loop {
            let pc = self.pc;
            let before = self.instruction_start(self.cycles);
            let stalled = self.stalled - (self.cycles - before);
            // Anything else is for `step`, with its exceptions.
            let Some(paddr) = self.cached_code(pc) else {
                return Pause::Stop;
            };
            let line = ICache::index(pc);
            let fill = !self.icache.lines[line].hit(paddr);
            if fill {
                self.report_cycles(before);
                self.icache_fill(line, paddr);
            }
            let w = self.icache.lines[line].words[(paddr >> 2) as usize & 7];

            self.delay_branch = self.next_in_delay.then_some(self.cur_pc);
            self.cur_pc = pc;
            self.cur_in_delay = self.next_in_delay;
            self.pc = self.next_pc;
            self.next_pc = self.next_pc.wrapping_add(4);
            self.next_in_delay = false;
            self.cycles += 1;
            let op = w >> 26;
            if op == 0x10 {
                // COP0 can read Count and Random.
                self.run_timers(before, stalled);
            }
            let memory = is_memory(w);
            if memory {
                self.report_cycles(before);
            }
            self.exception_raised = false;
            self.execute(w);
            self.gpr[0] = 0;

            if (memory || fill) && self.io_happened() {
                return Pause::Stop;
            }
            if self.exception_raised || op == 0x10 || op == 0x2F {
                return Pause::Check;
            }
            let left = self.blocks.run.end.saturating_sub(self.cycles);
            if left == 0 {
                return Pause::Stop;
            }
            let jumped = self.pc != pc.wrapping_add(4);
            if self.cur_in_delay || jumped {
                if self.just_looped_back() {
                    self.blocks.entry = true;
                    return Pause::Stop;
                }
                if left >= SHORT_RUN {
                    return Pause::Entry(jumped);
                }
            }
        }
    }

    /// When the instruction that executes from `cycles` on started: before
    /// its cache line was fetched.
    #[inline(always)]
    fn instruction_start(&self, cycles: u64) -> u64 {
        let (start, end) = self.blocks.run.fetch;
        if cycles == end {
            start
        } else {
            cycles
        }
    }

    /// Tell the bus that `cycles` have passed.
    #[inline(always)]
    fn report_cycles(&mut self, cycles: u64) {
        let run = &mut self.blocks.run;
        self.bus.advance((cycles - run.bus_cycles) as u32);
        run.bus_cycles = cycles;
    }

    /// The last instruction accessed a device: the caller has to look at the
    /// interrupt lines.
    #[inline(always)]
    fn io_happened(&mut self) -> bool {
        let io = self.bus.io_counter() != self.blocks.run.io;
        // The same instruction will stop many a run.
        self.blocks.entry |= io;
        io
    }

    /// Physical address of the code at `pc`, if kernel mode fetches it
    /// through the instruction cache without an exception.
    #[inline(always)]
    fn cached_code(&mut self, pc: u64) -> Option<u32> {
        if pc & 3 != 0 {
            return None;
        }
        if (0xFFFF_FFFF_8000_0000..=0xFFFF_FFFF_9FFF_FFFF).contains(&pc) {
            return Some(pc as u32 & 0x1FFF_FFFF);
        }
        self.mapped_code(pc)
    }

    /// Physical address of TLB-mapped code at `pc` (kernel mode, 32-bit
    /// addressing) in a cached page, as instruction fetch would translate
    /// it; `None` for anything else (unmapped, uncached, a TLB miss: `step`
    /// takes those, with their exceptions).
    #[inline]
    pub(super) fn mapped_code(&mut self, pc: u64) -> Option<u32> {
        let v = pc as u32;
        if self.addr64 || v as i32 as u64 != pc || (0x8000_0000..=0xBFFF_FFFF).contains(&v) {
            return None;
        }
        let known = self.itlb[itlb_index(v)];
        if known & 1 != 0 && (known >> 32) as u32 == v & !0xFFF {
            return Some(known as u32 & !0xFFF | v & 0xFFF);
        }
        match self.tlb.lookup_mut(pc, self.cop0.entryhi as u8) {
            super::tlb::Lookup::Hit {
                paddr,
                cached: true,
                ..
            } => {
                self.itlb[itlb_index(v)] = itlb_entry(v, paddr);
                Some(paddr)
            }
            _ => None,
        }
    }
}

/// Where [`Vr4300::itlb`] has the page of `vaddr`.
#[inline(always)]
pub(crate) fn itlb_index(vaddr: u32) -> usize {
    (vaddr >> 12) as usize % ITLB_ENTRIES
}

/// What it has there when the page is mapped to that of `paddr`.
#[inline(always)]
pub(crate) fn itlb_entry(vaddr: u32, paddr: u32) -> u64 {
    u64::from(vaddr & !0xFFF) << 32 | u64::from(paddr & !0xFFF) | 1
}

#[cfg(vr4300_jit)]
mod native {
    use super::super::block::{is_memory, Pause};
    use super::super::cache::{ICache, CODE_MEMORY};
    use super::super::fpu::Quick;
    use super::super::jit::{Call, Exit, Found, Memory, Region, STOPPED};
    use super::super::{FpuMode, Vr4300, Vr4300Bus};

    impl<B: Vr4300Bus> Vr4300<B> {
        /// Native code for the current instruction, if there is any.
        /// `entry`: runs keep starting here, so there should be.
        #[inline(always)]
        pub(super) fn native_code(&mut self, entry: bool) -> Option<usize> {
            match self.blocks.native.code_at(self.pc) {
                Some(code) => Some(code),
                None => self.find_native(self.pc, entry),
            }
        }

        /// Native code for `pc` that has lost its place in the dispatch table
        /// to other code, or is not there yet.
        fn find_native(&mut self, pc: u64, entry: bool) -> Option<usize> {
            if !self.blocks.native.is_hot(pc, entry) {
                return None;
            }
            let paddr = self.cached_code(pc)?;
            let (_, id) = self.code_line(pc, paddr)?;
            match self.blocks.native.find(pc as u32, id, self.fpu_mode) {
                Found::Code(code) => Some(code),
                Found::Nothing => None,
                Found::New => {
                    let region = self.code_region(pc, paddr);
                    self.blocks.native.request::<B>(region);
                    None
                }
            }
        }

        /// The eight words that are, or would be, in the instruction cache
        /// for `vaddr`/`paddr`, and the number of these contents.
        fn code_line(&mut self, vaddr: u64, paddr: u32) -> Option<([u32; 8], u32)> {
            let idx = ICache::index(vaddr);
            let line = &self.icache.lines[idx];
            let (words, id) = if line.hit(paddr) {
                (line.words, self.icache.ids[idx])
            } else if (paddr as usize) < CODE_MEMORY {
                let base = paddr & !31;
                let words = self.bus.read_line32(base);
                (words, self.icache.number(base, &words))
            } else {
                return None;
            };
            (id != 0).then_some((words, id))
        }

        /// The code from `pc` on, for the compiler.
        fn code_region(&mut self, pc: u64, paddr: u32) -> Region {
            let mapped = pc as u32 >> 29 != 4;
            let mut region = Region::new(pc as u32, mapped.then_some(paddr), self.fpu_mode);
            let (mut vaddr, mut paddr) = (pc, paddr);
            while !region.is_full() {
                let Some((words, id)) = self.code_line(vaddr, paddr) else {
                    break;
                };
                region.add_line(&words[(vaddr as usize & 31) / 4..], id);
                let step = 32 - (vaddr as u32 & 31);
                vaddr += u64::from(step);
                paddr += step;
                // The next page can be anywhere.
                if mapped && vaddr & 0xFFF == 0 {
                    break;
                }
            }
            region
        }

        /// Run native code, starting with `code` for the current instruction.
        pub(super) fn run_native(&mut self, code: usize) -> Pause {
            let mut code = code;
            loop {
                let from = self.pc;
                let end = self.blocks.run.end;
                let left = (end - self.cycles) as i64;
                // SAFETY: compiled for this CPU type with its field offsets.
                // Nothing else uses the CPU while native code runs.
                let left = unsafe {
                    let enter = self.blocks.native.enter();
                    enter((self as *mut Self).cast(), left, from, code)
                };
                let exit = self.blocks.native.exit();
                if matches!(exit, Exit::Stored | Exit::Filled | Exit::Check) {
                    // A helper left the state behind.
                    if exit == Exit::Filled {
                        return self.interpret();
                    }
                    if exit == Exit::Check {
                        return Pause::Check;
                    }
                    if self.io_happened() {
                        return Pause::Stop;
                    }
                    if self.exception_raised {
                        return Pause::Check;
                    }
                    return Pause::Entry(false);
                }
                if exit != Exit::OtherLine {
                    self.cycles = end.wrapping_sub(left as u64);
                    let (pc, next) = self.blocks.native.exit_pcs();
                    self.pc = pc;
                    self.cur_in_delay = false;
                    if exit == Exit::BeforeDelaySlot {
                        self.cur_pc = pc.wrapping_sub(4);
                        self.next_pc = next;
                        self.next_in_delay = true;
                        return Pause::Entry(false);
                    }
                    self.next_pc = pc.wrapping_add(4);
                    self.next_in_delay = false;
                    if exit == Exit::IdleLoop {
                        self.cur_pc = pc.wrapping_add(4);
                        self.cur_in_delay = true;
                        self.blocks.entry = true;
                        return Pause::Stop;
                    }
                    self.cur_pc = pc.wrapping_sub(4);
                }
                if self.cycles >= end {
                    // Time is up exactly where native code would start.
                    self.blocks.entry = exit == Exit::NoCode;
                    return Pause::Stop;
                }
                if exit != Exit::Here && !self.next_in_delay {
                    if let Some(c) = self.find_native(self.pc, true) {
                        if c != code || self.pc != from {
                            code = c;
                            continue;
                        }
                    }
                }
                return self.interpret();
            }
        }

        /// Execute an instruction for native code (see [`Call`]). Returns the
        /// cycles left, or [`STOPPED`] with the state stored.
        pub(crate) fn native_instruction(&mut self, left: i64, call: Call, pc: u64) -> i64 {
            self.native_call(left, call, pc, is_memory(call.w), |cpu| {
                cpu.execute(call.w);
            })
        }

        /// [`Self::native_instruction`] for an instruction that is known to
        /// be `op`.
        #[inline(always)]
        pub(crate) fn native_memory(&mut self, op: Memory, left: i64, call: Call, pc: u64) -> i64 {
            self.native_call(left, call, pc, true, |cpu| match op {
                Memory::Lw => cpu.op_lw(call.w),
                Memory::Lhu => cpu.op_lhu(call.w),
                Memory::Sh => cpu.op_sh(call.w),
                Memory::Sw => cpu.op_sw(call.w),
                Memory::Cache => cpu.op_cache(call.w),
            })
        }

        /// [`Self::native_instruction`] for MFC0, and for MTC0 to Status.
        /// Programs turn interrupts off and on with these all the time, and
        /// mostly nothing comes of it.
        pub(crate) fn native_cop0(&mut self, left: i64, call: Call, pc: u64) -> i64 {
            let status = self.cop0.status;
            let result = self.native_call(left, call, pc, false, |cpu| {
                // What MFC0 reads can be Count or Random.
                let now = cpu.cycles - 1;
                let before = cpu.instruction_start(now);
                cpu.run_timers(before, cpu.stalled - (now - before));
                cpu.execute(call.w);
            });
            // Interrupts may be on or off, or masked, in native code. The
            // rest can change the mode, the addresses and the registers.
            const INTERRUPTS: u64 = 0xFF01;
            let changed = (self.cop0.status ^ status) & !INTERRUPTS != 0;
            if changed || self.cop0.interrupt_ready() {
                self.blocks.native.stop(Exit::Check);
                return STOPPED;
            }
            result
        }

        /// Do `execute` as the instruction `call`. `memory`: see
        /// [`is_memory`].
        #[inline(always)]
        fn native_call(
            &mut self,
            left: i64,
            call: Call,
            pc: u64,
            memory: bool,
            execute: impl FnOnce(&mut Self),
        ) -> i64 {
            let end = self.blocks.run.end;
            // `left` is what will be left at the end of the piece of code
            // whose time native code has already accounted for.
            let before =
                end.wrapping_sub((left + i64::from(call.cost) + i64::from(call.rest)) as u64);
            self.cycles = before + 1;
            self.delay_branch = None;
            self.cur_pc = pc;
            self.cur_in_delay = call.delay_slot;
            self.pc = if call.delay_slot {
                self.blocks.native.next_pc()
            } else {
                pc.wrapping_add(4)
            };
            self.next_pc = self.pc.wrapping_add(4);
            self.next_in_delay = false;
            self.exception_raised = false;
            if memory {
                self.report_cycles(self.instruction_start(before));
            }
            execute(self);
            self.gpr[0] = 0;
            let left = end.wrapping_sub(self.cycles) as i64 - i64::from(call.rest);
            if self.exception_raised
                || (call.rest != 0 && left < 0)
                || self.bus.io_counter() != self.blocks.run.io
            {
                self.blocks.native.stop(Exit::Stored);
                return STOPPED;
            }
            left
        }

        /// Native code reached `pc` (`delay_slot`: the delay slot of the
        /// instruction before), and the instruction cache does not hold its
        /// contents `id` there. Fetches the line. Returns the cycles left, or
        /// [`STOPPED`] with the state stored.
        pub(crate) fn native_fill(&mut self, left: i64, pc: u64, delay_slot: bool, id: u32) -> i64 {
            let end = self.blocks.run.end;
            self.cycles = end.wrapping_sub(left as u64);
            let mut exit = Exit::OtherLine;
            if left > 0 {
                let idx = ICache::index(pc);
                if let Some(paddr) = self.cached_code(pc) {
                    if !self.icache.lines[idx].hit(paddr) {
                        let start = self.cycles;
                        self.report_cycles(start);
                        self.icache_fill(idx, paddr);
                        self.blocks.run.fetch = (start, self.cycles);
                        // The fetch is part of an instruction: that one has
                        // to run, also when time is up now.
                        exit = Exit::Filled;
                    }
                }
                let left = end.wrapping_sub(self.cycles) as i64;
                if left > 0 {
                    if self.icache.ids[idx] == id {
                        return left;
                    }
                    exit = Exit::OtherLine;
                }
            }
            self.pc = pc;
            self.next_pc = if delay_slot {
                self.blocks.native.next_pc()
            } else {
                pc.wrapping_add(4)
            };
            self.next_in_delay = delay_slot;
            self.cur_pc = pc.wrapping_sub(4);
            self.cur_in_delay = false;
            self.blocks.native.stop(exit);
            STOPPED
        }

        /// [`Self::native_instruction`] for FPU instructions with a quick
        /// path: `op`, of which native code has accounted for the time.
        #[inline(always)]
        pub(crate) fn native_quick(&mut self, op: Quick, left: i64, call: Call, pc: u64) -> i64 {
            let w = call.w;
            let half = usize::from(self.fpu_mode == FpuMode::Half);
            let fs = (w >> 11) as usize & 31 & !half;
            let (ft, fd) = ((w >> 16) as usize & 31, (w >> 6) as usize & 31);
            if self.fpu.quick(op, w, fs, ft, fd) {
                self.stalled += u64::from(call.cost - 1);
                return left;
            }
            self.native_instruction(left, call, pc)
        }
    }
}
