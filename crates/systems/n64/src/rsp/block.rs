//! Block engine of the RSP: runs the program in pieces whose pipeline timing
//! is worked out only once.
//!
//! The pipeline model (`Pipeline`, `Branch`) is fully determined by the
//! instruction sequence and the pipeline state at its start, except where a
//! branch is taken. A [`Block`] therefore starts at a [`Place`] (an address
//! *and* a pipeline state), covers instructions up to the delay slot of the
//! first branch (or a length limit) and has for every issue:
//!
//! - whether it dual-issues and how many clock units it takes,
//! - the pipeline state before it, so that the block can stop at any issue
//!   boundary (time budget used up, RSP halted, IMEM changed by DMA) and
//!   leave the RSP exactly as the interpreter would.
//!
//! An issue that may follow a taken branch (a delay slot) has three timing
//! variants (not taken, taken to a target with bit 2 clear or set); it is
//! always the last issue of a block, so the choice is only made at run time
//! for the end state.
//!
//! Blocks that run often are handed to the recompiler (`jit.rs`), which joins
//! them to longer pieces. Its code is only for the plain case: no DMA is
//! under way and there is time for the whole block. All else is done here,
//! issue by issue, with the interpreter's instructions (`Rsp::execute`).
//!
//! Blocks are validated against IMEM through a generation counter that every
//! IMEM write bumps; DMA into IMEM ends the running block at the next issue
//! boundary, as the interpreter would fetch the new words.

// Some of this is only for the recompiler.
#![cfg_attr(
    not(any(target_arch = "x86_64", target_arch = "aarch64")),
    allow(dead_code)
)]

use super::decoder::{decode, OpInfo};
use super::{can_dual_issue, Pipeline, Rsp, RspHost, DELAY_SLOT};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

/// Longest block (issues) when no branch ends it earlier.
const MAX_ISSUES: usize = 64;
/// Blocks kept per address (pipeline states and contents of IMEM).
const MAX_VARIANTS: usize = 16;
/// Runs of a block before it is handed to the recompiler. Compiling costs far
/// more than a few runs. The unit tests want native code at once.
const HOT: u32 = if cfg!(test) { 2 } else { 16 };

/// Pipeline state, packed for a cheap comparison.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct StateKey([u64; 4]);

impl StateKey {
    fn new(pl: &Pipeline, in_delay: bool) -> Self {
        // `clocks` and `current` are transient (reset at every issue).
        debug_assert!(pl.current == Default::default());
        let p = &pl.previous;
        let w = |s: &super::Stage| u64::from(s.r_write) | u64::from(s.v_write) << 32;
        Self([
            w(&p[0]),
            w(&p[1]),
            w(&p[2]),
            u64::from(pl.single_issue)
                | u64::from(p[0].load) << 1
                | u64::from(p[1].load) << 2
                | u64::from(p[2].load) << 3
                | u64::from(in_delay) << 4,
        ])
    }
}

impl std::hash::Hash for StateKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for w in self.0 {
            state.write_u64(w);
        }
    }
}

/// Hash for keys of a few words.
#[derive(Default)]
pub(super) struct WordHasher(u64);

impl Hasher for WordHasher {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(u64::from(*b));
        }
    }

    fn write_u32(&mut self, v: u32) {
        self.write_u64(u64::from(v));
    }

    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0 ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 ^= self.0 >> 32;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

pub(super) type WordMap<K, V> = HashMap<K, V, BuildHasherDefault<WordHasher>>;

/// An address with the state of the pipeline there: bits 0..9 are the word
/// address, the others the number of the state.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct Place(pub(super) u32);

impl Place {
    pub(super) const STATE_SHIFT: u32 = 10;

    pub(super) fn new(pc: u32, state: u32) -> Self {
        Self(pc >> 2 & 0x3FF | state << Self::STATE_SHIFT)
    }

    pub(super) fn pc(self) -> u32 {
        (self.0 & 0x3FF) << 2
    }
}

/// All pipeline states seen so far. Their numbers never change.
#[derive(Default)]
pub(super) struct States {
    list: Vec<(Pipeline, bool)>,
    numbers: WordMap<StateKey, u32>,
}

impl States {
    /// Number of the state `pl`, before an instruction in a delay slot or not.
    pub(super) fn number(&mut self, pl: &Pipeline, in_delay: bool) -> u32 {
        let list = &mut self.list;
        *self
            .numbers
            .entry(StateKey::new(pl, in_delay))
            .or_insert_with(|| {
                list.push((Pipeline { clocks: 0, ..*pl }, in_delay));
                list.len() as u32 - 1
            })
    }

    pub(super) fn pipeline(&self, place: Place) -> Pipeline {
        self.list[(place.0 >> Place::STATE_SHIFT) as usize].0
    }
}

/// One or two instructions that start in the same clock.
#[derive(Clone, Copy, Debug)]
pub(super) struct Issue {
    pub(super) pc: u32,
    pub(super) op0: u32,
    pub(super) op1: u32,
    pub(super) dual: bool,
    /// Clock units when the issue is not in a taken delay slot.
    pub(super) cost: u32,
    /// Pipeline state before it.
    pub(super) before: Pipeline,
}

/// What follows the last issue of a block.
#[derive(Clone, Copy, Debug)]
pub(super) enum End {
    /// The next instruction.
    Plain(Pipeline),
    /// The issue is in a delay slot.
    DelaySlot {
        /// Extra units when the branch was taken (pipeline stall).
        taken_extra: u32,
        /// Pipeline state: not taken, taken to a PC with bit 2 clear, set.
        after: [Pipeline; 3],
    },
}

pub(super) struct Block {
    pub(super) pc: u32,
    /// The words of IMEM it was made from: its instructions, and the word after
    /// them if that one is why the last issue is a single one.
    pub(super) words: Vec<u32>,
    pub(super) issues: Vec<Issue>,
    pub(super) end: End,
    /// It starts in a delay slot, or there is a branch in its delay slot.
    pub(super) odd: bool,
}

impl Block {
    /// Work out the issues and timing of a block starting at `start` with the
    /// pipeline in state `pl`. Mirrors `Rsp::instruction` exactly.
    pub(super) fn build(
        imem: &[u8; 4096],
        start: u32,
        mut pl: Pipeline,
        mut in_delay: bool,
    ) -> Option<Self> {
        let mut odd = in_delay;
        let mut pc = start;
        let mut issues = Vec::new();
        let mut words = Vec::new();
        let word = |pc: u32| Rsp::word(imem, pc);
        let end = loop {
            pl.clocks = 0;
            let before = pl;
            let op0 = word(pc);
            let info0: OpInfo = decode(op0);
            pl.issue(&info0);
            let mut op1 = 0;
            let mut dual = false;
            let mut unpaired = None;
            let mut branch = info0.branch();
            if !pl.single_issue && !branch {
                let w1 = word(pc + 4);
                let info1 = decode(w1);
                if can_dual_issue(&info0, &info1) {
                    if in_delay {
                        // The interpreter would stall between the two
                        // halves; never happens after a real branch.
                        return None;
                    }
                    pl.issue(&info1);
                    op1 = w1;
                    dual = true;
                    branch = info1.branch();
                } else {
                    unpaired = Some(w1);
                }
            }
            pl.end();
            words.push(op0);
            if dual {
                words.push(op1);
            }
            issues.push(Issue {
                pc,
                op0,
                op1,
                dual,
                cost: pl.clocks,
                before,
            });
            if in_delay {
                // Last issue: timing depends on whether the branch was taken.
                odd |= branch;
                let not_taken = pl;
                let mut taken = pl;
                taken.stall();
                let taken_extra = taken.clocks - not_taken.clocks;
                let mut taken4 = taken;
                taken4.single_issue = true;
                words.extend(unpaired);
                break End::DelaySlot {
                    taken_extra,
                    after: [not_taken, taken, taken4].map(|p| Pipeline { clocks: 0, ..p }),
                };
            }
            pc = (pc + 4 * (1 + u32::from(dual))) & 0xFFC;
            in_delay = branch;
            if !branch && issues.len() >= MAX_ISSUES {
                words.extend(unpaired);
                break End::Plain(Pipeline { clocks: 0, ..pl });
            }
        };
        Some(Self {
            pc: start,
            words,
            issues,
            end,
            odd,
        })
    }

    /// Address after the last instruction.
    pub(super) fn end_pc(&self) -> u32 {
        let last = &self.issues[self.issues.len() - 1];
        (last.pc + 4 * (1 + u32::from(last.dual))) & 0xFFC
    }

    /// IMEM still holds what the block was made from.
    pub(super) fn matches(&self, imem: &[u8; 4096]) -> bool {
        self.words
            .iter()
            .enumerate()
            .all(|(i, w)| Rsp::word(imem, self.pc + 4 * i as u32) == *w)
    }
}

/// A block with what is known about it.
struct Cached {
    place: Place,
    block: Arc<Block>,
    /// IMEM generation the words were last checked against.
    gen: u64,
    /// Runs from the start, until the recompiler was asked, and how often
    /// they ended with a taken branch.
    runs: u32,
    taken: u32,
}

/// Where the last run stopped inside a block. Forgotten by anything that
/// changes PC or pipeline state from outside the block engine.
struct Stopped {
    block: Arc<Block>,
    issue: usize,
    gen: u64,
}

/// What native code leaves to the block engine.
pub(super) enum Rest {
    /// Nothing, or a state native code does not know: look again.
    Unknown,
    /// There is no code for this place, where the RSP is now.
    NoCode(Place),
    /// There is no time for all of the block at this place.
    NoTime(Place),
}

/// Blocks by address.
pub(super) struct BlockCache {
    slots: Vec<Vec<Cached>>,
    pub(super) states: States,
    stopped: Option<Stopped>,
}

impl BlockCache {
    pub(super) fn new() -> Self {
        Self {
            slots: (0..1024).map(|_| Vec::new()).collect(),
            states: States::default(),
            stopped: None,
        }
    }

    /// PC or the pipeline state changed.
    pub(super) fn jumped(&mut self) {
        self.stopped = None;
    }

    /// The block at `place`, if it has been run often enough to tell, usually
    /// ends with a taken branch.
    pub(super) fn usually_taken(&self, place: Place) -> Option<bool> {
        let slot = &self.slots[(place.pc() >> 2) as usize];
        let c = slot.iter().find(|c| c.place == place)?;
        (c.runs >= HOT / 2).then_some(c.taken > c.runs / 2)
    }
}

impl Rsp {
    /// Run while there is time left. Falls back to the interpreter for one
    /// issue where no block can be built.
    pub(super) fn run_blocks(&mut self, host: &mut dyn RspHost) {
        while self.clock > 0 {
            if self.status.halted {
                let used = self.clock as u32;
                self.clock = 0;
                self.dma_step(used, host);
                return;
            }
            if let Some(s) = self.blocks.stopped.take() {
                if s.gen == self.imem_gen {
                    self.exec_block(s.block, s.issue, host);
                    continue;
                }
            }
            let in_delay = self.branch.state & DELAY_SLOT != 0;
            let state = self.blocks.states.number(&self.pipeline, in_delay);
            let mut place = Place::new(self.pc, state);
            let mut compile = false;
            if self.native.is_on() && self.pc & 3 == 0 && !self.dma.busy() {
                // It never stops in a delay slot.
                match self.run_native(place, host) {
                    Rest::Unknown => continue,
                    Rest::NoTime(p) => place = p,
                    Rest::NoCode(p) => (place, compile) = (p, true),
                }
            }
            match self.block_at(place, in_delay, compile) {
                Some(b) => self.exec_block(b, 0, host),
                None => {
                    let used = self.instruction(host);
                    self.clock -= i64::from(used);
                    self.dma_step(used, host);
                }
            }
        }
    }

    /// The block for what IMEM holds at `place`. If it is run often and there
    /// is no native code for it, has it compiled.
    fn block_at(&mut self, place: Place, in_delay: bool, compile: bool) -> Option<Arc<Block>> {
        let gen = self.imem_gen;
        let slot = &mut self.blocks.slots[(place.pc() >> 2) as usize];
        let found = slot.iter_mut().position(|c| {
            c.place == place && (c.gen == gen || c.block.matches(&self.imem)) && {
                c.gen = gen;
                true
            }
        });
        let i = match found {
            Some(i) => i,
            None => {
                let block = Block::build(&self.imem, place.pc(), self.pipeline, in_delay)?;
                if slot.len() >= MAX_VARIANTS {
                    slot.clear();
                }
                slot.push(Cached {
                    place,
                    block: Arc::new(block),
                    gen,
                    runs: 0,
                    taken: 0,
                });
                slot.len() - 1
            }
        };
        let c = &mut slot[i];
        let block = Arc::clone(&c.block);
        if c.runs < HOT {
            c.runs += 1;
        } else if compile && !block.odd {
            self.request_native(place, &block);
        }
        Some(block)
    }

    /// Run the block from issue `from`, to its end or as far as the time
    /// lasts.
    fn exec_block(&mut self, b: Arc<Block>, from: usize, host: &mut dyn RspHost) {
        let gen = self.imem_gen;
        let last = b.issues.len() - 1;
        for (i, iss) in b.issues.iter().enumerate().skip(from) {
            if i > from && (self.clock <= 0 || self.status.halted || self.imem_gen != gen) {
                self.pipeline = iss.before;
                self.blocks.stopped = Some(Stopped {
                    block: Arc::clone(&b),
                    issue: i,
                    gen,
                });
                return;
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
                match &b.end {
                    End::DelaySlot { taken_extra, after } => {
                        let v = if !taken {
                            0
                        } else if self.pc & 4 != 0 {
                            2
                        } else {
                            1
                        };
                        if taken {
                            cost += taken_extra;
                        }
                        self.pipeline = after[v];
                    }
                    End::Plain(after) => self.pipeline = *after,
                }
                if taken && from == 0 {
                    self.note_taken(&b);
                }
            } else {
                debug_assert!(!taken);
            }
            self.clock -= i64::from(cost);
            self.dma_step(cost, host);
        }
    }

    /// `b` ended with a taken branch.
    fn note_taken(&mut self, b: &Arc<Block>) {
        let slot = &mut self.blocks.slots[(b.pc >> 2) as usize];
        if let Some(c) = slot.iter_mut().find(|c| Arc::ptr_eq(&c.block, b)) {
            if c.runs < HOT {
                c.taken += 1;
            }
        }
    }
}
