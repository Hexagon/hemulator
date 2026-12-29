//! Fast execution for the 80386 and later
//!
//! [`Cpu8086::run`] executes many instructions per call. Instructions in RAM
//! are decoded once into blocks (straight-line code within a 4 KB page) and
//! kept until the memory they came from is written. Each decoded instruction
//! is a function pointer with its operands.
//!
//! The rest of [`Cpu8086`] stays the reference: an instruction that is not
//! handled here, or that would fault, is left untouched and executed by
//! [`Cpu8086::step`]. That keeps exceptions, task switches and other system
//! behaviour in one place.
//!
//! - `mod.rs`: state, memory access, blocks, the run loop
//! - `decode.rs`: machine code to operations, clock cycles
//! - `ops.rs`: the operations
//! - `float.rs`: floating point and MMX
//! - `sse.rs`: SSE
//! - `segments.rs`: segment registers and far transfers
//! - `jit.rs`: native code for blocks that run often (feature `x86-jit`)
//!
//! References: Intel 80386 Programmer's Reference Manual; Intel486
//! Microprocessor Family Programmer's Reference Manual, chapter 10 (clock
//! counts); Intel Architecture Optimization Manual (1997), chapter 3 and
//! appendix A (Pentium pairing).

/// Evaluate to `Some(v)`, or leave the instruction to `step`
macro_rules! get {
    ($e:expr) => {
        match $e {
            Some(v) => v,
            None => return BAIL,
        }
    };
}

/// Go on unless the store failed; yields NEXT or EXIT
macro_rules! put {
    ($e:expr) => {
        match $e {
            BAIL => return BAIL,
            flow => flow,
        }
    };
}

mod decode;
mod float;
#[cfg(x86_jit)]
mod jit;
mod ops;
mod segments;
mod sse;

use super::*;
use crate::code_watch::{CodeWatch, PAGE_SIZE};
use pmode::SEG_CS;
use std::cell::Cell;
use std::collections::HashMap;

/// What the run loop does after an operation
type Flow = u32;
/// Go on with the next operation of the block
const NEXT: Flow = 0;
/// `ip` holds the address of the next instruction
const JUMP: Flow = 1;
/// Nothing was changed: `step` has to execute this instruction
const BAIL: Flow = 2;
/// Done, but the following operations of the block may be out of date
const EXIT: Flow = 3;
/// Done, and the caller has to look at interrupts
const STOP: Flow = 4;
/// Part of a repeated string instruction is done
const AGAIN: Flow = 5;

/// Index of the register that is always 0
const ZERO: u8 = 8;

type Handler<M> = fn(&mut Cpu8086<M>, &Op) -> Flow;

/// A decoded instruction. The meaning of the fields depends on the handler.
#[derive(Clone, Copy)]
struct Op {
    imm: u32,
    /// Address: (r[base] + (r[index] << scale) + disp) & mask, in seg
    disp: u32,
    mask: u32,
    base: u8,
    index: u8,
    scale: u8,
    seg: u8,
    /// Register operands (ModR/M reg and r/m, or the opcode)
    reg: u8,
    rm: u8,
    /// Offsets of this and the following instruction from the block start
    at: u16,
    next: u16,
    /// Clock cycles of the block up to and including this instruction
    cycles: u16,
}

struct Block<M: Memory8086> {
    ops: Vec<(Handler<M>, Op)>,
    /// Offset in RAM of the first instruction, and the mode it was decoded in
    key: u64,
    /// Its length in bytes
    len: u32,
    /// The 64-byte pieces of the page that it was decoded from
    pieces: u64,
    /// Changes when the slot gets another block
    generation: u32,
    /// Following blocks in the same page (index, generation): fallthrough
    /// and taken
    links: [Cell<(u32, u32)>; 2],
    /// Its native code, a [`jit::Native`], or 0
    #[cfg(x86_jit)]
    native: Cell<usize>,
    /// Runs without native code
    #[cfg(x86_jit)]
    heat: Cell<u16>,
}

const LOOKUP_SIZE: usize = 1 << 15;
/// Blocks are thrown away when there are this many
const MAX_BLOCKS: usize = 1 << 17;
const NO_BLOCK: u32 = u32::MAX;

/// The decoded blocks
struct Blocks<M: Memory8086> {
    blocks: Vec<Block<M>>,
    free: Vec<u32>,
    by_key: HashMap<u64, u32>,
    /// Block numbers per page of RAM
    by_page: HashMap<u32, Vec<u32>>,
    /// Latest blocks by hashed key
    lookup: Box<[u32]>,
}

impl<M: Memory8086> Default for Blocks<M> {
    fn default() -> Self {
        Self {
            blocks: Vec::new(),
            free: Vec::new(),
            by_key: HashMap::new(),
            by_page: HashMap::new(),
            lookup: Box::default(),
        }
    }
}

impl<M: Memory8086> Blocks<M> {
    #[inline(always)]
    fn slot(key: u64) -> usize {
        (key ^ (key >> 15)) as usize & (LOOKUP_SIZE - 1)
    }

    #[inline(always)]
    fn find(&mut self, key: u64) -> Option<u32> {
        let n = *self.lookup.get(Self::slot(key))?;
        if self.blocks.get(n as usize)?.key == key {
            return Some(n);
        }
        self.find_slow(key)
    }

    #[cold]
    fn find_slow(&mut self, key: u64) -> Option<u32> {
        let n = *self.by_key.get(&key)?;
        self.lookup[Self::slot(key)] = n;
        Some(n)
    }

    fn insert(&mut self, block: Block<M>) -> u32 {
        if self.lookup.is_empty() {
            self.lookup = vec![0; LOOKUP_SIZE].into();
        }
        let key = block.key;
        let page = (key as u32 as usize / PAGE_SIZE) as u32;
        let n = match self.free.pop() {
            Some(n) => {
                let generation = self.blocks[n as usize].generation;
                self.blocks[n as usize] = Block {
                    generation,
                    ..block
                };
                n
            }
            None => {
                self.blocks.push(block);
                self.blocks.len() as u32 - 1
            }
        };
        self.by_key.insert(key, n);
        self.by_page.entry(page).or_default().push(n);
        self.lookup[Self::slot(key)] = n;
        n
    }

    /// Drop the blocks of `page` that were decoded from `pieces`. Returns
    /// the pieces that the others come from.
    fn invalidate(&mut self, page: u32, pieces: u64) -> u64 {
        let Some(list) = self.by_page.get_mut(&page) else {
            return 0;
        };
        let mut left = 0;
        let (blocks, by_key, free) = (&mut self.blocks, &mut self.by_key, &mut self.free);
        list.retain(|&n| {
            let block = &mut blocks[n as usize];
            if block.pieces & pieces == 0 {
                left |= block.pieces;
                return true;
            }
            by_key.remove(&block.key);
            block.key = u64::MAX;
            block.generation = block.generation.wrapping_add(1);
            free.push(n);
            false
        });
        left
    }
}

const TLB_SIZE: usize = 1024;
/// Never equal to the address of a page
const NO_PAGE: u32 = 1;

/// Where a page of linear memory is in the RAM array
#[derive(Clone, Copy)]
struct Page {
    /// Linear address of the page when it can be read or written directly
    read: u32,
    write: u32,
    /// Offset in RAM minus the linear address. For a page of a device:
    /// physical minus linear address.
    add: u32,
    /// Linear address of a page whose accesses need more than `read` and
    /// `write` can say, with what is known about it in the low bits. 0 when
    /// there is none.
    ///
    /// - [`DEVICE_READ`], [`DEVICE_WRITE`]: the page is not RAM, and the
    ///   page tables allow the access. It goes to [`Memory8086::read`] or
    ///   [`Memory8086::write`] without asking the page tables again.
    /// - [`WATCHED_WRITE`]: the page is RAM with decoded instructions, and
    ///   the page tables allow writes. They go to the RAM, and the
    ///   [`CodeWatch`] is told.
    device: u32,
}

const DEVICE_READ: u32 = 1;
const DEVICE_WRITE: u32 = 2;
const WATCHED_WRITE: u32 = 4;

const EMPTY_PAGE: Page = Page {
    read: NO_PAGE,
    write: NO_PAGE,
    add: 0,
    device: 0,
};

/// The pages in use, for supervisor and user accesses
struct Pages {
    pages: Box<[Page; 2 * TLB_SIZE]>,
    /// The entries that are not empty, so that a flush does not have to
    /// clear them all: programs that go to real mode and back for every DOS
    /// call flush thousands of times per second with a few pages in use
    used: Vec<u16>,
    /// Too many are in use to list them
    many: bool,
}

/// More pages than this in use and a flush clears all entries
const LISTED_PAGES: usize = 256;

impl Default for Pages {
    fn default() -> Self {
        Self {
            pages: Box::new([EMPTY_PAGE; 2 * TLB_SIZE]),
            used: Vec::with_capacity(LISTED_PAGES),
            many: false,
        }
    }
}

impl Pages {
    fn flush(&mut self) {
        if self.many {
            self.pages.fill(EMPTY_PAGE);
            self.many = false;
        } else {
            for n in &self.used {
                self.pages[*n as usize] = EMPTY_PAGE;
            }
        }
        self.used.clear();
    }

    fn flush_page(&mut self, lin: u32) {
        let n = (lin >> 12) as usize & (TLB_SIZE - 1);
        self.pages[n] = EMPTY_PAGE;
        self.pages[n + TLB_SIZE] = EMPTY_PAGE;
    }

    fn forbid_writes(&mut self) {
        if self.many {
            for page in self.pages.iter_mut() {
                page.write = NO_PAGE;
            }
        } else {
            for n in &self.used {
                self.pages[*n as usize].write = NO_PAGE;
            }
        }
    }

    /// Entry `n` is about to be filled in
    fn mark_used(&mut self, n: usize) {
        if self.many {
            return;
        }
        let page = &self.pages[n];
        if page.read != NO_PAGE || page.write != NO_PAGE || page.device != 0 {
            // Listed when it was filled in
            return;
        }
        if self.used.len() == LISTED_PAGES {
            self.many = true;
            self.used.clear();
        } else {
            self.used.push(n as u16);
        }
    }
}

/// The offsets that may be accessed in a segment. Only segments that grow down
/// do not start at 0.
#[derive(Clone, Copy)]
struct Offsets {
    start: u32,
    length: u64,
}

const NO_OFFSETS: Offsets = Offsets {
    start: 0,
    length: 0,
};

/// A memory operand: an offset in the segment of a register
#[derive(Clone, Copy)]
struct Place {
    segment: usize,
    offset: u32,
}

impl Place {
    #[inline(always)]
    fn new(segment: usize, offset: u32) -> Self {
        Self {
            segment: segment & 7,
            offset,
        }
    }

    #[inline(always)]
    fn plus(self, n: u32) -> Self {
        Self {
            offset: self.offset.wrapping_add(n),
            ..self
        }
    }
}

/// State while [`Cpu8086::run`] executes; registers are copied in and out
pub(super) struct Fast<M: Memory8086> {
    /// EAX, ECX, EDX, EBX, ESP, EBP, ESI, EDI, then zeros
    r: [u32; 16],
    /// ZF: this is 0
    zero: u32,
    /// SF: bit 31. PF: parity of the low byte.
    sign: u32,
    /// CF: bit 31. OF: bit 31 xor bit 30. AF: bit 3.
    carry: u32,
    /// Linear bases of ES, CS, SS, DS, FS, GS
    seg: [u32; 8],
    /// What may be read and written in these segments. All other accesses are
    /// left to `step`.
    readable: [Offsets; 8],
    writable: [Offsets; 8],
    /// The offset after the last one that code can be fetched from
    code_end: u64,
    /// Mask of the stack pointer
    stack_mask: u32,
    /// `TLB_SIZE` when CPL is 3
    user: usize,
    /// Code and stack size bits of the block keys
    mode: u64,
    /// Floating point and MMX instructions can be executed
    fpu: bool,
    /// Those on XMM registers can
    sse: bool,
    /// Which link of the block to follow after `JUMP`; 2 for none
    link: usize,
    /// Cycles of this run before the block that is executed
    run_cycles: u32,
    /// Cycles of repeated string instructions, besides those in `Op`
    extra_cycles: u32,
    /// Decoded instructions have been written to
    code_changed: bool,
    /// [`Memory8086::ram_mut`] during a run, for native code
    #[cfg(x86_jit)]
    ram: usize,
    #[cfg(x86_jit)]
    ram_len: usize,
    /// For native code, which goes from block to block by itself: the
    /// budget of the run, the block whose code returned, where the blocks
    /// are and how many, and the way into the code (a [`jit::Native`])
    #[cfg(x86_jit)]
    budget: u32,
    #[cfg(x86_jit)]
    current: u32,
    #[cfg(x86_jit)]
    block_base: usize,
    #[cfg(x86_jit)]
    block_count: usize,
    /// `Blocks::lookup`, for native code
    #[cfg(x86_jit)]
    lookup: usize,
    #[cfg(x86_jit)]
    enter: usize,
    pages: Pages,
    map_version: u32,
    /// `None` while `run` works with them
    blocks: Option<Box<Blocks<M>>>,
    /// Keys of the blocks of a save state, which are decoded again in the next
    /// run. How long a run takes depends on where its blocks begin and end, so
    /// a machine that loads a state needs the same ones to go on the same.
    restore: Vec<u64>,
    /// The compiler of native code, once it was needed. `Some(None)`: there
    /// is none on this host.
    #[cfg(x86_jit)]
    jit: Option<Option<Box<jit::Jit>>>,
}

/// Let the tests of this thread compile every block to native code, where
/// there is a recompiler, instead of some of them
#[cfg(test)]
pub(super) fn compile_every_block() {
    compile_blocks(1);
}

/// Let the tests of this thread compile one block in `every`, or none if
/// that is 0
#[cfg(test)]
pub(super) fn compile_blocks(every: u32) {
    #[cfg(x86_jit)]
    jit::EVERY.set(every);
    #[cfg(not(x86_jit))]
    let _ = every;
}

/// The decoded code in a save state: the keys of the blocks
pub(super) mod saved {
    use super::*;
    use crate::serde_state::Blob;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer, M: Memory8086>(
        fast: &Fast<M>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let mut keys = fast.restore.clone();
        if let Some(blocks) = &fast.blocks {
            keys.extend(blocks.by_key.keys());
        }
        keys.sort_unstable();
        Blob(keys).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, M: Memory8086>(
        d: D,
    ) -> Result<Fast<M>, D::Error> {
        Ok(Fast {
            restore: Blob::deserialize(d)?.0,
            ..Fast::default()
        })
    }
}

impl<M: Memory8086> Fast<M> {
    /// The page tables or the memory map changed
    pub(super) fn flush_pages(&mut self) {
        self.pages.flush();
    }

    pub(super) fn flush_page(&mut self, lin: u32) {
        self.pages.flush_page(lin);
    }
}

impl<M: Memory8086> std::fmt::Debug for Fast<M> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Fast")
    }
}

impl<M: Memory8086> Default for Fast<M> {
    fn default() -> Self {
        Self {
            r: [0; 16],
            zero: 0,
            sign: 0,
            carry: 0,
            seg: [0; 8],
            readable: [NO_OFFSETS; 8],
            writable: [NO_OFFSETS; 8],
            code_end: 0,
            stack_mask: 0,
            user: 0,
            mode: 0,
            fpu: false,
            sse: false,
            link: 2,
            run_cycles: 0,
            extra_cycles: 0,
            code_changed: false,
            pages: Pages::default(),
            map_version: 0,
            blocks: None,
            restore: Vec::new(),
            #[cfg(x86_jit)]
            jit: None,
            #[cfg(x86_jit)]
            ram: 0,
            #[cfg(x86_jit)]
            ram_len: 0,
            #[cfg(x86_jit)]
            budget: 0,
            #[cfg(x86_jit)]
            current: 0,
            #[cfg(x86_jit)]
            block_base: 0,
            #[cfg(x86_jit)]
            block_count: 0,
            #[cfg(x86_jit)]
            lookup: 0,
            #[cfg(x86_jit)]
            enter: 0,
        }
    }
}

const MODE_CODE32: u64 = 1 << 32;
const MODE_STACK32: u64 = 1 << 33;

impl<M: Memory8086> Cpu8086<M> {
    /// Execute instructions for about `budget` clock cycles and return the
    /// cycles used. Returns 0 when the next instruction needs
    /// [`Cpu8086::step`]: port I/O that the machine does not answer through
    /// [`Memory8086::io_read_in_run`], software interrupts, HLT, instructions
    /// outside RAM and everything on processors before the 80386.
    ///
    /// Returns early when interrupts may have been enabled.
    pub fn run(&mut self, budget: u32) -> u32 {
        if self.halted
            || self.shutdown
            || !self.model.supports_80386_instructions()
            || self.memory.ram().is_empty()
            // Interrupts come after the instruction that follows STI, so that has
            // to be executed alone: CLI may come next.
            || self.irq_inhibit
            || self.is_debugging()
        {
            return 0;
        }
        let version = self.memory.ram_map_version();
        if version != self.fast.map_version {
            self.fast.map_version = version;
            self.fast.pages.flush();
        }
        let mut blocks = self.fast.blocks.take().unwrap_or_default();
        for key in std::mem::take(&mut self.fast.restore) {
            if let Some(block) = self.decode_block(key) {
                blocks.insert(block);
            }
        }
        #[cfg(x86_jit)]
        {
            self.collect_native(&blocks);
            // The RAM stays where it is during a run
            let ram = self.memory.ram_mut();
            (self.fast.ram, self.fast.ram_len) = (ram.as_mut_ptr() as usize, ram.len());
        }
        self.fast_enter();
        let cycles = self.run_blocks(&mut blocks, budget);
        self.fast.blocks = Some(blocks);
        self.fast_leave();
        self.cycles += cycles as u64;
        if self.model.supports_pentium_instructions() {
            self.tsc = self.tsc.wrapping_add(cycles as u64);
        }
        cycles
    }

    fn run_blocks(&mut self, blocks: &mut Blocks<M>, budget: u32) -> u32 {
        let mut cycles = 0;
        #[cfg(x86_jit)]
        {
            self.fast.budget = budget;
        }
        // The block and link that lead to the next block
        let mut from: Option<(u32, usize)> = None;
        loop {
            if self.fast.code_changed || self.memory.code_watch().is_some_and(|w| w.has_changes()) {
                self.fast.code_changed = false;
                self.drop_changed_blocks(blocks);
                from = None;
            }
            let known = blocks.blocks.len();
            let Some(mut n) = self.find_block(blocks) else {
                return cycles;
            };
            if blocks.blocks.len() < known {
                // They were all thrown away to make room
                from = None;
            }
            if let Some((block, link)) = from {
                blocks.blocks[block as usize].links[link]
                    .set((n, blocks.blocks[n as usize].generation));
            }
            // Follow the links between blocks as long as possible
            loop {
                #[cfg_attr(not(x86_jit), allow(unused_mut))]
                let mut block = &blocks.blocks[n as usize];
                if self.ip as u64 + block.len as u64 > self.fast.code_end {
                    // `step` goes on to the end of the segment
                    return cycles;
                }
                self.fast.run_cycles = cycles;
                let mut flow = EXIT;
                let mut last = &block.ops[0].1;
                // The tests run native code from the first time
                #[cfg(all(x86_jit, test))]
                self.heat(blocks, n);
                #[cfg(x86_jit)]
                let native = block.native.get();
                #[cfg(not(x86_jit))]
                let native = 0usize;
                if native != 0 {
                    #[cfg(x86_jit)]
                    {
                        self.fast.block_base = blocks.blocks.as_ptr() as usize;
                        self.fast.block_count = blocks.blocks.len();
                        self.fast.lookup = blocks.lookup.as_ptr() as usize;
                        // SAFETY: the code was compiled from this block for
                        // this type of CPU, and lives until the next reset
                        // of the compiler, which takes it from the blocks
                        // first. The same holds for the blocks it goes on
                        // to, and no block is added or removed meanwhile.
                        let result = unsafe {
                            let enter = std::mem::transmute::<usize, jit::Native>(self.fast.enter);
                            enter(std::ptr::from_mut(self).cast(), native)
                        };
                        // The code may have gone on to other blocks
                        n = self.fast.current;
                        block = &blocks.blocks[n as usize];
                        cycles = self.fast.run_cycles;
                        flow = result as u8 as Flow;
                        last = &block.ops[(result >> 8) as usize].1;
                    }
                } else {
                    for (handler, op) in &block.ops {
                        flow = handler(self, op);
                        if flow != NEXT {
                            last = op;
                            break;
                        }
                    }
                    #[cfg(all(x86_jit, not(test)))]
                    self.heat(blocks, n);
                }
                cycles += last.cycles as u32 + std::mem::take(&mut self.fast.extra_cycles);
                match flow {
                    JUMP => {
                        if cycles >= budget {
                            return cycles;
                        }
                        if self.fast.code_changed {
                            from = None;
                            break;
                        }
                        let link = self.fast.link;
                        if link < 2 {
                            let (to, generation) = block.links[link].get();
                            if let Some(next) = blocks.blocks.get(to as usize) {
                                if next.generation == generation {
                                    n = to;
                                    continue;
                                }
                            }
                            from = Some((n, link));
                        } else {
                            from = None;
                        }
                        break;
                    }
                    BAIL => {
                        // Take back the cycles of this instruction
                        let at = block.ops.partition_point(|(_, op)| op.at < last.at);
                        let before = if at == 0 {
                            0
                        } else {
                            block.ops[at - 1].1.cycles
                        };
                        cycles -= (last.cycles - before) as u32;
                        self.ip = self.ip.wrapping_add(last.at as u32);
                        return cycles;
                    }
                    AGAIN => {
                        self.ip = self.ip.wrapping_add(last.at as u32);
                    }
                    _ => {
                        self.ip = self.ip.wrapping_add(last.next as u32);
                        if flow == STOP {
                            return cycles;
                        }
                    }
                }
                from = None;
                if cycles >= budget {
                    return cycles;
                }
                break;
            }
        }
    }

    /// The block at CS:EIP, decoded if it is new. `None` when it is not in
    /// RAM or not mapped.
    #[inline]
    fn find_block(&mut self, blocks: &mut Blocks<M>) -> Option<u32> {
        let lin = self.fast.seg[SEG_CS].wrapping_add(self.ip);
        let page = self.fast.pages.pages[self.page_index(lin)];
        let offset = if page.read == lin & 0xFFFF_F000 {
            lin.wrapping_add(page.add)
        } else {
            self.map_page(lin, false)? + (lin & 0xFFF)
        };
        let key = offset as u64 | self.fast.mode;
        if let Some(n) = blocks.find(key) {
            return Some(n);
        }
        self.new_block(blocks, key)
    }

    #[cold]
    fn new_block(&mut self, blocks: &mut Blocks<M>, key: u64) -> Option<u32> {
        if blocks.blocks.len() - blocks.free.len() >= MAX_BLOCKS {
            *blocks = Blocks::default();
            // Their code goes with them, and what is being compiled for them
            #[cfg(x86_jit)]
            if let Some(Some(jit)) = &mut self.fast.jit {
                jit.reset();
            }
        }
        let offset = key as u32 as usize;
        let page = offset / PAGE_SIZE;
        let block = self.decode_block(key)?;
        let pieces = block.pieces;
        let n = blocks.insert(block);
        let watch = self.memory.code_watch()?;
        let first = !watch.is_marked(offset);
        watch.mark_more(page, pieces);
        if first {
            // Writes to this page have to be seen from now on
            self.fast.pages.forbid_writes();
        }
        Some(n)
    }

    /// Whether blocks that run often get native code. False on hosts
    /// without the recompiler, for the models before the 80386, and when the
    /// environment variable `HEMU_X86_JIT` is 0.
    pub fn recompiles(&self) -> bool {
        #[cfg(x86_jit)]
        {
            self.model.supports_80386_instructions()
                && jit::enabled()
                && !matches!(self.fast.jit, Some(None))
        }
        #[cfg(not(x86_jit))]
        false
    }

    /// Count a run of block `n` without native code, and ask for its code
    /// when it has run often
    #[cfg(x86_jit)]
    #[inline(always)]
    fn heat(&mut self, blocks: &Blocks<M>, n: u32) {
        let block = &blocks.blocks[n as usize];
        let heat = block.heat.get();
        if heat < jit::HOT {
            block.heat.set(heat + 1);
            if heat + 1 == jit::HOT {
                self.request_native(blocks, n);
            }
        }
    }

    #[cfg(x86_jit)]
    #[cold]
    fn request_native(&mut self, blocks: &Blocks<M>, n: u32) {
        let jit = self
            .fast
            .jit
            .get_or_insert_with(|| jit::Jit::start::<M>(Self::native_kinds()));
        if let Some(jit) = jit {
            self.fast.enter = jit.enter;
            jit.request(n, &blocks.blocks[n as usize]);
            if cfg!(test) {
                jit.collect(blocks, true);
            }
        }
    }

    /// Take over the code that the compiler has finished
    #[cfg(x86_jit)]
    #[inline(always)]
    fn collect_native(&mut self, blocks: &Blocks<M>) {
        let Some(Some(jit)) = &mut self.fast.jit else {
            return;
        };
        if jit.is_full() {
            for block in &blocks.blocks {
                block.native.set(0);
                block.heat.set(0);
            }
            jit.reset();
        }
        jit.collect(blocks, false);
    }

    fn drop_changed_blocks(&mut self, blocks: &mut Blocks<M>) {
        let Some(watch) = self.memory.code_watch() else {
            return;
        };
        for (page, pieces) in watch.take_changes() {
            let left = blocks.invalidate(page, pieces);
            watch.mark(page as usize, left);
        }
    }

    /// Copy the registers in
    fn fast_enter(&mut self) {
        let f = &mut self.fast;
        f.r[..8].copy_from_slice(&[
            self.ax, self.cx, self.dx, self.bx, self.sp, self.bp, self.si, self.di,
        ]);
        f.zero = !self.flags & FLAG_ZF;
        f.sign = (self.flags & FLAG_SF) << 24 | (!self.flags & FLAG_PF) >> 2;
        let cf = self.flags & FLAG_CF;
        let of = (self.flags & FLAG_OF) >> 11;
        f.carry = cf << 31 | (cf ^ of) << 30 | (self.flags & FLAG_AF) >> 1;
        self.fast_enter_mode();
    }

    /// Look up what depends on the segment registers and the mode
    fn fast_enter_mode(&mut self) {
        let plain = !self.cache_dirty || self.in_v86_mode();
        for i in 0..6 {
            let v = self.seg_value(i);
            let c = &self.seg_cache[i];
            self.fast.seg[i] = if plain {
                (v as u32) << 4
            } else if c.selector == v {
                c.base
            } else {
                self.seg_base(v)
            };
            self.fast_enter_limits(i);
        }
        self.fast.stack_mask = self.sp_mask();
        self.fast.fpu = self.fpu_available();
        self.fast.sse = self.sse_available();
        self.fast.user = if self.cpl() == 3 { TLB_SIZE } else { 0 };
        self.fast.mode = if self.code32() { MODE_CODE32 } else { 0 }
            | if self.stack32() { MODE_STACK32 } else { 0 };
    }

    /// Look up what may be accessed in the segment of register `idx`
    fn fast_enter_limits(&mut self, idx: usize) {
        let [read, write] = [false, true].map(|is_write| {
            let extent = self.extent(idx, is_write);
            Offsets {
                start: extent.start,
                length: extent.end.saturating_sub(extent.start as u64),
            }
        });
        self.fast.readable[idx] = read;
        self.fast.writable[idx] = write;
        if idx == SEG_CS {
            self.fast.code_end = self.code_limit() as u64 + 1;
        }
    }

    /// Copy the registers out
    fn fast_leave(&mut self) {
        self.flags = self.fast_flags();
        let r = &self.fast.r;
        self.ax = r[0];
        self.cx = r[1];
        self.dx = r[2];
        self.bx = r[3];
        self.sp = r[4];
        self.bp = r[5];
        self.si = r[6];
        self.di = r[7];
    }

    /// EFLAGS with the arithmetic flags as they are now
    fn fast_flags(&self) -> u32 {
        let f = &self.fast;
        let mut v = self.flags & !(FLAG_CF | FLAG_PF | FLAG_AF | FLAG_ZF | FLAG_SF | FLAG_OF);
        v |= f.carry >> 31;
        v |= (f.carry ^ f.carry << 1) >> 31 << 11;
        v |= (f.carry & 8) << 1;
        if f.zero == 0 {
            v |= FLAG_ZF;
        }
        v |= f.sign >> 31 << 7;
        if (f.sign as u8).count_ones() & 1 == 0 {
            v |= FLAG_PF;
        }
        v
    }

    // ------------------------------------------------------------------
    // Memory. W is the size in bytes. Functions that return None or BAIL
    // have changed nothing.
    // ------------------------------------------------------------------

    #[inline(always)]
    fn page_index(&self, lin: u32) -> usize {
        ((lin >> 12) as usize & (TLB_SIZE - 1)) | self.fast.user
    }

    /// Physical address, without raising a page fault
    fn probe(&mut self, lin: u32, write: bool) -> Option<u32> {
        let cr2 = self.cr2;
        let access = if write {
            paging::Access::Write
        } else {
            paging::Access::Read
        };
        let address = self.translate(lin, access, self.fast.user == 0);
        if address.is_none() {
            self.pending_fault = None;
            self.cr2 = cr2;
        }
        address
    }

    /// Offset in RAM of the page with `lin`, which is remembered. `None` if
    /// it is not RAM or not accessible.
    #[cold]
    #[inline(never)]
    fn map_page(&mut self, lin: u32, write: bool) -> Option<u32> {
        let physical = self.probe(lin, write)?;
        let offset = self.memory.ram_page(physical & 0xFFFF_F000)?;
        let has_code = self.memory.code_watch()?.is_marked(offset as usize);
        let n = self.page_index(lin);
        let tag = lin & 0xFFFF_F000;
        self.fast.pages.mark_used(n);
        let page = &mut self.fast.pages.pages[n];
        let add = offset.wrapping_sub(tag);
        if page.add != add
            || (page.read != tag && page.write != tag)
            || page.device & (DEVICE_READ | DEVICE_WRITE) != 0
        {
            *page = Page { add, ..EMPTY_PAGE };
        }
        page.read = tag;
        if write {
            if has_code {
                page.device = tag | WATCHED_WRITE;
            } else {
                page.write = tag;
                page.device = 0;
            }
        }
        Some(offset)
    }

    #[inline(always)]
    fn ram_get<const W: u32>(&self, at: usize) -> u32 {
        let ram = self.memory.ram();
        match W {
            1 => ram[at] as u32,
            2 => u16::from_le_bytes(ram[at..at + 2].try_into().unwrap()) as u32,
            _ => u32::from_le_bytes(ram[at..at + 4].try_into().unwrap()),
        }
    }

    #[inline(always)]
    fn ram_set<const W: u32>(&mut self, at: usize, v: u32) {
        let ram = self.memory.ram_mut();
        match W {
            1 => ram[at] = v as u8,
            2 => ram[at..at + 2].copy_from_slice(&(v as u16).to_le_bytes()),
            _ => ram[at..at + 4].copy_from_slice(&v.to_le_bytes()),
        }
    }

    #[inline(always)]
    fn linear_of(&self, at: Place) -> u32 {
        self.fast.seg[at.segment].wrapping_add(at.offset)
    }

    /// Whether the operand is inside the segment
    #[inline(always)]
    fn is_inside<const W: u32>(offsets: &[Offsets; 8], at: Place) -> bool {
        let allowed = &offsets[at.segment];
        // Offsets below the start wrap to beyond the length
        at.offset.wrapping_sub(allowed.start) as u64 + W as u64 <= allowed.length
    }

    /// Whether a write would succeed
    fn may_write<const W: u32>(&mut self, at: Place) -> bool {
        let lin = self.linear_of(at);
        Self::is_inside::<W>(&self.fast.writable, at)
            && self.probe(lin, true).is_some()
            && self.probe(lin.wrapping_add(W - 1), true).is_some()
    }

    #[inline(always)]
    fn load<const W: u32>(&mut self, at: Place) -> Option<u32> {
        if !Self::is_inside::<W>(&self.fast.readable, at) {
            return None;
        }
        self.load_linear::<W>(self.linear_of(at))
    }

    #[inline(always)]
    fn load_linear<const W: u32>(&mut self, lin: u32) -> Option<u32> {
        let page = &self.fast.pages.pages[self.page_index(lin)];
        if page.read == lin.wrapping_add(W - 1) & 0xFFFF_F000 {
            let at = lin.wrapping_add(page.add) as usize;
            return Some(self.ram_get::<W>(at));
        }
        self.load_slow(lin, W)
    }

    /// Page not seen before, across a page boundary, or a device
    #[cold]
    #[inline(never)]
    fn load_slow(&mut self, lin: u32, size: u32) -> Option<u32> {
        if (lin & 0xFFF) + size <= 0x1000 {
            let page = self.fast.pages.pages[self.page_index(lin)];
            if page.device & !DEVICE_WRITE == lin & 0xFFFF_F000 | DEVICE_READ {
                let first = lin.wrapping_add(page.add);
                let mut v = 0;
                for i in 0..size {
                    v |= (self.memory.read(first + i) as u32) << (8 * i);
                }
                return Some(v);
            }
            if let Some(offset) = self.map_page(lin, false) {
                let at = (offset + (lin & 0xFFF)) as usize;
                return Some(match size {
                    1 => self.ram_get::<1>(at),
                    2 => self.ram_get::<2>(at),
                    _ => self.ram_get::<4>(at),
                });
            }
            let first = self.probe(lin, false)?;
            self.map_device(lin, first, DEVICE_READ);
            let mut v = 0;
            for i in 0..size {
                v |= (self.memory.read(first + i) as u32) << (8 * i);
            }
            return Some(v);
        }
        let last = self.probe(lin.wrapping_add(size - 1), false)?;
        let first = self.probe(lin, false)?;
        let mut v = 0;
        for i in 0..size {
            v |= (self.memory.read(Self::part(lin, first, last, size, i)) as u32) << (8 * i);
        }
        Some(v)
    }

    /// Physical address of byte `i` of an operand that may cross a page
    fn part(lin: u32, first: u32, last: u32, size: u32, i: u32) -> u32 {
        if (lin & 0xFFF) + i < 0x1000 {
            first.wrapping_add(i)
        } else {
            last.wrapping_sub(size - 1 - i)
        }
    }

    #[inline(always)]
    fn load_qword(&mut self, at: Place) -> Option<u64> {
        if !Self::is_inside::<8>(&self.fast.readable, at) {
            return None;
        }
        let lin = self.linear_of(at);
        let page = &self.fast.pages.pages[self.page_index(lin)];
        if page.read == lin.wrapping_add(7) & 0xFFFF_F000 {
            let at = lin.wrapping_add(page.add) as usize;
            let bytes = &self.memory.ram()[at..at + 8];
            return Some(u64::from_le_bytes(bytes.try_into().unwrap()));
        }
        let high = self.load::<4>(at.plus(4))?;
        Some(self.load::<4>(at)? as u64 | (high as u64) << 32)
    }

    #[inline(always)]
    fn store_qword(&mut self, at: Place, v: u64) -> Flow {
        if !Self::is_inside::<8>(&self.fast.writable, at) {
            return BAIL;
        }
        let lin = self.linear_of(at);
        let page = &self.fast.pages.pages[self.page_index(lin)];
        if page.write == lin.wrapping_add(7) & 0xFFFF_F000 {
            let at = lin.wrapping_add(page.add) as usize;
            self.memory.ram_mut()[at..at + 8].copy_from_slice(&v.to_le_bytes());
            return NEXT;
        }
        if !self.may_write::<8>(at) {
            return BAIL;
        }
        let low = self.store::<4>(at, v as u32);
        // EXIT is above NEXT
        low.max(self.store::<4>(at.plus(4), (v >> 32) as u32))
    }

    /// Returns NEXT, BAIL, or EXIT when decoded instructions were written
    #[inline(always)]
    fn store<const W: u32>(&mut self, at: Place, v: u32) -> Flow {
        if !Self::is_inside::<W>(&self.fast.writable, at) {
            return BAIL;
        }
        let lin = self.linear_of(at);
        let page = &self.fast.pages.pages[self.page_index(lin)];
        if page.write == lin.wrapping_add(W - 1) & 0xFFFF_F000 {
            let at = lin.wrapping_add(page.add) as usize;
            self.ram_set::<W>(at, v);
            return NEXT;
        }
        self.store_slow(lin, v, W)
    }

    #[cold]
    #[inline(never)]
    fn store_slow(&mut self, lin: u32, v: u32, size: u32) -> Flow {
        let within = (lin & 0xFFF) + size <= 0x1000;
        if within {
            let page = self.fast.pages.pages[self.page_index(lin)];
            if page.device & !DEVICE_READ == lin & 0xFFFF_F000 | DEVICE_WRITE {
                let first = lin.wrapping_add(page.add);
                for i in 0..size {
                    self.memory.write(first + i, (v >> (8 * i)) as u8);
                }
                return self.after_slow_store();
            }
            if page.device == lin & 0xFFFF_F000 | WATCHED_WRITE {
                return self.store_watched(lin, v, size);
            }
            if self.map_page(lin, true).is_none() {
                let Some(first) = self.probe(lin, true) else {
                    return BAIL;
                };
                self.map_device(lin, first, DEVICE_WRITE);
                for i in 0..size {
                    self.memory.write(first + i, (v >> (8 * i)) as u8);
                }
                return self.after_slow_store();
            }
            let page = self.fast.pages.pages[self.page_index(lin)];
            if page.device == lin & 0xFFFF_F000 | WATCHED_WRITE {
                return self.store_watched(lin, v, size);
            }
        }
        let Some(last) = self.probe(lin.wrapping_add(size - 1), true) else {
            return BAIL;
        };
        let Some(first) = self.probe(lin, true) else {
            return BAIL;
        };
        for i in 0..size {
            self.memory
                .write(Self::part(lin, first, last, size, i), (v >> (8 * i)) as u8);
        }
        self.after_slow_store()
    }

    /// Write within a page of RAM that holds decoded instructions, which
    /// the page table entry of `lin` says
    fn store_watched(&mut self, lin: u32, v: u32, size: u32) -> Flow {
        let n = self.page_index(lin);
        let at = lin.wrapping_add(self.fast.pages.pages[n].add) as usize;
        match size {
            1 => self.ram_set::<1>(at, v),
            2 => self.ram_set::<2>(at, v),
            _ => self.ram_set::<4>(at, v),
        }
        let Some(watch) = self.memory.code_watch() else {
            return NEXT;
        };
        let last = at + size as usize - 1;
        // The marks are for pieces of 64 bytes
        let changed = watch.written(at) | (last >> 6 != at >> 6 && watch.written(last));
        if changed {
            self.fast.code_changed = true;
            return EXIT;
        }
        if !watch.is_marked(at) {
            // Its instructions are gone: write directly from now on
            let page = &mut self.fast.pages.pages[n];
            page.write = lin & 0xFFFF_F000;
            page.device = 0;
        }
        NEXT
    }

    /// EXIT when a write through [`Memory8086::write`] changed decoded
    /// instructions
    #[inline(always)]
    fn after_slow_store(&mut self) -> Flow {
        if self.memory.code_watch().is_some_and(|w| w.has_changes()) {
            self.fast.code_changed = true;
            return EXIT;
        }
        NEXT
    }

    /// Remember that the page with `lin` is not RAM, is at `physical` and
    /// allows `access`
    fn map_device(&mut self, lin: u32, physical: u32, access: u32) {
        let n = self.page_index(lin);
        let tag = lin & 0xFFFF_F000;
        self.fast.pages.mark_used(n);
        let page = &mut self.fast.pages.pages[n];
        let add = physical.wrapping_sub(lin);
        if page.device & 0xFFFF_F000 != tag || page.add != add || page.device == 0 {
            *page = Page { add, ..EMPTY_PAGE };
            page.device = tag;
        }
        page.device |= access;
    }

    /// Read, change and write. `f` runs only when both accesses succeed.
    #[inline(always)]
    fn modify<const W: u32>(&mut self, at: Place, f: impl FnOnce(&mut Self, u32) -> u32) -> Flow {
        if !Self::is_inside::<W>(&self.fast.writable, at) {
            return BAIL;
        }
        let lin = self.linear_of(at);
        let page = &self.fast.pages.pages[self.page_index(lin)];
        if page.write == lin.wrapping_add(W - 1) & 0xFFFF_F000 {
            let at = lin.wrapping_add(page.add) as usize;
            let v = self.ram_get::<W>(at);
            let v = f(self, v);
            self.ram_set::<W>(at, v);
            return NEXT;
        }
        if page.device == lin.wrapping_add(W - 1) & 0xFFFF_F000 | WATCHED_WRITE {
            let v = self.ram_get::<W>(lin.wrapping_add(page.add) as usize);
            let v = f(self, v);
            return self.store_watched(lin, v, W);
        }
        if self.probe(lin, true).is_none() || self.probe(lin.wrapping_add(W - 1), true).is_none() {
            return BAIL;
        }
        let Some(v) = self.load_slow(lin, W) else {
            return BAIL;
        };
        let v = f(self, v);
        self.store_slow(lin, v, W)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(pages: &mut Pages, n: usize) {
        pages.mark_used(n);
        pages.pages[n] = Page {
            read: 0x1000,
            write: 0x1000,
            add: 0,
            device: 0,
        };
    }

    fn filled(pages: &Pages) -> usize {
        let used = |page: &&Page| page.read != NO_PAGE || page.write != NO_PAGE;
        pages.pages.iter().filter(used).count()
    }

    #[test]
    fn a_flush_empties_the_few_pages_in_use() {
        let mut pages = Pages::default();
        for n in [0, 5, TLB_SIZE + 5, 2 * TLB_SIZE - 1] {
            fill(&mut pages, n);
            // Filled in again, as when a page gets the right to write
            fill(&mut pages, n);
        }
        assert_eq!((filled(&pages), pages.used.len()), (4, 4));
        pages.forbid_writes();
        assert!(pages.pages.iter().all(|page| page.write == NO_PAGE));
        assert_eq!(filled(&pages), 4);
        pages.flush();
        assert_eq!((filled(&pages), pages.used.len()), (0, 0));
    }

    #[test]
    fn a_flush_empties_more_pages_than_are_listed() {
        let mut pages = Pages::default();
        for n in 0..LISTED_PAGES + 50 {
            fill(&mut pages, n * 3);
        }
        assert!(pages.many);
        pages.forbid_writes();
        assert!(pages.pages.iter().all(|page| page.write == NO_PAGE));
        assert_eq!(filled(&pages), LISTED_PAGES + 50);
        pages.flush();
        assert_eq!(filled(&pages), 0);
        // And it lists again
        fill(&mut pages, 7);
        pages.flush();
        assert_eq!(filled(&pages), 0);
    }

    #[test]
    fn a_page_that_was_flushed_alone_is_listed_again() {
        let mut pages = Pages::default();
        for _ in 0..3 * LISTED_PAGES {
            fill(&mut pages, 9);
            pages.flush_page(9 << 12);
        }
        fill(&mut pages, 9);
        pages.flush();
        assert_eq!(filled(&pages), 0);
    }
}
