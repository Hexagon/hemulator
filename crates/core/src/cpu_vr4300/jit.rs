//! VR4300 recompiler: native code for the run engine (`block.rs`), generated
//! with Cranelift (`jit/translate.rs`).
//!
//! The unit of compilation is a region: what can be reached from an address
//! within the next [`MAX_WORDS`] instructions, loops included. A region is a
//! function `fn(cpu, left, pc) -> left`, where `left` is the number of
//! cycles until the run has to stop. Regions jump to each other directly
//! through a table of the code for each address and only return to
//! [`Vr4300::run_block`]'s loop when time is up, for the few instructions
//! that are left to the interpreter, or where there is no code yet.
//!
//! What native code does not do itself (cache misses, accesses that are not
//! plain cached ones, rare instructions, exceptions) it hands to
//! [`Vr4300::native_instruction`], which executes the instruction with the
//! interpreter's code.
//!
//! Regions are compiled on a background thread, in batches; until a region's
//! code arrives the interpreter runs it, so emulation results do not depend
//! on when compilation finishes. Code belongs to an address and the contents
//! of the instruction cache lines it was made from (their numbers, see
//! `cache.rs`), and checks these whenever it enters a line. Code that is
//! evicted from the instruction cache and fetched again unchanged is compiled
//! only once.

use super::block::Blocks;
use super::cache::{DCache, DTag, ICache};
use super::cop0::Cop0;
use super::fpu::{Fpu, Quick};
use super::{FpuMode, Vr4300, Vr4300Bus};
use crate::codegen::{CodeSpace, Compiler};
use cranelift_codegen::ir::{types, AbiParam, InstBuilder, MemFlagsData, Signature};
use cranelift_codegen::isa::CallConv;
use cranelift_module::FuncId;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::mem::offset_of;

mod translate;

/// Longest region, in instructions.
const MAX_WORDS: usize = 64;

/// How often runs or jumps reach an address before its code is compiled.
/// Compiling costs far more than interpreting code a few times. The unit
/// tests use a low number, so that their short loops do run native code.
const HOT: u16 = if cfg!(test) { 3 } else { 32 };

/// In place of that count: there is no use in looking for code, as the
/// compiler has yet to deliver it or could not make any. Counts up too, so
/// that an address does not suffer forever from one that shares its place.
const WAITING: u16 = 0xFE00;

/// Size of the dispatch table. Addresses 1 MiB apart share a place.
const TABLE_BITS: u32 = 18;
const TABLE_MASK: u32 = (1 << TABLE_BITS) - 1;

/// Memory for code. When it is nearly full, all code is thrown away.
const CODE_SPACE: usize = if cfg!(test) { 1 << 20 } else { 64 << 20 };

/// What native code gets back from a helper that has stored the state of the
/// CPU, and returns then, in place of the cycles left. Far less than any
/// number of cycles a run can be late.
pub(crate) const STOPPED: i64 = i32::MIN as i64;

/// Native code takes everything below this for [`STOPPED`].
const STOP_LIMIT: i64 = STOPPED / 2;

/// Native code addresses the CPU relative to this place in it: the registers
/// it uses all the time are within reach of the shortest instructions.
const fn base_of<B: Vr4300Bus>() -> usize {
    offset_of!(Vr4300<B>, gpr) + 128
}

/// `(cpu, left, pc, code) -> left`: run the code of a region.
pub(crate) type Enter = unsafe extern "C" fn(*mut u8, i64, u64, usize) -> i64;

/// How native code came to an end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Exit {
    /// In a helper, which has stored the state: after an exception or an I/O
    /// access, or when time is up.
    Stored,
    /// The same, before an instruction that has been fetched already: it has
    /// to run now.
    Filled,
    /// The same, after an instruction that has changed the mode or let an
    /// interrupt in.
    Check,
    /// The same, before an instruction in a cache line that does not hold
    /// what the code was made from.
    OtherLine,
    /// No code (that can be used) for the next instruction.
    NoCode,
    /// Time is too short for the next piece of code, or the next instruction
    /// is one for the interpreter.
    Here,
    /// [`Exit::Here`], where the next instruction is in a delay slot.
    BeforeDelaySlot,
    /// After one iteration of a loop that does nothing.
    IdleLoop,
}

/// What native code and [`Vr4300::run_native`] leave for each other.
#[repr(C)]
struct Link {
    /// Result of the helpers that keep all registers.
    left: i64,
    /// The next instruction after an exit.
    pc: u64,
    /// What follows the delay slot, for exits before one and for helpers.
    next: u64,
    exit: Exit,
}

/// An instruction native code hands to a helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Call {
    pub(crate) w: u32,
    /// Cycles of the instructions after this one that native code has
    /// already taken off the cycles left.
    pub(crate) rest: u32,
    /// The same for this instruction.
    pub(crate) cost: u32,
    pub(crate) delay_slot: bool,
}

impl Call {
    const fn pack(self) -> u64 {
        self.w as u64
            | (self.rest as u64) << 32
            | (self.cost as u64) << 48
            | (self.delay_slot as u64) << 63
    }

    #[inline(always)]
    const fn unpack(v: u64) -> Self {
        Self {
            w: v as u32,
            rest: (v >> 32) as u32 & 0xFFFF,
            cost: (v >> 48) as u32 & 0x7FFF,
            delay_slot: v >> 63 != 0,
        }
    }
}

/// Instructions with a helper of their own: the memory accesses that native
/// code cannot do itself most often.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Memory {
    Lw,
    Lhu,
    Sh,
    Sw,
    Cache,
}

impl Memory {
    const COUNT: usize = Memory::Cache as usize + 1;

    fn of(w: u32) -> Option<Self> {
        Some(match w >> 26 {
            0x23 => Memory::Lw,
            0x25 => Memory::Lhu,
            0x29 => Memory::Sh,
            0x2B => Memory::Sw,
            0x2F => Memory::Cache,
            _ => return None,
        })
    }
}

/// Code to compile: instructions as the instruction cache has them.
pub(crate) struct Region {
    pc: u32,
    /// Physical address of TLB-mapped code.
    paddr: Option<u32>,
    mode: FpuMode,
    words: Vec<u32>,
    /// Numbers of the contents of the cache lines `words` are from.
    ids: Vec<u32>,
}

impl Region {
    pub(crate) fn new(pc: u32, paddr: Option<u32>, mode: FpuMode) -> Self {
        Self {
            pc,
            paddr,
            mode,
            words: Vec::with_capacity(MAX_WORDS),
            ids: Vec::with_capacity(MAX_WORDS / 8 + 1),
        }
    }

    pub(crate) fn is_full(&self) -> bool {
        self.words.len() >= MAX_WORDS
    }

    /// Append the next cache line, from the first instruction that belongs
    /// to the region.
    pub(crate) fn add_line(&mut self, words: &[u32], id: u32) {
        let n = words.len().min(MAX_WORDS - self.words.len());
        self.words.extend_from_slice(&words[..n]);
        self.ids.push(id);
    }
}

/// What is known about the code for an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Code {
    Unknown,
    /// Being compiled.
    Requested,
    /// The interpreter has to take the first instruction.
    None,
    At(usize),
}

/// Code for an address and the contents of its cache line, for each
/// [`FpuMode`] and, last, for all of them.
type Codes = [Code; 4];
const ANY_MODE: usize = 3;

/// Result of [`Native::find`].
pub(crate) enum Found {
    Code(usize),
    Nothing,
    /// Never seen before: worth compiling.
    New,
}

/// Hash for the code map, whose keys are small numbers in one word.
#[derive(Default)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(u64::from(*b));
        }
    }

    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0 ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 ^= self.0 >> 32;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// Key of the code map.
fn key(pc: u32, id: u32) -> u64 {
    u64::from(pc) << 32 | u64::from(id)
}

/// Place of an address in the dispatch table.
#[inline(always)]
const fn slot(pc: u32) -> usize {
    (pc >> 2 & TABLE_MASK) as usize
}

/// Native code of a CPU.
pub(crate) struct Native {
    link: Link,
    on: bool,
    /// The code to run at each address, [`Stubs::miss`] where there is none.
    /// Code checks that it was made for the address it is entered at.
    table: Box<[usize]>,
    /// See [`HOT`] and [`WAITING`].
    heat: Box<[u16]>,
    codes: HashMap<u64, Codes, BuildHasherDefault<KeyHasher>>,
    /// Started when there is something to compile.
    compiler: Option<Compiler<Region, Compiled>>,
    stubs: Option<Stubs>,
    /// Copies of what [`Stubs`] has (0 and nothing before).
    miss: usize,
    enter: Option<Enter>,
}

impl Native {
    pub(crate) fn new() -> Self {
        Self {
            link: Link {
                left: 0,
                pc: 0,
                next: 0,
                exit: Exit::Here,
            },
            on: true,
            table: vec![0; 1 << TABLE_BITS].into_boxed_slice(),
            heat: vec![0; 1 << TABLE_BITS].into_boxed_slice(),
            codes: HashMap::default(),
            compiler: None,
            stubs: None,
            miss: 0,
            enter: None,
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.on
    }

    pub(crate) fn enable(&mut self, on: bool) {
        self.on = on;
        // Code that is there finds its way back into the table.
        self.table.fill(self.miss);
    }

    /// Code to try for the instruction at `pc`.
    #[inline(always)]
    pub(crate) fn code_at(&self, pc: u64) -> Option<usize> {
        let code = self.table[slot(pc as u32)];
        (code != self.miss).then_some(code)
    }

    /// There should be code for `pc` by now. `entry`: a run or a jump got
    /// there.
    #[inline(always)]
    pub(crate) fn is_hot(&mut self, pc: u64, entry: bool) -> bool {
        let heat = &mut self.heat[slot(pc as u32)];
        if *heat != HOT && (entry || *heat >= WAITING) {
            *heat = heat.wrapping_add(1);
        }
        *heat == HOT && self.on
    }

    /// Look for the code of `pc`, whose cache line has the contents `id`.
    pub(crate) fn find(&mut self, pc: u32, id: u32, mode: FpuMode) -> Found {
        let code = match self.codes.get(&key(pc, id)) {
            Some(codes) if codes[ANY_MODE] != Code::Unknown => codes[ANY_MODE],
            Some(codes) => codes[mode as usize],
            None => Code::Unknown,
        };
        match code {
            Code::Unknown => Found::New,
            Code::At(code) => {
                self.table[slot(pc)] = code;
                Found::Code(code)
            }
            Code::Requested | Code::None => {
                self.heat[slot(pc)] = WAITING;
                Found::Nothing
            }
        }
    }

    /// Have `region` compiled.
    pub(crate) fn request<B: Vr4300Bus>(&mut self, region: Region) {
        if region.words.is_empty() {
            return;
        }
        if self.compiler.is_none() && self.start::<B>().is_none() {
            // Not on this host.
            self.on = false;
        }
        let Some(compiler) = self.compiler.as_mut() else {
            return;
        };
        if compiler.is_full() {
            // Nothing may point to the old code when the compiler frees it.
            self.table.fill(self.miss);
            self.heat.fill(0);
            self.codes.clear();
            compiler.reset();
        }
        let codes = self
            .codes
            .entry(key(region.pc, region.ids[0]))
            .or_insert([Code::Unknown; 4]);
        codes[region.mode as usize] = Code::Requested;
        self.heat[slot(region.pc)] = WAITING;
        compiler.request(region);
    }

    /// Start the compiler for CPU type `Vr4300<B>`.
    fn start<B: Vr4300Bus>(&mut self) -> Option<()> {
        let off = Offsets::of::<B>();
        let stubs = Stubs::new::<B>(&off)?;
        let env = Env {
            host: stubs.host,
            off,
            table: self.table.as_ptr() as usize,
            instruction_stub: stubs.instruction,
            memory_stubs: stubs.memory,
            fill_stub: stubs.fill,
            instruction: instruction::<B> as *const () as usize,
            cop0: cop0::<B> as *const () as usize,
            memory: memory_helpers::<B>(),
            quick: quick_helpers::<B>(),
        };
        let compiler = Compiler::start("vr4300-jit", CODE_SPACE, move |space, region| {
            compile(space, &env, &region)
        })?;
        self.miss = stubs.miss;
        self.enter = Some(stubs.enter);
        self.table.fill(self.miss);
        self.compiler = Some(compiler);
        self.stubs = Some(stubs);
        Some(())
    }

    /// Take over code the compiler has finished; `wait`: all that was
    /// requested (for tests).
    #[inline(always)]
    pub(crate) fn collect(&mut self, wait: bool) {
        if self.compiler.as_ref().is_some_and(|c| c.has_result(wait)) {
            self.install(wait);
        }
    }

    fn install(&mut self, wait: bool) {
        let Some(compiler) = self.compiler.as_mut() else {
            return;
        };
        while let Some((done, code)) = compiler.result(wait) {
            let codes = self
                .codes
                .entry(key(done.pc, done.id))
                .or_insert([Code::Unknown; 4]);
            codes[done.mode as usize] = Code::Unknown;
            let mode = if done.any_mode {
                ANY_MODE
            } else {
                done.mode as usize
            };
            codes[mode] = code.map_or(Code::None, Code::At);
            if let Some(code) = code.filter(|_| self.on) {
                self.table[slot(done.pc)] = code;
                self.heat[slot(done.pc)] = HOT;
            }
        }
    }

    /// The way into native code. Only for code from [`Self::code_at`] or
    /// [`Self::find`], which know none before there is a way.
    #[inline(always)]
    pub(crate) fn enter(&self) -> Enter {
        self.enter.expect("code without a compiler")
    }

    /// How native code ended.
    #[inline(always)]
    pub(crate) fn exit(&self) -> Exit {
        self.link.exit
    }

    /// Where it ended, and what follows the delay slot there.
    #[inline(always)]
    pub(crate) fn exit_pcs(&self) -> (u64, u64) {
        (self.link.pc, self.link.next)
    }

    /// What follows the delay slot native code is in.
    #[inline(always)]
    pub(crate) fn next_pc(&self) -> u64 {
        self.link.next
    }

    /// A helper has stored the state: tell why native code has to end.
    #[inline(always)]
    pub(crate) fn stop(&mut self, exit: Exit) {
        self.link.exit = exit;
    }

    /// Regions compiled so far (for tests).
    #[cfg(test)]
    pub(crate) fn compiled(&self) -> usize {
        self.codes
            .values()
            .flatten()
            .filter(|c| matches!(c, Code::At(_)))
            .count()
    }
}

/// What the compiler tells about a region.
struct Compiled {
    pc: u32,
    /// Contents of the first cache line.
    id: u32,
    mode: FpuMode,
    /// The code does not depend on `mode`.
    any_mode: bool,
}

/// Compile one region.
fn compile(
    space: &mut CodeSpace,
    env: &Env,
    region: &Region,
) -> (Compiled, Option<(FuncId, usize)>) {
    let plan = translate::Plan::new(region);
    let done = Compiled {
        pc: region.pc,
        id: region.ids[0],
        mode: region.mode,
        any_mode: !plan.uses_fpu(),
    };
    if plan.is_empty() {
        return (done, None);
    }
    let function = space.define(region_signature(), |fb, config| {
        translate::translate(fb, env, region, plan, config);
    });
    (done, function)
}

/// Signature with `params` 64-bit parameters, and as result the cycles left.
fn signature(convention: CallConv, params: usize) -> Signature {
    let mut s = Signature::new(convention);
    s.params = vec![AbiParam::new(types::I64); params];
    s.returns.push(AbiParam::new(types::I64));
    s
}

/// `(cpu, left, pc) -> left`. The calling convention allows a region to jump
/// to the next one in place of returning.
fn region_signature() -> Signature {
    signature(CallConv::Tail, 3)
}

/// `(cpu, left, what, pc)`: a stub that keeps all registers. It cannot have
/// a result; the cycles left are in [`Link::left`].
fn stub_signature() -> Signature {
    let mut s = signature(CallConv::PreserveAll, 4);
    s.returns.clear();
    s
}

/// The bits of hand-made code around the regions.
struct Stubs {
    /// Holds their code.
    _space: CodeSpace,
    host: CallConv,
    /// Saves the registers the host's calling convention wants saved and
    /// jumps to a region.
    enter: Enter,
    /// Stands in for a region where there is none: ends native code.
    miss: usize,
    /// [`instruction`], [`memory_helpers`] and [`fill`] for use on rarely
    /// taken paths, where the code around the call wants to keep its
    /// registers.
    instruction: usize,
    memory: [usize; Memory::COUNT],
    fill: usize,
}

impl Stubs {
    fn new<B: Vr4300Bus>(off: &Offsets) -> Option<Self> {
        let mut space = CodeSpace::new(1 << 16)?;
        let host = space.convention()?;
        let flags = MemFlagsData::trusted();

        let enter = space.define_stub(signature(host, 4), |fb, p| {
            let region = fb.import_signature(region_signature());
            let cpu = fb.ins().iadd_imm_s(p[0], base_of::<B>() as i64);
            let call = fb.ins().call_indirect(region, p[3], &[cpu, p[1], p[2]]);
            let left = fb.inst_results(call)[0];
            fb.ins().return_(&[left]);
        })?;
        let miss = space.define_stub(region_signature(), |fb, p| {
            fb.ins().store(flags, p[2], p[0], off.link_pc);
            let exit = fb.ins().iconst(types::I8, Exit::NoCode as i64);
            fb.ins().store(flags, exit, p[0], off.link_exit);
            fb.ins().return_(&[p[1]]);
        })?;
        let mut keep_registers = |helper: usize| {
            space.define_stub(stub_signature(), |fb, p| {
                let sig = fb.import_signature(signature(host, 4));
                let f = fb.ins().iconst(types::I64, helper as i64);
                let call = fb.ins().call_indirect(sig, f, p);
                let left = fb.inst_results(call)[0];
                fb.ins().store(flags, left, p[0], off.link_left);
                fb.ins().return_(&[]);
            })
        };
        let instruction = keep_registers(instruction::<B> as *const () as usize)?;
        let mut memory = Vec::with_capacity(Memory::COUNT);
        for helper in memory_helpers::<B>() {
            memory.push(keep_registers(helper)?);
        }
        let fill = keep_registers(fill::<B> as *const () as usize)?;

        if !space.finish() {
            return None;
        }
        let mut addresses = [0; Memory::COUNT];
        for (address, stub) in addresses.iter_mut().zip(memory) {
            *address = space.address(stub)?;
        }
        // SAFETY: finished code with the signature of `Enter`.
        let enter = unsafe { std::mem::transmute::<usize, Enter>(space.address(enter)?) };
        Some(Self {
            host,
            enter,
            miss: space.address(miss)?,
            instruction: space.address(instruction)?,
            memory: addresses,
            fill: space.address(fill)?,
            _space: space,
        })
    }
}

/// What the translation needs to know about the CPU and its helpers.
struct Env {
    /// Calling convention of the helpers.
    host: CallConv,
    off: Offsets,
    /// Address of [`Native::table`].
    table: usize,
    /// See [`Stubs`].
    instruction_stub: usize,
    memory_stubs: [usize; Memory::COUNT],
    fill_stub: usize,
    /// [`instruction`].
    instruction: usize,
    /// [`cop0`].
    cop0: usize,
    /// Helpers for [`Memory`] instructions.
    memory: [usize; Memory::COUNT],
    /// Helpers for [`Quick`] operations.
    quick: [usize; Quick::COUNT],
}

/// Field offsets of `Vr4300<B>` relative to [`base_of`].
struct Offsets {
    gpr: i32,
    hi: i32,
    lo: i32,
    stalled: i32,
    fpu_mode: i32,
    fpr: i32,
    fcr31: i32,
    status: i32,
    itlb: i32,
    /// Numbers of the contents of the instruction cache lines.
    ids: i32,
    /// `page`, `tag`, `valid` and `dirty` of the first data cache line, and
    /// its bytes.
    page: i32,
    tag: i32,
    valid: i32,
    dirty: i32,
    data: i32,
    link_left: i32,
    link_pc: i32,
    link_next: i32,
    link_exit: i32,
}

impl Offsets {
    fn of<B: Vr4300Bus>() -> Self {
        let at = |offset: usize| offset as i32 - base_of::<B>() as i32;
        let tags = offset_of!(Vr4300<B>, dcache) + offset_of!(DCache, tags);
        let link =
            offset_of!(Vr4300<B>, blocks) + offset_of!(Blocks, native) + offset_of!(Native, link);
        Self {
            gpr: at(offset_of!(Vr4300<B>, gpr)),
            hi: at(offset_of!(Vr4300<B>, hi)),
            lo: at(offset_of!(Vr4300<B>, lo)),
            stalled: at(offset_of!(Vr4300<B>, stalled)),
            fpu_mode: at(offset_of!(Vr4300<B>, fpu_mode)),
            fpr: at(offset_of!(Vr4300<B>, fpu) + offset_of!(Fpu, fpr)),
            fcr31: at(offset_of!(Vr4300<B>, fpu) + offset_of!(Fpu, fcr31)),
            status: at(offset_of!(Vr4300<B>, cop0) + offset_of!(Cop0, status)),
            itlb: at(offset_of!(Vr4300<B>, itlb)),
            ids: at(offset_of!(Vr4300<B>, icache) + offset_of!(ICache, ids)),
            page: at(tags + offset_of!(DTag, page)),
            tag: at(tags + offset_of!(DTag, tag)),
            valid: at(tags + offset_of!(DTag, valid)),
            dirty: at(tags + offset_of!(DTag, dirty)),
            data: at(offset_of!(Vr4300<B>, dcache) + offset_of!(DCache, data)),
            link_left: at(link + offset_of!(Link, left)),
            link_pc: at(link + offset_of!(Link, pc)),
            link_next: at(link + offset_of!(Link, next)),
            link_exit: at(link + offset_of!(Link, exit)),
        }
    }
}

/// The CPU native code was entered with.
///
/// # Safety
///
/// `cpu` must be what native code passes on, and nothing else may use the
/// CPU meanwhile.
#[inline(always)]
unsafe fn cpu_at<'a, B: Vr4300Bus>(cpu: *mut u8) -> &'a mut Vr4300<B> {
    &mut *cpu.sub(base_of::<B>()).cast()
}

/// [`Vr4300::native_instruction`] for native code.
unsafe extern "C" fn instruction<B: Vr4300Bus>(cpu: *mut u8, left: i64, call: u64, pc: u64) -> i64 {
    cpu_at::<B>(cpu).native_instruction(left, Call::unpack(call), pc)
}

/// [`Vr4300::native_cop0`] for native code.
unsafe extern "C" fn cop0<B: Vr4300Bus>(cpu: *mut u8, left: i64, call: u64, pc: u64) -> i64 {
    cpu_at::<B>(cpu).native_cop0(left, Call::unpack(call), pc)
}

/// [`Vr4300::native_fill`] for native code. Bit 0 of `pc` marks a delay slot.
unsafe extern "C" fn fill<B: Vr4300Bus>(cpu: *mut u8, left: i64, pc: u64, id: u64) -> i64 {
    cpu_at::<B>(cpu).native_fill(left, pc & !1, pc & 1 != 0, id as u32)
}

/// Addresses of [`Vr4300::native_memory`] for each instruction.
fn memory_helpers<B: Vr4300Bus>() -> [usize; Memory::COUNT] {
    let mut table = [0; Memory::COUNT];
    macro_rules! helpers {
        ($($op:ident)*) => {$({
            unsafe extern "C" fn memory<B: Vr4300Bus>(
                cpu: *mut u8,
                left: i64,
                call: u64,
                pc: u64,
            ) -> i64 {
                cpu_at::<B>(cpu).native_memory(Memory::$op, left, Call::unpack(call), pc)
            }
            table[Memory::$op as usize] = memory::<B> as *const () as usize;
        })*};
    }
    helpers!(Lw Lhu Sh Sw Cache);
    debug_assert!(table.iter().all(|f| *f != 0));
    table
}

/// Addresses of [`Vr4300::native_quick`] for each operation.
fn quick_helpers<B: Vr4300Bus>() -> [usize; Quick::COUNT] {
    let mut table = [0; Quick::COUNT];
    macro_rules! helpers {
        ($($op:ident)*) => {$({
            unsafe extern "C" fn quick<B: Vr4300Bus>(
                cpu: *mut u8,
                left: i64,
                call: u64,
                pc: u64,
            ) -> i64 {
                cpu_at::<B>(cpu).native_quick(Quick::$op, left, Call::unpack(call), pc)
            }
            table[Quick::$op as usize] = quick::<B> as *const () as usize;
        })*};
    }
    helpers!(AddS SubS MulS DivS SqrtS AbsS NegS TruncWS CvtDS CompareS AddD SubD MulD CvtSD CvtSW);
    debug_assert!(table.iter().all(|f| *f != 0));
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_survive_packing() {
        let call = Call {
            w: 0xFEDC_BA98,
            rest: 552,
            cost: 69,
            delay_slot: true,
        };
        assert_eq!(Call::unpack(call.pack()), call);
        let call = Call {
            rest: 0,
            delay_slot: false,
            ..call
        };
        assert_eq!(Call::unpack(call.pack()), call);
    }
}
