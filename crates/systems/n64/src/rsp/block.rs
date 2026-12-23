//! Block engine for the RSP scalar unit: runs straight-line runs of
//! instructions with the pipeline timing worked out once, when the block is
//! built, instead of for every instruction.
//!
//! The RSP pipeline model (`Pipeline`, `Branch`) is fully determined by the
//! instruction sequence and the pipeline state at the start of the
//! sequence, except where a branch is taken. A block therefore starts at a
//! PC *and* a pipeline state, covers instructions up to the delay slot of
//! the first branch (or a length limit) and stores, for every issue:
//!
//! - whether it dual-issues and how many clock units it takes,
//! - the pipeline state before it, so the block can stop at any issue
//!   boundary (time budget used up, RSP halted, IMEM changed by DMA) and
//!   leave the RSP exactly as the interpreter would.
//!
//! An issue that may follow a taken branch (a delay slot) has three timing
//! variants (not taken, taken to a target with bit 2 clear or set); it is
//! always the last issue of a block, so the choice is only made at run time
//! for the end state.
//!
//! Instruction semantics are shared with the interpreter (`Rsp::execute`),
//! and the branch unit (`Branch`) is kept live, so control flow is identical
//! by construction. Blocks are validated against IMEM through a generation
//! counter that every IMEM write bumps; DMA into IMEM ends the running block
//! at the next issue boundary, as the interpreter would fetch the new words.
//!
//! This is the first stage of the RSP recompiler: the per-issue operations
//! (`Issue`) are the unit a native code generator replaces.

use super::decoder::{decode, OpInfo};
use super::jit::{self, JitFn};
use super::{can_dual_issue, Pipeline, Rsp, RspHost, DELAY_SLOT};

/// Longest block (issues) when no branch ends it earlier.
const MAX_ISSUES: usize = 64;
/// Blocks kept per start PC (different entry pipeline states).
const MAX_VARIANTS: usize = 8;
/// Runs from the start before a block is handed to the recompiler.
const JIT_THRESHOLD: u32 = 8;

/// Pipeline state a block starts from, packed for a cheap comparison.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct EntryKey(pub(super) [u64; 4]);

impl EntryKey {
    fn new(pl: &Pipeline, branch_state: u32) -> Self {
        // `clocks` and `current` are transient (reset at every issue).
        debug_assert!(pl.current == Default::default());
        let p = &pl.previous;
        let w = |s: &super::Stage| s.r_write as u64 | (s.v_write as u64) << 32;
        Self([
            w(&p[0]),
            w(&p[1]),
            w(&p[2]),
            pl.single_issue as u64
                | (p[0].load as u64) << 1
                | (p[1].load as u64) << 2
                | (p[2].load as u64) << 3
                | (branch_state as u64) << 8,
        ])
    }

    fn of(rsp: &Rsp) -> Self {
        Self::new(&rsp.pipeline, rsp.branch.state)
    }
}

/// Where the last run stopped inside a block, to continue there without
/// a lookup. Cleared by anything that changes PC or pipeline state from
/// outside the block engine.
#[derive(Clone, Copy, Debug)]
pub(super) struct Resume {
    slot: usize,
    variant: usize,
    issue: usize,
    gen: u64,
    native: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Issue {
    pub(super) op0: u32,
    pub(super) op1: u32,
    pub(super) dual: bool,
    /// Clock units when the issue is not in a taken delay slot.
    pub(super) cost: u32,
}

/// Timing variants of the final issue when it is a delay slot.
#[derive(Clone, Copy, Debug)]
pub(super) struct DelayEnd {
    /// Extra units when the branch was taken (pipeline stall).
    pub(super) taken_extra: u32,
    /// End pipeline state: not taken, taken to a PC with bit 2 clear, set.
    pub(super) end: [Pipeline; 3],
}

#[derive(Clone)]
pub(super) struct Block {
    pub(super) key: EntryKey,
    pub(super) start_pc: u32,
    /// IMEM words covered (for validation after IMEM writes).
    pub(super) words: Vec<u32>,
    /// IMEM generation the words were last checked against.
    gen: u64,
    pub(super) issues: Vec<Issue>,
    /// PC of each issue.
    #[cfg_attr(
        not(any(target_arch = "x86_64", target_arch = "aarch64")),
        allow(dead_code)
    )]
    pub(super) pcs: Vec<u32>,
    /// Pipeline state before each issue (exit points).
    pub(super) before: Vec<Pipeline>,
    /// Pipeline state after the last issue (no delay slot at the end).
    pub(super) end: Pipeline,
    pub(super) delay_end: Option<DelayEnd>,
    /// The block starts in a delay slot.
    #[cfg_attr(
        not(any(target_arch = "x86_64", target_arch = "aarch64")),
        allow(dead_code)
    )]
    pub(super) entry_in_delay: bool,
    /// Runs from the start, until the recompiler was asked.
    runs: u32,
    /// Its code is being compiled; ask again once `BlockCache::arrivals`
    /// differs from this.
    waiting: Option<u32>,
    /// Native code, once compiled.
    native: Option<JitFn>,
}

/// Per-PC block cache.
pub(super) struct BlockCache {
    slots: Vec<Vec<Block>>,
    pub(super) resume: Option<Resume>,
    /// Counts deliveries of compiled code.
    arrivals: u32,
}

impl BlockCache {
    pub(super) fn new() -> Self {
        Self {
            slots: (0..1024).map(|_| Vec::new()).collect(),
            resume: None,
            arrivals: 0,
        }
    }

    pub(super) fn clear(&mut self) {
        for s in &mut self.slots {
            s.clear();
        }
        self.resume = None;
    }
}

impl Rsp {
    /// Run issues from the block cache while the RSP is running and time is
    /// left. Falls back to the interpreter for one issue when no block can
    /// be built at the current PC.
    pub(super) fn run_blocks(&mut self, host: &mut dyn RspHost) {
        while self.clock > 0 {
            if self.status.halted {
                let used = self.clock as u32;
                self.clock = 0;
                self.dma_step(used, host);
                return;
            }
            if let Some(r) = self.blocks.resume.take() {
                if r.gen == self.imem_gen {
                    let slot = std::mem::take(&mut self.blocks.slots[r.slot]);
                    let b = &slot[r.variant];
                    let exit = match b.native {
                        Some(f) if r.native => self.exec_native(b, f, r.issue, host),
                        _ => self.exec_block(b, r.issue, host),
                    };
                    self.blocks.slots[r.slot] = slot;
                    self.blocks.resume = exit.map(|issue| Resume { issue, ..r });
                    continue;
                }
            }
            let pc = self.pc & 0xFFC;
            let key = EntryKey::of(self);
            let slot_idx = (pc >> 2) as usize;
            let mut slot = std::mem::take(&mut self.blocks.slots[slot_idx]);
            let found = slot.iter().position(|b| b.key == key);
            let idx = match found {
                Some(i) if self.validate(&mut slot[i]) => Some(i),
                Some(i) => {
                    slot.swap_remove(i);
                    self.build(pc, key).map(|b| {
                        slot.push(b);
                        slot.len() - 1
                    })
                }
                None => self.build(pc, key).map(|b| {
                    if slot.len() >= MAX_VARIANTS {
                        slot.clear();
                    }
                    slot.push(b);
                    slot.len() - 1
                }),
            };
            match idx {
                Some(i) => {
                    let b = &mut slot[i];
                    if b.native.is_none() {
                        self.request_native(b);
                    }
                    let b = &slot[i];
                    let native = b.native.is_some() && self.pc & 3 == 0;
                    let exit = match b.native {
                        Some(f) if native => self.exec_native(b, f, 0, host),
                        _ => self.exec_block(b, 0, host),
                    };
                    if let Some(issue) = exit {
                        self.blocks.resume = Some(Resume {
                            slot: slot_idx,
                            variant: i,
                            issue,
                            gen: self.imem_gen,
                            native,
                        });
                    }
                }
                None => {
                    let used = self.instruction(host);
                    self.clock -= used as i64;
                    self.dma_step(used, host);
                }
            }
            self.blocks.slots[slot_idx] = slot;
        }
    }

    /// Have a block that is run often compiled, and pick up its code.
    fn request_native(&mut self, b: &mut Block) {
        let Some(jit) = &mut self.jit else {
            return;
        };
        if jit.collect() {
            self.blocks.arrivals = self.blocks.arrivals.wrapping_add(1);
        }
        let ask = if b.runs < JIT_THRESHOLD {
            b.runs += 1;
            b.runs == JIT_THRESHOLD && jit::supported(b)
        } else {
            b.waiting.is_some_and(|a| a != self.blocks.arrivals)
        };
        if ask {
            let code = jit.get(b);
            b.native = code.flatten();
            b.waiting = code.is_none().then_some(self.blocks.arrivals);
        }
    }

    fn validate(&self, b: &mut Block) -> bool {
        if b.gen == self.imem_gen {
            return true;
        }
        let ok = b
            .words
            .iter()
            .enumerate()
            .all(|(i, &w)| Self::word(&self.imem, b.start_pc + 4 * i as u32) == w);
        if ok {
            b.gen = self.imem_gen;
        }
        ok
    }

    /// Work out the issues and timing of a block starting at `pc` with the
    /// pipeline in state `key`. Mirrors `Rsp::instruction` exactly.
    fn build(&self, start_pc: u32, key: EntryKey) -> Option<Block> {
        let mut pl = self.pipeline;
        pl.clocks = 0;
        let mut pc = start_pc;
        let mut in_delay = self.branch.state & DELAY_SLOT != 0;
        let entry_in_delay = in_delay;
        let mut pcs = Vec::new();
        let mut issues = Vec::new();
        let mut before = Vec::new();
        let mut words = Vec::new();
        let mut delay_end = None;
        let word = |pc: u32| Self::word(&self.imem, pc);
        loop {
            before.push(pl);
            pcs.push(pc);
            pl.begin();
            let op0 = word(pc);
            let info0: OpInfo = decode(op0);
            pl.issue(&info0);
            let mut op1 = 0;
            let mut dual = false;
            if !pl.single_issue && !info0.branch() {
                let w1 = word(pc + 4);
                let info1 = decode(w1);
                if can_dual_issue(&info0, &info1) {
                    if in_delay {
                        // The interpreter would stall between the two
                        // halves; never happens after a real branch.
                        break;
                    }
                    pl.issue(&info1);
                    op1 = w1;
                    dual = true;
                }
            }
            let branch_issue = info0.branch() || (dual && decode(op1).branch());
            pl.end();
            let n = 1 + dual as u32;
            words.push(op0);
            if dual {
                words.push(op1);
            }
            if in_delay {
                // Last issue: timing depends on whether the branch was taken.
                let not_taken = pl;
                let mut taken = pl;
                taken.stall();
                let taken_extra = taken.clocks - not_taken.clocks;
                let mut taken4 = taken;
                taken4.single_issue = true;
                issues.push(Issue {
                    op0,
                    op1,
                    dual,
                    cost: not_taken.clocks,
                });
                delay_end = Some(DelayEnd {
                    taken_extra,
                    end: [not_taken, taken, taken4],
                });
                break;
            }
            issues.push(Issue {
                op0,
                op1,
                dual,
                cost: pl.clocks,
            });
            pc = (pc + 4 * n) & 0xFFC;
            in_delay = branch_issue;
            if !branch_issue && issues.len() >= MAX_ISSUES {
                break;
            }
            if words.len() >= 1024 {
                break;
            }
        }
        if issues.is_empty() {
            return None;
        }
        let mut end = pl;
        end.clocks = 0;
        for p in &mut before {
            p.clocks = 0;
        }
        if let Some(d) = &mut delay_end {
            for p in &mut d.end {
                p.clocks = 0;
            }
        }
        Some(Block {
            key,
            start_pc,
            words,
            gen: self.imem_gen,
            issues,
            pcs,
            before,
            end,
            delay_end,
            entry_in_delay,
            runs: 0,
            waiting: None,
            native: None,
        })
    }

    /// Run the block from issue `from`. Returns the issue it stopped
    /// before, or `None` when it ran to the end.
    fn exec_block(&mut self, b: &Block, from: usize, host: &mut dyn RspHost) -> Option<usize> {
        let gen = self.imem_gen;
        let last = b.issues.len() - 1;
        for (i, iss) in b.issues.iter().enumerate().skip(from) {
            if i > from && (self.clock <= 0 || self.status.halted || self.imem_gen != gen) {
                self.pipeline = b.before[i];
                return Some(i);
            }
            self.branch.begin();
            self.execute(iss.op0, host);
            if iss.dual {
                self.r[0] = 0;
                self.branch.end();
                self.pc = self.branch.pc;
                self.branch.begin();
                self.execute(iss.op1, host);
            }
            self.r[0] = 0;
            let taken = self.branch.in_delay_slot();
            self.branch.end();
            self.pc = self.branch.pc;
            let mut cost = iss.cost;
            if i == last {
                match &b.delay_end {
                    Some(d) => {
                        let v = if !taken {
                            0
                        } else if self.pc & 4 != 0 {
                            2
                        } else {
                            1
                        };
                        if taken {
                            cost += d.taken_extra;
                        }
                        self.pipeline = d.end[v];
                    }
                    None => self.pipeline = b.end,
                }
            } else {
                debug_assert!(!taken);
            }
            self.clock -= cost as i64;
            self.dma_step(cost, host);
        }
        None
    }
}
