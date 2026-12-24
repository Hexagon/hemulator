//! Block engine: runs straight-line runs of cached code without the
//! per-instruction overhead of [`Vr4300::step`].
//!
//! A block is a run of up to [`MAX_WORDS`] instruction words read from the
//! instruction cache, starting at a kernel-mode KSEG0 address or at a
//! TLB-mapped address in a cached page (many games run their code mapped).
//! A mapped block is translated once on entry, checked against the physical
//! address it was built from, and stays within one 4 KB page. It ends after
//! the delay slot of the first branch or jump, after any COP0 or CACHE
//! instruction (they can change the mode, the caches or the interrupt
//! state), or where the next cache line is not resident.
//!
//! Running a block is exactly equivalent to calling [`Vr4300::step`] once
//! per instruction, provided the caller keeps its own per-step work at block
//! boundaries:
//!
//! - No interrupt can become pending inside a block: blocks only start when
//!   none is, stop at the instruction where Count reaches Compare, stop after
//!   COP0 instructions and exceptions, and stop after any bus access the
//!   bus reports as I/O ([`Vr4300Bus::io_counter`]), so the caller can
//!   update the external interrupt lines.
//! - The caller passes a cycle budget: the block stops at the first
//!   instruction that reaches it, so device syncs and scanline ends happen at
//!   the same instruction as with single steps.
//! - Count and Random advance in bulk; they are brought up to date before
//!   any COP0 instruction, which is the only way software can read them.
//! - Cycles are reported to the bus with [`Vr4300Bus::advance`] before each
//!   memory access, so the bus sees the same time as with single steps.
//!
//! Blocks are validated against per-line instruction cache stamps, so code
//! changes made through the cache (fills, CACHE instructions) are seen
//! exactly as the interpreter sees them; RAM writes are not visible to
//! instruction fetch until the line is refilled, as on the real CPU.

use super::{ICache, Mode, Vr4300, Vr4300Bus};

/// Longest block, in instructions.
pub(crate) const MAX_WORDS: usize = 32;

/// Runs of a block before it is compiled to native code. Compiling costs
/// far more than interpreting a block a few hundred times, and most blocks
/// of a game never run that often: with a low threshold the compiler
/// thread stays busy with code that hardly runs again. The unit tests use a
/// low one, so that their short loops do run native code.
#[cfg(vr4300_jit)]
const JIT_THRESHOLD: u16 = if cfg!(test) { 4 } else { 256 };

/// Instruction cache lines one block can span.
const MAX_LINES: usize = MAX_WORDS / 8 + 1;

/// Block table size (direct mapped by address). Blocks 256 KiB apart share
/// a slot; a game's code is spread over several megabytes, and a block
/// that loses its slot has to be read from the cache and decoded again.
const TABLE_BITS: u32 = 16;

/// One translated block (the instruction words are kept apart, in
/// `Blocks::words`, so the table stays small).
#[derive(Clone, Copy)]
pub(crate) struct Block {
    /// Low 32 bits of the start address (0: empty slot).
    key: u32,
    /// Physical address of the first word. TLB-mapped code is checked
    /// against it on entry, so a changed mapping rebuilds the block.
    phys: u32,
    len: u8,
    nlines: u8,
    /// Times run since it was built (compiled once it gets hot).
    #[cfg(vr4300_jit)]
    runs: u16,
    /// Sent to the compiler (or known not to compile).
    #[cfg(vr4300_jit)]
    requested: bool,
    /// Instruction cache lines the words came from, with their stamps.
    line_idx: [u16; MAX_LINES],
    line_stamp: [u32; MAX_LINES],
    #[cfg(vr4300_jit)]
    native: Option<super::jit::JitFn>,
}

impl Block {
    const EMPTY: Block = Block {
        key: 0,
        phys: 0,
        len: 0,
        nlines: 0,
        #[cfg(vr4300_jit)]
        runs: 0,
        #[cfg(vr4300_jit)]
        requested: false,
        line_idx: [0; MAX_LINES],
        line_stamp: [0; MAX_LINES],
        #[cfg(vr4300_jit)]
        native: None,
    };

    #[inline]
    fn valid(&self, icache: &ICache) -> bool {
        (0..self.nlines as usize)
            .all(|i| icache.stamps[self.line_idx[i] as usize] == self.line_stamp[i])
    }
}

/// Bookkeeping of the running block: what has already been applied to
/// Random/Count and reported to the bus.
#[derive(Clone, Copy, Default)]
pub(crate) struct BlockRun {
    pub(crate) bus_cycles: u64,
    pub(crate) timed_cycles: u64,
    pub(crate) timed_steps: u32,
    pub(crate) io: u32,
    /// The block ended for a reason that stops chaining.
    pub(crate) stop: bool,
    /// Native code exit: pipeline state kind and branch outcome (see
    /// `jit::EXIT_*`).
    #[cfg_attr(not(vr4300_jit), allow(dead_code))]
    pub(crate) exit_kind: u8,
    #[cfg_attr(not(vr4300_jit), allow(dead_code))]
    pub(crate) taken: bool,
    #[cfg_attr(not(vr4300_jit), allow(dead_code))]
    pub(crate) target: u64,
}

/// Block cache of one CPU.
pub struct Blocks {
    /// Run blocks at all (off: every instruction goes through `step`).
    pub enabled: bool,
    table: Box<[Block]>,
    words: Box<[[u32; MAX_WORDS]]>,
    pub(crate) run: BlockRun,
    #[cfg(vr4300_jit)]
    pub(crate) jit: Option<Box<super::jit::Jit>>,
    /// Compile blocks to native code (when the host supports it).
    #[cfg(vr4300_jit)]
    pub(crate) use_jit: bool,
}

impl Blocks {
    pub(crate) fn new() -> Self {
        Self {
            enabled: true,
            table: vec![Block::EMPTY; 1 << TABLE_BITS].into_boxed_slice(),
            words: vec![[0; MAX_WORDS]; 1 << TABLE_BITS].into_boxed_slice(),
            run: BlockRun::default(),
            #[cfg(vr4300_jit)]
            jit: None,
            #[cfg(vr4300_jit)]
            use_jit: true,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.table.fill(Block::EMPTY);
        self.run = BlockRun::default();
    }

    /// Install code the compiler thread finished (`wait`: all requested
    /// code, for tests).
    #[cfg(vr4300_jit)]
    pub(crate) fn collect_native(&mut self, wait: bool) {
        let Some(jit) = self.jit.as_mut() else {
            return;
        };
        let (table, words) = (&mut self.table, &self.words);
        jit.collect(wait, |addr, w, f| {
            let s = Blocks::slot(addr);
            let b = &mut table[s];
            if b.key == addr && words[s][..b.len as usize] == *w {
                b.native = f;
            }
        });
    }

    /// Blocks that currently have native code (for tests).
    #[cfg(all(test, vr4300_jit))]
    pub(crate) fn native_blocks(&self) -> usize {
        self.table.iter().filter(|b| b.native.is_some()).count()
    }

    /// Whether hot blocks are compiled to native code: blocks are enabled,
    /// the host supports the recompiler and it has not been turned off or
    /// failed to start.
    pub fn jit_active(&self) -> bool {
        #[cfg(vr4300_jit)]
        {
            self.enabled && self.use_jit
        }
        #[cfg(not(vr4300_jit))]
        {
            false
        }
    }

    /// Turn native code generation on or off (block interpretation stays).
    pub fn set_jit(&mut self, on: bool) {
        #[cfg(vr4300_jit)]
        {
            self.use_jit = on;
        }
        #[cfg(not(vr4300_jit))]
        let _ = on;
    }

    #[inline]
    fn slot(key: u32) -> usize {
        (key >> 2) as usize & ((1 << TABLE_BITS) - 1)
    }
}

/// Instruction is a load, store or CACHE (touches the bus).
#[inline(always)]
pub(crate) fn is_memory(op: u32) -> bool {
    op == 0x1A || op == 0x1B || op >= 0x20
}

/// Instruction ends a block after it (besides branches, which end it after
/// their delay slot).
#[inline(always)]
pub(crate) fn ends_block(w: u32) -> bool {
    let op = w >> 26;
    op == 0x10 || op == 0x2F || (op == 0 && matches!(w & 0x3F, 0x0C | 0x0D))
}

/// BEQ/BNE/BLEZ/BGTZ/BLTZ/BGEZ/BLTZAL/BGEZAL.
fn is_plain_cond_branch(w: u32) -> bool {
    match w >> 26 {
        0x01 => matches!((w >> 16) & 0x1F, 0x00 | 0x01 | 0x10 | 0x11),
        0x04..=0x07 => true,
        _ => false,
    }
}

/// Instruction is a branch or jump (has a delay slot).
pub(crate) fn is_branch(w: u32) -> bool {
    match w >> 26 {
        0x00 => matches!(w & 0x3F, 0x08 | 0x09),
        0x01 => matches!((w >> 16) & 0x1F, 0x00..=0x03 | 0x10..=0x13),
        0x02..=0x07 | 0x14..=0x17 => true,
        // BC1x
        0x11 => (w >> 21) & 0x1F == 0x08,
        _ => false,
    }
}

impl<B: Vr4300Bus> Vr4300<B> {
    /// Run blocks starting at `pc`, back to back, stopping no later than
    /// the instruction at which `budget` PClocks have elapsed. Returns the
    /// PClocks used, already reported to the bus with
    /// [`Vr4300Bus::advance`], or `None` (nothing executed) when the CPU
    /// must take a single [`Self::step`] instead.
    ///
    /// Chaining stops early wherever the caller may have work to do between
    /// instructions: after an I/O access, an exception or a COP0/CACHE
    /// instruction, and after a jump back to the previous instruction (a
    /// possible idle loop, see [`Self::in_idle_loop`]).
    pub fn run_block(&mut self, budget: u32) -> Option<u32> {
        if !self.blocks.enabled {
            return None;
        }
        if self.icache.stamps_wrapped {
            self.icache.stamps_wrapped = false;
            self.blocks.clear();
        }
        // Stop at the instruction where Count reaches Compare.
        let ticks = self
            .cop0
            .compare
            .wrapping_sub(self.cop0.count)
            .wrapping_sub(1) as u64
            + 1;
        let to_compare = 2 * ticks - self.count_half as u64;
        let start = self.cycles;
        let end = start + (budget as u64).min(to_compare);
        while let Some(slot) = self.enter_block() {
            self.run_one(slot, end);
            if self.blocks.run.stop || self.cycles >= end || self.just_looped_back() {
                break;
            }
        }
        (self.cycles != start).then(|| (self.cycles - start) as u32)
    }

    /// Block slot for the current PC, translating it if needed. `None`
    /// when the CPU state does not allow a block here.
    #[inline(always)]
    fn enter_block(&mut self) -> Option<usize> {
        if self.next_in_delay || self.mode != Mode::Kernel || self.cop0.interrupt_ready() {
            return None;
        }
        let pc = self.pc;
        if pc & 3 != 0 || self.reverse_endian {
            return None;
        }
        let paddr = if (0xFFFF_FFFF_8000_0000..=0xFFFF_FFFF_9FFF_FFFC).contains(&pc) {
            if !self.kseg0_cached() {
                return None;
            }
            pc as u32 & 0x1FFF_FFFF
        } else {
            self.mapped_code(pc)?
        };
        debug_assert_eq!(self.next_pc, pc.wrapping_add(4));
        let key = pc as u32;
        if key == 0 {
            return None;
        }
        let slot = Blocks::slot(key);
        let b = &self.blocks.table[slot];
        let known = b.key == key && b.phys == paddr;
        let valid = known && b.valid(&self.icache);
        if !valid && !(known && self.revalidate(slot)) {
            self.build_block(pc, paddr, slot)?;
        }
        Some(slot)
    }

    /// The block in `slot` was built from cache lines that have changed
    /// since. Usually the same code was filled in again (the cache is far
    /// smaller than a game's code): if every line holds the block's words
    /// again, take the new stamps and keep the block. A block that ended
    /// at a line that was not resident stays that short; where blocks end
    /// makes no difference to what they compute.
    fn revalidate(&mut self, slot: usize) -> bool {
        let b = &self.blocks.table[slot];
        let words = &self.blocks.words[slot][..b.len as usize];
        let mut k = 0;
        for i in 0..b.nlines as usize {
            let paddr = b.phys.wrapping_add(4 * k as u32);
            let line = &self.icache.lines[b.line_idx[i] as usize];
            let first = (paddr >> 2) as usize & 7;
            let n = (8 - first).min(words.len() - k);
            if !line.hit(paddr) || line.words[first..first + n] != words[k..k + n] {
                return false;
            }
            k += n;
        }
        debug_assert_eq!(k, words.len());
        let b = &mut self.blocks.table[slot];
        for i in 0..b.nlines as usize {
            b.line_stamp[i] = self.icache.stamps[b.line_idx[i] as usize];
        }
        true
    }

    /// Physical address of TLB-mapped code at `pc` (kernel mode, 32-bit
    /// addressing) in a cached page, as instruction fetch would translate
    /// it; `None` for anything else (unmapped, uncached, a TLB miss: the
    /// interpreter takes those, with their exceptions).
    #[inline]
    pub(super) fn mapped_code(&mut self, pc: u64) -> Option<u32> {
        if self.addr64 || pc as i32 as i64 as u64 != pc {
            return None;
        }
        if (0x8000_0000..=0xBFFF_FFFF).contains(&(pc as u32)) {
            return None;
        }
        match self.tlb.lookup_mut(pc, self.cop0.entryhi as u8) {
            super::tlb::Lookup::Hit {
                paddr,
                cached: true,
                ..
            } => Some(paddr),
            _ => None,
        }
    }

    /// Run the block in `slot` until `end` and bring Random, Count and the
    /// bus up to date.
    #[inline(always)]
    fn run_one(&mut self, slot: usize, end: u64) {
        let start = self.cycles;
        self.blocks.run = BlockRun {
            bus_cycles: start,
            timed_cycles: start,
            timed_steps: 0,
            io: self.bus.io_counter(),
            ..BlockRun::default()
        };

        #[cfg(vr4300_jit)]
        let steps = match self.native_block(slot) {
            // SAFETY: compiled for this CPU type with its field offsets;
            // the block engine state was set up above.
            Some(f) => {
                let r = unsafe { f((self as *mut Self).cast(), end) };
                let steps = r & 0xFF;
                if r & super::jit::STATE_STORED == 0 {
                    self.native_exit(self.blocks.table[slot].key, steps);
                }
                steps
            }
            None => self.interpret_block(slot, end),
        };
        #[cfg(not(vr4300_jit))]
        let steps = self.interpret_block(slot, end);

        let run = self.blocks.run;
        self.block_timers(steps - run.timed_steps, self.cycles - run.timed_cycles);
        self.bus.advance((self.cycles - run.bus_cycles) as u32);
    }

    /// Run the block in `slot` with the interpreter until `end` (PClocks).
    /// Returns the instructions executed.
    fn interpret_block(&mut self, slot: usize, end: u64) -> u32 {
        let len = self.blocks.table[slot].len as usize;
        let words = self.blocks.words[slot].as_ptr();
        let mut steps = 0u32;
        for k in 0..len {
            // SAFETY: `k < len <= MAX_WORDS`, and the block table is not
            // changed while a block runs (only `reset` and `run_block` do).
            let w = unsafe { *words.add(k) };
            self.cur_pc = self.pc;
            self.cur_in_delay = self.next_in_delay;
            self.pc = self.next_pc;
            self.next_pc = self.next_pc.wrapping_add(4);
            self.next_in_delay = false;
            self.cycles += 1;
            steps += 1;
            if self.block_instr(w, k as u32) || self.cycles >= end {
                break;
            }
        }
        steps
    }

    /// Execute instruction `w`, the `k`-th of the running block, with the
    /// pipeline state (PC, delay slot, cycle count) already advanced as in
    /// [`Self::step`]. Returns true when the block must end after it.
    #[inline(always)]
    pub(crate) fn block_instr(&mut self, w: u32, k: u32) -> bool {
        let op = w >> 26;
        let before = self.cycles - 1;
        if op == 0x10 {
            // COP0 can read Count and Random.
            let run = self.blocks.run;
            self.block_timers(k - run.timed_steps, before - run.timed_cycles);
            self.blocks.run.timed_steps = k;
            self.blocks.run.timed_cycles = before;
        }
        let memory = is_memory(op);
        if memory {
            self.bus
                .advance((before - self.blocks.run.bus_cycles) as u32);
            self.blocks.run.bus_cycles = before;
        }
        self.exception_raised = false;
        self.execute(w);
        self.gpr[0] = 0;
        let stop = self.exception_raised
            || ends_block(w)
            || (memory && self.bus.io_counter() != self.blocks.run.io);
        self.blocks.run.stop = stop;
        stop || self.pc != self.cur_pc.wrapping_add(4)
    }

    /// Pipeline state after native code left the block at instruction
    /// `steps - 1` (what `step` would leave there).
    #[cfg(vr4300_jit)]
    #[inline(always)]
    fn native_exit(&mut self, key: u32, steps: u32) {
        use super::jit::{EXIT_BRANCH, EXIT_DELAY, EXIT_LIKELY};
        let a = (key as i32 as i64 as u64).wrapping_add(4 * (steps as u64 - 1));
        let run = self.blocks.run;
        self.cur_pc = a;
        self.cur_in_delay = run.exit_kind == EXIT_DELAY;
        let (pc, next, in_delay) = match run.exit_kind {
            EXIT_DELAY => {
                let pc = if run.taken {
                    run.target
                } else {
                    a.wrapping_add(4)
                };
                (pc, pc.wrapping_add(4), false)
            }
            EXIT_BRANCH => {
                let next = if run.taken {
                    run.target
                } else {
                    a.wrapping_add(8)
                };
                (a.wrapping_add(4), next, true)
            }
            EXIT_LIKELY if run.taken => (a.wrapping_add(4), run.target, true),
            EXIT_LIKELY => (a.wrapping_add(8), a.wrapping_add(12), false),
            _ => (a.wrapping_add(4), a.wrapping_add(8), false),
        };
        self.pc = pc;
        self.next_pc = next;
        self.next_in_delay = in_delay;
    }

    /// Native code for the block in `slot`, if it has been compiled. Hot
    /// blocks are sent to the compiler thread; finished code is picked up
    /// here.
    #[cfg(vr4300_jit)]
    fn native_block(&mut self, slot: usize) -> Option<super::jit::JitFn> {
        let blocks = &mut self.blocks;
        if blocks.jit.as_ref().is_some_and(|j| j.pending()) {
            blocks.collect_native(false);
        }
        let b = &mut blocks.table[slot];
        if b.native.is_some() || b.requested || !blocks.use_jit {
            return b.native;
        }
        b.runs += 1;
        if b.runs < JIT_THRESHOLD {
            return None;
        }
        b.requested = true;
        if blocks.jit.is_none() {
            match super::jit::Jit::new::<B>() {
                Some(j) => blocks.jit = Some(Box::new(j)),
                None => {
                    blocks.use_jit = false;
                    return None;
                }
            }
        }
        let jit = blocks.jit.as_mut().unwrap();
        if jit.full() {
            // Flush the code cache: forget all compiled code first.
            for b in blocks.table.iter_mut() {
                b.native = None;
                b.requested = false;
                b.runs = 0;
            }
            jit.reset();
        }
        let b = &mut blocks.table[slot];
        b.requested = true;
        let words = &blocks.words[slot][..b.len as usize];
        match jit.lookup(b.key, words) {
            Some(super::jit::Code::Done(f)) => b.native = f,
            // `collect_native` installs the code when it arrives.
            Some(super::jit::Code::Requested) => {}
            None => jit.request(b.key, words),
        }
        b.native
    }

    /// Apply `steps` Random ticks and `pclocks` of Count.
    fn block_timers(&mut self, steps: u32, pclocks: u64) {
        self.cop0.tick_random_n(steps as u64);
        self.advance_count(pclocks);
    }

    /// Translate the block at `pc` (kernel mode: KSEG0, or TLB-mapped at
    /// physical address `phys`) from the instruction cache into `slot`.
    /// `None` when its first line is not resident.
    fn build_block(&mut self, pc: u64, phys: u32, slot: usize) -> Option<()> {
        let mut b = Block::EMPTY;
        let mut words = [0u32; MAX_WORDS];
        let mut addr = pc;
        let mut delay_slot = false;
        let mut continues = false;
        let kseg0 = (0xFFFF_FFFF_8000_0000..=0xFFFF_FFFF_9FFF_FFFF).contains(&pc);
        while (b.len as usize) < MAX_WORDS {
            if kseg0 && addr > 0xFFFF_FFFF_9FFF_FFFC {
                break;
            }
            // Mapped code stays within its (smallest, 4 KB) page, where the
            // physical addresses follow the virtual ones.
            if !kseg0 && addr != pc && addr & 0xFFF == 0 {
                break;
            }
            let paddr = phys.wrapping_add(addr.wrapping_sub(pc) as u32);
            let idx = ICache::index(addr);
            let line = &self.icache.lines[idx];
            if !line.hit(paddr) {
                break;
            }
            let n = b.nlines as usize;
            if n == 0 || b.line_idx[n - 1] != idx as u16 {
                b.line_idx[n] = idx as u16;
                b.line_stamp[n] = self.icache.stamps[idx];
                b.nlines += 1;
            }
            let w = line.words[(paddr >> 2) as usize & 7];
            words[b.len as usize] = w;
            b.len += 1;
            addr = addr.wrapping_add(4);
            // A delay slot ends the block, except after a conditional branch
            // (not branch-likely): the block goes on with the not-taken path.
            // A branch in a delay slot always ends it.
            let branch = is_branch(w);
            if ends_block(w) || (delay_slot && (!continues || branch)) {
                break;
            }
            continues = !delay_slot && is_plain_cond_branch(w);
            delay_slot = !delay_slot && branch;
        }
        if b.len == 0 {
            return None;
        }
        b.key = pc as u32;
        b.phys = phys;
        let old = &mut self.blocks.table[slot];
        if old.key == b.key
            && old.len == b.len
            && self.blocks.words[slot][..b.len as usize] == words[..b.len as usize]
        {
            // Same code refilled into the cache (or mapped elsewhere): keep
            // what was learned about the block (and its native code).
            old.phys = b.phys;
            old.nlines = b.nlines;
            old.line_idx = b.line_idx;
            old.line_stamp = b.line_stamp;
            return Some(());
        }
        // Another block takes the slot. If this one was compiled before
        // (it lost its slot to a neighbour in the meantime), its code is
        // still there: use it at once instead of counting runs again.
        #[cfg(vr4300_jit)]
        if self.blocks.use_jit {
            if let Some(jit) = self.blocks.jit.as_ref() {
                match jit.lookup(b.key, &words[..b.len as usize]) {
                    Some(super::jit::Code::Done(f)) => {
                        b.native = f;
                        b.requested = true;
                    }
                    // `collect_native` installs the code when it arrives.
                    Some(super::jit::Code::Requested) => b.requested = true,
                    None => {}
                }
            }
        }
        self.blocks.table[slot] = b;
        self.blocks.words[slot] = words;
        Some(())
    }
}
